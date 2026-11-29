#![allow(unused_imports)] // 兄弟模块 glob 导入属有意设计，未用到的不产生告警
use crate::prelude::*;
use crate::models::*;
use crate::util::*;

use std::net::{TcpListener as StdTcpListener, TcpStream};
use std::thread;

use axum::body::{to_bytes, Body};
use axum::extract::ws::{Message as AxumMessage, WebSocket, WebSocketUpgrade};
use axum::extract::{FromRequestParts, Request};
use axum::http::{header, HeaderMap, HeaderValue, Request as HttpRequest, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Router;
use base64::Engine as _;
use futures_util::{SinkExt, StreamExt};
use tower_http::services::{ServeDir, ServeFile};

/// 在回环地址上启动一个反向代理，返回实际监听端口。
///
/// 路由规则：
/// - `/desk/**` 由应用自带前端 `dist` 提供（即 Wall Harness Desk 主界面）。
/// - 其余所有路径（`/`、`/api`、`/assets` …）反代到本机 dsh（`127.0.0.1:{dsh_port}`）。
///
/// 这样主界面（/desk）与 dsh（/）处于同一 origin（`http://127.0.0.1:{port}`），
/// dsh 的 `SameSite=Strict` 鉴权 cookie 成为第一方，WebView2 不再把它当作第三方
/// 拦截 —— 这正是「单窗口内嵌 dsh、不弹浏览器、不弹第二个窗口」的关键。
///
/// **竞态修复**：之前 `axum::serve` 在 `tauri::async_runtime::spawn` 里异步启动，
/// 而 `create_main_window` 在同一 `setup` 闭包里同步创建窗口并对 `/desk/` 发起导航。
/// WebView 抢在 axum 的 accept loop 之前发请求，连接被挂起、导航超时，最终停在
/// `about:blank`（表现为黑屏）。这里在返回端口前**同步探测直到代理真正返回 HTTP 200**，
/// 彻底消除该竞态：窗口创建时代理必然已就绪。
pub(crate) fn spawn_proxy(app: &AppHandle) -> Result<u16, String> {
    let dist_dir = resolve_dist_dir(app)?;
    eprintln!("[proxy] 前端 dist 目录：{}", dist_dir.display());
    let _ = log_debug(format!("[proxy] dist = {}", dist_dir.display()));

    let std_listener = StdTcpListener::bind("127.0.0.1:0")
        .map_err(|error| format!("绑定代理端口失败：{error}"))?;
    std_listener
        .set_nonblocking(true)
        .map_err(|error| format!("设置代理监听非阻塞模式失败：{error}"))?;
    let port = std_listener
        .local_addr()
        .map_err(|error| format!("读取代理端口失败：{error}"))?
        .port();
    let _ = log_debug(format!("[proxy] 绑定端口 {port}（已设非阻塞）"));

    // dsh 端口由共享原子记录；为 0 表示 Harness 尚未启动，代理返回 503。
    let dsh_port = app.state::<HarnessState>().port.clone();

    let index = dist_dir.join("index.html");
    let desk_service = ServeDir::new(&dist_dir)
        .append_index_html_on_directories(true)
        .not_found_service(ServeFile::new(index.clone()));

    // 备用：fallback 里若请求路径命中 dist 内静态文件也直接服务（兼容 base 配置）。
    let dist_for_fallback = dist_dir.clone();

    let app_router = Router::new()
        // nest_service 会自动剥离 /desk 前缀再把剩余路径传给 ServeDir，
        // 这样 /desk/assets/xxx.js 到 ServeDir 里就是 /assets/xxx.js，正确命中 dist。
        .nest_service("/desk", desk_service)
        // Centrifugo 实时推送桥接：前端连同源的 /__centrifugo，由这里转发到
        // Centrifugo 且不透传 Origin。因为桌面端主界面由本代理以随机端口提供，
        // 直连 Centrifugo 时 Origin=127.0.0.1:<随机端口> 会被其 allowed_origins 拒绝。
        // Centrifugo 对「无 Origin 头」的连接不做检查（非浏览器环境），故桥接时剥离。
        .route("/__centrifugo", axum::routing::any(centrifugo_ws_proxy))
        .fallback(move |req: Request| {
            let dsh_port = dsh_port.clone();
            let dist = dist_for_fallback.clone();
            eprintln!("[proxy] fallback {} {}", req.method(), req.uri().path());
            async move {
                // WebSocket 升级请求不能走 reqwest（reqwest 不支持 upgrade 后的双向
                // 字节流），否则握手成功即断开，dsh 前端会陷入「自动重连」循环。
                let is_ws = req
                    .headers()
                    .get(header::UPGRADE)
                    .and_then(|v| v.to_str().ok())
                    .map(|v| v.eq_ignore_ascii_case("websocket"))
                    .unwrap_or(false);
                if is_ws {
                    return websocket_proxy(req, dsh_port).await;
                }

                // 双保险：前端静态资源无论 base 配置如何，只要落在 dist 内就直接服务，
                // 避免 base 路径与反代前缀不一致导致前端 JS/CSS 被误当 dsh 请求而 404/503。
                let path = req.uri().path();
                let candidate = dist.join(safe_rel(path));
                if candidate.is_file() {
                    return serve_static_file(candidate).await;
                }
                proxy_to_dsh(req, dsh_port).await
            }
        });

    let log_port = port;
    tauri::async_runtime::spawn(async move {
        let listener = match tokio::net::TcpListener::from_std(std_listener) {
            Ok(listener) => listener,
            Err(error) => {
                eprintln!("[proxy] 转换代理监听器失败：{error}");
                let _ = log_debug(format!("[proxy] from_std 失败：{error}"));
                return;
            }
        };
        let _ = log_debug(format!("[proxy] axum serve 开始监听 {log_port}"));
        eprintln!("[proxy] axum::serve 开始监听 {log_port}");
        if let Err(error) = axum::serve(listener, app_router).await {
            eprintln!("[proxy] 代理服务异常退出：{error}");
            let _ = log_debug(format!("[proxy] serve 错误：{error}"));
        }
    });

    // 关键修复：同步探测直到代理真正可服务，再放行窗口创建（见本函数顶部注释）。
    if !wait_until_ready(port, 5_000) {
        return Err(format!(
            "代理在 5 秒内未就绪，/desk/ 无法访问（端口 {port}）。请查看 exe 同目录 wall_harness_debug.log"
        ));
    }
    let _ = log_debug(format!("[proxy] 就绪，端口 {port}"));
    Ok(port)
}

/// 把 URL path 规整为 dist 内的相对路径，过滤 `..` 防目录穿越。
fn safe_rel(path: &str) -> std::path::PathBuf {
    let rel = path.trim_start_matches('/');
    if rel.is_empty() || rel.contains("..") {
        return std::path::PathBuf::new();
    }
    std::path::PathBuf::from(rel)
}

/// 直接读取 dist 内的静态文件并以正确 Content-Type 返回。
///
/// 仅作为 fallback 的「双保险」：当请求路径恰好命中 dist 内文件（例如前端 base
/// 配置异常导致 JS/CSS 不挂在 `/desk/` 下时），直接服务，避免被误当 dsh 请求而
/// 404/503。`ServeFile` 是 tower `Service`，不能 `.into_response()`，这里改为
/// 读文件 + 按扩展名推断类型返回 axum `Response`。
async fn serve_static_file(path: std::path::PathBuf) -> Response {
    let data = match tokio::fs::read(&path).await {
        Ok(data) => data,
        Err(_) => return (StatusCode::NOT_FOUND, "not found").into_response(),
    };
    let content_type = match path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("js") | Some("mjs") => "application/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("html") | Some("htm") => "text/html; charset=utf-8",
        Some("json") => "application/json; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("ico") => "image/x-icon",
        Some("woff2") => "font/woff2",
        Some("woff") => "font/woff",
        Some("ttf") => "font/ttf",
        Some("map") => "application/json; charset=utf-8",
        _ => "application/octet-stream",
    };
    ([(header::CONTENT_TYPE, content_type)], data).into_response()
}

