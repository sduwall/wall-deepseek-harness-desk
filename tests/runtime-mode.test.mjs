// 运行时来源三选一契约：能明确选「自动 / 内置 dsh / 系统 dsh」。
//
// 背景：原来只有一个布尔「优先使用内置运行时」。关掉它并不等于「用系统那份」——
// 候选顺序是 DSH_BIN → 内置 → PATH，内置装着就永远赢，用户想跑系统 dsh 没有入口。
//
// 界面演进：早期是「来源下拉 + 版本下拉」两处选择；后来合并成一张卡片列表，
// 一行就是一次完整选择（来源 + 具体版本/路径），统一走 selectDshRuntime。
// 本测试守护的是语义（三态、系统模式不被内置顶替、切换后重启、不偷偷补装），
// 不绑定具体控件标签。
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

// ── 2. 后端：候选按模式过滤；系统模式必须剔除内置目录 ──
expect(
  /match runtime_mode\(app\) \{[\s\S]{0,400}RuntimeMode::Bundled =>[\s\S]{0,600}RuntimeMode::System =>/.test(dshRs),
  "dsh_command 没有按模式分支",
);
expect(dshRs.includes("fn is_managed_candidate("), "缺少 is_managed_candidate 判定");

// 系统模式的实际选路在 selected_system_dsh：显式选择的系统路径与 PATH 回退
// 都要排除应用托管目录，否则内置装着时会顶替用户选的系统 dsh。
expect(
  dshRs.includes("fn selected_system_dsh("),
  "缺少 selected_system_dsh：系统模式没有独立选路函数",
);
expect(
  /system_dsh_path[\s\S]{0,220}!is_managed_candidate\(app, &chosen\)/.test(dshRs),
  "显式选择的系统 dsh 路径没有排除内置目录",
);
expect(
  /dsh_candidates\(Some\(app\)\)[\s\S]{0,160}filter\(\|candidate\| !is_managed_candidate\(app, candidate\)\)/.test(dshRs),
  "「系统 dsh」模式的 PATH 回退没有剔除内置候选，内置装着时会顶替系统那份",
);

// ── 3. 前端：状态、选择器、重启 ──
expect(types.includes('export type RuntimeMode = "auto" | "bundled" | "system"'), "前端缺少 RuntimeMode 类型");
expect(store.includes("runtimeMode: RuntimeMode;"), "StoreState 没有 runtimeMode");
expect(store.includes("function normalizeRuntimeMode("), "缺少 normalizeRuntimeMode，非法值会漏进 UI");

// 旧的 setRuntimeMode 入口仍保留（初始化/兼容路径），切换后要重启。
expect(
  /async function setRuntimeMode\(mode: RuntimeMode\)[\s\S]{0,800}restartHarness\(\)/.test(store),
  "切换来源后没有重启 Harness，仍在用旧 dsh 跑",
);
// 新的统一选择入口：卡片点选后写偏好并由后端 select_dsh_runtime 停旧启新。
expect(
  /async function selectDshRuntime\(selection: string\)[\s\S]{0,1200}call\("select_dsh_runtime"/.test(store),
  "卡片选择没有走 select_dsh_runtime 命令",
);
expect(
  /s\.runtimeMode !== "system"[\s\S]{0,200}install_runtime/.test(store),
  "启动时自动补装内置运行时没有排除「系统 dsh」模式，会违背用户选择偷偷装内置",
);

// 三卡片列表：auto 一行、bundled 分组、system 分组，各自有明确的选择动作。
expect(settings.includes('id="dsh-runtime-list"'), "高级页缺少「自动」运行时列表 dsh-runtime-list");
expect(
  settings.includes('handleSelectRuntime("auto")'),
  "自动模式行没有调用 handleSelectRuntime(\"auto\")",
);
expect(
  settings.includes('handleSelectRuntime(`bundled:${item.version}`)'),
  "内置版本行没有按 bundled:<version> 调用 handleSelectRuntime",
);
expect(
  settings.includes('handleSelectRuntime(`system:${item.path}`)'),
  "系统 dsh 行没有按 system:<path> 调用 handleSelectRuntime",
);
expect(settings.includes('id="dsh-version-list"'), "缺少内置版本列表 dsh-version-list");
expect(settings.includes('id="system-dsh-version-list"'), "缺少系统 dsh 列表 system-dsh-version-list");

// 旧的下拉框与布尔开关必须移除，避免两套入口并存。
expect(
  !settings.includes('id="runtime-mode-select"'),
  "仍保留旧的 runtime-mode-select 下拉框，和卡片列表形成两套入口",
);
expect(!settings.includes("prefer-bundled-toggle"), "旧的「优先使用内置运行时」开关未移除，会出现两个入口");

// ── 4. 文案：中英都要有（三卡片化后的键名）──
for (const key of [
  "advanced.dshRuntimePick",
  "advanced.dshRuntimePickDesc",
  "advanced.dshRuntimeAuto",
  "advanced.dshRuntimeAutoMeta",
  "advanced.dshRuntimeBundledGroup",
  "advanced.dshRuntimeSystemGroup",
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
console.log("✓ 运行时来源：卡片列表可在「自动 / 内置 dsh / 系统 dsh」间选择，系统模式不被内置顶替，切换后重启");
