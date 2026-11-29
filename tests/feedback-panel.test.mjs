// 意见反馈闭环契约回归：提交 → 我的反馈 → 聊天记录 → 追评。
//
// 锁定四类不变式：
//   1) Tauri 命令在 build.rs / capabilities / lib.rs 三处齐全（缺一处运行时被 ACL 拒绝）；
//   2) 面板挂载在登录门内、账号菜单有入口、与其它面板互斥；
//   3) 提交带 fingerprint 幂等键、source=CLIENT、环境信息可选；详情按对话流区分三态；
//   4) 中英 i18n key 齐全，样式存在。
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = dirname(dirname(fileURLToPath(import.meta.url)));
const read = (...p) => readFileSync(join(root, ...p), "utf8");

const app = read("src", "App.tsx");
const chip = read("src", "components", "AccountChip.tsx");
const panel = read("src", "components", "FeedbackPanel.tsx");
const store = read("src", "store.tsx");
const lib = read("src-tauri", "src", "lib.rs");
const cloud = read("src-tauri", "src", "cloud.rs");
const build = read("src-tauri", "build.rs");
const caps = read("src-tauri", "capabilities", "default.json");
const i18n = read("src", "i18n.js");
const css = read("public", "styles.css");

const problems = [];
const expect = (condition, message) => { if (!condition) problems.push(message); };

// ── 1. Tauri 命令三处登记 ──
const commands = [
  "feedback_submit", "feedback_list", "feedback_detail", "feedback_followup",
  "feedback_upload_attachment", "feedback_download_attachment",
];
for (const cmd of commands) {
  expect(build.includes(`"${cmd}"`), `build.rs 未声明 ${cmd}（不生成 ACL 权限）`);
  expect(caps.includes(`allow-${cmd.replace(/_/g, "-")}`), `capabilities 未放行 allow-${cmd.replace(/_/g, "-")}`);
  expect(lib.includes(`cloud::${cmd}`), `lib.rs 未注册 ${cmd}`);
  expect(cloud.includes(`pub(crate) async fn ${cmd}`), `cloud.rs 未实现 ${cmd}`);
}

// JSON 类请求必须经 cloud_post（Bearer 由 Rust 注入），前端不接触令牌
const jsonCommands = ["feedback_submit", "feedback_list", "feedback_detail", "feedback_followup"];
const feedbackFns = jsonCommands.map((cmd) => {
  const i = cloud.indexOf(`async fn ${cmd}`);
  return cloud.slice(i, cloud.indexOf("\n}\n", i));
});
for (const [idx, fn] of feedbackFns.entries()) {
  expect(fn.includes("cloud_post"), `${jsonCommands[idx]} 必须走 cloud_post 附加 Bearer 鉴权`);
  expect(fn.includes("FEEDBACK_API"), `${jsonCommands[idx]} 未映射到反馈接口`);
}
// 附件上传/下载走二进制流（multipart / bytes），仍需 Bearer 头，且前端不接触令牌
for (const cmd of ["feedback_upload_attachment", "feedback_download_attachment"]) {
  const i = cloud.indexOf(`async fn ${cmd}`);
  const fn = cloud.slice(i, cloud.indexOf("\n}\n", i));
  expect(fn.includes('format!("Bearer {}", cfg.token)'), `${cmd} 必须注入 Bearer 鉴权头`);
  expect(fn.includes("FEEDBACK_API"), `${cmd} 未映射到反馈接口`);
}
// 反馈路径必须收口到唯一常量，杜绝多处字面量漂移
expect(cloud.includes('const FEEDBACK_API: &str = "/api/v1/client/feedback";'),
  "cloud.rs 必须定义统一的 FEEDBACK_API 路径常量");
