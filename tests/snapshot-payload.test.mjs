// 防止「快照上报内容失真」回归：版本清洗、技能采集、核心运行时过滤。
//
// 2026-11-07 实测：旧实现把 dependencies 的规格串用 replace(/[^0-9.]/g,"") 洗成版本，
// file:C:/.../lodash-4.17.21.tgz 变成 "..4.17.21."、link:/... 变成空串；
// 且快照只有 PLUGIN（技能表 0 行），还把 @deepseek-ai/dsh-base 这类运行时算成插件。
//
// 2026-11-07 二次纠偏：能力项「不应该没有版本」。dependencies 的值只是安装规格，
// 真实版本要从 node_modules/<pkg>/package.json 或 link: 目标目录读取；确实读不到
// 版本的项直接跳过（不传空串、不落库），服务端同样拒绝无版本项。
import { readFileSync } from "node:fs";
import { resolve, dirname } from "node:path";
import { fileURLToPath } from "node:url";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const read = (p) => readFileSync(resolve(root, p), "utf8");

const api = read("src/lib/capabilityApi.ts");
const panel = read("src/components/CapabilityAnalyticsPanel.tsx");
const dsh = read("src-tauri/src/dsh.rs");
const lib = read("src-tauri/src/lib.rs");
const store = read("src/store.tsx");
const i18n = read("src/i18n.js");
const types = read("src/types.ts");
const service = read("../dsh-manager/dsh-manager-backend/src/main/java/com/dsh/manager/service/capability/CapabilityService.java");

const problems = [];
const expect = (condition, message) => { if (!condition) problems.push(message); };

// 1) 旧的非白名单清洗必须彻底移除。
// 快照采集逻辑已收敛到 store（面板手动上报与切换后的自动上报共用同一份口径），
// 下面这些断言盯的是 store 里的实现位置。
expect(!panel.includes("replace(/[^0-9.]/g") && !store.includes("replace(/[^0-9.]/g"),
  "仍在用「删掉所有非数字点字符」拼假版本");
expect(store.includes("normalizeCapVersion"), "快照未使用 semver 白名单清洗");
expect(api.includes("export function normalizeCapVersion"), "缺少导出的 normalizeCapVersion");
expect(api.includes("NON_VERSION_SPEC"), "缺少 file:/link:/workspace: 规格拦截");
// 1b) 能力项必须有版本：依赖规格不是版本，优先用已安装包的真实版本；
//     读不到版本的项跳过并计数，全部缺版本时不发请求（空快照会误清服务端清单）。
// 断言只盯快照函数体：store 里别处（如 toast 文案）出现 `?? ""` 是正常的。
const snapshotFnStart = store.indexOf("const reportCapabilitySnapshot");
const snapshotFn = store.slice(snapshotFnStart, snapshotFnStart + 4000);
expect(!snapshotFn.includes('?? ""'), "仍在上传「无版本」空串");
expect(store.includes("installedVersion ?? p.version"), "未优先使用已安装包的真实版本");
expect(store.includes("skipped += 1"), "无版本项未跳过并计数");
expect(store.includes("if (candidates.length > 0 && items.length === 0)"),
  "全部缺版本时未阻止空快照误清服务端清单");
expect(panel.includes("capability.snapshotSkipped") && panel.includes("capability.snapshotAllSkipped"),
  "结果条未提示跳过数 / 全部跳过");
expect(i18n.includes('"capability.snapshotSkipped"') && i18n.includes('"capability.snapshotAllSkipped"'),
  "i18n 缺少跳过提示文案");
expect(types.includes("installedVersion"), "types.ts 缺少 installedVersion 字段");
expect(dsh.includes("fn resolve_installed_version") && dsh.includes("installedVersion"),
  "Rust 未从已安装包解析真实版本");
expect(dsh.includes("fn native_spec_path"), "未处理 link: 的 MSYS /c/ 路径");

// 1c) 服务端兜底：无版本项不写目录、不写快照。
expect(service.includes("trimToNull(it.getCapVersion())") && service.includes("if (version == null)"),
  "服务端未拦截无版本快照项");

