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
const store = read("src/store.tsx");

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
  api.includes("iconBase64: string"),
  "CloudWorkspace 应含服务端归一化后的图标 base64",
);
check(
  panel.includes("data:image/png;base64") && chip.includes("data:image/png;base64"),
  "设置页与切换胶囊都应展示工作台图标",
);
check(
  /\.workspace-icon\s*\{[^}]*width:\s*32px[^}]*height:\s*32px/s.test(styles) &&
    /\.workspace-chip-icon\s*\{[^}]*width:\s*24px[^}]*height:\s*24px/s.test(styles),
  "工作台图标在客户端应固定为 32x32 / 24x24",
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

// ===== 4c. 当前工作台状态必须单一数据源（面板与胶囊一致）=====
// 面板与胶囊是同一份状态的两种呈现：各自维护副本必然漂移
// （面板已切换、胶囊仍显示「普通 Profile」）。
check(
  store.includes("activeWorkspace: string"),
  "当前工作台码应提升到全局 store 作为单一数据源",
);
check(
  store.includes("refreshActiveWorkspace"),
  "store 应提供从后端对齐当前工作台码的方法",
);
check(
  panel.includes("state.activeWorkspace") && chip.includes("state.activeWorkspace"),
  "面板与胶囊都应从 store 读当前工作台码",
);
check(
  !chip.includes("setActiveCode") && !panel.includes("setActiveCode"),
  "不应在组件内各自维护当前工作台码的副本",
);
check(
  hook.includes("setActiveWorkspace(workspace.workspaceCode)")
  && hook.includes('setActiveWorkspace("")'),
  "切换与退回普通模式后应回写共享状态",
);
// 列表同样共享：胶囊收起时也要能显示当前工作台名称
check(
  store.includes("workspaces: CloudWorkspace[]"),
  "工作台列表应提升到 store 供面板与胶囊共用",
);
check(
  panel.includes("state.workspaces") && chip.includes("state.workspaces"),
  "面板与胶囊都应从 store 读工作台列表",
);

// ===== 4d. 已启用的工作台应显示当前态，而不是仍显示「启用」=====
check(
  panel.includes('data-active={isActive ? "true" : undefined}'),
  "当前工作台行应带 data-active 标记",
);
check(
  panel.includes("workspaces.currentBadge"),
  "当前工作台应显示「当前」徽标",
);
check(
  panel.includes("workspaces.deactivate") && panel.includes("doDeactivate()"),
  "当前工作台应提供「禁用」（退回普通 Profile 模式）而非「启用」",
);
check(
  panel.includes("workspaces.currentWorkspace") && panel.includes("workspaces.currentPlain"),
  "面板顶部应展示当前工作台摘要，与顶部胶囊同源",
);
check(
  chip.includes("isActive ?") && chip.includes("disabled={busyCode !== null || isActive}"),
  "胶囊中已启用的工作台应标记当前且不可重复切换",
);
check(
  chip.includes("activeCode === \"\""),
  "胶囊在普通 Profile 模式时应禁用「使用普通 Profile」",
);
check(
  styles.includes(".workspace-current-badge") && styles.includes('.workspace-row[data-active="true"]'),
  "应为当前工作台提供徽标与行高亮样式",
);

