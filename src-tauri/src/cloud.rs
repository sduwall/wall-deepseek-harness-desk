//! 云端客户端：以 HTTP 方式对接 dsh-manager（本地启动的 Spring Boot 服务，
//! 但流程按标准云端进行）。所有受保护接口使用 `Authorization: Bearer <access_token>`
//! 鉴权，令牌来自标准 OIDC 单点登录（`sso.rs`），`cloud.json` 不再保存任何凭据；
//! 统一响应体为 `ApiResult { code, message, data }`，`code == 0` 表示成功。
//!
//! 当前实现：C0 基础 + C2 更新发布说明（ReleaseController）+ C4 遥测
//! （session 上报 / track 批量埋点 / track 配置拉取）。C1/C3 后续在此模块的
//! `cloud_post`/`cloud_get` 封装上追加即可。

use crate::prelude::*;
use chrono;
use network_interface::{NetworkInterface, NetworkInterfaceConfig};
use ring::rand::SecureRandom;
use serde::de::DeserializeOwned;
use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

const CLOUD_CONFIG_FILE: &str = "cloud.json";
const DEFAULT_BASE_URL: &str = "http://127.0.0.1:8080";
const APP_ID: &str = "WallHarnessDesk";

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CloudConfig {
    #[serde(default = "default_base_url")]
    pub base_url: String,
    /// 运行时由 OIDC 单点登录注入的 access_token：绝不序列化到 `cloud.json`，
    /// 也不随配置云同步上传。旧版本 `cloud.json` 里残留的 token 字段会被忽略。
    #[serde(skip)]
    pub token: String,
    /// 是否向云端上报匿名使用遥测（启动/心跳/崩溃）。默认开启，可在设置中关闭。
    #[serde(default = "default_true")]
    pub telemetry_enabled: bool,
    /// 是否上报「会话在线」（LOGIN / HEARTBEAT / CLOSE）到 dsh-manager。默认开启。
    ///
    /// <p>与 `telemetry_enabled` 刻意拆开：会话上报进的是自建管控端的在线台账
    /// （按 MAC 归台、算在线时长），`/api/v1/track` 埋点进的是产品数据分析；
    /// 两者的开关诉求完全不同。典型场景是「已经在 DSH 里装了 dsh-client-info 插件，
    /// 由插件按 dsh 生命周期上报」——此时必须单独关掉客户端这一路，
    /// 否则同一台机器会同时出现两条在线会话，且埋点链路不该被牵连。
    #[serde(default = "default_true")]
    pub session_report_enabled: bool,
    /// 本地安装插件/技能成功后是否把安装包上传到管控端（便于管理员共享给他人）。
    ///
    /// <p>默认开启；关掉后本地照常安装，只是管控端没有这条记录，也就无法被共享。
    #[serde(default = "default_true")]
    pub local_install_upload_enabled: bool,
    /// 上报能力事件时携带的用户 ID（留空则由本机用户名 + clientId 自动生成）。
    #[serde(default)]
    pub user_id: String,
    /// 上报能力事件时携带的用户名称（留空则取本机登录用户名）。
    #[serde(default)]
    pub user_name: String,
}

fn default_base_url() -> String {
    DEFAULT_BASE_URL.to_string()
}

fn default_true() -> bool {
    true
}

impl Default for CloudConfig {
    fn default() -> Self {
        CloudConfig {
            base_url: DEFAULT_BASE_URL.to_string(),
            token: String::new(),
            telemetry_enabled: true,
            session_report_enabled: true,
            local_install_upload_enabled: true,
            user_id: String::new(),
            user_name: String::new(),
        }
    }
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CloudConfigView {
    pub base_url: String,
    pub token: String,
    pub telemetry_enabled: bool,
    /// 会话上报（LOGIN / HEARTBEAT / CLOSE）开关，与埋点开关相互独立。
    pub session_report_enabled: bool,
    /// 本地安装后是否上传安装包到管控端（关掉则无法被管理员共享）。
    pub local_install_upload_enabled: bool,
    /// 配置里显式填写的用户 ID / 名称（空串表示走自动采集）。
    pub user_id: String,
    pub user_name: String,
    /// 本机自动识别到的登录用户名，供设置页展示「留空则使用 XXX」。
    pub detected_user_name: String,
}

#[derive(Serialize, Deserialize)]
struct ApiResult<T> {
    code: i32,
    #[serde(default)]
    message: String,
    data: Option<T>,
}

/// 反馈截图的预览数据：图片 MIME + base64 正文，供前端组装 Blob URL 预览。
///
/// <p>与上传方向对称（上传也是 base64 而非文件路径）：Tauri WebView 不能可靠加载
/// 本地 `file://`（Windows 上还会因 `file://C:/...` 少一个斜杠被解析成错误主机），
/// 因此下载侧也不落盘走文件协议，直接把图片字节以 base64 回传给前端。
#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FeedbackAttachmentPayload {
    /// 图片 MIME（image/png 等，已过白名单）
    pub mime: String,
    /// 图片字节的 base64 编码（不含 data: 前缀）
    pub base64: String,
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

/// dsh-manager `/api/v1/track/config` 返回（仅用需要的字段，未知字段忽略）。
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub(crate) struct TrackConfigView {
    pub enabled: Option<bool>,
    pub sample_rate: f64,
}

/// 单条埋点事件的输入（服务端要求 `entryDetail.messageId` 作为幂等键）。
#[derive(Clone, Debug, Default)]
pub(crate) struct TrackEventInput {
    pub entry_key: String,
    pub message_id: String,
    pub extra: HashMap<String, serde_json::Value>,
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
    let mut cfg = match fs::read_to_string(&path) {
        Ok(s) => serde_json::from_str::<CloudConfig>(s.trim()).unwrap_or_default(),
        Err(_) => CloudConfig::default(),
    };
    // 一次性切换：不再有共享静态 token。令牌只从 OIDC 登录态取（未登录为空串，
    // 云端会返回 40101，前端据此引导用户去「统一身份认证」登录）。
    cfg.token = crate::sso::access_token();
    // 遥测/能力上报一律使用真实用户；未登录时回退本机自动采集（compose_user 兜底）。
    if let Some((sub, name)) = crate::sso::current_user() {
        cfg.user_id = sub;
        if !name.trim().is_empty() {
            cfg.user_name = name;
        }
    }
    cfg
}

fn write_cloud_config(app: &AppHandle, cfg: &CloudConfig) -> Result<(), String> {
    let path = cloud_config_path(app)?;
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let json = serde_json::to_string_pretty(cfg).map_err(|e| format!("序列化云端配置失败：{e}"))?;
    fs::write(&path, format!("{json}\n")).map_err(|e| format!("写入云端配置失败：{e}"))
}

/// 统一构造对外视图，避免 get / save / 遥测开关三处字段漏同步。
fn cloud_config_view(cfg: &CloudConfig) -> CloudConfigView {
    CloudConfigView {
        base_url: cfg.base_url.clone(),
        // 令牌由 OIDC 登录态托管，视图里不回传任何凭据（旧前端的 token 输入框已移除）。
        token: String::new(),
        telemetry_enabled: cfg.telemetry_enabled,
        session_report_enabled: cfg.session_report_enabled,
        local_install_upload_enabled: cfg.local_install_upload_enabled,
        user_id: cfg.user_id.clone(),
        user_name: cfg.user_name.clone(),
        detected_user_name: local_user_name(),
    }
}

#[tauri::command]
pub(crate) fn get_cloud_config(app: AppHandle) -> CloudConfigView {
    cloud_config_view(&load_cloud_config(&app))
}

#[tauri::command]
pub(crate) fn save_cloud_config(app: AppHandle, base_url: String) -> Result<CloudConfigView, String> {
    let base_url = base_url.trim();
    if base_url.is_empty() {
        return Err("云端地址不能为空。".to_string());
    }
    if !base_url.to_ascii_lowercase().starts_with("http://")
        && !base_url.to_ascii_lowercase().starts_with("https://")
    {
        return Err("云端地址须以 http(s):// 开头。".to_string());
    }
    // 身份信息由 OIDC 托管：忽略前端可能残留的 token/userId/userName 参数，
    // 只持久化云端地址与遥测开关，杜绝静态凭据重新落盘。
    let mut cfg = load_cloud_config(&app);
    cfg.base_url = base_url.to_string();
    cfg.token.clear();
    cfg.user_id.clear();
    cfg.user_name.clear();
    write_cloud_config(&app, &cfg)?;
    // 返回值仍带上当前登录态视图，供设置页即时展示。
    Ok(cloud_config_view(&load_cloud_config(&app)))
}

/// 设置遥测开关并落盘（与 save_cloud_config 共用同一份云端配置）。
#[tauri::command]
pub(crate) fn set_telemetry_enabled(app: AppHandle, enabled: bool) -> Result<CloudConfigView, String> {
    let mut cfg = load_cloud_config(&app);
    cfg.telemetry_enabled = enabled;
    write_cloud_config(&app, &cfg)?;
    Ok(cloud_config_view(&cfg))
}

/// 设置「会话上报」开关并落盘。
///
/// <p>只影响 LOGIN / HEARTBEAT / CLOSE 这条会话链路，`/api/v1/track` 埋点由
/// `set_telemetry_enabled` 单独控制——两者拆开就是为了「关掉在线台账但不丢埋点」。
#[tauri::command]
pub(crate) fn set_session_report_enabled(
    app: AppHandle,
    enabled: bool,
) -> Result<CloudConfigView, String> {
    let mut cfg = load_cloud_config(&app);
    cfg.session_report_enabled = enabled;
    write_cloud_config(&app, &cfg)?;
    Ok(cloud_config_view(&cfg))
}

/// 设置「本地安装后上传安装包」开关并落盘。
///
/// <p>关掉不影响本地安装：包只在用户机器上，管控端没有记录，也就无法被管理员共享。
#[tauri::command]
pub(crate) fn set_local_install_upload_enabled(
    app: AppHandle,
    enabled: bool,
) -> Result<CloudConfigView, String> {
    let mut cfg = load_cloud_config(&app);
    cfg.local_install_upload_enabled = enabled;
    write_cloud_config(&app, &cfg)?;
    Ok(cloud_config_view(&cfg))
}

/// 把本机安装的插件/技能登记到管控端（管理员共享的前提）。
///
/// <p>失败不返回「致命」错误给安装流程：调用方负责提示「已本地安装，但上传失败」。
/// 端点落在 `/api/v1/capability/local/upload`，因此也走能力通道的路径白名单约束。
#[tauri::command]
pub(crate) async fn upload_local_capability(
    app: AppHandle,
    cap_type: String,
    name: String,
    version: String,
    description: String,
    file_path: String,
) -> Result<serde_json::Value, String> {
    upload_local_capability_inner(app, cap_type, name, version, description, file_path, true).await
}

/// 上传安装包的实现体。
///
/// <p>`queue_on_failure = true`（用户安装路径）时，只要失败原因属于「管控端暂时连不上」，
/// 就把安装包复制进待补报目录并排队，安装流程照常结束、用户可继续使用；等后台补报任务
/// 发现管控端恢复后自动重传。补报阶段自己调用时传 `false`，避免同一条目反复复制自己。
pub(crate) async fn upload_local_capability_inner(
    app: AppHandle,
    cap_type: String,
    name: String,
    version: String,
    description: String,
    file_path: String,
    queue_on_failure: bool,
) -> Result<serde_json::Value, String> {
    let cfg = load_cloud_config(&app);
    if !cfg.local_install_upload_enabled {
        return Err("已关闭「安装后上传安装包」，未上传到管控端".to_string());
    }
    if cfg.base_url.trim().is_empty() {
        return Err("云端地址未配置".to_string());
    }
    if cfg.token.trim().is_empty() {
        return Err("未登录统一身份认证，无法上传安装包".to_string());
    }
    let path = std::path::Path::new(&file_path);
    if !path.is_file() {
        return Err(format!("安装包不存在：{file_path}"));
    }
    let bytes = fs::read(path).map_err(|e| format!("读取安装包失败：{e}"))?;
    if bytes.is_empty() {
        return Err("安装包为空".to_string());
    }
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "package.tgz".to_string());
    let part = reqwest::multipart::Part::bytes(bytes)
        .file_name(file_name)
        .mime_str("application/octet-stream")
        .map_err(|e| format!("构造上传内容失败：{e}"))?;
    let form = reqwest::multipart::Form::new()
        .text("capType", cap_type.clone())
        .text("name", name.clone())
        .text("version", version.clone())
        .text("description", description.clone())
        .text("clientId", local_client_id(&app))
        .part("file", part);
    let base = cfg.base_url.trim_end_matches('/');
    let url = format!("{base}/api/v1/capability/local/upload");
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(120))
        .no_proxy()
        .build()
        .map_err(|e| format!("创建 HTTP 客户端失败：{e}"))?;
    let resp = client
        .post(&url)
        .header("Authorization", format!("Bearer {}", cfg.token))
        .header("Accept", "application/json")
        .multipart(form)
        .send()
        .await;
    let resp = match resp {
        Ok(resp) => resp,
        Err(error) => {
            // 连接层失败（管控端没起来 / 端口不通 / 网络断开）：本地安装已经成功，
            // 这里只负责排队 + 留痕，绝不把用户的安装流程判失败。
            let message = format!("上传安装包失败（{url}）：{error}");
            let suffix = if queue_on_failure {
                queue_local_upload(&app, &cap_type, &name, &version, &description, path)
            } else {
                String::new()
            };
            return Err(format!("{message}{suffix}"));
        }
    };
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        let reason = api_message_from_body(&body)
            .map(|m| format!("：{m}"))
            .unwrap_or_default();
        let message = format!("管控端返回 HTTP {status}{reason}");
        // 5xx 属于「暂时性」，值得排队重试；4xx 是我们自己发错了，重试没有意义。
        let suffix = if queue_on_failure && crate::report_queue::is_offline_error(&message) {
            queue_local_upload(&app, &cap_type, &name, &version, &description, path)
        } else {
            String::new()
        };
        crate::report_queue::client_log(
            &app,
            "WARN",
            &format!("上报本地能力 {cap_type}/{name} 失败：{message}"),
        );
        return Err(format!("{message}{suffix}"));
    }
    let api: ApiResult<serde_json::Value> = serde_json::from_str(&body)
        .map_err(|e| format!("解析管控端响应失败：{e}"))?;
    Ok(unwrap_api_result(api)?.unwrap_or(serde_json::Value::Null))
}

