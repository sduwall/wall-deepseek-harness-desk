#![allow(unused_imports)] // 兄弟模块 glob 导入属有意设计，未用到的不产生告警
use crate::prelude::*;

use crate::config::*;
use crate::models::*;
use crate::version::*;
use crate::util::*;
use crate::dsh::*;
use crate::runtime::*;
use crate::update::*;
use crate::window::*;
use crate::platform::*;
use crate::tray::*;

use std::sync::OnceLock;

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn macos_proxy_url_from_scutil(output: &str, scheme: &str) -> Option<String> {
    let prefix = if scheme.eq_ignore_ascii_case("https") {
        "HTTPS"
    } else {
        "HTTP"
    };
    let value = |key: &str| {
        output.lines().find_map(|line| {
            let (candidate, value) = line.trim().split_once(" : ")?;
            (candidate == key).then(|| value.trim())
        })
    };

    if value(&format!("{prefix}Enable"))? != "1" {
        return None;
    }
    let host = value(&format!("{prefix}Proxy"))?;
    let port = value(&format!("{prefix}Port"))?.parse::<u16>().ok()?;
    let host = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host.to_string()
    };
    Some(format!("http://{host}:{port}"))
}


#[cfg(target_os = "macos")]
pub(crate) fn macos_system_proxy_output() -> Option<String> {
    let output = hidden_command("/usr/sbin/scutil")
        .arg("--proxy")
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}


/// 把 reqwest 错误连同底层 cause 拼成一行可诊断文本。
///
/// reqwest 的 `Display` 只有 `error sending request for url (...)` 这一层，
/// 到底是 DNS 解析失败、代理连不上、还是 TLS 握手失败全被吞掉，用户和日志里都看不出
/// 根因。这里顺着 `source()` 链把每一层都接上，日志与状态行才「可行动」。
pub(crate) fn describe_request_error(error: &reqwest::Error) -> String {
    let mut text = error.to_string();
    let mut source: Option<&(dyn std::error::Error + 'static)> = std::error::Error::source(error);
    let mut depth = 0;
    while let Some(cause) = source {
        let cause_text = cause.to_string();
        if !cause_text.is_empty() && !text.contains(&cause_text) {
            text.push_str(" → ");
            text.push_str(&cause_text);
        }
        source = cause.source();
        depth += 1;
        if depth >= 6 {
            break;
        }
    }
    text
}


pub(crate) fn outbound_http_client(
    timeout: Duration,
    user_agent: &str,
    http1_only: bool,
) -> Result<reqwest::Client, reqwest::Error> {
    let mut builder = reqwest::Client::builder()
        .timeout(timeout)
        .user_agent(user_agent);
    if http1_only {
        builder = builder.http1_only();
    }

    // 测试期开关：设置环境变量 WHD_TEST_ACCEPT_INVALID_TLS 后允许 reqwest 接受自签
    // /无效证书，仅供本地 HTTPS 镜像的回退端到端测试使用。生产环境不设置该变量，
    // 默认仍执行完整的证书链与主机名校验，行为不变。
    if std::env::var("WHD_TEST_ACCEPT_INVALID_TLS").is_ok() {
        builder = builder.danger_accept_invalid_certs(true);
    }

    // 代理不再在这里逐个平台探测：统一由 `apply_proxy_env` 把结果写进
    // HTTP(S)_PROXY / NO_PROXY 环境变量，reqwest 建客户端时会自己读。
    // 这样「客户端自己的请求」和「npm / node 这类子进程」是同一份代理设置，
    // 不会再出现「界面能检查更新、但装内置 dsh 依旧直连」的不一致。
    builder.build()
}


/// 下载大文件（Node.js 安装包、更新包）专用客户端。
///
/// 不能用 `outbound_http_client` 那种「整个请求 300 秒」的总超时：它把响应体
/// 读取也算在内，几十 MB 的包在慢速链路上必然先被它掐断，而且 reqwest 会把它
/// 报成 `error decoding response body`（body 阶段超时），看日志完全看不出是超时。
/// 这里只限制「建连」和「两次收到数据之间的间隔」（由调用方逐块计时），
/// 只要数据还在流动就一直下完。
pub(crate) fn download_http_client(user_agent: &str) -> Result<reqwest::Client, reqwest::Error> {
    let mut builder = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(20))
        .user_agent(user_agent)
        .http1_only();
    if std::env::var("WHD_TEST_ACCEPT_INVALID_TLS").is_ok() {
        builder = builder.danger_accept_invalid_certs(true);
    }
    builder.build()
}


