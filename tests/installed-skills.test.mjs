// 「已安装」tab 插件 / 技能分区契约测试
//
// 锁住三件事：
// 1. 后端 list_profile_plugins 依据包内 SKILL.md 给每个依赖标 capType；
// 2. 前端 InstalledTab 按 capType 把 cordis 技能移到「已安装技能」区，插件留上方；
// 3. 两个分区标题统一 padding，技能区不再贴面板边缘。
import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const root = resolve(here, "..");
const read = (p) => readFileSync(resolve(root, p), "utf8");

const dshRust = read("src-tauri/src/dsh.rs");
const panel = read("src/components/PluginsPanel.tsx");
const types = read("src/types.ts");
const styles = read("public/styles.css");
const i18n = read("src/i18n.js");

const check = (cond, message) => {
  if (!cond) throw new Error(message);
};

// ===== 1. 后端：按包内 SKILL.md 判定 capType =====
check(
  dshRust.includes("fn package_contains_skill"),
  "Rust 应有 package_contains_skill 检测包目录内 SKILL.md",
);
check(
  dshRust.includes('eq_ignore_ascii_case("SKILL.md")'),
  "SKILL.md 判定应大小写不敏感",
);
check(
  dshRust.includes('"capType": cap_type'),
  "list_profile_plugins 应为每个依赖输出 capType",
);
check(
  /let cap_type = if skill_dir[\s\S]*?"SKILL"[\s\S]*?"PLUGIN"/.test(dshRust),
  "含 SKILL.md 判 SKILL，否则 PLUGIN",
);
check(
  dshRust.includes('matches!(scheme, "link" | "file" | "workspace")'),
  "技能目录解析应兼容 file:/link:/workspace: 安装",
);

// ===== 2. 前端：按 capType 分区 =====
check(
  types.includes('capType?: "PLUGIN" | "SKILL"'),
  "PluginInfo 应含 capType 字段",
);
check(
  panel.includes('plugins.filter((p) => p.capType === "SKILL")'),
  "应把 SKILL 依赖筛为 cordisSkills",
);
check(
  panel.includes('plugins.filter((p) => p.capType !== "SKILL")'),
  "其余依赖筛为 realPlugins",
);
check(
  panel.includes('key={`cordis:${skill.name}`}'),
  "cordis 技能项应单独渲染并可卸载",
);
check(
  panel.includes('key={`global:${skill.name}:${skill.path}`}'),
  "全局技能目录技能应只读展示",
);
check(
  panel.includes('uninstallCell(skill.name)'),
  "cordis 技能应提供卸载入口",
);
// 两个分区标题都在
check(
  (panel.match(/installed-section-heading/g) || []).length === 2,
  "应有「已安装插件」与「已安装技能」两个分区标题",
);
check(
  panel.includes('t("pluginCenter.pluginsTitle")'),
  "插件区标题使用 i18n 文案",
);
check(
  panel.includes('t("pluginCenter.skillsTitle")'),
  "技能区标题使用 i18n 文案",
);

// ===== 3. 样式：分区标题与列表左对齐 =====
check(
  /\.installed-section-heading\s*\{[^}]*padding:\s*14px 22px/.test(styles),
  "分区标题应有 22px 左右 padding，与列表对齐不贴边",
);
check(
  /\.plugin-center-body \.plugins-list\s*\{[^}]*padding:\s*4px 22px/.test(styles),
  "列表应保持 22px padding",
);

// ===== 4. i18n 文案存在 =====
check(i18n.includes('"pluginCenter.pluginsTitle"'), "i18n 应有插件区标题文案");

console.log("installed-skills contract: ALL CONSISTENT ✓");
