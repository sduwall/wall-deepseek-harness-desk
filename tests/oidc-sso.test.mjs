// OIDC 单点登录全链路契约回归：IdP 标准端点 / 资源服务本地验签 / 两端 PKCE /
// 真实用户写入上传与下载记录 / 静态凭据彻底清除。
//
// 这些都是「换 IdP 不改业务代码」的关键不变量：任何一端偷偷依赖私有接口或
// 重新引入静态 token，都会在这里失败。
import { readFileSync, existsSync, readdirSync } from "node:fs";
import { resolve, dirname } from "node:path";
import { fileURLToPath } from "node:url";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const read = (p) => readFileSync(resolve(root, p), "utf8");
const MGR = "../dsh-manager/";
const BE = `${MGR}dsh-manager-backend/`;
const FE = `${MGR}dsh-manager-frontend/`;
const IDP = `${MGR}dsh-oidc-sso/`;

const problems = [];
const expect = (condition, message) => { if (!condition) problems.push(message); };

// ── 1. 独立 IdP：只暴露标准端点，无私有登录接口 ──
const ssoWeb = `${IDP}src/main/java/com/dsh/oidc/web/`;
for (const [file, marker] of [
  ["DiscoveryController.java", "/.well-known/openid-configuration"],
  ["AuthorizeController.java", "/authorize"],
  ["TokenController.java", "/token"],
  ["JwksController.java", "/jwks"],
  ["UserInfoController.java", "/userinfo"],
  ["EndSessionController.java", "/end_session"],
]) {
  const src = read(`${ssoWeb}${file}`);
  expect(src.includes(marker), `IdP 缺少标准端点 ${marker}（${file}）`);
}
const tokenCtl = read(`${ssoWeb}TokenController.java`);
const oidcSupport = read(`${ssoWeb}OidcSupport.java`);
expect(tokenCtl.includes("code_verifier") && oidcSupport.includes("S256"),
  "IdP 未强制 PKCE S256");
expect(read(`${IDP}src/main/resources/db/schema.sql`).includes("INSERT IGNORE INTO `tbl_oidc_client`"),
  "IdP 客户端种子不是幂等 INSERT IGNORE");
const idpIgnoreRules = read(`${IDP}.gitignore`).split(/\r?\n/)
  .map((line) => line.trim())
  .filter((line) => line && !line.startsWith("#"));
expect(existsSync(resolve(root, `${IDP}src/main/resources/application-local.yml`))
  && !idpIgnoreRules.some((rule) => rule.includes("application-local.yml")),
  "IdP 本地配置未入库或仍被 gitignore");

// ── 2. 资源服务：只靠 discovery + JWKS 本地验签，不读 IdP 库 ──
const verifier = read(`${BE}src/main/java/com/dsh/manager/service/auth/OidcTokenVerifier.java`);
const metadata = read(`${BE}src/main/java/com/dsh/manager/service/auth/OidcMetadata.java`);
const props = read(`${BE}src/main/java/com/dsh/manager/config/OidcResourceProperties.java`);
expect(verifier.includes("Signature.getInstance(\"SHA256withRSA\")")
  && verifier.includes("jwks.publicKey(kid)"), "资源服务未做 RS256 + JWKS 本地验签");
expect(metadata.includes(".well-known/openid-configuration") && metadata.includes("jwks_uri"),
  "资源服务未通过标准发现文档定位 JWKS");
expect(props.includes("private String issuer") && props.includes("private String audience"),
  "资源服务缺少 issuer / audience 可替换配置");
expect(!read(`${BE}src/main/java/com/dsh/manager/service/auth/TokenAuthProvider.java`).includes("equals("),
  "TokenAuthProvider 仍在比对静态 token");
const beProfileFiles = readdirSync(resolve(root, `${BE}src/main/resources`))
  .filter((name) => /^application-.*\.ya?ml$/.test(name));
expect(beProfileFiles.length > 0, "后端缺少环境配置文件");
for (const profile of beProfileFiles) {
  expect(!read(`${BE}src/main/resources/${profile}`).includes("dsh-slepdfg"),
    `${profile} 仍残留共享静态 token`);
}
for (const removed of ["application-dev.yml", "application-prod.yml"]) {
  expect(!existsSync(resolve(root, `${BE}src/main/resources/${removed}`)),
    `${removed} 已下线但仍存在`);
}
expect(!existsSync(resolve(root, `${BE}src/main/java/com/dsh/manager/controller/auth/AuthController.java`)),
  "旧的私有 /auth/login 控制器未删除");

