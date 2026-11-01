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
    // Relative to `root: "src"` → `dist`, matching `frontendDist`.
    outDir: "../dist",
    emptyOutDir: true,
    sourcemap: false,
    // recharts + d3 体积较大（min 后约 500KB）。图表实现隔离在独立模块并用
    // React.lazy 动态引入，Rollup 会沿动态 import 边界自动切出异步 chunk，
    // 首屏主包不含图表库。
    //
    // 注意：这里刻意不用 manualChunks 强制分包。Rollup 4 的 manualChunks
    // 默认会把被指派模块的依赖一并吸进该 chunk（onlyExplicitManualChunks=false），
    // 导致 react/react-dom 被拖进图表 chunk、首屏反而静态依赖它。依赖动态
    // import 边界自动切分才是正确姿势。
    // 图表库单包超过 500KB 属正常，把告警阈值上调到 1024 消除噪音。
    chunkSizeWarningLimit: 1024,
  },
});
