// 插件 / 技能目录的实时同步与兜底。
//
// 两条链路互为补充：
//   1) 实时：从 dsh-manager 领取短期 Centrifugo token -> WebSocket 订阅目录频道 ->
//      收到上线/下线事件后立刻重新拉目录；
//   2) 兜底：应用启动拉一次 + 每 5 分钟拉一次，覆盖推送不可用、客户端离线期间错过的事件。
//
// 所有云端请求仍走 Rust 的 cloud_capability_get（仅放行 /api/v1/capability 前缀），
// 不新增 Tauri 命令、不放宽白名单；token 只保存在内存，不落盘。
import { getCapabilityPushToken, getMarketList, type CatalogItem, type MarketType } from "./marketApi";
import { listen, logDebug } from "./tauri";

export const CATALOG_UPDATED_EVENT = "dsh:catalog-updated";
export const CATALOG_OFFLINE_EVENT = "dsh:catalog-offline";

/** 目录变更消息（与后端 CatalogChangeEvent 对齐）。 */
export interface CatalogChangeMessage {
  eventType: "OFFLINE" | "UPDATED" | string;
  capCode?: string;
  capType?: MarketType | string;
  version?: string;
  status?: number;
  eventTime?: number;
}

interface CatalogSnapshotDetail {
  reason: "startup" | "interval" | "sso" | "push" | "manual";
  items: CatalogItem[];
  updatedAt: number;
}

const SNAPSHOT_INTERVAL_MS = 5 * 60 * 1000;
const RECONNECT_BASE_MS = 3 * 1000;
const RECONNECT_MAX_MS = 30 * 1000;
const TOKEN_REFRESH_MARGIN_MS = 60 * 1000;

let started = false;
let stopped = false;
let refreshInFlight = false;
let snapshotTimer: number | null = null;
let reconnectTimer: number | null = null;
let tokenRefreshTimer: number | null = null;
let socket: WebSocket | null = null;
let unsubscribeSso: (() => void) | null = null;
let reconnectDelay = RECONNECT_BASE_MS;
let activeChannel = "";
let cached: CatalogItem[] = [];

/** 供面板在首次渲染前用上次快照兜底（实时刷新仍由 dsh:catalog-updated 事件驱动）。 */
export function getCachedCatalog(type?: MarketType): CatalogItem[] {
  if (!type) return cached.slice();
  return cached.filter((item) => item.capType === type);
}

function emitUpdated(reason: CatalogSnapshotDetail["reason"]): void {
  const detail: CatalogSnapshotDetail = { reason, items: cached.slice(), updatedAt: Date.now() };
  window.dispatchEvent(new CustomEvent<CatalogSnapshotDetail>(CATALOG_UPDATED_EVENT, { detail }));
}

/** 拉全量上架目录（PLUGIN + SKILL）；失败静默，等下一次兜底或 SSO 恢复。 */
export async function refreshCatalogSnapshot(
  reason: CatalogSnapshotDetail["reason"] = "manual",
): Promise<void> {
  if (refreshInFlight) return;
  refreshInFlight = true;
  try {
    const [plugins, skills] = await Promise.all([
      getMarketList("PLUGIN"),
      getMarketList("SKILL"),
    ]);
    cached = [...plugins, ...skills];
    logDebug(`[catalogSync] 目录拉取成功 reason=${reason} 插件=${plugins.length} 技能=${skills.length}`);
    emitUpdated(reason);
  } catch (error) {
    // 未登录 / 云端不可用时是预期状态；定时与 SSO 事件会继续尝试，不打扰用户。
    logDebug(`[catalogSync] 目录拉取失败 reason=${reason} ${error instanceof Error ? error.message : String(error)}`);
    console.debug("[catalogSync] 目录拉取失败（等待下一次兜底）", error);
  } finally {
    refreshInFlight = false;
  }
}

