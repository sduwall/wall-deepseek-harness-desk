//! 本机安装历史（插件中心「安装记录」tab 的数据源）。
//!
//! 与 [`crate::report_queue`] 的分工：
//! - `report_queue` 只装「该上报但没上报成功」的条目，补报成功即删除；
//! - 这里是**全量本地流水**，上报成功、待补报、被服务端拒绝都留下一条，
//!   因此在断网 / 未登录 / 管控端不可达时，用户仍然能回看自己在这台机器上装过什么。
//!
//! 落盘 `<App 数据目录>/install_history.json`，最新一条在最前面，最多保留
//! [`MAX_ENTRIES`] 条（超出丢弃最旧的），避免文件无界增长。
//!
//! 记录时机：[`crate::dsh::report_install_event`] 里上报尝试结束之后写一条，
//! 所以 `sync` 字段能反映这次上报的真实结果（synced / pending / failed）。

use crate::prelude::*;

use crate::report_queue::client_log;

const HISTORY_FILE: &str = "install_history.json";
/// 历史条数上限。一条约 300~500 字节，500 条约 200KB，读写一次都在毫秒级。
const MAX_ENTRIES: usize = 500;

/// 一条本地安装/卸载记录。
///
/// 字段名用 camelCase 直接对上前端 `InstallHistoryEntry`，省掉一层手工映射。
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct InstallHistoryEntry {
    /// 事件幂等键（与上报给管控端的 messageId 同一个值），也用作前端列表 key。
    pub id: String,
    /// 能力编码（插件包名 / 技能名）。
    pub cap_code: String,
    /// 展示名称；与 cap_code 相同时前端不再重复渲染。
    #[serde(default)]
    pub cap_name: Option<String>,
    /// PLUGIN / SKILL。
    pub cap_kind: String,
    /// LOCAL 本机安装 / CATALOG 目录安装。
    pub cap_source: String,
    /// 1 安装 / 0 卸载。
    pub action: i32,
    /// 1 成功 / 0 失败（当前只记录成功的生命周期事件，字段为后续留口）。
    pub status: i32,
    /// 装上的真实版本（卸载记录为卸载前的版本）。
    #[serde(default)]
    pub version: Option<String>,
    /// 交给 pnpm 的原始依赖规格，如 `pkg@1.2.3` / `file:…`。
    #[serde(default)]
    pub package_spec: Option<String>,
    /// 实际取包的仓库根地址；没指定仓库（走 profile 默认 .npmrc）时为 None。
    #[serde(default)]
    pub registry_url: Option<String>,
    /// 本机实测安装耗时（毫秒）；卸载记录为 None。
    #[serde(default)]
    pub duration_ms: Option<u64>,
    /// 事件发生时刻（本机时间 `yyyy-MM-dd HH:mm:ss`），与上报的 installTime 同源。
    pub occurred_at: String,
    /// dsh 环境 / Profile 名。
    #[serde(default)]
    pub profile: String,
    /// 上报状态：`synced` 已上报 / `pending` 已进补报队列 / `failed` 上报失败未入队。
    pub sync: String,
}

fn history_path(app: &AppHandle) -> Option<PathBuf> {
    app.path().app_data_dir().ok().map(|dir| dir.join(HISTORY_FILE))
}

fn read_all(app: &AppHandle) -> Vec<InstallHistoryEntry> {
    let Some(path) = history_path(app) else {
        return Vec::new();
    };
    let Ok(text) = fs::read_to_string(&path) else {
        return Vec::new();
    };
    let text = text.trim();
    if text.is_empty() {
        return Vec::new();
    }
    serde_json::from_str(text).unwrap_or_else(|error| {
        // 文件被外部改坏时不要让整个 tab 崩掉：留日志、按空历史处理。
        client_log(app, "ERROR", &format!("安装历史解析失败，已忽略旧文件：{error}"));
        Vec::new()
    })
}

fn write_all(app: &AppHandle, items: &[InstallHistoryEntry]) {
    let Some(path) = history_path(app) else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    match serde_json::to_string_pretty(items) {
        Ok(json) => {
            if let Err(error) = fs::write(&path, format!("{json}\n")) {
                client_log(app, "ERROR", &format!("写入安装历史失败：{error}"));
            }
        }
        Err(error) => client_log(app, "ERROR", &format!("序列化安装历史失败：{error}")),
    }
}

