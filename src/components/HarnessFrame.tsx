import { useEffect, useRef } from "react";
import { useHarness } from "../store";

// Harness 以 iframe 内嵌在主窗口（同源代理方案落地前，这里直接加载带 token 的
// frameUrl）。当 dsh 与父页同源时，其 303 写入的 SameSite=Strict cookie 为第一方，
// 不会再被当作第三方拦截（否则 iframe 内会 401）。
export function HarnessFrame() {
  const { state } = useHarness();
  const frameRef = useRef<HTMLIFrameElement | null>(null);
  const switching = state.runtimeSwitching;

  useEffect(() => {
    const frame = frameRef.current;
    if (!frame) return;
    // 切换运行时期间主动把旧 dsh 页面卸载到 about:blank：后端停旧进程、冷启动新
    // 进程的几十秒里，旧 SPA 会持续断线重连，可能占满 WebView2 渲染进程，使设置
    // 面板点击和窗口标题栏都无响应。切换结束、frameUrl 更新后再导航回新页面。
    if (switching) {
      frame.src = "about:blank";
      return;
    }
    if (state.frameUrl) frame.src = state.frameUrl;
  }, [state.frameUrl, switching]);

  const hidden = !state.frameUrl || switching;

  return (
    <div className={`frame-container${hidden ? " hidden" : ""}`} id="frame-container">
      <iframe
        id="harness-frame"
        title="Wall Harness Web UI"
        allow="clipboard-read; clipboard-write"
        ref={frameRef}
      ></iframe>
    </div>
  );
}
