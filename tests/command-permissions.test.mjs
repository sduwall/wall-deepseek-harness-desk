import assert from "assert";
import { readFileSync, readdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = dirname(dirname(fileURLToPath(import.meta.url)));
const lib = readFileSync(join(root, "src-tauri", "src", "lib.rs"), "utf8");
const build = readFileSync(join(root, "src-tauri", "build.rs"), "utf8");

// 汇总所有 capability 文件里的权限（当前只有 default.json，读目录防止将来新增文件漏检）。
const capabilityDir = join(root, "src-tauri", "capabilities");
const allowed = readdirSync(capabilityDir)
  .filter((name) => name.endsWith(".json"))
  .flatMap((name) => JSON.parse(readFileSync(join(capabilityDir, name), "utf8")).permissions)
  .filter((permission) => typeof permission === "string" && permission.startsWith("allow-"));

// lib.rs 的 generate_handler![ module::command, ... ]：实际注册给前端的命令。
const handlerBlock = lib.match(/generate_handler!\[([\s\S]*?)\]/);
assert.ok(handlerBlock, "lib.rs must register commands via tauri::generate_handler!");
const registered = [...handlerBlock[1].matchAll(/([a-z_][a-z0-9_]*)::([a-z_][a-z0-9_]*)/g)].map(
  (match) => match[2],
);
assert.ok(registered.length > 0, "generate_handler must register at least one command");

// build.rs 的 AppManifest::commands(&[ ... ])：tauri-build 依据它自动生成
// allow-<command> / deny-<command> 权限（命令名 snake_case，权限标识用连字符）。
const commandBlock = build.match(/\.commands\(&\[([\s\S]*?)\]\)/);
assert.ok(commandBlock, "build.rs must declare AppManifest commands");
const declared = [...commandBlock[1].matchAll(/"([a-z_][a-z0-9_]*)"/g)].map((match) => match[1]);

// 1. 注册的每个命令都必须：在 build.rs 声明（否则不生成 ACL 权限）+ 在
//    capabilities 放行。缺任何一项，前端 invoke 都会在运行时被 ACL 拒绝。
//    历史上 get_update_source_config / save_update_source_provider 就因漏登记，
//    导致更新设置页误显"尚未配置更新源"。
for (const command of registered) {
  assert.ok(
    declared.includes(command),
    `${command} is registered in generate_handler but missing from build.rs AppManifest commands`,
  );
  const permission = `allow-${command.replace(/_/g, "-")}`;
  assert.ok(
    allowed.includes(permission),
    `${command} is not permitted: add "${permission}" to src-tauri/capabilities/*.json`,
  );
}

// 2. capabilities 里的 allow-* 必须对应真实命令，防止拼写错误静默失效。
for (const permission of allowed) {
  const command = permission.slice("allow-".length).replace(/-/g, "_");
  assert.ok(
    declared.includes(command),
    `${permission} does not match any command declared in build.rs (typo or stale permission?)`,
  );
}

// 3. 前端写死的命令名必须真实存在。上面的检查只覆盖"Rust 侧登记 → ACL 放行"，
//    抓不到"前端 invoke 了一个 Rust 根本没注册的名字"（或改名后前端没跟上）。
//    这种错误同样在运行时表现为 not allowed / Command not found，且常被 catch 吞掉。
const walk = (dir) =>
  readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    if (entry.name === "node_modules" || entry.name.startsWith(".")) return [];
    const fullPath = join(dir, entry.name);
    if (entry.isDirectory()) return walk(fullPath);
    return /\.(ts|tsx|js|jsx)$/.test(entry.name) ? [fullPath] : [];
  });

const frontendFiles = walk(join(root, "src"));
const usedCommands = new Map();
for (const file of frontendFiles) {
  const source = readFileSync(file, "utf8");
  // 同时覆盖 invoke("x") 与 store 里的通用分发器 call("x")。
  for (const match of source.matchAll(/(?:invoke|\bcall)\s*(?:<[^>]*>)?\s*\(\s*["'`]([a-z][a-z0-9_]*)["'`]/g)) {
    if (!usedCommands.has(match[1])) usedCommands.set(match[1], new Set());
    usedCommands.get(match[1]).add(file.slice(root.length + 1));
  }
}

for (const [command, files] of usedCommands) {
  assert.ok(
    registered.includes(command),
    `frontend invokes "${command}" (${[...files].join(", ")}) but it is not registered in generate_handler`,
  );
}

console.log(
  `✓ ${registered.length} tauri commands are declared in build.rs and permitted in capabilities` +
    `; ${usedCommands.size} frontend command names all registered`,
);
