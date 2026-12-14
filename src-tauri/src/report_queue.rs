//! 管控端离线补报队列 + 客户端本地日志。
//!
//! 目标：管控端连不上时，本地安装插件 / 技能、上报安装事件都必须照常完成，
//! 只是把「该上报但没上报成功」的内容落到本机队列，并在客户端日志里留痕；
//! 等管控端恢复后由后台任务自动补报，不需要用户重装或手动点一次。
//!
//! 落盘位置（App 数据目录）：
//! - `pending_reports.json`：待补报条目（安装事件 / 安装包上传）
//! - `pending_uploads/`：排队待上传的安装包副本（暂存目录可能被清理，必须自己留一份）
//! - `logs/client.log`：客户端日志（与 dsh 运行日志同目录，菜单「打开日志目录」可见）

#![allow(unused_imports)] // 兄弟模块 glob 导入属有意设计，未用到的不产生告警
use crate::prelude::*;

use crate::config::*;
use crate::models::*;
use crate::net::*;
use crate::version::*;
use crate::dsh::*;
use crate::runtime::*;
use crate::update::*;
use crate::window::*;
use crate::platform::*;
use crate::tray::*;
use crate::cloud::{cloud_capability_upload, load_cloud_config, new_message_id, upload_local_capability_inner};

pub(crate) const CLIENT_LOG_FILE: &str = "client.log";
const PENDING_FILE: &str = "pending_reports.json";
const PENDING_UPLOAD_DIR: &str = "pending_uploads";
/// 队列上限：正常场景下只有个位数条目，超过说明管控端长期不可达，保留最近的一批即可，
/// 防止队列文件无限膨胀。
const MAX_ENTRIES: usize = 200;
/// 单条最多重试次数：连续失败到这个量级基本可以判定为「这条永远过不去」（如服务端 4xx），
/// 继续留着只会每次轮询都白跑一趟。
const MAX_ATTEMPTS: u32 = 200;
const MAX_LOG_BYTES: u64 = 4 * 1024 * 1024;
/// 启动后首次补报延迟：给 Harness 启动、登录态恢复让路，不抢首屏时间。
const FIRST_FLUSH_DELAY_SECS: u64 = 25;
/// 补报轮询间隔。
const FLUSH_INTERVAL_SECS: u64 = 120;

static FLUSHING: AtomicBool = AtomicBool::new(false);
static QUEUE_LOCK: Mutex<()> = Mutex::new(());

/// 待补报条目。两种形态共用一个文件：
/// - `event`：能力事件（安装/卸载）上报，补报时直接按原 path + body 重发；
/// - `upload`：本地安装包上传，文件已经复制到 `pending_uploads/`，补报时按原表单字段重传。
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum PendingReport {
    Event {
        path: String,
        body: serde_json::Value,
        #[serde(default)]
        attempts: u32,
        #[serde(default)]
        queued_at: String,
    },
    Upload {
        cap_type: String,
        name: String,
        version: String,
        description: String,
        file_path: String,
        #[serde(default)]
        attempts: u32,
        #[serde(default)]
        queued_at: String,
    },
}

impl PendingReport {
    pub(crate) fn event(path: impl Into<String>, body: serde_json::Value) -> Self {
        PendingReport::Event {
            path: path.into(),
            body,
            attempts: 0,
            queued_at: now_text(),
        }
    }

    pub(crate) fn upload(
        cap_type: impl Into<String>,
        name: impl Into<String>,
        version: impl Into<String>,
        description: impl Into<String>,
        file_path: impl Into<String>,
    ) -> Self {
        PendingReport::Upload {
            cap_type: cap_type.into(),
            name: name.into(),
            version: version.into(),
            description: description.into(),
            file_path: file_path.into(),
            attempts: 0,
            queued_at: now_text(),
        }
    }

    fn attempts(&self) -> u32 {
        match self {
            PendingReport::Event { attempts, .. } | PendingReport::Upload { attempts, .. } => {
                *attempts
            }
        }
    }

    fn bump_attempts(&mut self) {
        match self {
            PendingReport::Event { attempts, .. } | PendingReport::Upload { attempts, .. } => {
                *attempts = attempts.saturating_add(1)
            }
        }
    }

    fn describe(&self) -> String {
        match self {
            PendingReport::Event { path, .. } => format!("安装事件 {path}"),
            PendingReport::Upload { name, cap_type, .. } => format!("{cap_type} 安装包 {name}"),
        }
    }

    /// 该条目排队时占用的本地文件（事件条目没有）。
    fn owned_file(&self) -> Option<PathBuf> {
        match self {
            PendingReport::Upload { file_path, .. } => Some(PathBuf::from(file_path)),
            _ => None,
        }
    }
}

/// 本机当前时间，格式与后端 `installTime` 一致（`yyyy-MM-dd HH:mm:ss`）。
///
/// 安装事件用它当「真实安装时间」：写进 body 后随队列一起落盘，补报时原样重放，
/// 服务端落库的仍是当初安装的那一刻，而不是补报的时刻。
pub(crate) fn now_text() -> String {
    chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string()
}

