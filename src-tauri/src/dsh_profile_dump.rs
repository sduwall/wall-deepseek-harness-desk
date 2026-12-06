//! 从 `dsh --profile <name> --dump-config` 派生 profile 的真实 entry 清单。
//!
//! ## 为什么需要这个模块
//!
//! 工作台的插件隔离靠 cordis patch 层按 entry id 置 `disabled` 裁剪。要算出
//! 「白名单之外该禁哪些插件」，必须知道**父 profile 实际会装载哪些 entry**。
//!
//! 早先的实现用「管控端所有工作台白名单的并集」当作已知插件集合，这是错的：
//!
//! * profile 实际装了、但没写进任何白名单的插件 → 不在并集里 → 永远不禁用
//!   → **两个工作台都能看到它，隔离直接失效**；
//! * 白名单写了、profile 实际没装的插件 → 进了并集 → patch 里出现一条
//!   指向不存在 entry 的 `disabled`，运行时只会产生 Loader 警告，无实际效果。
//!
//! `--dump-config` 是 boot-free 的（不启动应用、不联网、不需认证），且用���
//! **与真实 boot 完全相同的** `applyEntryPatches` 算法合成 entry 树
//! （`packages/boot/app-boot/src/index.ts` 中 `renderConfigDump` 明确保证
//! 「a dump can never drift from what boots」），因此这份清单就是权威来源。
//!
//! ## dump 输出形态
//!
//! stdout 是一个**合法的顶层 YAML 数组**，`# == <来源>` 只是注释行。每行形如：
//!
//! ```yaml
//! - id: tool-bash
//!   name: '@deepseek-ai/dsh-tool-bash'
//!   disabled: true
//! ```
//!
//! group 的子项嵌在 `config:` 数组里（缩进更深），也带独立 `id`，
//! 按 id 同样可以被 patch 命中，故一并收集。
//!
//! ## `!!js` 表达式
//!
//! `disabled` 可能是 `!!js <表达式>`（离线不可求值）。本模块把它视为
//! 「条件禁用，状态未知」，但**不影响 id 收集**——我们要的是 id 全集。

use std::collections::BTreeSet;

use crate::util::hidden_command;

/// profile 的真实 entry 清单。
#[derive(Debug, Clone, Default)]
pub struct ProfileEntryInventory {
    /// profile 会装载的全部 entry id（顶层 + group 子项），已去重排序。
    pub ids: Vec<String>,
    /// 当前被明确 `disabled: true` 的 entry id。
    pub disabled: Vec<String>,
    /// dump 原文（preset 重写需要原始行结构）。
    pub raw: String,
    /// dump 中所有顶层 preset 的 id。
    pub preset_ids: Vec<String>,
}

