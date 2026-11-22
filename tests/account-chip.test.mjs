// 主界面账号入口契约回归：登录后主界面必须常驻可见当前账号，并能退出 / 切换账号。
//
// 背景：账号信息此前只藏在「设置 → 云」tab 深处，用户登录进主界面后看不到自己是谁，
// 也没有切换账号入口（只有退出）。这里锁定三件事：
//   1) 主界面挂载账号胶囊，展示当前账号并区分「切换账号 / 退出登录」两个动作；
//   2) 切换账号先把上次身份交给登录门（sessionStorage 临时留存），再清本地登录态；
//   3) 登录门消费该提示，预填用户名并给出「上次登录」引导，登录成功后清除。
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = dirname(dirname(fileURLToPath(import.meta.url)));
const read = (...p) => readFileSync(join(root, ...p), "utf8");

const app = read("src", "App.tsx");
const chip = read("src", "components", "AccountChip.tsx");
const gate = read("src", "components", "SsoGate.tsx");
const swRaw = read("src", "lib", "ssoSwitch.ts");
// 去掉注释行再检查「不含凭据 / 不写 localStorage」——设计注释里会提到这些词作对比说明。
const sw = swRaw.split("\n").filter((line) => !line.trimStart().startsWith("//")).join("\n");
const css = read("public", "styles.css");

const problems = [];
const expect = (condition, message) => { if (!condition) problems.push(message); };

// ── 1. 主界面挂载账号胶囊，且胶囊在登录门内（仅登录后可见） ──
expect(app.includes("<AccountChip />"), "主界面 App.tsx 未挂载 AccountChip 账号入口");
expect(
  app.indexOf("<SsoGate>") < app.indexOf("<AccountChip />") && app.indexOf("<AccountChip />") < app.indexOf("</SsoGate>"),
  "AccountChip 必须放在 SsoGate 内部，确保未登录时不渲染",
);

// ── 2. 胶囊展示当前账号 + 详情，并有两个明确动作 ──
expect(chip.includes('call("sso_get_status")'), "账号胶囊未拉取当前登录态");
expect(chip.includes("status.userName") && chip.includes("status.sub"), "账号胶囊未展示用户名/sub");
expect(chip.includes("status.expiresAt"), "账号胶囊未展示会话有效期");
expect(chip.includes('id="account-switch-button"'), "账号胶囊缺少「切换账号」入口");
expect(chip.includes('id="account-logout-button"'), "账号胶囊缺少「退出登录」入口");
expect(chip.includes('call("sso_logout")'), "退出/切换未调用 sso_logout 清除本地登录态");

// ── 3. 切换账号 vs 退出：前者记住身份，后者直接退出 ──
expect(
  chip.includes("rememberSwitchAccount") && chip.includes("doLogout(true)"),
  "「切换账号」必须先把当前身份交给登录门再退出",
);
expect(
  /doLogout\(false\)/.test(chip),
  "「退出登录」应直接退出（不写切换提示）",
);

// ── 4. 切换提示只存 sessionStorage，不落磁盘、不含凭据 ──
expect(sw.includes("sessionStorage"), "切换账号提示必须使用 sessionStorage，避免长期留存");
expect(!sw.includes("localStorage"), "切换账号提示不得写入 localStorage");
expect(
  /password|token|secret/i.test(sw) === false,
  "切换账号提示不得包含任何凭据字段",
);
expect(sw.includes("removeItem"), "切换提示必须读后即删，避免重复提示");

// ── 5. 登录门消费提示：预填用户名 + 引导，登录后清除 ──
expect(gate.includes("takeSwitchAccount()"), "登录门未读取切换账号提示");
expect(gate.includes("setUsername(hint.userName)"), "登录门未用上次账号预填用户名框");
expect(gate.includes("sso-gate-switch-hint"), "登录门未展示「上次登录 / 换账号」引导");
expect(
  gate.includes("setSwitchHint(null)") && gate.includes('setUsername("")'),
  "登录成功后必须清除切换提示与预填，避免下次正常退出残留旧账号",
);

// ── 6. 与登录门 / 设置页 SSO 操作保持状态同步 ──
expect(chip.includes('listen("sso-state-changed"'), "账号胶囊未监听 sso-state-changed，退出/登录后不会刷新");

// ── 7. 点击别处关闭菜单：铺透明遮罩接收 iframe 区域的点击（document 监听收不到 iframe 内点击） ──
expect(chip.includes("account-chip-backdrop"), "账号菜单未铺点击遮罩，点 iframe 等区域无法折叠");
expect(/account-chip-backdrop[\s\S]*?setOpen\(false\)/.test(chip), "点击遮罩未关闭账号菜单");
expect(css.includes(".account-chip-backdrop"), "缺少账号菜单遮罩样式");

// ── 8. 样式存在且层级正确（高于 iframe/panel，低于登录门） ──
expect(css.includes(".account-chip {") && css.includes(".account-chip-menu"), "缺少账号胶囊样式");
expect(css.includes(".sso-gate-switch-hint"), "缺少登录门切换提示样式");

if (problems.length) {
  for (const p of problems) console.error(`✗ ${p}`);
  process.exit(1);
}
console.log("✓ 主界面账号入口：可见当前账号，可退出与切换账号");
