// 「安装内置 dsh」契约：入口必须存在，且后端真的装（不能因为有系统 dsh 就空转）。
//
// 线上问题：机器上只有系统 PATH 的 dsh 时，更新页只有一个「检查内置 dsh 更新…」，
// 高级页的「安装运行时」又被 state.runtime.available 判成隐藏 —— 用户无处可点；
// 而后端 install_runtime_inner 开头就是 `if dsh_command(app).is_some() { return Ok(()) }`，
// 即使点到了也直接返回，安装必然「成功」但什么都没发生。
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = dirname(dirname(fileURLToPath(import.meta.url)));
const read = (...p) => readFileSync(join(root, ...p), "utf8");

const runtimeRs = read("src-tauri", "src", "runtime.rs");
const modelsRs = read("src-tauri", "src", "models.rs");
const settings = read("src", "components", "SettingsPanel.tsx");
const store = read("src", "store.tsx");
const types = read("src", "types.ts");
const i18n = read("src", "i18n.js");

const problems = [];
const expect = (ok, msg) => { if (!ok) problems.push(msg); };

// ── 1. 后端：跳过条件只看「内置是否已装」 ──
const installFn = runtimeRs.slice(runtimeRs.indexOf("async fn install_runtime_inner"));
const guard = installFn.slice(0, installFn.indexOf("state.runtime_installing"));
expect(
  !guard.includes("dsh_command(app).is_some()"),
  "install_runtime_inner 仍用 dsh_command().is_some() 做前置判断：有系统 dsh 时会直接返回，安装变成空操作",
);
expect(
  guard.includes("managed_dsh_version(Some(app)).is_some()"),
  "install_runtime_inner 应以「内置 dsh 是否已安装」作为跳过条件",
);

// ── 2. 后端把「内置是否已装」如实告诉前端 ──
expect(modelsRs.includes("bundled_version: Option<String>"), "RuntimeStatus 缺少 bundled_version：前端只能靠 source 猜，系统 dsh 会让入口消失");
expect(runtimeRs.includes("bundled_version: managed_dsh_version(Some(app))"), "runtime_status_snapshot 未填充 bundled_version");
expect(types.includes("bundled_version?: string | null"), "前端类型缺少 bundled_version");

// ── 3. 前端：更新页有安装入口，且按 bundled_version 判断 ──
expect(settings.includes('id="install-bundled-dsh-button"'), "更新页缺少「安装内置 dsh」按钮");
expect(
  /install-bundled-dsh-button[\s\S]{0,400}onClick=\{\(\) => void installRuntime\(\)\}/.test(settings),
  "安装按钮没有调用 installRuntime",
);
expect(
  settings.includes("const bundledInstalled = bundledVersion !== \"\""),
  "更新页没有按 bundled_version 判断内置是否已装",
);
expect(
  /!bundledInstalled \? \(/.test(settings),
  "安装按钮的显示条件没有用 bundledInstalled，系统 dsh 下会消失",
);
// 高级页同理：不能再按 available 隐藏
expect(
  !/runtime-install-button[\s\S]{0,300}state\.runtime\?\.available && !state\.runtime\?\.installing/.test(settings),
  "高级页仍按 available 隐藏「安装运行时」按钮，内置入口会被系统 dsh 顶掉",
);
expect(
  /runtime-install-button[\s\S]{0,300}state\.runtime\?\.bundled_version/.test(settings),
  "高级页应改为按 bundled_version 隐藏按钮",
);

// ── 4. 安装进度：runtime-progress 要映射到进度卡片 ──
expect(
  /busyOperation === "runtime-install"[\s\S]{0,300}setUpdateProgress/.test(store),
  "runtime-progress 没有映射到进度卡片，安装过程对用户不可见",
);
expect(
  /async function installRuntime[\s\S]{0,2000}\(failed \? \{\} : \{ updateProgress: null \}\)/.test(store),
  "installRuntime 成功后没有清掉进度卡片",
);
// 失败时反而要留住卡片：只弹一个瞬时 toast，用户回头看就已经没线索了。
expect(
  /async function installRuntime[\s\S]{0,2000}setUpdateProgress\(\{ message, error: message, done: true \}\)/.test(store),
  "installRuntime 失败后没有把失败原因留在进度卡片里",
);

// ── 5. 文案：中英都要有 ──
for (const key of ["updates.installBundledDsh", "updates.installBundledDshBusy", "runtime.installingTitle", "runtime.installFailed"]) {
  const hits = i18n.split(`"${key}"`).length - 1;
  expect(hits === 2, `i18n 键 ${key} 出现 ${hits} 次（中英各一，应为 2）`);
}

// ── 6. 装哪个版本：按 npm 上「兼容」的最新版解析，不能拿随包常量 → 会装成远古版本 ──
const updateRs = read("src-tauri", "src", "update.rs");
const configRs = read("src-tauri", "src", "config.rs");
expect(
  updateRs.includes("pub(crate) async fn resolve_bundled_dsh_target()"),
  "缺少 resolve_bundled_dsh_target：安装内置 dsh 时没有按 npm 解析版本",
);
expect(
  /fn published_dsh_versions[\s\S]{0,2400}?npm 未返回 dsh 的可用版本/.test(updateRs),
  "published_dsh_versions 没有兜底错误文案",
);
expect(
  runtimeRs.includes("let dsh_version = target.version.clone()"),
  "install_runtime_inner 没有按解析出的版本安装 dsh",
);
expect(
  !/install_dsh_package\(app, state, &node_root, &dsh_staging, DSH_VERSION\)/.test(runtimeRs),
  "安装 dsh 仍直接用 DSH_VERSION 常量，会装到过期版本（0.1.2-rc.1）",
);
expect(
  !/DSH_VERSION: &str = "0\.1\.2/.test(configRs),
  "DSH_VERSION 兜底值仍停在 0.1.2-rc.1",
);

if (problems.length) {
  for (const p of problems) console.error(`✗ ${p}`);
  process.exit(1);
}
console.log("✓ 安装内置 dsh：入口按 bundled_version 显隐，后端不再因系统 dsh 空转，进度可见");