/// 从 dump 文本解析 entry 清单。
///
/// 只提取 `id:` 与 `disabled:` 两个字段，不做完整 YAML 解析——
/// dump 的行式结构固定（`- id: x` 顶层 / `  - id: x` 嵌套），
/// 行扫描比引入 YAML 依赖更轻、也不会被 `!!js` 之类的自定义标签绊倒。
pub fn parse_dump(dump: &str) -> ProfileEntryInventory {
    let mut ids: BTreeSet<String> = BTreeSet::new();
    let mut disabled: BTreeSet<String> = BTreeSet::new();
    // 记录最近一次读到的 id，用于把 `disabled: true` 归到它身上。
    let mut current_id: Option<String> = None;
    // 是否正处在某个 preset 的块内（preset 块从顶层 `- id: preset-x` 起，
    // 到下一个顶层 `- id: ` 止）。preset 内嵌的 plugins 无法被顶层 id patch
    // 命中（`applyEntryPatches` 的 `buildMap` 只索引 group 的 `config` 数组，
    // preset 不是 group），故不计入顶层集合。
    let mut in_preset = false;
    // 是否处在 preset 的 `config:` 子树内（其下的 `id: standard` 等是
    // preset 自身的业务字段，不是 entry id）。
    let mut in_preset_config = false;

    for raw in dump.lines() {
        let line = raw.trim_end();
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        let trimmed = line.trim_start();

        // 顶层条目：`- id: foo`（行首无缩进）。
        if let Some(value) = line.strip_prefix("- id:") {
            let id = value.trim().trim_matches('"').trim_matches('\'');
            // preset 自身是顶层 entry（要被整体重写 config，故需在集合里）；
            // 但 preset 块**内部**的条目不在集合里。
            in_preset = id.starts_with("preset-");
            in_preset_config = false;
            if !id.is_empty() {
                current_id = Some(id.to_string());
                ids.insert(id.to_string());
            } else {
                current_id = None;
            }
            continue;
        }
        // 嵌套条目：group 子项可被 patch 命中（buildMap 会递归索引 group 的
        // config 数组），故收集；preset 内嵌的不可命中，跳过。
        if trimmed.starts_with("- id:") {
            if !in_preset {
                if let Some(rest) = trimmed.strip_prefix("- id:") {
                    let id = rest.trim().trim_matches('"').trim_matches('\'');
                    if !id.is_empty() {
                        current_id = Some(id.to_string());
                        ids.insert(id.to_string());
                    }
                }
            } else {
                current_id = None;
            }
            continue;
        }
        // preset 的 `config:` 子树：其下的 `id: standard` 是 preset 自身的
        // 业务字段（preset 的标识），不是 entry id，不能进集合。
        if in_preset && trimmed == "config:" {
            in_preset_config = true;
            current_id = None;
            continue;
        }
        // 形如 `id: foo`（不带 `- ` 前缀的顶层写法）。
        if let Some(value) = trimmed.strip_prefix("id:") {
            if in_preset_config {
                continue;
            }
            let id = value.trim().trim_matches('"').trim_matches('\'');
            if !id.is_empty() {
                current_id = Some(id.to_string());
                ids.insert(id.to_string());
            }
            continue;
        }
        // 形如 `disabled: true`。`!!js` 表达式不作判断（离线不可求值）。
        if let Some(value) = trimmed.strip_prefix("disabled:") {
            let value = value.trim();
            if value == "true" {
                if let Some(id) = &current_id {
                    disabled.insert(id.clone());
                }
            }
        }
    }

    ProfileEntryInventory {
        ids: ids.into_iter().collect(),
        disabled: disabled.into_iter().collect(),
        raw: dump.to_string(),
        preset_ids: list_preset_ids(dump),
    }
}

