/**
 * 隐藏 dsh Web UI 账号菜单里「意见反馈 / 登录 / 退出登录」三项，只保留「设置」。
 *
 * 背景：这三个入口由 dsh 前端插件 `dsh-client-ui-settings-account` 渲染在左侧账号
 * launcher 的弹出菜单里（portal 到 iframe body），不走桌面壳的 React 树，也没有配置
 * 开关可单独关掉。它们点击后要在 iframe 里 `window.open` 弹外部浏览器（DeepSeek 官方
 * 授权页 / 飞书问卷），而桌面壳给 iframe 的 `allow` 没有 `popups`、Tauri 侧也不转发
 * iframe 的弹窗，于是表现为「点了没反应」。自建 SSO 登录门已接管账号体系，这几个
 * 入口在本客户端里没有意义，故直接隐藏，避免误点。
 *
 * 判据（不依赖 CSS module 的 hash class，只依赖语义 role + 文案）：
 *   账号 launcher 的菜单同时含「设置」+「意见反馈」+「登录/退出登录」。普通右键菜单、
 *   模型菜单等不会同时命中这三类文案，因此可精确锁定，不误伤。
 *   文案覆盖 dsh 内置的全部语言（zh/en/es/fr/de/ru/pt），避免界面切语言后守卫失效。
 *
 * 幂等：已隐藏（display:none）的项跳过；iframe 重载 / dsh 重渲染产生新节点时由组件侧
 * 的 MutationObserver 再次调用本函数。
 */

/** 「设置」文案——用于确认这是账号 launcher 菜单，而不是别的 role=menu。 */
export const ACCOUNT_MENU_SETTINGS_LABELS = [
  "设置",
  "Settings",
  "Configuración",
  "Paramètres",
  "Einstellungen",
  "Настройки",
  "Configurações",
] as const;

/** 需要从账号菜单里隐藏的文案：意见反馈 / 登录 / 退出登录（dsh 全语言）。 */
export const ACCOUNT_MENU_HIDDEN_LABELS = [
  // 意见反馈
  "意见反馈", "Feedback", "Comentarios", "Commentaires",
  "Rückmeldung", "Обратная связь", "Comentários",
  // 登录
  "登录", "Sign in", "Iniciar sesión", "Connectez-vous",
  "Melden Sie sich an", "Войти", "Faça login",
  // 退出登录
  "退出登录", "Sign out", "Cerrar sesión", "Se déconnecter",
  "Abmelden", "Выйти", "Sair",
] as const;

/** 菜单项被本守卫隐藏时打上的标记，便于排查与幂等判断。 */
export const HIDDEN_ATTR = "data-dsh-desk-hidden";
export const HIDDEN_ATTR_VALUE = "account-menu-item";

/**
 * 菜单项文案是否命中给定标签集合。
 *
 * 菜单项的 textContent 可能含图标 SVG 的文本节点或快捷键提示（如「设置 Ctrl+Alt+,」），
 * 因此用 includes 子串匹配而非严格相等，避免图标/前缀内容导致漏判。本场景里子串匹配
 * 不会有害：账号菜单内的反馈/登录项本就该隐藏；非账号菜单因不含「设置」仍不会被识别。
 * 比较前去除首尾空白。
 */
function matchesLabel(text: string, labels: readonly string[]): boolean {
  const value = text.trim();
  if (value.length === 0) return false;
  return labels.some((label) => value.includes(label));
}

/**
 * 一组菜单项文案是否构成「账号 launcher 菜单」。
 *
 * 需同时出现「设置」与至少一个待隐藏项，避免把只含单个「登录」字样的其它菜单误判。
 */
export function isAccountMenuTexts(texts: readonly string[]): boolean {
  const hasSettings = texts.some((text) => matchesLabel(text, ACCOUNT_MENU_SETTINGS_LABELS));
  const hasHidden = texts.some((text) => matchesLabel(text, ACCOUNT_MENU_HIDDEN_LABELS));
  return hasSettings && hasHidden;
}

/** 单个菜单项是否应被隐藏（意见反馈 / 登录 / 退出登录）。 */
export function shouldHideMenuItem(text: string): boolean {
  return matchesLabel(text, ACCOUNT_MENU_HIDDEN_LABELS);
}

/**
 * 把隐藏规则应用到给定 document（幂等）。
 *
 * @returns 本次新隐藏的菜单项数量（已是隐藏态的不计入）。
 */
export function applyAccountMenuGuard(doc: Document | null | undefined): number {
  if (!doc) return 0;
  let hidden = 0;
  try {
    const menus = Array.from(doc.querySelectorAll<HTMLElement>('[role="menu"]'));
    for (const menu of menus) {
      const items = Array.from(menu.querySelectorAll<HTMLElement>('[role="menuitem"]'));
      if (items.length === 0) continue;
      const texts = items.map((item) => item.textContent ?? "");
      if (!isAccountMenuTexts(texts)) continue;
      items.forEach((item, index) => {
        if (!shouldHideMenuItem(texts[index])) return;
        if (item.style.display === "none") return;
        item.style.display = "none";
        item.setAttribute(HIDDEN_ATTR, HIDDEN_ATTR_VALUE);
        hidden += 1;
      });
    }
  } catch {
    // iframe 尚未就绪 / 跨域读不到 DOM：本轮跳过，下一轮观察再试。
  }
  return hidden;
}
