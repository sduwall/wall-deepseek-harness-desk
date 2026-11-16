//! 标准 OIDC 单点登录（RFC 6749 / 7636 / 8252 原生应用最佳实践）。
//!
//! 设计要点：
//! - **只依赖标准端点**：discovery → authorize → token → userinfo → end_session，
//!   issuer + client_id 可配置，换成 Keycloak / dex 等任意兼容 IdP 无需改业务代码。
//! - **系统浏览器 + 独立回环端口**：绝不复用 `proxy.rs` 的同源代理端口，因为它的
//!   fallback 会把 `/oauth/callback?code=...` 原样反代给 dsh，导致回调丢失。
//! - **令牌加密落盘**：access/refresh/id token 用复用 C1 的设备密钥做 AES-256-GCM
//!   （`config_sync.key`），明文只存在于进程内存；`cloud.json` 不再保存任何 token。
//! - **强制 PKCE S256**、state 校验、一次性授权码、refresh token 轮换由 IdP 保证。
//!
//! 对外只暴露 4 个 Tauri 命令：`sso_get_status` / `sso_save_config` /
//! `sso_login` / `sso_logout`；其余模块通过 `access_token()` / `current_user()`
//! 读取登录态，不直接接触令牌存储。

use crate::prelude::*;
use crate::sync::{aes_decrypt, aes_encrypt, load_or_create_device_key};
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64URL;
use base64::Engine;
use ring::rand::{SecureRandom, SystemRandom};
use std::net::TcpListener as StdTcpListener;
use std::sync::atomic::AtomicBool;
use std::sync::OnceLock;
use tauri::{AppHandle, Manager};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const SSO_CONFIG_FILE: &str = "sso.json";
const SSO_TOKENS_FILE: &str = "sso_tokens.bin";
const DEFAULT_ISSUER: &str = "http://127.0.0.1:9000";
const DEFAULT_CLIENT_ID: &str = "wall-harness-desk";
const CALLBACK_PATH: &str = "/oauth/callback";
/// 口令直登通道的固定回环端口：IdP 按 RFC 8252 用 {port} 占位符放行任意数字端口，
/// 这里只需满足「已注册且形如 http://127.0.0.1:<数字>/oauth/callback」，不会真的监听。
const DIRECT_LOGIN_PORT: u16 = 47821;
const LOGIN_TIMEOUT_SECS: u64 = 180;
/// 到期前 2 分钟开始刷新，留足网络抖动余量。
const REFRESH_AHEAD_MS: u64 = 120_000;

#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SsoConfig {
    #[serde(default = "default_issuer")]
    pub issuer: String,
    #[serde(default = "default_client_id")]
    pub client_id: String,
}

fn default_issuer() -> String {
    DEFAULT_ISSUER.to_string()
}
fn default_client_id() -> String {
    DEFAULT_CLIENT_ID.to_string()
}

impl Default for SsoConfig {
    fn default() -> Self {
        Self {
            issuer: default_issuer(),
            client_id: default_client_id(),
        }
    }
}

/// 只保存在内存 + 加密文件里，绝不写进 `cloud.json` 或同步到云端。
#[derive(Serialize, Deserialize, Clone)]
struct TokenSet {
    access_token: String,
    refresh_token: String,
    id_token: String,
    /// 毫秒 epoch；前端 `new Date(expiresAt)` 直接可用。
    expires_at: u64,
    sub: String,
    user_name: String,
    email: String,
}

#[derive(Serialize, Deserialize)]
struct TokenEnvelope {
    version: u32,
    nonce: String,
    cipher_text: String,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SsoStatus {
    pub issuer: String,
    pub client_id: String,
    pub logged_in: bool,
    pub sub: String,
    pub user_name: String,
    pub email: String,
    pub expires_at: u64,
}

struct RuntimeState {
    config: SsoConfig,
    tokens: Option<TokenSet>,
}

static STATE: OnceLock<Mutex<RuntimeState>> = OnceLock::new();
static STARTED: AtomicBool = AtomicBool::new(false);
/// refresh_token 严格一次性轮换：后台巡检与登录门的启动刷新不能并发消费同一枚 token，
/// 否则一枚成功、另一枚必然 invalid_grant 把登录态弄丢。所有 refresh 都走这把锁串行化。
static REFRESH_LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();

fn refresh_lock() -> &'static tokio::sync::Mutex<()> {
    REFRESH_LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
}