/// 定位 dsh 可执行文件：优先 `DSH_BIN`，其次按平台常见安装位置查找。
fn locate_dsh() -> Option<std::path::PathBuf> {
    if let Some(value) = std::env::var_os("DSH_BIN") {
        let path = std::path::PathBuf::from(value);
        if path.is_file() {
            return Some(path);
        }
    }
    let mut names: Vec<&str> = Vec::new();
    if cfg!(windows) {
        names.push("dsh.cmd");
        names.push("dsh.exe");
        names.push("dsh");
    } else {
        names.push("dsh");
    }
    let mut dirs: Vec<std::path::PathBuf> = Vec::new();
    if let Some(path) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&path));
    }
    if cfg!(windows) {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            dirs.push(std::path::PathBuf::from(appdata).join("npm"));
        }
    } else {
        dirs.push(std::path::PathBuf::from("/usr/local/bin"));
        dirs.push(std::path::PathBuf::from("/usr/bin"));
        dirs.push(std::path::PathBuf::from("/bin"));
    }
    for dir in dirs {
        for name in &names {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// 执行 `dsh --profile <profile> --dump-config` 并解析出 entry 清单。
///
/// 失败（找不到 dsh、命令报错、输出无法解析）一律回退到**空清单**并由调用方
/// 决定降级策略——宁可退化成「不裁剪」，也不要因为拿不到清单就误禁插件。
pub fn profile_entry_inventory(profile: &str) -> Result<ProfileEntryInventory, String> {
    if profile.trim().is_empty() {
        return Err("profile 不能为空".to_string());
    }
    let program = locate_dsh().ok_or_else(|| "未找到 dsh 可执行文件".to_string())?;
    let output = hidden_command(&program)
        .args(["--profile", profile.trim(), "--dump-config"])
        .output()
        .map_err(|e| format!("执行 dsh --dump-config 失败：{e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "dsh --dump-config 退出码 {:?}：{}",
            output.status.code(),
            stderr.trim()
        ));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let inventory = parse_dump(&stdout);
    if inventory.ids.is_empty() {
        return Err("dsh --dump-config 未解析出任何 entry".to_string());
    }
    Ok(inventory)
}

/// 从 dump 文本中提取某个 preset 的**完整块**（含其 `config` 子树）。
///
/// preset 的内嵌插件（`config.plugins` 数组）无法用顶层 id 命中
/// （`applyEntryPatches` 的 `buildMap` 只索引 `group` 的 `config` 数组，
/// preset 不是 group），所以要改写它们只能整体替换 preset 的 `config`。
/// 本函数返回该 preset 的原始块，供调用方做「保留全部内容、只改目标行」的改写。
///
/// 返回的块是原始行文本（不含缩进修正），调用方需保证 YAML 结构完整。
pub fn extract_preset_block(dump: &str, preset_id: &str) -> Option<Vec<String>> {
    let header = format!("- id: {preset_id}");
    let lines: Vec<&str> = dump.lines().collect();
    let start = lines.iter().position(|line| line.trim_end() == header)?;
    let mut end = start + 1;
    while end < lines.len() && !lines[end].starts_with("- id: ") {
        end += 1;
    }
    Some(lines[start..end].iter().map(|s| s.to_string()).collect())
}

/// 列出 dump 中所有顶层 preset 的 id。
///
/// preset 顶层 id 形如 `preset-standard` / `preset-ptc` / `preset-minimal` /
/// `preset-cordis`，是「内嵌插件」的宿主。每个 preset 都要单独重写，
/// 否则该 preset 里的插件仍会生效。
pub fn list_preset_ids(dump: &str) -> Vec<String> {
    let mut ids = Vec::new();
    for line in dump.lines() {
        if let Some(rest) = line.strip_prefix("- id: preset-") {
            let id = format!("preset-{}", rest.trim().trim_matches('"').trim_matches('\''));
            if !ids.iter().any(|existing: &String| existing == &id) {
                ids.push(id);
            }
        }
    }
    ids
}

/// 生成「重写 preset 以禁用其内嵌插件」的 patch 片段。
///
/// ## 为什么必须整体替换 `config`
///
/// preset 的内嵌插件行位于 `config.plugins` 数组里，而 `applyEntryPatches`
/// 的 `buildMap` 只对 `group` 类型的 entry 递归索引其 `config` 数组；
/// preset 自身不是 group，所以 `- id: persona` 这类顶层 patch 会
/// `warn('patch: entry %C not found')` 并**被跳过**——实测确认。
///
/// 但 patch 的 `config` 是**整体替换**而非合并（`applyEntryPatches` 里
/// `target[key] = value`），因此可以用「保留 preset 全部原始内容、
/// 只在内嵌行上插入 `disabled: true`」的方式整体覆盖它的 `config`。
/// 实测确认这样能让内嵌插件真正被禁用，且 preset 其它插件不丢失。
///
/// ## 注意事项
///
/// * 内嵌行若已有 `disabled`（字面 `true` 或 `!!js` 表达式），**不能**再加
///   一个 `disabled: true`——YAML 会报 "duplicated mapping key"。故此时跳过。
/// * 插入位置放在该内嵌行的 `name:` 之后，与 dump 的原始字段顺序一致。
pub fn build_preset_rewrite(
    dump: &str,
    preset_id: &str,
    allowed_plugin_ids: &[String],
) -> Option<String> {
    build_preset_rewrite_with(dump, preset_id, allowed_plugin_ids, &[])
}

/// 与 [`build_preset_rewrite`] 相同，但额外接受「豁免名单」：
/// 这些 id 即使不在白名单里也不会被禁用（基础设施类 entry）。
pub fn build_preset_rewrite_with(
    dump: &str,
    preset_id: &str,
    allowed_plugin_ids: &[String],
    exempt_ids: &[&str],
) -> Option<String> {
    let block = extract_preset_block(dump, preset_id)?;
    // block[0] = "- id: preset-x"，block[1] = "  name: ..."，block[2] = "  config:"
    let config_start = block
        .iter()
        .position(|line| line.trim_end() == "  config:")?;
    let config_lines = &block[config_start..];

    let mut out: Vec<String> = Vec::new();
    out.push(format!("- id: {preset_id}"));

    let mut index = 0usize;
    while index < config_lines.len() {
        let line = config_lines[index].clone();
        out.push(line.clone());

        // 识别内嵌条目行：形如 `      - id: foo`（比 `  config:` 更深）
        let trimmed = line.trim_start();
        let is_entry = trimmed.starts_with("- id: ") && line.starts_with("      ");
        if is_entry {
            let id = trimmed
                .strip_prefix("- id: ")
                .unwrap_or("")
                .trim()
                .trim_matches('"')
                .trim_matches('\'');
            let allowed = allowed_plugin_ids.iter().any(|a| a.trim() == id);
            let exempt = exempt_ids.iter().any(|e| e.trim() == id);
            if !allowed && !exempt {
                // 该条目的字段紧随其后：`name:` 一行，再往后可能已有 `disabled:`。
                // 已有的 disabled（字面或 !!js）不能再加一个——YAML 会报重复键。
                let name_line = config_lines.get(index + 1);
                let has_name = name_line
                    .map(|l| l.trim_start().starts_with("name:"))
                    .unwrap_or(false);
                if has_name {
                    out.push(name_line.cloned().unwrap_or_default());
                }
                let disabled_probe = if has_name { index + 2 } else { index + 1 };
                let already_disabled = config_lines
                    .get(disabled_probe)
                    .map(|l| l.trim_start().starts_with("disabled:"))
                    .unwrap_or(false);
                if !already_disabled {
                    let indent = " ".repeat(line.len() - trimmed.len() + 2);
                    out.push(format!("{indent}disabled: true"));
                }
                index += if has_name { 2 } else { 1 };
                continue;
            }
        }
        index += 1;
    }

    Some(out.join("\n"))
}

/// 在 preset 块内的 `skill-filesystem` 条目上注入自定义技能根。
///
/// preset 内的 `skill-filesystem` 是 web profile 下真正生效的那一行
/// （host 层那行被 web-app bundle 禁用），它的 `config` 需被替换为
/// `customSkillDirs` + `includeDefaultRoots: false`，才能让该 preset 的
/// agent 只看到工作台自己的技能目录。
///
/// 若该条目已有 `config:`，直接追加会变成 YAML 重复键，故需把原有
/// `config:` 的子行整体替换掉。找不到 `skill-filesystem` 时原样返回。
pub fn inject_preset_skill_dirs(preset_block: &str, skills_dir: &str) -> Option<String> {
    let lines: Vec<&str> = preset_block.lines().collect();
    let mut out: Vec<String> = Vec::new();
    let mut index = 0usize;
    let mut patched = false;

    while index < lines.len() {
        let line = lines[index];
        let trimmed = line.trim_start();
        // 定位内嵌的 skill-filesystem 条目
        if !patched && trimmed == "- id: skill-filesystem" && line.starts_with("      ") {
            let indent = " ".repeat(line.len() - trimmed.len());
            out.push(format!("{indent}- id: skill-filesystem"));
            // 跳过该条目原有的字段行（name: / config: 及其子行）
            let mut cursor = index + 1;
            let mut skip_config_children = false;
            while cursor < lines.len() {
                let next = lines[cursor];
                let next_trimmed = next.trim_start();
                if next_trimmed.starts_with("- id: ") && next.starts_with("      ") {
                    break;
                }
                if next_trimmed == "config:" {
                    skip_config_children = true;
                    cursor += 1;
                    continue;
                }
                if skip_config_children {
                    // config 的子行缩进比 config: 更深
                    if next.starts_with("        ") {
                        cursor += 1;
                        continue;
                    }
                    skip_config_children = false;
                }
                if next_trimmed.starts_with("name:") {
                    out.push(next.to_string());
                    cursor += 1;
                    continue;
                }
                break;
            }
            out.push(format!("{indent}  config:"));
            out.push(format!("{indent}    customSkillDirs:"));
            out.push(format!("{indent}      - \"{}\"", skills_dir.replace('\\', "\\\\")));
            out.push(format!("{indent}    includeDefaultRoots: false"));
            patched = true;
            index = cursor;
            continue;
        }
        out.push(line.to_string());
        index += 1;
    }

    if !patched {
        return None;
    }
    Some(out.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"
# == @deepseek-ai/dsh-base
- id: tool-bash
  name: '@deepseek-ai/dsh-tool-bash'
  disabled: true
- id: timer
  name: '@deepseek-ai/cordis-plugin-timer'
# == @deepseek-ai/dsh-web-app
- id: skill-filesystem
  name: '@deepseek-ai/dsh-skill-filesystem'
  disabled: !!js process.platform === 'win32'
- id: group-a
  name: cordis:group
  group: true
  config:
    - id: nested-tool
      name: '@deepseek-ai/dsh-nested-tool'
"#;

    #[test]
    fn collects_top_level_and_group_child_ids() {
        let inv = parse_dump(SAMPLE);
        assert!(inv.ids.contains(&"tool-bash".to_string()));
        assert!(inv.ids.contains(&"timer".to_string()));
        assert!(inv.ids.contains(&"skill-filesystem".to_string()));
        // group 子项可被 patch 命中（buildMap 递归索引 group 的 config 数组）
        assert!(
            inv.ids.contains(&"nested-tool".to_string()),
            "group 子项应进入集合：{:?}",
            inv.ids
        );
        assert_eq!(inv.ids.len(), 5, "id 应去重：{:?}", inv.ids);
    }

    /// preset 内嵌 id 绝不能进入顶层集合——否则禁用列表会出现注定
    /// 命不中的条目（实测报 `patch: entry "persona" not found`）。
    #[test]
    fn preset_embedded_ids_are_excluded_from_top_level() {
        let dump = "- id: preset-standard\n  name: '@deepseek-ai/dsh-agent-preset'\n  config:\n    id: standard\n    order: 1\n    plugins:\n      - id: persona\n        name: x\n      - id: planning\n        name: y\n";
        let inv = parse_dump(dump);
        assert!(inv.ids.contains(&"preset-standard".to_string()));
        assert!(!inv.ids.contains(&"persona".to_string()));
        assert!(!inv.ids.contains(&"planning".to_string()));
        // preset 的 config.id（preset 自身标识）不是 entry id
        assert!(
            !inv.ids.contains(&"standard".to_string()),
            "preset 的 config.id 不应进集合：{:?}",
            inv.ids
        );
    }

    #[test]
    fn tracks_literal_disabled_only() {
        let inv = parse_dump(SAMPLE);
        assert!(inv.disabled.contains(&"tool-bash".to_string()));
        // `!!js` 表达式离线不可求值，不计入 disabled
        assert!(!inv.disabled.contains(&"skill-filesystem".to_string()));
        assert!(!inv.disabled.contains(&"timer".to_string()));
    }

    #[test]
    fn ignores_comments_and_blank_lines() {
        let inv = parse_dump("\n# == layer\n\n- id: a\n  name: x\n");
        assert_eq!(inv.ids, vec!["a".to_string()]);
    }

    #[test]
    fn extract_preset_block_captures_config_subtree() {
        let dump = "- id: preset-standard\n  name: '@deepseek-ai/dsh-agent-preset'\n  config:\n    id: standard\n    plugins:\n      - id: persona\n        name: x\n- id: other\n  name: y\n";
        let block = extract_preset_block(dump, "preset-standard").expect("应找到块");
        assert_eq!(block.len(), 7, "块应止于下一个顶层 entry：{:?}", block);
        assert!(block[0].contains("preset-standard"));
        assert!(block.iter().any(|l| l.contains("id: persona")));
    }

    #[test]
    fn extract_preset_block_returns_none_when_absent() {
        assert!(extract_preset_block("- id: a\n  name: b\n", "preset-x").is_none());
    }

    /// 真实 dump 片段（截自 `dsh --profile wall --dump-config`），
    /// 用于验证 preset 重写行为与真实形态一致。
    const PRESET_SAMPLE: &str = r#"- id: preset-standard
  name: '@deepseek-ai/dsh-agent-preset'
  config:
    id: standard
    order: 1
    plugins:
      - id: persona
        name: '@deepseek-ai/dsh-persona'
        config:
          suffix: hi
      - id: tool-bash
        name: '@deepseek-ai/dsh-tool-bash'
        disabled: !!js process.platform === 'win32'
      - id: skill-filesystem
        name: '@deepseek-ai/dsh-skill-filesystem'
- id: preset-ptc
  name: '@deepseek-ai/dsh-agent-preset'
  config:
    id: ptc
    order: 2
    plugins:
      - id: persona
        name: '@deepseek-ai/dsh-persona'
"#;

    #[test]
    fn lists_all_preset_ids() {
        let ids = list_preset_ids(PRESET_SAMPLE);
        assert_eq!(ids, vec!["preset-standard".to_string(), "preset-ptc".to_string()]);
    }

    /// preset 内嵌插件必须被禁用——顶层 id patch 命不中，只能整体重写。
    #[test]
    fn preset_rewrite_disables_embedded_plugins() {
        let allowed = vec!["tool-bash".to_string()];
        let rewritten =
            build_preset_rewrite(PRESET_SAMPLE, "preset-standard", &allowed).expect("应能重写");
        // persona 不在白名单 → 被禁用
        assert!(
            rewritten.contains("- id: persona")
                && rewritten.contains("disabled: true"),
            "persona 应被禁用：{rewritten}"
        );
        // tool-bash 在白名单 → 不应被加禁用标记
        let bash_seg = rewritten
            .split("- id: tool-bash")
            .nth(1)
            .map(|s| s.lines().take(4).collect::<Vec<_>>().join("\n"))
            .unwrap_or_default();
        assert!(
            !bash_seg.contains("disabled: true"),
            "白名单内插件不应被禁用：{bash_seg}"
        );
        // 已有 !!js disabled 的行不能被加第二个 disabled（YAML 重复键会报错）
        assert_eq!(
            rewritten.matches("disabled: !!js").count(),
            1,
            "原有 !!js disabled 应保留且不重复：{rewritten}"
        );
    }

    /// 技能根注入：preset 内的 skill-filesystem 是真正生效的那一行。
    #[test]
    fn preset_skill_dirs_injection_replaces_config() {
        let block = build_preset_rewrite(PRESET_SAMPLE, "preset-standard", &[])
            .expect("应能重写");
        let injected = inject_preset_skill_dirs(&block, "C:/ws/skills").expect("应注入");
        assert!(injected.contains("customSkillDirs"), "{injected}");
        assert!(injected.contains("C:/ws/skills"), "{injected}");
        assert!(injected.contains("includeDefaultRoots: false"), "{injected}");
        // persona 原有 config 不能被破坏成重复键
        assert_eq!(injected.matches("suffix: hi").count(), 1, "{injected}");
        // skill-filesystem 只应出现一次 config
        let sf_seg = injected
            .split("- id: skill-filesystem")
            .nth(1)
            .map(|s| s.lines().take(6).collect::<Vec<_>>().join("\n"))
            .unwrap_or_default();
        assert_eq!(sf_seg.matches("config:").count(), 1, "{sf_seg}");
    }
}
