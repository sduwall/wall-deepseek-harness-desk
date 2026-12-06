// 对话工作目录失效的处理方案回归。
//
// 线上问题：dsh 的 workspace.json 里记着旧路径，仓库搬家后目录不存在，
// 每轮对话都报 `working-directory: directory does not exist`，用户只看得到英文报错。
//
// 锁定的四件事：
//   1) 后端能读出「哪些工作区目录不存在」，且结构变化时不 panic；
//   2) 修复只改路径：备份 workspace.json，并把会话缓存里的旧 cwd 一起换掉
//      （否则老会话继续按旧 cwd 跑，提示修好了但对话还是失败）；
//   3) 前端给出可执行方案：同名目录一键候选 + 手动填路径，文案要讲清后果；
//   4) 命令登记齐全：lib.rs / build.rs / capabilities，漏一项运行时直接被 ACL 拒。
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = dirname(dirname(fileURLToPath(import.meta.url)));
const read = (...p) => readFileSync(join(root, ...p), "utf8");

const component = read("src", "components", "ProjectDirNotice.tsx");
const app = read("src", "App.tsx");
const css = read("public", "styles.css");
const rust = read("src-tauri", "src", "project_dir.rs");
const lib = read("src-tauri", "src", "lib.rs");
const manifest = read("src-tauri", "build.rs");
const caps = read("src-tauri", "capabilities", "default.json");

const problems = [];
const expect = (condition, message) => { if (!condition) problems.push(message); };

// ── 1. 后端：能判定失效目录，且不因 dsh 改结构而崩 ──
expect(
  rust.includes("pub(crate) fn project_dir_status"),
  "缺少 project_dir_status（前端无法得知哪些工作区目录失效）",
);
expect(
  rust.includes("exists: Path::new(&path).is_dir()"),
  "工作区是否可用必须按「目录是否存在」判定",
);
expect(
  rust.includes("fn collect_workspaces") && rust.includes("else {\n        return out;"),
  "workspace.json 结构异常时应返回空列表而不是 panic",
);

// ── 2. 修复：先备份、只改路径、同步会话 cwd ──
expect(
  rust.includes("workspace.json.bak"),
  "修复前必须备份 workspace.json（改写 dsh 状态要可回滚）",
);
expect(
  /fs::copy\(&storage, &backup\)/.test(rust),
  "备份必须是真实文件复制，不能只在内存里留一份",
);
expect(
  rust.includes("fn rewrite_session_caches") && rust.includes("session_projcache.json"),
  "修复时必须同步会话缓存里的旧 cwd，否则老会话仍按旧路径跑",
);
expect(
  rust.includes("escaped_path"),
  "会话缓存里路径是 JSON 转义过的，必须按转义形态匹配才能命中",
);
expect(
  rust.includes("if !target.is_dir()"),
  "修复前必须校验新路径确实是目录，避免把工作区指到不存在的路径",
);

// ── 3. 前端：候选 + 手填 + 讲清后果 ──
expect(
  component.includes('call("project_dir_status")'),
  "提示卡未读取工作目录状态",
);
expect(
  component.includes('call("project_dir_candidates"'),
  "提示卡未探测同名目录候选（用户得自己翻目录）",
);
expect(
  component.includes('call("project_dir_repair"'),
  "提示卡没有调用修复命令",
);
expect(
  component.includes("新路径") && component.includes("使用此路径"),
  "缺少手动填写新路径的入口",
);
expect(
  component.includes("working-directory: directory does not exist"),
  "文案未点明用户看到的英文报错，用户无法把提示和报错对上",
);
expect(
  component.includes("稍后处理"),
  "提示卡必须可关闭（不能强制挡住主界面）",
);
expect(
  app.includes("<ProjectDirNotice />"),
  "App 未挂载工作目录提示卡",
);
expect(
  app.includes("{panelOpen ? null : <ProjectDirNotice />}"),
  "全屏面板打开时应隐藏提示卡，避免与面板按钮叠在一起",
);
for (const cls of [".project-dir-card", ".project-dir-candidate", ".project-dir-manual"]) {
  expect(css.includes(cls), `缺少工作目录提示卡样式 ${cls}`);
}

// ── 4. 命令登记齐全 ──
for (const cmd of ["project_dir_status", "project_dir_candidates", "project_dir_repair"]) {
  expect(lib.includes(`project_dir::${cmd}`), `lib.rs 未注册 ${cmd}`);
  expect(manifest.includes(`"${cmd}"`), `build.rs AppManifest 未声明 ${cmd}`);
  expect(
    caps.includes(`"allow-${cmd.replace(/_/g, "-")}"`),
    `capabilities/default.json 未放行 allow-${cmd.replace(/_/g, "-")}`,
  );
}

if (problems.length) {
  for (const p of problems) console.error(`✗ ${p}`);
  process.exit(1);
}
console.log("✓ 工作目录失效：能定位、能给候选、能修复并同步会话 cwd，命令登记齐全");