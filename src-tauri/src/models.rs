#![allow(unused_imports)] // 兄弟模块 glob 导入属有意设计，未用到的不产生告警
use crate::prelude::*;

use crate::config::*;
use crate::net::*;
use crate::version::*;
use crate::util::*;
use crate::dsh::*;
use crate::runtime::*;
use crate::update::*;
use crate::window::*;
use crate::platform::*;
use crate::tray::*;

#[derive(Clone)]
pub(crate) struct HarnessState {
    pub(crate) lifecycle: Arc<Mutex<()>>,
    pub(crate) child: Arc<Mutex<Option<Child>>>,
    pub(crate) port: Arc<AtomicU16>,
    // 应用内同源代理监听端口：主窗口经此代理加载 /desk/（desk 界面），iframe 经同源根
    // / 加载 dsh。两者同 origin，使 dsh 的 SameSite=Strict 鉴权 cookie 为第一方、不再 401。
    pub(crate) proxy_port: Arc<AtomicU16>,
    pub(crate) memory_saver: Arc<AtomicBool>,
    pub(crate) keep_alive_after_window_destroy: Arc<AtomicBool>,
    pub(crate) main_window_recreating: Arc<AtomicBool>,
    pub(crate) dsh_path: Arc<Mutex<Option<PathBuf>>>,
    // dsh >= 0.1.5 在 `dsh web: <url>` 行里附带一个 process launch token
    // （query 参数 token=...）。浏览器根路径必须带它换取鉴权 cookie，否则
    // 根页面与 /api 一律 401。desk 从 stdout 解析后存这里；旧版 dsh 没有
    // token，此字段为 None，整条链路回退到旧的无鉴权行为。
    pub(crate) web_token: Arc<Mutex<Option<String>>>,
    pub(crate) logs: Arc<Mutex<VecDeque<HarnessLog>>>,
    pub(crate) last_error: Arc<Mutex<Option<String>>>,
    pub(crate) last_exit_code: Arc<Mutex<Option<i32>>>,
    // Unix-millis timestamp of the most recent backend event frame received by
    // the task watcher; 0 when no event has been seen yet. The shell uses this
    // to decide when the Harness has been idle long enough to safely recycle
    // the WebView page and reclaim the renderer's accumulated memory.
    pub(crate) last_event_at: Arc<AtomicI64>,
    pub(crate) runtime_installing: Arc<AtomicBool>,
    pub(crate) runtime_message: Arc<Mutex<String>>,
    pub(crate) app_update_installing: Arc<AtomicBool>,
    pub(crate) notify_enabled: Arc<AtomicBool>,
    pub(crate) notify_task_completed: Arc<AtomicBool>,
    pub(crate) notify_interaction: Arc<AtomicBool>,
    pub(crate) pending_attention: Arc<AtomicI64>,
    pub(crate) language: Arc<Mutex<String>>,
    // Set the first time we auto-start the Harness backend from the Rust
    // side of the app boot (see `auto_start_harness`). Frontend bootstrap
    // also kicks off a start, so this guard makes the Rust attempt fire at
    // most once per process even if setup re-runs.
    pub(crate) auto_started_dsh: Arc<AtomicBool>,
}


#[derive(Serialize, Clone, Debug)]
pub(crate) struct NotificationPrefsView {
    pub(crate) enabled: bool,
    pub(crate) task_completed: bool,
    pub(crate) interaction: bool,
}


#[derive(Serialize, Clone, Debug)]
pub(crate) struct HarnessLog {
    pub(crate) stream: String,
    pub(crate) message: String,
}


#[derive(Serialize, Clone, Debug)]
pub(crate) struct HarnessStatus {
    pub(crate) running: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) port: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) pid: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) dsh_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) exit_code: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) last_event_at: Option<i64>,
}


#[derive(Serialize, Clone, Debug)]
pub(crate) struct RuntimeStatus {
    pub(crate) available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) version: Option<String>,
    pub(crate) node_version: String,
    pub(crate) runtime_root: String,
    pub(crate) logs_directory: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) path: Option<String>,
    pub(crate) installing: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub(crate) message: String,
}


