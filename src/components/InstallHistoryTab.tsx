import { useEffect, useMemo, useRef, useState } from "react";
import { useHarness } from "../store";
import type { InstallHistoryEntry } from "../types";

/**
 * 插件中心「安装记录」tab：本机安装/卸载流水。
 *
 * 与「已安装」tab 的区别：那里是**当前状态**（还在不在、什么版本），
 * 这里是**历史事件**（什么时候、装了什么版本、从哪个仓库取包、花了多久、有没有上报成功）。
 *
 * 数据来自 Rust 侧 `install_history.json`：上报成功与否都会记一条，
 * 所以管控端连不上 / 没登录时，用户依然能回看自己在这台机器上装过什么。
 *
 * 版式：对齐成一列一列的表格，而不是一条条卡片——同一列（尤其耗时、仓库）
 * 上下竖直对齐才能一眼比较「这次比上次慢多少」，卡片式每行宽度随内容浮动，读起来散。
 */

function fmtDuration(ms: number | null | undefined, t: (k: string) => string): string {
  if (ms == null) return "—";
  if (ms < 1000) return `${ms} ms`;
  const seconds = ms / 1000;
  if (seconds < 60) return `${seconds.toFixed(1)} ${t("history.unitSecond")}`;
  const minutes = Math.floor(seconds / 60);
  const rest = Math.round(seconds - minutes * 60);
  return `${minutes} ${t("history.unitMinute")} ${String(rest).padStart(2, "0")} ${t("history.unitSecond")}`;
}

type KindFilter = "ALL" | "PLUGIN" | "SKILL";
type ActionFilter = "ALL" | "install" | "uninstall";