// ── 3. 管控端 SPA：PKCE 登录 + 回调 + 刷新，真实用户展示 ──
const oidcTs = read(`${FE}src/utils/oidc.ts`);
expect(oidcTs.includes("crypto.subtle.digest") && oidcTs.includes("S256")
  && oidcTs.includes("code_verifier") && oidcTs.includes("state"),
  "管控端未实现标准 PKCE S256 / state");
expect(oidcTs.includes("/.well-known/openid-configuration"), "管控端未走标准 discovery");
expect(oidcTs.includes("grant_type=refresh_token") || oidcTs.includes("'refresh_token'"),
  "管控端缺少 refresh token 轮换");
const authStore = read(`${FE}src/stores/auth.ts`);
const requestTs = read(`${FE}src/api/request.ts`);
expect(authStore.includes("ensureAccessToken") && authStore.includes("refreshOnce"),
  "auth store 缺少自动刷新 / 401 刷新去重");
expect(requestTs.includes("Authorization") && requestTs.includes("40101"),
  "请求封装未处理 Bearer 与业务码 40101");
// 登录页不得调用私有登录接口；注册弹窗的 password 字段是允许的（只写库，不做本地登录）。
const consoleLogin = read(`${FE}src/views/Login.vue`);
expect(!consoleLogin.includes("auth/login") && !consoleLogin.includes("/login\"")
  && consoleLogin.includes("startLogin"), "登录页仍有本地密码登录表单（应只走 OIDC startLogin）");
expect(!existsSync(resolve(root, `${FE}src/api/auth.ts`)), "旧的私有登录 API 文件未删除");

// ── 4. 桌面端：系统浏览器 + 独立回环端口 + 加密落盘 ──
const ssoRs = read("src-tauri/src/sso.rs");
const cloudRs = read("src-tauri/src/cloud.rs");
const settings = read("src/components/SettingsPanel.tsx");
expect(ssoRs.includes("tokio::net::TcpListener::from_std") && ssoRs.includes("127.0.0.1:0"),
  "桌面端未使用独立回环端口回调");
expect(ssoRs.includes("tauri_plugin_opener::open_url"), "桌面端未用系统浏览器打开 IdP");
expect(ssoRs.includes("aes_encrypt") && ssoRs.includes("persist_tokens"),
  "OIDC 令牌未加密落盘");
expect(ssoRs.includes("state 校验失败") || ssoRs.includes("state_value"),
  "桌面端缺少 state 校验");
expect(!cloudRs.includes("DEFAULT_TOKEN") && cloudRs.includes("#[serde(skip)]"),
  "cloud.rs 仍会把 token 序列化进 cloud.json");
expect(cloudRs.includes("crate::sso::access_token()") && cloudRs.includes("crate::sso::current_user()"),
  "云端请求/遥测未使用 OIDC 登录态与真实用户");
expect(ssoRs.includes("refresh_if_needed"), "桌面端缺少静默刷新，令牌过期需反复登录");
for (const cmd of ["sso_get_status", "sso_save_config", "sso_login", "sso_login_with_password", "sso_logout"]) {
  expect(ssoRs.includes(`fn ${cmd}`), `sso.rs 缺少命令 ${cmd}`);
}
expect(settings.includes('call("sso_login_with_password"') && settings.includes('call("sso_logout")'),
  "设置页缺少统一登录 / 退出登录入口");
// 需求（2026-11-16）：客户端不跳浏览器，账号口令直接在客户端输入。
// Rust 侧保留 sso_login（系统浏览器流程）作为回退能力，但前端不得再触发它。
expect(!settings.includes('call("sso_login")'),
  "设置页仍调用 sso_login（会打开系统浏览器），应改用 sso_login_with_password 直登");

// ── 4b. IdP 侧「口令直登」端点：仍走 Authorization Code + PKCE，不新增 grant_type ──
const idpPasswordLogin = read(`${IDP}src/main/java/com/dsh/oidc/web/PasswordLoginController.java`);
expect(existsSync(resolve(root, `${IDP}src/main/java/com/dsh/oidc/web/PasswordLoginController.java`)),
  "IdP 缺少客户端直登控制器");
expect(idpPasswordLogin.includes('@PostMapping(value = "/password_login"')
  && idpPasswordLogin.includes("APPLICATION_FORM_URLENCODED_VALUE"),
  "IdP 直登端点未提供 form-urlencoded 的 /password_login");
expect(idpPasswordLogin.includes("Passwords.matches") && idpPasswordLogin.includes("assertClientLoginAllowed"),
  "IdP 直登端点未复用口令校验与客户端准入策略");
expect(idpPasswordLogin.includes("S256") && idpPasswordLogin.includes("insertCode"),
  "IdP 直登端点未强制 PKCE S256 或未签发一次性授权码");
