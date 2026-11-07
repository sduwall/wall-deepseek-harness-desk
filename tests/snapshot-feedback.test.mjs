// 防止「点击上报快照后页面没有任何成功/失败反馈」回归。
// 这条链路由三处构成，任一处断开都会让用户只看到按钮闪一下：
//   1) Rust 必须容忍服务端 code=0 / data=null 的无载荷成功响应；
//   2) 前端成功与失败分支都必须写入页面内结果状态（不能只依赖系统通知）；
//   3) 结果条与对应样式必须存在。
import { readFileSync } from "node:fs";
import { resolve, dirname } from "node:path";
import { fileURLToPath } from "node:url";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const read = (p) => readFileSync(resolve(root, p), "utf8");

const cloud = read("src-tauri/src/cloud.rs");
const panel = read("src/components/CapabilityAnalyticsPanel.tsx");
const css = read("public/styles.css");
const i18n = read("src/i18n.js");

const problems = [];
const expect = (condition, message) => { if (!condition) problems.push(message); };

// 1) 上报命令必须用容忍空 data 的封装。/capability/upload/* 服务端只回 ApiResult.success()。
const uploadFn = cloud.split("pub(crate) async fn cloud_capability_upload")[1]?.split("\n#[tauri::command]")[0] ?? "";
expect(uploadFn.includes("cloud_post_optional"), "cloud_capability_upload 必须使用 cloud_post_optional");
expect(!uploadFn.includes("cloud_post::<"), "cloud_capability_upload 不能用要求 data 的 cloud_post");
expect(cloud.includes("fn unwrap_api_result"), "缺少 ApiResult 业务码校验的纯函数");

// 2) 成功/失败都要落到页面内状态，且系统通知保留为第二通道。
expect(panel.includes("setSnapshotResult({ ok: true"), "成功分支未写入结果状态");
expect(panel.includes("setSnapshotResult({ ok: false"), "失败分支未写入结果状态");
expect(panel.includes("notifyUser(t(\"capability.snapshotOkTitle\")"), "缺少成功系统通知");
expect(panel.includes("notifyUser(t(\"capability.snapshotFailTitle\")"), "缺少失败系统通知");
expect(panel.includes("snapshotResultEmpty"), "空清单未给出专门文案");

// 3) 结果条渲染与样式。
expect(panel.includes("role=\"status\""), "结果条缺少 role=status（读屏与可见性）");
expect(panel.includes("cap-snapshot-result"), "结果条未渲染");
expect(css.includes(".cap-snapshot-result.ok"), "缺少成功态样式");
expect(css.includes(".cap-snapshot-result.fail"), "缺少失败态样式");
for (const key of ["snapshotResultEmpty", "snapshotResultNote", "snapshotDismiss"]) {
  expect(i18n.includes(`"capability.${key}"`), `i18n 缺少 capability.${key}`);
}

console.log(problems.length ? `PROBLEMS:\n  ${problems.join("\n  ")}` : "SNAPSHOT FEEDBACK OK ✓");
process.exit(problems.length ? 1 : 0);