// ===== 4e. 禁用工作台必须把 profile 还回普通模式 =====
// 工作台启用只是临时借用它的归属 profile（如 wall）。若启用时把用户对普通模式
// 的偏好覆盖掉，禁用后 profile 会停在 wall 上：界面显示「当前 Profile = wall」，
// 而用户以为已经退回 web。
check(
  store.includes("plainProfile: string"),
  "普通模式的 profile 应独立成字段，不被工作台覆盖",
);
check(
  store.includes('localStorage.setItem("plainProfile", name)'),
  "用户显式选择 profile 时应写入 plainProfile 键",
);
check(
  hook.includes("applyWorkspaceProfile(result.profileCode)"),
  "启用工作台只同步当前生效 profile",
);
check(
  !/setActiveProfile\(/.test(hook),
  "工作台切换不应调用 setActiveProfile（会覆盖普通模式偏好）",
);
check(
  hook.includes('workspaceCode: ""') && hook.includes("profileCode: plain"),
  "禁用工作台时应把普通模式的 profile 传回后端",
);
check(
  rust.includes("回到普通模式：清空工作台，并把 profile 切回调用方指定的普通 profile"),
  "Rust 侧回到普通模式时应写回 active_profile",
);
check(
  store.includes('call("set_active_profile", { name: stateRef.current.plainProfile })'),
  "启动时要把普通模式 profile 下发给后端，否则每次启动都退回 web 基线",
);
check(
  settings.includes("profiles.plainMode") && settings.includes("state.plainProfile"),
  "设置页应展示普通模式使用的 profile",
);
check(
  settings.includes("disabled={workspaceActive}"),
  "工作台启用中应锁定 profile 下拉（profile 跟随工作台）",
);
check(
  i18n.includes('"profiles.plainModeDesc"') && i18n.includes('"profiles.runningProfile"'),
  "应有普通模式与实际运行 profile 的文案",
);

// ===== 4f. 设置页改 profile 后，聊天页胶囊要跟着变 =====
// 胶囊（iframe 覆盖层）此前在普通 Profile 模式下固定显示「普通 Profile」，
// 用户在设置页把 profile 换成 wall 后它纹丝不动，与设置页对不上，
// 表现为「设置里已经是 wall，前端这个胶囊还是普通 Profile」。
check(
  chip.includes("? state.activeProfile"),
  "普通 Profile 模式下胶囊应显示当前生效的 profile 名",
);
check(
  !chip.includes('t("workspaces.chipPlain")\n    : current'),
  "胶囊不应在普通模式回退成固定的「普通 Profile」文案",
);
check(
  chip.includes("workspaces.chipPlainTitle") && chip.includes("workspaces.chipWorkspaceTitle"),
  "胶囊应按普通/工作台两种模式给出各自的 tooltip",
);
check(
  chip.includes("workspace-chip-context") && styles.includes(".workspace-chip-context"),
  "胶囊菜单应显示当前上下文摘要，并配套样式",
);
// 切换 profile 必须等后端 active_profile 落定再重启，否则重启读到旧值，
// 表现为「界面显示 wall、Harness 实际用 web 启动」。
check(
  store.includes("async function setActiveProfile(name: string): Promise<void>"),
  "setActiveProfile 应返回 Promise，供调用方等待后端落定",
);
check(
  settings.includes("await setActiveProfile(name)"),
  "设置页切换 profile 应等待后端写入后再重启 Harness",
);
// onChange 函数体切片：取到下一个顶层函数定义为止（不能用固定长度窗口——
// 函数体一改长，窗口就装不下 restartHarness，断言会误判）。
const onChangeStart = settings.indexOf(
  "async function onChange(event: React.ChangeEvent<HTMLSelectElement>)",
);
const onChangeEnd = settings.indexOf("\n  function ", onChangeStart + 10);
const profileOnChange = settings.slice(onChangeStart, onChangeEnd === -1 ? undefined : onChangeEnd);
check(
  profileOnChange.indexOf("await setActiveProfile(name)") !== -1 &&
    profileOnChange.indexOf("await setActiveProfile(name)") <
      profileOnChange.indexOf("restartHarness()"),
  "重启 Harness 必须排在 setActiveProfile 之后",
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

// ===== 4g. 卡片上的「N 个插件 / N 个技能」必须能点开看清单 =====
const assetChips = read("src/components/AssetChips.tsx");
check(panel.includes("AssetChips"), "工作台卡片应复用共享的插件/技能清单组件");
check(panel.includes("assetDetail"), "应记录当前展开的插件/技能清单");
check(
  panel.includes("workspace-tag-button") &&
    panel.includes('title={t("workspaces.assetHint")}'),
  "插件/技能标签应可点击并提示查看清单",
);
check(
  panel.includes('setAssetDetail((prev) =>'),
  "再次点击标签应收起清单（受控展开）",
);
check(
  panel.includes("workspaces.pluginsDetail") && panel.includes("workspaces.skillsDetail"),
  "展开清单应分别标注「启用插件 / 启用技能」",
);
check(
  panel.includes("workspaces.pluginsEmpty") && panel.includes("workspaces.skillsEmpty"),
  "空白名单时应说明「启用全部插件 / 沿用默认技能根」",
);
check(
  assetChips.includes("ASSET_PREVIEW_LIMIT") && assetChips.includes("bundle-list-scroll"),
  "清单组件应折叠 + 展开后限高滚动",
);
check(
  styles.includes(".workspace-tag-button") && styles.includes(".workspace-asset-detail"),
  "可点击标签与展开区应有对应样式",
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
  "workspaces.currentBadge",
  "workspaces.deactivate",
  "workspaces.currentPlain",
  "workspaces.currentWorkspace",
  "workspaces.assetHint",
  "workspaces.pluginsDetail",
  "workspaces.skillsDetail",
  "workspaces.pluginsEmpty",
  "workspaces.skillsEmpty",
]) {
  check(i18n.includes(`"${key}"`), `缺少文案 ${key}`);
}
// ===== 7. 主界面顶部切换胶囊（iframe 覆盖层）=====
check(app.includes("<WorkspaceSwitchChip />"),
  "主界面应挂载顶部工作台切换胶囊");
check(store.includes('call("get_active_workspace")'),
  "store 应从 Rust 读取当前工作台码，供面板与胶囊共用");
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
// dsh 的设置/插件对话框开在 iframe 内，父页拿不到 open 状态。
// 胶囊是浮在 iframe 之上的覆盖层，模态打开时底层对话页的「标准模式」按钮仍在
// DOM 里，定位会把胶囊贴到对话框面板上（表现为浮在设置页某个按钮旁）。
// 故须读 iframe DOM 找 aria-modal，模态存在时整块隐藏。
check(chip.includes('querySelector(\'[aria-modal="true"]\')'),
  "胶囊应检测 iframe 内的模态对话框");
check(chip.includes("setFrameModalOpen(modal !== null)"),
  "胶囊应把 iframe 内模态的开关状态记下来");
check(chip.includes("if (overlayOpen || frameModalOpen || conversationActive) return null"),
  "iframe 内模态打开或对话已开始时胶囊应整块隐藏");
check(chip.includes('chip.style.display = "none"'),
  "插件 / 自动化任务等非会话页无 preset 座位时胶囊应隐藏 DOM");
check(chip.includes('chip.style.display = "";'),
  "回到会话/对话工程页时胶囊应恢复显示");
check(chip.includes('doc.querySelector("[data-message-bubble]")'),
  "对话开始应检测用户消息气泡 data-message-bubble");
check(chip.includes('doc.querySelector("[data-chat-turn]")'),
  "对话开始应检测对话轮次 data-chat-turn");
check(chip.includes("if (frameModalOpen) setOpen(false)"),
  "iframe 内模态打开时应收起已展开的菜单");
check(chip.includes("[overlayOpen, frameModalOpen, conversationActive, alignToPresetSeat]"),
  "模态/对话关闭后应重新对齐胶囊（内联坐标随卸载丢失）");
// 裸 profile 值（如 wall）容易被当成默认项，列表每行都要显式写「Profile：xxx」。
check(chip.includes('t("workspaces.profileTag", { profile: workspace.profileCode })'),
  "工作台列表每行应显式标注所属 Profile");
check(chip.includes('t("workspaces.profileTag", { profile: state.plainProfile })'),
  "「使用普通 Profile」行应显式标注待返回的 Profile");
check(i18n.includes('"workspaces.profileTag": "Profile：{profile}"')
  && i18n.includes('"workspaces.profileTag": "Profile: {profile}"'),
  "中英文均应提供 Profile 标签文案");
check(styles.includes("max-height: min(70vh, calc(100vh - var(--workspace-chip-top) - 72px))")
  && styles.includes("overflow-y: auto"),
  "工作台变多时菜单应限高并可滚动，不被窗口底部裁掉");
check(modelsRust.includes("intentional_stop_pid") && dshRust.includes("intentional_stop_pid.store"),
  "受控停止须按 PID 标记，避免 profile 切换被误判为异常重启");
check(dshRust.includes("is_controlled_exit(") && dshRust.includes("u64::from(watched_pid) == intentional_pid"),
  "崩溃守护须用等待到的 PID 与受控停止标记比对");

// ===== 9. 工作台列表为 null 时不能拖垮整棵树 =====
// 后端 /workspace/list 异常时会返回 null（鉴权失败时 Rust 层直接给 null）。
// workspaces 提升为全局 state 后，原样写入 null 会让读 .length 的胶囊抛
// "Cannot read properties of null"，React 整棵树崩掉、客户端白屏。
check(api.includes("return Array.isArray(list) ? (list as CloudWorkspace[]) : []"),
  "getWorkspaces 应对非数组响应兜底成空数组");
check(store.includes("workspaces: Array.isArray(list) ? list : []"),
  "refreshWorkspaces 写入全局 state 前应校验是数组");
check(chip.includes("const workspaces = state.workspaces;"),
  "胶囊读取全局工作台列表");

// ===== 10. 能力快照的口径：工作台隔离 + 自动上报 =====
// 工作台不是「profile 之上的一层无关上下文」：隔离层把技能发现根指向工作台自有
// 目录并关掉默认根，插件则按白名单禁用了一部分。快照必须按「当前生效上下文」
// 取值，否则会把没生效的能力算成在用。
check(store.includes('call("list_installed_skills", { workspaceCode: code })'),
  "读技能时须带上当前工作台码，让后端按隔离层选目录");
check(rust.includes("pub(crate) fn workspace_skills_root(workspace_code: &str)"),
  "后端须提供按工作台解析技能根的能力");
check(rust.includes('patch_content.contains("includeDefaultRoots: false")'),
  "技能根判定须以 patch 是否关掉默认根为准，与 dsh 实际行为一致");
check(store.includes("workspaceCode ? `${profileName}@${workspaceCode}` : profileName"),
  "快照的环境标识须带上工作台码，避免与普通模式互相覆盖");
check(store.includes("!disabled.has(p.name)"),
  "工作台隔离层禁用的插件不应算作在用");
check(hook.includes("setWorkspaceDisabledPluginIds(result.disabledPluginIds)"),
  "启用工作台后须记录被禁用的插件");
check(hook.includes("setWorkspaceDisabledPluginIds([])"),
  "退出工作台后须清空被禁用的插件");
check(hook.includes("await reportAfterSwitch({"),
  "工作台切换后应自动上报一次能力快照");
check(hook.includes("workspaceCode: workspace.workspaceCode"),
  "工作台切换后的上报须显式带上新工作台码（同一 tick 里 store 还是旧值）");
check(settings.includes("await reportCapabilitySnapshot({"),
  "设置页切换 profile 后应自动上报一次能力快照");
check(store.includes("reportCapabilitySnapshot: (override?: {"),
  "快照上报应支持显式指定上下文，避免读到渲染前的旧状态");

const zhCount = (i18n.match(/"workspaces\./g) || []).length;

console.log(`✓ 工作台契约检查通过（${zhCount} 处 workspaces 文案键）`);