const bodyPuts = idpPasswordLogin.match(/body\.put\([^)]*\)/g) ?? [];
expect(!idpPasswordLogin.includes("password_grant")
  && !bodyPuts.some((p) => /password/i.test(p)),
  "IdP 直登端点不应新增 password grant 或把口令写入响应体");

// ── 5. 上传 / 下载记录：真实用户 + 幂等键 ──
const appCtl = read(`${BE}src/main/java/com/dsh/manager/controller/release/AppPackageController.java`);
const appSvc = read(`${BE}src/main/java/com/dsh/manager/service/release/AppPackageService.java`);
const v20 = read(`${BE}src/main/resources/db/V20__app_package_audit.sql`);
const allTables = read(`${BE}external_docs/sql/all_tables.sql`);
const manual = read(`${BE}external_docs/sql/20261113/app_package_audit.sql`);
expect(appCtl.includes("AuthContext.require()") && appCtl.includes("principal.stableId()"),
  "上传/下载未从 OIDC Principal 取真实用户");
expect(!appCtl.includes("\"admin\""), "上传仍写死 admin");
expect(appCtl.includes("/download-logs") && appCtl.includes("X-Download-Id"),
  "缺少下载记录查询接口或客户端幂等键");
expect(appSvc.includes("recordDownload") && appSvc.includes("listDownloadLogs"),
  "安装包服务缺少下载记录写入/查询");
expect(v20.includes("CREATE TABLE IF NOT EXISTS `tbl_app_package_download_log`")
  && v20.includes("PREPARE ddl_stmt") && v20.includes("information_schema.COLUMNS"),
  "V20 迁移不满足幂等铁律（条件式 ALTER + IF NOT EXISTS）");
expect(allTables.includes("tbl_app_package_download_log") && manual.includes("tbl_app_package_download_log"),
  "下载记录表未同步到全量脚本 / 手工建库脚本");
expect(read(`${BE}src/main/resources/application-verify.yml`).includes("V20__app_package_audit.sql"),
  "verify profile 未纳入 V20 脚本");
expect(read(`${FE}src/api/appPackage.ts`).includes("download-logs"),
  "管控端缺少下载记录查询封装");
expect(read("src-tauri/src/update.rs").includes("X-Download-Id"),
  "桌面端下载安装包未携带幂等键");

// ── 5b. 切换账号：IdP 支持 prompt=login，管控端提供入口 ──
// IdP 默认会静默复用浏览器里的会话 Cookie，普通登录永远回到旧账号；
// 换账号必须走 OIDC Core 3.1.2.1 的 prompt=login 强制重新认证。
const idpAuthorize = read(`${IDP}src/main/java/com/dsh/oidc/web/AuthorizeController.java`);
expect(idpAuthorize.includes('"login".equals(value)') && idpAuthorize.includes('"select_account".equals(value)'),
  "IdP 未按 OIDC 规范支持 prompt=login / select_account 强制重新认证");
expect(idpAuthorize.includes("requiresReauthentication"),
  "IdP 未在 /authorize 中处理强制重新认证");
expect(idpAuthorize.includes('params.remove("prompt")') && idpAuthorize.includes('params.remove("max_age")'),
  "IdP 登录成功后未剥离 prompt/max_age，会导致「登录页 → 登录页」死循环");
expect(idpAuthorize.includes("login_required"),
  "IdP 未实现 prompt=none 时的 login_required 错误回跳");
expect(oidcTs.includes("startLogin(prompt?: string)")
  && oidcTs.includes("url.searchParams.set('prompt', prompt)"),
  "管控端未在授权请求中带上 prompt");
expect(authStore.includes("switchAccount") && authStore.includes("oidcStartLogin('login')"),
  "auth store 缺少切换账号能力");
expect(consoleLogin.includes("切换账号") && consoleLogin.includes("authStore.switchAccount()"),
  "登录页缺少切换账号入口");
expect(read(`${FE}src/layouts/MainLayout.vue`).includes("切换账号"),
  "顶栏缺少切换账号入口");
// 桌面端走 /password_login 直登（每次都要输入账号口令），天然不存在会话复用问题，
// 但也绝不能退化成静默复用 IdP 会话。
expect(ssoRs.includes("sso_login_with_password"),
  "桌面端缺少应用内口令直登");
expect(!ssoRs.includes("prompt=login"),
  "桌面端直登不应引入 prompt=login（它本来就不复用会话）");

