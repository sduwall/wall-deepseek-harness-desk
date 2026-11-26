// Langfuse 接入契约：桌面壳注入环境变量 + 插件 patch 挂载 + 设置页入口。
// 这些是可观测链路的接缝，任何一处缺失都会导致「配置了但没 trace」。
import assert from "assert";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const desk = dirname(dirname(fileURLToPath(import.meta.url)));
const plugins = join(desk, "..", "dsh-wall-plugins", "dsh-langfuse");
const read = (p) => readFileSync(p, "utf8");
const check = (cond, msg) => assert.ok(cond, msg);

// 1. Rust：Langfuse 配置模块 + 命令 + 启动注入
const langfuseRs = read(join(desk, "src-tauri", "src", "langfuse.rs"));
check(langfuseRs.includes("pub(crate) fn langfuse_env_vars"), "Rust 必须提供 langfuse_env_vars 注入函数");
for (const varName of ["DSH_PROFILE", "DSH_WORKSPACE_CODE", "DSH_CLIENT_ID"]) {
  check(langfuseRs.includes(`"${varName}"`), `必须注入多租户上下文 ${varName}`);
}
for (const varName of [
  "LANGFUSE_TELEMETRY_MODE",
  "LANGFUSE_HOST",
  "LANGFUSE_PUBLIC_KEY",
  "LANGFUSE_SECRET_KEY",
  "LANGFUSE_INCLUDE_GENERATION_INPUT",
]) {
  check(langfuseRs.includes(`"${varName}"`), `必须注入 Langfuse 配置 ${varName}`);
}
check(langfuseRs.includes("FeedbackOnly"), "必须支持 FEEDBACK_ONLY 模式");
check(langfuseRs.includes("secret_key"), "Secret Key 必须持久化到本地配置");

const dshRs = read(join(desk, "src-tauri", "src", "dsh.rs"));
check(dshRs.includes(".envs(langfuse_vars)"), "spawn_dsh_with_patches 必须注入 langfuse 环境变量");
check(dshRs.includes("crate::cloud::local_client_id(app)"), "clientId 必须取本机统一标识");

// 工作台白名单裁剪必须豁免 Langfuse 遥测后端，否则工作台模式下 trace 静默丢失。
const workspaceRs = read(join(desk, "src-tauri", "src", "workspace.rs"));
check(
  workspaceRs.includes('ENTRY_SESSION_TELEMETRY_LANGFUSE: &str = "session-telemetry-langfuse"'),
  "workspace.rs 必须定义 Langfuse 遥测 entry id 常量"
);
// 常量必须真的进了豁免名单（而不是只定义没用）。
const infraBlock = workspaceRs.slice(
  workspaceRs.indexOf("const INFRASTRUCTURE_ENTRY_IDS"),
  workspaceRs.indexOf("];", workspaceRs.indexOf("const INFRASTRUCTURE_ENTRY_IDS"))
);
check(
  infraBlock.includes("ENTRY_SESSION_TELEMETRY_LANGFUSE"),
  "Langfuse entry 必须加入 INFRASTRUCTURE_ENTRY_IDS 豁免名单"
);

// 2. 插件 fork：适配 0.2.2 + 多租户 metadata
const pkg = JSON.parse(read(join(plugins, "package.json")));
check(pkg.name === "@sduwall/dsh-langfuse", "插件必须改为 @sduwall 命名空间");
check(pkg.peerDependencies["@deepseek-ai/dsh-session-telemetry"] === ">=0.1.7-rc.2", "peer 必须覆盖 0.2.2-rc.5");
check(pkg.dsh?.compatibility?.staticallyVerifiedVersions?.includes("0.2.2-rc.5"), "必须声明 0.2.2-rc.5 已验证");

const patch = read(join(plugins, "cordis.patch.yml"));
check(patch.includes("name: '@sduwall/dsh-langfuse'"), "patch 模块名必须匹配包名，否则运行时加载失败");
check(patch.includes("disabled: true"), "patch 必须禁用官方 session-telemetry-otel 后端");
for (const varName of ["DSH_PROFILE", "DSH_WORKSPACE_CODE", "DSH_CLIENT_ID"]) {
  check(patch.includes(`process.env.${varName}`), `patch 必须读取 ${varName}`);
}

const semconv = read(join(plugins, "src", "semconv.ts"));
for (const attr of [
  "langfuse.trace.metadata.profile",
  "langfuse.trace.metadata.workspace_code",
  "langfuse.trace.metadata.client_id",
  "langfuse.trace.metadata.environment",
  "langfuse.user.id",
]) {
  check(semconv.includes(attr), `semconv 必须定义 ${attr}`);
}

// 3. 前端：设置页入口 + 命令调用
const settings = read(join(desk, "src", "components", "SettingsPanel.tsx"));
check(settings.includes('id: "observability"'), "设置页必须注册 observability tab");
check(settings.includes('tab === "observability"'), "设置页必须渲染 observability tab");
check(settings.includes('call("get_langfuse_config")'), "设置页必须读取 Langfuse 配置");
check(settings.includes('call("set_langfuse_config"'), "设置页必须保存 Langfuse 配置");

const i18n = read(join(desk, "src", "i18n.js"));
check(i18n.includes('"tabs.observability"'), "i18n 必须有 observability 文案");

console.log("Langfuse contract OK: Rust env injection + plugin patch/metadata + settings tab aligned");