/// 用纯 std 同步探测 `/desk/`，直到 axum 真正返回 200（或超时）。
/// 不依赖任何异步运行时，可在 `setup` 同步上下文中安全调用。
fn wait_until_ready(port: u16, timeout_ms: u64) -> bool {
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(timeout_ms);
    let request = format!(
        "GET /desk/ HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\nAccept: */*\r\n\r\n"
    );
    let mut attempt = 0u32;
    loop {
        attempt += 1;
        match TcpStream::connect(("127.0.0.1", port)) {
            Ok(mut stream) => {
                use std::io::{Read, Write};
                let _ = stream.set_read_timeout(Some(std::time::Duration::from_millis(800)));
                if let Err(error) = stream.write_all(request.as_bytes()) {
                    let _ = log_debug(format!("[proxy] 探测第 {attempt} 次：发送请求失败 {error}"));
                } else {
                    let mut buf = [0u8; 1024];
                    match stream.read(&mut buf) {
                        Ok(0) => {
                            let _ = log_debug(format!("[proxy] 探测第 {attempt} 次：连接被对端关闭"));
                        }
                        Ok(n) => {
                            let head = String::from_utf8_lossy(&buf[..n]);
                            let status_line = head.lines().next().unwrap_or("").to_string();
                            if head.starts_with("HTTP/1.1 200") || head.starts_with("HTTP/1.0 200") {
                                let _ = log_debug(format!("[proxy] 探测就绪（第 {attempt} 次）"));
                                return true;
                            }
                            let _ = log_debug(format!(
                                "[proxy] 探测第 {attempt} 次：收到非 200 响应：{status_line}"
                            ));
                        }
                        Err(error) => {
                            let _ = log_debug(format!("[proxy] 探测第 {attempt} 次：读取响应失败 {error}"));
                        }
                    }
                }
            }
            Err(error) => {
                let _ = log_debug(format!("[proxy] 探测第 {attempt} 次：连接 127.0.0.1:{port} 失败 {error}"));
            }
        }
        if std::time::Instant::now() > deadline {
            let _ = log_debug("[proxy] 探测超时，代理未就绪".into());
            return false;
        }
        thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// 单个请求头转发给 dsh 前的上限。dsh 的 node:http 默认 maxHeaderSize 为 16KB，
/// WebView 反复换取鉴权 cookie 后 Cookie 头可能累积到几十 KB，dsh 会直接回 431，
/// iframe 表现为整页白屏。这里留一半余量，超限头直接丢弃。
const MAX_FORWARD_HEADER_BYTES: usize = 8 * 1024;

/// Cookie 头按名字去重，保留最后一次出现的值（浏览器追加的新值总在后面）。
/// 例如 `a=old; b=1; a=new` → `a=new; b=1`，顺序保持首次出现顺序。
fn dedupe_cookie_pairs(raw: &str) -> Vec<(String, String)> {
    let mut pairs: Vec<(String, String)> = Vec::new();
    for part in raw.split(';') {
        let part = part.trim();
        let (name, value) = match part.split_once('=') {
            Some(pair) => pair,
            None => continue,
        };
        let name = name.trim();
        if name.is_empty() {
            continue;
        }
        let value = value.trim().to_string();
        if let Some(existing) = pairs.iter_mut().find(|(n, _)| n == name) {
            existing.1 = value;
        } else {
            pairs.push((name.to_string(), value));
        }
    }
    pairs
}

fn render_cookie_pairs(pairs: &[(String, String)]) -> String {
    pairs
        .iter()
        .map(|(name, value)| format!("{name}={value}"))
        .collect::<Vec<_>>()
        .join("; ")
}

/// dsh 按 `sha256(authority)` 的 base64url 给浏览器鉴权 cookie 命名（见
/// dsh-client-connection/src/browser-auth.ts）。代理端口每次启动都变，WebView
/// 会一直累积历史 cookie；只按名字去重不够，必须剔除其他 authority 的旧 cookie。
fn dsh_auth_cookie_name(authority: &str) -> String {
    let digest = <sha2::Sha256 as sha2::Digest>::digest(authority.as_bytes());
    let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(digest);
    format!("dsh-auth-{encoded}")
}

/// 清洗后的 Cookie 头；空或仍超限则返回 None（调用方应整头丢弃）。
///
/// `authority` 取浏览器发来的 Host（即当前代理 authority）。dsh 的鉴权 cookie
/// 按 authority 派生，历史端口遗留的 cookie 一个都不能转发：既会撑爆 node:http
/// 的 16KB 头限制（431 白屏），又无法用于当前 authority 的鉴权。
fn sanitized_cookie_header(raw: &str, authority: Option<&str>) -> Option<String> {
    let mut pairs = dedupe_cookie_pairs(raw);
    let expected = authority.map(dsh_auth_cookie_name);
    if pairs.iter().any(|(name, _)| name.starts_with("dsh-auth-")) {
        // 优先精确匹配当前 authority；拿不到 Host 时退化为保留最后一个鉴权 cookie。
        let keep = expected
            .as_ref()
            .and_then(|name| pairs.iter().position(|(n, _)| n == name))
            .or_else(|| pairs.iter().rposition(|(n, _)| n.starts_with("dsh-auth-")));
        if let Some(keep) = keep {
            pairs = pairs
                .into_iter()
                .enumerate()
                .filter(|(index, (name, _))| !name.starts_with("dsh-auth-") || *index == keep)
                .map(|(_, pair)| pair)
                .collect();
        }
    }
    let cleaned = render_cookie_pairs(&pairs);
    if cleaned.is_empty() {
        return None;
    }
    if cleaned.len() <= MAX_FORWARD_HEADER_BYTES {
        return Some(cleaned);
    }
    // 超限说明非鉴权 cookie 太多：只保留当前 authority 的鉴权 cookie。
    let auth_only = render_cookie_pairs(
        &pairs
            .iter()
            .filter(|(name, _)| name.starts_with("dsh-auth-"))
            .cloned()
            .collect::<Vec<_>>(),
    );
    if auth_only.is_empty() || auth_only.len() > MAX_FORWARD_HEADER_BYTES {
        None
    } else {
        Some(auth_only)
    }
}

/// 过滤转发给 dsh 的请求头：Cookie 去重、超大头丢弃，避免 node:http 431 白屏。
fn sanitize_forward_headers(headers: &HeaderMap) -> HeaderMap {
    let authority = headers
        .get("host")
        .and_then(|v| v.to_str().ok())
        .map(String::from);
    let mut out = HeaderMap::new();
    for (name, value) in headers.iter() {
        let lower = name.as_str().to_ascii_lowercase();
        if lower == "cookie" {
            let raw = value.to_str().unwrap_or("");
            match sanitized_cookie_header(raw, authority.as_deref()) {
                Some(clean) => {
                    if clean.len() < raw.len() {
                        let _ = log_debug(format!(
                            "[proxy] Cookie 头去重：{} -> {} 字节",
                            raw.len(),
                            clean.len()
                        ));
                    }
                    if let Ok(clean_value) = HeaderValue::from_str(&clean) {
                        out.insert(name.clone(), clean_value);
                    }
                }
                None => {
                    let _ = log_debug(format!(
                        "[proxy] Cookie 头超限/为空，已丢弃（{} 字节）",
                        raw.len()
                    ));
                }
            }
            continue;
        }
        if value.as_bytes().len() > MAX_FORWARD_HEADER_BYTES {
            let _ = log_debug(format!(
                "[proxy] 请求头 {lower} 超限（{} 字节），已丢弃",
                value.as_bytes().len()
            ));
            continue;
        }
        out.insert(name.clone(), value.clone());
    }
    out
}

/// 将请求反代到本机 dsh，并重写会破坏同源的响应头。
async fn proxy_to_dsh(req: Request, dsh_port: Arc<AtomicU16>) -> Response {
    let port = dsh_port.load(Ordering::Relaxed);
    let path = req.uri().path().to_string();
    let query = req.uri().query().unwrap_or("").to_string();
    let _ = log_debug(format!("[proxy] fallback {path}?{query} -> dsh 127.0.0.1:{port}"));
    if port == 0 {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "Harness 尚未启动，暂无可代理的 dsh 服务。",
        )
            .into_response();
    }
    let upstream = if query.is_empty() {
        format!("http://127.0.0.1:{port}{path}")
    } else {
        format!("http://127.0.0.1:{port}{path}?{query}")
    };

    let method = req.method().clone();
    // 必须先清洗请求头：WebView 累积的重复 Cookie 会让 dsh 回 431，iframe 白屏。
    let headers = sanitize_forward_headers(req.headers());
    let body_bytes = match to_bytes(req.into_body(), usize::MAX).await {
        Ok(bytes) => bytes,
        Err(error) => {
            return (StatusCode::BAD_REQUEST, format!("读取请求体失败：{error}")).into_response()
        }
    };

    // 反代目标是本机回环 dsh，必须禁用系统代理，否则请求可能被转发到外部代理而失败。
    // 同时必须禁用 reqwest 的自动重定向：dsh 的鉴权流程是 303 + Set-Cookie + Location；
    // 若由 reqwest 跟随重定向，中间响应的 Set-Cookie 会丢失，浏览器永远拿不到鉴权
    // cookie，后续请求一律 401。让浏览器自己跟随 303 才能正确保存 cookie。
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap_or_else(|_| reqwest::Client::new());
    let upstream_req = client
        .request(method, &upstream)
        .headers(headers)
        .body(reqwest::Body::from(body_bytes));

    let resp = match upstream_req.send().await {
        Ok(resp) => resp,
        Err(error) => {
            return (StatusCode::BAD_GATEWAY, format!("反代 dsh 失败：{error}")).into_response()
        }
    };

    let status = resp.status();
    let _ = log_debug(format!("[proxy] dsh response {status} for {path}"));
    let mut builder = Response::builder().status(status);
    for (name, value) in resp.headers().iter() {
        let lower = name.as_str().to_ascii_lowercase();
        if lower == "set-cookie" {
            let raw = value.to_str().unwrap_or("<binary>").to_string();
            if let Some(rewritten) = rewrite_set_cookie(value) {
                let _ = log_debug(format!("[proxy] Set-Cookie raw={raw} rewritten={rewritten}"));
                builder = builder.header(name, rewritten);
            } else {
                let _ = log_debug(format!("[proxy] Set-Cookie dropped: {raw}"));
            }
        } else if lower == "location" {
            if let Ok(loc) = value.to_str() {
                builder = builder.header(name, rewrite_location(loc, port));
            }
        } else if matches!(
            lower.as_str(),
            "transfer-encoding"
                | "content-length"
                | "connection"
                | "keep-alive"
                | "proxy-authenticate"
                | "proxy-authorization"
                | "te"
                | "trailers"
                | "upgrade"
        ) {
            // 跳过逐跳（hop-by-hop）与分帧头，交由 axum 重新计算。
        } else {
            builder = builder.header(name, value.clone());
        }
    }

    let stream = resp.bytes_stream().map(|result| {
        result.map_err(|error| -> Box<dyn std::error::Error + Send + Sync> { Box::new(error) })
    });
    match builder.body(Body::from_stream(stream)) {
        Ok(response) => response,
        Err(error) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("构造代理响应失败：{error}"),
        )
            .into_response(),
    }
}

