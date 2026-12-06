// 子进程不得弹黑框：Windows GUI 进程拉起控制台程序时，系统会给子进程新建一个
// 可见的控制台窗口（命令跑完窗口消失，表现为"进去时闪一下黑框"）。
//
// 唯一正确做法是创建时就带 CREATE_NO_WINDOW，所以本仓约定：
//   * 一律用 util::hidden_command(...)，不直接写 Command::new(...)；
//   * hidden_command 必须设置 creation_flags(CREATE_NO_WINDOW)。
import { readFileSync, readdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = dirname(dirname(fileURLToPath(import.meta.url)));
const srcDir = join(root, "src-tauri", "src");
const utilPath = join(srcDir, "util.rs");

const problems = [];
const expect = (condition, message) => { if (!condition) problems.push(message); };

const files = readdirSync(srcDir).filter((name) => name.endsWith(".rs"));
for (const name of files) {
  const lines = readFileSync(join(srcDir, name), "utf8").split(/\r?\n/);
  lines.forEach((line, index) => {
    if (line.trimStart().startsWith("//")) return;
    if (!line.includes("Command::new(")) return;
    // util.rs 里那处是 hidden_command 自己的实现，允许出现。
    if (name === "util.rs") return;
    problems.push(`${name}:${index + 1} 直接用了 Command::new，会闪控制台窗口：${line.trim()}`);
  });
}

const util = readFileSync(utilPath, "utf8");
expect(
  util.includes("pub(crate) fn hidden_command("),
  "util.rs 缺少统一的 hidden_command 入口",
);
expect(
  /#\[cfg\(windows\)\][\s\S]*?creation_flags\(CREATE_NO_WINDOW\)/.test(util),
  "hidden_command 未在 Windows 下设置 CREATE_NO_WINDOW",
);
expect(
  util.includes("0x0800_0000"),
  "CREATE_NO_WINDOW 的取值应为 0x0800_0000",
);

// 隐藏窗口的实现必须落在真正的 Command::new 上：
// util.rs 里只允许有这一处裸调用；批量替换曾把它换成 hidden_command 自身，
// 造成无限递归（rustc 只给 warning，运行时一调就栈溢出）。
const rawCalls = util.split("\n").filter((line) => !line.trimStart().startsWith("//") && line.includes("Command::new("));
expect(rawCalls.length === 1, `util.rs 应只有 hidden_command 里的一处 Command::new，实际 ${rawCalls.length} 处`);
const bodyStart = util.indexOf("pub(crate) fn hidden_command(");
const bodyFromSignature = util.indexOf("\n", bodyStart);
const body = util.slice(bodyFromSignature, util.indexOf("\n}", bodyFromSignature));
expect(body.includes("Command::new(program)"), "hidden_command 没有真正创建 Command");
expect(
  !body.replace("Command::new(program)", "").includes("hidden_command("),
  "hidden_command 内部又调用了 hidden_command（无限递归）",
);

if (problems.length) {
  for (const p of problems) console.error(`✗ ${p}`);
  process.exit(1);
}
console.log(`✓ 子进程：${files.length} 个源文件均通过 hidden_command 创建，Windows 下不再弹黑框`);