function parseMessages(raw: unknown): CatalogChangeMessage[] {
  let parsed: unknown;
  try {
    parsed = typeof raw === "string" ? JSON.parse(raw) : raw;
  } catch {
    return [];
  }
  const frames = Array.isArray(parsed) ? parsed : [parsed];
  // Centrifugo v6 经 WS 推来的实际帧是：
  //   {"push":{"channel":"dsh:capability:catalog","pub":{"data":{...}}}}
  // 即 channel 与 pub 都在顶层 push 对象里。历史上这里只取了 (frame as {pub}).pub，
  // 对顶层 push 帧恒为 undefined，事件被静默丢弃——表现就是「下架了但客户端没通知」，
  // 只能靠 5 分钟定时兜底才感知。这里统一兼容三种结构：
  //   1) {push:{channel,pub:{data}}}  — 当前 Centrifugo 实际帧
  //   2) {publication:{channel,data}} — 部分版本/HTTP 风格的 publication
  //   3) {pub:{channel,data}}         — 早期代码假设的扁平结构
  type WirePub = { channel?: string; data?: unknown };
  const extracted: WirePub[] = [];
  for (const frame of frames) {
    if (!frame || typeof frame !== "object") continue;
    const f = frame as { push?: WirePub & { pub?: WirePub }; publication?: WirePub; pub?: WirePub };
    if (f.push) {
      // push 包里的 channel 在外层，pub 里只有 data；合并成一个结构供后续过滤。
      extracted.push({ channel: f.push.channel, data: f.push.pub?.data ?? f.push.data });
    } else if (f.publication) {
      extracted.push(f.publication);
    } else if (f.pub) {
      extracted.push(f.pub);
    }
  }
  return extracted
    .filter((pub) => !activeChannel || pub.channel === activeChannel)
    .map((pub) => {
      // HTTP API 的 data 是 JSON 对象；兼容未来改成 JSON 字符串的情况。
      if (typeof pub.data !== "string") {
        return pub.data && typeof pub.data === "object" ? (pub.data as CatalogChangeMessage) : null;
      }
      try {
        const data: unknown = JSON.parse(pub.data);
        return data && typeof data === "object" ? (data as CatalogChangeMessage) : null;
      } catch {
        return null;
      }
    })
    .filter((message): message is CatalogChangeMessage => !!message);
}

function handleSocketMessage(raw: unknown): void {
  // 先把服务端的控制帧单独记录，便于区分「没连上」和「连上但没订阅」。
  // Centrifugo connect 应答含 connect/connected；命令错误含 error；推送含 pub。
  try {
    const parsed = typeof raw === "string" ? JSON.parse(raw) : raw;
    const frames = Array.isArray(parsed) ? parsed : [parsed];
    for (const frame of frames) {
      if (!frame || typeof frame !== "object") continue;
      if (frame.error) {
        logDebug(`[catalogSync] WS 服务端错误 id=${frame.id ?? "-"} ${JSON.stringify(frame.error)}`);
      } else if (frame.connect || frame.connected) {
        const subs = frame.connect?.subs ?? frame.connected?.subs;
        const subKeys = subs && typeof subs === "object" ? Object.keys(subs).join(",") : "-";
        logDebug(`[catalogSync] WS 连接已确认 client=${frame.connect?.client ?? frame.connected?.client ?? "-"} 订阅频道=[${subKeys}]`);
      } else if (Object.keys(frame).length === 0) {
        // Centrifugo v6 应用层心跳：服务端发空对象 {}（connect 应答里 ping=25/pong=true），
        // 客户端必须原样回 {}，否则约 30s 后被以 3012 no pong 断开，presence 反复出现空窗。
        if (socket && socket.readyState === WebSocket.OPEN) {
          socket.send("{}");
          logDebug("[catalogSync] 收到心跳 ping，已回 pong");
        }
      }
    }
  } catch {
    // 非 JSON 帧忽略，交由下方 parseMessages 处理。
  }
  for (const message of parseMessages(raw)) {
    logDebug(`[catalogSync] 收到目录事件 eventType=${message.eventType} capCode=${message.capCode ?? "-"} status=${message.status ?? "-"}`);
    if (message.eventType === "OFFLINE") {
      window.dispatchEvent(new CustomEvent<CatalogChangeMessage>(CATALOG_OFFLINE_EVENT, { detail: message }));
    }
    // 上线 / 版本变更也要刷新；离线事件则把下架项从客户端目录中剔除。
    void refreshCatalogSnapshot("push");
  }
}

function clearReconnectTimer(): void {
  if (reconnectTimer !== null) {
    window.clearTimeout(reconnectTimer);
    reconnectTimer = null;
  }
}

function clearTokenRefreshTimer(): void {
  if (tokenRefreshTimer !== null) {
    window.clearTimeout(tokenRefreshTimer);
    tokenRefreshTimer = null;
  }
}

function closeSocket(): void {
  if (socket) {
    socket.onopen = null;
    socket.onmessage = null;
    socket.onerror = null;
    socket.onclose = null;
    try {
      socket.close();
    } catch {
      // 已经断开时忽略。
    }
    socket = null;
  }
}

function scheduleReconnect(): void {
  if (stopped) return;
  clearReconnectTimer();
  const delay = reconnectDelay;
  reconnectDelay = Math.min(RECONNECT_MAX_MS, reconnectDelay * 2);
  reconnectTimer = window.setTimeout(() => void connect(), delay);
}

