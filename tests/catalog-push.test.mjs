// 管控端插件/技能下线通知的客户端契约回归。
//
// 锁定四件事：
//   1) 凭证接口复用 cloud_capability_get 的 /api/v1/capability 白名单，无需新增 Rust 命令；
//   2) 启动时拉目录 + 5 分钟定时兜底 + Centrifugo WebSocket 实时刷新；
//   3) OFFLINE 事件弹通知，市场面板监听刷新事件；
//   4) 中英文案齐备。
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = dirname(dirname(fileURLToPath(import.meta.url)));
const read = (...p) => readFileSync(join(root, ...p), "utf8");

const api = read("src", "lib", "marketApi.ts");
const sync = read("src", "lib", "catalogSync.ts");
const store = read("src", "store.tsx");
const panel = read("src", "components", "MarketPanel.tsx");
const i18n = read("src", "i18n.js");
const cloud = read("src-tauri", "src", "cloud.rs");
const proxy = read("src-tauri", "src", "proxy.rs");

const problems = [];
const expect = (condition, message) => { if (!condition) problems.push(message); };

// ── 1. 凭证接口：不新增 Rust 命令，不放宽白名单 ──
expect(api.includes("getCapabilityPushToken"), "marketApi 缺少 getCapabilityPushToken()");
expect(
  api.includes('path: `${BASE}/push/token`'),
  "订阅凭证必须走 /api/v1/capability/push/token",
);
expect(
  cloud.includes('path.starts_with("/api/v1/capability")'),
  "cloud_capability_get 的 /api/v1/capability 前缀白名单被改动",
);

// ── 2. 启动 + 定时兜底 + 实时订阅 ──
expect(sync.includes('refreshCatalogSnapshot("startup")'), "启动时未拉取目录兜底");
expect(/SNAPSHOT_INTERVAL_MS\s*=\s*5\s*\*\s*60\s*\*\s*1000/.test(sync), "兜底周期应为 5 分钟");
expect(sync.includes("setInterval"), "缺少定时兜底定时器");
expect(sync.includes('listen("sso-state-changed"'), "登录后未重新拉凭证与目录");
// 桌面端主界面由自启 proxy 以随机端口提供，直连 Centrifugo 会因 Origin 被拒。
// 现改为连同源 /__centrifugo，由 Rust proxy 剥离 Origin 后转发到 upstream。
expect(sync.includes("new WebSocket(bridgedUrl)"), "未通过本地桥接连接 Centrifugo WebSocket");
expect(sync.includes("encodeURIComponent(token.url)"), "桥接未传递真实 Centrifugo upstream 地址");
expect(sync.includes("/__centrifugo?upstream="), "桥接路径不正确");
expect(proxy.includes('.route("/__centrifugo"'), "proxy 未注册 Centrifugo 桥接路由");
expect(proxy.includes("fn centrifugo_ws_proxy"), "proxy 缺少 Centrifugo 桥接处理函数");
// 桥接的关键：握手请求不能带 Origin，否则仍被 Centrifugo 的 allowed_origins 拒绝。
expect(
  /centrifugo[\s\S]{0,600}刻意不带 Origin/.test(proxy),
  "Centrifugo 桥接未剥离 Origin 头",
);
expect(sync.includes("connect: {"), "WebSocket 未发送 Centrifugo connect 命令");
// Centrifugo v6 要求每条命令带 id>0，否则以 3501 bad request 断连（曾导致实时推送全程失效）。
expect(/id:\s*1,[\s\S]{0,40}connect:\s*\{/.test(sync), "connect 命令缺少 id>0，会被 Centrifugo 以 3501 断连");
// Centrifugo v6 应用层心跳：服务端发空对象 {}，客户端必须回 {}，否则约 30s 后被
// 以 3012 no pong 踢下线，presence 反复出现空窗（面板在线连接时有时无）。
expect(
  /Object\.keys\(frame\)\.length === 0[\s\S]{0,300}socket\.send\("\{\}"\)/.test(sync),
  "未识别 Centrifugo 空对象心跳并回 pong，连接会被 3012 no pong 反复断开",
);
expect(sync.includes("eventType === \"OFFLINE\""), "未识别下线事件");
expect(sync.includes("CATALOG_OFFLINE_EVENT"), "下线事件未广播给 UI");
expect(sync.includes("CATALOG_UPDATED_EVENT"), "目录刷新事件未广播给面板");
// 本次修复：Centrifugo v6 实际推送帧是 {push:{channel,pub:{data}}}，
// 早期代码只取顶层 .pub 恒为 undefined，事件被静默丢弃（下架收不到通知、
// 只能靠 5 分钟兜底）。解析必须显式处理 push.pub / publication / pub 三种结构。
expect(
  /f\.push[\s\S]{0,200}f\.push\.pub\?\.data/.test(sync),
  "parseMessages 未处理 Centrifugo 实际帧 {push:{channel,pub:{data}}}，下架通知会被丢弃",
);
expect(sync.includes("f.publication"), "parseMessages 未兼容 publication 格式");
expect(store.includes("startCatalogSync()"), "store 未启动目录同步");
expect(store.includes("catalogSyncStop?.()"), "卸载时未停止目录同步");
expect(panel.includes("CATALOG_UPDATED_EVENT"), "市场面板未监听目录刷新事件");

// ── 3. 下线可见通知 + i18n ──
expect(store.includes("CATALOG_OFFLINE_EVENT"), "store 未监听下线事件");
expect(store.includes("notifyUser("), "store 缺少通知入口");
for (const key of [
  "catalogPush.offlineTitle",
  "catalogPush.offlineBody",
  "catalogPush.unknownCapability",
]) {
  const count = i18n.split(`"${key}"`).length - 1;
  expect(count >= 2, `i18n 缺少中英双份文案：${key}（找到 ${count} 份）`);
}

if (problems.length) {
  console.error("下线通知客户端契约失败：");
  for (const p of problems) console.error(" - " + p);
  process.exit(1);
}
console.log(`下线通知客户端契约通过（${api.length + sync.length + store.length} 字节源码核对）`);
