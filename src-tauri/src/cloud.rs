//! 云端客户端：以 HTTP 方式对接 dsh-manager（本地启动的 Spring Boot 服务，
//! 但流程按标准云端进行）。所有受保护接口使用 `Authorization: Bearer <token>`
//! 鉴权；统一响应体为 `ApiResult { code, message, data }`，`code == 0` 表示成功。
//!
//! 当前实现 C0 基础 + C2 更新发布说明（ReleaseController）。后续 C3/C4 直接在
//! 本模块的 `cloud_post` 封装上追加命令即可。

use crate::prelude::*;
use serde::de::DeserializeOwned;

const CLOUD_CONFIG_FILE: &str = "cloud.json";
const DEFAULT_BASE_URL: &str = "http://127.0.0.1:8080";
const DEFAULT_TOKEN: &str = "dsh-manager-token-2026";

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CloudConfig {
    #[serde(default = "default_base_url")]
    pub base_url: String,
    #[serde(default = "default_token")]
    pub token: String,
}

fn default_base_url() -> String {
    DEFAULT_BASE_URL.to_string()
}

fn default_token() -> String {
    DEFAULT_TOKEN.to_string()
}

impl Default for CloudConfig {
    fn default() -> Self {
        CloudConfig {
            base_url: DEFAULT_BASE_URL.to_string(),
            token: DEFAULT_TOKEN.to_string(),
        }
    }
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CloudConfigView {
    pub base_url: String,
    pub token: String,
}

#[derive(Serialize, Deserialize)]
struct ApiResult<T> {
    code: i32,
    #[serde(default)]
    message: String,
    data: Option<T>,
}

/// 与 dsh-manager `ReleaseNoteVO` 对齐的子集（camelCase 映射）。
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ReleaseNote {
    #[serde(default)]
    pub id: i64,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub release_date: Option<String>,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub latest: bool,
    #[serde(default)]
    pub new_flag: bool,
    #[serde(default)]
    pub content_md: String,
    #[serde(default)]
    pub content_html: String,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct ReleasePage {
    #[serde(default)]
    pub list: Vec<ReleaseNote>,
    #[serde(default)]
    pub total: i64,
    #[serde(default)]
    pub page: i32,
    #[serde(default)]
    pub size: i32,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CloudStatusView {
    pub reachable: bool,
    pub authed: bool,
    pub message: String,
    pub latest_version: Option<String>,
}

fn cloud_config_path(app: &AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_data_dir()
        .map(|p| p.join(CLOUD_CONFIG_FILE))
        .map_err(|e| format!("定位云端配置目录失败：{e}"))
}

pub(crate) fn load_cloud_config(app: &AppHandle) -> CloudConfig {
    let path = match cloud_config_path(app) {
        Ok(p) => p,
        Err(_) => return CloudConfig::default(),
    };
    match fs::read_to_string(&path) {
        Ok(s) => serde_json::from_str::<CloudConfig>(s.trim()).unwrap_or_default(),
        Err(_) => CloudConfig::default(),
    }
}

#[tauri::command]
pub(crate) fn get_cloud_config(app: AppHandle) -> CloudConfigView {
    let cfg = load_cloud_config(&app);
    CloudConfigView {
        base_url: cfg.base_url,
        token: cfg.token,
    }
}

#[tauri::command]
pub(crate) fn save_cloud_config(
    app: AppHandle,
    base_url: String,
    token: String,
) -> Result<CloudConfigView, String> {
    let base_url = base_url.trim();
    if base_url.is_empty() {
        return Err("云端地址不能为空。".to_string());
    }
    if !base_url
        .to_ascii_lowercase()
        .starts_with("http://")
        && !base_url.to_ascii_lowercase().starts_with("https://")
    {
        return Err("云端地址须以 http(s):// 开头。".to_string());
    }
    let cfg = CloudConfig {
        base_url: base_url.to_string(),
        token: token.trim().to_string(),
    };
    let path = cloud_config_path(&app)?;
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let json = serde_json::to_string_pretty(&cfg).map_err(|e| format!("序列化云端配置失败：{e}"))?;
    fs::write(&path, format!("{json}\n")).map_err(|e| format!("写入云端配置失败：{e}"))?;
    Ok(CloudConfigView {
        base_url: cfg.base_url,
        token: cfg.token,
    })
}

/// 通用 POST 封装：附加 Bearer 鉴权头，发送 JSON，解析 `ApiResult` 信封并返回 `data`。
async fn cloud_post<T: DeserializeOwned>(
    config: &CloudConfig,
    path: &str,
    body: serde_json::Value,
) -> Result<T, String> {
    let base = config.base_url.trim_end_matches('/');
    let url = format!("{base}{path}");
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .no_proxy()
        .build()
        .map_err(|e| format!("创建 HTTP 客户端失败：{e}"))?;
    let resp = client
        .post(&url)
        .header("Authorization", format!("Bearer {}", config.token))
        .header("Accept", "application/json")
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("请求云端失败（{url}）：{e}"))?;
    if !resp.status().is_success() {
        return Err(format!("云端返回 HTTP {}", resp.status()));
    }
    let api: ApiResult<T> = resp
        .json()
        .await
        .map_err(|e| format!("解析云端响应失败：{e}"))?;
    if api.code != 0 {
        return Err(api.message);
    }
    api.data.ok_or_else(|| "云端返回数据为空".to_string())
}

#[tauri::command]
pub(crate) async fn cloud_status(app: AppHandle) -> CloudStatusView {
    let cfg = load_cloud_config(&app);
    match cloud_post::<ReleaseNote>(&cfg, "/api/v1/client/release/latest", serde_json::json!({})).await {
        Ok(note) => CloudStatusView {
            reachable: true,
            authed: true,
            message: "已连接 dsh-manager".to_string(),
            latest_version: if note.version.is_empty() {
                None
            } else {
                Some(note.version)
            },
        },
        Err(e) => CloudStatusView {
            reachable: false,
            authed: false,
            message: e,
            latest_version: None,
        },
    }
}

#[tauri::command]
pub(crate) async fn cloud_release_latest(app: AppHandle) -> Result<ReleaseNote, String> {
    let cfg = load_cloud_config(&app);
    cloud_post::<ReleaseNote>(&cfg, "/api/v1/client/release/latest", serde_json::json!({})).await
}

#[tauri::command]
pub(crate) async fn cloud_release_list(
    app: AppHandle,
    page: i32,
    size: i32,
) -> Result<ReleasePage, String> {
    let cfg = load_cloud_config(&app);
    let body = serde_json::json!({ "page": page.max(1), "size": size.max(1).min(50) });
    cloud_post::<ReleasePage>(&cfg, "/api/v1/client/release/list", body).await
}