/** 领取凭证并建立 WebSocket；推送断线后退避重连，凭证过期前主动续期。 */
async function connect(): Promise<void> {
  if (stopped) return;
  clearReconnectTimer();
  clearTokenRefreshTimer();
  closeSocket();

  try {
    logDebug("[catalogSync] connect(): 领取推送凭证");
    const token = await getCapabilityPushToken();
    if (stopped) return;
    logDebug(`[catalogSync] 凭证返回 enabled=${token.enabled} url=${token.url || "-"} channel=${token.channel || "-"} expiresAt=${token.expiresAt || "-"} 有token=${!!token.token}`);
    if (!token.enabled || !token.url || !token.token) {
      // 服务端未配置 Centrifugo：只保留启动 + 定时兜底，30 秒后再探测一次配置是否补齐。
      logDebug("[catalogSync] 凭证不可用，仅走启动+定时兜底，30s 后重试");
      scheduleReconnect();
      return;
    }
    activeChannel = token.channel || "";
    // 桌面端主界面由应用自启的本地 proxy 以随机端口提供，直连 Centrifugo 时
    // Origin=127.0.0.1:<随机端口> 会被其 allowed_origins 拒绝。改走同源 proxy 的
    // /__centrifugo 桥接，由 Rust 侧剥离 Origin 后转发到真实 Centrifugo。
    const scheme = location.protocol === "https:" ? "wss" : "ws";
    const bridgedUrl = `${scheme}://${location.host}/__centrifugo?upstream=${encodeURIComponent(token.url)}`;
    logDebug(`[catalogSync] 打开 WebSocket（经本地桥接） ${bridgedUrl}`);
    const ws = new WebSocket(bridgedUrl);
    socket = ws;
    ws.onopen = () => {
      reconnectDelay = RECONNECT_BASE_MS;
      logDebug("[catalogSync] WS onopen，发送 connect 命令");
      // Centrifugo v6 要求每条客户端命令带 id>0（send 除外），否则以 3501 bad request 断连。
      ws.send(JSON.stringify({
        id: 1,
        connect: {
          token: token.token,
          name: "wall-harness-desk",
          version: "0.0.6",
        },
      }));
      // token 的 channels claim 会让 Centrifugo 在连接时自动订阅，无需再发 subscribe。
    };
    ws.onmessage = (event: MessageEvent) => handleSocketMessage(event.data);
    ws.onerror = () => {
      logDebug("[catalogSync] WS onerror，关闭并准备重连");
      ws.close();
    };
    ws.onclose = (ev) => {
      logDebug(`[catalogSync] WS onclose code=${ev.code} reason=${ev.reason || "-"} 下次重连延迟=${reconnectDelay}ms`);
      if (socket === ws) socket = null;
      scheduleReconnect();
    };

    const refreshIn = Math.max(30_000, token.expiresAt - Date.now() - TOKEN_REFRESH_MARGIN_MS);
    tokenRefreshTimer = window.setTimeout(() => void connect(), refreshIn);
  } catch (error) {
    logDebug(`[catalogSync] connect() 异常: ${error instanceof Error ? error.message : String(error)}`);
    console.debug("[catalogSync] 订阅凭证领取失败（等待重试）", error);
    scheduleReconnect();
  }
}

/**
 * 启动目录同步。重复调用返回同一个停止函数，便于 StrictMode 双挂载。
 * 返回的 stop() 会关闭 WebSocket、清掉定时器并解绑 SSO 监听。
 */
export function startCatalogSync(): () => void {
  if (started) return stopCatalogSync;
  started = true;
  stopped = false;
  reconnectDelay = RECONNECT_BASE_MS;

  logDebug("[catalogSync] startCatalogSync() 启动");
  void refreshCatalogSnapshot("startup");
  snapshotTimer = window.setInterval(() => void refreshCatalogSnapshot("interval"), SNAPSHOT_INTERVAL_MS);
  void connect();

  void listen("sso-state-changed", () => {
    if (stopped) return;
    logDebug("[catalogSync] 收到 sso-state-changed，重连");
    void refreshCatalogSnapshot("sso");
    void connect();
  }).then((unsub) => {
    if (stopped) unsub();
    else unsubscribeSso = unsub;
  }).catch((error) => console.debug("[catalogSync] SSO 事件订阅失败", error));

  return stopCatalogSync;
}

export function stopCatalogSync(): void {
  if (!started) return;
  stopped = true;
  started = false;
  if (snapshotTimer !== null) window.clearInterval(snapshotTimer);
  snapshotTimer = null;
  clearReconnectTimer();
  clearTokenRefreshTimer();
  closeSocket();
  unsubscribeSso?.();
  unsubscribeSso = null;
  activeChannel = "";
}
