import { useState } from "react";
import { useHarness } from "../store";
import { GUEST_LIMITED_FEATURES, GUEST_AVAILABLE_FEATURES, useSession } from "../lib/session";

/**
 * 访客模式下的统一占位块。
 *
 * 用途：工作台面板、设置页云 tab 等「整块功能都依赖管控端」的位置，
 * 用一段说明替代原来的表单/列表——比让每个控件各自弹错误更清楚，
 * 也避免用户在访客态误以为功能坏了。
 *
 * 「登录账号」会退出访客模式（sso_exit_guest_mode），随后 Rust 广播
 * sso-state-changed，登录门自动弹回登录页。
 */
export function GuestNotice({ note }: { note?: string }) {
  const { call } = useHarness();
  const session = useSession();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function goLogin() {
    setBusy(true);
    setError(null);
    try {
      await call("sso_exit_guest_mode");
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="guest-notice" role="status">
      <strong className="guest-notice-title">访客模式下不可用</strong>
      <p className="guest-notice-note">
        {note || "该功能依赖管控端身份与数据，访客模式（无身份）下无法使用。"}
      </p>
      {!session.cloudReachable && session.cloudError ? (
        <p className="guest-notice-note muted">管控端不可达：{session.cloudError}</p>
      ) : null}
      <div className="guest-notice-columns">
        <div>
          <small className="guest-notice-heading">不可用</small>
          <ul className="guest-confirm-list">
            {GUEST_LIMITED_FEATURES.map((item) => (
              <li key={item}>{item}</li>
            ))}
          </ul>
        </div>
        <div>
          <small className="guest-notice-heading">本地仍可用</small>
          <ul className="guest-confirm-list available">
            {GUEST_AVAILABLE_FEATURES.map((item) => (
              <li key={item}>{item}</li>
            ))}
          </ul>
        </div>
      </div>
      <div className="guest-notice-actions">
        <button
          className="primary-button compact-button"
          id="guest-notice-login-button"
          type="button"
          disabled={busy}
          onClick={() => void goLogin()}
        >
          {busy ? "正在切换…" : "登录账号"}
        </button>
      </div>
      {error ? <p className="sso-gate-error" role="alert">{error}</p> : null}
    </div>
  );
}