/// 把待上传的安装包登记进离线补报队列，返回给用户看的补充说明（失败时为空串）。
fn queue_local_upload(
    app: &AppHandle,
    cap_type: &str,
    name: &str,
    version: &str,
    description: &str,
    source: &Path,
) -> String {
    let Some(staged) = crate::report_queue::stage_pending_upload(app, source) else {
        crate::report_queue::client_log(
            app,
            "ERROR",
            &format!("管控端不可达且无法暂存安装包，本次上报丢失：{cap_type}/{name}"),
        );
        return "；管控端不可达，且安装包暂存失败，本次上报未能排队".to_string();
    };
    crate::report_queue::enqueue(
        app,
        crate::report_queue::PendingReport::upload(
            cap_type.to_string(),
            name.to_string(),
            version.to_string(),
            description.to_string(),
            staged.to_string_lossy().to_string(),
        ),
    );
    "；已加入待补报队列，管控端恢复后自动补报".to_string()
}

/// 下载别人共享给本机/本人的本地能力包，返回本地缓存路径（前端再按 file: 安装）。
#[tauri::command]
pub(crate) async fn download_local_capability(
    app: AppHandle,
    cap_uid: String,
    name: String,
    client_id: Option<String>,
    profile: Option<String>,
    workspace: Option<String>,
) -> Result<String, String> {
    if cap_uid.trim().is_empty() {
        return Err("能力标识不能为空".to_string());
    }
    let cfg = load_cloud_config(&app);
    if cfg.base_url.trim().is_empty() {
        return Err("云端地址未配置".to_string());
    }
    let base = cfg.base_url.trim_end_matches('/');
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(120))
        .no_proxy()
        .build()
        .map_err(|e| format!("创建 HTTP 客户端失败：{e}"))?;
    // 共享判定要「给谁 + 在哪」同时命中：把本机标识与当前 profile/工作台一起带上，
    // 缺一个后端就会按「没命中共享」拒绝，避免越权下载。
    let mut req = client
        .get(format!("{base}/api/v1/capability/local/{cap_uid}/download"))
        .header("Authorization", format!("Bearer {}", cfg.token))
        .header("Accept", "application/octet-stream");
    let client_id = client_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| local_client_id(&app));
    req = req.query(&[("clientId", client_id.as_str())]);
    if let Some(v) = profile.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        req = req.query(&[("profile", v)]);
    }
    if let Some(v) = workspace.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        req = req.query(&[("workspace", v)]);
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format!("请求云端失败（{base}）：{e}"))?;
    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        if let Ok(api) = serde_json::from_str::<ApiResult<serde_json::Value>>(&body) {
            if !api.message.is_empty() {
                return Err(api.message);
            }
        }
        return Err(format!("云端返回 HTTP {status}"));
    }
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| format!("读取安装包失败：{e}"))?;
    if bytes.is_empty() {
        return Err("下载的安装包为空".to_string());
    }
    let dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("定位缓存目录失败：{e}"))?
        .join("local_capability_cache");
    fs::create_dir_all(&dir).map_err(|e| format!("创建缓存目录失败：{e}"))?;
    let safe_name = {
        let raw = if name.trim().is_empty() { cap_uid.as_str() } else { name.trim() };
        raw.chars()
            .map(|c| {
                if c.is_alphanumeric() || c == '-' || c == '_' || c == '.' || c == '@' {
                    c
                } else {
                    '_'
                }
            })
            .collect::<String>()
    };
    let path = dir.join(format!("{safe_name}.tgz"));
    fs::write(&path, &bytes).map_err(|e| format!("写入安装包失败：{e}"))?;
    Ok(path.to_string_lossy().to_string())
}

/// 通用能力分析 GET（仅允许 `/api/v1/capability` 前缀，防止泛型命令越权访问其他端点）。
/// 返回原始 JSON，由前端按各接口结构解析。
#[tauri::command]
pub(crate) async fn cloud_capability_get(
    app: AppHandle,
    path: String,
    query: Vec<(String, String)>,
) -> Result<serde_json::Value, String> {
    if !path.starts_with("/api/v1/capability") {
        return Err(format!("非法的能力分析路径：{path}"));
    }
    let cfg = load_cloud_config(&app);
    if cfg.base_url.trim().is_empty() {
        return Err("云端地址未配置".to_string());
    }
    let q: Vec<(&str, &str)> = query.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    cloud_get::<serde_json::Value>(&cfg, &path, &q).await
}

