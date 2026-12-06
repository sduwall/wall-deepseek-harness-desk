import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { listen } from "@tauri-apps/api/event";
import { useHarness } from "../store";
import { formatLoginError } from "../lib/ssoErrors";
import { takeSwitchAccount, type SsoSwitchHint } from "../lib/ssoSwitch";
import {
  GUEST_AVAILABLE_FEATURES,
  GUEST_LIMITED_FEATURES,
  setSessionState,
  type SessionMode,
} from "../lib/session";

interface SsoStatus {
  issuer: string;
  clientId: string;
  loggedIn: boolean;
  sub: string;
  userName: string;
  email: string;
  expiresAt: number;
  /** "account" | "guest"：由 Rust 判定，前端只读。 */
  mode: SessionMode;
  /** 最近一次管控端探测是否可达。 */
  controlPlaneReachable: boolean;
  /** 探测失败原因，可达时为空串。 */
  controlPlaneError: string;
}

type Phase = "checking" | "gate" | "ready";

/**
 * 启动登录门：云端账号未登录时不放行主界面。
 *
 * 判定交给 Rust 的 sso_bootstrap —— 它会先载入磁盘上加密保存的登录态，
 * 同步尝试一次静默刷新，并并发探测管控端是否可达。因此 access_token 过期但
 * refresh_token 仍有效时会被判为已登录，用户无感进入；只有 refresh_token 也失效 /
 * 从未登录过，才落到登录页要求输入账号口令。
 *
 * 登录采用「客户端内直登」：本地输入用户名口令 → IdP 的 /password_login
 * 换一次性 authorization code → 标准 /token 换令牌，全程不打开系统浏览器。
 *
 * **访客模式**（两种入口，都必须用户确认）：
 * 1. 管控端不可达（OIDC 发现文档探测失败）→ 登录页变成「无法连接管控端」，
 *    主按钮改为「以访客身份继续」；
 * 2. 管控端可达但用户就是想先看看 → 登录表单下方的次级入口「以访客身份进入」。
 *
 * 访客模式下本地 dsh 对话照常可用，仅管控端相关功能（工作台、上报、反馈、
 * 市场、配置同步）被后端与各入口拦截；进入后账号胶囊会常驻显示「访客」身份。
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
  // 访客确认弹窗：访客模式会关掉工作台/上报等能力，属于降级，必须显式确认。
  const [confirmGuest, setConfirmGuest] = useState(false);
  const [guestBusy, setGuestBusy] = useState(false);
  const [guestError, setGuestError] = useState<string | null>(null);
  // 判定请求的序号：只有最后一次请求的结果才允许改写 phase，
  // 避免并发判定（手动重试 + 状态变更事件）交叉导致界面来回跳。
  const requestSeq = useRef(0);

  /** 把 Rust 的会话态同步给全局镜像，供登录门之外的组件做功能门控。 */
  const publishSession = useCallback((s: SsoStatus) => {
    setSessionState({
      mode: s.mode === "guest" ? "guest" : "account",
      ready: true,
      cloudReachable: s.controlPlaneReachable,
      cloudError: s.controlPlaneError || "",
    });
  }, []);

  const bootstrap = useCallback(async () => {
    const seq = ++requestSeq.current;
    // 首次判定时 phase 仍是初始的 "checking"；之后的重新判定（重试 / 状态事件）
    // 保持当前界面不动，避免整屏回退到加载态造成闪烁。
    setError(null);
    try {
      const s = (await call("sso_bootstrap")) as SsoStatus;
      if (seq !== requestSeq.current) return;
      setStatus(s);
      publishSession(s);
      if (s.loggedIn || s.mode === "guest") {
        // 已登录 / 已选择访客：放行主界面。访客态的功能限制由各入口与后端拦截，
        // 不在这里二次判断，避免登录门与业务组件两套口径。
        setConfirmGuest(false);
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
      setSessionState({ ready: true, mode: "account" });
      // 同样消费一次切换账号提示，避免用户看不到该换哪个账号。
      const hint = takeSwitchAccount();
      if (hint) {
        setSwitchHint(hint);
        if (hint.userName) setUsername(hint.userName);
      }
      setPhase("gate");
    }
  }, [call, publishSession]);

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
        publishSession(s);
        setConfirmGuest(false);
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

  /**
   * 确认后进入访客模式。
   *
   * Rust 侧要求 `confirmed = true` 才生效（防止任何「自动降级」绕过用户确认），
   * 因此按钮点击 → 此函数 → 带确认标记调用，是本功能唯一的进入通道。
   */
  async function enterGuest() {
    setGuestBusy(true);
    setGuestError(null);
    try {
      const s = (await call("sso_enter_guest_mode", { confirmed: true })) as SsoStatus;
      setStatus(s);
      publishSession(s);
      setConfirmGuest(false);
      setPhase("ready");
    } catch (e) {
      setGuestError(String(e));
    } finally {
      setGuestBusy(false);
    }
  }

  if (phase === "ready") return <>{children}</>;

  const unreachable = status ? !status.controlPlaneReachable : false;
  const probeError = status?.controlPlaneError || "";

  return (
    <div className="sso-gate" role="dialog" aria-modal="true" aria-label="统一身份认证登录">
      <section className="sso-gate-card">
        <div className="brand-mark" aria-hidden="true">H</div>
        <h1>{unreachable ? "无法连接管控端" : "需要登录"}</h1>
        <p className="sso-gate-intro">
          {unreachable
            ? "管控端暂时连不上，账号登录不可用。你可以先以访客身份使用本地对话，工作台、上报等管控端功能登录后恢复。"
            : "客户端需通过统一身份认证登录后才能使用。请输入平台账号直接登录。"}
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

            {unreachable ? (
              // 管控端不可达：把探测原因原样摊开（地址写错、服务没起、网络不通都靠它定位），
              // 主按钮直接导向访客确认，而不是让人对着登不上的表单反复输密码。
              <>
                <div className="sso-gate-offline" role="status">
                  <strong>管控端不可达</strong>
                  {probeError ? (
                    <small className="sso-gate-offline-detail">{probeError}</small>
                  ) : null}
                </div>
                <button
                  className="primary-button sso-gate-login"
                  id="sso-gate-guest-fallback-button"
                  type="button"
                  disabled={busy || guestBusy}
                  onClick={() => {
                    setGuestError(null);
                    setConfirmGuest(true);
                  }}
                >
                  以访客身份继续
                </button>
              </>
            ) : (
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
            )}

            <button
              className="sso-gate-retry"
              id="sso-gate-retry-button"
              disabled={busy || guestBusy}
              onClick={() => void bootstrap()}
            >
              重新检查登录态
            </button>

            {!unreachable ? (
              // 管控端正常时的次级入口：用户可主动选择访客，同样要过确认弹窗。
              <button
                className="sso-gate-guest-link"
                id="sso-gate-guest-link"
                type="button"
                disabled={busy || guestBusy}
                onClick={() => {
                  setGuestError(null);
                  setConfirmGuest(true);
                }}
              >
                以访客身份进入（功能受限）
              </button>
            ) : null}

            {error ? <p className="sso-gate-error" role="alert">{error}</p> : null}
            <p className="sso-gate-hint">
              若已登录过且仍在有效期内，重新检查会自动恢复，无需再次输入密码。
            </p>
          </>
        )}
      </section>

      {confirmGuest ? (
        // 确认弹窗：进访客是「功能降级」+「无身份」，必须把代价写清楚再让用户点确认。
        <div
          className="guest-confirm-backdrop"
          onClick={() => {
            if (!guestBusy) setConfirmGuest(false);
          }}
        >
          <section
            className="guest-confirm-card"
            role="alertdialog"
            aria-modal="true"
            aria-labelledby="guest-confirm-title"
            onClick={(event) => event.stopPropagation()}
          >
            <h2 id="guest-confirm-title">以访客身份进入？</h2>
            <p className="guest-confirm-intro">
              访客模式不携带任何身份，本地对话可以正常使用，但以下依赖管控端的功能将不可用：
            </p>
            <ul className="guest-confirm-list">
              {GUEST_LIMITED_FEATURES.map((item) => (
                <li key={item}>{item}</li>
              ))}
            </ul>
            <p className="guest-confirm-intro">本地仍可正常使用：</p>
            <ul className="guest-confirm-list available">
              {GUEST_AVAILABLE_FEATURES.map((item) => (
                <li key={item}>{item}</li>
              ))}
            </ul>
            <p className="guest-confirm-note">
              随时可以在右上角账号入口切换回账号登录，登录后管控端功能自动恢复。
            </p>
            {guestError ? <p className="sso-gate-error" role="alert">{guestError}</p> : null}
            <div className="guest-confirm-actions">
              <button
                className="toolbar-button"
                id="guest-confirm-cancel"
                type="button"
                disabled={guestBusy}
                onClick={() => setConfirmGuest(false)}
              >
                取消
              </button>
              <button
                className="primary-button"
                id="guest-confirm-ok"
                type="button"
                disabled={guestBusy}
                onClick={() => void enterGuest()}
              >
                {guestBusy ? "正在进入…" : "确认以访客身份进入"}
              </button>
            </div>
          </section>
        </div>
      ) : null}
    </div>
  );
}