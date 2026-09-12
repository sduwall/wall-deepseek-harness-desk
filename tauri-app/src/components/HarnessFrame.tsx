import { useEffect, useRef } from "react";
import { useHarness } from "../store";

// Renders the Harness iframe. The iframe `src` is derived from `state.frameUrl`
// (computed by the store whenever the running process/URL changes, including
// the restart case where the same URL serves a different process and must be
// force-reloaded). The loading overlay is hidden on first paint of the frame.
export function HarnessFrame() {
  const { state, t, bindFrameZoomShortcuts } = useHarness();
  const frameRef = useRef<HTMLIFrameElement>(null);

  const running = state.phase === "running" && state.status?.running === true;

  useEffect(() => {
    const frame = frameRef.current;
    if (!frame) return;
    if (!state.frameUrl) {
      frame.removeAttribute("src");
      return;
    }
    const current = frame.getAttribute("src") || "";
    if (current === state.frameUrl) {
      // Same URL as the loaded page but a different Harness process: blank the
      // frame first so assigning the identical src forces a fresh navigation.
      frame.removeAttribute("src");
      frame.src = state.frameUrl;
    } else {
      frame.src = state.frameUrl;
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [state.frameUrl]);

  const handleLoad = () => {
    document.getElementById("frame-loading")?.classList.add("hidden");
    bindFrameZoomShortcuts(frameRef.current?.contentWindow ?? null);
  };

  const handleError = () => {
    const loading = document.getElementById("frame-loading");
    if (loading) {
      loading.textContent = t("frame.failed");
      loading.classList.remove("hidden");
    }
  };

  return (
    <div className={`frame-container${running ? "" : " hidden"}`} id="frame-container">
      <div className="frame-loading" id="frame-loading">
        {t("frame.loading")}
      </div>
      <iframe
        id="harness-frame"
        title="Wall Harness Web UI"
        allow="clipboard-read; clipboard-write"
        ref={frameRef}
        onLoad={handleLoad}
        onError={handleError}
      ></iframe>
    </div>
  );
}
