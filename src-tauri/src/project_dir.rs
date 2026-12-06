//! 对话工作目录健康检查与修复。
//!
//! dsh 的每个工作区（`<dsh_home>/storages/workspace.json`）记录着一个绝对路径，
//! 会话里一旦发生「仓库搬家 / 目录改名 / 盘符变更」，这个路径就指向不存在的目录：
//! dsh 的 shell 工具会把不存在的目录当成 working-directory，于是每轮对话都报
//! `working-directory: directory does not exist`，而用户看到的只是一句英文报错。
//!
//! 这里做三件事：
//! 1. `project_dir_status`：列出所有工作区及其目录是否存在，供前端提示；
//! 2. `project_dir_candidates`：在旧路径的同级 / 上一级目录里找「同名目录」，
//!    覆盖最常见的搬家场景（`a/repo` → `a/proj/repo`），让用户一键修复；
//! 3. `project_dir_repair`：把指定工作区的路径改成新值，并把会话缓存里记录的旧路径
//!    一并替换（否则老会话继续按旧 cwd 跑），改写前先备份 workspace.json。
//!
//! 只动「路径」这一类纯元数据，不触碰会话正文、profile 配置与任何凭据。

use serde::Serialize;
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};

use crate::workspace::dsh_home_dir;

/// 工作区条目（前端展示用）。
#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProjectWorkspace {
    pub id: String,
    pub title: String,
    pub path: String,
    /// 目录当前是否存在（不存在即需要修复）。
    pub exists: bool,
}

/// 工作目录健康快照。
#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProjectDirStatus {
    pub workspaces: Vec<ProjectWorkspace>,
    /// 目录不存在的工作区数量；为 0 时前端不应展示提示。
    pub broken: usize,
    /// workspace.json 的完整路径（提示里展示，便于用户自己检查）。
    pub storage_path: String,
    /// workspace.json 是否存在：不存在说明 dsh 还没初始化，不应当报错。
    pub storage_exists: bool,
    /// 本次修复时同步改写的会话缓存文件数（仅 repair 返回时非 0）。
    #[serde(skip_serializing_if = "is_zero")]
    pub repaired_sessions: usize,
}

fn is_zero(value: &usize) -> bool {
    *value == 0
}

/// dsh 数据根目录（复用 workspace 模块的解析：DSH_HOME 优先，否则 ~/.dsh）。
fn dsh_home() -> PathBuf {
    dsh_home_dir()
}

fn workspace_storage_path() -> PathBuf {
    dsh_home().join("storages").join("workspace.json")
}

fn read_storage() -> Result<(PathBuf, Value), String> {
    let path = workspace_storage_path();
    if !path.is_file() {
        return Err(format!("未找到 dsh 工作区记录：{}", path.display()));
    }
    let text = fs::read_to_string(&path)
        .map_err(|e| format!("读取工作区记录失败（{}）：{e}", path.display()))?;
    let doc: Value = serde_json::from_str(&text)
        .map_err(|e| format!("解析工作区记录失败（{}）：{e}", path.display()))?;
    Ok((path, doc))
}

