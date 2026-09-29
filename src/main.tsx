import { createRoot } from "react-dom/client";
import { App } from "./App";
import { HarnessProvider } from "./store";
import { rememberColorScheme } from "./lib/theme";
import { listen } from "@tauri-apps/api/event";

// Persist the current theme before the WebView is destroyed/reloaded so a
// reopened window repaints in the right theme (no white flash). `pagehide`
// covers tab/window teardown; `beforeunload` covers in-page navigations.
window.addEventListener("pagehide", rememberColorScheme);
window.addEventListener("beforeunload", rememberColorScheme);

// The Rust side emits `window-hidden` when the native window is closed/hidden;
// remember the theme then too so the next open is correct.
listen("window-hidden", () => rememberColorScheme()).catch(() => {});

const container = document.getElementById("root");
if (container) {
  // StrictMode is intentionally omitted: its dev-only double-invoke would
  // register Tauri event listeners and intervals twice.
  createRoot(container).render(
    <HarnessProvider>
      <App />
    </HarnessProvider>,
  );
}
