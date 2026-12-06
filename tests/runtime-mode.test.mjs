// 运行时来源三选一契约：能明确选「内置」还是「系统」。
//
// 背景：原来只有一个布尔「优先使用内置运行时」。关掉它并不等于「用系统那份」——
// 候选顺序是 DSH_BIN → 内置 → PATH，内置装着就永远赢，用户想跑系统 dsh 没有入口。
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = dirname(dirname(fileURLToPath(import.meta.url)));
const read = (...p) => readFileSync(join(root, ...p), "utf8");

const modelsRs = read("src-tauri", "src", "models.rs");
const runtimeRs = read("src-tauri", "src", "runtime.rs");
const dshRs = read("src-tauri", "src", "dsh.rs");
const store = read("src", "store.tsx");
const settings = read("src", "components", "SettingsPanel.tsx");
const types = read("src", "types.ts");
const i18n = read("src", "i18n.js");

const problems = [];
const expect = (ok, msg) => { if (!ok) problems.push(msg); };

// ── 1. 后端：三态枚举 + 旧配置迁移 ──
expect(
  /enum RuntimeMode \{[\s\S]{0,400}Auto[\s\S]{0,200}Bundled[\s\S]{0,200}System/.test(modelsRs),
  "缺少 RuntimeMode 三态枚举",
);
expect(
  /#\[serde\(rename_all = "lowercase"\)\][\s\S]{0,200}enum RuntimeMode/.test(modelsRs),
  "RuntimeMode 未按小写序列化，前端值对不上",
);
expect(
  runtimeRs.includes("fn effective_mode(&self)"),
  "缺少 effective_mode：旧版只写了 prefer_bundled=true 的用户会掉回 auto",
);
expect(
  /pub\(crate\) fn runtime_mode\(app: &AppHandle\) -> RuntimeMode/.test(runtimeRs),
  "缺少 runtime_mode()：dsh_command 没有统一的模式读取入口",
);
expect(
  /pub fn set_runtime_preference\([\s\S]{0,300}mode: Option<String>/.test(runtimeRs),
  "set_runtime_preference 不接受 mode，前端无从切换",
);

// ── 2. 后端：候选按模式过滤 ──
expect(
  /match runtime_mode\(app\) \{[\s\S]{0,400}RuntimeMode::Bundled =>[\s\S]{0,600}RuntimeMode::System =>/.test(dshRs),
  "dsh_command 没有按模式分支",
);
expect(
  /RuntimeMode::System => dsh_candidates\(Some\(app\)\)[\s\S]{0,200}filter\(\|candidate\| !is_managed_candidate\(app, candidate\)\)/.test(dshRs),
  "「系统 dsh」模式没有剔除内置候选，内置装着时会顶替系统那份",
);
expect(dshRs.includes("fn is_managed_candidate("), "缺少 is_managed_candidate 判定");

// ── 3. 前端：状态、选择器、重启 ──
expect(types.includes('export type RuntimeMode = "auto" | "bundled" | "system"'), "前端缺少 RuntimeMode 类型");
expect(store.includes("runtimeMode: RuntimeMode;"), "StoreState 没有 runtimeMode");
expect(store.includes("function normalizeRuntimeMode("), "缺少 normalizeRuntimeMode，非法值会漏进 UI");
expect(
  /async function setRuntimeMode\(mode: RuntimeMode\)[\s\S]{0,800}restartHarness\(\)/.test(store),
  "切换来源后没有重启 Harness，仍在用旧 dsh 跑",
);
expect(
  /s\.runtimeMode !== "system"[\s\S]{0,200}install_runtime/.test(store),
  "启动时自动补装内置运行时没有排除「系统 dsh」模式，会违背用户选择偷偷装内置",
);
expect(settings.includes('id="runtime-mode-select"'), "高级页缺少「运行时来源」选择器");
for (const value of ["auto", "bundled", "system"]) {
  expect(settings.includes(`<option value="${value}">`), `选择器缺少 ${value} 选项`);
}
expect(!settings.includes("prefer-bundled-toggle"), "旧的「优先使用内置运行时」开关未移除，会出现两个入口");

// ── 4. 文案 ──
for (const key of [
  "advanced.runtimeMode",
  "advanced.runtimeModeDesc",
  "advanced.runtimeMode.auto",
  "advanced.runtimeMode.bundled",
  "advanced.runtimeMode.system",
  "toast.runtimeModeChanged",
  "toast.runtimeModeRestart",
]) {
  const hits = i18n.split(`"${key}"`).length - 1;
  expect(hits === 2, `i18n 键 ${key} 出现 ${hits} 次（中英各一，应为 2）`);
}

if (problems.length) {
  for (const p of problems) console.error(`✗ ${p}`);
  process.exit(1);
}
console.log("✓ 运行时来源：可在「自动 / 内置 dsh / 系统 dsh」之间切换，切换后自动重启");