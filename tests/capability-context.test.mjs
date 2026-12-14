// 防止「环境 / 用户信息上下文」回归：跨两个仓库核对 6 张事实表 → 写入 → 上报 → 展示 → 环境过滤。
//
// 2026-11-08 两轮需求：
//   * 上传插件和技能时要能看出「哪个用户在哪个 dsh 环境（Profile）用」：6 张事实表统一带
//     profile 列；快照唯一键改为 (client_id, profile, cap_code)，reset 归零限定同一环境；
//     用户由 cloud_capability_upload 统一注入本机用户名，并允许在云端设置里覆盖。
//   * 统计页 / 明细页 / 客户端快照 / 桌面端都新增「安装环境」筛选，默认「全部」= 改造前口径
//     （不传 profile，SQL 不附加任何条件）；选中环境时 10 条统计 SQL 通过公共片段
//     profileL/profileV 精确过滤安装/调用日志，目录表、分组维度、目录计数一律不变。
import { readFileSync } from "node:fs";
import { resolve, dirname } from "node:path";
import { fileURLToPath } from "node:url";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const read = (p) => readFileSync(resolve(root, p), "utf8");
const MGR = "../dsh-manager/dsh-manager-backend/";
const MGR_FE = "../dsh-manager/dsh-manager-frontend/";

const v18 = read(`${MGR}src/main/resources/db/V18__client_usage_profile.sql`);
const v9 = read(`${MGR}src/main/resources/db/V9__create_capability.sql`);
const allTables = read(`${MGR}external_docs/sql/all_tables.sql`);
const verify = read(`${MGR}src/main/resources/application-verify.yml`);
const manual = read(`${MGR}external_docs/sql/20261108/client_usage_profile.sql`);
const mapperXml = read(`${MGR}src/main/resources/mapper/CapabilityMapper.xml`);
const mapperJava = read(`${MGR}src/main/java/com/dsh/manager/repository/CapabilityMapper.java`);
const service = read(`${MGR}src/main/java/com/dsh/manager/service/capability/CapabilityService.java`);
const controller = read(`${MGR}src/main/java/com/dsh/manager/controller/capability/CapabilityController.java`);
const track = read(`${MGR}src/main/java/com/dsh/manager/service/track/CapabilityTrackConsumer.java`);
const usageDto = read(`${MGR}src/main/java/com/dsh/manager/domain/dto/CapabilityUsageUpload.java`);
const installDto = read(`${MGR}src/main/java/com/dsh/manager/domain/dto/CapabilityInstallUpload.java`);
const invokeDto = read(`${MGR}src/main/java/com/dsh/manager/domain/dto/CapabilityInvokeUpload.java`);
const summaryVo = read(`${MGR}src/main/java/com/dsh/manager/domain/vo/ClientSummaryVO.java`);
const usageItemVo = read(`${MGR}src/main/java/com/dsh/manager/domain/vo/ClientUsageItemVO.java`);
const doc = read(`${MGR}external_docs/test/client_reference.md`);
const filterDto = read(`${MGR}src/main/java/com/dsh/manager/domain/dto/CapabilityFilter.java`);

const cloud = read("src-tauri/src/cloud.rs");
const dsh = read("src-tauri/src/dsh.rs");
const store = read("src/store.tsx");
const capabilityApi = read("src/lib/capabilityApi.ts");
const panel = read("src/components/CapabilityAnalyticsPanel.tsx");
const settings = read("src/components/SettingsPanel.tsx");
const gate = read("src/components/SsoGate.tsx");
const i18n = read("src/i18n.js");
const mgrApi = read(`${MGR_FE}src/api/capability.ts`);
const mgrPanel = read(`${MGR_FE}src/components/ClientUsagePanel.vue`);
const mgrAnalysis = read(`${MGR_FE}src/views/CapabilityAnalysis.vue`);
const mgrDetail = read(`${MGR_FE}src/views/CapabilityDetail.vue`);
const pluginCenter = read("src/components/PluginCenterPanel.tsx");
const pluginsPanel = read("src/components/PluginsPanel.tsx");