#[derive(Serialize, Clone, Debug)]
pub(crate) struct DshUpdateStatus {
    pub(crate) managed: bool,
    pub(crate) current_version: Option<String>,
    pub(crate) latest_version: Option<String>,
    pub(crate) available: bool,
    pub(crate) status: String,
}


#[derive(Serialize, Clone, Debug)]
pub(crate) struct AppUpdateStatus {
    pub(crate) configured: bool,
    pub(crate) current_version: String,
    pub(crate) latest_version: Option<String>,
    pub(crate) available: bool,
    pub(crate) status: String,
    pub(crate) release_url: Option<String>,
    pub(crate) download_url: Option<String>,
    pub(crate) asset_name: Option<String>,
    pub(crate) notes: Option<String>,
}


#[derive(Serialize, Clone, Debug)]
pub(crate) struct UpdateProgress {
    pub(crate) message: String,
    pub(crate) fraction: Option<f64>,
    pub(crate) done: bool,
    pub(crate) error: Option<String>,
}


#[derive(Deserialize, Clone, Debug)]
pub(crate) struct GithubRelease {
    pub(crate) tag_name: String,
    pub(crate) html_url: String,
    pub(crate) body: Option<String>,
    // GitHub 字段为 assets；Gitee v5 历史上返回 attach_files，两者兼容。
    #[serde(default, alias = "attach_files", alias = "attachments")]
    pub(crate) assets: Vec<GithubAsset>,
}


#[derive(Deserialize, Clone, Debug)]
pub(crate) struct GithubAsset {
    pub(crate) name: String,
    // GitHub 字段为 browser_download_url；Gitee 为 download_url。
    #[serde(alias = "download_url")]
    pub(crate) browser_download_url: String,
    // GitHub 提供 sha256 digest；Gitee 无此字段，缺省时跳过哈希校验。
    pub(crate) digest: Option<String>,
    pub(crate) size: Option<u64>,
}


/// App 更新源（二次开发的私有发布通道）。从 App 数据目录的 `update.json`
/// 读取，当前支持 Gitee（含私有库，查询与附件下载均通过 access_token 鉴权）
/// 和匿名/带 token 的 GitHub。
#[derive(Deserialize, Clone, Debug)]
pub(crate) struct UpdateSourceConfig {
    /// "gitee"（默认）或 "github"。
    #[serde(default)]
    pub(crate) provider: String,
    pub(crate) owner: String,
    pub(crate) repo: String,
    /// Gitee 私人令牌（scope: projects）；私有库必填，公开库可留空。
    #[serde(default)]
    pub(crate) access_token: String,
}


impl UpdateSourceConfig {
    pub(crate) fn is_gitee(&self) -> bool {
        !self.provider.eq_ignore_ascii_case("github")
    }

    pub(crate) fn api_base(&self) -> &'static str {
        if self.is_gitee() {
            "https://gitee.com/api/v5/repos"
        } else {
            "https://api.github.com/repos"
        }
    }

    pub(crate) fn releases_latest_url(&self) -> String {
        format!("{}/{}/{}/releases/latest", self.api_base(), self.owner, self.repo)
    }

    pub(crate) fn releases_page_url(&self) -> String {
        if self.is_gitee() {
            format!("https://gitee.com/{}/{}/releases", self.owner, self.repo)
        } else {
            format!("https://github.com/{}/{}/releases", self.owner, self.repo)
        }
    }
}


/// owner/repo 只允许 URL 路径安全字符，防止配置注入路径或查询串。
pub(crate) fn is_safe_repo_segment(value: &str) -> bool {
    !value.is_empty()
        && value
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'))
}


pub(crate) fn load_update_source_config(app: &AppHandle) -> Option<UpdateSourceConfig> {
    let path = app
        .path()
        .app_data_dir()
        .ok()?
        .join(UPDATE_SOURCE_CONFIG_FILE);
    let contents = fs::read_to_string(path).ok()?;
    serde_json::from_str::<UpdateSourceConfig>(contents.trim())
        .ok()
        .filter(|cfg| is_safe_repo_segment(&cfg.owner) && is_safe_repo_segment(&cfg.repo))
}