// ---------------------------------------------------------------------------
// 客户端出网代理配置（设置 → 高级 → 客户端代理）
// ---------------------------------------------------------------------------


const PROXY_ENV_KEYS: [&str; 6] = [
    "HTTP_PROXY",
    "http_proxy",
    "HTTPS_PROXY",
    "https_proxy",
    "ALL_PROXY",
    "all_proxy",
];


fn proxy_config_cache() -> &'static Mutex<Option<ProxyConfig>> {
    static CACHE: OnceLock<Mutex<Option<ProxyConfig>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(None))
}


pub(crate) fn proxy_config_path(app: &AppHandle) -> Option<PathBuf> {
    app.path()
        .app_data_dir()
        .ok()
        .map(|dir| dir.join(PROXY_CONFIG_FILE))
}


fn sanitize_proxy_config(mut config: ProxyConfig) -> ProxyConfig {
    config.url = config.url.trim().to_string();
    config
}


/// 读取代理配置：优先内存缓存，其次 `proxy.json`，都没有则「跟随系统」。
pub(crate) fn load_proxy_config(app: &AppHandle) -> ProxyConfig {
    if let Ok(guard) = proxy_config_cache().lock() {
        if let Some(config) = guard.as_ref() {
            return config.clone();
        }
    }
    let config = proxy_config_path(app)
        .and_then(|path| fs::read_to_string(path).ok())
        .and_then(|text| serde_json::from_str::<ProxyConfig>(text.trim()).ok())
        .map(sanitize_proxy_config)
        .unwrap_or_default();
    if let Ok(mut guard) = proxy_config_cache().lock() {
        *guard = Some(config.clone());
    }
    config
}


fn validate_proxy_url(url: &str) -> Result<(), String> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return Err("请填写代理地址，例如 http://127.0.0.1:7890。".to_string());
    }
    let lower = trimmed.to_ascii_lowercase();
    if !lower.starts_with("http://") && !lower.starts_with("https://") {
        return Err("代理地址要以 http:// 或 https:// 开头，例如 http://127.0.0.1:7890。".to_string());
    }
    let rest = trimmed
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or_default();
    if rest.trim_matches('/').is_empty() {
        return Err("代理地址缺少主机和端口，例如 http://127.0.0.1:7890。".to_string());
    }
    Ok(())
}


pub(crate) fn save_proxy_config(app: &AppHandle, config: &ProxyConfig) -> Result<ProxyConfig, String> {
    let config = sanitize_proxy_config(config.clone());
    if config.mode == ProxyMode::Custom {
        validate_proxy_url(&config.url)?;
    }
    let path = proxy_config_path(app).ok_or_else(|| "定位代理配置目录失败。".to_string())?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| format!("创建配置目录失败：{error}"))?;
    }
    let json = serde_json::to_string_pretty(&config)
        .map_err(|error| format!("序列化代理配置失败：{error}"))?;
    fs::write(&path, format!("{json}\n")).map_err(|error| format!("写入代理配置失败：{error}"))?;
    if let Ok(mut guard) = proxy_config_cache().lock() {
        *guard = Some(config.clone());
    }
    Ok(config)
}


/// 系统代理地址：Windows 读注册表 Internet Settings，macOS 读 scutil，
/// 其它平台沿用环境变量（没有系统级 API 可用）。
#[cfg(windows)]
fn windows_registry_value(name: &str) -> Option<String> {
    const KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings";
    let output = hidden_command("reg")
        .args(["query", KEY, "/v", name])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    // 行形如：    ProxyEnable    REG_DWORD    0x1
    text.lines().find_map(|line| {
        let mut parts = line.split_whitespace();
        if parts.next()? != name {
            return None;
        }
        parts.last().map(|value| value.trim().to_string())
    })
}


