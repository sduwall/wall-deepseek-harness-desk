import { useCallback, useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { useHarness } from "../store";
import { rememberSwitchAccount } from "../lib/ssoSwitch";

/** 统一身份认证登录态，字段与 Rust sso_get_status 一致（camelCase）。 */
interface SsoStatus {
  issuer: string;
  clientId: string;
  loggedIn: boolean;
  sub: string;
  userName: string;
  email: string;
  expiresAt: number;
}

/**
 * 主界面常驻账号入口：右上角显示当前登录账号，点开可见账号详情、切换账号、退出登录。
 *
 * 之所以放在主界面而不是只留在「设置 → 云」tab：用户登录后需要随时确认当前身份、
 * 一键切换或退出，藏在深层设置里等于不可用。
 *
 * 状态自己管理（不进全局 store）：避免给 store 增加登录态字段与刷新副作用，
 * 也保持 store.call 引用稳定（SsoGate 依赖它）。通过 sso-state-changed 事件与
 * 登录门、设置页的 SSO 操作保持同步。
 */
export function AccountChip() {
  const { call, t, openFeedback, openCompatFixes } = useHarness();
  const [status, setStatus] = useState<SsoStatus | null>(null);
  const [open, setOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const refresh = useCallback(async () => {
    try {
      const s = (await call("sso_get_status")) as SsoStatus;
      setStatus(s);
    } catch {
      setStatus(null);
    }
  }, [call]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  // 登录 / 退出 / 保存配置等任何 SSO 状态变更都会广播，这里同步刷新展示。
  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void listen("sso-state-changed", () => {
      if (!disposed) void refresh();
    }).then((fn) => {
      if (disposed) fn();
      else unlisten = fn;
    }).catch(() => {});
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [refresh]);

  async function doLogout(switchAccount: boolean) {
    setBusy(true);
    setError(null);
    try {
      if (switchAccount) {
        // 切换账号：先把当前身份交给登录门，再清本地登录态。
        // sso_logout 会广播 sso-state-changed → 登录门弹回并预填上次账号。
        rememberSwitchAccount(status?.userName || "", status?.sub || "");
      }
      await call("sso_logout");
      setOpen(false);
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  // 未登录时不展示（登录门会接管界面，不会走到这里）。
  if (!status?.loggedIn) return null;

  const displayName = status.userName || status.sub;
  const shortSub = status.sub ? `${status.sub.slice(0, 8)}…` : "";

  return (
    <>
      {/* 菜单展开时铺一层透明遮罩：主界面是 iframe，document 点击监听收不到
          iframe 内的点击，靠这层盖在 iframe 之上接收「点击别处」关闭菜单。 */}
      {open ? <div className="account-chip-backdrop" onClick={() => setOpen(false)} /> : null}
      <div className="account-chip" data-account-chip>
      <button
        type="button"
        className="account-chip-trigger"
        id="account-chip-trigger"
        aria-haspopup="menu"
        aria-expanded={open}
        title={displayName}
        onClick={() => setOpen((v) => !v)}
      >
        <span className="account-chip-avatar" aria-hidden="true">
          {displayName.slice(0, 1).toUpperCase()}
        </span>
        <span className="account-chip-name">{displayName}</span>
        <span className="account-chip-caret" aria-hidden="true">▾</span>
      </button>

      {open ? (
        <div className="account-chip-menu" role="menu" id="account-chip-menu">
          <div className="account-chip-info">
            <strong className="account-chip-info-name">{displayName}</strong>
            {status.email ? <small className="account-chip-info-email">{status.email}</small> : null}
            {shortSub ? <small className="account-chip-info-sub" title={status.sub}>{shortSub}</small> : null}
            <small className="account-chip-info-expiry">
              {t("account.sessionValidUntil")} {new Date(status.expiresAt).toLocaleString()}
            </small>
          </div>
          <button
            type="button"
            className="account-chip-action"
            id="account-feedback-button"
            onClick={() => { setOpen(false); openFeedback(); }}
          >
            {t("feedback.title")}
          </button>
          <button
            type="button"
            className="account-chip-action"
            id="account-compat-fix-button"
            onClick={() => { setOpen(false); openCompatFixes(); }}
          >
            {t("compatFixMine.title")}
          </button>
          <button
            type="button"
            className="account-chip-action"
            id="account-switch-button"
            disabled={busy}
            onClick={() => void doLogout(true)}
          >
            {t("account.switchAccount")}
          </button>
          <button
            type="button"
            className="account-chip-action danger"
            id="account-logout-button"
            disabled={busy}
            onClick={() => void doLogout(false)}
          >
            {t("account.logout")}
          </button>
          {error ? <p className="account-chip-error" role="alert">{error}</p> : null}
        </div>
      ) : null}
      </div>
    </>
  );
}
