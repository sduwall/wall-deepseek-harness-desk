// 通知联动：把管控端发出的通知（全员公告 / 发给某账号 / 发给某台机器）拉到桌面端
// 的通知中心里，与本地 Toast、目录变更通知共用同一个铃铛。
//
// 为什么不走 WebSocket：客户端已经有一条 Centrifugo 目录频道连接，但个人通知频道
// 需要 token 里带 `notices#c:<clientId>` 授权（改动面更大）；轮询 /feed 60s 一次
// 在通知这种低频场景下成本可以忽略，且断线、离线都能自然恢复。
import { useEffect, useRef } from "react";
import { useHarness } from "../store";
import type { NotificationCategory } from "../types";
import { refreshCatalogSnapshot } from "./catalogSync";
import { fetchNoticeFeed, getNoticeClientId, type CloudNotice } from "./noticeApi";

const CURSOR_PREFIX = "dsh.notice.cursor.";
const POLL_MS = 60_000;

function readCursor(clientId: string): number | null {
  const raw = localStorage.getItem(`${CURSOR_PREFIX}${clientId}`);
  if (!raw) return null;
  const value = Number(raw);
  return Number.isFinite(value) && value >= 0 ? value : null;
}

function writeCursor(clientId: string, cursor: number): void {
  try {
    localStorage.setItem(`${CURSOR_PREFIX}${clientId}`, String(cursor));
  } catch {
    /* localStorage 不可用时每次重新播种，不会重复弹历史通知 */
  }
}

/** 通知类目 → 铃铛分组图标；未识别归到 system。 */
function categoryOf(notice: CloudNotice): NotificationCategory {
  const c = (notice.category || "").toUpperCase();
  if (c === "RELEASE") return "update";
  if (c === "PLUGIN" || c === "CATALOG") return "catalog";
  if (c === "COMPAT") return "plugin";
  if ((notice.level || "").toUpperCase() === "ERROR") return "error";
  return c === "SYSTEM" || c === "FEEDBACK" ? "system" : "info";
}

/** 管控端下发的客户端动作：目录刷新类直接触发一次目录拉取，其余只做文案提示。 */
function applyClientAction(notice: CloudNotice): void {
  const action = (notice.clientAction || "").toUpperCase();
  if (action === "REFRESH_CATALOG" || action === "RETRY_INSTALL") {
    void refreshCatalogSnapshot("manual");
  }
}

const ACTION_HINT: Record<string, string> = {
  RETRY_INSTALL: "可在「插件中心」重新安装受影响的插件/技能（已自动刷新目录）",
  REFRESH_CATALOG: "目录已自动刷新，可在「插件中心」查看最新版本",
  REOPEN_APP: "请重启客户端使改动生效",
};

export interface NoticePushInput {
  title: string;
  body: string;
  category?: NotificationCategory;
  detail?: Record<string, string>;
  noticeId?: number;
}

/**
 * 启动轮询，返回停止函数。首次运行只播种游标（把历史通知视为已读），
 * 避免新装客户端一上来弹出几十条旧公告。
 */
export function startNoticeSync(push: (input: NoticePushInput) => void): () => void {
  let stopped = false;
  let timer: number | null = null;
  let clientId = "";
  let cursor = 0;
  let seeded = false;

  async function poll(): Promise<void> {
    if (stopped) return;
    if (!clientId) {
      clientId = await getNoticeClientId();
      if (!clientId) return;
      const stored = readCursor(clientId);
      if (stored !== null) {
        cursor = stored;
        seeded = true;
      }
    }
    try {
      const rows = await fetchNoticeFeed(clientId, seeded ? cursor : 0, 20);
      if (!rows.length) {
        seeded = true;
        return;
      }
      const maxId = rows.reduce((acc, n) => Math.max(acc, n.id), cursor);
      if (seeded) {
        // 后端按 id 倒序返回，倒过来推让最新的排在最上面
        for (const notice of [...rows].reverse()) {
          const detail: Record<string, string> = {};
          if (notice.categoryLabel) detail["类别"] = notice.categoryLabel;
          if (notice.publisherName) detail["发布人"] = notice.publisherName;
          if (notice.createTime) detail["发布时间"] = notice.createTime.replace("T", " ");
          if (notice.bizType) detail["关联对象"] = `${notice.bizType}${notice.bizId ? ` #${notice.bizId}` : ""}`;
          const hint = ACTION_HINT[(notice.clientAction || "").toUpperCase()];
          if (hint) detail["建议操作"] = hint;
          push({
            title: notice.title,
            body: notice.content || notice.title,
            category: categoryOf(notice),
            detail: Object.keys(detail).length ? detail : undefined,
            noticeId: notice.id,
          });
          applyClientAction(notice);
        }
      }
      cursor = maxId;
      seeded = true;
      writeCursor(clientId, cursor);
    } catch (error) {
      // 未登录 / 云端暂时不可达是预期状态，等下一次轮询即可，不打扰用户。
      console.debug("[noticeSync] 拉取通知失败", error);
    }
  }

  const kick = (): void => {
    void poll();
  };

  void poll();
  timer = window.setInterval(kick, POLL_MS);
  window.addEventListener("focus", kick);

  return () => {
    stopped = true;
    if (timer !== null) window.clearInterval(timer);
    window.removeEventListener("focus", kick);
  };
}

/** 挂载即启动通知联动；不渲染任何 UI。 */
export function NoticeSyncBridge() {
  const { pushNotification } = useHarness();
  const pushRef = useRef(pushNotification);
  pushRef.current = pushNotification;

  useEffect(() => {
    const stop = startNoticeSync((input) => pushRef.current(input));
    return stop;
  }, []);

  return null;
}
