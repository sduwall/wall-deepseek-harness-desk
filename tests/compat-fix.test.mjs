// 版本修正工单契约回归：
// 1) 两条上报链路都在（配方导入 / 工作台启动跳过插件）；
// 2) 客户端只上报、不写公共配置，撤回按钮只在 PENDING 出现；
// 3) 新增的两个命令必须在 Rust 注册 + build.rs 声明 + capabilities 放行（由
//    command-permissions.test.mjs 统一兜底，这里只钉住命令名与参数）。
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = dirname(dirname(fileURLToPath(import.meta.url)));
const read = (...p) => readFileSync(join(root, ...p), "utf8");

const compatRs = read("src-tauri", "src", "compat.rs");
const dshRs = read("src-tauri", "src", "dsh.rs");
const cloudRs = read("src-tauri", "src", "cloud.rs");
const api = read("src", "lib", "compatFix.ts");
const notice = read("src", "components", "CompatFixNotice.tsx");
const recipes = read("src", "components", "RecipesPanel.tsx");
const workspace = read("src", "components", "WorkspacePanel.tsx");

const problems = [];
const expect = (condition, message) => { if (!condition) problems.push(message); };

// ── 1. Rust：两条上报链路 ──
expect(compatRs.includes("fn parse_skipped_bundles"), "compat.rs 缺少「跳过插件包」解析");
expect(compatRs.includes("skipping profile bundle"), "未识别 dsh 的 skipping profile bundle 行");
expect(
  compatRs.includes("pub(crate) async fn report_workspace_incompatibility"),
  "compat.rs 缺少工作台（WORKSPACE）上报入口",
);
expect(compatRs.includes('"WORKSPACE"'), "工作台上报未使用 WORKSPACE 目标类型");
expect(
  /report_workspace_incompatibility\(&app, &stderr, &profile, &workspace\)/.test(dshRs),
  "dsh.rs 启动流程未接工作台上报",
);
expect(
  (dshRs.match(/spawn_workspace_compat_report\(app, state, &profile\)/g) ?? []).length >= 2,
  "dsh.rs 应在「启动就绪」和「启动即退出」两处都尝试上报",
);
// 只在启用工作台时上报，普通 profile 模式不重复开单（配方链路已覆盖）
expect(
  dshRs.includes("if workspace.trim().is_empty()") && dshRs.includes("return;"),
  "缺少「无启用工作台则不上报」的守卫",
);

// ── 2. 云端封装：路径前缀白名单 + clientId ──
expect(cloudRs.includes("cloud_compat_ticket"), "cloud.rs 缺少工单查询封装");
expect(cloudRs.includes("cloud_compat_withdraw"), "cloud.rs 缺少撤单封装");
expect(cloudRs.includes('const PREFIX: &str = "/api/v1/compat/fix-request"'), "版本修正接口缺少路径前缀白名单");
expect(
  /cloud_compat_withdraw[\s\S]{0,1200}\("clientId", client_id\.as_str\(\)\)/.test(cloudRs),
  "撤单请求未带 clientId（后端轨迹要靠它记操作者）",
);

// ── 3. 前端契约 ──
expect(api.includes('invoke<CompatFixTicket | null>("compat_fix_ticket"'), "缺少 compat_fix_ticket 调用");
expect(api.includes('invoke<CompatFixTicket>("compat_fix_withdraw"'), "缺少 compat_fix_withdraw 调用");
expect(api.includes('ticket.status === "PENDING"'), "canWithdrawCompatFix 应只允许 PENDING");
expect(notice.includes("getCompatFixTicket("), "提示条未查询工单状态");
expect(notice.includes("withdrawCompatFix("), "提示条缺少撤单调用");
for (const status of ["PENDING", "APPLIED", "REJECTED", "APPLY_FAILED", "WITHDRAWN", "EXPIRED"]) {
  expect(notice.includes(`case "${status}"`), `提示条缺少状态展示：${status}`);
}
expect(
  recipes.includes('<CompatFixNotice targetType="RECIPE"'),
  "配方导入结果处未展示工单",
);
expect(
  workspace.includes('<CompatFixNotice targetType="WORKSPACE"'),
  "工作台面板未展示工单",
);

// ── 4. 铁律：客户端不上报就不该自己写公共配置 ──
expect(
  !/patch_config|update_recipe_versions|write_shared_config/.test(compatRs),
  "客户端 compat 模块不应直接改写公共配置（写入必须过审核）",
);

if (problems.length) {
  console.error("compat-fix contract FAILED:");
  for (const problem of problems) console.error(`  - ${problem}`);
  process.exit(1);
}
console.log("✓ compat-fix: 配方/工作台双链路上报 + 工单状态展示 + 撤单入口均就位");
