import { useEffect, useRef } from "react";
import { useHarness } from "../store";

// Harness 以 iframe 内嵌在主窗口（同源代理方案落地前，这里直接加载带 token 的
// frameUrl）。当 dsh 与父页同源时，其 303 写入的 SameSite=Strict cookie 为第一方，
// 不会再被当作第三方拦截（否则 iframe 内会 401）。
export function HarnessFrame() {
  const { state } = useHarness();
  const frameRef = useRef<HTMLIFrameElement | null>(null);

  useEffect(() => {
    const frame = frameRef.current;
    if (!frame) return;
    if (state.frameUrl) frame.src = state.frameUrl;
  }, [state.frameUrl]);

  return (
    <div className={`frame-container${state.frameUrl ? "" : " hidden"}`} id="frame-container">
      <iframe
        id="harness-frame"
        title="Wall Harness Web UI"
        allow="clipboard-read; clipboard-write"
        ref={frameRef}
      ></iframe>
    </div>
  );
}