const problems = [];
const expect = (condition, message) => { if (!condition) problems.push(message); };

// 1) 六张事实表都要有 profile 列，且迁移脚本幂等可重跑。
const factTables = [
  "tbl_plugin_client_usage", "tbl_skill_client_usage",
  "tbl_plugin_install_log", "tbl_plugin_invoke_log",
  "tbl_skill_install_log", "tbl_skill_invoke_log",
];
for (const t of factTables) {
  expect(v18.includes(`TABLE_NAME = '${t}' AND COLUMN_NAME = 'profile'`),
    `V18 缺少 ${t} 的条件式补列`);
  expect(allTables.includes(`\`profile\` varchar(64) NOT NULL DEFAULT ''`),
    "all_tables.sql 缺少 profile 列定义");
}
expect((v9.match(/profile\s+VARCHAR\(64\)/g) ?? []).length === 6, "V9 建表脚本未覆盖 6 张事实表");
expect((v18.match(/PREPARE ddl_stmt FROM @ddl/g) ?? []).length >= 6, "V18 动态 DDL 段数不足");
expect(v18.includes("DROP INDEX `uk_client_cap`") && v18.includes("`client_id`,`profile`,`cap_code`"),
  "V18 未把快照唯一键改为 (client_id, profile, cap_code)");
expect(v18.includes("information_schema.STATISTICS"), "唯一键重建未做幂等判断");
expect(verify.includes("V18__client_usage_profile.sql"), "verify profile 未注册 V18");
expect(manual.includes("tbl_skill_invoke_log") && manual.includes("手工建库环境"),
  "手工建库脚本未同步或未标注用途");
// 迁移脚本层面：4 张事件日志表只补列，不建索引、不改聚合（环境过滤是按需的查询条件，不是分组维度）。
// （两张快照表的唯一键重建是必要的，故这里按表名逐行判断，避免误伤。）
for (const t of factTables.slice(2)) {
  const lines = v18.split("\n").filter((l) => l.includes(t));
  expect(lines.some((l) => l.includes("ADD COLUMN")), `V18 未给 ${t} 补 profile 列`);
  expect(lines.every((l) => !/ADD (UNIQUE )?(KEY|INDEX)/.test(l)),
    `V18 给事件日志表 ${t} 建了索引（统计口径不应改）`);
}

// 2) 写入 / 查询链路贯穿 profile；统计 SQL 的环境条件只能来自可空的公共片段，
//    默认「全部」(profile=null) 时片段为空，SQL 与改造前逐字等价。
const statementSegments = mapperXml.split(/<(?:select|insert|update) id="([^"]+)"/);
const statIds = [
  "installedItemCountRange", "sumInstallRange", "sumInvokeRange", "installSuccessRatioRange",
  "selectDailyTrend", "selectTop", "selectDetailPage", "selectItemByName",
  "selectItemDaily", "selectInstallDist",
];
const noProfileIds = ["countDetail", "upsertCapabilityInfo", "upsertCapabilityInfoWithDesc", "selectTenantOptions"];
for (let i = 1; i < statementSegments.length; i += 2) {
  const id = statementSegments[i];
  const body = statementSegments[i + 1] ?? "";
  if (statIds.includes(id)) {
    expect(/refid="profile[LV]"/.test(body), `统计 SQL ${id} 未接入环境过滤公共片段`);
    expect(!/profile\s*=\s*'/.test(body) && !/GROUP BY[^<\n]*\bprofile\b/i.test(body),
      `统计 SQL ${id} 把环境写死或改了分组维度`);
  }
  if (noProfileIds.includes(id)) {
    expect(!/refid="profile[LV]"/.test(body), `目录/计数 SQL ${id} 不应接入环境过滤`);
  }
}
expect(mapperXml.includes('<sql id="profileL">') && mapperXml.includes('<if test="profile != null">AND l.profile = #{profile}</if>'),
  "profileL 不是可空的精确过滤片段");