/// 从 workspace.json 文档里收集工作区列表。
///
/// 结构由 dsh 维护（`tables.workspaces.<id>`），这里只读 `path` / `title`，
/// 字段缺失时用安全默认值，避免 dsh 升级改结构就把提示整块搞挂。
fn collect_workspaces(doc: &Value) -> Vec<ProjectWorkspace> {
    let mut out = Vec::new();
    let Some(table) = doc.get("tables").and_then(|t| t.get("workspaces")).and_then(|w| w.as_object())
    else {
        return out;
    };
    for (id, entry) in table {
        let path = entry.get("path").and_then(|p| p.as_str()).unwrap_or("").to_string();
        if path.is_empty() {
            continue;
        }
        out.push(ProjectWorkspace {
            id: id.clone(),
            title: entry
                .get("title")
                .and_then(|t| t.as_str())
                .unwrap_or("")
                .to_string(),
            exists: Path::new(&path).is_dir(),
            path,
        });
    }
    // 稳定顺序：先按路径，避免每次打开提示顺序乱跳。
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

fn snapshot_from(doc: &Value, repaired_sessions: usize) -> ProjectDirStatus {
    let workspaces = collect_workspaces(doc);
    let broken = workspaces.iter().filter(|w| !w.exists).count();
    ProjectDirStatus {
        workspaces,
        broken,
        storage_path: workspace_storage_path().to_string_lossy().to_string(),
        storage_exists: workspace_storage_path().is_file(),
        repaired_sessions,
    }
}

/// 读取当前工作区健康状态；dsh 尚未初始化时返回「无工作区」而非报错。
#[tauri::command]
pub(crate) fn project_dir_status() -> ProjectDirStatus {
    match read_storage() {
        Ok((_, doc)) => snapshot_from(&doc, 0),
        Err(_) => ProjectDirStatus {
            workspaces: Vec::new(),
            broken: 0,
            storage_path: workspace_storage_path().to_string_lossy().to_string(),
            storage_exists: false,
            repaired_sessions: 0,
        },
    }
}

/// 在旧路径的同级、上一级目录里查找同名目录（最多 5 个候选）。
///
/// 只做「名字完全相同」的匹配，不猜前缀、不做模糊匹配：修复路径属于改写 dsh 状态，
/// 猜错会把会话指到别的项目里去，宁可让用户手填。
#[tauri::command]
pub(crate) fn project_dir_candidates(broken_path: String) -> Vec<String> {
    find_candidates(Path::new(&broken_path))
}

fn find_candidates(broken: &Path) -> Vec<String> {
    let Some(name) = broken.file_name() else {
        return Vec::new();
    };
    let mut out: Vec<String> = Vec::new();
    let mut push = |candidate: PathBuf| {
        if candidate.is_dir() {
            let text = candidate.to_string_lossy().to_string();
            if !out.contains(&text) && out.len() < 5 {
                out.push(text);
            }
        }
    };
    if let Some(parent) = broken.parent() {
        // 1) 兄弟目录：a/repo → a/<任意目录>/repo
        if let Ok(entries) = fs::read_dir(parent) {
            for entry in entries.flatten() {
                push(entry.path().join(name));
            }
        }
        // 2) 上一层：仓库被多包了一层经常出现在这里（work/a/repo → work/parent/a/repo）
        if let Some(grand) = parent.parent() {
            if let Ok(entries) = fs::read_dir(grand) {
                for entry in entries.flatten() {
                    let nested = entry.path().join(parent.file_name().unwrap_or_default()).join(name);
                    push(nested);
                }
            }
        }
    }
    out
}

/// JSON 字符串里路径的转义形态（去掉首尾引号），用于在原文里定位旧路径。
fn escaped_path(path: &str) -> String {
    serde_json::to_string(path)
        .unwrap_or_default()
        .trim_matches('"')
        .to_string()
}

/// 把会话缓存文本里记录的旧 cwd 替换成新路径，返回（新文本, 命中次数）。
fn replace_cwd_in_text(text: &str, old_path: &str, new_path: &str) -> (String, usize) {
    let old = escaped_path(old_path);
    if old.is_empty() {
        return (text.to_string(), 0);
    }
    let hits = text.matches(old.as_str()).count();
    if hits == 0 {
        return (text.to_string(), 0);
    }
    (text.replace(&old, &escaped_path(new_path)), hits)
}

/// 把指定工作区的 path 改成新值，返回被替换掉的旧路径。
fn rewrite_workspace_path(doc: &mut Value, workspace_id: &str, new_path: &str) -> Result<String, String> {
    let entry = doc
        .get_mut("tables")
        .and_then(|t| t.get_mut("workspaces"))
        .and_then(|w| w.get_mut(workspace_id))
        .ok_or_else(|| format!("工作区记录里找不到 id={workspace_id} 的条目"))?;
    let old = entry
        .get("path")
        .and_then(|p| p.as_str())
        .unwrap_or("")
        .to_string();
    let obj = entry
        .as_object_mut()
        .ok_or_else(|| "工作区条目格式异常（不是对象）".to_string())?;
    obj.insert("path".to_string(), Value::String(new_path.to_string()));
    Ok(old)
}

/// 把 dsh 会话缓存（索引 + 每个会话文件）里的旧 cwd 替换成新路径，返回改动文件数。
fn rewrite_session_caches(old_path: &str, new_path: &str) -> usize {
    let storages = dsh_home().join("storages");
    let mut changed = 0;
    let mut rewrite = |path: &Path| {
        let Ok(text) = fs::read_to_string(path) else {
            return;
        };
        let (next, hits) = replace_cwd_in_text(&text, old_path, new_path);
        if hits > 0 && fs::write(path, next).is_ok() {
            changed += 1;
        }
    };
    rewrite(&storages.join("session_projcache.json"));
    if let Ok(entries) = fs::read_dir(storages.join("session_projcache").join("sessions")) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("json") {
                rewrite(&path);
            }
        }
    }
    changed
}

