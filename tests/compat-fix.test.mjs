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
const minePanel = read("src", "components", "CompatFixMinePanel.tsx");
const switchChip = read("src", "components", "WorkspaceSwitchChip.tsx");
const uiPolicy = read("src", "lib", "uiPolicy.ts");
const pager = read("src", "components", "Pager.tsx");
const pageSizeHook = read("src", "lib", "usePageSizePolicy.ts");
const capabilityPanel = read("src", "components", "CapabilityAnalyticsPanel.tsx");
const feedbackPanel = read("src", "components", "FeedbackPanel.tsx");
const app = read("src", "App.tsx");
const accountChip = read("src", "components", "AccountChip.tsx");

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

// ── 4. 我的工单汇总：独立入口 + 分页 ──
expect(cloudRs.includes("cloud_compat_mine"), "cloud.rs 缺少本机工单分页查询封装");
expect(
  /const PREFIX: &str = "\/api\/v1\/compat\/fix-request";[\s\S]{0,200}mine\/page/.test(cloudRs),
  "本机工单查询应走 /mine/page（分页），不能一次拉全部",
);
expect(
  compatRs.includes("fn compat_fix_mine"),
  "compat.rs 缺少 compat_fix_mine 命令",
);
expect(
  compatRs.includes("struct CompatFixTicketPage") && compatRs.includes("pub total: i64"),
  "compat.rs 缺少分页结果结构（list/total/page/size）",
);
expect(
  api.includes('invoke<CompatFixTicketPage>("compat_fix_mine"'),
  "前端缺少 compat_fix_mine 调用",
);
expect(
  minePanel.includes("listMyCompatFixTickets(targetPage, targetSize, targetStatus)"),
  "汇总面板未按 page/size/status 拉数据",
);
expect(
  uiPolicy.includes("LOCAL_PAGE_SIZES = [10, 20, 50]") &&
    uiPolicy.includes("LOCAL_DEFAULT_PAGE_SIZE = 10"),
  "分页本地兜底应为候选 10/20/50、默认 10（云端配置可覆盖）",
);
// 统一分页机制：三个分页面板都必须走 usePageSize + 同一个 Pager，不许各自写死档位。
for (const [name, src] of [
  ["工单汇总", minePanel],
  ["能力明细", capabilityPanel],
  ["我的反馈", feedbackPanel],
]) {
  expect(src.includes("usePageSize("), `${name}面板未接入统一分页档位`);
  expect(src.includes("<Pager"), `${name}面板未使用统一分页条`);
  expect(!/PAGE_SIZE\s*=\s*\d+/.test(src), `${name}面板仍硬编码分页大小`);
}
expect(!/size:\s*50/.test(feedbackPanel), "我的反馈仍在用固定 size 拉数据");
expect(
  minePanel.includes('idPrefix="compat-mine"') &&
    pager.includes("${idPrefix}-prev-button") &&
    pager.includes("${idPrefix}-next-button"),
  "统一分页条缺少上一页 / 下一页",
);
expect(
  minePanel.includes("canWithdrawCompatFix(ticket)") && minePanel.includes("withdrawCompatFix(ticket.id)"),
  "汇总面板应只给 PENDING 提供撤单按钮",
);
expect(app.includes("<CompatFixMinePanel />"), "App 未挂载我的工单面板");
expect(
  accountChip.includes("openCompatFixes()"),
  "账号菜单缺少「我的版本修正工单」入口",
);
expect(
  notice.includes("openCompatFixes") && notice.includes("compat-fix-all-"),
  "提示条缺少「查看全部工单」入口",
);
// 面板盖住 iframe 时工作台切换胶囊必须一起隐藏，否则会悬浮在面板上方（实测踩到过）。
expect(
  switchChip.includes("state.compatFixOpen"),
  "工作台切换胶囊未把工单面板算进「覆盖层打开」，会悬在面板上空",
);
// 面板正文需要左右留白，否则文字贴到窗口边缘（实测踩到过）。
expect(
  minePanel.includes('className="compat-mine-body"'),
  "工单面板正文缺少 padding 容器",
);

// ── 5. 分页档位从管控端拿，拿不到退回本地 ──
expect(
  cloudRs.includes("cloud_ui_policy") && cloudRs.includes('"/api/v1/client/ui-policy"'),
  "cloud.rs 缺少分页口径读取（/api/v1/client/ui-policy）",
);
expect(uiPolicy.includes('invoke<unknown>("ui_policy")'), "uiPolicy.ts 缺少 ui_policy 命令调用");
expect(
  uiPolicy.includes("LOCAL_PAGE_SIZES = [10, 20, 50]") &&
    uiPolicy.includes("LOCAL_DEFAULT_PAGE_SIZE = 10"),
  "本地兜底档位应为 10/20/50、默认 10",
);
expect(
  /catch \{[\s\S]{0,80}return LOCAL_PAGE_POLICY/.test(uiPolicy),
  "读不到管控端配置时必须降级到本地兜底",
);
expect(
  minePanel.includes("usePageSize(") &&
    pageSizeHook.includes("loadPageSizePolicy()") &&
    pager.includes("policy.options"),
  "面板分页档位未接管控端策略（应走 usePageSize 读 policy.options）",
);
expect(
  !minePanel.includes("PAGE_SIZES"),
  "面板不应再写死分页档位",
);

// ── 6. 铁律：客户端不上报就不该自己写公共配置 ──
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
