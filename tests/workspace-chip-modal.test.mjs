// 工作台切换胶囊 · 模态遮挡行为测试
//
// 背景：胶囊（▦ 普通 Profile ▾）是浮在 dsh iframe 之上的固定定位覆盖层，
// 贴在 iframe 内「标准模式」按钮的右侧。dsh 的设置/插件等对话框开在 iframe
// 内部，父页拿不到它们的 open 状态；对话页的「标准模式」按钮在模态打开时
// 仍在 DOM 里，定位照常进行，胶囊就会浮到对话框面板上（实测表现为盖住
// 设置页「深色」主题卡片的图标）。
//
// 这里用最小 DOM 替身复现「读 iframe DOM 找模态 → 决定是否隐藏」的判据，
// 锁住三件事：
//   1. iframe 内存在 aria-modal 时判为模态打开；
//   2. 只有 role="dialog" 而没有 aria-modal 的轻量 popover 不算模态
//      （dsh 的 ContextMeter / TurnUsagePanel 属于这类，不能误伤）；
//   3. 无模态时判为关闭，胶囊继续显示。
//
// 判据与 WorkspaceSwitchChip.tsx 保持一致：querySelector('[aria-modal="true"]')。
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
      const match = /^\[([\w-]+)="([^"]*)"\]$/.exec(selector);
      if (!match) return null;
      const [, attr, value] = match;
      return nodes.find((node) => node[attr] === value) ?? null;
    },
  };
}

/** 与组件内判据一致：iframe 内是否有 aria-modal="true" 的元素。 */
function detectModalOpen(doc) {
  return doc.querySelector('[aria-modal="true"]') !== null;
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
  chip.includes("if (overlayOpen || frameModalOpen) return null"),
  "模态打开时胶囊应整块隐藏",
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

console.log("✓ 工作台胶囊模态遮挡行为检查通过（5 项判据）");
