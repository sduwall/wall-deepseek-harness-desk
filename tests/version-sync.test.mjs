// 版本号必须在五处声明保持一致：UI 显示、更新检测、安装包元数据各读一处，
// README 顶部面向用户展示。真正的同步逻辑在 scripts/set-version.mjs，
// 这里调用它的只读检查模式，避免重复维护正则。
import assert from "assert";
import { execFileSync } from "node:child_process";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = dirname(dirname(fileURLToPath(import.meta.url)));
const script = join(root, "scripts", "set-version.mjs");

// 脚本在版本不一致时以非零码退出，execFileSync 会直接抛错使本测试失败。
const out = execFileSync(process.execPath, [script], { encoding: "utf8" });
assert.match(out, /五处版本一致/, "五处版本声明必须一致");
console.log(out.trim());