fn state() -> &'static Mutex<RuntimeState> {
    STATE.get_or_init(|| {
        Mutex::new(RuntimeState {
            config: SsoConfig::default(),
            tokens: None,
        })
    })
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn app_file(app: &AppHandle, name: &str) -> Result<PathBuf, String> {
    app.path()
        .app_data_dir()
        .map(|p| p.join(name))
        .map_err(|e| format!("定位应用数据目录失败：{e}"))
}

fn read_config(app: &AppHandle) -> SsoConfig {
    let Ok(path) = app_file(app, SSO_CONFIG_FILE) else {
        return SsoConfig::default();
    };
    fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str::<SsoConfig>(s.trim()).ok())
        .unwrap_or_default()
}

fn write_config(app: &AppHandle, config: &SsoConfig) -> Result<(), String> {
    let path = app_file(app, SSO_CONFIG_FILE)?;
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let json = serde_json::to_string_pretty(config)
        .map_err(|e| format!("序列化 OIDC 配置失败：{e}"))?;
    fs::write(path, json).map_err(|e| format!("写入 OIDC 配置失败：{e}"))
}

fn read_tokens(app: &AppHandle) -> Option<TokenSet> {
    let path = app_file(app, SSO_TOKENS_FILE).ok()?;
    let raw = fs::read(path).ok()?;
    let envelope: TokenEnvelope = serde_json::from_slice(&raw).ok()?;
    let key = load_or_create_device_key(app).ok()?;
    let plain = aes_decrypt(&key, &envelope.nonce, &envelope.cipher_text).ok()?;
    serde_json::from_slice::<TokenSet>(&plain).ok()
}

fn persist_tokens(app: &AppHandle, tokens: Option<&TokenSet>) -> Result<(), String> {
    let path = app_file(app, SSO_TOKENS_FILE)?;
    let Some(tokens) = tokens else {
        let _ = fs::remove_file(path);
        return Ok(());
    };
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let key = load_or_create_device_key(app)?;
    let plain = serde_json::to_vec(tokens).map_err(|e| format!("序列化令牌失败：{e}"))?;
    let (nonce, cipher_text) = aes_encrypt(&key, &plain)?;
    let envelope = TokenEnvelope {
        version: 1,
        nonce,
        cipher_text,
    };
    let raw = serde_json::to_vec(&envelope).map_err(|e| format!("序列化令牌信封失败：{e}"))?;
    fs::write(path, raw).map_err(|e| format!("写入加密令牌失败：{e}"))
}

fn set_tokens(app: &AppHandle, tokens: Option<TokenSet>) -> Result<(), String> {
    persist_tokens(app, tokens.as_ref())?;
    if let Ok(mut guard) = state().lock() {
        guard.tokens = tokens;
    }
    Ok(())
}

/// 供 cloud.rs / 遥测读取：只返回「未过期」的 access_token，过期一律给空串。
pub(crate) fn access_token() -> String {
    let now = now_ms();
    state()
        .lock()
        .ok()
        .and_then(|s| {
            s.tokens
                .as_ref()
                .filter(|t| t.expires_at > now + 30_000)
                .map(|t| t.access_token.clone())
        })
        .unwrap_or_default()
}

/// 真实用户（OIDC sub + 展示名）；未登录返回 None，调用方自动回退本机采集。
pub(crate) fn current_user() -> Option<(String, String)> {
    state().lock().ok().and_then(|s| {
        s.tokens
            .as_ref()
            .filter(|t| !t.sub.is_empty())
            .map(|t| (t.sub.clone(), t.user_name.clone()))
    })
}