// ── 6. 统计上报身份：服务端一律用 token 覆盖，客户端同步补字段 ──
const identityOverride = read(`${BE}src/main/java/com/dsh/manager/service/auth/IdentityOverride.java`);
expect(identityOverride.includes("principal.stableId()") && identityOverride.includes("principal.operatorName()"),
  "身份覆盖器未使用 OIDC sub / 展示名");
expect(identityOverride.includes("AuthContext.current()"), "身份覆盖器未从 AuthFilter 注入的上下文取身份");
for (const [file, marker] of [
  ["controller/report/ReportController.java", "IdentityOverride.apply(req"],
  ["controller/track/TrackController.java", "IdentityOverride.apply("],
  ["controller/feedback/FeedbackController.java", "IdentityOverride.apply(req"],
  ["controller/capability/CapabilityUploadController.java", "IdentityOverride.apply(dto"],
]) {
  const src = read(`${BE}src/main/java/com/dsh/manager/${file}`);
  expect(src.includes(marker), `${file} 未用 token 覆盖上报身份`);
}
const capCtl = read(`${BE}src/main/java/com/dsh/manager/controller/capability/CapabilityUploadController.java`);
expect((capCtl.match(/IdentityOverride\.apply\(dto/g) ?? []).length === 4,
  "能力上报 4 个端点未全部覆盖身份");
expect(read(`${BE}src/main/java/com/dsh/manager/controller/track/TrackController.java`)
  .includes("request.getBatch().forEach"), "批量埋点未逐条覆盖身份");
expect(cloudRs.includes('"userId": user_id') && cloudRs.includes('"userName": user_name'),
  "桌面端 session/track 上报未补 userId/userName");
expect((cloudRs.match(/"userId": user_id/g) ?? []).length === 2,
  "session 与 track 两条上报链路未都补上 userId");

// ── 7. 用户维度统计：4 张缺索引的统计/明细表补齐 idx_user_id ──
const v21 = read(`${BE}src/main/resources/db/V21__user_identity_index.sql`);
const verifyYml = read(`${BE}src/main/resources/application-verify.yml`);
const manualIndex = read(`${BE}external_docs/sql/20261114/user_identity_index.sql`);
const indexTables = [
  "tbl_client_session_report_log", "tbl_track_events",
  "tbl_plugin_client_usage", "tbl_skill_client_usage",
];
expect(verifyYml.includes("V21__user_identity_index.sql"), "verify profile 未纳入 V21");
expect(manualIndex.includes("ADD INDEX `idx_user_id`"), "手工建库脚本未同步 V21 索引迁移");
expect((v21.match(/PREPARE ddl_stmt FROM @ddl/g) ?? []).length === 4,
  "V21 应有 4 段条件式 ADD INDEX");
expect(v21.includes("information_schema.STATISTICS") && v21.includes("information_schema.TABLES"),
  "V21 补索引未做幂等 / 表存在判断");
for (const t of indexTables) {
  expect(v21.includes(`TABLE_NAME = '${t}'`), `V21 缺少 ${t} 的索引判断`);
}
// 换环境全新建库也必须自带索引，不能只依赖增量迁移。
const createBlock = (src, t) => {
  const markers = [
    "CREATE TABLE IF NOT EXISTS `" + t + "`",
    "CREATE TABLE IF NOT EXISTS " + t + " (",
    "CREATE TABLE `" + t + "`",
    "CREATE TABLE " + t + " (",
  ];
  let start = -1;
  for (const m of markers) {
    const i = src.indexOf(m);
    if (i >= 0) { start = i; break; }
  }
  if (start < 0) return "";
  const end = src.indexOf(") ENGINE", start);
  return end < 0 ? "" : src.slice(start, end);
};
for (const [rel, tables] of [
  ["external_docs/sql/all_tables.sql", indexTables],
  ["src/main/resources/db/V2__create_client_session_report_log.sql", ["tbl_client_session_report_log"]],
  ["src/main/resources/db/V9__create_capability.sql", ["tbl_plugin_client_usage", "tbl_skill_client_usage"]],
  ["src/main/resources/db/V11__create_missing_tables.sql", ["tbl_track_events"]],
]) {
  const src = read(`${BE}${rel}`);
  for (const t of tables) {
    expect(createBlock(src, t).includes("idx_user_id"), `${rel} 中 ${t} 建表缺 idx_user_id`);
  }
}

console.log(problems.length
  ? `PROBLEMS:\n  ${problems.join("\n  ")}`
  : `✓ OIDC 全链路契约一致（IdP 6 端点 / 资源服务验签 / 两端 PKCE / 真实用户审计 / 上报身份统一 / 用户维度索引 / 静态凭据已清除）`);
process.exit(problems.length ? 1 : 0);
