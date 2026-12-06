// 内置 dsh 的版本兼容性契约：只能装兼容区间内的版本，且把口径讲给用户。
//
// 线上风险：`resolve_bundled_dsh_version` 从 npm 取「最新」（latest/next 取较新者），
// 上游一旦把 0.3.x 推到 latest / next，客户端就会自动装一个自己驱动不起来的 dsh；
// 用户看到的只是「装完了但 Harness 起来了又挂」。所以：
//   1. 版本选择必须在客户端维护的兼容区间内进行；
//   2. 安装/更新两条路径都要校验，不能只靠界面拦；
//   3. 区间与「为什么跳过了更新的版本」要显示在安装按钮旁边。
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = dirname(dirname(fileURLToPath(import.meta.url)));
const read = (...p) => readFileSync(join(root, ...p), "utf8");

const configRs = read("src-tauri", "src", "config.rs");
const versionRs = read("src-tauri", "src", "version.rs");
const updateRs = read("src-tauri", "src", "update.rs");
const runtimeRs = read("src-tauri", "src", "runtime.rs");
const modelsRs = read("src-tauri", "src", "models.rs");
const types = read("src", "types.ts");
const settings = read("src", "components", "SettingsPanel.tsx");
const i18n = read("src", "i18n.js");
const styles = read("public", "styles.css");

const problems = [];
const expect = (ok, msg) => { if (!ok) problems.push(msg); };

// ── 1. 兼容区间有明确、集中的定义 ──
for (const name of [
  "DSH_COMPATIBLE_MAJOR",
  "DSH_COMPATIBLE_MINOR",
  "DSH_COMPATIBLE_MIN",
  "DSH_COMPATIBLE_LINE",
]) {
  expect(
    new RegExp(`const ${name}: `).test(configRs),
    `config.rs 缺少兼容区间常量 ${name}：区间口径必须集中定义，不能散落在各处`,
  );
}
// 兜底常量必须落在区间内，否则「npm 查不到」时会装出区间外的版本
const fallback = configRs.match(/DSH_VERSION: &str = "([^"]+)"/)?.[1] || "";
const min = configRs.match(/DSH_COMPATIBLE_MIN: &str = "([^"]+)"/)?.[1] || "";
expect(Boolean(fallback && min), "未能从 config.rs 解析出 DSH_VERSION / DSH_COMPATIBLE_MIN");
expect(
  fallback.startsWith("0.2.") && fallback.localeCompare(min, undefined, { numeric: true }) >= 0,
  `DSH_VERSION（${fallback}）必须落在兼容区间内且不低于下界 ${min}`,
);

// ── 2. 判定函数存在，并且是「主次版本 + 下界」的口径 ──
expect(
  versionRs.includes("fn is_compatible_dsh_version("),
  "version.rs 缺少 is_compatible_dsh_version：没有统一的兼容判定入口",
);
expect(
  /fn is_compatible_dsh_version[\s\S]{0,600}DSH_COMPATIBLE_MAJOR/.test(versionRs) &&
    /fn is_compatible_dsh_version[\s\S]{0,600}DSH_COMPATIBLE_MINOR/.test(versionRs) &&
    /fn is_compatible_dsh_version[\s\S]{0,600}DSH_COMPATIBLE_MIN/.test(versionRs),
  "is_compatible_dsh_version 没有按「主次版本相同 + 不低于下界」判定",
);
expect(
  versionRs.includes("fn newest_compatible_dsh_version<"),
  "version.rs 缺少 newest_compatible_dsh_version：挑版本时没有兼容过滤",
);

// ── 3. 版本清单来自 npm 的 versions，而不是只信 dist-tags ──
expect(
  /struct NpmMetadata[\s\S]{0,400}versions: serde_json::Map/.test(updateRs),
  "NpmMetadata 没有解析 versions：只信 latest/next 无法判断「有没有区间内的版本」",
);
expect(
  updateRs.includes("application/vnd.npm.install-v1+json"),
  "请求 npm 元数据时应使用精简文档，全量文档带着每版文件清单，响应大出两个数量级",
);
expect(
  /fn published_dsh_versions[\s\S]{0,900}is_safe_package_version/.test(updateRs),
  "published_dsh_versions 没有过滤非法版本号",
);

