import { useHarness } from "../store";

// The startup card (shown while the Harness is not running) and the error card
// (shown when startup failed). Both live in the harness surface and overlay the
// iframe when visible.
export function StartupView() {
  const { state, t, startHarness, openLogs } = useHarness();

  const running = state.phase === "running" && state.status?.running === true;
  const failed = state.phase === "error";
  const starting = state.phase === "starting";
  const updatingDsh = state.busyOperation === "dsh-update";

  const busyLabel = state.busyOperation === "dsh-update"
    ? t("common.updating")
    : state.busyOperation === "runtime-install"
      ? t("common.installing")
      : state.busyOperation === "stop"
        ? t("common.stopping")
        : t("common.starting");

  let title: string;
  let message: string;
  if (updatingDsh) {
    title = t("update.dsh.title");
    message = t("phase.dshUpdate.message");
  } else if (starting) {
    title = t("startup.title.starting");
    message = state.status?.port
      ? t("startup.message.starting", { port: state.status.port })
      : t("startup.message.preparing");
    // 启动失败但还在自动重试：留在启动卡片里说明进度，不切致命错误页。
    if (state.startupRetry) {
      message = t("startup.message.retrying", {
        attempt: state.startupRetry.attempt + 1,
        total: state.startupRetry.total,
        error: state.startupRetry.error,
      });
    }
  } else if (running) {
    title = t("startup.title.running");
    message = "";
  } else if (failed) {
    title = t("startup.title.failed");
    message = "";
  } else {
    title = t("startup.title.stopped");
    message = t("startup.message.stopped");
  }

  const startupHidden = running || failed;
  const harnessStatusText = updatingDsh
    ? t("common.updating")
    : running
      ? t("common.running")
      : failed
        ? t("common.failed")
        : starting
          ? t("common.starting")
          : t("common.stopped");

  const runtime = state.runtime;
  // 按 dsh 真实来源显示，避免把系统/自定义 dsh 也标成「内置」。
  const runtimeLabel = runtime?.installing
    ? t("common.installing")
    : !runtime?.available
      ? t("runtime.installPending")
      : runtime.source === "bundled"
        ? t("runtime.bundled")
        : runtime.source === "custom"
          ? t("runtime.customDsh")
          : t("runtime.systemDsh");

  // 运行时切换的 stop→start 期间禁用手动启动，避免并发启动导致通知提前、状态竞争。
  const startDisabled = state.busy || running || state.runtimeSwitching;
  const startText = state.busy
    ? busyLabel
    : state.runtimeSwitching
      ? t("common.starting")
      : running
        ? t("common.started")
        : t("common.start");

  return (
    <>
      <section
        className={`startup-view${startupHidden ? " hidden" : ""}`}
        id="startup-view"
        aria-live="polite"
      >
        <div className="startup-card">
          <div className="brand-mark" aria-hidden="true">H</div>
          <div
            className={`spinner${!starting && !updatingDsh ? " hidden" : ""}`}
            id="startup-spinner"
            aria-hidden="true"
          ></div>
          <h1 id="startup-title">{title}</h1>
          <p id="startup-message">{message}</p>
          <div className="startup-status">
            <div className="status-row">
              <span>{t("startup.runtime")}</span>
              <strong
                className={
                  runtime?.available && !runtime?.installing ? "available" : !runtime?.available && !runtime?.installing ? "missing" : ""
                }
              >
                {runtimeLabel}
              </strong>
            </div>
            <div className="status-row">
              <span>{t("startup.harness")}</span>
              <strong className={running ? "available" : failed ? "missing" : ""}>
                {harnessStatusText}
              </strong>
            </div>
            <div className="status-row">
              <span>{t("startup.port")}</span>
              <strong>{state.status?.port ? String(state.status.port) : "—"}</strong>
            </div>
            <div className="status-row">
              <span>{t("startup.profile")}</span>
              <strong>{state.activeProfile || "web"}</strong>
            </div>
          </div>
          <div className="startup-actions">
            <button
              className="primary-button"
              id="start-button"
              disabled={startDisabled}
              onClick={() => void startHarness()}
            >
              {startText}
            </button>
            <button className="secondary-button" id="startup-logs-button" onClick={openLogs}>
              {t("common.viewLogs")}
            </button>
          </div>
        </div>
      </section>

      <section
        className={`error-view${failed ? "" : " hidden"}`}
        id="error-view"
        aria-live="assertive"
      >
        <div className="startup-card error-card">
          <div className="error-mark" aria-hidden="true">!</div>
          <h1>{t("startup.title.failed")}</h1>
          <p id="error-message">{state.status?.error || t("error.unexpected")}</p>
          <div className="startup-actions">
            <button
              className="primary-button"
              id="retry-button"
              disabled={startDisabled}
              onClick={() => void startHarness()}
            >
              {startText}
            </button>
            <button className="secondary-button" id="error-logs-button" onClick={openLogs}>
              {t("common.viewLogs")}
            </button>
          </div>
        </div>
      </section>
    </>
  );
}
