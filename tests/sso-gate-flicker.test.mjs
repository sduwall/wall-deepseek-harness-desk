// 启动登录门闪烁回归：call 必须是稳定引用，SsoGate 不得在已判定后把界面拉回「检查中」。
//
// 背景：HarnessProvider 每次渲染都重建 call 函数时，多个 useEffect([call]) 会随
// 状态轮询（每 2.5s 一次）反复重跑；SsoGate 的 bootstrap() 首行 setPhase("checking")
// 会让整个界面在「检查中 / 已登录」之间来回闪——用户看到的就是登录页一闪一闪。
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = dirname(dirname(fileURLToPath(import.meta.url)));
const read = (...p) => readFileSync(join(root, ...p), "utf8");

const store = read("src", "store.tsx");
const gate = read("src", "components", "SsoGate.tsx");

const problems = [];
const expect = (condition, message) => { if (!condition) problems.push(message); };

// ── 1. call 必须由 useCallback 包裹且依赖为空，身份在整个生命周期内稳定 ──
expect(
  /const call = useCallback\(/.test(store),
  "store.tsx 的 call 必须是 useCallback 包裹的稳定引用，否则依赖 [call] 的副作用会反复重跑",
);
expect(
  /const call = useCallback\([\s\S]*?\[\][\s\S]*?\);/.test(store),
  "call 的 useCallback 依赖数组必须为空，才能保证引用恒定",
);

// ── 2. SsoGate 不得无条件 setPhase("checking")，否则每次重新判定都会闪一下 ──
expect(
  !/^\s*setPhase\("checking"\);/m.test(gate),
  "SsoGate 不得无条件 setPhase(\"checking\")，重新判定时会把已就绪界面拉回检查态",
);

// ── 3. 重新判定必须有并发保护：只有最后一次结果能改写 phase ──
expect(
  /requestSeq/.test(gate),
  "SsoGate 缺少并发判定保护（requestSeq），交叉请求会让 phase 来回跳",
);

// ── 4. 退出登录后仍要能弹回登录门 ──
expect(
  gate.includes("sso-state-changed"),
  "SsoGate 必须监听 sso-state-changed 以便退出登录后立即弹回登录页",
);

if (problems.length) {
  for (const p of problems) console.error(`✗ ${p}`);
  process.exit(1);
}
console.log("✓ 启动登录门不会因 call 引用不稳定而闪烁");
