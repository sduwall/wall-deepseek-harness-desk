// 本轮契约：安装内置 dsh 的失败修复、进度卡归位、状态单行省略、不覆盖全局、代理配置。
//
// 线上问题（逐个对应下面的断言）：
// 1) 安装内置 dsh 在 5% 处失败，日志是 `\"C:\…\npm.cmd\" 不是内部或外部命令`：
//    std 把内层引号转义成 `\"`，cmd.exe 不认反斜杠转义。
// 2) 进度卡片钉在更新页最顶部，离「安装内置 dsh」按钮很远，用户以为没进度。
// 3) 状态列允许换行，长文案把 4 列网格撑高、把操作按钮挤成窄条。
// 4) 安装内置 dsh 会往 ~/.local/bin 写 dsh 包装脚本，盖住用户自己的全局 dsh。
// 5) Windows/Linux 完全没有出网代理支持，下载 Node.js / 装 dsh 只能干等。
import { readFileSync, existsSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = dirname(dirname(fileURLToPath(import.meta.url)));
const read = (...p) => readFileSync(join(root, ...p), "utf8");
const exists = (...p) => existsSync(join(root, ...p));

const runtimeRs = read("src-tauri", "src", "runtime.rs");
const netRs = read("src-tauri", "src", "net.rs");
const dshRs = read("src-tauri", "src", "dsh.rs");
const updateRs = read("src-tauri", "src", "update.rs");
const settings = read("src", "components", "SettingsPanel.tsx");
const store = read("src", "store.tsx");
const css = read("public", "styles.css");
const i18n = read("src", "i18n.js");

const problems = [];
const expect = (ok, msg) => { if (!ok) problems.push(msg); };

// ── 1. npm 不再经 cmd.exe：node + npm-cli.js 直跑 ──
const installFn = runtimeRs.slice(
  runtimeRs.indexOf("fn install_dsh_package"),
  runtimeRs.indexOf("fn install_dsh_package") + 2500,
);
expect(
  !/hidden_command\("cmd\.exe"\)/.test(installFn),
  "install_dsh_package 仍在拼 cmd.exe 命令行：std 会把内层引号转成 \\\"，cmd 不认，安装必然失败",
);
expect(
  installFn.includes("npm-cli.js"),
  "install_dsh_package 应直接执行 npm 的 npm-cli.js（用内置 node），不经过 shell",
);
expect(
  installFn.includes("node_executable(node_root)"),
  "install_dsh_package 应使用内置 node 可执行文件来跑 npm-cli.js",
);
// npm 11.6+ 默认不跑依赖的 install 脚本：dsh 的原生依赖（node-pty / koffi）会缺二进制。
expect(
  installFn.includes("--dangerously-allow-all-scripts"),
  "install_dsh_package 没有放行依赖安装脚本：npm 11.6+ 会跳过 node-pty/koffi 的 prebuild",
);

// ── 1b. 内置 Node 版本要满足兼容区间内 dsh 的 engines ──
// npm 上 0.2.3-alpha.4 的 engines.node 是 ^24.22.3；内置 24.19.0 会带 EBADENGINE。
const nodeVersion = /const NODE_VERSION: &str = "([\d.]+)"/.exec(read("src-tauri", "src", "config.rs"))?.[1] ?? "";
const [nodeMajor, nodeMinor, nodePatch] = nodeVersion.split(".").map(Number);
const newNodeer = nodeMajor > 24 || (nodeMajor === 24 && (nodeMinor > 22 || (nodeMinor === 22 && nodePatch >= 3)));
expect(
  nodeVersion !== "" && newNodeer,
  `NODE_VERSION=${nodeVersion || "?"} 低于 0.2.3-alpha.4 要求的 24.22.3，装完会 EBADENGINE`,
);

// ── 2. 进度卡片跟着按钮走，并且区分 app / dsh 两条链路 ──
expect(
  /function UpdateProgressCard\(\{ scope \}/.test(settings),
  "UpdateProgressCard 没有 scope 参数：app 更新与 dsh 安装会共用同一张卡片，位置只能二选一",
);
const dshGroup = settings.slice(
  settings.indexOf('id="install-bundled-dsh-button"'),
  settings.indexOf('id="install-bundled-dsh-button"') + 1600,
);
expect(
  /<UpdateProgressCard scope="dsh" \/>/.test(dshGroup),
  "dsh 区块里没有渲染进度卡：安装内置 dsh 的进度离按钮太远，用户以为没进度",
);
const appCard = settings.indexOf('<UpdateProgressCard scope="app" />');
expect(appCard > 0, "更新页顶部缺少 app 范围进度卡");

// ── 3. 状态列单行省略（hover 看全文），不再撑高卡片 ──
const statusRule = css.slice(
  css.indexOf(".setting-info-grid strong.info-status"),
  css.indexOf(".setting-info-grid strong.info-status") + 220,
);
expect(
  /white-space: nowrap/.test(statusRule),
  "状态列没有恢复 nowrap：长状态会换行撑高卡片，把操作按钮挤窄",
);
expect(
  !/white-space: normal/.test(statusRule),
  "状态列仍是 white-space: normal",
);
expect(
  /className="info-status" title=/.test(settings),
  "状态列缺少 title 属性：单行省略后用户看不到全文",
);

// ── 4. 未安装状态的文案变短（详细口径留给兼容说明） ──
const notInstalled = updateRs.slice(
  updateRs.indexOf("尚未安装内置 dsh"),
  updateRs.indexOf("尚未安装内置 dsh") + 200,
);
expect(
  !notInstalled.includes("dsh_compat_description"),
  "未安装状态仍然拼接整段兼容区间说明：状态列会被撑成长段落",
);

// ── 5. 内置 dsh 不写用户 PATH，只清理自己留下的包装脚本 ──
expect(
  !dshRs.includes("fn link_dsh_to_path"),
  "仍保留 link_dsh_to_path：安装内置 dsh 会覆盖用户全局 dsh",
);
expect(
  dshRs.includes("fn unlink_dsh_from_path"),
  "缺少 unlink_dsh_from_path：老版本写下的 ~/.local/bin/dsh 包装脚本没人清理",
);
const unlinkFn = dshRs.slice(
  dshRs.indexOf("fn unlink_dsh_from_path"),
  dshRs.indexOf("fn unlink_dsh_from_path") + 1600,
);
expect(
  /fs::remove_file/.test(unlinkFn) && !/fs::write|create_dir_all/.test(unlinkFn),
  "unlink_dsh_from_path 只该删除自己写的包装脚本，不该再写入或新建目录",
);
expect(
  !runtimeRs.includes("link_dsh_to_path") && !updateRs.includes("link_dsh_to_path"),
  "安装/更新内置 dsh 后仍在调用 link_dsh_to_path：会重新写 PATH 包装脚本",
);

// ── 6. 代理配置：后端命令、持久化、环境变量、权限、UI、文案 ──
expect(netRs.includes("fn init_proxy_config"), "net.rs 缺少 init_proxy_config：启动时不会把代理铺进环境变量");
expect(netRs.includes("fn apply_proxy_env"), "net.rs 缺少 apply_proxy_env");
expect(
  /ProxyMode::Off => None/.test(netRs) && /remove_var/.test(netRs),
  "直连模式没有清掉继承来的代理环境变量：选「直连」仍可能被系统变量代理",
);
expect(
  netRs.includes("NO_PROXY") && netRs.includes("127.0.0.1"),
  "没有设置 NO_PROXY：本机 dsh / 管控端会被塞进代理",
);
expect(
  netRs.includes("pub(crate) fn get_proxy_config") && netRs.includes("pub(crate) fn set_proxy_config"),
  "缺少 get_proxy_config / set_proxy_config 命令",
);
expect(
  exists("src-tauri", "permissions", "autogenerated", "get_proxy_config.toml") &&
    exists("src-tauri", "permissions", "autogenerated", "set_proxy_config.toml"),
  "缺少代理命令的权限 toml",
);
expect(
  read("src-tauri", "build.rs").includes('"set_proxy_config"'),
  "build.rs 的 AppManifest 未登记代理命令",
);

expect(
  /id="proxy-mode-select"/.test(settings) && /id="proxy-url-input"/.test(settings) && /id="proxy-save-button"/.test(settings),
  "设置页缺少代理配置入口（模式选择 / 地址 / 保存）",
);
expect(
  store.includes('call("set_proxy_config"') && store.includes('call("get_proxy_config"'),
  "store 没有接上代理配置的读写命令",
);
for (const key of ["advanced.section.network", "advanced.proxyMode", "advanced.proxyMode.system", "advanced.proxyMode.custom", "advanced.proxyMode.off", "advanced.proxyUrl", "advanced.proxySave", "toast.proxySaved"]) {
  const occurrences = i18n.split(`"${key}"`).length - 1;
  expect(occurrences >= 2, `i18n 缺少中英双语文案：${key}`);
}

if (problems.length > 0) {
  console.error("✗ 安装/进度/代理契约不满足：");
  for (const problem of problems) console.error(`  - ${problem}`);
  process.exit(1);
}
console.log("✓ 安装内置 dsh 走 node+npm-cli、进度贴按钮、状态单行省略、不覆盖全局、代理可配");