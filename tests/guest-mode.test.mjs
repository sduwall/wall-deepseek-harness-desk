// 访客模式契约回归：管控端连不上时仍然能用本地对话，但「无身份」这件事必须可见、可控。
//
// 锁定的四件事：
//   1) 进入访客必须用户确认：前端只能带 confirmed=true 调 sso_enter_guest_mode，
//      Rust 侧对 confirmed=false 直接拒绝（防止任何自动降级绕过确认）；
//   2) 访客没有身份：Rust 的 access_token/current_user 一律失效，cloud.rs 的四个
//      通用请求封装在访客下快速失败，不去等 10 秒超时；
//   3) 本地能力不受影响：登录门放行主界面，只有管控端面板被替换成说明块；
//   4) 随时可回账号态：账号胶囊 →「登录账号」→ sso_exit_guest_mode → 登录门重判。
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = dirname(dirname(fileURLToPath(import.meta.url)));
const read = (...p) => readFileSync(join(root, ...p), "utf8");

const gate = read("src", "components", "SsoGate.tsx");
const chip = read("src", "components", "AccountChip.tsx");
const session = read("src", "lib", "session.ts");
const store = read("src", "store.tsx");
const workspacePanel = read("src", "components", "WorkspacePanel.tsx");
const capabilityPanel = read("src", "components", "CapabilityAnalyticsPanel.tsx");
const guestNotice = read("src", "components", "GuestNotice.tsx");
const app = read("src", "App.tsx");
const css = read("public", "styles.css");
const rustSso = read("src-tauri", "src", "sso.rs");
const rustCloud = read("src-tauri", "src", "cloud.rs");
const lib = read("src-tauri", "src", "lib.rs");
const caps = read("src-tauri", "capabilities", "default.json");
const manifest = read("src-tauri", "build.rs");

const problems = [];
const expect = (condition, message) => { if (!condition) problems.push(message); };

