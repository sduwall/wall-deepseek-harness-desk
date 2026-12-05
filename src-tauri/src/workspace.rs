//! 工作台（workspace）本地物化。
//!
//! 一个工作台归属一个 dsh profile，**共享**该 profile 的 `node_modules`
//! （依赖不重复安装，比 profile 更轻量），但启用插件、技能与会话存储相互隔离。
//!
//! 隔离完全由 dsh 原生能力兑现，不改 dsh 本体：
//!
//! | 层 | 机制 | 依据 |
//! |---|---|---|
//! | 插件启用 | 生成 cordis patch 层，对白名单外的插件 id 置 `disabled: true` | `EntryOptions.disabled` 是一等字段；`applyEntryPatches` 按 id 覆盖字段 |
//! | 技能可见 | patch 覆盖 `skill-filesystem` 的 `customSkillDirs` + `includeDefaultRoots: false` | `dsh-skill-filesystem` 的 `Config` |
//! | 会话隔离 | patch 覆盖 `session-persistence-jsonl` 的 `root` | `dsh-session-persistence-jsonl` 的 `Config.root` |
//!
//! 关键点：patch 中 id 未命中当前 profile 的 entry 时只会产生一条 Loader 警告并跳过，
//! 因此「按白名单裁剪」可以安全地跨 profile 复用同一份 patch。
//!
//! 工作台产物放在 `<dshHome>/workspaces/<code>/`，**不放** `profiles/` 下——
//! 否则 `list_profiles` 会把它们当独立 profile 列出来，且无法共享父 profile 的依赖。

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::dsh_profile_dump;

/// dsh entry id：本地文件系统技能提供者（其发现根目录由 config 决定）。
const ENTRY_SKILL_FILESYSTEM: &str = "skill-filesystem";
/// dsh entry id：JSONL 会话持久化后端（会话文件根目录由 config.root 决定）。
const ENTRY_SESSION_PERSISTENCE: &str = "session-persistence-jsonl";
/// dsh entry id：Langfuse 会话遥测后端（由 @sduwall/dsh-langfuse 的 patch 插入）。
/// 属于可观测性基础设施：工作台白名单裁剪不得禁用，否则 trace 静默丢失。
const ENTRY_SESSION_TELEMETRY_LANGFUSE: &str = "session-telemetry-langfuse";

/// 不参与「白名单裁剪」的**基础设施类 entry**。
///
/// 这些 entry 承载的是工作台运行所必需的能力（会话存储、宿主 web 服务、
/// 可观测性上报），而非「可按场景取舍的插件」。若把它们一并禁用：
///
/// * `session-persistence-jsonl` 被禁用 → 会话根本不落盘，root 重定向形同虚设，
///   工作台之间不再有「各自独立会话」可言；
/// * `webserver` 被禁用 → 桌面端 iframe 连不上后端，客户端直接不可用；
/// * `web-startup` / `web` 被禁用 → `webserver` 拿不到 `webStartup` 服务、
///   `web-runtime` 又缺 `webServer`/`webStartup`，启动直接停在
///   「required plugin did not activate」，工作台切换必然失败；
/// * `session-telemetry-langfuse` 被禁用 → 工作台模式下 Langfuse trace 静默丢失，
///   而遥测后端不在业务白名单里，必然会被误裁。
///
/// 因此白名单裁剪只作用于「业务插件」，基础设施 entry 恒定启用，
/// 其隔离靠 config 重定向（root / customSkillDirs）而非 disabled。
const INFRASTRUCTURE_ENTRY_IDS: &[&str] = &[
    ENTRY_SESSION_PERSISTENCE,
    ENTRY_SESSION_TELEMETRY_LANGFUSE,
    "webserver",
    "web-startup",
    "web",
    "web-runtime",
    "api-remotes",
    "web-token",
    "web-ui",
    "web-client",
];

/// 工作台物化产物目录名（位于 `<dshHome>/workspaces/` 下）。
const WORKSPACES_DIR: &str = "workspaces";
/// 工作台 cordis patch 文件名。
const WORKSPACE_PATCH_FILENAME: &str = "cordis.workspace.patch.yml";
/// 工作台技能根目录名。
const WORKSPACE_SKILLS_DIR: &str = "skills";
/// 工作台会话存储根目录名。
const WORKSPACE_SESSIONS_DIR: &str = "sessions";

/// 工作台定义（由前端从管控端拉取后传入）。
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceSpec {
    /// 工作台唯一码，同时是本地目录名。
    pub workspace_code: String,
    /// 归属的 dsh profile 名；启动时用它选中 profile，从而共享其 node_modules。
    pub profile_code: String,
    /// 启用的插件 id 白名单；空表示不裁剪（全量启用父 profile 的插件）。
    #[serde(default)]
    pub plugin_ids: Vec<String>,
    /// 该工作台可见的技能目录名；空表示沿用默认技能根。
    #[serde(default)]
    pub skills: Vec<String>,
}