/// 修复：把某个工作区指向新目录，并同步会话缓存里的旧路径。
///
/// 写盘前先复制一份 `workspace.json.bak`，任何一步失败都不会破坏原文件。
#[tauri::command]
pub(crate) fn project_dir_repair(
    workspace_id: String,
    new_path: String,
) -> Result<ProjectDirStatus, String> {
    let trimmed = new_path.trim();
    if trimmed.is_empty() {
        return Err("请填写新的工作目录路径。".to_string());
    }
    let target = Path::new(trimmed);
    if !target.is_dir() {
        return Err(format!("目录不存在或不可访问：{trimmed}"));
    }
    let (storage, mut doc) = read_storage()?;
    let old_path = rewrite_workspace_path(&mut doc, &workspace_id, trimmed)?;
    // 备份：同一目录下只保留最近一份 .bak，够回滚且不堆垃圾。
    let backup = storage.with_file_name("workspace.json.bak");
    fs::copy(&storage, &backup)
        .map_err(|e| format!("备份工作区记录失败（{}）：{e}", backup.display()))?;
    let json = serde_json::to_string_pretty(&doc)
        .map_err(|e| format!("序列化工作区记录失败：{e}"))?;
    fs::write(&storage, json).map_err(|e| format!("写入工作区记录失败：{e}"))?;
    let repaired_sessions = if old_path.is_empty() || old_path == trimmed {
        0
    } else {
        rewrite_session_caches(&old_path, trimmed)
    };
    Ok(snapshot_from(&doc, repaired_sessions))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc_with(path: &str) -> Value {
        serde_json::json!({
            "tables": { "workspaces": {
                "w1": { "path": path, "title": "repo", "sessionIds": [] }
            }}
        })
    }

    #[test]
    fn collect_flags_missing_directory() {
        let doc = doc_with("C:\\definitely\\not\\here\\repo");
        let workspaces = collect_workspaces(&doc);
        assert_eq!(workspaces.len(), 1);
        assert!(!workspaces[0].exists, "不存在的目录必须被标记为需要修复");
        assert_eq!(workspaces[0].title, "repo");
    }

    #[test]
    fn collect_handles_unknown_shape() {
        // dsh 升级改了结构也不能 panic：返回空列表，前端自然不展示提示。
        let doc = serde_json::json!({ "unit": { "name": "workspace" } });
        assert!(collect_workspaces(&doc).is_empty());
    }

    #[test]
    fn rewrite_workspace_path_returns_old_path() {
        let mut doc = doc_with("C:\\old\\repo");
        let old = rewrite_workspace_path(&mut doc, "w1", "C:\\new\\proj\\repo").unwrap();
        assert_eq!(old, "C:\\old\\repo");
        assert_eq!(doc["tables"]["workspaces"]["w1"]["path"], "C:\\new\\proj\\repo");
    }

    #[test]
    fn rewrite_workspace_path_rejects_unknown_id() {
        let mut doc = doc_with("C:\\old\\repo");
        assert!(rewrite_workspace_path(&mut doc, "nope", "C:\\new").is_err());
    }

    #[test]
    fn session_cache_replacement_matches_escaped_path() {
        // 会话缓存里路径是 JSON 转义过的（双反斜杠），必须按转义形态匹配才能命中。
        let text = r#"{"cwd":"C:\\old\\repo","id":"s1"}"#;
        let (next, hits) = replace_cwd_in_text(text, r"C:\old\repo", r"C:\new\proj\repo");
        assert_eq!(hits, 1);
        assert!(next.contains(r"C:\\new\\proj\\repo"));
        assert!(!next.contains(r"C:\\old\\repo"));
    }

    #[test]
    fn session_cache_replacement_is_noop_when_absent() {
        let text = r#"{"cwd":"C:\\other"}"#;
        let (next, hits) = replace_cwd_in_text(text, r"C:\old\repo", r"C:\new");
        assert_eq!(hits, 0);
        assert_eq!(next, text);
    }

    #[test]
    fn candidates_find_nested_same_name_dir() {
        // 造 a/repo（不存在）与 a/proj/repo（存在），应能给出 a/proj/repo 这一个候选。
        let root = std::env::temp_dir().join(format!("pd-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let nested = root.join("proj").join("repo");
        fs::create_dir_all(&nested).unwrap();
        let broken = root.join("repo");
        let found = find_candidates(&broken);
        assert_eq!(found.len(), 1, "应只命中同名目录，got {found:?}");
        assert!(found[0].ends_with("proj\\repo") || found[0].ends_with("proj/repo"));
        let _ = fs::remove_dir_all(&root);
    }
}