export function InstallHistoryTab() {
  const { t, listInstallHistory, clearInstallHistory, notifyUser } = useHarness();

  const [items, setItems] = useState<InstallHistoryEntry[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [kind, setKind] = useState<KindFilter>("ALL");
  const [action, setAction] = useState<ActionFilter>("ALL");
  const [confirmingClear, setConfirmingClear] = useState(false);
  const [clearing, setClearing] = useState(false);
  // 首次进入时挂载即加载；卸载后避免对已卸载组件 setState。
  const aliveRef = useRef(true);

  useEffect(() => {
    aliveRef.current = true;
    void load();
    return () => {
      aliveRef.current = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  async function load(): Promise<void> {
    setLoading(true);
    setError(null);
    try {
      const rows = await listInstallHistory(500);
      if (aliveRef.current) setItems(rows);
    } catch (e) {
      if (aliveRef.current) {
        setItems([]);
        setError(e instanceof Error ? e.message : String(e));
      }
    } finally {
      if (aliveRef.current) setLoading(false);
    }
  }

  async function handleClear(): Promise<void> {
    setClearing(true);
    try {
      const removed = await clearInstallHistory();
      setItems([]);
      setConfirmingClear(false);
      notifyUser(t("history.clearedTitle"), t("history.cleared", { count: removed }));
    } catch (e) {
      notifyUser(t("history.clearFailTitle"), e instanceof Error ? e.message : String(e));
    } finally {
      setClearing(false);
    }
  }

  const visible = useMemo(
    () =>
      items.filter((row) => {
        if (kind !== "ALL" && row.capKind !== kind) return false;
        if (action === "install" && row.action === 0) return false;
        if (action === "uninstall" && row.action !== 0) return false;
        return true;
      }),
    [items, kind, action],
  );

  function syncLabel(row: InstallHistoryEntry): { text: string; tone: string } {
    if (row.sync === "synced") return { text: t("history.syncSynced"), tone: "ok" };
    if (row.sync === "pending") return { text: t("history.syncPending"), tone: "warn" };
    return { text: t("history.syncFailed"), tone: "danger" };
  }

  return (
    <div className="history-panel">
      <p className="history-intro">{t("history.intro")}</p>

      {/* 筛选与操作同一行：左侧筛选、右侧计数与按钮，避免两行通栏控件把列表往下推。 */}
      <div className="history-toolbar">
        <div className="cap-seg" role="group" aria-label={t("history.kindLabel")}>
          <button className={`cap-seg-btn${kind === "ALL" ? " active" : ""}`} onClick={() => setKind("ALL")}>
            {t("history.kindAll")}
          </button>
          <button className={`cap-seg-btn${kind === "PLUGIN" ? " active" : ""}`} onClick={() => setKind("PLUGIN")}>
            {t("history.kindPlugin")}
          </button>
          <button className={`cap-seg-btn${kind === "SKILL" ? " active" : ""}`} onClick={() => setKind("SKILL")}>
            {t("history.kindSkill")}
          </button>
        </div>

        <div className="cap-seg" role="group" aria-label={t("history.actionLabel")}>
          <button className={`cap-seg-btn${action === "ALL" ? " active" : ""}`} onClick={() => setAction("ALL")}>
            {t("history.actionAll")}
          </button>
          <button
            className={`cap-seg-btn${action === "install" ? " active" : ""}`}
            onClick={() => setAction("install")}
          >
            {t("history.actionInstall")}
          </button>
          <button
            className={`cap-seg-btn${action === "uninstall" ? " active" : ""}`}
            onClick={() => setAction("uninstall")}
          >
            {t("history.actionUninstall")}
          </button>
        </div>

        <span className="history-count">{t("history.countLabel", { shown: visible.length, total: items.length })}</span>

        <div className="history-toolbar-actions">
          <button className="toolbar-button compact-button" disabled={loading} onClick={() => void load()}>
            {loading ? t("history.loading") : t("history.refresh")}
          </button>
          {confirmingClear ? (
            <>
              <span className="history-confirm-text">{t("history.clearConfirm")}</span>
              <button className="danger-button compact-button" disabled={clearing} onClick={() => void handleClear()}>
                {t("history.clear")}
              </button>
              <button
                className="toolbar-button compact-button"
                disabled={clearing}
                onClick={() => setConfirmingClear(false)}
              >
                {t("plugins.cancel")}
              </button>
            </>
          ) : (
            <button
              className="toolbar-button compact-button"
              disabled={loading || items.length === 0}
              onClick={() => setConfirmingClear(true)}
            >
              {t("history.clear")}
            </button>
          )}
        </div>
      </div>

      {error ? <p className="history-state danger">{t("history.loadFail", { msg: error })}</p> : null}

      {!error && visible.length === 0 ? (
        <p className="history-state">{items.length === 0 ? t("history.empty") : t("history.emptyFiltered")}</p>
      ) : null}

      {visible.length > 0 ? (
        <div className="history-table-scroll">
          <div className="history-table" role="table" aria-label={t("history.intro")}>
            <div className="history-tr history-th" role="row">
              <span role="columnheader">{t("history.colTime")}</span>
              <span role="columnheader">{t("history.colAction")}</span>
              <span role="columnheader">{t("history.colCap")}</span>
              <span role="columnheader">{t("history.colVersion")}</span>
              <span role="columnheader">{t("history.colRegistry")}</span>
              <span role="columnheader" className="history-num">{t("history.colDuration")}</span>
              <span role="columnheader">{t("history.colSync")}</span>
            </div>
            {visible.map((row) => {
              const sync = syncLabel(row);
              const isUninstall = row.action === 0;
              const name = row.capName?.trim() || row.capCode;
              const kindLabel = row.capKind === "SKILL" ? t("history.kindSkill") : t("history.kindPlugin");
              return (
                <div className="history-tr" role="row" key={row.id}>
                  <span className="history-time" role="cell">{row.occurredAt}</span>
                  <span role="cell">
                    <span className={`history-action ${isUninstall ? "uninstall" : "install"}`}>
                      {isUninstall ? t("history.actionUninstall") : t("history.actionInstall")}
                    </span>
                  </span>
                  {/* 名称可能很长（@scope/pkg），省略号 + 悬浮看全；第二行补 code/类型/环境，
                      既不抢行高，也保留了排查时要的信息。 */}
                  <span className="history-cap" role="cell">
                    <span className="history-cap-name" title={row.capCode}>{name}</span>
                    <span className="history-cap-meta" title={row.packageSpec ?? row.capCode}>
                      {row.capCode}
                      {` · ${kindLabel}`}
                      {row.profile ? ` · ${row.profile}` : ""}
                    </span>
                  </span>
                  <span className="history-version" role="cell">{row.version ? `v${row.version}` : "—"}</span>
                  <span
                    className={`history-registry${row.registryUrl ? "" : " muted"}`}
                    role="cell"
                    title={row.registryUrl ?? t("history.registryDefault")}
                  >
                    {row.registryUrl || t("history.registryDefault")}
                  </span>
                  <span className="history-num" role="cell">
                    <span className={(row.durationMs ?? 0) >= 60000 ? "history-slow" : undefined}>
                      {fmtDuration(row.durationMs, t)}
                    </span>
                  </span>
                  <span role="cell">
                    <span className={`history-sync ${sync.tone}`}>{sync.text}</span>
                  </span>
                </div>
              );
            })}
          </div>
        </div>
      ) : null}

      <p className="history-footnote">{t("history.note")}</p>
    </div>
  );
}