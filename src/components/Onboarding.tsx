import { useMemo, useState } from "react";
import { useHarness } from "../store";
import { useSession } from "../lib/session";
import { buildFeatureCatalog, type LiveStatus, type StatusTone } from "../lib/features";

/**
 * 「以后不再自动显示」的持久化键。
 *
 * 与 store 里的 onboardingSeen 分开：seen 只表示「这次看过了」，opt-out 表示
 * 「明确要求以后都别再弹」。两者分开后，用户不勾选时下次启动仍会看到动态的欢迎页
 * （功能或状态变了能及时知道），勾选后则彻底安静，靠设置页入口手动打开。
 */
export const ONBOARDING_OPT_OUT_KEY = "onboardingOptOut";

const LIVE_LABELS: Record<string, { zh: string; en: string }> = {
  conversation: { zh: "对话", en: "Chat" },
  runtime: { zh: "运行时", en: "Runtime" },
  profile: { zh: "Profile", en: "Profile" },
  workspace: { zh: "工作台", en: "Workspace" },
  account: { zh: "身份", en: "Identity" },
  update: { zh: "更新", en: "Updates" },
};

/**
 * 欢迎页：功能目录（features.ts）+ 本机实时状态。
 *
 * 旧版是写死的三张卡，版本迭代后既不全也不准。现在：
 * 1. 功能清单来自功能目录，增删功能只需改一处；
 * 2. 每条能带状态的功能都挂一个实时徽标（运行时版本、对话端口、profile、工作台、
 *    账号/访客、更新可用性…），打开就能确认这台机器现在到底能不能用；
 * 3. 底部提供「以后启动不再自动显示」的选择项，勾选后写入 localStorage，
 *    之后不再自动弹出，仍可从 设置 → 通用 → 重新观看新手引导 手动打开。
 */
