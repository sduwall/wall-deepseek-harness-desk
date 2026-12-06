// dsh 来源标注契约：「当前版本」可能是系统 PATH / DSH_BIN 里的 dsh，
// 页面必须标出来源，否则用户会把它当成内置 dsh（线上截图即为此）。
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = dirname(dirname(fileURLToPath(import.meta.url)));
const read = (...p) => readFileSync(join(root, ...p), "utf8");

const settings = read("src", "components", "SettingsPanel.tsx");
const css = read("public", "styles.css");

const problems = [];
const expect = (condition, message) => { if (!condition) problems.push(message); };

// ── 1. 统一的来源标签函数：三种来源 + 未检出 ──
expect(
  settings.includes("function dshSourceTag("),
  "缺少 dshSourceTag：来源没有统一口径，各处会各写一套",
);
for (const source of ['source === "bundled"', 'source === "system"', 'source === "custom"']) {
  expect(settings.includes(source), `来源标签未覆盖 ${source}`);
}
expect(
  settings.includes('en ? "system PATH" : "系统 PATH"'),
  "系统 dsh 必须显式写成「系统 PATH」，不能含糊成「内置」",
);

// ── 2. 更新页：当前版本标来源，且非内置时给出说明 ──
expect(
  settings.includes("const usingNonBundled = state.runtime?.available === true && runtimeSource !== \"bundled\""),
  "没有判定「当前生效的 dsh 不是内置」，提示会漏",
);
expect(
  settings.includes('id="dsh-source-note"'),
  "非内置时缺少来源说明块",
);
expect(
  settings.includes("内置 dsh 尚未安装") &&
    settings.includes("不改动你现在用的这一份") &&
    settings.includes("也不会写系统 PATH"),
  "说明块没有讲清「只作用于内置 dsh，不动系统那份、不写 PATH」",
);
expect(
  settings.includes("当前生效版本") && settings.includes("Effective version"),
  "「当前版本」标签没有改成「当前生效版本」，仍会被读成内置版本",
);
expect(
  settings.includes('id="dsh-current-source"'),
  "当前生效版本旁没有来源徽标",
);
// 徽标必须独立成行：塞进 .setting-info-grid strong 会被 nowrap + ellipsis 裁成
// 「系统 PA…」，用户看不到全部信息（线上截图即为此）。
const cell = settings.slice(settings.indexOf('"Effective version"'), settings.indexOf('id="dsh-current-source"'));
expect(
  cell.includes("</strong>") &&
    (cell.match(/<strong/g) || []).length === (cell.match(/<\/strong>/g) || []).length,
  "来源徽标被放在了 strong 里，会被省略号截断",
);

// ── 3. Harness 页的版本同样标来源，同样不能被 strong 裁掉 ──
expect(
  /t\("harness\.version"\)[\s\S]{0,160}<\/strong>[\s\S]{0,200}dshSourceTag\(state\.runtime\?\.source/.test(settings),
  "Harness 页的「版本」没有在 strong 之外标出来源",
);

// ── 4. 样式 ──
for (const cls of [".dsh-source-tag", ".update-source-note"]) {
  expect(css.includes(cls), `缺少来源标注样式 ${cls}`);
}
// 说明块不能沿用 setting-note 的负上边距，否则会被卡片压住（历史缺陷）。
const noteBlock = css.slice(css.indexOf(".update-source-note {"), css.indexOf("}", css.indexOf(".update-source-note {")));
expect(noteBlock.includes("margin: 0 3px 10px"), ".update-source-note 需覆盖 setting-note 的负上边距");

const tagBlock = css.slice(css.indexOf(".dsh-source-tag {"), css.indexOf("}", css.indexOf(".dsh-source-tag {")));
expect(tagBlock.includes("align-self: flex-start"), "徽标需独立成行（align-self: flex-start），否则会被拉伸/裁切");
expect(!tagBlock.includes("margin-left: 6px"), "徽标不再是行内后缀，不应保留 margin-left");

if (problems.length) {
  for (const p of problems) console.error(`✗ ${p}`);
  process.exit(1);
}
console.log("✓ dsh 来源：非内置时明确标为「系统 PATH / DSH_BIN」，并说明只影响内置 dsh");