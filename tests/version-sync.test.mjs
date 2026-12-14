// 版本号必须在所有声明 / 展示 / 上报 / 夹具位置保持一致。
// 真正的同步逻辑在 scripts/set-version.mjs（只读检查模式），这里调用它，
// 避免在测试里重复维护一份正则；同时断言关键位置都被脚本覆盖，防止新增硬编码点漏网。
import assert from "assert";
import { execFileSync } from "node:child_process";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = dirname(dirname(fileURLToPath(import.meta.url)));
const script = join(root, "scripts", "set-version.mjs");

// 脚本在版本不一致或有位置未匹配时以非零码退出，execFileSync 会直接抛错使本测试失败。
const out = execFileSync(process.execPath, [script], { encoding: "utf8" });

assert.match(out, /版本声明一致/, "所有版本位置必须一致");

// 这些文件是版本同步的最小覆盖集合；新增版本位置时应同时更新 set-version.mjs 与本断言。
for (const needle of [
  "package.json",
  "tauri.conf.json",
  "Cargo.toml",
  "Cargo.lock",
  "README.md",
  "README.en.md",
  "catalogSync.ts",
  "update.rs",
]) {
  assert.ok(out.includes(needle), `版本同步脚本应覆盖 ${needle}`);
}

console.log(out.trim());
