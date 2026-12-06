// 工作台切换胶囊 · 模态遮挡 + 对话中隐藏 + 非会话页隐藏行为测试
//
// 背景：胶囊（▦ web ▾）是浮在 dsh iframe 之上的固定定位覆盖层，
// 贴在 iframe 内「标准模式」按钮的右侧。
//
// 本测试用最小 DOM 替身复现「读 iframe DOM → 决定是否隐藏」的判据，锁住三组：
//
// A. 模态遮挡：
//   1. iframe 内存在 aria-modal 时判为模态打开；
//   2. 只有 role="dialog" 而没有 aria-modal 的轻量 popover 不算模态
//      （dsh 的 ContextMeter / TurnUsagePanel 属于这类，不能误伤）。
//
// B. 对话中隐藏：
//   3. 用户消息气泡 [data-message-bubble] 或对话轮次 [data-chat-turn] 出现时
//      判为「对话已开始」→ 胶囊隐藏（切换工作台会重启 Harness 丢会话）；
//   4. 空会话/新建任务页两者都不存在 → 胶囊继续显示（不误伤切换入口）。
//
// C. 非会话页隐藏（本次修复）：
//   5. 插件 / 自动化任务 / 更多等 dsh 自带功能页没有 preset 座位 → 胶囊 display:none，
//      不再复用对话页旧坐标浮在功能页上；
//   6. 普通菜单按钮（非 agent preset / 模式）不能误判为座位；
//   7. 新建任务 / 空会话页有 preset 座位 → 胶囊恢复显示。
//
// 判据与 WorkspaceSwitchChip.tsx 保持一致：
//   模态 = querySelector('[aria-modal="true"]')
//   对话 = querySelector('[data-message-bubble]') || querySelector('[data-chat-turn]')
//   座位 = button[aria-haspopup="menu"] 且 title 含 agent preset，或短文案含 模式/mode
import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const root = resolve(here, "..");
const chip = readFileSync(resolve(root, "src/components/WorkspaceSwitchChip.tsx"), "utf8");

const check = (cond, message) => {
  if (!cond) throw new Error(message);
};

/**
 * 最小 iframe DOM 替身：只实现胶囊用到的 querySelector / querySelectorAll 能力。
 * 节点用属性集合描述，避免引入 jsdom 依赖。
 */
function makeDoc(nodes) {
  return {
    querySelector(selector) {
      // 带值选择器：[attr="value"]
      const valued = /^\[([\w-]+)="([^"]*)"\]$/.exec(selector);
      if (valued) {
        const [, attr, value] = valued;
        return nodes.find((node) => node[attr] === value) ?? null;
      }
      // 无值选择器：[attr]，只要节点上有该属性（值非 undefined）即命中。
      const bare = /^\[([\w-]+)\]$/.exec(selector);
      if (bare) {
        const [, attr] = bare;
        return nodes.find((node) => node[attr] !== undefined) ?? null;
      }
      return null;
    },
    querySelectorAll(selector) {
      if (selector !== 'button[aria-haspopup="menu"]') return [];
      return nodes.filter(
        (node) => (node.tag ?? "button") === "button" && node["aria-haspopup"] === "menu",
      );
    },
  };
}

/** 与组件内判据一致：iframe 内是否有 aria-modal="true" 的元素。 */
function detectModalOpen(doc) {
  return doc.querySelector('[aria-modal="true"]') !== null;
}

/** 与组件内 detectConversationActive 一致：用户消息气泡 / 对话轮次是否出现。 */
function detectConversationActive(doc) {
  if (!doc) return false;
  return (
    doc.querySelector("[data-message-bubble]") !== null ||
    doc.querySelector("[data-chat-turn]") !== null
  );
}

/** 与组件内联锚点逻辑一致：只有会话/对话工程页才有 agent preset 座位。 */
function findPresetSeat(doc) {
  if (!doc) return null;
  const seats = doc.querySelectorAll('button[aria-haspopup="menu"]');
  return (
    seats.find((button) => /agent\s*(预设|preset)/i.test(button.title || "")) ??
    seats.find((button) => {
      const text = (button.textContent || "").trim();
      return text.length > 0 && text.length <= 24 && /(模式|mode)/i.test(text);
    }) ??
    null
  );
}

// ===== 1. 组件实现必须与本测试同口径 =====
check(
  chip.includes('querySelector(\'[aria-modal="true"]\')'),
  "组件应使用 [aria-modal=\"true\"] 判定 iframe 内模态",
);
check(
  chip.includes("setFrameModalOpen(modal !== null)"),
  "组件应把判定结果写入 frameModalOpen",
);
check(
  chip.includes("if (overlayOpen || frameModalOpen || conversationActive) return null"),
  "模态打开或对话已开始时胶囊应整块隐藏",
);
// overlayOpen 的写法会随面板增减而换行/增项，这里取表达式本身再逐项判断，
// 不再用一条锁死折行的正则（曾经因为多了一行 state.compatFixOpen 就误报）。
const overlayExpr = (chip.split("const overlayOpen =")[1] ?? "").split(";")[0];
const overlayLayers = [
  ["logsOpen", "日志面板"],
  ["settingsOpen", "设置面板"],
  ["recipesOpen", "配方面板"],
  ["pluginCenterOpen", "插件中心"],
  ["capabilityOpen", "能力分析"],
  ["onboardingOpen", "新手引导"],
  ["feedbackOpen", "意见反馈面板"],
];
for (const [field, label] of overlayLayers) {
  check(
    overlayExpr.includes(`state.${field}`),
    `overlayOpen 必须包含 ${field}：${label}打开时也要隐藏工作台胶囊`,
  );
}
// 对话态判据：组件应同时查两个稳定标记，且纯函数导出便于测试同口径。
check(
  chip.includes('doc.querySelector("[data-message-bubble]")'),
  "对话态应检测用户消息气泡 [data-message-bubble]",
);
check(
  chip.includes('doc.querySelector("[data-chat-turn]")'),
  "对话态应检测对话轮次 [data-chat-turn]",
);
check(
  chip.includes("setConversationActive(detectConversationActive(doc))"),
  "组件应在读取 iframe DOM 时同步对话态",
);
// 非会话页判据：没有 preset 座位时只隐藏 DOM（不卸载组件），并清掉旧坐标。
check(
  chip.includes('chip.style.display = "none"'),
  "找不到 preset 座位时应隐藏胶囊 DOM，避免插件等功能页复用旧坐标",
);
check(
  chip.includes('chip.style.display = "";'),
  "回到会话/对话工程页时应恢复胶囊显示",
);
check(
  chip.includes('chip.style.removeProperty("--workspace-chip-left")'),
  "隐藏胶囊时应清掉旧的水平坐标，避免再次显示时闪跳",
);

