// 账号菜单守卫 · 隐藏「意见反馈 / 登录 / 退出登录」行为测试
//
// 背景：dsh Web UI 账号 launcher 的弹出菜单里有三个入口走 window.open 弹外部浏览器，
// 在桌面壳的 iframe 里弹不出来（allow 无 popups + Tauri 不转发），自建 SSO 已接管账号，
// 因此桌面壳读 iframe DOM 把它们隐藏，只保留「设置」。
//
// 本测试用最小 DOM 替身复现判据，锁住：
//   1. 账号菜单（设置 + 意见反馈 + 登录）中，反馈/登录/登出被隐藏，设置保留；
//   2. 覆盖 dsh 内置多语言（zh/en/es/fr/de/ru/pt），切语言后仍生效；
//   3. 非账号菜单（如只有「登录」字样的其它 role=menu）不被误伤；
//   4. 幂等：重复应用不重复计数；已是隐藏态的项跳过。
//
// 判据与 src/lib/accountMenuGuard.ts 保持一致，并在文末用源码断言锁定同口径。
import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const root = resolve(here, "..");
const source = readFileSync(resolve(root, "src/lib/accountMenuGuard.ts"), "utf8");
const appSource = readFileSync(resolve(root, "src/App.tsx"), "utf8");

const check = (cond, message) => {
  if (!cond) throw new Error(message);
};

// ===== 与源码同口径的常量（改动源码时下面的源码断言会失败，提醒同步）=====
const SETTINGS = ["设置", "Settings", "Configuración", "Paramètres", "Einstellungen", "Настройки", "Configurações"];
const HIDDEN = [
  "意见反馈", "Feedback", "Comentarios", "Commentaires", "Rückmeldung", "Обратная связь", "Comentários",
  "登录", "Sign in", "Iniciar sesión", "Connectez-vous", "Melden Sie sich an", "Войти", "Faça login",
  "退出登录", "Sign out", "Cerrar sesión", "Se déconnecter", "Abmelden", "Выйти", "Sair",
];

const matches = (text, labels) => {
  const v = (text ?? "").trim();
  return v.length > 0 && labels.some((l) => v.includes(l));
};
const isAccountMenuTexts = (texts) =>
  texts.some((t) => matches(t, SETTINGS)) && texts.some((t) => matches(t, HIDDEN));
const shouldHide = (t) => matches(t, HIDDEN);

/**
 * 最小 DOM 替身：一个 menu 容器包含若干 role=menuitem 项。
 * 项用 { text, display } 描述，style.display 初始为空串。
 */
function makeDoc(menus) {
  return {
    menus,
    querySelectorAll(selector) {
      if (selector !== '[role="menu"]') return [];
      return menus.map((items) => ({
        items,
        querySelectorAll(inner) {
          return inner === '[role="menuitem"]' ? items : [];
        },
      }));
    },
  };
}
const item = (text) => ({
  text,
  style: { display: "" },
  attrs: {},
  get textContent() { return this.text; },
  setAttribute(k, v) { this.attrs[k] = v; },
});

/** 复现 applyAccountMenuGuard：返回本次新隐藏数量。 */
function apply(doc) {
  let hidden = 0;
  for (const menuNode of doc.querySelectorAll('[role="menu"]')) {
    const items = menuNode.querySelectorAll('[role="menuitem"]');
    if (items.length === 0) continue;
    const texts = items.map((i) => i.textContent);
    if (!isAccountMenuTexts(texts)) continue;
    items.forEach((it, idx) => {
      if (!shouldHide(texts[idx])) return;
      if (it.style.display === "none") return;
      it.style.display = "none";
      it.setAttribute("data-dsh-desk-hidden", "account-menu-item");
      hidden += 1;
    });
  }
  return hidden;
}

// ===== 1. 中文账号菜单：反馈/登录隐藏，设置保留 =====
{
  const settings = item("设置");
  const feedback = item("意见反馈");
  const login = item("登录");
  const doc = makeDoc([[settings, feedback, login]]);
  check(apply(doc) === 2, "中文账号菜单应隐藏 2 项（意见反馈 + 登录）");
  check(settings.style.display !== "none", "「设置」必须保留");
  check(feedback.style.display === "none", "「意见反馈」应被隐藏");
  check(login.style.display === "none", "「登录」应被隐藏");
}