/// 把前端的 Centrifugo WebSocket 升级请求桥接到真实 Centrifugo 地址。
///
/// 真实地址由前端经 query 参数 `upstream` 传入（即后端 /push/token 下发的 url）。
/// 关键：转发时不带 Origin 头 —— Centrifugo 只对「带 Origin 的请求」做白名单校验，
/// 无 Origin（非浏览器环境）直接放行。桌面端主界面由本代理以随机端口提供，
/// Origin 是 127.0.0.1:<随机端口>，无法被 Centrifugo 精确白名单覆盖，故在此剥离。
async fn centrifugo_ws_proxy(req: Request) -> Response {
    let query = req.uri().query().unwrap_or("").to_string();
    let upstream = query
        .split('&')
        .find_map(|pair| pair.strip_prefix("upstream="))
        .map(|v| percent_decode_utf8(v))
        .unwrap_or_default();
    if !upstream.starts_with("ws://") && !upstream.starts_with("wss://") {
        let _ = log_debug(format!("[proxy] centrifugo 桥接拒绝非法 upstream={upstream}"));
        return (StatusCode::BAD_REQUEST, "invalid upstream").into_response();
    }

    let client_headers = req.headers().clone();
    let (mut parts, _body) = req.into_parts();
    let ws_upgrade = match WebSocketUpgrade::from_request_parts(&mut parts, &()).await {
        Ok(ws) => ws,
        Err(_) => return (StatusCode::BAD_REQUEST, "invalid websocket upgrade").into_response(),
    };
    let _ = log_debug(format!("[proxy] centrifugo ws upgrade -> {upstream}"));
    ws_upgrade
        .on_upgrade(move |socket| bridge_centrifugo_ws(socket, upstream, client_headers))
        .into_response()
}