/// 通用能力上报 POST（仅允许 `/api/v1/capability/upload` 前缀）。
/// 自动注入 `clientId`/`clientIp`（后端必填）及 `clientMac`/`deviceId`（展示与迁移用），其余字段由调用方给出。
#[tauri::command]
pub(crate) async fn cloud_capability_upload(
    app: AppHandle,
    path: String,
    body: serde_json::Value,
) -> Result<(), String> {
    if !path.starts_with("/api/v1/capability/upload") {
        return Err(format!("非法的能力上报路径：{path}"));
    }
    let cfg = load_cloud_config(&app);
    if cfg.base_url.trim().is_empty() {
        return Err("云端地址未配置".to_string());
    }
    // 所有能力上报（快照 / 安装 / 调用）统一补齐机器与用户上下文。
    // profile 由前端按当前激活的 dsh Profile 显式传入，这里不做猜测。
    let (user_id, user_name) = effective_user(&app, &cfg);
    let mut body = body;
    if let Some(obj) = body.as_object_mut() {
        obj.entry("clientId")
            .or_insert_with(|| serde_json::Value::String(local_client_id(&app)));
        // clientMac 与 clientId 同源；单独上报是为了管控端「设备」列与历史迁移。
        obj.entry("clientMac")
            .or_insert_with(|| serde_json::Value::String(local_client_mac()));
        // deviceId 是持久化设备 ID：clientId 回退 MAC 后，用它把此前 dev- 开头的
        // 历史快照合并回 MAC，避免同一台机器在管控端留下两行。
        obj.entry("deviceId")
            .or_insert_with(|| serde_json::Value::String(device_id(&app)));
        obj.entry("clientIp")
            .or_insert_with(|| serde_json::Value::String(local_client_ip(&app)));
        obj.entry("userId")
            .or_insert_with(|| serde_json::Value::String(user_id.clone()));
        obj.entry("userName")
            .or_insert_with(|| serde_json::Value::String(user_name.clone()));
    }
    // /capability/upload/* 服务端只回 ApiResult.success()（data 为 null），
    // 必须用容忍空 data 的封装；用 cloud_post 会把成功上报误判成「云端返回数据为空」。
    cloud_post_optional::<serde_json::Value>(&cfg, &path, body)
        .await
        .map(|_| ())
}

/// 通知中心只读接口（仅允许 `/api/v1/notice/` 前缀）。
///
/// 客户端不持有管控端菜单权限，通知由后端按 `ALL / USER(sub) / CLIENT(clientId)`
/// 过滤，所以这里只限制路径前缀，并统一补上 `clientId`，让「发给本机」的通知
/// 在未登录时也能落到这台设备上。
#[tauri::command]
pub(crate) async fn cloud_notice_get(
    app: AppHandle,
    path: String,
    query: Vec<(String, String)>,
) -> Result<serde_json::Value, String> {
    if !path.starts_with("/api/v1/notice/") {
        return Err(format!("非法的通知接口路径：{path}"));
    }
    let cfg = load_cloud_config(&app);
    if cfg.base_url.trim().is_empty() {
        return Err("云端地址未配置".to_string());
    }
    let mut query = query;
    if !query.iter().any(|(k, _)| k == "clientId") {
        query.push(("clientId".to_string(), local_client_id(&app)));
    }
    // 前端拿不到上下文时会带一个空 clientId 过来：这里兜底补本机标识，
    // 否则后端按「没带」处理，客户端已读会被记成管控端账号，台数永远是 0。
    fill_blank_client_id(&mut query, &app);
    let q: Vec<(&str, &str)> = query.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    cloud_get::<serde_json::Value>(&cfg, &path, &q).await
}

/// 通知已读回写（POST，仅允许 `/api/v1/notice/read` 前缀）。
///
/// 已读状态按 reader 分开存：客户端标已读不会影响用户在管控端网页上的未读，
/// 反之亦然。接口返回 `data` 可能为 null（单条已读）或数字（全部已读条数），
/// 因此用 `cloud_post_optional` 容忍空 data。
#[tauri::command]
pub(crate) async fn cloud_notice_post(
    app: AppHandle,
    path: String,
    query: Vec<(String, String)>,
    body: serde_json::Value,
) -> Result<serde_json::Value, String> {
    if !path.starts_with("/api/v1/notice/read") {
        return Err(format!("非法的通知回写路径：{path}"));
    }
    let cfg = load_cloud_config(&app);
    if cfg.base_url.trim().is_empty() {
        return Err("云端地址未配置".to_string());
    }
    let mut query = query;
    // 已读 reader：后端以 query 参数 clientId 区分「本机已读」与「账号网页已读」。
    if !query.iter().any(|(k, _)| k == "clientId") {
        query.push(("clientId".to_string(), local_client_id(&app)));
    }
    fill_blank_client_id(&mut query, &app);
    let q: Vec<(&str, &str)> = query.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let url = build_cloud_url(&cfg.base_url, &path, &q)?;
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .no_proxy()
        .build()
        .map_err(|e| format!("创建 HTTP 客户端失败：{e}"))?;
    let resp = client
        .post(url.clone())
        .header("Authorization", format!("Bearer {}", cfg.token))
        .header("Accept", "application/json")
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("请求云端失败（{url}）：{e}"))?;
    if !resp.status().is_success() {
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        let reason = api_message_from_body(&text)
            .map(|m| format!("：{m}"))
            .unwrap_or_default();
        return Err(format!("云端返回 HTTP {status}{reason}"));
    }
    let api: ApiResult<serde_json::Value> = resp
        .json()
        .await
        .map_err(|e| format!("解析云端响应失败：{e}"))?;
    // data 可能是 null（单条已读）或数字（全部已读条数），统一透传给前端。
    Ok(unwrap_api_result(api)?.unwrap_or(serde_json::Value::Null))
}

/// 版本修正工单只读查询（仅允许 `/api/v1/compat/fix-request` 前缀）。
///
/// 客户端段接口不做 OIDC 鉴权（按 clientId 认设备），用于在配方导入结果 / 工作台
/// 面板里显示「已上报 · 待审核 / 已生效 / 已驳回」，并拿到 id 供撤单使用。
pub(crate) async fn cloud_compat_ticket(
    app: &AppHandle,
    target_type: &str,
    target_code: &str,
) -> Option<crate::compat::CompatFixTicket> {
    const PREFIX: &str = "/api/v1/compat/fix-request";
    let target_code = target_code.trim();
    if target_code.is_empty() {
        return None;
    }
    let path = format!("{PREFIX}/mine");
    if !path.starts_with(PREFIX) {
        return None;
    }
    let cfg = load_cloud_config(app);
    if cfg.base_url.trim().is_empty() {
        return None;
    }
    cloud_get_optional::<crate::compat::CompatFixTicket>(
        &cfg,
        &path,
        &[("targetType", target_type), ("targetCode", target_code)],
    )
    .await
    .ok()
    .flatten()
}

/// 本机上报过的版本修正工单（分页，仅允许 `/api/v1/compat/fix-request` 前缀）。
///
/// <p>客户端「我的版本修正工单」面板的数据源。`clientId` 走 query，服务端按
/// `tbl_compat_fix_reporter` 认「本机参与上报过哪些单」，所以合并工单也能看到。
pub(crate) async fn cloud_compat_mine(
    app: &AppHandle,
    page: u32,
    size: u32,
    status: Option<&str>,
) -> Result<crate::compat::CompatFixTicketPage, String> {
    const PREFIX: &str = "/api/v1/compat/fix-request";
    let path = format!("{PREFIX}/mine/page");
    if !path.starts_with(PREFIX) {
        return Err(format!("非法的版本修正接口路径：{path}"));
    }
    let cfg = load_cloud_config(app);
    if cfg.base_url.trim().is_empty() {
        return Err("云端地址未配置，无法查询工单。".to_string());
    }
    let client_id = local_client_id(app);
    let page_s = page.max(1).to_string();
    let size_s = size.clamp(1, 100).to_string();
    let status_s = status.unwrap_or("").trim().to_string();
    let mut query: Vec<(&str, &str)> = vec![
        ("clientId", client_id.as_str()),
        ("page", page_s.as_str()),
        ("size", size_s.as_str()),
    ];
    if !status_s.is_empty() && !"ALL".eq_ignore_ascii_case(&status_s) {
        query.push(("status", status_s.as_str()));
    }
    cloud_get_optional::<crate::compat::CompatFixTicketPage>(&cfg, &path, &query)
        .await?
        .ok_or_else(|| "云端没有返回工单数据".to_string())
}

/// 客户端界面策略（分页档位），路径只允许 `/api/v1/client/ui-policy`。
///
/// <p>分页候选档位由管控端「通用配置」维护，客户端只读；失败返回 `None`，由前端退回本地默认。
pub(crate) async fn cloud_ui_policy(app: &AppHandle) -> Option<crate::ui_policy::UiPolicy> {
    const PATH: &str = "/api/v1/client/ui-policy";
    let cfg = load_cloud_config(app);
    if cfg.base_url.trim().is_empty() {
        return None;
    }
    cloud_get_optional::<crate::ui_policy::UiPolicy>(&cfg, PATH, &[])
        .await
        .ok()
        .flatten()
}