expect(mapperXml.includes('<sql id="profileV">') && mapperXml.includes('<if test="profile != null">AND v.profile = #{profile}</if>'),
  "profileV 不是可空的精确过滤片段");
expect(mapperXml.includes("COALESCE(#{d.profile}, '')"), "install/invoke 日志写入未落 profile");
expect(mapperXml.includes("#{d.profile}"), "快照写入未落 profile");
expect(mapperXml.includes("AND profile = #{profile}"), "清单外归零未按环境限定范围");
expect(mapperXml.includes("<if test=\"profile != null\">AND u.profile = #{profile}</if>"),
  "client/usage 查询未按环境过滤");
expect((mapperXml.match(/GROUP BY u\.client_id, u\.profile/g) ?? []).length === 2,
  "客户端列表/总数未按 client_id + profile 分组");
expect(mapperXml.includes("MAX(u.user_name) AS userName"), "客户端列表未返回用户信息");
expect(mapperJava.includes("@Param(\"profile\") String profile"), "Mapper 接口缺少 profile 参数");
expect(service.includes("String profile = nullToEmpty(d.getProfile())") && service.includes("d.setProfile(profile)"),
  "uploadUsage 未规整环境并贯穿写入/归零");
expect(service.includes("resetClientUsageFlag(d.getClientId(), profile,"), "归零未带环境");
expect(controller.includes("@RequestParam(required = false) String profile"), "client/usage 接口未接 profile");
expect(track.includes('nullToEmpty(text(props, "profile"))') && track.includes("d.setProfile(profile)"),
  "埋点链路未把 props.profile 写进事件日志");
expect([usageDto, installDto, invokeDto].every((s) => s.includes("private String profile")),
  "三个上报 DTO 未全部加 profile");
expect([usageDto, installDto, invokeDto].every((s) => s.includes("private String userName")),
  "上报 DTO 缺少用户信息字段");
expect(summaryVo.includes("private String profile") && summaryVo.includes("private String userName"),
  "客户端汇总 VO 缺少环境/用户字段");
expect(usageItemVo.includes("private String profile") && usageItemVo.includes("private String userName"),
  "能力清单 VO 缺少行级环境/用户字段");
// 只取 client/usage 这一段：客户端汇总查询里也有 u.profile AS profile，全文计数会误判。
const usageQuery = (mapperXml.split('<select id="selectClientUsage"')[1] ?? "").split("</select>")[0];
expect((usageQuery.match(/u\.profile AS profile/g) ?? []).length === 2
  && (usageQuery.match(/u\.user_name AS userName/g) ?? []).length === 2
  && (usageQuery.match(/u\.user_id AS userId/g) ?? []).length === 2,
  "client/usage UNION 两段未同时返回行级环境/用户");
expect(doc.includes("统计") && doc.includes("保持现状"), "接口文档未声明默认口径保持现状");

// 3) 桌面端：用户信息自动采集 + 可配置覆盖，安装事件也带环境。
expect(cloud.includes("pub user_id: String") && cloud.includes("pub user_name: String"),
  "CloudConfig 缺少用户字段");
expect(cloud.includes("fn local_user_name") && cloud.includes("USERNAME"), "未自动采集本机登录用户名");
expect(cloud.includes("fn compose_user") && cloud.includes("format!(\"{user_name}@{client_id}\")"),
  "未生成 用户名@设备 的默认 userId");
expect(cloud.includes('obj.entry("userId")') && cloud.includes('obj.entry("userName")'),
  "能力上报未统一注入用户信息");