/// 在 axum WebSocket（前端）与 tokio-tungstenite WebSocket（Centrifugo）之间双向转发。
/// 与 bridge_websocket 的区别：握手请求不注入 Origin 头，仅带必要的 WS 头。
async fn bridge_centrifugo_ws(
    client_ws: WebSocket,
    upstream: String,
    client_headers: HeaderMap,
) {
    let ws_key = tokio_tungstenite::tungstenite::handshake::client::generate_key();
    // 只构造最小握手头，刻意不带 Origin —— 这是绕过 Origin 白名单的关键。
    // Centrifugo 的鉴权靠第一条 connect 消息里的 JWT，不依赖 cookie/authorization。
    // 但 Host 头必须有：tungstenite 0.26 对 absolute-form uri 会校验 Host，
    // 缺失时报 "Missing, duplicated or incorrect header host"（对照 bridge_websocket）。
    let upstream_host = upstream
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(&upstream)
        .split('/')
        .next()
        .unwrap_or("")
        .to_string();
    let mut req_builder = axum::http::Request::builder()
        .uri(&upstream)
        .method("GET")
        .header("Host", upstream_host)
        .header("Connection", "Upgrade")
        .header("Upgrade", "websocket")
        .header("Sec-WebSocket-Version", "13")
        .header("Sec-WebSocket-Key", ws_key);
    // 若前端带了 sec-websocket-protocol，按需透传（Centrifugo 一般不需要，但保留兼容性）。
    if let Some(proto) = client_headers.get("sec-websocket-protocol") {
        req_builder = req_builder.header("Sec-WebSocket-Protocol", proto.clone());
    }
    let ws_req = match req_builder.body(()) {
        Ok(req) => req,
        Err(error) => {
            let _ = log_debug(format!("[proxy] centrifugo ws request build failed: {error}"));
            return;
        }
    };
    let (centrifugo_ws, _) = match tokio_tungstenite::connect_async(ws_req).await {
        Ok(conn) => conn,
        Err(error) => {
            let _ = log_debug(format!("[proxy] centrifugo ws connect failed: {error}"));
            return;
        }
    };
    let _ = log_debug("[proxy] centrifugo ws connected".into());

    let (mut client_sink, mut client_stream) = client_ws.split();
    let (mut upstream_sink, mut upstream_stream) = centrifugo_ws.split();

    let client_to_upstream = async {
        while let Some(result) = client_stream.next().await {
            match result {
                Ok(msg) => {
                    if upstream_sink.send(axum_msg_to_tungstenite(msg)).await.is_err() {
                        break;
                    }
                }
                Err(error) => {
                    let _ = log_debug(format!("[proxy] centrifugo client recv error: {error}"));
                    break;
                }
            }
        }
    };
    let upstream_to_client = async {
        while let Some(result) = upstream_stream.next().await {
            match result {
                Ok(msg) => {
                    if let Some(amsg) = tungstenite_msg_to_axum(msg) {
                        if client_sink.send(amsg).await.is_err() {
                            break;
                        }
                    }
                }
                Err(error) => {
                    let _ = log_debug(format!("[proxy] centrifugo upstream recv error: {error}"));
                    break;
                }
            }
        }
    };
    tokio::select! {
        _ = client_to_upstream => {},
        _ = upstream_to_client => {},
    }
    let _ = log_debug("[proxy] centrifugo ws bridge closed".into());
}