fn status() -> SsoStatus {
    match state().lock() {
        Ok(s) => {
            let t = s.tokens.as_ref();
            SsoStatus {
                issuer: s.config.issuer.clone(),
                client_id: s.config.client_id.clone(),
                logged_in: t.map(|t| t.expires_at > now_ms()).unwrap_or(false),
                sub: t.map(|t| t.sub.clone()).unwrap_or_default(),
                user_name: t.map(|t| t.user_name.clone()).unwrap_or_default(),
                email: t.map(|t| t.email.clone()).unwrap_or_default(),
                expires_at: t.map(|t| t.expires_at).unwrap_or(0),
            }
        }
        Err(_) => SsoStatus {
            issuer: DEFAULT_ISSUER.to_string(),
            client_id: DEFAULT_CLIENT_ID.to_string(),
            logged_in: false,
            sub: String::new(),
            user_name: String::new(),
            email: String::new(),
            expires_at: 0,
        },
    }
}

/// 启动时载入登录态，并开启后台静默刷新；重复调用无副作用（命令侧也会兜底调用）。
pub(crate) fn init(app: &AppHandle) {
    if STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    let config = read_config(app);
    let tokens = read_tokens(app);
    if let Ok(mut guard) = state().lock() {
        guard.config = config;
        guard.tokens = tokens;
    }
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        // 启动时立刻检查一次（令牌可能已过期），之后每分钟巡检。
        let _ = refresh_if_needed(&handle).await;
        loop {
            tokio::time::sleep(Duration::from_secs(60)).await;
            let _ = refresh_if_needed(&handle).await;
        }
    });
}

struct Endpoints {
    authorization: String,
    token: String,
    userinfo: String,
    end_session: String,
}

fn http_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .no_proxy()
        .build()
        .map_err(|e| format!("创建 OIDC HTTP 客户端失败：{e}"))
}

/// 只认标准发现文档；校验 issuer 一致，避免被配置到伪冒端点。
async fn discover(issuer: &str) -> Result<Endpoints, String> {
    let base = issuer.trim_end_matches('/');
    let url = format!("{base}/.well-known/openid-configuration");
    let resp = http_client()?
        .get(&url)
        .send()
        .await
        .map_err(|e| format!("读取 OIDC 发现文档失败（{url}）：{e}"))?;
    if !resp.status().is_success() {
        return Err(format!("OIDC 发现文档返回 HTTP {}", resp.status()));
    }
    let doc: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| format!("解析 OIDC 发现文档失败：{e}"))?;
    let declared = doc["issuer"].as_str().unwrap_or("").trim_end_matches('/');
    if declared != base {
        return Err(format!("OIDC issuer 不匹配：配置为 {base}，发现文档为 {declared}"));
    }
    let required = |key: &str| -> Result<String, String> {
        doc[key]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .ok_or_else(|| format!("OIDC 发现文档缺少 {key}"))
    };
    Ok(Endpoints {
        authorization: required("authorization_endpoint")?,
        token: required("token_endpoint")?,
        userinfo: required("userinfo_endpoint")?,
        end_session: doc["end_session_endpoint"].as_str().unwrap_or("").to_string(),
    })
}

fn random_b64url(bytes: usize) -> Result<String, String> {
    let mut buf = vec![0u8; bytes];
    SystemRandom::new()
        .fill(&mut buf)
        .map_err(|e| format!("生成随机数失败：{e}"))?;
    Ok(B64URL.encode(buf))
}

