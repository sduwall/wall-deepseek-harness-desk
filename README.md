# DeepSeek Harness Desk

DeepSeek Harness Desk 是基于 **Tauri v2** 构建的跨平台桌面客户端。使用 Rust、WebView 和系统原生能力，支持 macOS、Windows 与 Linux。

当前版本：0.3.33。安装包请从 [GitHub Releases](https://github.com/misswell/deepseek-harness-desk/releases/latest) 下载。

## 开发

需要 Node.js 18+、pnpm（仓库通过 `package.json` 的 `packageManager` 字段锁定版本）、Rust 和 Cargo：

```bash
pnpm install
pnpm tauri dev
```

当前版本优先查找系统中的 `dsh`，也会兼容历史版本安装在应用支持目录中的 managed dsh。找不到时，点击“安装并启动”会自动下载隔离的 Node.js 并安装 DeepSeek Harness；也可以设置 `DSH_BIN` 指向已有可执行文件。

## 前端（Vite + React + TypeScript）

前端源码位于 `src/`，使用 Vite + React 18 + TypeScript 构建，产物输出到 `dist/`（`tauri.conf.json` 的 `frontendDist` 指向 `../dist`，dev 时走 `http://localhost:1420`）。

- `src/main.tsx`：应用入口，挂载 `HarnessProvider` 与 `App`，并注册 `pagehide` / `beforeunload` / `window-hidden` 以记住主题。
- `src/store.tsx`：集中状态（`HarnessProvider` 上下文），封装所有 Tauri 命令调用（`invoke`）、事件订阅（`listen`）与 UI 动作。
- `src/components/*`：UI 组件（HarnessFrame / StartupView / UpdateBanner / LogsPanel / SettingsPanel / Toast）。
- `src/lib/*`：Tauri 交互、主题、i18n 封装；`src/types.ts` 为共享类型。
- `src/index.html`：Vite 入口，保留首屏静态壳 + 预加载主题脚本，避免重新打开 WebView 时白屏；`public/styles.css` 在 dev 与 build 下均以 `/styles.css` 提供。
- `src/zoom.js`、`src/i18n.js`、`src/notification-prefs.js`、`src/update-banner.js` 为纯逻辑模块，保留 `.js` 以便既有 Node 测试（`tests/*.test.mjs`）直接 import。

## 常用脚本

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

## 功能特性

- 启动、停止、重启 Harness；自动选择 `3080–3099` 端口；异步 HTTP 健康检查；stdout/stderr 日志；固定单窗口；透明自定义顶栏；菜单栏/系统托盘唤醒；Dock 图标开关；macOS、Windows、Linux 窗口控制。
- 为降低内存占用，应用提供多级内存释放策略（均在“设置 → 高级 → 内存与性能”中可开关）：关闭窗口到菜单栏/托盘时卸载 Harness 网页（释放 WebView 数百 MB 内存）；窗口失焦 20 秒后也自动卸载页面，回到窗口时重新加载；窗口可见但 Harness 持续空闲（约 10 分钟无事件、无交互）时自动重新加载页面，回收渲染进程长期运行累积的内存。同时为 Harness 后端限制 V8 堆上限，避免长时间运行的会话把内存撑到数 GB。这些操作都只释放渲染页面（WebView）的内存，Harness 后台服务与全部会话状态保持运行，重新加载后自动恢复。
- 应用内置任务提醒：通过订阅 Harness 的实时事件流，当 Harness 完成任务、向你提问或请求批准时，会在应用图标上显示角标（macOS Dock 角标 / Linux 启动器角标）并发送系统通知；仅当窗口未聚焦时才提醒，回到窗口后角标自动清除。可在“设置 → 高级 → 通知提醒”中分别开关。
- 应用界面支持国际化（中文 / English）：默认跟随系统语言，也可在“设置 → 通用 → 界面语言”手动切换；托盘菜单和系统通知会随语言一起切换。Harness 网页本身按系统语言显示（由 Harness 内部提供）。
- 主窗口支持快捷键缩放：macOS 使用 `⌘ +` / `⌘ -` / `⌘ 0`，Windows 和 Linux 使用 `Ctrl +` / `Ctrl -` / `Ctrl 0`，缩放范围为 75%–175%，设置会自动保存。
- macOS 会分别发布 Apple Silicon（arm64）和 Intel（x86_64）安装包，用户可按处理器架构下载；Windows 和 Linux 也会随版本提供对应安装包。

DeepSeek Harness 由 DeepSeek AI 开发。DeepSeek Harness Desk 是独立的第三方项目，不隶属于 DeepSeek AI，也未获得其认可或赞助。

---

## 👨‍💻 作者的其他开源项目

**[MacPilot](https://github.com/misswell/MacPilot)** —— 开源 macOS 菜单栏效率工具箱（Swift 原生 · 零第三方依赖）：应用自动退出规则、BLE 靠近解锁、窗口切换器、剪贴板历史、平滑滚动、画中画、录屏、截图贴图等 11 合 1，Apple 公证签名，[免费下载](https://github.com/misswell/MacPilot/releases/latest)。觉得有用欢迎点个 Star ⭐
