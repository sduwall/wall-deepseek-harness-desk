// 工作台切换胶囊 · 模态遮挡 + 对话中隐藏行为测试
//
// 背景：胶囊（▦ 普通 Profile ▾）是浮在 dsh iframe 之上的固定定位覆盖层，
// 贴在 iframe 内「标准模式」按钮的右侧。
//
// 本测试用最小 DOM 替身复现「读 iframe DOM → 决定是否隐藏」的判据，锁住两组：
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
// 判据与 WorkspaceSwitchChip.tsx 保持一致：
//   模态 = querySelector('[aria-modal="true"]')
//   对话 = querySelector('[data-message-bubble]') || querySelector('[data-chat-turn]')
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
 * 最小 iframe DOM 替身：只实现胶囊用到的 querySelector 能力。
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
check(
  /const overlayOpen =\s*state\.logsOpen \|\| state\.settingsOpen \|\| state\.recipesOpen \|\|\s*state\.pluginCenterOpen \|\| state\.capabilityOpen \|\| state\.onboardingOpen \|\|\s*state\.feedbackOpen;/.test(chip),
  "overlayOpen 必须包含 feedbackOpen：意见反馈面板打开时也要隐藏工作台胶囊",
);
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

// ===== 9. iframe 不可读时保守处理：不判为对话中 =====
check(
  detectConversationActive(null) === false,
  "iframe 尚未加载/跨域读不到 DOM 时不应判为对话已开始（避免永久隐藏）",
);

console.log("✓ 工作台胶囊模态遮挡 + 对话中隐藏行为检查通过（9 项判据）");
