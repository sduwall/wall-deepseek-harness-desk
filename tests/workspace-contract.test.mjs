// 工作台（workspace）契约测试
//
// 锁住三件事：
// 1. 客户端从管控端拉取工作台的路径落在桌面端白名单内（Rust 无需改白名单）；
// 2. 隔离由 dsh 原生能力兑现：cordis patch 按 id 禁用插件 + 技能根 + 会话根；
// 3. 工作台共享归属 profile 的依赖（不新建 profile 目录），产物放在 workspaces/ 下。
import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const root = resolve(here, "..");
const read = (p) => readFileSync(resolve(root, p), "utf8");

const api = read("src/lib/marketApi.ts");
const panel = read("src/components/WorkspacePanel.tsx");
const hook = read("src/lib/useWorkspaceSwitch.ts");
const chip = read("src/components/WorkspaceSwitchChip.tsx");
const app = read("src/App.tsx");
const styles = read("public/styles.css");
const rust = read("src-tauri/src/workspace.rs");
const libRust = read("src-tauri/src/lib.rs");
const dshRust = read("src-tauri/src/dsh.rs");
const modelsRust = read("src-tauri/src/models.rs");
const settings = read("src/components/SettingsPanel.tsx");
const i18n = read("src/i18n.js");

const check = (cond, message) => {
  if (!cond) throw new Error(message);
};

// ===== 1. 拉取路径 =====
check(
  api.includes('path: `${BASE}/workspace/list`'),
  "工作台拉取路径应为 capability/workspace/list",
);
check(
  api.includes("export async function getWorkspaces"),
  "应导出 getWorkspaces",
);
check(
  api.includes("pluginIds: string[]"),
  "CloudWorkspace 应含 pluginIds 白名单",
);
check(
  api.includes("skills: string[]"),
  "CloudWorkspace 应含 skills 技能集",
);

// ===== 2. 隔离机制（Rust 侧物化）=====
check(rust.includes('const ENTRY_SKILL_FILESYSTEM: &str = "skill-filesystem"'),
  "应按 skill-filesystem entry id 覆盖技能发现配置");
check(rust.includes('const ENTRY_SESSION_PERSISTENCE: &str = "session-persistence-jsonl"'),
  "应按 session-persistence-jsonl entry id 覆盖会话存储根");
check(rust.includes("disabled: true"),
  "白名单外的插件应通过 disabled 裁剪");
check(rust.includes("includeDefaultRoots: false"),
  "工作台应关掉默认技能根以隔离技能");
check(rust.includes("customSkillDirs"),
  "工作台应把技能发现根指向自有目录");
check(rust.includes("root:"),
  "工作台应覆盖会话存储 root");

// 依赖共享：工作台产物不放 profiles/ 下（否则会被当成独立 profile，依赖也无法共享）
check(rust.includes('const WORKSPACES_DIR: &str = "workspaces"'),
  "工作台产物应放在 workspaces/ 目录");
check(!rust.includes('join("profiles")'),
  "工作台不应创建 profiles/ 子目录，避免被当成独立 profile");

// 空白名单 = 不裁剪
check(
  rust.includes("if !allowed_plugin_ids.is_empty()"),
  "空白名单时应不裁剪任何插件",
);

// ===== 3. 启动时附加隔离层 =====
check(dshRust.includes("dsh_web_arguments_with_patches"),
  "启动参数应支持多 patch 覆盖层");
check(dshRust.includes("spawn_dsh_with_patches"),
  "spawn 应支持附加 patch");
check(dshRust.includes('workspace::workspace_patch_path'),
  "启动时应读取工作台 patch 路径");
check(dshRust.includes("active_workspace"),
  "启动时应读取当前工作台状态");
check(
  dshRust.includes("workspace_patches.push"),
  "工作台 patch 应被附加到启动参数",
);

// ===== 4. 前端面板 =====
check(settings.includes('id: "workspaces"'),
  "设置页应有工作台 tab");
check(settings.includes("<WorkspacePanel />"),
  "设置页应渲染工作台面板");
check(hook.includes('invoke<MaterializationResult>("materialize_workspace"'),
  "切换 hook 应调用物化命令");
check(hook.includes('call("set_active_workspace"'),
  "切换 hook 应切换当前工作台");
check(hook.includes("knownPluginIds"),
  "切换 hook 应把插件全集传给本地计算禁用集合");
check(panel.includes("useWorkspaceSwitch"),
  "面板应复用公共切换逻辑");

// ===== 4b. 切换工作台必须提示会切 Profile 并确认 =====
check(panel.includes("confirmingCode"),
  "面板应有「待确认工作台」状态");
check(panel.includes("willSwitchProfile"),
  "面板应判断是否会切换 Profile");
check(panel.includes("workspaces.switchProfileConfirm"),
  "切换 Profile 前应有确认文案");
check(panel.includes("workspaces.confirmSwitch"),
  "应有确认切换按钮文案");
check(panel.includes("workspaces.cancel"),
  "应有取消文案");