/// 物化结果。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceMaterialization {
    /// 工作台目录。
    pub dir: String,
    /// 生成的 cordis patch 文件路径（启动时用 `--patch` 传入）。
    pub patch_path: String,
    /// 归属的 profile 名。
    pub profile_code: String,
    /// 技能根目录；为空表示沿用默认技能根（未裁剪）。
    pub skills_dir: Option<String>,
    /// 会话存储根目录。
    pub sessions_dir: String,
    /// 实际被禁用的插件 id（白名单外且在父 profile 中存在的）。
    pub disabled_plugin_ids: Vec<String>,
    /// 插件清单来源：`dump` = 读自 profile 真实 entry 树；`fallback` =
    /// 取不到 dump，退回调用方传入的白名单并集（隔离强度下降但不误禁）。
    pub plugin_inventory_source: String,
}

/// 计算 dsh home 根目录：优先 `DSH_HOME`，否则 `~/.dsh`。
pub fn dsh_home_dir() -> PathBuf {
    std::env::var_os("DSH_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".dsh"))
}

fn home_dir() -> PathBuf {
    dirs_next_home()
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
        .or_else(|| std::env::var_os("USERPROFILE").map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// 取用户主目录。优先 `HOME`，再 `USERPROFILE`（Windows）。
fn dirs_next_home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("USERPROFILE").map(PathBuf::from))
}

/// 工作台目录：`<dshHome>/workspaces/<code>`。
pub fn workspace_dir(dsh_home: &Path, code: &str) -> PathBuf {
    dsh_home.join(WORKSPACES_DIR).join(code)
}

/// 生成工作台 cordis patch 内容。
///
/// * `allowed` 为空 → 不产出任何 `disabled` 条目（全量启用父 profile 的插件）。
/// * `allowed` 非空 → 需要知道「父 profile 里有哪些插件」才能裁剪。调用方
///   通过 `known_plugin_ids` 传入（**应当**来自 `dsh --profile X --dump-config`
///   的真实 entry 清单），两者之差即为待禁用集合。
/// * `profile_dump` 为 Some 时，额外处理 **preset 内嵌插件**：这些插件位于
///   preset 的 `config.plugins` 数组里，顶层 id patch 命不中（实测会
///   `patch: entry "persona" not found` 并被跳过），只能整体重写 preset 的
///   `config` 来禁用它们。缺了这段，preset 里的插件会绕过隔离继续生效。
///
/// 返回 `(patch 文本, 被禁用的插件 id 列表)`。
pub fn build_patch_yaml(
    workspace_dir: &Path,
    allowed_plugin_ids: &[String],
    known_plugin_ids: &[String],
    skills: &[String],
) -> (String, Vec<String>) {
    build_patch_yaml_with_dump(workspace_dir, allowed_plugin_ids, known_plugin_ids, skills, None)
}

/// 与 [`build_patch_yaml`] 相同，但额外提供 profile 的 dump 原文，
/// 用于重写 preset 内嵌插件（见 [`build_patch_yaml_with_dump`] 的说明）。
pub fn build_patch_yaml_with_dump(
    workspace_dir: &Path,
    allowed_plugin_ids: &[String],
    known_plugin_ids: &[String],
    skills: &[String],
    profile_dump: Option<&str>,
) -> (String, Vec<String>) {
    let mut lines: Vec<String> = Vec::new();
    lines.push("# 由 Wall Harness Desk 自动生成的工作台 patch 层（勿手工编辑）。".to_string());
    lines.push("# 在父 profile 的所有 patch 层之后应用：按 id 裁剪启用插件，并重定向技能与会话存储根。".to_string());

    let mut disabled: Vec<String> = Vec::new();
    // 白名单与 profile 真实 entry id 完全对不上（管控端配置过期、profile 换过、
    // 写的是包名而不是 entry id）时不做裁剪：此时「按白名单裁剪」会把这个 profile
    // 的插件全禁掉（连 web shell 一起），工作台一启动就只剩一个 404 的空壳。
    // 宁可退回「不裁剪 + 只隔离会话/技能」，也不要物化出一个打不开的工作台。
    let whitelist_hits = allowed_plugin_ids
        .iter()
        .any(|a| known_plugin_ids.iter().any(|k| k.trim() == a.trim()));
    if !allowed_plugin_ids.is_empty() && !whitelist_hits {
        lines.push("# 注意：管控端下发的插件白名单与当前 profile 的 entry id 无一匹配，".to_string());
        lines.push("# 已按「不裁剪」处理（否则会把 web shell 也禁掉，工作台无法启动）。".to_string());
    }
    if !allowed_plugin_ids.is_empty() && whitelist_hits {
        for id in known_plugin_ids {
            let trimmed = id.trim();
            if trimmed.is_empty() || allowed_plugin_ids.iter().any(|a| a.trim() == trimmed) {
                continue;
            }
            // preset 本身是 agent 能力的载体（内含 persona / tool-* 等），
            // 整体禁用会让工作台失去 agent。它由下面的「preset 重写」段落
            // 精细处理（只禁内嵌的白名单外插件），故此处跳过。
            if trimmed.starts_with("preset-") {
                continue;
            }
            // 基础设施 entry 恒定启用（禁用会让会话隔离失效或客户端断连），
            // 其隔离靠 config 重定向而非 disabled。
            if INFRASTRUCTURE_ENTRY_IDS.contains(&trimmed) {
                continue;
            }
            if disabled.iter().any(|d| d == trimmed) {
                continue;
            }
            disabled.push(trimmed.to_string());
            lines.push(format!("- id: {}", trimmed));
            lines.push("  disabled: true".to_string());
        }
    }

    // 技能可见性：把发现根指向工作台自有目录，并关掉默认根（~/.dsh/skills），
    // 如此工作台只能看到自己技能目录里的技能。
    //
    // 注意落点：在 web profile 下 host 层的 `skill-filesystem` 被 web-app bundle
    // 禁用（`disabled: true`），真正生效的是 **preset 内部**那一行
    // （preset-standard / preset-ptc / preset-minimal / preset-cordis）。
    // 因此这里同时改写顶层与各 preset 内的 `skill-filesystem`。
    if !skills.is_empty() {
        let skills_dir = workspace_dir.join(WORKSPACE_SKILLS_DIR);
        let skills_dir_text = skills_dir.to_string_lossy().to_string();
        lines.push(format!("- id: {}", ENTRY_SKILL_FILESYSTEM));
        lines.push("  config:".to_string());
        lines.push(format!(
            "    customSkillDirs:\n      - \"{}\"",
            yaml_escape(&skills_dir_text)
        ));
        lines.push("    includeDefaultRoots: false".to_string());
    }

    // 会话隔离：会话文件写到工作台自己的目录，与同 profile 下其它工作台不混。
    let sessions_dir = workspace_dir.join(WORKSPACE_SESSIONS_DIR);
    lines.push(format!("- id: {}", ENTRY_SESSION_PERSISTENCE));
    lines.push("  config:".to_string());
    lines.push(format!("    root: \"{}\"", yaml_escape(&sessions_dir.to_string_lossy())));

    // preset 重写：禁用 preset 内嵌插件 + 覆盖 preset 内的技能根。
    // 白名单与 profile 完全对不上时同样跳过，否则 preset 内的 agent 能力会被清空。
    if let Some(dump) = profile_dump.filter(|_| whitelist_hits || allowed_plugin_ids.is_empty()) {
        for preset_id in dsh_profile_dump::list_preset_ids(dump) {
            if let Some(mut text) = dsh_profile_dump::build_preset_rewrite_with(
                dump,
                &preset_id,
                allowed_plugin_ids,
                INFRASTRUCTURE_ENTRY_IDS,
            ) {
                if !skills.is_empty() {
                    let skills_dir_text = workspace_dir
                        .join(WORKSPACE_SKILLS_DIR)
                        .to_string_lossy()
                        .to_string();
                    if let Some(with_skills) =
                        dsh_profile_dump::inject_preset_skill_dirs(&text, &skills_dir_text)
                    {
                        text = with_skills;
                    }
                }
                lines.push(String::new());
                lines.push(text);
            }
        }
    }

    (lines.join("\n") + "\n", disabled)
}

/// YAML 双引号字符串转义：只需处理反斜杠与双引号。
fn yaml_escape(raw: &str) -> String {
    raw.replace('\\', "\\\\").replace('"', "\\\"")
}

/// 物化一个工作台：建目录、写 patch、准备技能与会话目录。
///
/// `known_plugin_ids` 是「父 profile 可能装载的插件 id 全集」。它**应当**来自
/// `dsh --profile <p> --dump-config` 的真实 entry 清单（见 `dsh_profile_dump`），
/// 因为只有真实清单才能保证「profile 装了但白名单没写的插件」也被禁用——
///
/// 早先这里用「管控端所有工作台白名单的并集」，导致那类插件永远不进入禁用集，
/// 两个工作台都能看到它，隔离直接失效。传入真实清单即可修正。
///
/// 传空则等价于不裁剪（空白名单语义）。
pub fn materialize(
    dsh_home: &Path,
    spec: &WorkspaceSpec,
    known_plugin_ids: &[String],
) -> Result<WorkspaceMaterialization, String> {
    materialize_with_source(dsh_home, spec, known_plugin_ids, "fallback")
}

/// 与 [`materialize`] 相同，但显式标注插件清单来源（`dump` / `fallback`），
/// 并可传入 profile 的 dump 原文以启用 preset 内嵌插件的重写。
pub fn materialize_with_source(
    dsh_home: &Path,
    spec: &WorkspaceSpec,
    known_plugin_ids: &[String],
    inventory_source: &str,
) -> Result<WorkspaceMaterialization, String> {
    materialize_full(dsh_home, spec, known_plugin_ids, inventory_source, None)
}

/// [`materialize_with_source`] 的完整版本：额外支持传入 dump 原文。
pub fn materialize_full(
    dsh_home: &Path,
    spec: &WorkspaceSpec,
    known_plugin_ids: &[String],
    inventory_source: &str,
    profile_dump: Option<&str>,
) -> Result<WorkspaceMaterialization, String> {
    let code = spec.workspace_code.trim();
    if code.is_empty() {
        return Err("工作台码不能为空".to_string());
    }
    if spec.profile_code.trim().is_empty() {
        return Err("归属 profile 不能为空".to_string());
    }
    // 工作台码会成为目录名，拒绝路径穿越字符。
    if code.contains('/') || code.contains('\\') || code.contains("..") {
        return Err(format!("工作台码包含非法字符: {code}"));
    }

    let dir = workspace_dir(dsh_home, code);
    fs::create_dir_all(&dir).map_err(|e| format!("创建工作台目录失败：{e}"))?;

    let sessions_dir = dir.join(WORKSPACE_SESSIONS_DIR);
    fs::create_dir_all(&sessions_dir).map_err(|e| format!("创建工作台会话目录失败：{e}"))?;

    let skills_dir = if spec.skills.is_empty() {
        None
    } else {
        let skills = dir.join(WORKSPACE_SKILLS_DIR);
        fs::create_dir_all(&skills).map_err(|e| format!("创建工作台技能目录失败：{e}"))?;
        Some(skills)
    };

    let (content, disabled) = build_patch_yaml_with_dump(
        &dir,
        &spec.plugin_ids,
        known_plugin_ids,
        &spec.skills,
        profile_dump,
    );
    let patch_path = dir.join(WORKSPACE_PATCH_FILENAME);
    fs::write(&patch_path, content).map_err(|e| format!("写入工作台 patch 失败：{e}"))?;

    Ok(WorkspaceMaterialization {
        dir: dir.to_string_lossy().into_owned(),
        patch_path: patch_path.to_string_lossy().into_owned(),
        profile_code: spec.profile_code.trim().to_string(),
        skills_dir: skills_dir.map(|p| p.to_string_lossy().into_owned()),
        sessions_dir: sessions_dir.to_string_lossy().into_owned(),
        disabled_plugin_ids: disabled,
        plugin_inventory_source: inventory_source.to_string(),
    })
}

/// 物化一个工作台（供前端调用）。
///
/// 插件清单**优先**取自 `dsh --profile <p> --dump-config` 的真实 entry 树；
/// 取不到（找不到 dsh、命令失败、输出异常）时退回调用方传入的
/// `knownPluginIds`（各工作台白名单并集），并在结果里标记来源为 `fallback`。
///
/// 这样既保证正常情况下隔离依据真实插件清单，又不会因为 dump 失败就整个不可用。
#[tauri::command]
pub(crate) fn materialize_workspace(
    spec: WorkspaceSpec,
    known_plugin_ids: Vec<String>,
) -> Result<WorkspaceMaterialization, String> {
    let dsh_home = dsh_home_dir();
    match dsh_profile_dump::profile_entry_inventory(&spec.profile_code) {
        Ok(inventory) => materialize_full(
            &dsh_home,
            &spec,
            &inventory.ids,
            "dump",
            Some(&inventory.raw),
        ),
        Err(_) => materialize_full(&dsh_home, &spec, &known_plugin_ids, "fallback", None),
    }
}

/// 判断物化出的 patch 是否把技能发现根改写到工作台目录（并关掉了默认根）。
///
/// 抽出为纯函数便于测试：判定只依赖 patch 文本，不受 DSH_HOME 等环境变量影响。
pub(crate) fn patch_isolates_skills(patch_content: &str) -> bool {
    patch_content.contains(ENTRY_SKILL_FILESYSTEM)
        && patch_content.contains("includeDefaultRoots: false")
}

/// 解析工作台生效的技能发现根目录。
///
/// 工作台配置了技能时，物化出的 patch 会把 `skill-filesystem` 的发现根指向
/// 工作台自有目录并置 `includeDefaultRoots: false` —— 默认根（`~/.dsh/skills`）
/// 被关掉，dsh 只能看到工作台目录里的技能。
///
/// 工作台没配置技能时（`skills` 为空）不会建技能目录、patch 也不会关默认根，
/// 技能仍然来自全局目录。
///
/// 判定以 **patch 的实际内容**为准（是否关了默认根），而不是「技能目录是否存在」：
/// 工作台早先配过技能、后来改成不配时，目录会残留，但 patch 已不再关默认根 ——
/// 此时 dsh 看到的仍是全局技能，这里若还按目录存在就返回工作台目录，快照口径
/// 就与实际生效的上下文对不上了。
pub(crate) fn workspace_skills_root(workspace_code: &str) -> Option<PathBuf> {
    let code = workspace_code.trim();
    if code.is_empty() || code.contains('/') || code.contains('\\') || code.contains("..") {
        return None;
    }
    let dir = workspace_dir(&dsh_home_dir(), code);
    let patch = dir.join(WORKSPACE_PATCH_FILENAME);
    let content = fs::read_to_string(&patch).ok()?;
    if !patch_isolates_skills(&content) {
        return None;
    }
    let skills = dir.join(WORKSPACE_SKILLS_DIR);
    if skills.is_dir() {
        Some(skills)
    } else {
        None
    }
}

/// 读取已物化工作台的 patch 路径（启动时用于 `--patch`）。
///
/// 工作台未物化时返回 `None`——调用方据此决定是否附加 patch 层。
#[tauri::command]
pub(crate) fn workspace_patch_path(workspace_code: String) -> Option<String> {
    let code = workspace_code.trim();
    if code.is_empty() || code.contains('/') || code.contains('\\') || code.contains("..") {
        return None;
    }
    let path = workspace_dir(&dsh_home_dir(), code).join(WORKSPACE_PATCH_FILENAME);
    if path.is_file() {
        Some(path.to_string_lossy().into_owned())
    } else {
        None
    }
}

/// 读取当前启用的工作台码；空串表示处于「普通 profile 模式」。
///
/// 供主界面顶部的工作台切换胶囊显示当前项——它与 profile 一样会在切换时更新，
/// 但工作台状态只在进程内存里（与 `active_profile` 不同，后者还会落 localStorage），
/// 所以重启客户端后回到空串（普通模式），与启动时实际未套用隔离层一致。
#[tauri::command]
pub(crate) fn get_active_workspace(
    state: tauri::State<'_, crate::models::HarnessState>,
) -> Result<String, String> {
    let guard = state
        .active_workspace
        .lock()
        .map_err(|_| "无法锁定工作台状态。".to_string())?;
    Ok(guard.clone())
}

/// 前端工作台切换失败时写入 `harness.log`，避免 UI 只提示「请查看日志」却没有任何记录。
#[tauri::command]
pub(crate) fn log_workspace_failure(
    app: tauri::AppHandle,
    state: tauri::State<'_, crate::models::HarnessState>,
    message: String,
) {
    crate::dsh::emit_log(&app, &state.logs, "workspace", message);
}

/// 回到普通 profile 模式时要切回哪个 profile。
///
/// 传入的 profile 是「启用工作台前用户所处的那个」。它可能已经被删除，
/// 此时退回内置基线 web，保证重启 Harness 时有 profile 可用。
/// 传空串表示不切换（保持当前 profile）。
fn resolve_plain_profile(profile: &str, known: &[String]) -> String {
    let profile = profile.trim();
    if profile.is_empty() {
        return String::new();
    }
    if known.iter().any(|p| p == profile) {
        profile.to_string()
    } else {
        "web".to_string()
    }
}

/// 切换当前工作台。
///
/// `workspace_code` 为空表示回到「普通 profile 模式」（不套用任何隔离层）。
/// 切换工作台会同时把 profile 切到该工作台的归属 profile——工作台共享该 profile
/// 的依赖，隔离由 patch 层兑现，因此两者必须成对设置。
///
/// 回到普通模式时，`profile_code` 传「启用工作台前用户所处的 profile」：
/// 工作台启用只是临时借用工作台的归属 profile，禁用时必须把 profile 还回去，
/// 否则用户会看到「已回到普通 Profile，profile 却还停在工作台那个」。
/// 传空串表示 profile 保持不变。
#[tauri::command]
pub(crate) fn set_active_workspace(
    state: tauri::State<'_, crate::models::HarnessState>,
    workspace_code: String,
    profile_code: String,
) -> Result<(), String> {
    let code = workspace_code.trim().to_string();
    let profile = profile_code.trim().to_string();
    if code.is_empty() {
        // 回到普通模式：清空工作台，并把 profile 切回调用方指定的普通 profile。
        if !profile.is_empty() {
            let known = crate::dsh::list_profiles_inner();
            let target = resolve_plain_profile(&profile, &known);
            let mut guard = state
                .active_profile
                .lock()
                .map_err(|_| "无法锁定 profile 状态。".to_string())?;
            *guard = target;
        }
        let mut guard = state
            .active_workspace
            .lock()
            .map_err(|_| "无法锁定工作台状态。".to_string())?;
        *guard = String::new();
        return Ok(());
    }
    if profile.is_empty() {
        return Err("工作台缺少归属 profile。".to_string());
    }
    if code.contains('/') || code.contains('\\') || code.contains("..") {
        return Err(format!("工作台码包含非法字符: {code}"));
    }
    {
        let mut guard = state
            .active_profile
            .lock()
            .map_err(|_| "无法锁定 profile 状态。".to_string())?;
        *guard = profile;
    }
    let mut guard = state
        .active_workspace
        .lock()
        .map_err(|_| "无法锁定工作台状态。".to_string())?;
    *guard = code;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 回到普通模式时的 profile 解析：存在的用之，已删除的退回内置基线。
    #[test]
    fn plain_profile_falls_back_to_baseline_when_missing() {
        let known = vec!["web".to_string(), "wall".to_string()];
        assert_eq!(resolve_plain_profile("wall", &known), "wall");
        assert_eq!(resolve_plain_profile("web", &known), "web");
        // profile 已被删除：退回内置基线，保证重启时有 profile 可用。
        assert_eq!(resolve_plain_profile("deleted", &known), "web");
        // 空串表示不切换。
        assert_eq!(resolve_plain_profile("", &known), "");
        assert_eq!(resolve_plain_profile("  ", &known), "");
    }

    /// 构造测试用工作台定义。
    fn spec(plugin_ids: &[&str], skills: &[&str]) -> WorkspaceSpec {
        WorkspaceSpec {
            workspace_code: "wall-voice-review".to_string(),
            profile_code: "wall-web".to_string(),
            plugin_ids: plugin_ids.iter().map(|s| s.to_string()).collect(),
            skills: skills.iter().map(|s| s.to_string()).collect(),
        }
    }

    #[test]
    fn empty_whitelist_disables_nothing() {
        let dir = PathBuf::from("/tmp/ws");
        let (yaml, disabled) = build_patch_yaml(&dir, &[], &["a".into(), "b".into()], &[]);
        // 空白名单 = 不裁剪：不应产出任何 disabled 条目
        assert!(disabled.is_empty(), "空白名单不应禁用插件：{disabled:?}");
        assert!(!yaml.contains("disabled: true"), "不应出现禁用条目：{yaml}");
    }

    #[test]
    fn whitelist_disables_known_plugins_outside_it() {
        let dir = PathBuf::from("/tmp/ws");
        let allowed = vec!["web-app".to_string()];
        let known = vec!["web-app".to_string(), "tool-bash".to_string(), "mcp-x".to_string()];
        let (yaml, disabled) = build_patch_yaml(&dir, &allowed, &known, &[]);
        assert_eq!(disabled, vec!["tool-bash".to_string(), "mcp-x".to_string()]);
        assert!(yaml.contains("- id: tool-bash"));
        assert!(yaml.contains("disabled: true"));
        assert!(!yaml.contains("- id: web-app\n  disabled"), "白名单内插件不应被禁用：{yaml}");
    }

    #[test]
    fn patch_redirects_session_root_always() {
        let dir = PathBuf::from("/tmp/ws");
        let (yaml, _) = build_patch_yaml(&dir, &[], &[], &[]);
        assert!(yaml.contains(&format!("- id: {ENTRY_SESSION_PERSISTENCE}")), "{yaml}");
        assert!(yaml.contains("root:"), "{yaml}");
        assert!(yaml.contains("sessions"), "{yaml}");
    }

    /// 技能隔离：只有「配了技能」的工作台才把技能发现根改写到工作台目录。
    ///
    /// 工作台没配技能时 patch 不关默认根，dsh 看到的仍是全局技能 ——
    /// 能力快照必须跟着回退到全局根，否则口径与实际生效上下文不符。
    #[test]
    fn skills_are_isolated_only_when_workspace_configures_them() {
        let dir = PathBuf::from("/tmp/ws");
        let (with_skills, _) = build_patch_yaml(&dir, &[], &[], &["demo-skill".into()]);
        assert!(
            patch_isolates_skills(&with_skills),
            "配了技能的工作台应改写技能发现根并关掉默认根：{with_skills}"
        );
        assert!(with_skills.contains("customSkillDirs"), "{with_skills}");

        let (without_skills, _) = build_patch_yaml(&dir, &[], &[], &[]);
        assert!(
            !patch_isolates_skills(&without_skills),
            "没配技能的工作台不应关掉默认根：{without_skills}"
        );
    }

    /// 路径穿越的工作台码不得被当成合法目录。
    #[test]
    fn workspace_skills_root_rejects_traversal() {
        assert!(workspace_skills_root("").is_none());
        assert!(workspace_skills_root("../evil").is_none());
        assert!(workspace_skills_root("a/b").is_none());
    }

    #[test]
    fn skills_are_scoped_to_workspace_dir_when_listed() {
        let dir = PathBuf::from("/tmp/ws");
        let (yaml, _) = build_patch_yaml(&dir, &[], &[], &["review".to_string()]);
        assert!(yaml.contains(&format!("- id: {ENTRY_SKILL_FILESYSTEM}")), "{yaml}");
        assert!(yaml.contains("includeDefaultRoots: false"), "{yaml}");
        assert!(yaml.contains("customSkillDirs"), "{yaml}");

        // 未配置技能时不覆盖技能发现配置，沿用默认根
        let (plain, _) = build_patch_yaml(&dir, &[], &[], &[]);
        assert!(!plain.contains(ENTRY_SKILL_FILESYSTEM), "{plain}");
    }

    #[test]
    fn path_traversal_in_workspace_code_is_rejected() {
        let dsh_home = std::env::temp_dir().join("dsh-workspace-probe");
        let mut s = spec(&[], &[]);
        s.workspace_code = "../escape".to_string();
        assert!(materialize(&dsh_home, &s, &[]).is_err(), "应拒绝路径穿越的工作台码");
    }

    #[test]
    fn materialize_writes_patch_and_creates_dirs() {
        let dsh_home = std::env::temp_dir().join("dsh-workspace-materialize");
        let _ = fs::remove_dir_all(&dsh_home);
        let s = spec(&["web-app"], &["review"]);
        let result = materialize(&dsh_home, &s, &["web-app".to_string(), "tool-bash".to_string()]);
        let result = result.expect("物化应成功");
        assert!(Path::new(&result.patch_path).is_file(), "应生成 patch 文件");
        assert!(Path::new(&result.sessions_dir).is_dir(), "应创建会话目录");
        assert!(result.skills_dir.is_some(), "配置了技能应创建技能目录");
        assert_eq!(result.disabled_plugin_ids, vec!["tool-bash".to_string()]);
        let _ = fs::remove_dir_all(&dsh_home);
    }

    /// A 方案核心回归：真实清单里「白名单没写但 profile 实际装了」的插件
    /// 必须被禁用。早先用「白名单并集」当 known 集合时它会漏掉，隔离失效。
    #[test]
    fn real_inventory_disables_plugin_absent_from_whitelist() {
        let dir = PathBuf::from("/tmp/ws");
        // profile 实际装了 3 个插件，但工作台白名单只声明了 1 个。
        let allowed = vec!["web-app".to_string()];
        let real_inventory = vec![
            "web-app".to_string(),
            "tool-bash".to_string(),
            "mcp-secret".to_string(),
        ];
        let (_, disabled) = build_patch_yaml(&dir, &allowed, &real_inventory, &[]);
        assert_eq!(
            disabled,
            vec!["tool-bash".to_string(), "mcp-secret".to_string()],
            "真实清单中白名单外的插件都应被禁用"
        );
    }

    /// 反证：用「白名单并集」当 known 集合时会漏禁——这正是旧实现的问题。
    #[test]
    fn whitelist_union_would_miss_unlisted_plugin() {
        let dir = PathBuf::from("/tmp/ws");
        let allowed = vec!["web-app".to_string()];
        // 旧实现：known = 各工作台白名单并集，不含 mcp-secret。
        let whitelist_union = vec!["web-app".to_string()];
        let (_, disabled) = build_patch_yaml(&dir, &allowed, &whitelist_union, &[]);
        assert!(
            disabled.is_empty(),
            "白名单并集不含未声明插件 → 漏禁，这正是要修的缺陷：{disabled:?}"
        );
    }

    /// 清单来源需可区分：dump 为权威，fallback 为降级。
    #[test]
    fn inventory_source_is_recorded() {
        let dsh_home = std::env::temp_dir().join("dsh-workspace-source");
        let _ = fs::remove_dir_all(&dsh_home);
        let s = spec(&[], &[]);
        let fallback = materialize_with_source(&dsh_home, &s, &[], "fallback").expect("应成功");
        assert_eq!(fallback.plugin_inventory_source, "fallback");
        let dump = materialize_with_source(&dsh_home, &s, &[], "dump").expect("应成功");
        assert_eq!(dump.plugin_inventory_source, "dump");
        let _ = fs::remove_dir_all(&dsh_home);
    }

    /// 基础设施 entry 绝不能被白名单裁剪禁用——
    /// 禁用 session-persistence-jsonl 会让会话根本不落盘（root 重定向失效），
    /// 禁用 webserver 会让桌面端连不上后端。
    #[test]
    fn infrastructure_entries_are_never_disabled() {
        let dir = PathBuf::from("/tmp/ws");
        let known = vec![
            "session-persistence-jsonl".to_string(),
            "webserver".to_string(),
            "web-runtime".to_string(),
            "tool-bash".to_string(),
        ];
        // 白名单里只有 tool-bash；基础设施 entry 虽不在白名单，但不得被禁用。
        let allowed = vec!["tool-bash".to_string()];
        let (yaml, disabled) = build_patch_yaml(&dir, &allowed, &known, &[]);
        assert!(
            disabled.is_empty(),
            "基础设施 entry 不应被禁用，只应剩业务插件被裁剪：{disabled:?}"
        );
        assert!(!yaml.contains("- id: session-persistence-jsonl\n  disabled"), "{yaml}");
        assert!(!yaml.contains("- id: webserver\n  disabled"), "{yaml}");
        // 但会话 root 仍必须重定向
        assert!(yaml.contains("root:"), "{yaml}");
    }

    /// web 启动链路（`web` → `web-startup` → `webserver` → `web-runtime`）是强依赖链：
    /// 禁用 `web-startup` 会让 `webserver` 一直等 `webStartup`，最终
    /// 「required plugin did not activate」，工作台切换必然失败。
    /// 这两类 entry 白名单里通常没有（它们是宿主基础设施），必须恒定启用。
    #[test]
    fn web_startup_chain_entries_are_never_disabled() {
        let dir = PathBuf::from("/tmp/ws");
        let known = vec![
            "web".to_string(),
            "web-startup".to_string(),
            "webserver".to_string(),
            "web-runtime".to_string(),
            "tool-bash".to_string(),
            "ui-chat".to_string(),
        ];
        // 白名单只有业务插件，web 链路一个都不在其中。
        let allowed = vec!["tool-bash".to_string()];
        let (yaml, disabled) = build_patch_yaml(&dir, &allowed, &known, &[]);
        assert_eq!(
            disabled,
            vec!["ui-chat".to_string()],
            "只应裁剪业务插件，web 启动链路必须留存：{yaml}"
        );
        for id in ["web", "web-startup", "webserver", "web-runtime"] {
            assert!(
                !yaml.contains(&format!("- id: {id}\n  disabled")),
                "web 链路 entry {id} 不得被禁用：{yaml}"
            );
        }
    }

    /// 白名单与 profile 的 entry id 完全对不上（管控端配置过期 / 写的是包名）时，
    /// 按白名单裁剪会把整个 profile 的插件全禁掉——连 web shell 一起，工作台启动后
    /// 只剩 404 空壳。此时必须退回「不裁剪」，只保留会话/技能隔离。
    #[test]
    fn unmatched_whitelist_disables_nothing() {
        let dir = PathBuf::from("/tmp/ws");
        let known = vec![
            "web".to_string(),
            "web-startup".to_string(),
            "ui-chat".to_string(),
            "tool-bash".to_string(),
        ];
        // 管控端存的是包名（或别的 profile 的 id），一个都命中不了。
        let allowed = vec![
            "@sduwall/dsh-wall-mdb-manager".to_string(),
            "web-app".to_string(),
        ];
        let (yaml, disabled) = build_patch_yaml(&dir, &allowed, &known, &[]);
        assert!(
            disabled.is_empty(),
            "对不上白名单时不应禁用任何插件：{disabled:?}\n{yaml}"
        );
        assert!(!yaml.contains("disabled: true"), "{yaml}");
        // 会话隔离仍然生效。
        assert!(yaml.contains("root:"), "{yaml}");
    }

    /// 白名单裁剪只作用于业务插件：不在白名单的业务插件必被禁用。
    #[test]
    fn business_plugins_outside_whitelist_are_disabled() {        let dir = PathBuf::from("/tmp/ws");
        let known = vec![
            "session-persistence-jsonl".to_string(),
            "webserver".to_string(),
            "tool-bash".to_string(),
            "tool-pwsh".to_string(),
        ];
        let allowed = vec!["tool-bash".to_string()];
        let (_, disabled) = build_patch_yaml(&dir, &allowed, &known, &[]);
        assert_eq!(
            disabled,
            vec!["tool-pwsh".to_string()],
            "只应禁用白名单外的业务插件"
        );
    }

    /// Langfuse 遥测后端由插件 patch 插入到 profile 顶层，绝不会写进业务插件
    /// 白名单；若被白名单裁剪禁用，工作台模式下 trace 会静默丢失且无从察觉。
    /// 顶层裁剪（fallback 清单）与 dump 清单两条路径都必须豁免它。
    #[test]
    fn langfuse_telemetry_entry_is_never_disabled() {
        let dir = PathBuf::from("/tmp/ws");
        let known = vec![
            "session-telemetry-langfuse".to_string(),
            "session-persistence-jsonl".to_string(),
            "tool-bash".to_string(),
        ];
        let allowed = vec!["tool-bash".to_string()];

        // 路径一：顶层裁剪，清单来自 fallback（白名单并集）。
        let (yaml, disabled) = build_patch_yaml(&dir, &allowed, &known, &[]);
        assert!(
            !disabled.iter().any(|d| d == "session-telemetry-langfuse"),
            "Langfuse 遥测后端不应进入禁用集：{disabled:?}"
        );
        assert!(
            !yaml.contains("- id: session-telemetry-langfuse\n  disabled"),
            "不应写出禁用 Langfuse 的 patch 行：{yaml}"
        );

        // 路径二：带 dump 的裁剪（真实清单来源），同样不得禁用它。
        let dump = "- id: session-telemetry-langfuse\n  name: dsh-langfuse\n";
        let (yaml2, disabled2) = build_patch_yaml_with_dump(
            &dir,
            &allowed,
            &known,
            &[],
            Some(dump),
        );
        assert!(
            !disabled2.iter().any(|d| d == "session-telemetry-langfuse"),
            "dump 清单路径下 Langfuse 也不应被禁用：{disabled2:?}"
        );
        assert!(
            !yaml2.contains("- id: session-telemetry-langfuse\n  disabled"),
            "dump 清单路径不应写出禁用 Langfuse 的 patch 行：{yaml2}"
        );
    }
}