/// 版本修正工单撤单（仅允许 `/api/v1/compat/fix-request` 前缀）。
///
/// 只有 PENDING 能撤（服务端状态机校验）；撤单后管理员待办里不再出现这张单。
/// `clientId` 走 query，与后端 `withdraw(id, clientId)` 的签名对齐，留作轨迹里的操作者。
pub(crate) async fn cloud_compat_withdraw(
    app: &AppHandle,
    id: i64,
) -> Result<crate::compat::CompatFixTicket, String> {
    const PREFIX: &str = "/api/v1/compat/fix-request";
    if id <= 0 {
        return Err("工单 id 不合法".to_string());
    }
    let cfg = load_cloud_config(app);
    if cfg.base_url.trim().is_empty() {
        return Err("云端地址未配置，无法撤回。".to_string());
    }
    let path = format!("{PREFIX}/{id}/withdraw");
    if !path.starts_with(PREFIX) {
        return Err(format!("非法的版本修正接口路径：{path}"));
    }
    let client_id = local_client_id(app);
    let url = build_cloud_url(&cfg.base_url, &path, &[("clientId", client_id.as_str())])?;
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .no_proxy()
        .build()
        .map_err(|e| format!("创建 HTTP 客户端失败：{e}"))?;
    let resp = client
        .post(url.clone())
        .header("Authorization", format!("Bearer {}", cfg.token))
        .header("Accept", "application/json")
        .json(&serde_json::json!({}))
        .send()
        .await
        .map_err(|e| format!("请求云端失败（{url}）：{e}"))?;
    if !resp.status().is_success() {
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        let reason = api_message_from_body(&text)
            .map(|m| format!("：{m}"))
            .unwrap_or_default();
        return Err(format!("云端返回 HTTP {status}{reason}"));
    }
    let api: ApiResult<crate::compat::CompatFixTicket> = resp
        .json()
        .await
        .map_err(|e| format!("解析云端响应失败：{e}"))?;
    unwrap_api_result(api)?.ok_or_else(|| "云端返回数据为空".to_string())
}

/// 从 dsh-manager 插件分发中枢下载 `.tgz` 包到本机缓存目录，并返回本地路径。
/// 前端随后以 `file:<path>` 规格交给 `dsh plugin add` 安装（复用已验证的 pnpm 链路）。
///
/// 端点与后端 `PluginController.download` 对齐：
/// `GET /api/v1/plugin/{capCode}/download?version=&capType=`
/// V23 起目录/包按类型分表，capType 决定查插件表还是技能表（同名 capCode 可共存）。
/// 成功返回 `application/octet-stream` 二进制；缺包/错误返回 HTTP 非 2xx
/// （404 时带 JSON `ApiResult.fail` 信封）。
#[tauri::command]
pub(crate) async fn download_plugin(
    app: AppHandle,
    cap_code: String,
    version: String,
    cap_type: Option<String>,
    client_mac: Option<String>,
    client_ip: Option<String>,
    client_user: Option<String>,
    client_tenant: Option<String>,
    client_workspace: Option<String>,
) -> Result<String, String> {
    if cap_code.trim().is_empty() {
        return Err("插件标识不能为空".to_string());
    }
    let cap_type = cap_type
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("PLUGIN")
        .to_uppercase();
    let cfg = load_cloud_config(&app);
    if cfg.base_url.trim().is_empty() {
        return Err("云端地址未配置".to_string());
    }
    let base = cfg.base_url.trim_end_matches('/');
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(60))
        .no_proxy()
        .build()
        .map_err(|e| format!("创建 HTTP 客户端失败：{e}"))?;
    let mut req = client
        .get(format!("{base}/api/v1/plugin/{cap_code}/download"))
        .header("Authorization", format!("Bearer {}", cfg.token))
        .header("Accept", "application/octet-stream");
    if !version.trim().is_empty() {
        req = req.query(&[("version", version.trim())]);
    }
    req = req.query(&[("capType", cap_type.as_str())]);
    // V24 访问条件：把客户端上报的 5 个维度随下载请求带上，服务端二次校验准入。
    // 空值不发送，避免把「未识别」当成一个具体值去匹配白名单。
    for (key, value) in [
        ("clientMac", client_mac.as_deref()),
        ("clientIp", client_ip.as_deref()),
        ("clientUser", client_user.as_deref()),
        ("clientTenant", client_tenant.as_deref()),
        ("clientWorkspace", client_workspace.as_deref()),
    ] {
        if let Some(v) = value.map(str::trim).filter(|s| !s.is_empty()) {
            req = req.query(&[(key, v)]);
        }
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format!("请求云端失败（{base}）：{e}"))?;
    if !resp.status().is_success() {
        // 后端错误响应体可能是 JSON ApiResult（如 404 的 ApiResult.fail），也可能为空；
        // 优先取 ApiResult.message 作为可读错误，否则回退到状态码。
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        if let Ok(api) = serde_json::from_str::<ApiResult<serde_json::Value>>(&body) {
            if !api.message.is_empty() {
                return Err(api.message);
            }
        }
        return Err(format!("云端返回 HTTP {status}"));
    }
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| format!("读取插件包失败：{e}"))?;
    if bytes.is_empty() {
        return Err("下载的插件包为空".to_string());
    }
    // 落盘到应用数据目录下的 plugin_cache，避免污染用户目录。
    let dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("定位缓存目录失败：{e}"))?
        .join("plugin_cache");
    fs::create_dir_all(&dir).map_err(|e| format!("创建缓存目录失败：{e}"))?;
    // 文件名做安全化处理（capCode 可能含 @ 等字符），统一为小写无空格。
    let safe_code = cap_code
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '_' || c == '@' || c == '.' {
                c
            } else {
                '_'
            }
        })
        .collect::<String>();
    // 文件名带 capType 前缀：插件与技能同名同版本时缓存互不覆盖。
    let safe_type = cap_type.to_lowercase();
    let file_name = if version.trim().is_empty() {
        format!("{safe_type}-{safe_code}-latest.tgz")
    } else {
        let safe_ver = version
            .chars()
            .map(|c| if c.is_alphanumeric() || c == '-' || c == '.' { c } else { '_' })
            .collect::<String>();
        format!("{safe_type}-{safe_code}-{safe_ver}.tgz")
    };
    let path = dir.join(&file_name);
    fs::write(&path, &bytes).map_err(|e| format!("写入插件包失败：{e}"))?;
    Ok(path.to_string_lossy().to_string())
}

/// 与 `cloud_get` 相同，但 `data` 为 null 时返回 `None`（用于「尚无云端备份」与「请求失败」的语义区分）。
pub(crate) async fn cloud_get_optional<T: DeserializeOwned>(
    config: &CloudConfig,
    path: &str,
    query: &[(&str, &str)],
) -> Result<Option<T>, String> {
    // 访客模式没有身份，管控端必然拒绝：在这里快速失败，
    // 不让每个入口各自等满 10 秒超时，也不让无意义的 401 噪音刷日志。
    if crate::sso::is_guest() {
        return Err(crate::sso::guest_blocked_message());
    }
    let url = build_cloud_url(&config.base_url, path, query)?;
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .no_proxy()
        .build()
        .map_err(|e| format!("创建 HTTP 客户端失败：{e}"))?;
    let resp = client
        .get(url.clone())
        .header("Authorization", format!("Bearer {}", config.token))
        .header("Accept", "application/json")
        .send()
        .await
        .map_err(|e| format!("请求云端失败（{url}）：{e}"))?;
    if !resp.status().is_success() {
        // 非 2xx 时后端返回 JSON ApiResult，不能只丢一个状态码给用户
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        let reason = api_message_from_body(&body)
            .map(|m| format!("：{m}"))
            .unwrap_or_default();
        return Err(format!("云端返回 HTTP {status}{reason}"));
    }
    let api: ApiResult<T> = resp
        .json()
        .await
        .map_err(|e| format!("解析云端响应失败：{e}"))?;
    if api.code != 0 {
        return Err(api.message);
    }
    Ok(api.data)
}

/// 用标准 URL 解析器拼接 GET 查询参数，自动做百分号编码。
///
/// <p>手写 `format!("{k}={v}")` 在值含 `&`/`=`/空格/中文时会被拆成额外参数或解析失败，
/// 典型场景是能力分析按 profile / 关键词筛选。这里统一交给 `url` crate 处理。
fn build_cloud_url(base: &str, path: &str, query: &[(&str, &str)]) -> Result<reqwest::Url, String> {
    let mut url = reqwest::Url::parse(&format!("{}{}", base.trim_end_matches('/'), path))
        .map_err(|e| format!("云端地址无效：{e}"))?;
    if !query.is_empty() {
        let mut pairs = url.query_pairs_mut();
        for (k, v) in query {
            pairs.append_pair(k, v);
        }
    }
    Ok(url)
}

/// 校验 `ApiResult` 业务码。`data` 为 null 是合法响应（服务端 `success()` 不携带载荷），
/// 由调用方决定是接受空载荷还是要求必须有值。抽成纯函数便于回归测试。
fn unwrap_api_result<T>(api: ApiResult<T>) -> Result<Option<T>, String> {
    if api.code != 0 {
        return Err(if api.message.is_empty() {
            format!("云端返回错误码 {}", api.code)
        } else {
            api.message
        });
    }
    Ok(api.data)
}

/// 通用 POST 封装：附加 Bearer 鉴权头，发送 JSON，解析 `ApiResult` 信封并返回 `data`。
/// 适用于明确返回载荷的接口；`data` 为 null 时报错。
pub(crate) async fn cloud_post<T: DeserializeOwned>(
    config: &CloudConfig,
    path: &str,
    body: serde_json::Value,
) -> Result<T, String> {
    if crate::sso::is_guest() {
        return Err(crate::sso::guest_blocked_message());
    }
    let base = config.base_url.trim_end_matches('/');
    let url = format!("{base}{path}");
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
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
        // 非 2xx 时后端返回 JSON ApiResult，不能只丢一个状态码给用户
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        let reason = api_message_from_body(&body)
            .map(|m| format!("：{m}"))
            .unwrap_or_default();
        return Err(format!("云端返回 HTTP {status}{reason}"));
    }
    let api: ApiResult<T> = resp
        .json()
        .await
        .map_err(|e| format!("解析云端响应失败：{e}"))?;
    unwrap_api_result(api)?.ok_or_else(|| "云端返回数据为空".to_string())
}

