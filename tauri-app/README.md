# DeepSeek Harness Desk（Tauri）

这是 DeepSeek Harness Desk 0.3.33 的跨平台 Tauri v2 客户端。它使用一个固定的 `main` 窗口承载 Harness Web UI，窗口顶栏由 Tauri 原生拖动区域处理，并通过菜单栏/系统托盘唤醒隐藏窗口。

## 开发

需要 Node.js 18+、pnpm（仓库通过 `package.json` 的 `packageManager` 字段锁定版本）、Rust 和 Cargo：

```bash
pnpm install
pnpm tauri dev
```

当前版本优先查找系统中的 `dsh`，也会兼容历史版本安装在应用支持目录中的 managed dsh。找不到时，点击“安装并启动”会自动下载隔离的 Node.js 并安装 DeepSeek Harness；也可以设置 `DSH_BIN` 指向已有可执行文件。

## 前端（Vite + React + TypeScript）

前端源码位于 `tauri-app/src/`，使用 Vite + React 18 + TypeScript 构建，产物输出到 `tauri-app/dist/`（`tauri.conf.json` 的 `frontendDist` 指向 `../dist`，dev 时走 `http://localhost:1420`）。

- `src/main.tsx`：应用入口，挂载 `HarnessProvider` 与 `App`，并注册 `pagehide` / `beforeunload` / `window-hidden` 以记住主题。
- `src/store.tsx`：集中状态（`HarnessProvider` 上下文），封装所有 Tauri 命令调用（`invoke`）、事件订阅（`listen`）与 UI 动作。
- `src/components/*`：UI 组件（HarnessFrame / StartupView / UpdateBanner / LogsPanel / SettingsPanel / Toast）。
- `src/lib/*`：Tauri 交互、主题、i18n 封装；`src/types.ts` 为共享类型。
- `src/index.html`：Vite 入口，保留首屏静态壳 + 预加载主题脚本，避免重新打开 WebView 时白屏；`public/styles.css` 在 dev 与 build 下均以 `/styles.css` 提供。
- `src/zoom.js`、`src/i18n.js`、`src/notification-prefs.js`、`src/update-banner.js` 为纯逻辑模块，保留 `.js` 以便既有 Node 测试（`tests/*.test.mjs`）直接 import。

常用脚本：

```bash
pnpm install        # 安装依赖（react / vite / @tauri-apps/api / typescript）
pnpm dev            # 仅启动 Vite 开发服务器（http://localhost:1420）
pnpm build:ui       # Vite 生产构建 → dist/（可随时整体删除，重新构建即恢复）
pnpm typecheck      # tsc --noEmit 类型检查
pnpm tauri dev      # Vite 开发服务器 + Tauri 应用
pnpm build          # clean:packages && tauri build（beforeBuildCommand 自动先跑 build:ui）
pnpm build:debug    # 测试包构建（tauri build --debug）
```

> pnpm v10.26+ / v11 默认不允许依赖运行 install/postinstall 脚本。esbuild 的 postinstall 已在 `pnpm-workspace.yaml` 的 `allowBuilds` 中显式批准；若安装时提示 `ERR_PNPM_IGNORED_BUILDS`（例如新增了带构建脚本的依赖），运行 `pnpm approve-builds` 或在 `pnpm-workspace.yaml` 的 `allowBuilds` 中把对应包置为 `true` 即可。

`dist/`（构建产物）与 `.logs/`（验证阶段临时日志，便于整体删除）均已在 `.gitignore` 中忽略，不会纳入提交。

## 构建

```bash
pnpm build
```

测试包构建使用 `pnpm build:debug`。这两个构建命令都会先把仓库 `dist/` 和 Tauri 本地 bundle 目录中的历史测试包移入系统废纸篓，因此每次构建完成后只保留最新输出；不会删除 GitHub Release 上的正式资产。

图标由仓库中的 `Assets/DeepSeekHarnessIcon-Prepared-1024.png` 生成，macOS、Windows 和 Linux 包使用同一套品牌资源。macOS 发布时分别构建 Apple Silicon（arm64）和 Intel（x86_64）安装包。

主窗口支持快捷键缩放：macOS 使用 `⌘ +` / `⌘ -` / `⌘ 0`，Windows 和 Linux 使用 `Ctrl +` / `Ctrl -` / `Ctrl 0`，缩放范围为 75%–175%，设置会自动保存。

应用通过订阅 Harness 的实时事件流（`/api/events.mux` + `/api/events.host`）提供任务提醒：Harness 完成任务、向你提问或请求批准时，在应用图标上显示角标（macOS / Linux）并发送系统通知；仅当窗口未聚焦时提醒，回到窗口后角标自动清除。可在“设置 → 高级 → 通知提醒”中开关。

界面国际化：`src/i18n.js` 集中维护中文与英文文案，React 组件通过 `useHarness().t` 使用 `t()` 调用（`src/lib/i18n.ts` 提供 `makeTranslator` 封装），默认跟随系统语言，可在“设置 → 通用 → 界面语言”切换；托盘菜单与系统通知随语言同步切换。运行 `pnpm test:i18n` 可校验文案键完整性与一致性（会扫描全部 `.tsx` 组件源码中的 `t("...")` 调用）。