// 2) 直接执行源码里的两个正则，验证真实依赖规格的清洗结果。
const semverLiteral = /const SEMVER_SPEC\s*=\s*(\/[\s\S]*?\/);/.exec(api)?.[1];
const nonVersionLiteral = /const NON_VERSION_SPEC\s*=\s*(\/[\s\S]*?\/[a-z]*);/.exec(api)?.[1];
expect(!!semverLiteral && !!nonVersionLiteral, "无法从源码提取版本正则");
if (semverLiteral && nonVersionLiteral) {
  const SEMVER_SPEC = eval(semverLiteral);
  const NON_VERSION_SPEC = eval(nonVersionLiteral);
  const normalize = (raw) => {
    if (typeof raw !== "string") return undefined;
    const spec = raw.trim();
    if (!spec || NON_VERSION_SPEC.test(spec)) return undefined;
    return SEMVER_SPEC.exec(spec)?.[1];
  };
  const cases = [
    ["^0.1.21", "0.1.21"],
    ["1.11.1", "1.11.1"],
    ["~0.2.0-rc.2", "0.2.0-rc.2"],
    ["v2.3.4+build.5", "2.3.4+build.5"],
    ["link:/c/my_workspace/dsh-plugins-public/dsh-wall-mcp-manager", undefined],
    ["file:C:/Users/tester/plugin_cache/lodash-4.17.21.tgz", undefined],
    ["workspace:*", undefined],
    ["git+https://github.com/sduwall/plugin.git", undefined],
    [null, undefined],
  ];
  for (const [raw, want] of cases) {
    expect(normalize(raw) === want, `版本清洗错误：${String(raw)} → ${String(normalize(raw))}，期望 ${String(want)}`);
  }
}

// 3) 技能采集链路：Rust 命令 → 注册 → store → 面板合并。
expect(dsh.includes("fn list_installed_skills"), "缺少技能扫描命令");
expect(dsh.includes("fn parse_skill_frontmatter"), "缺少 SKILL.md frontmatter 解析");
expect(dsh.includes("SKILL.md") && dsh.includes("skills"), "技能扫描未遵循 dsh-skill-filesystem 目录约定");
expect(lib.includes("dsh::list_installed_skills"), "技能命令未注册到 invoke_handler");
expect(store.includes("listInstalledSkills"), "store 未暴露 listInstalledSkills");
// 技能采集按当前生效上下文取：普通模式读全局根，工作台模式读工作台隔离目录。
expect(store.includes('call("list_installed_skills", { workspaceCode: code })'),
  "技能采集未带上工作台码，后端无法按隔离层选目录");
expect(store.includes('capKind: "SKILL"'), "技能项未标记为 SKILL");

// 4) 核心运行时过滤 + 结果条区分插件/技能数量。
expect(store.includes("!p.protected"), "未过滤 dsh-base 等保护项");
expect(store.includes('!p.name.startsWith("@deepseek-ai/")'), "未过滤 @deepseek-ai 运行时");
expect(panel.includes("plugins: report.pluginCount") && panel.includes("skills: report.skillCount"),
  "反馈条未分别统计插件与技能");
expect(store.includes('pluginCount: items.filter((it) => it.capKind === "PLUGIN").length'),
  "上报结果未统计插件数量");
expect(store.includes('skillCount: items.filter((it) => it.capKind === "SKILL").length'),
  "上报结果未统计技能数量");
expect(i18n.includes("{plugins}") && i18n.includes("{skills}"), "i18n 缺少插件/技能分项文案");
expect(i18n.includes('"capability.snapshotOk"'), "i18n 缺少上报成功文案");

// 5) 快照必须带当前 dsh 环境（Profile），否则同机器切换环境会互相覆盖。
// 上报逻辑已收敛到 store（面板手动上报与切换后的自动上报共用同一份口径）。
expect(api.includes("uploadUsed: (items: CapUsageItem[], profile: string)"),
  "uploadUsed 未接收 profile 参数");
expect(api.includes("body: { items, profile }"), "上报请求体未携带 profile");
expect(store.includes("const profileName = override?.profile ?? s.activeProfile"),
  "上报未读取当前激活 Profile");
expect(store.includes("capabilityApi.uploadUsed(items, profile)"), "上报未传 Profile");
expect(i18n.includes("{profile}"), "结果条文案未显示环境名");

console.log(problems.length ? `PROBLEMS:\n  ${problems.join("\n  ")}` : "SNAPSHOT PAYLOAD OK ✓");
process.exit(problems.length ? 1 : 0);