// ===== 2. 行为：设置对话框打开（dsh SettingsRoot 用 role=dialog + aria-modal）=====
const settingsDialogOpen = makeDoc([
  { role: "dialog", "aria-modal": "true", "aria-label": "设置" },
]);
check(
  detectModalOpen(settingsDialogOpen) === true,
  "dsh 设置对话框打开时应判为模态打开，胶囊须隐藏",
);

// ===== 3. 行为：轻量 popover（role=dialog 但无 aria-modal）不算模态 =====
// dsh 的 ContextMeter / TurnUsagePanel 用 role="dialog" 但没有 aria-modal，
// 它们不遮住整页，不应让胶囊消失。
const contextMeterOpen = makeDoc([
  { role: "dialog", "aria-label": "已用上下文" },
]);
check(
  detectModalOpen(contextMeterOpen) === false,
  "无 aria-modal 的轻量 popover 不应被判为模态（避免误隐藏胶囊）",
);

// ===== 4. 行为：正常对话页（无模态）=====
const conversationPage = makeDoc([
  { "aria-haspopup": "menu", title: "agent preset", text: "标准模式" },
]);
check(
  detectModalOpen(conversationPage) === false,
  "普通对话页不应被判为模态打开，胶囊应继续显示",
);
check(
  findPresetSeat(conversationPage) !== null,
  "对话页应能找到 preset 座位，胶囊继续显示",
);

// ===== 5. 行为：Modal 组件（dsh ui-primitives）同样带 aria-modal =====
const genericModalOpen = makeDoc([
  { role: "dialog", "aria-modal": "true", "aria-label": "创建 Agent 预设" },
]);
check(
  detectModalOpen(genericModalOpen) === true,
  "dsh 通用 Modal 打开时也应隐藏胶囊",
);

// ===== 6. 对话已开始：用户发出消息气泡 → 胶囊隐藏 =====
const conversationStarted = makeDoc([
  { "data-chat-flow": "", "aria-haspopup": "menu", title: "agent preset" },
  { "data-message-bubble": "" }, // 用户消息气泡
]);
check(
  detectConversationActive(conversationStarted) === true,
  "用户已发出消息（data-message-bubble）时应判为对话已开始 → 隐藏胶囊",
);

// ===== 7. 对话已开始：只有对话轮次节点（无消息气泡）也判为已开始 =====
const turnStarted = makeDoc([{ "data-chat-turn": "1" }]);
check(
  detectConversationActive(turnStarted) === true,
  "出现对话轮次节点（data-chat-turn）时也应判为对话已开始",
);

// ===== 8. 空会话/新建任务页：无消息节点 → 胶囊继续显示（不误伤切换入口）=====
const emptySessionPage = makeDoc([
  { "data-chat-flow": "", "aria-haspopup": "menu", title: "agent preset", text: "标准模式" },
]);
check(
  detectConversationActive(emptySessionPage) === false,
  "空会话/新建任务页不应被判为对话已开始，胶囊须继续显示",
);
check(
  findPresetSeat(emptySessionPage) !== null,
  "空会话/新建任务页有 preset 座位，胶囊须继续显示",
);

// ===== 9. iframe 不可读时保守处理：不判为对话中，也不显示胶囊 =====
check(
  detectConversationActive(null) === false,
  "iframe 尚未加载/跨域读不到 DOM 时不应判为对话已开始（避免永久隐藏）",
);
check(
  findPresetSeat(null) === null,
  "iframe 尚未加载/跨域读不到 DOM 时不应显示胶囊（待 load 后重判）",
);

// ===== 10. 插件页：有普通菜单但没有 preset 座位 → 胶囊隐藏 =====
const pluginPage = makeDoc([
  { tag: "div", text: "插件" },
  { tag: "button", "aria-haspopup": "menu", title: "排序方式", text: "更多" },
]);
check(
  findPresetSeat(pluginPage) === null,
  "dsh 插件页无 agent preset 座位，胶囊必须隐藏",
);

// ===== 11. 自动化任务页：无菜单按钮 → 胶囊隐藏 =====
const automationPage = makeDoc([{ tag: "div", text: "自动化任务" }]);
check(
  findPresetSeat(automationPage) === null,
  "dsh 自动化任务页无 preset 座位，胶囊必须隐藏",
);

console.log("✓ 工作台胶囊模态遮挡 + 对话中隐藏 + 非会话页隐藏行为检查通过");