fn pct_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for b in value.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(*b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

fn pct_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(s) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(v) = u8::from_str_radix(s, 16) {
                    out.push(v);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// 解析回环回调的第一行请求，返回 (code, state, error)。
fn parse_callback(request: &str) -> (String, String, String) {
    let first = request.lines().next().unwrap_or("");
    let target = first.split_whitespace().nth(1).unwrap_or("");
    let query = target.split_once('?').map(|(_, q)| q).unwrap_or("");
    let mut code = String::new();
    let mut state = String::new();
    let mut error = String::new();
    for pair in query.split('&') {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        let value = pct_decode(v);
        match pct_decode(k).as_str() {
            "code" => code = value,
            "state" => state = value,
            "error" => error = value,
            "error_description" if error.is_empty() => error = value,
            _ => {}
        }
    }
    (code, state, error)
}

async fn fetch_userinfo(url: &str, token: &str) -> (String, String, String) {
    let empty = || (String::new(), String::new(), String::new());
    let client = match http_client() {
        Ok(c) => c,
        Err(_) => return empty(),
    };
    let resp = match client.get(url).bearer_auth(token).send().await {
        Ok(r) => r,
        Err(_) => return empty(),
    };
    let doc = match resp.json::<serde_json::Value>().await {
        Ok(v) => v,
        Err(_) => return empty(),
    };
    let sub = doc["sub"].as_str().unwrap_or("").to_string();
    let name = doc["name"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or_else(|| doc["preferred_username"].as_str())
        .unwrap_or("")
        .to_string();
    let email = doc["email"].as_str().unwrap_or("").to_string();
    (sub, name, email)
}

/// 构造 TokenSet；refresh 响应可能不带 id_token / refresh_token，用旧值兜底。
async fn build_token_set(
    userinfo_url: &str,
    body: &serde_json::Value,
    previous: Option<&TokenSet>,
) -> Result<TokenSet, String> {
    let access = body["access_token"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "OIDC token 响应缺少 access_token".to_string())?;
    let expires_in = body["expires_in"].as_u64().unwrap_or(3600);
    let (sub, user_name, email) = fetch_userinfo(userinfo_url, access).await;
    let prev = previous;
    Ok(TokenSet {
        access_token: access.to_string(),
        refresh_token: body["refresh_token"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .or_else(|| prev.map(|p| p.refresh_token.clone()))
            .unwrap_or_default(),
        id_token: body["id_token"]
            .as_str()
            .map(|s| s.to_string())
            .or_else(|| prev.map(|p| p.id_token.clone()))
            .unwrap_or_default(),
        expires_at: now_ms().saturating_add(expires_in.saturating_mul(1000)),
        sub: if sub.is_empty() {
            prev.map(|p| p.sub.clone()).unwrap_or_default()
        } else {
            sub
        },
        user_name: if user_name.is_empty() {
            prev.map(|p| p.user_name.clone()).unwrap_or_default()
        } else {
            user_name
        },
        email: if email.is_empty() {
            prev.map(|p| p.email.clone()).unwrap_or_default()
        } else {
            email
        },
    })
}

/// 到期前静默刷新；失败只记录，不强行清空登录态（网络恢复后下一轮会重试）。
async fn refresh_if_needed(app: &AppHandle) -> Result<(), String> {
    // 串行化刷新：后台巡检与 sso_bootstrap 可能同时命中到期窗口，
    // 而 refresh_token 是一次性的，并发会互相作废。
    let _refresh_guard = refresh_lock().lock().await;
    let (config, previous, refresh_token) = {
        let Ok(guard) = state().lock() else {
            return Ok(());
        };
        let Some(t) = guard.tokens.as_ref() else {
            return Ok(());
        };
        if t.expires_at > now_ms() + REFRESH_AHEAD_MS || t.refresh_token.is_empty() {
            return Ok(());
        }
        (guard.config.clone(), Some(t.clone()), t.refresh_token.clone())
    };
    let endpoints = discover(&config.issuer).await?;
    let form = [
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh_token.as_str()),
        ("client_id", config.client_id.as_str()),
    ];
    let resp = http_client()?
        .post(&endpoints.token)
        .form(&form)
        .send()
        .await
        .map_err(|e| format!("刷新 OIDC 令牌失败：{e}"))?;
    if !resp.status().is_success() {
        return Err(format!("刷新 OIDC 令牌返回 HTTP {}", resp.status()));
    }
    let body: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| format!("解析刷新响应失败：{e}"))?;
    let tokens = build_token_set(&endpoints.userinfo, &body, previous.as_ref()).await?;
    set_tokens(app, Some(tokens))
}

// ───────────────────────────── Tauri 命令 ─────────────────────────────

#[tauri::command]
pub(crate) fn sso_get_status(app: AppHandle) -> SsoStatus {
    init(&app);
    status()
}

/// 启动登录门的权威判定：先确保 init 已载入磁盘登录态，再同步尝试一次静默刷新，
/// 最后才返回状态。这样「access_token 已过期但 refresh_token 仍有效」会被判为已登录，
/// 用户无需重新走浏览器授权。刷新失败（IdP 不可达 / refresh 过期）才落到登录页。
/// 与后台巡检共用 refresh_lock，避免并发消费一次性 refresh_token。
#[tauri::command]
pub(crate) async fn sso_bootstrap(app: AppHandle) -> SsoStatus {
    init(&app);
    let _ = refresh_if_needed(&app).await;
    status()
}

#[tauri::command]
pub(crate) fn sso_save_config(app: AppHandle, issuer: String, client_id: String) -> Result<SsoStatus, String> {
    init(&app);
    let issuer = issuer.trim().trim_end_matches('/').to_string();
    if !issuer.starts_with("http://") && !issuer.starts_with("https://") {
        return Err("OIDC Issuer 须以 http(s):// 开头。".to_string());
    }
    let client_id = client_id.trim().to_string();
    if client_id.is_empty() {
        return Err("Client ID 不能为空。".to_string());
    }
    let changed = {
        let Ok(guard) = state().lock() else {
            return Err("OIDC 状态不可用".to_string());
        };
        guard.config.issuer != issuer || guard.config.client_id != client_id
    };
    let config = SsoConfig { issuer, client_id };
    write_config(&app, &config)?;
    if let Ok(mut guard) = state().lock() {
        guard.config = config.clone();
    }
    // 换 IdP 后旧令牌必然无效，直接清除，避免拿旧 issuer 的 JWT 去请求新服务端。
    if changed {
        set_tokens(&app, None)?;
    }
    Ok(status())
}

/// 客户端内口令直登：本地输入用户名/口令换授权码，再走标准 /token 换令牌。
///
/// 与 `sso_login`（系统浏览器 + 回环回调）并列的另一条入口，服务于无浏览器的场景
/// （无头环境、远程桌面、浏览器未登录）。安全模型与浏览器流程完全一致：
/// 依然强制 PKCE S256、一次性授权码、refresh_token 轮换，IdP 侧的准入策略照常执行；
/// 构造「口令直登」的请求表单与 redirect_uri。
///
/// 抽成纯函数是为了能对 IdP 侧的契约做单测：字段名、PKCE 参数、scope 与
/// redirect_uri 的形态必须与 `PasswordLoginController` 保持一致，任何一方
/// 改动都会在这里先失败，而不是等到运行时才发现直登不通。
///
/// 直登通道不走浏览器回调，因此不需要真实监听端口；但 redirect_uri 仍必须是
/// 已注册的回环地址（IdP 按 RFC 8252 用 `{port}` 占位符校验），这里用固定端口。
fn build_password_login_form(
    client_id: &str,
    username: &str,
    password: &str,
    verifier: &str,
    state_value: &str,
    nonce: &str,
) -> (String, Vec<(&'static str, String)>) {
    let challenge = B64URL.encode(Sha256::digest(verifier.as_bytes()));
    let redirect_uri = format!("http://127.0.0.1:{DIRECT_LOGIN_PORT}{CALLBACK_PATH}");
    let form = vec![
        ("username", username.to_string()),
        ("password", password.to_string()),
        ("client_id", client_id.to_string()),
        ("redirect_uri", redirect_uri.clone()),
        ("scope", "openid profile email".to_string()),
        ("state", state_value.to_string()),
        ("nonce", nonce.to_string()),
        ("code_challenge", challenge),
        ("code_challenge_method", "S256".to_string()),
    ];
    (redirect_uri, form)
}

/// 口令只用于本次校验，不落盘、不写入任何令牌。
#[tauri::command]
pub(crate) async fn sso_login_with_password(
    app: AppHandle,
    username: String,
    password: String,
) -> Result<SsoStatus, String> {
    init(&app);
    let config = {
        let Ok(guard) = state().lock() else {
            return Err("OIDC 状态不可用".to_string());
        };
        guard.config.clone()
    };
    if username.trim().is_empty() || password.is_empty() {
        return Err("请输入用户名和密码。".to_string());
    }
    let endpoints = discover(&config.issuer).await?;

    let verifier = random_b64url(32)?;
    let state_value = random_b64url(24)?;
    let nonce = random_b64url(24)?;

    let (redirect_uri, form) = build_password_login_form(
        &config.client_id,
        &username,
        &password,
        &verifier,
        &state_value,
        &nonce,
    );
    let resp = http_client()?
        .post(&format!("{}/password_login", config.issuer.trim_end_matches('/')))
        .form(&form)
        .send()
        .await
        .map_err(|e| format!("登录请求失败：{e}"))?;

    let http_status = resp.status();
    let body: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| format!("解析登录响应失败：{e}"))?;

    if !http_status.is_success() {
        // IdP 用标准 error / error_description 返回；原样带出，便于前端区分
        // 「口令错误」与「账号无该客户端登录权限」。
        let code = body["error"].as_str().unwrap_or("invalid_grant");
        let description = body["error_description"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or("登录失败");
        return Err(format!("{code}：{description}"));
    }

    let code = body["code"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "登录响应缺少 authorization code。".to_string())?;
    if body["state"].as_str().unwrap_or("") != state_value {
        return Err("登录响应 state 校验失败，已拒绝该响应。".to_string());
    }

    let token_form = [
        ("grant_type", "authorization_code"),
        ("code", code),
        ("redirect_uri", redirect_uri.as_str()),
        ("client_id", config.client_id.as_str()),
        ("code_verifier", verifier.as_str()),
    ];
    let resp = http_client()?
        .post(&endpoints.token)
        .form(&token_form)
        .send()
        .await
        .map_err(|e| format!("换取 OIDC 令牌失败：{e}"))?;
    if !resp.status().is_success() {
        let body: serde_json::Value = resp.json().await.unwrap_or(serde_json::Value::Null);
        let description = body["error_description"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or("换取 OIDC 令牌失败");
        return Err(description.to_string());
    }
    let body: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| format!("解析 OIDC 令牌响应失败：{e}"))?;
    let tokens = build_token_set(&endpoints.userinfo, &body, None).await?;
    if tokens.sub.is_empty() {
        return Err("OIDC userinfo 未返回 sub，无法确定真实用户。".to_string());
    }
    set_tokens(&app, Some(tokens))?;
    let _ = app.emit("sso-state-changed", ());
    Ok(status())
}

/// 系统浏览器 + 独立回环端口完成 Authorization Code + PKCE(S256) 登录。
#[tauri::command]
pub(crate) async fn sso_login(app: AppHandle) -> Result<SsoStatus, String> {
    init(&app);
    let config = {
        let Ok(guard) = state().lock() else {
            return Err("OIDC 状态不可用".to_string());
        };
        guard.config.clone()
    };
    let endpoints = discover(&config.issuer).await?;

    let verifier = random_b64url(32)?;
    let challenge = B64URL.encode(Sha256::digest(verifier.as_bytes()));
    let state_value = random_b64url(24)?;
    let nonce = random_b64url(24)?;

    // 独立回环监听：绝不复用 proxy.rs 的同源代理端口（其 fallback 会吞掉回调）。
    let std_listener = StdTcpListener::bind("127.0.0.1:0")
        .map_err(|e| format!("绑定 OIDC 回环端口失败：{e}"))?;
    std_listener
        .set_nonblocking(true)
        .map_err(|e| format!("设置 OIDC 回环监听非阻塞失败：{e}"))?;
    let port = std_listener
        .local_addr()
        .map_err(|e| format!("读取 OIDC 回环端口失败：{e}"))?
        .port();
    let redirect_uri = format!("http://127.0.0.1:{port}{CALLBACK_PATH}");

    let query = [
        ("response_type", pct_encode("code")),
        ("client_id", pct_encode(&config.client_id)),
        ("redirect_uri", pct_encode(&redirect_uri)),
        ("scope", pct_encode("openid profile email")),
        ("state", pct_encode(&state_value)),
        ("nonce", pct_encode(&nonce)),
        ("code_challenge", pct_encode(&challenge)),
        ("code_challenge_method", pct_encode("S256")),
    ]
    .iter()
    .map(|(k, v)| format!("{k}={v}"))
    .collect::<Vec<_>>()
    .join("&");
    let sep = if endpoints.authorization.contains('?') {
        '&'
    } else {
        '?'
    };
    let authorize_url = format!("{}{sep}{query}", endpoints.authorization);

    // 先启动监听再打开浏览器；from_std 必须在 Tokio runtime 内（tauri 命令即运行在其中）。
    let listener = tokio::net::TcpListener::from_std(std_listener)
        .map_err(|e| format!("创建 OIDC 回环监听失败：{e}"))?;
    tauri_plugin_opener::open_url(&authorize_url, None::<&str>)
        .map_err(|e| format!("打开系统浏览器失败：{e}"))?;

    let (mut stream, _) = tokio::time::timeout(
        Duration::from_secs(LOGIN_TIMEOUT_SECS),
        listener.accept(),
    )
    .await
    .map_err(|_| "登录超时：未在浏览器中完成认证，请重试。".to_string())?
    .map_err(|e| format!("接收 OIDC 回调失败：{e}"))?;
    let mut buf = [0u8; 8192];
    let n = tokio::time::timeout(Duration::from_secs(10), stream.read(&mut buf))
        .await
        .map_err(|_| "读取 OIDC 回调超时。".to_string())?
        .map_err(|e| format!("读取 OIDC 回调失败：{e}"))?;
    let request = String::from_utf8_lossy(&buf[..n]);
    let (code, returned_state, error) = parse_callback(&request);

    let ok = error.is_empty() && !code.is_empty() && returned_state == state_value;
    let (title, message) = if ok {
        ("登录成功", "已完成统一身份认证，可以关闭此页面并返回应用。")
    } else {
        ("登录失败", "授权未完成或校验失败，请返回应用重试。")
    };
    let html = format!(
        "<!doctype html><html lang=\"zh-CN\"><head><meta charset=\"utf-8\"><title>{title}</title>\
         <style>body{{font-family:system-ui,sans-serif;background:#f6f7f9;color:#222;display:flex;\
         align-items:center;justify-content:center;height:100vh;margin:0}}\
         .card{{background:#fff;padding:32px 40px;border-radius:12px;box-shadow:0 4px 20px #0001;text-align:center}}\
         h1{{font-size:20px;margin:0 0 12px}}p{{color:#666;margin:0}}</style></head>\
         <body><div class=\"card\"><h1>{title}</h1><p>{message}</p></div></body></html>"
    );
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n\r\n{}",
        html.as_bytes().len(),
        html
    );
    let _ = stream.write_all(response.as_bytes()).await;
    let _ = stream.flush().await;
    drop(listener);

    if !error.is_empty() {
        return Err(format!("OIDC 授权失败：{error}"));
    }
    if returned_state != state_value {
        return Err("OIDC state 校验失败，已拒绝该回调（疑似 CSRF）。".to_string());
    }
    if code.is_empty() {
        return Err("OIDC 回调缺少 authorization code。".to_string());
    }

    let form = [
        ("grant_type", "authorization_code"),
        ("code", code.as_str()),
        ("redirect_uri", redirect_uri.as_str()),
        ("client_id", config.client_id.as_str()),
        ("code_verifier", verifier.as_str()),
    ];
    let resp = http_client()?
        .post(&endpoints.token)
        .form(&form)
        .send()
        .await
        .map_err(|e| format!("换取 OIDC 令牌失败：{e}"))?;
    if !resp.status().is_success() {
        return Err(format!("换取 OIDC 令牌返回 HTTP {}", resp.status()));
    }
    let body: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| format!("解析 OIDC 令牌响应失败：{e}"))?;
    let tokens = build_token_set(&endpoints.userinfo, &body, None).await?;
    if tokens.sub.is_empty() {
        return Err("OIDC userinfo 未返回 sub，无法确定真实用户。".to_string());
    }
    set_tokens(&app, Some(tokens))?;
    // 设置页登录成功后同样通知启动门，主界面无需重启即可放行。
    let _ = app.emit("sso-state-changed", ());
    Ok(status())
}

#[tauri::command]
pub(crate) async fn sso_logout(app: AppHandle) -> Result<SsoStatus, String> {
    init(&app);
    let (config, id_token) = {
        let Ok(guard) = state().lock() else {
            return Ok(status());
        };
        (
            guard.config.clone(),
            guard.tokens.as_ref().map(|t| t.id_token.clone()).unwrap_or_default(),
        )
    };
    // 本地登录态先清，保证即使 IdP 不可达也能退出。
    set_tokens(&app, None)?;
    // 尽力通知 IdP 结束 SSO 会话（RP-Initiated Logout），失败忽略。
    if !id_token.is_empty() {
        if let Ok(endpoints) = discover(&config.issuer).await {
            if !endpoints.end_session.is_empty() {
                if let Ok(client) = http_client() {
                    let _ = client
                        .get(&endpoints.end_session)
                        .query(&[("id_token_hint", id_token.as_str())])
                        .send()
                        .await;
                }
            }
        }
    }
    // 通知前端启动门重新判定：退出后应立即回到登录页，而不是停留在主界面。
    let _ = app.emit("sso-state-changed", ());
    Ok(status())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_challenge_matches_rfc7636_vector() {
        // RFC 7636 Appendix B
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        assert_eq!(
            B64URL.encode(Sha256::digest(verifier.as_bytes())),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn percent_encoding_roundtrip() {
        let raw = "http://127.0.0.1:54321/oauth/callback?a=b c&d=+/=";
        assert_eq!(pct_decode(&pct_encode(raw)), raw);
    }

    #[test]
    fn callback_parser_extracts_code_and_state() {
        let line = "GET /oauth/callback?code=abc%2D123&state=xyz_456 HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n";
        let (code, state, error) = parse_callback(line);
        assert_eq!(code, "abc-123");
        assert_eq!(state, "xyz_456");
        assert!(error.is_empty());
    }

    #[test]
    fn callback_parser_reports_error() {
        let (code, _, error) = parse_callback("GET /oauth/callback?error=access_denied HTTP/1.1\r\n\r\n");
        assert!(code.is_empty());
        assert_eq!(error, "access_denied");
    }

    // ── 客户端内直登：与 IdP /password_login 的契约 ──

    #[test]
    fn password_login_form_carries_expected_fields() {
        let (redirect_uri, form) = build_password_login_form(
            "wall-harness-desk",
            "deskuser",
            "secret",
            "verifier-1",
            "state-1",
            "nonce-1",
        );
        let get = |k: &str| {
            form.iter()
                .find(|(key, _)| *key == k)
                .map(|(_, v)| v.as_str())
                .unwrap_or("")
        };

        assert_eq!(get("username"), "deskuser");
        assert_eq!(get("password"), "secret");
        assert_eq!(get("client_id"), "wall-harness-desk");
        assert_eq!(get("redirect_uri"), redirect_uri);
        assert_eq!(get("state"), "state-1");
        assert_eq!(get("nonce"), "nonce-1");
        // scope 必须包含 openid，否则 IdP 直接拒绝。
        assert!(get("scope").split(' ').any(|s| s == "openid"));
        // IdP 强制 PKCE S256。
        assert_eq!(get("code_challenge_method"), "S256");
        // code_challenge 必须是 verifier 的 SHA-256 base64url。
        assert_eq!(
            get("code_challenge"),
            B64URL.encode(Sha256::digest(b"verifier-1"))
        );
    }

    #[test]
    fn password_login_redirect_uri_is_registered_loopback() {
        let (redirect_uri, _) = build_password_login_form(
            "wall-harness-desk",
            "u",
            "p",
            "v",
            "s",
            "n",
        );
        // IdP 侧注册的是 http://127.0.0.1:{port}/oauth/callback，
        // 这里必须是同形态的回环地址，否则 redirect_uri 未注册会被拒。
        assert!(
            redirect_uri.starts_with("http://127.0.0.1:"),
            "redirect_uri 必须是回环地址：{redirect_uri}"
        );
        assert!(redirect_uri.ends_with(CALLBACK_PATH));
        assert!(redirect_uri.contains(&DIRECT_LOGIN_PORT.to_string()));
    }
}
