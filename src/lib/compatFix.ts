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