/// 通用 POST 封装（容忍空 data）：附加 Bearer 鉴权头，解析 `ApiResult` 信封，
/// 返回 `Option<T>`。`data` 为 null 时返回 `None`，用于服务端只回 `success()`
/// 不携带载荷的接口（如配置同步上传）。
pub(crate) async fn cloud_post_optional<T: DeserializeOwned>(
    config: &CloudConfig,
    path: &str,
    body: serde_json::Value,
) -> Result<Option<T>, String> {
    if crate::sso::is_guest() {
        return Err(crate::sso::guest_blocked_message());
    }
    let base = config.base_url.trim_end_matches('/');
    let url = format!("{base}{path}");
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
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
        // 非 2xx 时后端返回 JSON ApiResult，不能只丢一个状态码给用户
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        let reason = api_message_from_body(&body)
            .map(|m| format!("：{m}"))
            .unwrap_or_default();
        return Err(format!("云端返回 HTTP {status}{reason}"));
    }
    let api: ApiResult<T> = resp
        .json()
        .await
        .map_err(|e| format!("解析云端响应失败：{e}"))?;
    unwrap_api_result(api)
}

/// 通用 GET 封装：附加 Bearer 鉴权头，解析 `ApiResult` 信封并返回 `data`。
pub(crate) async fn cloud_get<T: DeserializeOwned>(
    config: &CloudConfig,
    path: &str,
    query: &[(&str, &str)],
) -> Result<T, String> {
    if crate::sso::is_guest() {
        return Err(crate::sso::guest_blocked_message());
    }
    let url = build_cloud_url(&config.base_url, path, query)?;
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .no_proxy()
        .build()
        .map_err(|e| format!("创建 HTTP 客户端失败：{e}"))?;
    let resp = client
        .get(url.clone())
        .header("Authorization", format!("Bearer {}", config.token))
        .header("Accept", "application/json")
        .send()
        .await
        .map_err(|e| format!("请求云端失败（{url}）：{e}"))?;
    if !resp.status().is_success() {
        // 非 2xx 时后端返回 JSON ApiResult，不能只丢一个状态码给用户
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        let reason = api_message_from_body(&body)
            .map(|m| format!("：{m}"))
            .unwrap_or_default();
        return Err(format!("云端返回 HTTP {status}{reason}"));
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

/// 毫秒时间戳 → `yyyy-MM-ddTHH:mm:ss`（UTC），与 dsh-manager LocalDateTime 接受的 ISO 格式一致。
/// 时间戳一律输出为"本机本地墙上时间"的 naive 字符串（不带时区偏移），格式
/// `yyyy-MM-ddTHH:mm:ss`。后端 ReportRequest(loginTime/closeTime/reportTime) 与
/// TrackEventDTO.timestamp 均为 LocalDateTime（无时区），按本地时间原样解析存储；
/// 服务端 SERVER 模式下在线时长由 server LocalDateTime.now() 与客户端 loginTime 相减得到，
/// 故客户端必须发本地时间（而非 UTC），否则跨时区部署会令心跳时长偏差一个时区偏移。
fn fmt_ts(millis: i64) -> String {
    let secs = millis / 1000;
    let nanos = ((millis % 1000) * 1_000_000) as u32;
    match chrono::DateTime::from_timestamp(secs, nanos) {
        Some(dt) => dt
            .with_timezone(&chrono::Local)
            .format("%Y-%m-%dT%H:%M:%S")
            .to_string(),
        None => chrono::Local::now().format("%Y-%m-%dT%H:%M:%S").to_string(),
    }
}

fn now_ts() -> String {
    chrono::Local::now().format("%Y-%m-%dT%H:%M:%S").to_string()
}

/// 生成本次事件的幂等键（服务端据此去重）。
pub(crate) fn new_message_id() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("evt-{nanos}")
}

/// 客户端运行上下文：随推送凭证上报，写入 Centrifugo token 的 info claim，
/// 供管控端「在线连接」列表精确识别「谁 + 哪台机器 + 哪个 profile/工作台」。
#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ClientContextView {
    pub ip: String,
    pub mac: String,
    /// 当前 profile 名（空串表示未识别）。
    pub profile: String,
    /// 当前工作台码；空串表示普通 profile 模式（未套用工作台隔离层）。
    pub workspace: String,
    /// 当前 SSO 登录用户名（未登录为空）；用于能力访问条件中的 USER 维度。
    pub user: String,
    /// 本机客户端标识（MAC 优先，取不到回退设备 ID）：通知定向与已读回写的 reader。
    pub client_id: String,
}

/// 读取本机网络身份与当前运行上下文的 Tauri 命令。
/// 复用遥测已有的网卡采集逻辑与 HarnessState 状态，不重复实现。
#[tauri::command]
pub(crate) fn get_client_context(
    app: AppHandle,
    state: tauri::State<'_, crate::models::HarnessState>,
) -> ClientContextView {
    let profile = state
        .active_profile
        .lock()
        .map(|guard| guard.clone())
        .unwrap_or_default();
    let workspace = state
        .active_workspace
        .lock()
        .map(|guard| guard.clone())
        .unwrap_or_default();
    // 当前登录用户（SSO 展示名取不到时回退 sub），供访问条件 USER 维度上报。
    let user = crate::sso::current_user()
        .map(|(_sub, name)| if name.trim().is_empty() { _sub } else { name })
        .unwrap_or_default();
    ClientContextView {
        ip: local_client_ip(&app),
        mac: local_client_mac(),
        profile,
        workspace,
        user,
        client_id: local_client_id(&app),
    }
}

/// 客户端主标识：优先使用物理网卡 MAC，取不到才回退持久化设备 ID。
///
/// 这里保留「clientId 就是 MAC」的历史口径，但不再盲取第一个非回环网卡：
/// WSL/Hyper-V、VPN、蓝牙等虚拟网卡的 MAC 也在枚举结果里，且顺序不保证。
/// 例如本机曾把 `00:15:5D:C1:7E:03`（WSL 虚拟网卡）当成 clientId，而真正的
/// 物理 WLAN 是 `8C:17:59:4C:D7:1D`。`pick_client_mac` 先按网卡名/OUI 排除虚拟
/// 网卡，只在完全没有物理候选时才退回旧行为，避免把标识漂移成虚拟网卡。
pub(crate) fn local_client_id(app: &AppHandle) -> String {
    let mac = local_client_mac();
    if mac.is_empty() {
        device_id(app)
    } else {
        mac
    }
}

/// 把 query 里的 clientId 空值补成本机标识（空串 / "undefined" / "null" 都算空）。
///
/// <p>前端 `get_client_context` 偶发取不到值时会把空串带下来，此时若原样发给后端，
/// 后端会按「没带 clientId」处理，客户端已读就被记成管控端账号——管控端「已读台数」
/// 永远是 0。这里在 Rust 侧兜底，保证请求到达后端时 reader 一定是设备标识。
fn fill_blank_client_id(query: &mut [(String, String)], app: &AppHandle) {
    if let Some((_, v)) = query.iter_mut().find(|(k, _)| k == "clientId") {
        let blank = v.trim().is_empty()
            || v.eq_ignore_ascii_case("undefined")
            || v.eq_ignore_ascii_case("null");
        if blank {
            *v = local_client_id(app);
        }
    }
}

/// 本机 MAC 地址：物理网卡优先，返回规范化后的冒号大写形式；取不到返回空串。
pub(crate) fn local_client_mac() -> String {
    NetworkInterface::show()
        .ok()
        .and_then(|ifaces| pick_client_mac(&ifaces))
        .unwrap_or_default()
}

/// 从网卡列表中选择 MAC：第一轮只要物理网卡，第二轮才放宽到全部网卡。
/// 抽成纯函数便于用本机网卡清单做回归测试，不依赖真实枚举顺序。
fn pick_client_mac(ifaces: &[NetworkInterface]) -> Option<String> {
    for allow_virtual in [false, true] {
        for iface in ifaces {
            if iface.internal || iface.name.trim().eq_ignore_ascii_case("lo") {
                continue;
            }
            let Some(raw) = iface.mac_addr.as_deref() else { continue };
            let Some(mac) = normalize_mac(raw) else { continue };
            if !allow_virtual
                && (is_virtual_interface_name(&iface.name) || is_virtual_mac_oui(&mac))
            {
                continue;
            }
            return Some(mac);
        }
    }
    None
}

/// 把 `8C-17-59-4C-D7-1D` / `8c:17:...` 统一成 `8C:17:59:4C:D7:1D`，并排除全零。
fn normalize_mac(raw: &str) -> Option<String> {
    let s = raw.trim().replace('-', ":").replace(' ', ":");
    let parts: Vec<&str> = s.split(':').collect();
    if parts.len() != 6
        || parts.iter().any(|p| p.len() != 2 || !p.chars().all(|c| c.is_ascii_hexdigit()))
        || parts.iter().all(|p| *p == "00")
    {
        return None;
    }
    Some(parts.into_iter()
        .map(|p| p.to_ascii_uppercase())
        .collect::<Vec<_>>()
        .join(":"))
}