// ── 4. 安装路径只选兼容版本，并在进度里讲清楚 ──
expect(
  updateRs.includes("fn resolve_bundled_dsh_target("),
  "缺少 resolve_bundled_dsh_target：安装内置 dsh 仍在直接取 npm 最新版",
);
expect(
  /fn resolve_bundled_dsh_target[\s\S]{0,1200}newest_compatible_dsh_version/.test(updateRs),
  "resolve_bundled_dsh_target 没有用兼容过滤挑版本",
);
expect(
  runtimeRs.includes("let target = resolve_bundled_dsh_target()"),
  "install_runtime_inner 没有使用兼容过滤后的目标版本",
);
expect(
  /let target = resolve_bundled_dsh_target\(\)[\s\S]{0,600}is_compatible_dsh_version/.test(runtimeRs),
  "install_runtime_inner 缺少最后一道兼容校验：兜底常量被改坏也会照装",
);
expect(
  runtimeRs.includes("skipped_incompatible"),
  "安装进度没有告知「npm 上有更新版本但超出兼容区间」，用户会以为装的是最新版",
);

// ── 5. 更新路径同样要拦，不能只靠界面 ──
const installUpdate = updateRs.slice(updateRs.indexOf("async fn install_dsh_update_inner"));
expect(
  /is_safe_package_version\(&version\)[\s\S]{0,500}is_compatible_dsh_version\(&version\)/.test(installUpdate),
  "install_dsh_update_inner 没有校验兼容区间：旧界面或手改参数能装进区间外版本",
);
expect(
  /install_dsh_update_inner[\s\S]{0,600}不在\{\}内，已取消安装/.test(installUpdate) ||
    installUpdate.includes("已取消安装"),
  "安装区间外版本时没有明确的「已取消安装」提示",
);
expect(
  /fn check_dsh_update_inner[\s\S]{0,2500}newest_compatible_dsh_version/.test(updateRs),
  "check_dsh_update_inner 仍拿 npm 最新版比较：会把 0.3.x 报成「该升级了」",
);

// ── 6. 兼容区间要能到前端（用户点安装前就能看到） ──
expect(
  modelsRs.includes("bundled_compatible_line: Option<String>"),
  "RuntimeStatus 没有下发兼容区间（bundled_compatible_line）",
);
expect(
  modelsRs.includes("bundled_compatible_min: Option<String>"),
  "RuntimeStatus 没有下发兼容下界（bundled_compatible_min）",
);
expect(
  runtimeRs.includes("DSH_COMPATIBLE_LINE.to_string()"),
  "runtime_status_snapshot 没有填充兼容区间",
);
expect(
  types.includes("bundled_compatible_line?: string | null") &&
    types.includes("bundled_compatible_min?: string | null"),
  "前端类型缺少兼容区间字段",
);

// ── 7. 界面：安装按钮旁边就有口径说明 ──
expect(
  settings.includes('id="dsh-compat-note"'),
  "更新页缺少兼容区间说明（dsh-compat-note）",
);
expect(
  /install-bundled-dsh-button[\s\S]{0,1600}dsh-compat-note/.test(settings),
  "兼容区间说明必须紧跟安装按钮，不能只在别处出现",
);
expect(
  /dsh-compat-note[\s\S]{0,400}t\("updates\.dshCompatNote"/.test(settings),
  "兼容区间说明没有取 i18n 文案",
);
expect(
  /\.dsh-compat-note\s*\{[^}]*margin:\s*8px/.test(styles),
  "缺少 .dsh-compat-note 样式；沿用 setting-note 的负上边距会被 settings-group 的 overflow 裁掉",
);

// ── 8. 文案：中英各一条，且带 {line} / {min} 占位 ──
for (const key of ["updates.dshCompatNote"]) {
  const hits = i18n.split(`"${key}"`).length - 1;
  expect(hits === 2, `i18n 键 ${key} 出现 ${hits} 次（中英各一，应为 2）`);
}
const notes = i18n.split('\n').filter((line) => line.includes('"updates.dshCompatNote"'));
expect(
  notes.length === 2 && notes.every((line) => line.includes("{line}") && line.includes("{min}")),
  "兼容区间文案缺少 {line} / {min} 占位，版本口径写死在文案里会与常量漂移",
);

if (problems.length) {
  for (const p of problems) console.error(`✗ ${p}`);
  process.exit(1);
}
console.log("✓ 内置 dsh 版本兼容：只装兼容区间内的版本，安装/更新双校验，口径写在按钮旁");