/// 极简 percent-decode：把 %XX 还原为字节再按 UTF-8 解释。
/// 只用于解析 query 里的 upstream url，避免为此引入额外依赖。
fn percent_decode_utf8(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push(hi * 16 + lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// 把浏览器的 WebSocket 升级请求桥接到本机 dsh。
///
/// 这里不再走 reqwest：reqwest 的 HTTP 客户端在收到 `101 Switching Protocols`
/// 后不会把后续的字节流双向转发，而是直接关闭连接，导致 dsh 前端不断重连。
/// 我们让 axum 完成与浏览器的 WebSocket 握手，再用 `tokio-tungstenite` 作为
/// 客户端连到 dsh，然后在两个 WebSocket 之间转发消息。
async fn websocket_proxy(req: Request, dsh_port: Arc<AtomicU16>) -> Response {
    let port = dsh_port.load(Ordering::Relaxed);
    if port == 0 {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "Harness 尚未启动，暂无可代理的 dsh 服务。",
        )
            .into_response();
    }

    let path = req.uri().path().to_string();
    let query = req.uri().query().unwrap_or("").to_string();
    let client_headers = req.headers().clone();

    let (mut parts, _body) = req.into_parts();
    let ws_upgrade = match WebSocketUpgrade::from_request_parts(&mut parts, &()).await {
        Ok(ws) => ws,
        Err(_) => {
            return (StatusCode::BAD_REQUEST, "非法 WebSocket 升级请求").into_response();
        }
    };

    let _ = log_debug(format!("[proxy] ws upgrade {path}?{query} -> 127.0.0.1:{port}"));
    ws_upgrade
        .on_upgrade(move |socket| bridge_websocket(socket, port, path, query, client_headers))
        .into_response()
}

/// 在 axum WebSocket（浏览器）与 tokio-tungstenite WebSocket（dsh）之间双向转发。
async fn bridge_websocket(
    client_ws: WebSocket,
    dsh_port: u16,
    path: String,
    query: String,
    client_headers: HeaderMap,
) {
    let upstream = if query.is_empty() {
        format!("ws://127.0.0.1:{dsh_port}{path}")
    } else {
        format!("ws://127.0.0.1:{dsh_port}{path}?{query}")
    };
    let _ = log_debug(format!("[proxy] ws connect {upstream}"));

    // 构造发给 dsh 的 WebSocket 握手请求，并把浏览器带来的鉴权 cookie 带过去，
    // 否则 dsh 的 WebSocket 入口也会 401。
    // 注意：tungstenite 不会自动补全 Sec-WebSocket-Key 等握手头，必须手动提供。
    // Host 头必须用浏览器发来的值（即代理 origin 127.0.0.1:{proxy_port}），
    // 因为 dsh 的鉴权 cookie 是按该 authority 签发的；改成 127.0.0.1:{dsh_port}
    // 会导致 authority 不匹配而 401。
    let ws_key = tokio_tungstenite::tungstenite::handshake::client::generate_key();
    let browser_host = client_headers
        .get("host")
        .and_then(|v| v.to_str().ok())
        .map(String::from)
        .unwrap_or_else(|| format!("127.0.0.1:{dsh_port}"));
    let mut req_builder = axum::http::Request::builder()
        .uri(&upstream)
        .method("GET")
        .header("Host", browser_host.clone())
        .header("Connection", "Upgrade")
        .header("Upgrade", "websocket")
        .header("Sec-WebSocket-Version", "13")
        .header("Sec-WebSocket-Key", ws_key);
    // WebSocket 握手同样可能被超大 Cookie 头打成 431，必须走同一套清洗逻辑。
    let cookie_header = client_headers
        .get("cookie")
        .and_then(|v| v.to_str().ok())
        .and_then(|raw| sanitized_cookie_header(raw, Some(&browser_host)));
    for (name, value) in client_headers.iter() {
        let lower = name.as_str().to_ascii_lowercase();
        if lower == "cookie" {
            if let Some(clean) = cookie_header.as_deref() {
                if let Ok(clean_value) = HeaderValue::from_str(clean) {
                    req_builder = req_builder.header(name, clean_value);
                }
            }
            continue;
        }
        if matches!(lower.as_str(), "authorization" | "origin" | "host") {
            req_builder = req_builder.header(name, value);
        }
    }
    let cookie_debug = cookie_header.as_deref().unwrap_or("<none>");
    let _ = log_debug(format!(
        "[proxy] ws upstream handshake host={browser_host} cookie={cookie_debug}"
    ));
    let ws_req = match req_builder.body(()) {
        Ok(req) => req,
        Err(error) => {
            let _ = log_debug(format!("[proxy] ws request build failed: {error}"));
            return;
        }
    };

    let (dsh_ws, _) = match tokio_tungstenite::connect_async(ws_req).await {
        Ok(conn) => conn,
        Err(error) => {
            let _ = log_debug(format!("[proxy] ws connect dsh failed: {error}"));
            return;
        }
    };

    let (mut client_sink, mut client_stream) = client_ws.split();
    let (mut dsh_sink, mut dsh_stream) = dsh_ws.split();

    let client_to_dsh = async {
        while let Some(result) = client_stream.next().await {
            match result {
                Ok(msg) => {
                    let tmsg = axum_msg_to_tungstenite(msg);
                    if dsh_sink.send(tmsg).await.is_err() {
                        break;
                    }
                }
                Err(error) => {
                    let _ = log_debug(format!("[proxy] ws client recv error: {error}"));
                    break;
                }
            }
        }
    };

    let dsh_to_client = async {
        while let Some(result) = dsh_stream.next().await {
            match result {
                Ok(msg) => {
                    if let Some(amsg) = tungstenite_msg_to_axum(msg) {
                        if client_sink.send(amsg).await.is_err() {
                            break;
                        }
                    }
                }
                Err(error) => {
                    let _ = log_debug(format!("[proxy] ws dsh recv error: {error}"));
                    break;
                }
            }
        }
    };

    tokio::select! {
        _ = client_to_dsh => {},
        _ = dsh_to_client => {},
    }

    let _ = log_debug("[proxy] ws bridge closed".into());
}

/// axum WebSocket 消息 → tokio-tungstenite WebSocket 消息。
fn axum_msg_to_tungstenite(
    msg: AxumMessage,
) -> tokio_tungstenite::tungstenite::protocol::Message {
    use tokio_tungstenite::tungstenite::protocol::{CloseFrame as WsCloseFrame, Message as WsMessage};
    match msg {
        AxumMessage::Text(t) => WsMessage::Text(t.into()),
        AxumMessage::Binary(b) => WsMessage::Binary(b.into()),
        AxumMessage::Ping(p) => WsMessage::Ping(p.into()),
        AxumMessage::Pong(p) => WsMessage::Pong(p.into()),
        AxumMessage::Close(Some(frame)) => WsMessage::Close(Some(WsCloseFrame {
            code: frame.code.into(),
            reason: frame.reason.to_string().into(),
        })),
        AxumMessage::Close(None) => WsMessage::Close(None),
    }
}

/// tokio-tungstenite WebSocket 消息 → axum WebSocket 消息。
fn tungstenite_msg_to_axum(
    msg: tokio_tungstenite::tungstenite::protocol::Message,
) -> Option<AxumMessage> {
    use axum::extract::ws::CloseFrame as AxumCloseFrame;
    use tokio_tungstenite::tungstenite::protocol::Message as WsMessage;
    match msg {
        WsMessage::Text(t) => Some(AxumMessage::Text(t.to_string())),
        WsMessage::Binary(b) => Some(AxumMessage::Binary(b.to_vec())),
        WsMessage::Ping(p) => Some(AxumMessage::Ping(p.to_vec())),
        WsMessage::Pong(p) => Some(AxumMessage::Pong(p.to_vec())),
        WsMessage::Close(frame) => Some(AxumMessage::Close(frame.map(|f| AxumCloseFrame {
            code: f.code.into(),
            reason: std::borrow::Cow::Owned(f.reason.to_string()),
        }))),
        WsMessage::Frame(_) => None,
    }
}

/// 改写 dsh 下发的 Set-Cookie，去掉会破坏同源的属性：
/// - `Domain=…`：dsh 可能下发 `Domain=127.0.0.1:3080`（带端口的 Domain 非法），浏览器
///   会直接拒绝该 cookie；去掉后 cookie 变为请求主机的 host-only，正好落在代理
///   origin 上、第一方可用。
/// - `Secure`：代理走的是明文 http，Secure cookie 会被浏览器拒绝写入。
/// - 保留 `SameSite`、`Path`、`HttpOnly`、`Expires`、`Max-Age` 等其它属性。
fn rewrite_set_cookie(value: &HeaderValue) -> Option<String> {
    let s = value.to_str().ok()?;
    let kept: Vec<String> = s
        .split(';')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .filter(|part| {
            let lower = part.to_ascii_lowercase();
            !lower.starts_with("domain=") && lower != "secure"
        })
        .map(str::to_string)
        .collect();
    if kept.is_empty() {
        return None;
    }
    Some(kept.join("; "))
}

/// 把 dsh 的绝对回环重定向改写成同源相对路径，避免浏览器跳出代理 origin。
fn rewrite_location(loc: &str, dsh_port: u16) -> String {
    let http_prefix = format!("http://127.0.0.1:{dsh_port}");
    let https_prefix = format!("https://127.0.0.1:{dsh_port}");
    if let Some(rest) = loc.strip_prefix(&http_prefix) {
        rest.to_string()
    } else if let Some(rest) = loc.strip_prefix(&https_prefix) {
        rest.to_string()
    } else {
        loc.to_string()
    }
}

/// 在多个候选位置中找出包含 `index.html` 的前端 dist 目录。
///
/// - 打包后：Tauri 把 `frontendDist` 复制到应用资源目录，故 `resource_dir()` 根即 dist。
/// - 开发期：`tauri dev` 下 exe 位于 `src-tauri/target/{profile}/`，dist 在 `dist`。
fn resolve_dist_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let mut candidates: Vec<PathBuf> = Vec::new();

    if let Ok(resource_dir) = app.path().resource_dir() {
        candidates.push(resource_dir.clone());
        candidates.push(resource_dir.join("dist"));
        candidates.push(resource_dir.join("../dist"));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("../../../dist"));
            candidates.push(dir.join("../../dist"));
            candidates.push(dir.join("../dist"));
            candidates.push(dir.join("dist"));
        }
    }

    for candidate in &candidates {
        if candidate.join("index.html").exists() {
            return Ok(candidate.clone());
        }
    }

    Err(format!(
        "找不到前端 dist 目录（应含 index.html）。候选路径：{:?}",
        candidates
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cookie_header_keeps_last_value_per_name() {
        let pairs = dedupe_cookie_pairs("dsh_token=old; other=1; dsh_token=new; other=2");
        assert_eq!(render_cookie_pairs(&pairs), "dsh_token=new; other=2");
    }

    #[test]
    fn dsh_auth_cookie_name_matches_dsh_derivation() {
        // 与 dsh-client-connection/src/browser-auth.ts 的真实 Set-Cookie 对齐。
        assert_eq!(
            dsh_auth_cookie_name("127.0.0.1:55803"),
            "dsh-auth-_clExhUOqlNVdBxHHPNufk6v4OOAzSRWerS3Zr7c-d4"
        );
    }

    #[test]
    fn stale_authority_auth_cookies_are_dropped() {
        let authority = "127.0.0.1:55803";
        let current = dsh_auth_cookie_name(authority);
        let stale = (0..60)
            .map(|i| format!("dsh-auth-stale-{i}={}", "x".repeat(200)))
            .collect::<Vec<_>>()
            .join("; ");
        let raw = format!("{stale}; {current}=current-value; theme=dark");
        assert!(raw.len() > MAX_FORWARD_HEADER_BYTES);
        let clean = sanitized_cookie_header(&raw, Some(authority)).unwrap();
        assert!(clean.contains(&format!("{current}=current-value")));
        assert!(clean.contains("theme=dark"));
        assert!(!clean.contains("dsh-auth-stale-"));
        assert!(clean.len() < MAX_FORWARD_HEADER_BYTES);
    }

    #[test]
    fn oversized_non_auth_cookies_fall_back_to_auth_only() {
        let authority = "127.0.0.1:55803";
        let current = dsh_auth_cookie_name(authority);
        let raw = format!(
            "bulk={}; {current}=current-value",
            "y".repeat(MAX_FORWARD_HEADER_BYTES)
        );
        let clean = sanitized_cookie_header(&raw, Some(authority)).unwrap();
        assert_eq!(clean, format!("{current}=current-value"));
    }

    #[test]
    fn oversized_auth_cookie_is_dropped() {
        let raw = format!("dsh-auth-x={}", "x".repeat(MAX_FORWARD_HEADER_BYTES + 1));
        assert!(sanitized_cookie_header(&raw, None).is_none());
    }

    #[test]
    fn normal_cookie_is_kept() {
        let raw = "dsh_token=abc123; theme=dark";
        assert_eq!(sanitized_cookie_header(raw, None).as_deref(), Some(raw));
    }

    #[test]
    fn oversized_non_cookie_header_is_dropped() {
        let mut headers = HeaderMap::new();
        headers.insert("cookie", HeaderValue::from_static("dsh_token=abc123"));
        headers.insert(
            "x-huge",
            HeaderValue::from_str(&"x".repeat(MAX_FORWARD_HEADER_BYTES + 1)).unwrap(),
        );
        let clean = sanitize_forward_headers(&headers);
        assert!(clean.get("x-huge").is_none());
        assert_eq!(clean.get("cookie").unwrap().to_str().unwrap(), "dsh_token=abc123");
    }
}
