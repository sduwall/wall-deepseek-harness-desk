import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { listen } from "@tauri-apps/api/event";
import { useHarness } from "../store";
import { formatLoginError } from "../lib/ssoErrors";
import { takeSwitchAccount, type SsoSwitchHint } from "../lib/ssoSwitch";

interface SsoStatus {
  issuer: string;
  clientId: string;
  loggedIn: boolean;
  sub: string;
  userName: string;
  email: string;
  expiresAt: number;
}

type Phase = "checking" | "gate" | "ready";

/**
 * 启动登录门：云端账号未登录时不放行主界面。
 *
 * 判定交给 Rust 的 sso_bootstrap —— 它会先载入磁盘上加密保存的登录态，
 * 并同步尝试一次静默刷新。因此 access_token 过期但 refresh_token 仍有效时
 * 会被判为已登录，用户无感进入；只有 refresh_token 也失效 / 从未登录过，
 * 才落到登录页要求输入账号口令。
 *
 * 登录采用「客户端内直登」：本地输入用户名口令 → IdP 的 /password_login
 * 换一次性 authorization code → 标准 /token 换令牌，全程不打开系统浏览器。
 */
export function SsoGate({ children }: { children: ReactNode }) {
  const { call, t } = useHarness();
  const [phase, setPhase] = useState<Phase>("checking");
  const [status, setStatus] = useState<SsoStatus | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  // 切换账号时由账号胶囊留下的「上次登录」提示；登录门据此预填用户名并提示换账号。
  const [switchHint, setSwitchHint] = useState<SsoSwitchHint | null>(null);
  // 判定请求的序号：只有最后一次请求的结果才允许改写 phase，
  // 避免并发判定（手动重试 + 状态变更事件）交叉导致界面来回跳。
  const requestSeq = useRef(0);

  const bootstrap = useCallback(async () => {
    const seq = ++requestSeq.current;
    // 已经判定完成时（例如已登录进入主界面），后台重新判定不应把界面拉回
    // 「检查中」——那会造成整屏闪烁。只在首次判定时展示检查态。
    setPhase((prev) => (prev === "checking" ? "checking" : prev));
    setError(null);
    try {
      const s = (await call("sso_bootstrap")) as SsoStatus;
      if (seq !== requestSeq.current) return;
      setStatus(s);
      if (s.loggedIn) {
        setPhase("ready");
      } else {
        // 落到登录门：消费「切换账号」提示（读后即删，仅预填一次）。
        const hint = takeSwitchAccount();
        if (hint) {
          setSwitchHint(hint);
          if (hint.userName) setUsername(hint.userName);
        }
        setPhase("gate");
      }
    } catch (e) {
      if (seq !== requestSeq.current) return;
      // 判定命令自身失败（极少见）：保守落到登录页，并把原因显示出来。
      setStatus(null);
      setError(String(e));
      // 同样消费一次切换账号提示，避免用户看不到该换哪个账号。
      const hint = takeSwitchAccount();
      if (hint) {
        setSwitchHint(hint);
        if (hint.userName) setUsername(hint.userName);
      }
      setPhase("gate");
    }
  }, [call]);

  useEffect(() => {
    void bootstrap();
  }, [bootstrap]);

  // 设置页退出登录（或云端判定登录态失效）后，Rust 会发 sso-state-changed，
  // 这里重新走一遍权威判定，立即弹出登录门。
  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void listen("sso-state-changed", () => {
      if (!disposed) void bootstrap();
    }).then((fn) => {
      if (disposed) fn();
      else unlisten = fn;
    }).catch(() => {});
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [bootstrap]);

  async function login() {
    setBusy(true);
    setError(null);
    try {
      await call("sso_login_with_password", { username, password });
      const s = (await call("sso_get_status")) as SsoStatus;
      setStatus(s);
      if (s.loggedIn) {
        // 登录成功：清掉切换账号提示与用户名，避免下次正常退出后残留旧账号预填。
        setSwitchHint(null);
        setUsername("");
        setPhase("ready");
      } else {
        setError("授权已返回，但本地登录态无效，请重试");
      }
    } catch (e) {
      setError(formatLoginError(String(e)));
    } finally {
      // 口令只在内存中参与本次校验，用完立即清空，不留在组件状态里。
      setPassword("");
      setBusy(false);
    }
  }

  if (phase === "ready") return <>{children}</>;

  return (
    <div className="sso-gate" role="dialog" aria-modal="true" aria-label="统一身份认证登录">
      <section className="sso-gate-card">
        <div className="brand-mark" aria-hidden="true">H</div>
        <h1>需要登录</h1>
        <p className="sso-gate-intro">
          客户端需通过统一身份认证登录后才能使用。请输入平台账号直接登录。
        </p>

        {phase === "checking" ? (
          <div className="sso-gate-status" aria-live="polite">
            <span className="sso-gate-spinner" aria-hidden="true" />
            正在检查登录态…
          </div>
        ) : (
          <>
            {switchHint && switchHint.userName ? (
              <p className="sso-gate-switch-hint" id="sso-gate-switch-hint">
                {t("account.switchHint", { name: switchHint.userName })}
              </p>
            ) : null}
            {status ? (
              <p className="sso-gate-meta">
                {status.issuer} · {status.clientId}
              </p>
            ) : null}
            <form
              className="sso-gate-form"
              onSubmit={(event) => {
                event.preventDefault();
                void login();
              }}
            >
              <label className="sso-gate-field">
                <span>用户名</span>
                <input
                  id="sso-gate-username"
                  name="username"
                  type="text"
                  autoComplete="username"
                  autoFocus
                  value={username}
                  disabled={busy}
                  onChange={(event) => setUsername(event.target.value)}
                />
              </label>
              <label className="sso-gate-field">
                <span>密码</span>
                <input
                  id="sso-gate-password"
                  name="password"
                  type="password"
                  autoComplete="current-password"
                  value={password}
                  disabled={busy}
                  onChange={(event) => setPassword(event.target.value)}
                />
              </label>
              <button
                className="primary-button sso-gate-login"
                id="sso-gate-login-button"
                type="submit"
                disabled={busy || !username.trim() || !password}
              >
                {busy ? "正在登录…" : "登录"}
              </button>
            </form>
            <button
              className="sso-gate-retry"
              id="sso-gate-retry-button"
              disabled={busy}
              onClick={() => void bootstrap()}
            >
              重新检查登录态
            </button>
            {error ? <p className="sso-gate-error" role="alert">{error}</p> : null}
            <p className="sso-gate-hint">
              若已登录过且仍在有效期内，重新检查会自动恢复，无需再次输入密码。
            </p>
          </>
        )}
      </section>
    </div>
  );
}
