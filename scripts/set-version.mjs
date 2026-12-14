#!/usr/bin/env node
// 版本号唯一入口：一条命令同步所有「版本声明 / 展示 / 上报 / 测试夹具」，并校验一致性。
//
//   node scripts/set-version.mjs            只检查、不修改（可放进 CI / 测试）
//   node scripts/set-version.mjs 0.0.8       统一设置为 0.0.8
//   pnpm version:set 0.0.8                  同上（走 package.json 的 script）
//
// 覆盖位置（同一文件可有多条规则；按文件聚合写入，避免同文件多条规则互相覆盖）：
//   1. package.json                         npm 元数据
//   2. src-tauri/tauri.conf.json            Tauri CLI / 安装包元数据 / 前端 getVersion()
//   3. src-tauri/Cargo.toml                 Rust 真源，env!("CARGO_PKG_VERSION") → APP_VERSION
//   4. src-tauri/Cargo.lock                 Cargo 自动生成的镜像，必须与 Cargo.toml 一致
//   5. README.md                            中文徽章 + 正文「当前版本」
//   6. README.en.md                         英文徽章 + 正文「Current version」
//   7. src/lib/catalogSync.ts               Centrifugo connect 上报的客户端版本
//   8. src-tauri/src/update.rs             更新包文件名测试夹具（同一字面量多处，全局替换）
//
// 不属于当前版本声明、因此不自动同步的位置：
//   - CHANGELOG*.md 里的历史条目（如 ## [0.0.6]）与 compare 链接，发版时人工整理；
//   - SQL 注释、测试里模拟的旧客户端版本、UI 输入占位符（如「如 0.0.6」）。
//
// 只做文本替换，不重排 JSON/TOML 格式，也不改变构建与 CI 行为。

import { readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = dirname(dirname(fileURLToPath(import.meta.url)));

// 供 new RegExp 使用的 semver 片段（注意转义反斜杠）。
const SEMVER_SOURCE = "\\d+\\.\\d+\\.\\d+(?:-[0-9A-Za-z.-]+)?(?:\\+[0-9A-Za-z.-]+)?";

// 每条规则：
//   file   相对仓库根的路径
//   label  报告里展示的位置名称
//   re     捕获组 1 = 前缀，2 = 版本号，3 = 后缀
//   global true 时收集/替换该文件内全部匹配（用于同一字面量出现多次的夹具）
const RULES = [
  { file: "package.json", label: "npm 包版本", re: /("version"\s*:\s*")([^"]+)(")/ },
  { file: "src-tauri/tauri.conf.json", label: "Tauri 配置版本", re: /("version"\s*:\s*")([^"]+)(")/ },
  { file: "src-tauri/Cargo.toml", label: "Cargo 包版本", re: /^(version\s*=\s*")([^"]+)(")/m },
  {
    file: "src-tauri/Cargo.lock",
    label: "Cargo.lock 镜像",
    re: /(\[\[package\]\]\r?\nname = "wall-deepseek-harness-desk"\r?\nversion = ")([^"]+)(")/,
  },
  {
    file: "README.md",
    label: "中文 README 徽章",
    re: new RegExp(`(badge/version-)(${SEMVER_SOURCE})(-[A-Za-z]+\\.svg)`),
  },
  {
    file: "README.md",
    label: "中文 README 当前版本",
    re: new RegExp(`(当前版本：)(${SEMVER_SOURCE})(。)`),
  },
  {
    file: "README.en.md",
    label: "英文 README 徽章",
    re: new RegExp(`(badge/version-)(${SEMVER_SOURCE})(-[A-Za-z]+\\.svg)`),
  },
  {
    file: "README.en.md",
    label: "英文 README 当前版本",
    re: new RegExp(`(Current version: )(${SEMVER_SOURCE})(\\.)`),
  },
  {
    file: "src/lib/catalogSync.ts",
    label: "Centrifugo 上报版本",
    re: /(name:\s*"wall-harness-desk",\s*version:\s*")([^"]+)(")/,
  },
  {
    file: "src-tauri/src/update.rs",
    label: "更新包文件名夹具",
    re: new RegExp(`(WallHarnessDesk-)(${SEMVER_SOURCE})(-setup\\.exe)`, "g"),
    global: true,
  },
];

const SEMVER_STRICT = /^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?$/;

function read(file) {
  return readFileSync(join(root, file), "utf8");
}

// 收集一条规则在文本中的全部版本值。global 规则取所有匹配；普通规则只取第一处。
function collect(text, rule) {
  if (rule.global) {
    const flags = rule.re.flags.includes("g") ? rule.re.flags : `${rule.re.flags}g`;
    const re = new RegExp(rule.re.source, flags);
    return [...text.matchAll(re)].map((m) => m[2]);
  }
  const m = text.match(rule.re);
  return m ? [m[2]] : [];
}

function loadAll() {
  return RULES.map((rule) => {
    const text = read(rule.file);
    return { ...rule, text, values: collect(text, rule) };
  });
}

function report(entries, title) {
  console.log(title);
  for (const e of entries) {
    const values = e.values.length ? e.values.join(", ") : "<未匹配到版本声明>";
    console.log(`  ${e.file}  [${e.label}]  ${values}`);
  }
}

const loaded = loadAll();
const missing = loaded.filter((e) => e.values.length === 0);

// 无参数 = 只读一致性检查。
if (!process.argv[2]) {
  report(loaded, "当前版本声明：");
  if (missing.length) {
    console.error("✗ 有位置未匹配到版本声明，请检查 scripts/set-version.mjs 的正则");
    process.exit(1);
  }
  const expected = loaded[0].values[0];
  const inconsistent = loaded.filter((e) => e.values.some((v) => v !== expected));
  const total = loaded.reduce((n, e) => n + e.values.length, 0);
  if (inconsistent.length || new Set(loaded.flatMap((e) => e.values)).size !== 1) {
    console.error(`✗ 版本声明不一致（基准 ${expected}），请运行：node scripts/set-version.mjs <semver>`);
    process.exit(1);
  }
  console.log(`✓ 全部 ${total} 处版本声明一致：${expected}`);
  process.exit(0);
}

const target = process.argv[2];
if (!SEMVER_STRICT.test(target)) {
  console.error(`✗ 非法版本号：${target}（需要 semver，例如 0.0.8）`);
  process.exit(1);
}
if (missing.length) {
  report(loaded, "当前版本声明：");
  console.error("✗ 有位置未匹配到版本声明，无法安全写入，请检查 scripts/set-version.mjs 的正则");
  process.exit(1);
}

// 先在内存里按文件聚合算好所有替换，再统一写盘，避免中途失败留下半改状态。
const byFile = new Map();
let hits = 0;
for (const rule of RULES) {
  if (!byFile.has(rule.file)) byFile.set(rule.file, read(rule.file));
  let text = byFile.get(rule.file);
  text = text.replace(rule.re, (_all, prefix, _old, suffix) => {
    hits += 1;
    return `${prefix}${target}${suffix}`;
  });
  byFile.set(rule.file, text);
}

let changedFiles = 0;
for (const [file, nextText] of byFile) {
  if (nextText !== read(file)) {
    writeFileSync(join(root, file), nextText);
    changedFiles += 1;
  }
}

// 写后重新读取校验：每个位置都必须匹配且等于目标版本。
const after = loadAll();
const bad = after.filter(
  (e) => e.values.length === 0 || e.values.some((v) => v !== target),
);
report(after, "写入后的版本声明：");
if (bad.length) {
  console.error(`✗ 校验失败：期望所有位置均为 ${target}`);
  process.exit(1);
}
const total = after.reduce((n, e) => n + e.values.length, 0);
if (changedFiles === 0) {
  console.log(`版本已是 ${target}，无需写入。`);
} else {
  console.log(`✓ 已同步 ${changedFiles} 个文件、${hits} 处 → ${target}`);
}
console.log(`✓ 全部 ${total} 处版本声明一致：${target}`);
