import { useCallback, useEffect, useState } from "react";
import { useHarness } from "../store";
import {
  canWithdrawCompatFix,
  getCompatFixTicket,
  withdrawCompatFix,
  type CompatFixTarget,
  type CompatFixTicket,
} from "../lib/compatFix";

/**
 * 版本修正工单提示条：显示本机为某个配方 / 工作台上报的工单状态，并允许撤回。
 *
 * 放这里的原因：客户端只上报、不写公共配置，用户需要知道「报上去了、在等谁」，
 * 否则只会看到一句「安装失败」。撤回入口也放同一条，误报（例如自己换了运行时）
 * 不必去管控端找人。
 */
export function CompatFixNotice({
  targetType,
  targetCode,
  refreshKey,
}: {
  targetType: CompatFixTarget;
  targetCode: string;
  /** 变化即重新拉一次（导入结束、切换完成、提示文案变化）。 */
  refreshKey?: unknown;
}) {
  const { t, openCompatFixes } = useHarness();
  const [ticket, setTicket] = useState<CompatFixTicket | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!targetCode.trim()) {
      setTicket(null);
      return;
    }
    let cancelled = false;
    void getCompatFixTicket(targetType, targetCode).then((value) => {
      if (!cancelled) setTicket(value);
    });
    return () => {
      cancelled = true;
    };
  }, [targetType, targetCode, refreshKey]);

  const handleWithdraw = useCallback(async () => {
    if (!ticket) return;
    setBusy(true);
    setError(null);
    try {
      const updated = await withdrawCompatFix(ticket.id);
      setTicket(updated);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  }, [ticket]);

  if (!ticket) return null;

  const status = String(ticket.status ?? "");
  const label = (() => {
    switch (status) {
      case "PENDING":
        return t("compatFix.pending", { id: ticket.id });
      case "APPROVED":
        return t("compatFix.approved", { id: ticket.id });
      case "APPLIED":
        return t("compatFix.applied", { id: ticket.id });
      case "APPLY_FAILED":
        return t("compatFix.applyFailed", { id: ticket.id });
      case "REJECTED":
        return t("compatFix.rejected", { id: ticket.id });
      case "WITHDRAWN":
        return t("compatFix.withdrawn", { id: ticket.id });
      case "EXPIRED":
        return t("compatFix.expired", { id: ticket.id });
      default:
        return t("compatFix.unknown", { id: ticket.id, status });
    }
  })();

  return (
    <div className={`compat-fix-notice compat-fix-${status.toLowerCase()}`} data-ticket-id={ticket.id}>
      <p className="compat-fix-text">{label}</p>
      {ticket.affectedClients > 1 ? (
        <p className="compat-fix-meta">
          {t("compatFix.reporters", { count: ticket.affectedClients })}
        </p>
      ) : null}
      {canWithdrawCompatFix(ticket) ? (
        <button
          type="button"
          className="toolbar-button compact-button"
          id={`compat-fix-withdraw-${ticket.id}`}
          disabled={busy}
          onClick={() => void handleWithdraw()}
        >
          {busy ? t("compatFix.withdrawing") : t("compatFix.withdraw")}
        </button>
      ) : null}
      {/* 提示条只跟着当前配方 / 当前工作台；换一个就看不到了，这里给一条通往汇总列表的路。 */}
      <button
        type="button"
        className="compat-fix-link"
        id={`compat-fix-all-${ticket.id}`}
        onClick={openCompatFixes}
      >
        {t("compatFixMine.openList")}
      </button>
      {error ? (
        <p className="compat-fix-error" role="alert">
          {t("compatFix.withdrawFailed", { error })}
        </p>
      ) : null}
    </div>
  );
}