expect(cloud.includes("pub detected_user_name: String"), "设置页拿不到自动识别的用户名提示");
// report_install_event 的形参从 (app, code, action, name) 扩成
// (app, code, kind, source, action, profile)：判据改为「函数收 profile 入参 + body 里
// 真的上报 profile + 至少有一条 install(Action=1) 事件」，而不是锁死某一行调用签名，
// 否则以后再加参数又会误报。
// 形参现已扩到 (app, code, kind, source, action, profile, capName, capVersion)，
// 调用点改成多行排版，因此判据取「调用可跨行 + 其中至少一条 install(Action=1)」。
const installEventCalls = dsh.match(/report_install_event\(\s*&app,[\s\S]{0,240}?\)\s*\.await;/g) ?? [];
expect(
  dsh.includes('"profile": profile') &&
    /fn report_install_event\(\s*app: &AppHandle,[\s\S]{0,320}?profile: &str,/.test(dsh) &&
    installEventCalls.some((call) => /\b1,\s*&/.test(call)),
  "安装/卸载事件未带当前 Profile",
);
// OIDC 一次性切换后：用户信息来自统一登录，手填用户 ID / 名称 / 共享令牌的入口全部移除。
// 登录交互改为「客户端内直登」：设置页与启动登录门都提交账号口令换令牌，不再打开系统浏览器。
expect(settings.includes('call("sso_get_status")')
  && (settings.includes('call("sso_login_with_password"') || settings.includes('call("sso_login")'))
  && settings.includes('call("sso_logout")') && settings.includes('call("sso_save_config"'),
  "云端设置缺少统一身份认证（OIDC）登录交互");
// 需求：不要跳到网页地址认证，账号口令直接在客户端输入。
// 因此前端不得再调用会拉起系统浏览器的 sso_login。
expect(!settings.includes('call("sso_login")') && !gate.includes('call("sso_login")'),
  "前端仍在调用 sso_login（会打开系统浏览器），应改为 sso_login_with_password 直登");
expect(settings.includes('id="sso-username"') && settings.includes('id="sso-password"'),
  "云端设置缺少账号 / 口令输入框");
expect(gate.includes('call("sso_login_with_password"') && gate.includes('id="sso-gate-username"')
  && gate.includes('id="sso-gate-password"'),
  "启动登录门缺少账号 / 口令输入框");
expect(settings.includes("统一身份认证") && settings.includes("OIDC Issuer"),
  "统一身份认证区块缺少 Issuer / Client ID 配置");
expect(!settings.includes('id="cloud-user-name"') && !settings.includes('id="cloud-user-id"'),
  "静态 token 切换后不应再提供手填用户 ID / 名称输入框");
expect(settings.includes('call("save_cloud_config", { baseUrl })'),
  "保存云端配置不应再提交 token / 用户字段");
expect(i18n.includes('"cloud.userDesc"') && i18n.includes('"cloud.userIdPlaceholder"'),
  "i18n 缺少用户信息文案");
expect(!i18n.includes("dsh-manager-token-2026"), "i18n 仍残留共享静态令牌明文");
expect(!cloud.includes("DEFAULT_TOKEN"), "cloud.rs 仍残留共享静态令牌常量");
expect(capabilityApi.includes("uploadUsed: (items: CapUsageItem[], profile: string)"),
  "快照上报未接收 Profile");
// 上报逻辑已从面板搬进 store（与切换 profile / 工作台后的自动上报共用同一份口径），
// 因此断言 store 里的真实调用点，而不是已废弃的面板内调用。
expect(store.includes("capabilityApi.uploadUsed(items, profile)"), "store 未把当前 Profile 传给快照上报");

// 客户端标识（2026-11-16 最终口径）：clientId 仍是 MAC，但物理网卡优先，
// 过滤 WSL/Hyper-V、VPN、蓝牙等虚拟网卡；只有完全没有可用 MAC 才回退 dev- 设备 ID。
// 曾短暂改用 dev- 主标识，用户确认后已回退，deviceId 现在只用于历史行迁移。
expect(cloud.includes("fn pick_client_mac(ifaces: &[NetworkInterface])")
  && cloud.includes("fn is_virtual_interface_name(name: &str)")
  && cloud.includes("fn is_virtual_mac_oui(mac: &str)"),
  "桌面端缺少物理网卡优先的 MAC 选取逻辑");
expect(/pub\(crate\) fn local_client_id\(app: &AppHandle\) -> String \{\s*let mac = local_client_mac\(\);/.test(cloud),
  "clientId 没有回退为 MAC 优先");
expect(cloud.includes("fn device_id(app: &AppHandle) -> String")
  && cloud.includes("fn local_client_mac()"),
  "MAC 兜底设备 ID 与展示字段未拆开");
expect(cloud.includes('obj.entry("clientMac")') && cloud.includes('obj.entry("deviceId")'),
  "能力上报未附带 clientMac / deviceId（展示与历史迁移用）");
expect(service.includes("deviceId.startsWith(\"dev-\")"),
  "后端未支持把历史 dev- 行合并回当前 MAC");
// client_mac 只在后端保留用于旧 dev- 行迁移；clientId 已是 MAC，前端不再展示「设备」。
expect(mapperXml.includes("client_mac"), "快照 SQL 未保留 client_mac（旧 dev- 行迁移需要）");
expect(allTables.includes("`client_mac` varchar(64)"),
  "all_tables.sql 缺少 client_mac 列定义");
expect(!/UNIQUE KEY `uk_client_cap` \([^)]*client_mac/.test(allTables),
  "client_mac 不应进入快照唯一键");
expect(!mgrPanel.includes('label="设备"') && !mgrPanel.includes("clientMac"),
  "客户端列表仍在展示冗余的设备列（clientId 已是 MAC）");
// 类型里保留 clientMac：后端仍会返回该字段（u.client_mac AS clientMac，用于旧 dev- 行迁移），
// 声明要与后端 VO 对齐；「不展示」是 UI 决策，已由上一条断言覆盖。
expect(mgrApi.includes("clientMac?: string | null"),
  "管控端前端类型缺少后端仍返回的 clientMac 字段");
expect(mgrApi.includes("clientMac") && summaryVo.includes("private String clientMac")
  && usageItemVo.includes("private String clientMac"),
  "clientMac 前后端契约不一致（后端 VO 与前端类型须同步）");

// 4) 管控端：按「客户端 + 环境」分行，能看到用户。
expect(mgrApi.includes("profile: string | null") && mgrApi.includes("userName: string | null"),
  "ClientSummary 类型缺少环境/用户");
expect(mgrApi.includes("profile?: string") && mgrApi.includes("...(profile !== undefined ? { profile } : {})"),
  "client/usage 查询未带 profile");
expect(mgrPanel.includes(":row-key=\"clientRowKey\"") && mgrPanel.includes("`${row.clientId}|${row.profile ?? ''}`"),
  "客户端列表未使用复合主键");
expect(mgrPanel.includes('label="环境"') && mgrPanel.includes('label="用户"'),
  "客户端列表缺少环境/用户列");
// 用户列只显示用户名，完整 OIDC sub 放到悬浮提示；详情信息条仍显示完整 ID。
expect(mgrPanel.includes("function userDisplayName") && mgrPanel.includes("function userTooltip"),
  "用户列未实现「表格显示用户名、悬浮显示完整 ID」");
expect(mgrPanel.includes("userDisplayName(row)") && mgrPanel.includes("userTooltip(row)"),
  "客户端列表用户列未改为用户名+悬浮提示");
expect(mgrPanel.includes("userDisplayName(usageContext(row))")
  && mgrPanel.includes("userTooltip(usageContext(row))"),
  "能力清单用户列未改为用户名+悬浮提示");
expect(mgrPanel.includes("selectedClient.value.profile ?? ''"), "详情查询未限定环境");
expect(mgrPanel.includes("userLabel(selectedClient)") && mgrPanel.includes("profileLabel(selectedClient)"),
  "详情信息条未展示用户/环境");
expect(mgrPanel.includes("搜索客户端 ID / IP / 环境 / 用户"), "搜索框未移除冗余的设备提示");
// 能力清单表格（而非只有上方信息条）也要逐行显示环境与用户。
const usageTable = mgrPanel.split('<el-table v-loading="itemsLoading"')[1] ?? "";
expect(usageTable.includes('label="环境"') && usageTable.includes("usageContext(row)"),
  "能力清单表格未显示环境列");
expect(usageTable.includes('label="用户"'), "能力清单表格未显示用户列");
expect(mgrPanel.includes("row.profile ?? selectedClient.value?.profile"),
  "能力清单缺少旧版后端字段缺失时的环境兜底");
expect(mgrApi.includes("profile?: string | null"), "ClientUsageItem 类型缺少行级环境字段");

// 5) 安装环境筛选：后端可选参数 + 环境列表接口，四个界面默认「全部环境」。
expect(filterDto.includes("private String profile"), "CapabilityFilter 缺少 profile 字段");
expect(service.includes("private static String filterProfile(String raw)")
  && service.includes("raw == null ? null : raw.trim()"),
  "Service 未区分 null=全部 / 空串=未指定");
expect(service.includes("public List<String> profileOptions()"), "Service 缺少环境列表方法");
expect(controller.includes('@GetMapping("/profiles")'), "Controller 缺少 /profiles 接口");
expect(mapperJava.includes("List<String> selectProfileOptions()"), "Mapper 缺少环境列表查询");
expect(mapperXml.includes('id="selectProfileOptions"')
  && (mapperXml.match(/UNION SELECT profile FROM/g) ?? []).length === 5,
  "环境列表 SQL 未 UNION 6 张事实表");
expect(mapperXml.includes('<if test="profile != null">AND u.profile = #{profile}</if>'),
  "客户端快照列表未按环境过滤");
expect(mgrApi.includes("export const ALL_PROFILES") && mgrApi.includes("listCapabilityProfiles"),
  "管控端 API 缺少环境哨兵/环境列表接口");
expect(mgrAnalysis.includes('v-model="filters.profile"') && mgrAnalysis.includes("profile: ALL_PROFILES"),
  "能力概览缺少默认全部的环境下拉");
expect(mgrDetail.includes('v-model="filters.profile"') && mgrDetail.includes("profile: ALL_PROFILES"),
  "使用明细缺少默认全部的环境下拉");
expect(mgrPanel.includes('v-model="profileFilter"') && mgrPanel.includes("ALL_PROFILES"),
  "客户端快照缺少默认全部的环境下拉");
expect(capabilityApi.includes('if (f.profile !== undefined) q.push(["profile", f.profile])'),
  "桌面端统计请求未保留空串环境值");
expect(panel.includes(".getProfiles()") && panel.includes("profileFilter === ALL_PROFILES"),
  "桌面端能力分析缺少环境下拉/默认全部");
expect(pluginCenter.includes("skills={skills}") && pluginsPanel.includes('t("pluginCenter.envLabel"'),
  "桌面端插件中心未展示技能清单或逐行环境标签");
expect(i18n.includes('"capability.filterProfile"') && i18n.includes('"pluginCenter.skillsTitle"'),
  "i18n 缺少环境筛选 / 技能清单文案");
expect(doc.includes("安装环境") && doc.includes("默认"), "接口文档未说明环境过滤默认值");
// 默认项要自解释：只写「全部」会和旁边的「全部租户」混淆，也看不出筛的是环境。
expect(mgrApi.includes("label: '全部环境'") && mgrApi.includes("return '全部环境'"),
  "管控端环境下拉/展示文案未写「全部环境」");
expect(capabilityApi.includes('label: "全部环境"') && capabilityApi.includes('return "全部环境"'),
  "桌面端环境下拉/展示文案未写「全部环境」");
expect(!mgrAnalysis.includes("TOP10 · 环境 {{ currentProfileLabel }}"),
  "TOP10 标题会重复显示成「环境 全部环境」");
expect(doc.includes("全部环境"), "接口文档未同步「全部环境」文案");

console.log(problems.length ? `PROBLEMS:\n  ${problems.join("\n  ")}` : "CAPABILITY CONTEXT OK ✓");
process.exit(problems.length ? 1 : 0);