/// 虚拟网卡名称特征（Windows 友好名 / Linux 常见名）。命中即不在第一轮选。
fn is_virtual_interface_name(name: &str) -> bool {
    let n = name.trim().to_lowercase();
    const MARKERS: &[&str] = &[
        "vethernet", "hyper-v", "wsl", "vpn", "vnic", "virtual", "虚拟",
        "bluetooth", "蓝牙", "vmware", "virtualbox", "vbox", "docker",
        "tap", "tun", "wan miniport", "sangfor", "dacs", "rsat",
    ];
    MARKERS.iter().any(|m| n.contains(m))
}

/// 常见虚拟网卡 OUI / 本地管理位。只是「降权」，第二轮仍可作为兜底使用。
fn is_virtual_mac_oui(mac: &str) -> bool {
    let parts: Vec<&str> = mac.split(':').collect();
    if parts.len() != 6 {
        return false;
    }
    let first = u8::from_str_radix(parts[0], 16).unwrap_or(0);
    if first & 0x02 != 0 {
        return true; // 本地管理位：Windows 随机 MAC / 虚拟适配器常见
    }
    let prefix = format!("{}:{}", parts[0], parts[1]);
    matches!(prefix.as_str(), "00:15" | "00:50" | "00:0C" | "00:1C" | "08:00" | "00:FF")
}

/// 本机首个非回环、非链路本地 IPv4（服务端在缺失时从请求头兜底，故可空）。
pub(crate) fn local_client_ip(_app: &AppHandle) -> String {
    if let Ok(ifaces) = NetworkInterface::show() {
        for iface in ifaces {
            if iface.name.starts_with("lo") {
                continue;
            }
            for addr in &iface.addr {
                if let network_interface::Addr::V4(v4) = addr {
                    let ip = v4.ip.to_string();
                    if !ip.starts_with("127.") && !ip.starts_with("169.254.") {
                        return ip;
                    }
                }
            }
        }
    }
    String::new()
}

/// 本机登录用户名：Windows 优先 `USERNAME`，类 Unix 回退 `USER`；取不到返回空串。
/// 只用于标识「这台机器当前是谁在用」，不是账号体系的登录态。
pub(crate) fn local_user_name() -> String {
    for key in ["USERNAME", "USER"] {
        if let Ok(v) = std::env::var(key) {
            let v = v.trim().to_string();
            if !v.is_empty() {
                return v;
            }
        }
    }
    String::new()
}

/// 组合出实际上报的用户信息（纯函数，便于单测）。
///
/// 优先级：云端设置里手填的 userId / userName > 本机登录用户名（自动采集）。
/// userId 未配置时用「用户名@clientId」生成，保证多人共用机器时也能区分；
/// 两者都取不到时返回空串，服务端列允许为空。
fn compose_user(
    cfg_user_id: &str,
    cfg_user_name: &str,
    detected_user_name: &str,
    client_id: &str,
) -> (String, String) {
    let user_name = if cfg_user_name.trim().is_empty() {
        detected_user_name.trim().to_string()
    } else {
        cfg_user_name.trim().to_string()
    };
    let user_id = if !cfg_user_id.trim().is_empty() {
        cfg_user_id.trim().to_string()
    } else if !user_name.is_empty() {
        format!("{user_name}@{client_id}")
    } else {
        String::new()
    };
    (user_id, user_name)
}

/// 读取云端配置 + 本机用户名，得到本次能力上报要带的 userId / userName。
fn effective_user(app: &AppHandle, cfg: &CloudConfig) -> (String, String) {
    compose_user(&cfg.user_id, &cfg.user_name, &local_user_name(), &local_client_id(app))
}

/// 持久化设备标识：客户端主标识，首次生成后落盘，之后恒定不变。
fn device_id(app: &AppHandle) -> String {
    if let Ok(dir) = app.path().app_data_dir() {
        let p = dir.join("device_id");
        if let Ok(s) = fs::read_to_string(&p) {
            let s = s.trim().to_string();
            if !s.is_empty() {
                return s;
            }
        }
        let id = new_device_id();
        // 写盘失败不阻断流程：本次进程仍返回同一个值，下个进程会生成新的。
        let _ = fs::write(&p, &id);
        return id;
    }
    new_device_id()
}

/// 生成新的设备标识：优先用系统安全随机源，退化时用「时间 + 进程 ID」哈希，
/// 保证不同机器不会撞号（它是客户端主标识，撞号会导致两台机器的能力混在一起）。
fn new_device_id() -> String {
    let mut buf = [0u8; 16];
    if ring::rand::SystemRandom::new().fill(&mut buf).is_ok() {
        let hex: String = buf.iter().map(|b| format!("{b:02x}")).collect();
        return format!("dev-{hex}");
    }
    let dur = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let mut hasher = DefaultHasher::new();
    dur.hash(&mut hasher);
    std::process::id().hash(&mut hasher);
    format!("dev-{:016x}", hasher.finish())
}

/// 会话状态上报（LOGIN / HEARTBEAT / CLOSE）。失败仅记录，不影响主流程。
pub(crate) async fn cloud_session_report(
    app: &AppHandle,
    report_type: &str,
    client_version: &str,
    login_time: i64,
    close_time: Option<i64>,
    online_duration: Option<i64>,
    exception_info: Option<String>,
) -> Result<(), String> {
    let cfg = load_cloud_config(app);
    // 只受「会话上报」开关约束：埋点开关不该顺手把在线台账也关掉。
    if !cfg.session_report_enabled || cfg.base_url.trim().is_empty() {
        return Ok(());
    }
    // 与能力上报同源：SSO 登录态的 sub / 展示名（未登录时回退本机采集）
    let (user_id, user_name) = effective_user(app, &cfg);
    let body = serde_json::json!({
        "reportType": report_type,
        "clientId": local_client_id(app),
        "clientVersion": client_version,
        "userIp": local_client_ip(app),
        "userId": user_id,
        "userName": user_name,
        "loginTime": fmt_ts(login_time),
        "closeTime": close_time.map(fmt_ts),
        "onlineDuration": online_duration,
        "exceptionInfo": exception_info,
        "reportTime": now_ts(),
    });
    // 服务端 /client/session/report 只回 success()（data 为 null）。
    match cloud_post_optional::<serde_json::Value>(&cfg, "/api/v1/client/session/report", body).await {
        Ok(_) => Ok(()),
        Err(e) => {
            eprintln!("[cloud] session report {report_type} 失败：{e}");
            Err(e)
        }
    }
}

/// 批量埋点上报（单批最多 20 条，超出自动分片）。
pub(crate) async fn cloud_track(app: &AppHandle, events: &[TrackEventInput]) -> Result<(), String> {
    if events.is_empty() {
        return Ok(());
    }
    let cfg = load_cloud_config(app);
    if !cfg.telemetry_enabled || cfg.base_url.trim().is_empty() {
        return Ok(());
    }
    let client_id = local_client_id(app);
    let client_ip = local_client_ip(app);
    // 每条埋点都带 SSO 用户，服务端会再次用 token 覆盖，保证按用户维度统计口径一致
    let (user_id, user_name) = effective_user(app, &cfg);
    let now = now_ts();
    for chunk in events.chunks(20) {
        let mut batch = Vec::with_capacity(chunk.len());
        for ev in chunk {
            let mut detail = serde_json::Map::new();
            detail.insert("messageId".into(), serde_json::Value::String(ev.message_id.clone()));
            detail.insert("event".into(), serde_json::Value::String(ev.entry_key.clone()));
            for (k, v) in &ev.extra {
                detail.insert(k.clone(), v.clone());
            }
            batch.push(serde_json::json!({
                "entry_key": ev.entry_key,
                "appId": APP_ID,
                "clientId": client_id,
                "clientIp": client_ip,
                "userId": user_id,
                "userName": user_name,
                "timestamp": now,
                "entry_detail": detail,
            }));
        }
        let body = serde_json::json!({ "batch": batch });
        // /track 只回 success()（data 为 null），用容忍空载荷的封装。
        if let Err(e) = cloud_post_optional::<serde_json::Value>(&cfg, "/api/v1/track", body).await {
            eprintln!("[cloud] track 上报失败：{e}");
            return Err(e);
        }
    }
    Ok(())
}

/// 拉取埋点采集配置（采样/开关），目前仅作诊断日志。
pub(crate) async fn cloud_track_config(app: &AppHandle) -> Result<TrackConfigView, String> {
    let cfg = load_cloud_config(app);
    cloud_get::<TrackConfigView>(&cfg, "/api/v1/track/config", &[("appId", APP_ID)]).await
}

/// 启动遥测会话：会话上报（LOGIN + 每 5 分钟 HEARTBEAT）与启动埋点。
///
/// <p>两条链路各自看自己的开关，互不牵连：
/// - 会话上报 `session_report_enabled` → `/api/v1/client/session/report`（在线台账）
/// - 匿名遥测 `telemetry_enabled` → `/api/v1/track`（产品埋点）
///
/// <p>这正是「装了 dsh-client-info 插件后只关客户端会话上报」能成立的前提：
/// 关掉的那一路不发 LOGIN/HEARTBEAT，另一路的 `app_launch` 照常上报。
/// 在 Tauri 异步运行时中 spawn，失败仅记录。
pub(crate) async fn run_telemetry_session(app: AppHandle) {
    // 访客模式下没有上报身份：连会话/埋点线程都不启动，
    // 避免心跳循环每 5 分钟打一次注定失败的请求。
    if crate::sso::is_guest() {
        return;
    }
    let cfg = load_cloud_config(&app);
    let base_ok = !cfg.base_url.trim().is_empty();
    let session_on = cfg.session_report_enabled && base_ok;
    let track_on = cfg.telemetry_enabled && base_ok;
    if !session_on && !track_on {
        return;
    }
    let version = env!("CARGO_PKG_VERSION").to_string();
    let login_time = app
        .state::<crate::models::HarnessState>()
        .app_start_time
        .load(std::sync::atomic::Ordering::Relaxed);

    if session_on {
        let _ = cloud_session_report(&app, "LOGIN", &version, login_time, None, None, None).await;
    }
    if track_on {
        let _ = cloud_track(
            &app,
            &[TrackEventInput {
                entry_key: "app_launch".to_string(),
                message_id: new_message_id(),
                extra: Default::default(),
            }],
        )
        .await;
        if let Ok(view) = cloud_track_config(&app).await {
            eprintln!(
                "[cloud] track config: enabled={:?} sample_rate={}",
                view.enabled, view.sample_rate
            );
        }
    }
    // 只开了埋点、没开会话上报时，不需要心跳定时器。
    if !session_on {
        return;
    }

    let mut ticker = tokio::time::interval(std::time::Duration::from_secs(300));
    ticker.tick().await;
    loop {
        ticker.tick().await;
        let _ = cloud_session_report(&app, "HEARTBEAT", &version, login_time, None, None, None).await;
    }
}