check(
  panel.includes('setConfirmingCode(workspace.workspaceCode)'),
  "点击启用应进入确认态而非直接切换",
);
check(
  panel.includes("setConfirmingCode(null)"),
  "取消应回到非确认态",
);
// 确认态下才真正执行切换：确认按钮绑定 doActivate，而 doActivate 才调用 activate
check(
  panel.includes("onClick={() => void doActivate(workspace)}"),
  "确认按钮应绑定 doActivate 而非直接切换",
);
check(
  /async function doActivate[\s\S]*?await activate\(workspace/.test(panel),
  "只有 doActivate 内部才执行切换",
);

// ===== 5. A 方案：插件清单来自 profile 真实 entry 树 =====
const dumpRust = read("src-tauri/src/dsh_profile_dump.rs");
check(
  dumpRust.includes("profile_entry_inventory"),
  "应有从 dump-config 派生清单的函数",
);
check(
  dumpRust.includes('"--dump-config"'),
  "应调用 dsh --dump-config 拿真实 entry 树",
);
check(
  dumpRust.includes("build_preset_rewrite"),
  "应能重写 preset 以禁用其内嵌插件",
);
check(
  dumpRust.includes("inject_preset_skill_dirs"),
  "应能把技能根注入 preset 内的 skill-filesystem",
);
check(
  rust.includes("build_patch_yaml_with_dump"),
  "工作台 patch 生成应支持 preset 重写",
);
check(
  rust.includes("INFRASTRUCTURE_ENTRY_IDS"),
  "基础设施 entry（会话存储/宿主服务）不应被白名单裁剪禁用",
);
check(
  rust.includes('trimmed.starts_with("preset-")'),
  "preset 本身不应被整体禁用",
);
check(
  panel.includes("pluginInventorySource"),
  "面板应展示插件清单来源（dump/fallback）",
);

// ===== 6. 文案 =====
for (const key of [
  "workspaces.title",
  "workspaces.note",
  "workspaces.activate",
  "workspaces.loadFailed",
  "workspaces.usePlainProfile",
  "workspaces.switchProfileConfirm",
  "workspaces.switchConfirm",
  "workspaces.confirmSwitch",
  "workspaces.cancel",
  "workspaces.chipTitle",
  "workspaces.chipPlain",
  "workspaces.chipCurrent",
]) {
  check(i18n.includes(`"${key}"`), `缺少文案 ${key}`);
}
// ===== 7. 主界面顶部切换胶囊（iframe 覆盖层）=====
check(app.includes("<WorkspaceSwitchChip />"),
  "主界面应挂载顶部工作台切换胶囊");
check(chip.includes('invoke<string>("get_active_workspace")'),
  "胶囊应从 Rust 读取当前工作台码");
check(chip.includes("useWorkspaceSwitch"),
  "胶囊应复用公共切换逻辑，与面板保持一致");
check(chip.includes("confirmingCode"),
  "胶囊切换前应有确认态");
check(chip.includes("workspaces.switchProfileConfirm"),
  "胶囊切换 Profile 前应有确认文案");
check(chip.includes("data-workspace-chip"),
  "胶囊应有稳定标记供定位/测试");
check(rust.includes("fn get_active_workspace"),
  "Rust 应提供读取当前工作台的命令");
check(libRust.includes("workspace::get_active_workspace"),
  "读取工作台命令应注册到 Tauri");
// 定位用 CSS 变量暴露，dsh 改版后可调；不硬编码死坐标在逻辑里
check(styles.includes("--workspace-chip-top"),
  "胶囊顶部定位应由 CSS 变量控制以便对齐");
check(styles.includes("--workspace-chip-left"),
  "胶囊水平定位应由 CSS 变量控制以便对齐");
check(chip.includes("contentDocument") && chip.includes('aria-haspopup="menu"'),
  "胶囊应读取同源 iframe 内的 agent preset 按钮定位到「标准模式」右侧");
check(chip.includes('chip.dataset.anchored = "preset-seat"'),
  "胶囊应标记已锚定到 preset 按钮，便于排查定位失败");
check(chip.includes('className="workspace-chip-backdrop"') && chip.includes('event.key !== "Escape"'),
  "菜单应支持点击外部（含 iframe 内）与 Esc 收起");
check(styles.includes("max-height: min(70vh, calc(100vh - var(--workspace-chip-top) - 72px))")
  && styles.includes("overflow-y: auto"),
  "工作台变多时菜单应限高并可滚动，不被窗口底部裁掉");
check(modelsRust.includes("intentional_stop_pid") && dshRust.includes("intentional_stop_pid.store"),
  "受控停止须按 PID 标记，避免 profile 切换被误判为异常重启");
check(dshRust.includes("is_controlled_exit(") && dshRust.includes("u64::from(watched_pid) == intentional_pid"),
  "崩溃守护须用等待到的 PID 与受控停止标记比对");

const zhCount = (i18n.match(/"workspaces\./g) || []).length;

console.log(`✓ 工作台契约检查通过（${zhCount} 处 workspaces 文案键）`);