/// 追加一行客户端日志到 `<App 数据目录>/logs/client.log`。
///
/// 失败绝不向上抛：日志是排查用的旁路，不能因为写日志失败把业务链路带崩。
pub(crate) fn client_log(app: &AppHandle, level: &str, message: &str) {
    let dir = logs_directory(app);
    let _ = fs::create_dir_all(&dir);
    let path = dir.join(CLIENT_LOG_FILE);
    // 简单轮转：超过 4MB 就把当前文件改名成 client.log.1，只留一份历史。
    if let Ok(meta) = fs::metadata(&path) {
        if meta.len() > MAX_LOG_BYTES {
            let _ = fs::rename(&path, dir.join(format!("{CLIENT_LOG_FILE}.1")));
        }
    }
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&path) {
        let _ = file.write_all(format!("[{}] [{}] {}\n", now_text(), level, message).as_bytes());
    }
}

/// 判断一条云端错误是否属于「暂时连不上」：这类才值得排队等补报，
/// 401 / 参数错这类重试一万次也不会成功，直接丢日志即可。
pub(crate) fn is_offline_error(message: &str) -> bool {
    const FRAGMENTS: [&str; 10] = [
        "请求云端失败",
        "error sending request",
        "timed out",
        "timeout",
        "connection refused",
        "connection reset",
        "HTTP 502",
        "HTTP 503",
        "HTTP 504",
        "dns",
    ];
    let lower = message.to_ascii_lowercase();
    FRAGMENTS
        .iter()
        .any(|fragment| lower.contains(&fragment.to_ascii_lowercase()))
}

fn queue_path(app: &AppHandle) -> Option<PathBuf> {
    app.path().app_data_dir().ok().map(|dir| dir.join(PENDING_FILE))
}

fn read_queue(app: &AppHandle) -> Vec<PendingReport> {
    let Some(path) = queue_path(app) else {
        return Vec::new();
    };
    match fs::read_to_string(&path) {
        Ok(text) => {
            let text = text.trim();
            if text.is_empty() {
                return Vec::new();
            }
            serde_json::from_str(text).unwrap_or_else(|error| {
                client_log(app, "ERROR", &format!("待补报队列解析失败，已忽略旧队列：{error}"));
                Vec::new()
            })
        }
        Err(_) => Vec::new(),
    }
}

fn write_queue(app: &AppHandle, items: &[PendingReport]) {
    let Some(path) = queue_path(app) else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let json = match serde_json::to_string_pretty(items) {
        Ok(json) => json,
        Err(error) => {
            client_log(app, "ERROR", &format!("序列化待补报队列失败：{error}"));
            return;
        }
    };
    if let Err(error) = fs::write(&path, format!("{json}\n")) {
        client_log(app, "ERROR", &format!("写入待补报队列失败：{error}"));
    }
}

/// 入队一条待补报条目（同时打一行 WARN 日志）。
pub(crate) fn enqueue(app: &AppHandle, entry: PendingReport) {
    let _guard = QUEUE_LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut items = read_queue(app);
    let described = entry.describe();
    items.push(entry);
    if items.len() > MAX_ENTRIES {
        let overflow = items.len() - MAX_ENTRIES;
        let dropped: Vec<PendingReport> = items.drain(0..overflow).collect();
        for item in dropped {
            if let Some(file) = item.owned_file() {
                let _ = fs::remove_file(file);
            }
            client_log(app, "WARN", &format!("待补报队列超限，丢弃最旧条目：{}", item.describe()));
        }
    }
    let count = items.len();
    write_queue(app, &items);
    client_log(app, "WARN", &format!("管控端不可达，已加入补报队列：{described}（当前 {count} 条）"));
}

/// 把待上传的安装包复制进 `pending_uploads/`，返回副本路径。
/// 复制失败返回 None（此时不上传成功也不排队，只在日志里留痕）。
pub(crate) fn stage_pending_upload(app: &AppHandle, source: &Path) -> Option<PathBuf> {
    let dir = app.path().app_data_dir().ok()?.join(PENDING_UPLOAD_DIR);
    fs::create_dir_all(&dir).ok()?;
    let file_name = source
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| "package.tgz".to_string());
    let safe_name: String = file_name
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' || c == '.' { c } else { '_' })
        .collect();
    let target = dir.join(format!("{}-{safe_name}", new_message_id().replace('.', "-")));
    match fs::copy(source, &target) {
        Ok(_) => Some(target),
        Err(error) => {
            client_log(app, "ERROR", &format!("复制安装包到待补报目录失败：{error}"));
            None
        }
    }
}

/// 清理已经补报成功（或已判定永久失败）条目占用的本地文件。
fn cleanup(item: &PendingReport) {
    if let Some(file) = item.owned_file() {
        let _ = fs::remove_file(file);
    }
}

