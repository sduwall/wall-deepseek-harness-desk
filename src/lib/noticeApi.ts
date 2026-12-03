// 通知中心接口（/api/v1/notice/*），底层走 cloud_notice_get / cloud_notice_post。
//
// 客户端只做两件事：增量拉取「发给我的 / 发给本机的 / 全员公告」，以及把已读
// 状态写回服务端。已读按 reader 隔离，客户端标已读不会清掉管控端网页的未读。
import { invoke } from "./tauri";

const BASE = "/api/v1/notice";

/** 服务端通知（与管控端 NoticeVO 同构，字段 camelCase）。 */
export interface CloudNotice {
  id: number;
  title: string;
  content: string;
  category?: string;
  categoryLabel?: string;
  level?: string;
  targetType?: string;
  targetKey?: string;
  /** 管控端页面路径；客户端不跳转，只作为详情展示。 */
  linkPath?: string;
  /** 客户端期望动作：RETRY_INSTALL / REFRESH_CATALOG / REOPEN_APP。 */
  clientAction?: string;
  bizType?: string;
  bizId?: string;
  publisherName?: string;
  createTime?: string;
  expireTime?: string;
  read?: boolean;
}

/** 本机 clientId（MAC 优先）。取不到返回空串，Rust 侧会再兜底补本机标识。 */
export async function getNoticeClientId(): Promise<string> {
  try {
    const ctx = await invoke<{ clientId?: string; mac?: string }>("get_client_context");
    const value = (ctx.clientId || ctx.mac || "").trim();
    // 老版本 Rust 命令/序列化异常时可能把 undefined/null 变成字符串，按取不到处理。
    return value === "undefined" || value === "null" ? "" : value;
  } catch {
    return "";
  }
}

/** 增量拉取：id > sinceId 的通知，最多 limit 条（后端上限 50）。 */
export async function fetchNoticeFeed(
  clientId: string,
  sinceId: number,
  limit = 20,
): Promise<CloudNotice[]> {
  const result = await invoke<CloudNotice[]>("cloud_notice_get", {
    path: `${BASE}/feed`,
    query: [
      ["clientId", clientId],
      ["sinceId", String(sinceId)],
      ["limit", String(limit)],
    ],
  });
  return Array.isArray(result) ? result : [];
}

/** 单条已读（reader=本机 clientId；未登录时后端按 sub 处理）。 */
export async function markNoticeReadOnServer(noticeId: number, clientId: string): Promise<void> {
  await invoke("cloud_notice_post", {
    path: `${BASE}/read/${noticeId}`,
    query: [["clientId", clientId]],
    body: {},
  });
}

/** 全部已读：返回本次标记条数。 */
export async function markAllNoticesReadOnServer(clientId: string): Promise<number> {
  const result = await invoke<number | null>("cloud_notice_post", {
    path: `${BASE}/read-all`,
    query: [["clientId", clientId]],
    body: {},
  });
  return typeof result === "number" ? result : 0;
}