/// 插入到最前面并裁剪到上限。抽成纯函数便于单测（不需要 AppHandle）。
fn push_trimmed(items: &mut Vec<InstallHistoryEntry>, entry: InstallHistoryEntry) {
    items.insert(0, entry);
    if items.len() > MAX_ENTRIES {
        items.truncate(MAX_ENTRIES);
    }
}

/// 追加一条安装历史（best-effort：写盘失败只留日志，绝不影响安装/上报链路）。
pub(crate) fn record(app: &AppHandle, entry: InstallHistoryEntry) {
    let mut items = read_all(app);
    push_trimmed(&mut items, entry);
    write_all(app, &items);
}

/// 补报成功后把对应条目的 sync 从 `pending` 改成 `synced`。
///
/// 安装当时管控端不可达 → 历史里写的是「待补报」；等后台补报成功，
/// 界面不该继续显示「待补报」，否则用户会以为还有积压。找不到该 id（例如历史被清空）直接忽略。
pub(crate) fn mark_synced(app: &AppHandle, id: &str) {
    let mut items = read_all(app);
    let mut changed = false;
    for item in items.iter_mut() {
        if item.id == id && item.sync != "synced" {
            item.sync = "synced".to_string();
            changed = true;
        }
    }
    if changed {
        write_all(app, &items);
    }
}

/// 读取本机安装历史（最新在前）。`limit` 为空取全部（最多 [`MAX_ENTRIES`] 条）。
#[tauri::command]
pub(crate) fn list_install_history(
    app: AppHandle,
    limit: Option<usize>,
) -> Result<Vec<InstallHistoryEntry>, String> {
    let mut items = read_all(&app);
    if let Some(limit) = limit {
        items.truncate(limit);
    }
    Ok(items)
}

/// 清空本机安装历史（只删本地文件，不影响管控端已落库的记录）。
#[tauri::command]
pub(crate) fn clear_install_history(app: AppHandle) -> Result<usize, String> {
    let removed = read_all(&app).len();
    let Some(path) = history_path(&app) else {
        return Err("取不到应用数据目录，无法清理安装历史".to_string());
    };
    match fs::remove_file(&path) {
        Ok(()) => {
            client_log(&app, "INFO", &format!("已清空本机安装历史（{removed} 条）"));
            Ok(removed)
        }
        // 文件本来就不存在：视为已清空，不让前端弹错。
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(0),
        Err(error) => Err(format!("清理安装历史失败：{error}")),
    }
}

#[cfg(test)]
mod tests {
    use super::{push_trimmed, InstallHistoryEntry, MAX_ENTRIES};

    fn entry(id: &str) -> InstallHistoryEntry {
        InstallHistoryEntry {
            id: id.to_string(),
            cap_code: "dsh-demo".to_string(),
            cap_name: Some("示例插件".to_string()),
            cap_kind: "PLUGIN".to_string(),
            cap_source: "LOCAL".to_string(),
            action: 1,
            status: 1,
            version: Some("1.0.0".to_string()),
            package_spec: Some("dsh-demo@1.0.0".to_string()),
            registry_url: Some("https://registry.npmmirror.com".to_string()),
            duration_ms: Some(1234),
            occurred_at: "2026-12-08 10:00:00".to_string(),
            profile: "web".to_string(),
            sync: "synced".to_string(),
        }
    }

    #[test]
    fn newest_entry_comes_first() {
        let mut items = Vec::new();
        push_trimmed(&mut items, entry("a"));
        push_trimmed(&mut items, entry("b"));
        assert_eq!(items[0].id, "b");
        assert_eq!(items[1].id, "a");
    }

    #[test]
    fn history_is_capped_and_drops_oldest() {
        let mut items = Vec::new();
        for index in 0..(MAX_ENTRIES + 5) {
            push_trimmed(&mut items, entry(&format!("id-{index}")));
        }
        assert_eq!(items.len(), MAX_ENTRIES);
        assert_eq!(items[0].id, format!("id-{}", MAX_ENTRIES + 4));
        // 最旧的 5 条被裁掉
        assert_eq!(items[MAX_ENTRIES - 1].id, "id-5");
    }

    #[test]
    fn entry_round_trips_through_json() {
        let original = entry("round-trip");
        let json = serde_json::to_string(&original).unwrap();
        // 前端按 camelCase 读取，字段名不能漂移
        assert!(json.contains("\"capCode\""));
        assert!(json.contains("\"registryUrl\""));
        assert!(json.contains("\"durationMs\""));
        let parsed: InstallHistoryEntry = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, original);
    }
}