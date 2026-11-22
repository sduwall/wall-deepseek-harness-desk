// Thin wrappers around the Tauri v2 JS API. Using the official package (instead
// of the global `window.__TAURI__`) gives us typed `invoke`/`listen` and a typed
// webview handle.
import { invoke as tauriInvoke } from "@tauri-apps/api/core";
import { listen as tauriListen } from "@tauri-apps/api/event";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { getCurrentWebview } from "@tauri-apps/api/webview";

export const invoke = tauriInvoke;
export const listen = tauriListen;
export const currentWebview = getCurrentWebviewWindow();

/** 写一条诊断日志到 Rust 的 wall_harness_debug.log（前端 console.debug 不会进该文件）。 */
export function logDebug(message: string): void {
  void tauriInvoke("log_debug_message", { message }).catch(() => {});
}
// `setZoom` lives on the `Webview` handle in Tauri v2 (not `WebviewWindow`).
export const webview = getCurrentWebview();