// ── 1. 进入访客要确认（前端 + 后端两侧都要挡住「自动降级」） ──
expect(
  gate.includes('call("sso_enter_guest_mode", { confirmed: true })'),
  "登录门未以 confirmed:true 调用 sso_enter_guest_mode",
);
expect(
  /if !confirmed \{[\s\S]*?return Err\(/.test(rustSso),
  "sso_enter_guest_mode 必须拒绝 confirmed=false（否则可被静默自动降级绕过）",
);
expect(
  gate.includes("guest-confirm-ok") && gate.includes("guest-confirm-cancel"),
  "缺少访客确认弹窗的「确认 / 取消」按钮",
);
expect(
  gate.includes("GUEST_LIMITED_FEATURES") && gate.includes("GUEST_AVAILABLE_FEATURES"),
  "确认弹窗必须同时列出「不可用」与「本地仍可用」，让用户知道代价",
);

// ── 2. 管控端不可达时的兜底入口 + 显式访客入口 ──
expect(
  gate.includes("controlPlaneReachable") && gate.includes("controlPlaneError"),
  "登录门未消费管控端探测结果，无法区分「登录失败」与「连不上管控端」",
);
expect(
  gate.includes("sso-gate-guest-fallback-button"),
  "管控端不可达时缺少「以访客身份继续」入口",
);
expect(
  gate.includes("sso-gate-guest-link"),
  "管控端正常时缺少显式「以访客身份进入」入口（用户可指定访客）",
);
expect(
  gate.includes('s.loggedIn || s.mode === "guest"'),
  "登录门未在访客模式下放行主界面（本地对话会被挡住）",
);

// ── 3. 访客无身份：令牌与用户信息一律失效，云端请求快速失败 ──
expect(
  rustSso.includes("pub(crate) fn is_guest()"),
  "sso.rs 缺少 is_guest() 统一判定",
);
expect(
  /pub\(crate\) fn access_token\(\) -> String \{\s*if is_guest\(\) \{\s*return String::new\(\);/.test(rustSso),
  "访客模式下 access_token 必须返回空串（不能拿残留令牌访问管控端）",
);
expect(
  /pub\(crate\) fn current_user\(\) -> Option<\(String, String\)> \{\s*if is_guest\(\) \{\s*return None;/.test(rustSso),
  "访客模式下 current_user 必须返回 None（不能冒用任何账号身份）",
);
for (const fn of ["cloud_get_optional", "cloud_post", "cloud_post_optional", "cloud_get"]) {
  const at = rustCloud.indexOf(`pub(crate) async fn ${fn}`);
  const body = rustCloud.slice(at, at + 700);
  expect(
    at >= 0 && body.includes("crate::sso::is_guest()"),
    `${fn} 未在访客模式下快速失败，会退化成 10 秒超时`,
  );
}
expect(
  rustCloud.includes('run_telemetry_session') && /if crate::sso::is_guest\(\) \{\s*return;/.test(rustCloud),
  "遥测会话线程未在访客模式下停用",
);
expect(
  rustSso.includes("SESSION_MODE_FILE") && rustSso.includes("session_mode.json"),
  "访客选择未持久化（重启后会被反复追问）",
);
expect(
  rustSso.includes("set_mode(&app, SessionMode::Account)?"),
  "登录成功后未回到账号态，访客偏好会盖过真实登录",
);

// ── 4. 命令注册 + ACL：漏登记会在运行时被拒 ──
for (const cmd of ["sso_enter_guest_mode", "sso_exit_guest_mode"]) {
  expect(lib.includes(`sso::${cmd}`), `lib.rs 未注册 ${cmd}`);
  expect(manifest.includes(`"${cmd}"`), `build.rs AppManifest 未声明 ${cmd}`);
  expect(
    caps.includes(`"allow-${cmd.replace(/_/g, "-")}"`),
    `capabilities/default.json 未放行 allow-${cmd.replace(/_/g, "-")}`,
  );
}

// ── 5. 访客态可见 + 可回到账号态 ──
expect(
  chip.includes('session.mode === "guest"') && chip.includes("account-guest-login-button"),
  "账号胶囊未提供访客标识与「登录账号」出口",
);
expect(
  chip.includes('call("sso_exit_guest_mode")'),
  "「登录账号」未调用 sso_exit_guest_mode 退出访客",
);
expect(guestNotice.includes('call("sso_exit_guest_mode")'), "访客占位块的登录入口未退出访客模式");

// ── 6. 管控端功能门控：面板与入口都要短路，覆盖「工作台 / profile 上报」等 ──
expect(
  store.includes("isGuestMode()") && store.includes("GUEST_BLOCKED_MESSAGE"),
  "store 未在访客模式下拦截云功能入口",
);
expect(
  store.includes("访客模式下不上报能力"),
  "能力 / Profile 上报未在访客模式下短路",
);
expect(
  workspacePanel.includes("GuestNotice") && workspacePanel.includes('session.mode === "guest"'),
  "工作台面板未在访客模式下替换为说明块",
);
// 能力生态：访客也允许打开面板，在面板内给登录引导，而不是点击后只弹 toast。
expect(
  capabilityPanel.includes("GuestNotice") &&
    capabilityPanel.includes('session.mode === "guest"') &&
    capabilityPanel.includes('t("capability.guestNote")'),
  "能力生态面板未在访客模式下展示登录引导（GuestNotice + guestNote）",
);
const capOpenBody = store.match(/function openCapabilityAnalytics\(\)[\s\S]*?\n  \}/);
expect(
  !!capOpenBody && !capOpenBody[0].includes("isGuestMode"),
  "能力生态入口不应在 store 层用 toast 拦截访客（应改为面板内登录引导）",
);
expect(app.includes('session.mode === "guest" ? null : <WorkspaceSwitchChip />'), "顶部工作台胶囊未在访客模式下隐藏");
expect(session.includes("useSyncExternalStore"), "会话镜像未做成可订阅状态，组件门控会读到过期值");

// ── 7. 样式齐备 ──
for (const cls of [".sso-gate-offline", ".guest-confirm-card", ".guest-notice", ".account-chip-avatar.guest"]) {
  expect(css.includes(cls), `缺少访客模式样式 ${cls}`);
}

if (problems.length) {
  for (const p of problems) console.error(`✗ ${p}`);
  process.exit(1);
}
console.log("✓ 访客模式：连不上管控端可确认进入，本地对话可用，管控端功能统一拦截");