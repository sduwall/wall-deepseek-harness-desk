// 切换账号的「上次登录账号」提示：仅临时保存在 sessionStorage，不落磁盘、不含任何凭据。
//
// 桌面端走应用内口令直登（/password_login），每次登录都要重新输入账号口令，
// 因此退出后 Rust 的 sso_get_status 会把 userName/sub 清空——登录门无从得知
// 刚才登的是谁。点「切换账号」时把当前账号写到这里，登录门读取后预填用户名
// 并给出「上次登录：XXX」提示，让换账号成为可操作的明确流程。
//
// 用 sessionStorage 而非 localStorage：关闭应用/标签即失效，避免长期留存账号。

const SWITCH_HINT_KEY = "ssoSwitchAccount";

export interface SsoSwitchHint {
  userName: string;
  sub: string;
}

/** 点「切换账号」时记住当前身份，供登录门预填与提示。 */
export function rememberSwitchAccount(userName: string, sub: string): void {
  try {
    sessionStorage.setItem(SWITCH_HINT_KEY, JSON.stringify({ userName, sub } satisfies SsoSwitchHint));
  } catch {
    /* 隐私模式等禁用 sessionStorage 时静默降级：仅失去提示，不影响切换本身 */
  }
}

/** 登录门读取并消费提示（读后即删，避免下次启动重复提示）。 */
export function takeSwitchAccount(): SsoSwitchHint | null {
  try {
    const raw = sessionStorage.getItem(SWITCH_HINT_KEY);
    if (!raw) return null;
    sessionStorage.removeItem(SWITCH_HINT_KEY);
    const parsed = JSON.parse(raw) as Partial<SsoSwitchHint>;
    return {
      userName: typeof parsed.userName === "string" ? parsed.userName : "",
      sub: typeof parsed.sub === "string" ? parsed.sub : "",
    };
  } catch {
    return null;
  }
}
