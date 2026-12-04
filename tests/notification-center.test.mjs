// 通知中心契约回归：Toast 与系统通知必须沉淀为可持久化历史，未读徽标 +
// 详情弹层 + 清空历史都要在；下线通知要带结构化详情（能力码/类型/版本/时间）。
//
// 背景：此前通知只有一次性 Toast（3.8s 消失）+ 系统通知，用户错过后无从
// 追溯。通知中心把两条产生路径统一收口到 pushNotification（localStorage
// 持久化），未读计数常驻，点开逐条看详情/标记已读/清空。
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = dirname(dirname(fileURLToPath(import.meta.url)));
const read = (...p) => readFileSync(join(root, ...p), "utf8");

const store = read("src", "store.tsx");
const types = read("src", "types.ts");
const center = read("src", "components", "NotificationCenter.tsx");
const app = read("src", "App.tsx");
const css = read("public", "styles.css");
const i18n = read("src", "i18n.js");

const problems = [];
const expect = (condition, message) => { if (!condition) problems.push(message); };

// ── 1. 数据类型定义 ──
expect(types.includes("interface AppNotification"), "types.ts 缺少 AppNotification 类型");
expect(/NotificationCategory/.test(types), "types.ts 缺少 NotificationCategory 类型");
expect(/detail\?:\s*Record<string, string>/.test(types), "AppNotification 缺少结构化 detail 字段");
expect(/read:\s*boolean/.test(types), "AppNotification 缺少 read 未读标记");

// ── 2. Store：持久化 + 去重 + 统一收口 ──
expect(store.includes('NOTIFICATIONS_STORAGE_KEY = "notificationCenter"'), "通知历史 localStorage 键缺失");
expect(/NOTIFICATIONS_MAX\s*=\s*\d+/.test(store), "缺少历史通知条数上限");
expect(store.includes("function storedNotifications()"), "启动时未从 localStorage 恢复通知历史");
expect(/function pushNotification\(/.test(store), "缺少统一的通知记录入口 pushNotification");
expect(/latest.body === body && now - latest.timestamp < \d+/.test(store), "缺少 3 秒去重，避免同一事件重复入历史");
expect(/localStorage.setItem\(NOTIFICATIONS_STORAGE_KEY/.test(store), "通知历史未写入 localStorage");

// Toast 与系统通知两条产生路径都要收口
const setToastBody = store.slice(store.indexOf("function setToast"), store.indexOf("async function applyZoom"));
expect(setToastBody.includes("pushNotification("), "setToast 未把 Toast 记入通知历史");
const notifyUserBody = store.slice(store.indexOf("async function notifyUser"), store.indexOf("async function openRuntimeDirectory"));
expect(notifyUserBody.includes("pushNotification("), "notifyUser 未把系统通知记入通知历史");

// 标记已读 / 清空 / 面板开关 action
for (const action of [
  "function markNotificationRead",
  "function markAllNotificationsRead",
  "function clearNotifications",
  "function openNotificationCenter",
  "function closeNotificationCenter",
]) {
  expect(store.includes(action), `store 缺少 action: ${action}`);
}

// 下线通知带结构化详情
const offlineBody = store.slice(store.indexOf("const onCatalogOffline"), store.indexOf("window.addEventListener(CATALOG_OFFLINE_EVENT"));
expect(offlineBody.includes('category: "catalog"'), "下线通知分类应为 catalog");
expect(offlineBody.includes("detail"), "下线通知未携带结构化详情");
expect(offlineBody.includes("notification.field.capCode"), "下线详情缺少能力码字段");

// ── 3. 组件：未读徽标 + 详情 + tab + 清空确认 ──
expect(center.includes("unreadCount"), "通知中心未计算未读计数");
expect(center.includes("notification-badge"), "通知中心缺少未读徽标");
expect(center.includes("expanded"), "通知中心缺少展开详情交互");
// 展开详情后点击面板内其它地方应折叠：popover 上绑定 handlePopoverClick，
// 用 closest(".notification-item") 排除通知项自身，避免与 toggle 冲突。
expect(/onClick=\{handlePopoverClick\}/.test(center), "通知面板未绑定点击空白折叠处理器");
expect(/function handlePopoverClick\(/.test(center), "缺少点击非通知项区域折叠详情的逻辑");
expect(center.includes('closest(".notification-item")'), "折叠处理器未排除通知项自身");
// 面板关闭后重置展开态，下次打开是干净的
expect(/useEffect\(\(\) =>[\s\S]*?if \(!open\)[\s\S]*?setExpandedId\(null\)/.test(center), "面板关闭后未重置展开详情状态");
expect(center.includes('tab === "unread"'), "通知中心缺少未读筛选");
expect(center.includes("confirmClear"), "清空历史缺少二次确认");
expect(center.includes("relativeTime"), "通知中心缺少相对时间展示");

// ── 4. 挂载 + 布局 + 样式 ──
expect(app.includes("<NotificationCenter />"), "App.tsx 未挂载通知中心");
expect(app.includes('className="top-right-bar"'), "通知中心与账号胶囊未共用一个右上角容器");
expect(css.includes(".notification-popover"), "缺少通知下拉面板样式");
expect(css.includes(".notification-badge"), "缺少未读徽标样式");
expect(css.includes(".top-right-bar"), "缺少右上角容器样式");
// 全屏面板打开时右上角常驻栏必须让位，否则会和面板的「刷新 / ×」叠在同一角落
expect(app.includes('panel-open'), "App.tsx 未在面板打开时给根容器加 panel-open");
expect(
  css.includes(".app-shell.panel-open .top-right-bar"),
  "缺少「面板打开时收起右上角常驻栏」的样式",
);

// ── 5. i18n 中英文案齐全 ──
for (const key of [
  "notification.center", "notification.unread", "notification.markAllRead",
  "notification.clear", "notification.empty", "notification.viewDetail",
  "notification.cat.catalog", "common.close", "common.cancel",
]) {
  const occurrences = i18n.split(`"${key}":`).length - 1;
  expect(occurrences >= 2, `i18n 文案 ${key} 未在中英文案中都定义（出现 ${occurrences} 次）`);
}

if (problems.length) {
  for (const p of problems) console.error(`✗ ${p}`);
  process.exit(1);
}
console.log("✓ 通知中心：Toast/系统通知统一入历史、未读徽标、详情、清空、i18n 齐全");