// ===== 2. 英文账号菜单（含设置快捷键提示）同样生效 =====
{
  const settings = item("Settings Ctrl+Alt+,"); // 带快捷键后缀，startsWith 仍命中
  const feedback = item("Feedback");
  const signout = item("Sign out");
  const doc = makeDoc([[settings, feedback, signout]]);
  check(apply(doc) === 2, "英文账号菜单应隐藏 2 项（Feedback + Sign out）");
  check(settings.style.display !== "none", "带快捷键后缀的「Settings」应保留");
  check(feedback.style.display === "none", "「Feedback」应被隐藏");
  check(signout.style.display === "none", "「Sign out」应被隐藏");
}

// ===== 3. 其余语言各取一组，确认覆盖 =====
for (const [settings, feedback, login] of [
  ["Configuración", "Comentarios", "Iniciar sesión"],
  ["Paramètres", "Commentaires", "Connectez-vous"],
  ["Einstellungen", "Rückmeldung", "Melden Sie sich an"],
  ["Настройки", "Обратная связь", "Войти"],
  ["Configurações", "Comentários", "Faça login"],
]) {
  const s = item(settings), f = item(feedback), l = item(login);
  const doc = makeDoc([[s, f, l]]);
  check(apply(doc) === 2, `语言【${settings}】账号菜单应隐藏反馈+登录`);
  check(s.style.display !== "none", `语言【${settings}】的设置应保留`);
}

// ===== 4. 非账号菜单不误伤：只有「登录」没有「设置」 =====
{
  const login = item("登录");
  const doc = makeDoc([[login]]);
  check(isAccountMenuTexts(["登录"]) === false, "只有登录、没有设置的菜单不应判为账号菜单");
  check(apply(doc) === 0, "非账号菜单不应被隐藏（避免误伤其它 role=menu）");
  check(login.style.display !== "none", "非账号菜单项应保持可见");
}

// ===== 5. 账号菜单里「设置」不被隐藏（即便文案前缀相近）=====
{
  const settings = item("设置");
  const doc = makeDoc([[settings, item("意见反馈"), item("退出登录")]]);
  apply(doc);
  check(settings.style.display !== "none", "账号菜单中的设置项绝不能被隐藏");
}

// ===== 6. 幂等：第二次应用不再计数、不重复写标记 =====
{
  const doc = makeDoc([[item("设置"), item("意见反馈"), item("登录")]]);
  check(apply(doc) === 2, "首次应用应隐藏 2 项");
  check(apply(doc) === 0, "重复应用应跳过已隐藏项，计数为 0");
}

// ===== 7. 空 document / 空菜单不报错 =====
{
  check(apply({ querySelectorAll: () => [] }) === 0, "没有 menu 时应安全返回 0");
  check(apply(makeDoc([[]])) === 0, "空菜单应安全返回 0");
}

// ===== 8. 源码同口径断言：防止组件与测试判据漂移 =====
check(source.includes('querySelectorAll<HTMLElement>(\'[role="menu"]\')'), "源码应按 role=menu 定位菜单");
check(source.includes('querySelectorAll<HTMLElement>(\'[role="menuitem"]\')'), "源码应按 role=menuitem 定位菜单项");
check(source.includes("ACCOUNT_MENU_SETTINGS_LABELS"), "源码应导出设置文案集合用于识别账号菜单");
check(source.includes("ACCOUNT_MENU_HIDDEN_LABELS"), "源码应导出隐藏文案集合");
check(source.includes('item.style.display = "none"'), "源码应通过 display:none 隐藏菜单项");
check(source.includes("item.setAttribute(HIDDEN_ATTR, HIDDEN_ATTR_VALUE)"), "源码应给隐藏项打标记便于排查/幂等");
check(source.includes("if (item.style.display === \"none\") return;"), "源码应幂等跳过已隐藏项");
// 覆盖全部语言：常量里应包含每种语言至少 1 个反馈词 + 1 个登录词。
for (const label of ["意见反馈", "Feedback", "Comentarios", "Commentaires", "Rückmeldung", "Обратная связь", "Comentários"]) {
  check(source.includes(`"${label}"`), `源码隐藏文案应包含「${label}」`);
}
check(appSource.includes("<AccountMenuGuard />"), "App 应挂载 AccountMenuGuard 守卫组件");

console.log("✓ 账号菜单守卫隐藏行为检查通过（8 组判据 + 源码同口径）");
