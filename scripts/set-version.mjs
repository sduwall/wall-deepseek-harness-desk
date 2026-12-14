#!/usr/bin/env node
// 版本号唯一入口：一条命令同步五处声明，并校验一致性。
//
//   node scripts/set-version.mjs            只检查、不修改（可放进 CI / 测试）
//   node scripts/set-version.mjs 0.0.7     统一设置为 0.0.7
//   pnpm version:set 0.0.7                 同上（走 package.json 的 script）
//
// 为什么是五处：
//   - src-tauri/Cargo.toml    Rust 侧真源，env!("CARGO_PKG_VERSION") → APP_VERSION
//   - src-tauri/Cargo.lock    Cargo 自动生成的镜像，必须与 Cargo.toml 一致
//   - src-tauri/tauri.conf.json  Tauri CLI / 安装包元数据 / 前端 getVersion()
//   - package.json            npm 元数据（private 包，本项目无运行时引用）
//   - README.md               顶部面向用户的「当前版本」展示
// 只做文本替换，不重排 JSON/TOML 格式，也不改变构建与 CI 行为。

import { readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = dirname(dirname(fileURLToPath(import.meta.url)));

// 每条正则约定：捕获组 1 = 前缀，2 = 版本号，3 = 后缀。
// 用锚定的窄匹配，避免误伤 Cargo.lock 里其它依赖包的 version 行，
// 也避免误伤 README 正文里的 dsh / Node 版本示例。
const SOURCES = [
  { file: "package.json", re: /("version"\s*:\s*")([^"]+)(")/ },
  { file: "src-tauri/tauri.conf.json", re: /("version"\s*:\s*")([^"]+)(")/ },
  { file: "src-tauri/Cargo.toml", re: /^(version\s*=\s*")([^"]+)(")/m },
  {
    file: "src-tauri/Cargo.lock",
    re: /(\[\[package\]\]\r?\nname = "wall-deepseek-harness-desk"\r?\nversion = ")([^"]+)(")/,
  },
  {
    file: "README.md",
    re: /(当前版本：)(\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?)(。)/,
  },
];

const SEMVER = /^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?$/;

function load() {
  return SOURCES.map((s) => ({
    ...s,
    text: readFileSync(join(root, s.file), "utf8"),
  }));
}

function versionOf(entry) {
  const m = entry.text.match(entry.re);
  return m ? m[2] : null;
}

function report(entries, title) {
  console.log(title);
  for (const e of entries) {
    console.log(`  ${e.file.padEnd(30)} ${versionOf(e) ?? "<未找到版本声明>"}`);
  }
}

const current = load();
const versions = current.map(versionOf);

// 无参数 = 只读一致性检查。
if (!process.argv[2]) {
  report(current, "当前版本声明：");
  if (versions.some((v) => v === null) || new Set(versions).size !== 1) {
    console.error("✗ 版本声明不一致，请运行：node scripts/set-version.mjs <semver>");
    process.exit(1);
  }
  console.log(`✓ 五处版本一致：${versions[0]}`);
  process.exit(0);
}

const target = process.argv[2];
if (!SEMVER.test(target)) {
  console.error(`✗ 非法版本号：${target}（需要 semver，例如 0.0.7）`);
  process.exit(1);
}
if (versions.some((v) => v === null)) {
  console.error("✗ 有文件的版本声明未匹配到，请检查 scripts/set-version.mjs 的正则");
  process.exit(1);
}

// 先全部算好再写，避免中途失败留下半改状态。
const next = current.map((e) => ({
  ...e,
  nextText: e.text.replace(e.re, (_all, prefix, _old, suffix) => prefix + target + suffix),
}));

let changed = 0;
for (const e of next) {
  if (e.nextText !== e.text) {
    writeFileSync(join(root, e.file), e.nextText);
    changed += 1;
  }
}

const after = load();
if (after.some((e) => versionOf(e) !== target)) {
  report(after, "写入后的版本声明：");
  console.error(`✗ 校验失败：期望五处全部为 ${target}`);
  process.exit(1);
}
report(after, changed ? `已同步 ${changed} 个文件 → ${target}` : `版本已是 ${target}，无需写入`);
console.log(`✓ 五处版本一致：${target}`);