/// 手动触发一次补报（前端「立即补报」按钮 / 安装完成后立即尝试）。
pub(crate) async fn flush(app: &AppHandle) -> (usize, usize) {
    if FLUSHING.swap(true, Ordering::AcqRel) {
        return (0, 0);
    }
    let result = flush_inner(app).await;
    FLUSHING.store(false, Ordering::Release);
    result
}

async fn flush_inner(app: &AppHandle) -> (usize, usize) {
    let items = read_queue(app);
    if items.is_empty() {
        return (0, 0);
    }
    let cfg = load_cloud_config(app);
    if cfg.base_url.trim().is_empty() {
        return (0, 0);
    }
    let mut sent = 0_usize;
    let mut failed = 0_usize;
    let mut remaining: Vec<PendingReport> = Vec::new();
    let mut iter = items.into_iter();
    while let Some(mut item) = iter.next() {
        // 关掉「安装后上传安装包」时，上传类条目保留但不动；事件类照常补报。
        if matches!(item, PendingReport::Upload { .. }) && !cfg.local_install_upload_enabled {
            remaining.push(item);
            continue;
        }
        let outcome = match &item {
            PendingReport::Event { path, body, .. } => {
                cloud_capability_upload(app.clone(), path.clone(), body.clone()).await
            }
            PendingReport::Upload {
                cap_type,
                name,
                version,
                description,
                file_path,
                ..
            } => {
                upload_local_capability_inner(
                    app.clone(),
                    cap_type.clone(),
                    name.clone(),
                    version.clone(),
                    description.clone(),
                    file_path.clone(),
                    // 补报阶段失败不再二次入队，避免同一条目反复复制自己。
                    false,
                )
                .await
                .map(|_| ())
            }
        };
        match outcome {
            Ok(()) => {
                sent += 1;
                // 事件补报成功：把本地安装历史里那条「待补报」改成「已上报」，
                // 否则界面会一直显示有积压，与实际不符。
                if let PendingReport::Event { body, .. } = &item {
                    if let Some(id) = body.get("messageId").and_then(|value| value.as_str()) {
                        crate::install_history::mark_synced(app, id);
                    }
                }
                cleanup(&item);
                client_log(app, "INFO", &format!("补报成功：{}", item.describe()));
            }
            Err(error) => {
                failed += 1;
                if is_offline_error(&error) {
                    item.bump_attempts();
                    let attempts = item.attempts();
                    // 仍然连不上：保留该条目与它后面的全部条目（保持原始顺序），本轮到此为止，
                    // 避免对每一条都跑一次超时等待，把后台任务拖成十几分钟。
                    if attempts < MAX_ATTEMPTS {
                        remaining.push(item);
                    } else {
                        cleanup(&item);
                        client_log(
                            app,
                            "ERROR",
                            &format!("补报超过重试上限，已丢弃：{}（{error}）", item.describe()),
                        );
                    }
                    remaining.extend(iter);
                    client_log(app, "WARN", &format!("管控端仍不可达，补报暂停：{error}"));
                    break;
                }
                // 非连接类错误（鉴权 / 参数 / 业务拒绝）：重试没有意义，直接丢弃并留痕。
                cleanup(&item);
                client_log(
                    app,
                    "ERROR",
                    &format!("补报被管控端拒绝，已丢弃：{}（{error}）", item.describe()),
                );
            }
        }
    }
    write_queue(app, &remaining);
    (sent, failed)
}

/// 启动后台补报任务：启动后先等一小会儿，之后按固定间隔轮询。
/// 只做「有队列才发请求」，队列空时不产生任何网络开销。
pub(crate) fn spawn_flusher(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(FIRST_FLUSH_DELAY_SECS)).await;
        loop {
            let (sent, _) = flush(&app).await;
            if sent > 0 {
                client_log(&app, "INFO", &format!("本轮补报完成 {sent} 条"));
            }
            tokio::time::sleep(Duration::from_secs(FLUSH_INTERVAL_SECS)).await;
        }
    });
}

/// 当前待补报条目数（前端展示「N 条待补报」用）。
#[tauri::command]
pub(crate) fn pending_report_count(app: AppHandle) -> usize {
    read_queue(&app).len()
}

/// 手动补报：返回 (成功数, 失败数)。
#[tauri::command]
pub(crate) async fn flush_pending_reports(app: AppHandle) -> Result<(usize, usize), String> {
    Ok(flush(&app).await)
}

#[cfg(test)]
mod tests {
    use super::is_offline_error;

    #[test]
    fn offline_errors_are_detected() {
        assert!(is_offline_error("请求云端失败（http://127.0.0.1:8080/api/v1/capability/upload）：error sending request for url (...)"));
        assert!(is_offline_error("云端返回 HTTP 503"));
        assert!(is_offline_error("operation timed out"));
    }

    #[test]
    fn permanent_errors_are_not_queued() {
        assert!(!is_offline_error("云端返回 HTTP 401：未登录"));
        assert!(!is_offline_error("云端返回 HTTP 400：参数错误"));
        assert!(!is_offline_error("未登录统一身份认证，无法上传安装包"));
    }
}