expect((cloud.match(/["']\/api\/v1\/client\/feedback/g) ?? []).length === 1,
  "反馈路径字面量只允许出现在 FEEDBACK_API 常量定义处");
expect(cloud.includes("multipart::Form"), "附件上传应使用 multipart/form-data");
expect(cloud.includes("base64::engine::general_purpose::STANDARD"), "附件上传应解码前端传入的 base64");
expect(!panel.includes("Authorization") && !panel.includes("access_token"), "前端反馈面板不得接触令牌");

// ── 2. 面板挂载 / 入口 / 互斥 ──
expect(app.includes("<FeedbackPanel />"), "App.tsx 未挂载 FeedbackPanel");
expect(
  app.indexOf("<SsoGate>") < app.indexOf("<FeedbackPanel />") && app.indexOf("<FeedbackPanel />") < app.indexOf("</SsoGate>"),
  "FeedbackPanel 必须在 SsoGate 内，未登录不渲染",
);
expect(chip.includes('id="account-feedback-button"'), "账号菜单缺少意见反馈入口");
expect(chip.includes("openFeedback()"), "账号菜单反馈按钮未调用 openFeedback");
expect(store.includes("feedbackOpen: boolean"), "store 缺少 feedbackOpen 状态");
expect(store.includes("openFeedback: () => void"), "store 上下文缺少 openFeedback 方法");
expect(
  /function closePanels\(\): void \{[\s\S]*?feedbackOpen: false/.test(store),
  "closePanels 未一并关闭反馈面板",
);

// ── 3. 提交契约：幂等 / 来源 / 环境信息 / 低分问题类型 ──
expect(panel.includes("fingerprint"), "提交表单缺少 fingerprint 幂等键");
expect(panel.includes("generateFingerprint()"), "每次打开应重置 fingerprint，避免跨次提交被判重复");
expect(panel.includes('source: "CLIENT"'), "客户端提交必须显式声明 source=CLIENT");
expect(panel.includes("envInfo: await collectEnvInfo()"), "提交未附带环境信息");
expect(panel.includes("get_client_context"), "环境信息应从 Tauri get_client_context 采集（非浏览器 UA）");
expect(panel.includes("issueTypes: issueTypes.length > 0 ? issueTypes : undefined"), "问题类型应按低分场景选填");
expect(panel.includes("feedbackType,"), "提交应带反馈类型");
expect(panel.includes("severity: severity || undefined"), "提交应带严重程度");
expect(panel.includes("modulePath: modulePath.trim() || undefined"), "提交应带模块定位");
expect(panel.includes('FEEDBACK_TYPE_OPTIONS') && panel.includes('"ISSUE"') && panel.includes('"SUGGESTION"'), "应有反馈类型四分类选项");
expect(panel.includes('SEVERITY_OPTIONS') && panel.includes('"BLOCKER"'), "应有严重程度选项");
expect(panel.includes('callRef.current("feedback_upload_attachment"'), "提交后应上传选中的截图");
expect(panel.includes('callRef.current("feedback_download_attachment"'), "详情应下载附件供预览");
expect(panel.includes("MAX_ATTACHMENTS") && panel.includes("MAX_ATTACHMENT_BYTES"), "截图应有数量与体积上限");
expect(panel.includes("maxLength={500}"), "反馈内容应有 500 字上限");
expect(panel.includes('rating === 0'), "未评分时不应允许提交");

// ── 3.5 附件预览：不得走 file:// 本地文件协议 ──
// Tauri WebView 不能可靠加载 file://（Windows 上 file://C:/... 还会因少一个斜杠
// 被解析成错误主机），图片会显示成破图。下载侧须与上传侧对称走 base64。
expect(!panel.includes("file://"), "附件预览不得使用 file:// 本地文件协议（WebView 加载不到，会显示破图）");
expect(!panel.includes("dsh-feedback-attachments"), "附件不得落盘到本地临时目录再拼路径");
expect(panel.includes("function base64ToObjectUrl("), "附件应把 base64 正文转成 Blob URL 供 <img> 展示");
expect(panel.includes("URL.createObjectURL(new Blob("), "应按 base64 内容构造 Blob 并生成 Object URL");
expect(panel.includes("URL.revokeObjectURL"), "预览图的 Object URL 应被回收，避免内存泄漏");
expect(!cloud.includes("dsh-feedback-attachments"), "Rust 侧不应再落盘附件");
expect(cloud.includes("struct FeedbackAttachmentPayload"), "Rust 侧应返回结构化的附件预览数据（MIME + base64）");
expect(cloud.includes("base64::engine::general_purpose::STANDARD.encode"), "Rust 侧应把附件字节编码为 base64 回传");
expect(!cloud.includes("data:{mime};base64"), "不应直接返回 data URL（Chrome 会拦截顶层导航到 data: URL）");
expect(panel.includes("function resetDetail()"), "切换详情/返回列表应统一清理灯箱与 Blob URL");
expect(panel.includes("function revokePickedPreviews()"), "待上传截图重选/提交后应回收 Object URL");
expect(cloud.includes("MAX_FEEDBACK_ATTACHMENT_BYTES"), "客户端应对异常大附件做上限保护");
expect(cloud.includes("api_message_from_body"), "附件下载失败应透传后端错误原因");

// ── 3.6 截图放大：必须在应用内做灯箱，不能依赖新窗口导航 ──
// Tauri WebView 默认阻止 target="_blank" 的新窗口导航，Blob URL 也无法交给
// 系统程序打开 —— 外链方案点击无反应，必须在应用内实现放大预览。
expect(!panel.includes('target="_blank"'), "附件放大不得依赖 target=\"_blank\"（Tauri WebView 会阻止新窗口导航）");
expect(panel.includes('className="feedback-shot-lightbox"'), "应有应用内截图灯箱（放大预览）");
expect(panel.includes("setShotPreview({ url, name: att.fileName })"), "点击缩略图应打开灯箱预览");
expect(panel.includes('e.key === "Escape"'), "灯箱应支持 Esc 关闭");
expect(panel.includes('className="feedback-shot-lightbox-close"'), "灯箱应有关闭按钮");
expect(css.includes(".feedback-shot-lightbox {"), "缺少截图灯箱样式");
expect(css.includes(".feedback-shot-lightbox-img {"), "缺少灯箱大图样式");
expect(css.includes("cursor: zoom-in"), "缩略图应有放大光标提示");

// ── 4. 详情：三态对话流 + 追评重开 ──
for (const type of ["USER", "ADMIN", "SYSTEM"]) {
  expect(panel.includes(`chat-${type}`) || panel.includes("chat-${row.senderType}"), `详情未区分 ${type} 消息样式`);
}
expect(panel.includes("row.mine"), "对话流未按 mine 标记自己的消息（左右气泡）");
expect(panel.includes('callRef.current("feedback_detail"'), "详情未拉取对话流");
expect(panel.includes('callRef.current("feedback_followup"'), "追评未调用 feedback_followup");
expect(panel.includes("feedback.reopenHint"), "未向用户说明追评会自动重开已处理反馈");

// ── 5. i18n 中英齐全 ──
const zh = i18n.slice(i18n.indexOf("  zh: {"), i18n.indexOf("  en: {"));
const en = i18n.slice(i18n.indexOf("  en: {"));
const feedbackKeys = [...panel.matchAll(/t\("(feedback\.[^"]+)"\)/g)].map((m) => m[1]);
expect(feedbackKeys.length >= 20, `反馈面板应覆盖足够多的 i18n key，当前 ${feedbackKeys.length}`);
for (const key of new Set(feedbackKeys)) {
  expect(zh.includes(`"${key}"`), `中文缺少 i18n key: ${key}`);
  expect(en.includes(`"${key}"`), `英文缺少 i18n key: ${key}`);
}

// ── 6. 样式 ──
expect(css.includes(".feedback-panel") && css.includes(".feedback-chat"), "缺少反馈面板/聊天记录样式");
expect(css.includes(".feedback-status.status-DONE"), "缺少处理状态样式");

if (problems.length) {
  for (const p of problems) console.error(`✗ ${p}`);
  process.exit(1);
}
console.log("✓ 意见反馈闭环：命令注册 / 面板入口 / 幂等提交 / 三态对话流 / i18n");