#[cfg(windows)]
fn windows_system_proxy_url() -> Option<String> {
    let enabled = windows_registry_value("ProxyEnable")?;
    let enabled = enabled.trim();
    if enabled != "0x1" && enabled != "1" {
        return None;
    }
    let server = windows_registry_value("ProxyServer")?;
    // ProxyServer 可能是 `127.0.0.1:7890`，也可能是 `http=…;https=…` 的列表。
    let entry = server
        .split(';')
        .find_map(|part| {
            let (scheme, value) = part.split_once('=')?;
            (scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
                .then(|| value.trim().to_string())
        })
        .unwrap_or_else(|| server.trim().to_string());
    if entry.is_empty() {
        return None;
    }
    Some(if entry.contains("://") {
        entry
    } else {
        format!("http://{entry}")
    })
}


fn env_proxy_url() -> Option<String> {
    for key in ["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy", "HTTP_PROXY", "http_proxy"] {
        if let Ok(value) = std::env::var(key) {
            let value = value.trim();
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
    }
    None
}


pub(crate) fn system_proxy_url() -> Option<String> {
    #[cfg(windows)]
    {
        windows_system_proxy_url().or_else(env_proxy_url)
    }
    #[cfg(target_os = "macos")]
    {
        macos_system_proxy_output()
            .and_then(|settings| {
                macos_proxy_url_from_scutil(&settings, "https")
                    .or_else(|| macos_proxy_url_from_scutil(&settings, "http"))
            })
            .or_else(env_proxy_url)
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        env_proxy_url()
    }
}


/// 当前配置实际生效的代理地址；`None` 表示直连。
pub(crate) fn effective_proxy_url(config: &ProxyConfig) -> Option<String> {
    match config.mode {
        ProxyMode::Off => None,
        ProxyMode::Custom => {
            let url = config.url.trim();
            (!url.is_empty()).then(|| url.to_string())
        }
        ProxyMode::System => system_proxy_url(),
    }
}


/// 把代理写进进程环境变量：reqwest 建客户端时自动读取，npm / node 等子进程
/// 直接继承，一处设置覆盖所有出网点。`off` 模式会清掉继承来的代理变量，
/// 否则「选了直连」仍然会被系统环境变量偷偷代理。
pub(crate) fn apply_proxy_env(config: &ProxyConfig) {
    let proxy = effective_proxy_url(config);
    match proxy {
        Some(url) => {
            for key in PROXY_ENV_KEYS {
                std::env::set_var(key, &url);
            }
            let no_proxy = match std::env::var("NO_PROXY") {
                Ok(existing) if !existing.trim().is_empty() => {
                    format!("{PROXY_NO_PROXY},{existing}")
                }
                _ => PROXY_NO_PROXY.to_string(),
            };
            for key in ["NO_PROXY", "no_proxy"] {
                std::env::set_var(key, &no_proxy);
            }
        }
        None if config.mode == ProxyMode::Off => {
            for key in PROXY_ENV_KEYS {
                std::env::remove_var(key);
            }
        }
        None => {}
    }
}


/// 启动时调用（放在其它模块发起出网请求之前）：按已保存的配置铺好环境变量。
pub(crate) fn init_proxy_config(app: &AppHandle) {
    let config = load_proxy_config(app);
    apply_proxy_env(&config);
}


#[tauri::command]
pub(crate) fn get_proxy_config(app: AppHandle) -> ProxyConfig {
    load_proxy_config(&app)
}


/// 保存代理配置并立即生效（新发起的请求与新拉起的子进程）。
/// 已经在跑的连接/进程不会改道，所以保存后提示用户重启运行时更稳妥。
#[tauri::command]
pub(crate) fn set_proxy_config(app: AppHandle, config: ProxyConfig) -> Result<ProxyConfig, String> {
    let saved = save_proxy_config(&app, &config)?;
    apply_proxy_env(&saved);
    Ok(saved)
}