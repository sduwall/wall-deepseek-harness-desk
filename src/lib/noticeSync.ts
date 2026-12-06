// 通知联动：把管控端发出的通知（全员公告 / 发给某账号 / 发给某台机器）拉到桌面端
// 的通知中心里，与本地 Toast、目录变更通知共用同一个铃铛。
//
// 主通道是实时推送：客户端那条 Centrifugo 连接（见 catalogSync）的 token 里已经带了
// notices:all / notices:u:<sub> / notices:c:<clientId> 三个频道，服务端 publish 后
// 立刻经 WS 到达；轮询 /feed 保留为兜底（5 分钟一次），覆盖断线、离线、推送不可用
// 期间漏掉的消息，两者用同一个游标，靠 noticeId 去重。
import { useEffect, useRef } from "react";
import { useHarness } from "../store";
import type { NotificationCategory } from "../types";
import {
  NOTICE_PUSH_EVENT,
  refreshCatalogSnapshot,
  type NoticePushMessage,
} from "./catalogSync";
import { fetchNoticeFeed, getNoticeClientId, type CloudNotice } from "./noticeApi";
import { isGuestMode } from "./session";
import { logDebug } from "./tauri";

const CURSOR_PREFIX = "dsh.notice.cursor.";
/** clientId 尚未取到时的兜底游标键：Rust 会在发请求前把空 clientId 补成本机标识。 */
const CURSOR_FALLBACK = "local";
/** 兜底轮询间隔：实时推送正常时它几乎不会带回新消息，只在断线期间补漏。 */
const POLL_MS = 5 * 60_000;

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
function categoryOf(category?: string, level?: string): NotificationCategory {
  const c = (category || "").toUpperCase();
  if (c === "RELEASE") return "update";
  if (c === "PLUGIN" || c === "CATALOG") return "catalog";
  if (c === "COMPAT") return "plugin";
  if ((level || "").toUpperCase() === "ERROR") return "error";
  return c === "SYSTEM" || c === "FEEDBACK" ? "system" : "info";
}

/** 管控端下发的客户端动作：目录刷新类直接触发一次目录拉取，其余只做文案提示。 */
function applyClientAction(clientAction?: string): void {
  const action = (clientAction || "").toUpperCase();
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

/** 轮询拿到的通知 → 铃铛条目。 */
function fromFeedRow(notice: CloudNotice): NoticePushInput {
  const detail: Record<string, string> = {};
  if (notice.categoryLabel) detail["类别"] = notice.categoryLabel;
  if (notice.publisherName) detail["发布人"] = notice.publisherName;
  if (notice.createTime) detail["发布时间"] = notice.createTime.replace("T", " ");
  if (notice.bizType) detail["关联对象"] = `${notice.bizType}${notice.bizId ? ` #${notice.bizId}` : ""}`;
  const hint = ACTION_HINT[(notice.clientAction || "").toUpperCase()];
  if (hint) detail["建议操作"] = hint;
  return {
    title: notice.title,
    body: notice.content || notice.title,
    category: categoryOf(notice.category, notice.level),
    detail: Object.keys(detail).length ? detail : undefined,
    noticeId: notice.id,
  };
}

/** WS 推送帧 → 铃铛条目（后端 publish 的 data 字段较少，缺省项自然省略）。 */
function fromPushMessage(message: NoticePushMessage): NoticePushInput {
  const detail: Record<string, string> = {};
  if (message.createTime) detail["发布时间"] = message.createTime.replace("T", " ");
  if (message.bizType) detail["关联对象"] = `${message.bizType}${message.bizId ? ` #${message.bizId}` : ""}`;
  const hint = ACTION_HINT[(message.clientAction || "").toUpperCase()];
  if (hint) detail["建议操作"] = hint;
  const title = message.title || "系统通知";
  return {
    title,
    body: message.content || title,
    category: categoryOf(message.category, message.level),
    detail: Object.keys(detail).length ? detail : undefined,
    noticeId: message.id,
  };
}

/**
 * 启动通知联动，返回停止函数。
 * 实时推送为主；首次运行先播种游标（把历史通知视为已读），避免新装客户端一上来
 * 弹出几十条旧公告——播种由首次轮询完成，推送帧若先到则先推进游标再标记已播种。
 */
export function startNoticeSync(push: (input: NoticePushInput) => void): () => void {
  let stopped = false;
  let timer: number | null = null;
  let clientId = "";
  let cursor = 0;
  let seeded = false;

  /** 持久化游标：clientId 尚未取到时先落到兜底键，取到后迁移到真实键。 */
  function persistCursor(value: number): void {
    if (clientId) {
      writeCursor(clientId, value);
      return;
    }
    writeCursor(CURSOR_FALLBACK, value);
    void getNoticeClientId().then((id) => {
      if (!id) return;
      clientId = id;
      writeCursor(id, Math.max(value, cursor));
    });
  }

  async function poll(): Promise<void> {
    if (stopped) return;
    // 访客模式拉不到服务端通知（没有身份）：保留本地通知中心，跳过云端轮询。
    if (isGuestMode()) return;
    if (!clientId) {
      clientId = await getNoticeClientId();
      // 取不到本机标识也照样拉：Rust 会用本机 MAC/设备 ID 兜底补 clientId，
      // 直接 return 会让客户端永远拿不到服务端通知、点开也无法回写已读。
      const stored = readCursor(clientId || CURSOR_FALLBACK);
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
          push(fromFeedRow(notice));
          applyClientAction(notice.clientAction);
        }
      }
      cursor = maxId;
      seeded = true;
      writeCursor(clientId || CURSOR_FALLBACK, cursor);
    } catch (error) {
      // 未登录 / 云端暂时不可达是预期状态，等下一次轮询即可，不打扰用户。
      logDebug(`[noticeSync] 拉取通知失败：${String(error)}`);
    }
  }

  /** 实时通道：收到推送立刻上铃铛，并推进游标（轮询就不会再拉一次）。 */
  function onPushEvent(event: Event): void {
    if (stopped) return;
    const message = (event as CustomEvent<NoticePushMessage>).detail;
    if (!message) return;
    if (typeof message.id === "number") {
      if (message.id <= cursor) return;
      cursor = message.id;
      // 推送已到说明通道活着，首次轮询不再按「历史全已读」处理，游标之后的新消息照常弹。
      seeded = true;
      persistCursor(cursor);
    }
    push(fromPushMessage(message));
    applyClientAction(message.clientAction);
  }

  const kick = (): void => {
    void poll();
  };

  window.addEventListener(NOTICE_PUSH_EVENT, onPushEvent);
  void poll();
  timer = window.setInterval(kick, POLL_MS);
  window.addEventListener("focus", kick);

  return () => {
    stopped = true;
    if (timer !== null) window.clearInterval(timer);
    window.removeEventListener("focus", kick);
    window.removeEventListener(NOTICE_PUSH_EVENT, onPushEvent);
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
