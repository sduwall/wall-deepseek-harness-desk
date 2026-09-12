import { useEffect, useRef } from "react";
import { useHarness } from "../store";

// The process-output log panel. Rows are rendered from `state.logs`; new lines
// arrive via the `harness-output` event (appended in the store), so React just
// mirrors the capped list. The list auto-scrolls to the newest entry.
export function LogsPanel() {
  const { state, t, clearLogs, closePanels } = useHarness();
  const listRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const list = listRef.current;
    if (list) list.scrollTop = list.scrollHeight;
  }, [state.logs]);

  if (!state.logsOpen) return null;

  return (
    <section className="panel" id="logs-panel" aria-label={t("logs.title")}>
      <div className="panel-heading">
        <div>
          <span className="panel-kicker">PROCESS OUTPUT</span>
          <h2>{t("logs.title")}</h2>
        </div>
        <div className="panel-actions">
          <button className="toolbar-button" id="clear-logs-button" onClick={() => void clearLogs()}>
            {t("logs.clear")}
          </button>
          <button
            className="icon-button"
            id="close-logs-button"
            title={t("logs.closeTitle")}
            onClick={closePanels}
          >
            ×
          </button>
        </div>
      </div>
      <div className="log-list" id="log-list" ref={listRef}>
        {state.logs.length === 0 ? (
          <div className="log-empty">{t("logs.empty")}</div>
        ) : (
          state.logs.map((log, index) => (
            <div className="log-row" key={index}>
              <span className={`log-stream ${log.stream || "desk"}`}>{log.stream || "desk"}</span>
              <span className="log-message">{log.message || ""}</span>
            </div>
          ))
        )}
      </div>
    </section>
  );
}