#[tauri::command]
pub(crate) async fn cloud_status(app: AppHandle) -> CloudStatusView {
    // 访客模式：后端连通性对用户没有意义（连上了也用不了），直接把原因说清楚，
    // 设置页据此显示「访客模式」而不是一个误导性的「连接失败」。
    if crate::sso::is_guest() {
        return CloudStatusView {
            reachable: false,
            authed: false,
            message: crate::sso::guest_blocked_message(),
            latest_version: None,
        };
    }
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

// ============================================================================
// 用户反馈（双向闭环）
//
// 客户端不直接持有任何凭据：令牌由 sso 登录态注入到 CloudConfig.token，
// 所有请求走 cloud_post 附加 Authorization: Bearer。提交/列表/详情/追评
// 全部映射到 dsh-manager 的 /api/v1/client/feedback/*，身份由服务端按 token
// 覆盖，客户端伪造 userId/userName 无效。
// 返回 serde_json::Value 原样透传给前端，避免两端 DTO 字段重复维护导致漏字段。
// ============================================================================

/// 反馈模块根路径（含 /api 前缀，客户端直连服务端需完整路径）。
///
/// 与服务端 `FeedbackApiPaths.BASE`、管控端前端 `api/feedback.ts` 的 `FEEDBACK_BASE`
/// （相对 axios baseURL，故不含 /api）保持一致；三方由跨端契约测试校验。
const FEEDBACK_API: &str = "/api/v1/client/feedback";

/// 与服务端的单图上限保持一致：即便云端被误配或返回异常大文件，也不在客户端解码成巨型 base64。
const MAX_FEEDBACK_ATTACHMENT_BYTES: usize = 5 * 1024 * 1024;

/// 提交反馈。payload 由前端组装（rating/content/issueTypes/contact/version/envInfo/fingerprint）。
#[tauri::command]
pub(crate) async fn feedback_submit(
    app: AppHandle,
    payload: serde_json::Value,
) -> Result<serde_json::Value, String> {
    let cfg = load_cloud_config(&app);
    if cfg.base_url.trim().is_empty() {
        return Err("云端地址未配置".to_string());
    }
    cloud_post::<serde_json::Value>(&cfg, &format!("{FEEDBACK_API}/submit"), payload).await
}

/// 我的反馈列表（服务端按 token sub 隔离，只能看到自己提交的）。
#[tauri::command]
pub(crate) async fn feedback_list(
    app: AppHandle,
    page: i32,
    size: i32,
) -> Result<serde_json::Value, String> {
    let cfg = load_cloud_config(&app);
    if cfg.base_url.trim().is_empty() {
        return Err("云端地址未配置".to_string());
    }
    let body = serde_json::json!({ "page": page.max(1), "size": size.max(1).min(50) });
    cloud_post::<serde_json::Value>(&cfg, &format!("{FEEDBACK_API}/list"), body).await
}

/// 反馈详情（含对话流，服务端校验归属）。
#[tauri::command]
pub(crate) async fn feedback_detail(
    app: AppHandle,
    id: i64,
) -> Result<serde_json::Value, String> {
    let cfg = load_cloud_config(&app);
    if cfg.base_url.trim().is_empty() {
        return Err("云端地址未配置".to_string());
    }
    cloud_post::<serde_json::Value>(
        &cfg,
        &format!("{FEEDBACK_API}/detail/{id}"),
        serde_json::json!({}),
    )
    .await
}

/// 用户追评（写入对话流；已处理状态会被服务端自动重开为处理中）。
#[tauri::command]
pub(crate) async fn feedback_followup(
    app: AppHandle,
    id: i64,
    content: String,
) -> Result<serde_json::Value, String> {
    let cfg = load_cloud_config(&app);
    if cfg.base_url.trim().is_empty() {
        return Err("云端地址未配置".to_string());
    }
    cloud_post::<serde_json::Value>(
        &cfg,
        &format!("{FEEDBACK_API}/followup/{id}"),
        serde_json::json!({ "content": content }),
    )
    .await
}

/// 上传反馈截图：前端用 FileReader 读出 base64 正文传入，Rust 解码后 multipart POST 到服务端。
/// 用 base64 而非文件路径，避开 Tauri WebView 的文件路径权限差异；单图≤5MB 前后端双重校验。
#[tauri::command]
pub(crate) async fn feedback_upload_attachment(
    app: AppHandle,
    feedback_id: i64,
    file_name: String,
    mime: String,
    base64_data: String,
) -> Result<serde_json::Value, String> {
    use base64::Engine as _;
    let cfg = load_cloud_config(&app);
    if cfg.base_url.trim().is_empty() {
        return Err("云端地址未配置".to_string());
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(base64_data.as_bytes())
        .map_err(|e| format!("图片数据解码失败：{e}"))?;
    if bytes.is_empty() {
        return Err("图片文件为空".to_string());
    }
    if bytes.len() > 5 * 1024 * 1024 {
        return Err("单张图片不能超过 5MB".to_string());
    }
    let safe_mime = match mime.as_str() {
        "image/jpeg" | "image/gif" | "image/webp" | "image/bmp" | "image/png" => mime.clone(),
        _ => "image/png".to_string(),
    };
    let safe_name = if file_name.trim().is_empty() {
        "attachment.png".to_string()
    } else {
        file_name.clone()
    };

    let base = cfg.base_url.trim_end_matches('/');
    let url = format!("{base}{FEEDBACK_API}/attachment/upload/{feedback_id}");
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .no_proxy()
        .build()
        .map_err(|e| format!("创建 HTTP 客户端失败：{e}"))?;
    let part = reqwest::multipart::Part::bytes(bytes)
        .file_name(safe_name)
        .mime_str(&safe_mime)
        .map_err(|e| format!("构造上传分片失败：{e}"))?;
    let form = reqwest::multipart::Form::new().part("file", part);
    let resp = client
        .post(&url)
        .header("Authorization", format!("Bearer {}", cfg.token))
        .header("Accept", "application/json")
        .multipart(form)
        .send()
        .await
        .map_err(|e| format!("上传图片失败（{url}）：{e}"))?;
    if !resp.status().is_success() {
        // 非 2xx 时后端返回 JSON ApiResult，不能只丢一个状态码给用户
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        let reason = api_message_from_body(&body)
            .map(|m| format!("：{m}"))
            .unwrap_or_default();
        return Err(format!("云端返回 HTTP {status}{reason}"));
    }
    let api: ApiResult<serde_json::Value> = resp
        .json()
        .await
        .map_err(|e| format!("解析上传响应失败：{e}"))?;
    unwrap_api_result(api)?.ok_or_else(|| "云端返回数据为空".to_string())
}

/// 下载反馈截图：带 Bearer 取附件二进制，以 base64 回传给前端预览。
///
/// 与上传方向对称：用 base64 而非「落盘 + file://」，避开 Tauri WebView 的文件路径
/// 权限差异（WebView 不能可靠加载 file:// ，Windows 上 `file://C:/...` 还会因少一个
/// 斜杠被解析成错误主机，导致图片显示成破图）。单图≤5MB，base64 后约 6.7MB。
#[tauri::command]
pub(crate) async fn feedback_download_attachment(
    app: AppHandle,
    attachment_id: i64,
) -> Result<FeedbackAttachmentPayload, String> {
    use base64::Engine as _;
    let cfg = load_cloud_config(&app);
    if cfg.base_url.trim().is_empty() {
        return Err("云端地址未配置".to_string());
    }
    let url = format!(
        "{}{FEEDBACK_API}/attachment/{}",
        cfg.base_url.trim_end_matches('/'),
        attachment_id
    );
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .no_proxy()
        .build()
        .map_err(|e| format!("创建 HTTP 客户端失败：{e}"))?;
    let resp = client
        .get(&url)
        .header("Authorization", format!("Bearer {}", cfg.token))
        .send()
        .await
        .map_err(|e| format!("下载附件失败（{url}）：{e}"))?;
    if !resp.status().is_success() {
        let status = resp.status();
        // 后端 404/403 返回的是 JSON ApiResult；直接丢弃响应体会让用户只看到
        // 「HTTP 404」，无法区分「附件不存在」还是「无权访问」。
        let body = resp.text().await.unwrap_or_default();
        let reason = api_message_from_body(&body)
            .map(|m| format!("：{m}"))
            .unwrap_or_default();
        return Err(format!("云端返回 HTTP {status}{reason}"));
    }
    // 只认常见图片 MIME，其余回落 image/png：MIME 会拼进前端 Blob 类型，
    // 白名单可避免服务端返回异常值影响前端渲染。
    let mime = pick_image_mime(
        resp.headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
    );
    let bytes = resp.bytes().await.map_err(|e| format!("读取附件失败：{e}"))?;
    if bytes.is_empty() {
        return Err("附件内容为空".to_string());
    }
    if bytes.len() > MAX_FEEDBACK_ATTACHMENT_BYTES {
        return Err(format!(
            "附件超过 {}MB 上限，拒绝解码",
            MAX_FEEDBACK_ATTACHMENT_BYTES / 1024 / 1024
        ));
    }
    let base64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
    Ok(FeedbackAttachmentPayload {
        mime: mime.to_string(),
        base64,
    })
}

/// 从云端错误响应体里提取 `message`。dsh-manager 的失败响应是 JSON ApiResult；
/// 非 JSON（网关 HTML 等）则忽略，由调用方按 HTTP 状态码兜底。
fn api_message_from_body(body: &str) -> Option<String> {
    serde_json::from_str::<serde_json::Value>(body)
        .ok()?
        .get("message")?
        .as_str()
        .filter(|m| !m.is_empty())
        .map(str::to_string)
}

/// 从响应 Content-Type 里挑出可用的图片 MIME。
///
/// 只认常见图片格式，其余（含非图片、缺失、畸形）一律回落 `image/png`：
/// 该值会拼进前端 Blob 的 type，白名单可避免异常值影响渲染。
fn pick_image_mime(raw: Option<&str>) -> &'static str {
    let base = raw
        .and_then(|v| v.split(';').next())
        .map(|v| v.trim().to_ascii_lowercase())
        .unwrap_or_default();
    match base.as_str() {
        "image/jpeg" | "image/jpg" => "image/jpeg",
        "image/gif" => "image/gif",
        "image/webp" => "image/webp",
        "image/bmp" => "image/bmp",
        "image/png" => "image/png",
        _ => "image/png",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 查询值必须做百分号编码，否则 `&`/`=`/空格/中文会破坏参数边界。
    #[test]
    fn cloud_query_values_are_percent_encoded() {
        let url = build_cloud_url(
            "http://localhost:8080/",
            "/api/v1/capability/detail",
            &[("profile", "a b&c=d"), ("name", "中文")],
        )
        .expect("应能构造 URL");

        assert_eq!(url.path(), "/api/v1/capability/detail");
        assert_eq!(
            url.query(),
            Some("profile=a+b%26c%3Dd&name=%E4%B8%AD%E6%96%87")
        );
    }

    #[test]
    fn api_message_from_body_extracts_backend_reason() {
        assert_eq!(
            api_message_from_body(r#"{"code":404,"message":"附件不存在"}"#).as_deref(),
            Some("附件不存在")
        );
        assert_eq!(api_message_from_body("<html>502</html>"), None);
        assert_eq!(api_message_from_body(r#"{"code":404,"message":""}"#), None);
    }

    /// /capability/upload/* 的真实响应：code=0 但 data 为 null。
    /// 旧实现用 cloud_post 会因为「云端返回数据为空」把成功上报判成失败。
    #[test]
    fn success_without_payload_is_not_an_error() {
        let api: ApiResult<serde_json::Value> =
            serde_json::from_str(r#"{"code":0,"message":"success","data":null}"#).unwrap();
        assert!(unwrap_api_result(api).unwrap().is_none());
    }

    #[test]
    fn nonzero_code_keeps_server_message() {
        let api: ApiResult<serde_json::Value> =
            serde_json::from_str(r#"{"code":40101,"message":"未授权","data":null}"#).unwrap();
        assert_eq!(unwrap_api_result(api).unwrap_err(), "未授权");
    }

    #[test]
    fn nonzero_code_without_message_has_fallback() {
        let api: ApiResult<serde_json::Value> =
            serde_json::from_str(r#"{"code":50001,"data":null}"#).unwrap();
        assert_eq!(unwrap_api_result(api).unwrap_err(), "云端返回错误码 50001");
    }

    /// 附件预览的 MIME 必须过白名单：它会拼进前端 Blob 的 type，
    /// 非图片 / 畸形值一律回落 image/png，避免异常值影响渲染。
    #[test]
    fn image_mime_falls_back_to_png_for_unknown_types() {
        assert_eq!(pick_image_mime(Some("image/png")), "image/png");
        assert_eq!(pick_image_mime(Some("image/jpeg")), "image/jpeg");
        assert_eq!(pick_image_mime(Some("image/jpg")), "image/jpeg");
        assert_eq!(pick_image_mime(Some("image/gif")), "image/gif");
        assert_eq!(pick_image_mime(Some("image/webp")), "image/webp");
        assert_eq!(pick_image_mime(Some("image/bmp")), "image/bmp");
        // 带 charset 参数
        assert_eq!(pick_image_mime(Some("image/png; charset=utf-8")), "image/png");
        // 大小写不敏感
        assert_eq!(pick_image_mime(Some("IMAGE/PNG")), "image/png");
        // 非图片 / 缺失 / 畸形 → 回落
        assert_eq!(pick_image_mime(Some("application/octet-stream")), "image/png");
        assert_eq!(pick_image_mime(Some("text/html")), "image/png");
        assert_eq!(pick_image_mime(None), "image/png");
        assert_eq!(pick_image_mime(Some("")), "image/png");
    }

    /// 附件预览数据必须是纯 ASCII 的 base64 文本（会经 Tauri IPC 传回前端）。
    #[test]
    fn attachment_payload_is_plain_base64() {
        use base64::Engine as _;
        let payload = FeedbackAttachmentPayload {
            mime: "image/png".to_string(),
            base64: base64::engine::general_purpose::STANDARD.encode([0x89, b'P', b'N', b'G']),
        };
        assert!(payload.base64.chars().all(|c| c.is_ascii_alphanumeric() || "+/=".contains(c)));
        assert!(!payload.base64.starts_with("data:"));
    }

    /// deviceId 只是 clientId 取不到 MAC 时的兜底，以及历史 dev- 行迁移用的稳定标识。
    /// 它仍必须每次生成都不同、带 dev- 前缀，且本身不能是 MAC。
    #[test]
    fn new_device_id_is_unique_and_prefixed() {
        let a = new_device_id();
        let b = new_device_id();
        assert_ne!(a, b, "设备标识必须每次生成都不同");
        assert!(a.starts_with("dev-"), "设备标识应带 dev- 前缀：{a}");
        assert!(a.len() > "dev-".len(), "设备标识不应为空：{a}");
    }

    #[test]
    fn device_id_is_not_a_mac_address() {
        let id = new_device_id();
        assert!(
            !id.contains(':'),
            "设备标识不应是 MAC 形式（冒号分隔）：{id}"
        );
    }

    fn iface(name: &str, mac: &str, internal: bool) -> NetworkInterface {
        NetworkInterface {
            name: name.to_string(),
            addr: Vec::new(),
            mac_addr: Some(mac.to_string()),
            index: 0,
            internal,
        }
    }

    /// clientId 口径：物理网卡 MAC 优先，即使虚拟网卡排在前面也不能选中它。
    /// 用本机真实网卡清单做回归：WLAN=8C:17...，WSL=00:15...，VPN/DACS=00:FF...。
    #[test]
    fn pick_client_mac_prefers_physical_adapter() {
        let ifaces = vec![
            iface("vEthernet (WSL (Hyper-V firewall))", "00:15:5D:C1:7E:03", false),
            iface("以太网", "00:FF:0F:C1:D7:B8", false),
            iface("WLAN", "8C-17-59-4C-D7-1D", false),
        ];
        assert_eq!(pick_client_mac(&ifaces).as_deref(), Some("8C:17:59:4C:D7:1D"));
    }

    /// 只有虚拟网卡时仍要有兜底，否则 clientId 会退化成 dev- 随机值，
    /// 与历史 MAC 口径彻底断链。
    #[test]
    fn pick_client_mac_falls_back_to_virtual_adapter() {
        let ifaces = vec![
            iface("vEthernet (WSL)", "00:15:5D:C1:7E:03", false),
            iface("lo", "00:00:00:00:00:00", true),
        ];
        assert_eq!(pick_client_mac(&ifaces).as_deref(), Some("00:15:5D:C1:7E:03"));
    }

    #[test]
    fn payload_is_returned_when_present() {
        let api: ApiResult<serde_json::Value> =
            serde_json::from_str(r#"{"code":0,"message":"success","data":{"ok":true}}"#).unwrap();
        assert_eq!(
            unwrap_api_result(api).unwrap(),
            Some(serde_json::json!({ "ok": true }))
        );
    }

    #[test]
    fn user_falls_back_to_local_login_name() {
        let (id, name) = compose_user("", "", "walls", "00:FF:08:AE:0E:97");
        assert_eq!(name, "walls");
        assert_eq!(id, "walls@00:FF:08:AE:0E:97");
    }

    #[test]
    fn configured_user_overrides_local_name() {
        let (id, name) = compose_user("corp-user-1001", "张三", "walls", "00:FF:08:AE:0E:97");
        assert_eq!(name, "张三");
        assert_eq!(id, "corp-user-1001");
    }

    #[test]
    fn config_can_override_only_one_field() {
        let (id, name) = compose_user("", "zhangsan", "walls", "MAC-1");
        assert_eq!(name, "zhangsan");
        assert_eq!(id, "zhangsan@MAC-1");
    }

    #[test]
    fn user_is_empty_when_nothing_available() {
        assert_eq!(compose_user("", "", "", "MAC-1"), (String::new(), String::new()));
    }
}
