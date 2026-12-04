import { useCallback, useEffect, useState } from "react";
import { useHarness } from "../store";
import {
  canWithdrawCompatFix,
  listMyCompatFixTickets,
  withdrawCompatFix,
  type CompatFixTicket,
} from "../lib/compatFix";
import { usePageSize } from "../lib/usePageSizePolicy";
import { Pager } from "./Pager";

/**
 * 我的版本修正工单（独立入口）。
 *
 * 存在的理由：工单提示条只跟在「某个配方 / 当前工作台」旁边，用户换个工作台、或者
 * 客户端重启后没再导一次配方，就再也找不到自己报过什么、也撤不回来。这里按本机的
 * clientId 把所有上报过的工单汇总成一张表，逐条看状态、逐条撤回，并且分页——历史工单
 * 多的时候不要一次拉几百条。
 *
 * 数据口径与后端 `/api/v1/compat/fix-request/mine/page` 一致：本机是上报方之一即可见
 * （合并工单也算），按最近更新时间倒序。
 */

const STATUS_FILTERS = [
  "ALL",
  "PENDING",
  "APPROVED",
  "APPLIED",
  "APPLY_FAILED",
  "REJECTED",
  "WITHDRAWN",
  "EXPIRED",
] as const;

/** 后端 LocalDateTime 是 ISO 字符串；解析失败就原样显示，别让整行变成 Invalid Date。 */
function formatTime(raw?: string | null): string {
  if (!raw) return "";
  const parsed = new Date(raw);
  return Number.isNaN(parsed.getTime()) ? raw : parsed.toLocaleString();
}

export function CompatFixMinePanel() {
  const { state, t, closePanels } = useHarness();
  const [page, setPage] = useState(1);
  // 分页档位走客户端统一机制（管控端配置 + 本地兜底），与其它分页面板一致。
  const { size, setSize, policy } = usePageSize(state.compatFixOpen);
  const [status, setStatus] = useState<string>("ALL");
  const [tickets, setTickets] = useState<CompatFixTicket[]>([]);
  const [total, setTotal] = useState(0);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [busyId, setBusyId] = useState<number | null>(null);

  const load = useCallback(async (targetPage: number, targetSize: number, targetStatus: string) => {
    setLoading(true);
    setError(null);
    try {
      const result = await listMyCompatFixTickets(targetPage, targetSize, targetStatus);
      const list = result.list ?? [];
      const count = Number(result.total ?? 0);
      // 撤单 / 筛选后当前页可能被抽空：自动回退一页，避免停在空白页上还显示「第 2 页」。
      if (list.length === 0 && count > 0 && targetPage > 1) {
        setTotal(count);
        setPage(targetPage - 1);
        return;
      }
      setTickets(list);
      setTotal(count);
    } catch (e) {
      const raw = e instanceof Error ? e.message : String(e);
      // 后端没更新到带 /mine/page 的版本时会返回「服务内部错误」（NoResourceFound），
      // 这句话对用户没有信息量，换成「后端还是旧版本」的直接提示。
      setError(raw.includes("服务内部错误") ? t("compatFixMine.serverOutdated") : raw);
      setTickets([]);
      setTotal(0);
    } finally {
      setLoading(false);
    }
  }, [t]);

  useEffect(() => {
    if (!state.compatFixOpen) return;
    void load(page, size, status);
  }, [state.compatFixOpen, page, size, status, load]);

  const handleWithdraw = useCallback(
    async (ticket: CompatFixTicket) => {
      setBusyId(ticket.id);
      setError(null);
      try {
        await withdrawCompatFix(ticket.id);
        await load(page, size, status);
      } catch (e) {
        setError(t("compatFix.withdrawFailed", { error: e instanceof Error ? e.message : String(e) }));
      } finally {
        setBusyId(null);
      }
    },
    [load, page, size, status, t],
  );

  if (!state.compatFixOpen) return null;

  return (
    <section className="panel compat-mine-panel" id="compat-mine-panel" aria-label={t("compatFixMine.title")}>
      <div className="panel-heading">
        <div>
          <span className="panel-kicker">COMPAT FIX</span>
          <h2>{t("compatFixMine.title")}</h2>
        </div>
        <div className="panel-actions">
          <button
            type="button"
            className="toolbar-button compact-button"
            id="compat-mine-refresh-button"
            disabled={loading}
            onClick={() => void load(page, size, status)}
          >
            {loading ? t("compatFixMine.loading") : t("compatFixMine.refresh")}
          </button>
          <button
            type="button"
            className="icon-button"
            id="close-compat-mine-button"
            title={t("compatFixMine.closeTitle")}
            onClick={closePanels}
          >
            ×
          </button>
        </div>
      </div>

      <div className="compat-mine-body">
      <div className="compat-mine-toolbar">
        <label className="compat-mine-field">
          <span>{t("compatFixMine.statusFilter")}</span>
          <select
            id="compat-mine-status-select"
            value={status}
            onChange={(e) => {
              setStatus(e.target.value);
              setPage(1);
            }}
          >
            {STATUS_FILTERS.map((value) => (
              <option key={value} value={value}>
                {value === "ALL" ? t("compatFixMine.statusAll") : t(`compatFix.status.${value}`)}
              </option>
            ))}
          </select>
        </label>
      </div>

      {error ? (
        <p className="compat-fix-error" role="alert">
          {error}
        </p>
      ) : null}

      {tickets.length === 0 ? (
        <p className="setting-note compat-mine-empty">
          {loading ? t("compatFixMine.loading") : t("compatFixMine.empty")}
        </p>
      ) : (
        <ul className="compat-mine-list">
          {tickets.map((ticket) => {
            const statusKey = String(ticket.status ?? "");
            return (
              <li key={ticket.id} className="compat-mine-row" data-ticket-id={ticket.id}>
                <div className="compat-mine-row-head">
                  <span className={`compat-status compat-status-${statusKey.toLowerCase()}`}>
                    {t(`compatFix.status.${statusKey}`)}
                  </span>
                  <strong className="compat-mine-id">#{ticket.id}</strong>
                  <span className="compat-mine-target">
                    {ticket.targetType === "WORKSPACE"
                      ? t("compatFixMine.target.workspace")
                      : t("compatFixMine.target.recipe")}
                    <code>{ticket.targetCode}</code>
                  </span>
                  {canWithdrawCompatFix(ticket) ? (
                    <button
                      type="button"
                      className="toolbar-button compact-button"
                      id={`compat-mine-withdraw-${ticket.id}`}
                      disabled={busyId === ticket.id}
                      onClick={() => void handleWithdraw(ticket)}
                    >
                      {busyId === ticket.id ? t("compatFix.withdrawing") : t("compatFix.withdraw")}
                    </button>
                  ) : null}
                </div>
                <p className="compat-mine-meta">
                  {t("compatFixMine.meta", {
                    version: ticket.runtimeVersion || "—",
                    clients: ticket.affectedClients ?? 1,
                    time: formatTime(ticket.updateTime ?? ticket.createTime) || "—",
                  })}
                </p>
              </li>
            );
          })}
        </ul>
      )}

      <Pager
        idPrefix="compat-mine"
        page={page}
        size={size}
        total={total}
        policy={policy}
        disabled={loading}
        onPageChange={setPage}
        onSizeChange={(next) => {
          setSize(next);
          setPage(1);
        }}
      />
      </div>
    </section>
  );
}
