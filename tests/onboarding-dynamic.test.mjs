// 欢迎页契约：内容必须动态生成、覆盖完整功能，并且「忽略」是可选且可逆的。
//
// 背景：旧欢迎页写死三张卡（配方广场 / 安全模式 / 多 Profile），版本迭代后既不全
// 也不反映本机实际情况。现在要求：
//   1) 功能清单来自功能目录（features.ts），不再是 JSX 里手写的三块；
//   2) 页面挂本机实时状态（运行时 / 对话 / profile / 工作台 / 账号 / 更新）；
//   3) 底部有「以后启动不再自动显示」的选择项，选择后写 localStorage 持久化；
//   4) 忽略后仍能从 设置 → 通用 手动打开。
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = dirname(dirname(fileURLToPath(import.meta.url)));
const read = (...p) => readFileSync(join(root, ...p), "utf8");

const component = read("src", "components", "Onboarding.tsx");
const features = read("src", "lib", "features.ts");
const store = read("src", "store.tsx");
const settings = read("src", "components", "SettingsPanel.tsx");
const css = read("public", "styles.css");

const problems = [];
const expect = (condition, message) => { if (!condition) problems.push(message); };

// ── 1. 内容动态：来自目录 + 状态，而不是写死的卡片 ──
expect(
  component.includes("buildFeatureCatalog"),
  "欢迎页没有从功能目录取内容（仍是写死文案）",
);
expect(
  !component.includes("onboarding.card1Title"),
  "欢迎页仍在渲染写死的 card1/card2/card3 文案",
);
expect(
  features.includes("export function buildFeatureCatalog") && features.includes("const EN: FeatureGroup[]"),
  "功能目录缺失或没有英文版本",
);
const groups = (features.match(/id: "(chat|runtime|plugins|workspace|update|feedback|observability|account|system|maintenance)"/g) || []).length;
expect(groups >= 20, `功能目录应覆盖 10 组 × 中英两版，实际匹配 ${groups} 处（疑似缺组）`);

// ── 2. 实时状态：必须真的读 store / 会话镜像 ──
for (const field of ["state.runtime", "state.status", "state.profiles", "state.activeWorkspace", "state.appUpdate", "state.safeMode", "state.memorySaver"]) {
  expect(component.includes(field), `欢迎页未使用 ${field}，状态无法反映本机实际`);
}
expect(
  component.includes("useSession()") && component.includes('session.mode === "guest"'),
  "欢迎页未区分账号 / 访客身份",
);
expect(
  component.includes("onboarding-live") && component.includes("onboarding-pill"),
  "缺少实时状态条或状态徽标",
);

// ── 3. 忽略选项：持久化 + 默认每次展示 ──
expect(
  component.includes('ONBOARDING_OPT_OUT_KEY = "onboardingOptOut"'),
  "缺少「以后不再显示」的持久化键",
);
expect(
  component.includes('id="onboarding-optout-checkbox"'),
  "缺少忽略勾选框",
);
expect(
  /if \(optOut\) \{\s*localStorage\.setItem\(ONBOARDING_OPT_OUT_KEY, "true"\)/.test(component),
  "勾选忽略后没有写入 localStorage（下次启动还会弹）",
);
expect(
  store.includes('const ONBOARDING_OPT_OUT_KEY = "onboardingOptOut"'),
  "store 未定义忽略键",
);
expect(
  store.includes('onboardingOpen: localStorage.getItem(ONBOARDING_OPT_OUT_KEY) !== "true"'),
  "启动判定没有按「忽略」开关走（默认应当每次都展示）",
);

// ── 4. 手动入口：忽略后仍能打开 ──
expect(
  settings.includes('id="rewatch-onboarding-button"') && settings.includes("replayOnboarding"),
  "设置页缺少手动重新打开的入口",
);
expect(
  component.includes("重新观看新手引导"),
  "欢迎页没有提示手动入口在哪",
);

// ── 5. 样式齐备 ──
for (const cls of [".onboarding-live", ".onboarding-groups", ".onboarding-pill", ".onboarding-optout"]) {
  expect(css.includes(cls), `缺少欢迎页样式 ${cls}`);
}

if (problems.length) {
  for (const p of problems) console.error(`✗ ${p}`);
  process.exit(1);
}
console.log("✓ 欢迎页：功能目录动态生成、状态实时、可忽略且可从设置重新打开");