export function Onboarding() {
  const { state, t, closeOnboarding } = useHarness();
  const session = useSession();
  const [optOut, setOptOut] = useState(
    () => localStorage.getItem(ONBOARDING_OPT_OUT_KEY) === "true",
  );

  const en = state.lang === "en";
  const catalog = useMemo(() => buildFeatureCatalog(en ? "en" : "zh"), [en]);

  const statuses = useMemo<Record<string, LiveStatus>>(() => {
    const runtime = state.runtime;
    const source =
      runtime?.source === "bundled"
        ? en ? "bundled" : "内置托管"
        : runtime?.source === "custom"
          ? "DSH_BIN"
          : runtime?.source === "system"
            ? en ? "system PATH" : "系统 PATH"
            : "";
    const runtimeText = runtime?.installing
      ? en ? "installing…" : "安装中…"
      : runtime?.available
        ? `v${runtime.version || "?"}${source ? ` · ${source}` : ""}`
        : en ? "not installed" : "未安装";

    // 「运行中」只在 Web 服务真的可用时才说：冷启动期间进程虽已拉起但还连不上端口，
    // 报「运行中」会让用户以为可以用了。
    const conversation: LiveStatus = state.status?.running && state.status.ready !== false
      ? {
          tone: "ok",
          text: `${en ? "running" : "运行中"}${state.status.port ? ` · :${state.status.port}` : ""}`,
        }
      : state.status?.running || state.phase === "starting"
        ? { tone: "warn", text: en ? "starting…" : "启动中…" }
        : { tone: "idle", text: en ? "stopped" : "已停止" };

    const activeWorkspace = state.workspaces.find(
      (item) => item.workspaceCode === state.activeWorkspace,
    );
    const workspaceName = state.activeWorkspace
      ? (en
          ? activeWorkspace?.titleEn || activeWorkspace?.titleZh
          : activeWorkspace?.titleZh || activeWorkspace?.titleEn) || state.activeWorkspace
      : "";

    const account: LiveStatus = !session.ready
      ? { tone: "idle", text: en ? "checking…" : "检测中…" }
      : session.mode === "guest"
        ? { tone: "warn", text: en ? "guest (limited)" : "访客（功能受限）" }
        : { tone: "ok", text: en ? "signed in" : "已登录账号" };

    const update: LiveStatus = state.appUpdate?.available
      ? {
          tone: "warn",
          text: `${en ? "app" : "客户端"} → v${state.appUpdate.latest_version || "?"}`,
        }
      : state.dshUpdate?.available
        ? {
            tone: "warn",
            text: `dsh → v${state.dshUpdate.latest_version || "?"}`,
          }
        : state.appUpdate?.current_version
          ? { tone: "ok", text: en ? "up to date" : "已是最新" }
          : { tone: "idle", text: en ? "not checked" : "未检查" };

    return {
      conversation,
      runtime: { tone: runtime?.available ? "ok" : "warn", text: runtimeText },
      profile: {
        tone: "ok",
        text: `${state.activeProfile || "web"}${state.profiles.length > 1 ? ` · ${state.profiles.length} ${en ? "total" : "个"}` : ""}`,
      },
      workspace: workspaceName
        ? { tone: "ok", text: workspaceName }
        : { tone: "idle", text: en ? "plain profile" : "普通 Profile 模式" },
      account,
      update,
      safeMode: state.safeMode
        ? { tone: "warn", text: en ? "on" : "已开启" }
        : { tone: "idle", text: en ? "off" : "关闭" },
      memory: state.memorySaver
        ? { tone: "ok", text: en ? "on" : "开启" }
        : { tone: "idle", text: en ? "off" : "关闭" },
      notification: state.notifyEnabled
        ? { tone: "ok", text: en ? "on" : "开启" }
        : { tone: "idle", text: en ? "off" : "关闭" },
    };
  }, [en, session.mode, session.ready, state]);

  if (!state.onboardingOpen) return null;

  const toneClass = (tone: StatusTone) =>
    tone === "ok" ? "is-ok" : tone === "warn" ? "is-warn" : "is-idle";

  function dismiss(): void {
    if (optOut) {
      localStorage.setItem(ONBOARDING_OPT_OUT_KEY, "true");
    } else {
      // 取消勾选后再关闭：把选择撤回，下次启动仍然展示（状态可能已经变了）。
      localStorage.removeItem(ONBOARDING_OPT_OUT_KEY);
    }
    closeOnboarding();
  }

  const version = state.appUpdate?.current_version;
  const featureCount = catalog.reduce((sum, group) => sum + group.items.length, 0);

  return (
    <section
      className="onboarding-overlay"
      id="onboarding-overlay"
      role="dialog"
      aria-modal="true"
      aria-label={t("onboarding.title")}
    >
      <div className="onboarding-card">
        <div className="onboarding-head">
          <div className="brand-mark" aria-hidden="true">H</div>
          <div className="onboarding-head-copy">
            <h1>{t("onboarding.title")}</h1>
            <p className="onboarding-intro">
              {en
                ? `Version ${version || "—"} · ${featureCount} features below are generated from the current build, with live status for this machine.`
                : `版本 ${version || "—"} · 下面 ${featureCount} 项功能按当前版本生成，状态取自这台机器的实时信息。`}
            </p>
          </div>
        </div>

        <div className="onboarding-live" id="onboarding-live">
          {Object.entries(LIVE_LABELS).map(([id, label]) => {
            const live = statuses[id];
            if (!live) return null;
            return (
              <div className="onboarding-live-item" key={id}>
                <small>{en ? label.en : label.zh}</small>
                <span className={`onboarding-pill ${toneClass(live.tone)}`}>{live.text}</span>
              </div>
            );
          })}
        </div>

        <div className="onboarding-groups">
          {catalog.map((group) => (
            <section className="onboarding-group" key={group.id} data-group={group.id}>
              <h2 className="onboarding-group-title">{group.title}</h2>
              <ul className="onboarding-items">
                {group.items.map((item) => {
                  const live = item.statusId ? statuses[item.statusId] : undefined;
                  return (
                    <li className="onboarding-item" key={item.name}>
                      <div className="onboarding-item-head">
                        <span className="onboarding-item-name">{item.name}</span>
                        {live ? (
                          <span className={`onboarding-pill ${toneClass(live.tone)}`}>{live.text}</span>
                        ) : null}
                      </div>
                      <p className="onboarding-item-desc">{item.desc}</p>
                    </li>
                  );
                })}
              </ul>
            </section>
          ))}
        </div>

        <div className="onboarding-footer">
          <label className="onboarding-optout">
            <input
              type="checkbox"
              id="onboarding-optout-checkbox"
              checked={optOut}
              onChange={(event) => setOptOut(event.target.checked)}
            />
            <span>{en ? "Don't show this on startup" : "以后启动不再自动显示"}</span>
          </label>
          <button className="primary-button" id="onboarding-start-button" onClick={dismiss}>
            {optOut
              ? en ? "Got it" : "知道了，不再显示"
              : t("onboarding.start")}
          </button>
        </div>
        <p className="onboarding-hint">
          {en
            ? "Reopen anytime from Settings → General → Replay onboarding."
            : "随时可在 设置 → 通用 → 重新观看新手引导 再次打开。"}
        </p>
      </div>
    </section>
  );
}