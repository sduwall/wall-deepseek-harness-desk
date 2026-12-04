// 版本修正工单（客户端侧契约）。
//
// 客户端只「上报 / 查询 / 撤回」，写入公共配置必须过管控端 `compat:fix:review` 审核。
// 这里的两个命令都由 Rust 侧转发到 dsh-manager 的
// `/api/v1/compat/fix-request`（客户端段不做 OIDC 鉴权，按 clientId 认设备）。
import { invoke } from "./tauri";

/** 工单状态：与后端 `CompatFixStatus` 一致。 */
export type CompatFixStatus =
  | "PENDING"
  | "APPROVED"
  | "APPLIED"
  | "APPLY_FAILED"
  | "REJECTED"
  | "WITHDRAWN"
  | "EXPIRED";

/** 目标类型：配方 / 工作台。 */
export type CompatFixTarget = "RECIPE" | "WORKSPACE";

export interface CompatFixTicket {
  id: number;
  status: CompatFixStatus | string;
  targetType: string;
  targetCode: string;
  runtimeVersion: string;
  reportCount: number;
  affectedClients: number;
  /** 创建 / 最近更新时间（后端 ISO 字符串），列表页展示用。 */
  createTime?: string | null;
  updateTime?: string | null;
}

/** 本机工单分页结果（与后端 `PageResult` 一致）。 */
export interface CompatFixTicketPage {
  list: CompatFixTicket[];
  total: number;
  page: number;
  size: number;
}

/**
 * 查该目标最近一张工单；没上报过或云端不可达时返回 null（UI 直接不显示）。
 */
export async function getCompatFixTicket(
  targetType: CompatFixTarget,
  targetCode: string,
): Promise<CompatFixTicket | null> {
  const code = targetCode.trim();
  if (!code) return null;
  try {
    const ticket = await invoke<CompatFixTicket | null>("compat_fix_ticket", {
      targetType,
      targetCode: code,
    });
    return ticket ?? null;
  } catch {
    // 查询失败只是没有可展示的工单，不该打断配方导入 / 工作台切换。
    return null;
  }
}

/**
 * 撤回本机上报的工单（只有 PENDING 能撤），返回撤回后的工单。
 */
export async function withdrawCompatFix(id: number): Promise<CompatFixTicket> {
  return invoke<CompatFixTicket>("compat_fix_withdraw", { id });
}

/** 工单是否还能撤回（终态 / 已批准都不能再撤）。 */
export function canWithdrawCompatFix(ticket: CompatFixTicket | null): boolean {
  return !!ticket && ticket.status === "PENDING";
}

/**
 * 本机上报过的工单（分页）。
 *
 * <p>「本机」按 clientId 认：同一张工单可能由多台设备合并而来，本机报过就能看到进度。
 * `status` 传 `"ALL"` 或不传表示全部状态；页码从 1 开始。
 */
export async function listMyCompatFixTickets(
  page: number,
  size: number,
  status?: string,
): Promise<CompatFixTicketPage> {
  return invoke<CompatFixTicketPage>("compat_fix_mine", {
    page,
    size,
    status: status && status !== "ALL" ? status : null,
  });
}

/** 工单状态的可读名（列表筛选与徽章共用）。 */
export const COMPAT_FIX_STATUS_LABELS: Record<string, string> = {
  PENDING: "待审核",
  APPROVED: "已批准",
  APPLIED: "已生效",
  APPLY_FAILED: "生效失败",
  REJECTED: "已驳回",
  WITHDRAWN: "已撤回",
  EXPIRED: "已过期",
};
