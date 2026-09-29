import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

// Tauri expects a fixed dev port and ignores its own output noise so the Rust
// build log stays readable. The dev host can be overridden for mobile/emulator
// testing via TAURI_DEV_HOST.
const host = process.env.TAURI_DEV_HOST;

export default defineConfig({
  // The app source (entry index.html + TS modules) lives in `src/`, while the
  // built bundle lands one level up in `dist/` (which `tauri.conf.json`'s
  // `frontendDist` points at). Static assets served at `/` come from `public/`.
  root: "src",
  publicDir: "../public",
  plugins: [react()],
  // Prevent Vite from clearing the terminal so `tauri dev` logs stay visible.
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    host: host || false,
    hmr: host
      ? { protocol: "ws", host, port: 1421 }
      : undefined,
    watch: {
      // The Rust side is built by Cargo; never let Vite restart on its changes.
      ignored: ["**/src-tauri/**"],
    },
  },
  // 前端经应用内同源代理提供：desk 界面挂在 /desk/，dsh 挂在同源根 /。
  // 相对 base 会让资源落到 /assets 而与 dsh 的 /assets 冲突，故用绝对 /desk/。
  base: "/desk/",
  // Expose Tauri/App env vars to the client bundle.
  envPrefix: ["VITE_", "TAURI_"],
  build: {
    target: "es2021",
    // Relative to `root: "src"` → `tauri-app/dist`, matching `frontendDist`.
    outDir: "../dist",
    emptyOutDir: true,
    sourcemap: false,
  },
});
