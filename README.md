# Wall Harness Desk

[English](README.en.md) · 简体中文

[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](LICENSE)
[![Version](https://img.shields.io/badge/version-0.0.7-blue.svg)](package.json)
[![Platform](https://img.shields.io/badge/platform-Windows%20%7C%20macOS%20%7C%20Linux-lightgrey.svg)](#)

Wall Harness Desk 是基于 **Tauri v2** 构建的跨平台桌面客户端。使用 Rust、WebView 和系统原生能力，支持 macOS、Windows 与 Linux。

当前版本：0.0.7。代码与安装包在 **GitHub** 与 **Gitee** 双平台等权维护、同步发布：

- GitHub：<https://github.com/sduwall/wall-deepseek-harness-desk>（[Releases](https://github.com/sduwall/wall-deepseek-harness-desk/releases)）
- Gitee：<https://gitee.com/sduwall/wall-deepseek-harness-desk>（[Releases](https://gitee.com/sduwall/wall-deepseek-harness-desk/releases)）

两个平台均为正式发布渠道，不存在主备或镜像关系；安装包的发布节奏可能因平台审核略有差异。

参与贡献：[贡献指南](CONTRIBUTING.md) · [行为准则](CODE_OF_CONDUCT.md) · [安全策略](SECURITY.md) · [更新日志](CHANGELOG.md) · [第三方许可声明](THIRD_PARTY_NOTICES.zh-CN.md)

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
pnpm build:bundled       # 可选：把一个兼容版本的 dsh + Node 离线打进安装包（默认不内置）
pnpm build:bundled:debug # 同上，构建 debug 包
pnpm bundle:runtime      # 只准备离线运行时目录，不打包（便于检查/复用）
```

> pnpm v10.26+ / v11 默认不允许依赖运行 install/postinstall 脚本。esbuild 的 postinstall 已在 `pnpm-workspace.yaml` 的 `allowBuilds` 中显式批准；若安装时提示 `ERR_PNPM_IGNORED_BUILDS`（例如新增了带构建脚本的依赖），运行 `pnpm approve-builds` 或在 `pnpm-workspace.yaml` 的 `allowBuilds` 中把对应包置为 `true` 即可。

`dist/`（构建产物）与 `.logs/`（验证阶段临时日志，便于整体删除）均已在 `.gitignore` 中忽略，不会纳入提交。

## 构建

```bash
pnpm build
```

测试包构建使用 `pnpm build:debug`。这两个构建命令都会先把仓库 `dist/` 和 Tauri 本地 bundle 目录中的历史测试包移入系统废纸篓，因此每次构建完成后只保留最新输出；不会删除 GitHub Release 上的正式资产。

## 可选：离线内置 dsh 运行时（默认关闭）

默认构建（`pnpm build` / `pnpm build:debug`）**不包含** dsh 与 Node.js：安装包只有客户端本身（约 7–11 MB），首次启动时由用户联网下载隔离的 Node 与兼容版本的 dsh。这也是开源仓库与 GitHub Releases 官方产物的默认形态。

### 为什么开源发布包不内置 dsh

- dsh（`@deepseek-ai/dsh`）与 Node.js 是第三方运行时，单份约数百 MB，且各自有独立的许可与分发条款；把它们放进安装包和 git 历史会显著增加体积与合规成本。
- dsh 含 `node-pty`、`koffi` 等原生依赖，需要按操作系统与 CPU 架构分别准备二进制，跨平台维护成本高。
- dsh 版本迭代很快，内置包会迅速过时；而本项目同时支持“应用托管多版本”和“系统 dsh”，把单一版本固化进安装包反而会与多版本切换机制冲突。
- 因此**官方开源 Release 不会发布带内置 dsh 的安装包**。下面的能力仅提供给维护者、内部离线分发，或处于特殊网络环境、愿意自行承担体积与更新成本的用户。

### 自行构建离线包

```bash
# 默认：Node 取 src-tauri/src/config.rs 的 NODE_VERSION；
# dsh 取 npm 兼容区间（0.2.x，且不低于 DSH_COMPATIBLE_MIN）内的最高版本，
# 查不到 npm 清单时回退到随包兜底版本 DSH_VERSION（当前为 0.2.2-rc.5）。
# 若要固定为最保守的最低兼容版本，显式传 --dsh-version=0.2.2-rc.5（见下）。
pnpm build:bundled

# debug 包
pnpm build:bundled:debug

# 显式指定唯一的 dsh 版本（一次只能内置一个版本）
pnpm build:bundled -- --dsh-version=0.2.3-alpha.4

# 固定为最保守的最低兼容版本（即兼容下界 / 离线兜底版本，当前为 0.2.2-rc.5）
pnpm build:bundled -- --dsh-version=0.2.2-rc.5

# 透传 Tauri 打包参数，例如只打 NSIS、指定目标架构（pnpm 传参需要 --）
pnpm build:bundled -- --bundles nsis
pnpm build:bundled -- --target x86_64-pc-windows-msvc

# 指定 Node 版本 / npm 源 / Node 镜像 / 产物目录 / 强制重建
pnpm build:bundled -- --node-version=24.23.0 \
  --registry=https://registry.npmmirror.com \
  --node-mirror=https://cdn.npmmirror.com/binaries/node --force

# 只准备离线运行时目录、不调用 Tauri 打包（便于检查或复用）；参数与 build:bundled 相同
pnpm bundle:runtime -- --dsh-version=0.2.2-rc.5 --force
```

环境变量主要用于 CI 或直接调用脚本；`pnpm build:bundled` / `pnpm bundle:runtime` 已默认启用内置，无需再设 `DSH_BUNDLE`：

```bash
# bash / macOS / Linux
DSH_DSH_VERSION=0.2.3-alpha.4 \
DSH_NPM_REGISTRY=https://registry.npmmirror.com \
pnpm build:bundled
```

```powershell
# Windows PowerShell
$env:DSH_DSH_VERSION="0.2.3-alpha.4"
$env:DSH_NPM_REGISTRY="https://registry.npmmirror.com"
pnpm build:bundled
```

`scripts/bundle-runtime.mjs` 会把运行时准备到 `src-tauri/resources/bundled-runtime/`（该目录已在 `.gitignore` 忽略，不会提交），并生成 `manifest.json` 与单个 `runtime.zip` 归档。`src-tauri/tauri.bundled.conf.json` 仅在 `build:bundled` 时通过 `--config` 合并进 Tauri 的 resources 列表，且只映射 `manifest.json` 与 `runtime.zip` 两个文件；普通 `pnpm build` 不引用该目录，行为与之前完全一致。脚本会清理 `dsh/`、`node/` 下的其他版本目录，保证安装包内只有一份运行时。

准备运行时时，若本机应用数据目录下已经存在版本匹配的 dsh/Node（例如平时联网安装过），脚本会直接复制复用，不再重复下载；需要强制重新下载或重新压缩时加 `--force`。复制后会删除 `.d.ts`、`.js.map` 等类型声明与 sourcemap（不影响运行），以减小体积并规避超长路径。

随后脚本把 `dsh/`、`node/` 两个顶层目录打成 `runtime.zip`（归档内均为相对短路径），并在 `manifest.json` 写入 `archive`、`archive_size`、`archive_sha256`。之所以不把成千上万个散文件直接嵌入安装包，是因为 Windows 传统 260 字符路径限制会让 WiX/MSI 与 NSIS 在打包深层 `node_modules` 时失败，海量小文件也会明显拖慢构建；单归档把这些问题收敛为一次压缩与一次解压。以 dsh 0.2.3-alpha.4 + Node 24.23.0 为例，`runtime.zip` 约 201 MiB、debug NSIS 安装包约 195 MiB（release 通常更小），实际体积随内置版本与目标平台变化。

打包依赖系统的 `tar`：Windows 10 1803 及以上自带 bsdtar，macOS 自带；Linux 需安装 `tar` 与 `zip`（GNU tar 的 `-a` 会转调系统 `zip`）。

**必须在目标操作系统与 CPU 架构上构建**：dsh 的 `node-pty`、`koffi` 等包含原生二进制，无法在 Windows 上交叉编译出 macOS/Linux 产物，也不能跨架构（x64/arm64）混用。请分别在对应系统、对应架构的机器或 CI runner 上执行 `pnpm build:bundled`。macOS 未做开发者签名与公证时，用户首次打开需在“系统设置 → 隐私与安全性”中允许；Linux 运行还需具备 Tauri 依赖的 `libwebkit2gtk`、`libgtk` 等系统库（以 Tauri 官方文档为准）。

> 显式指定兼容区间之外的 dsh 版本时，构建脚本与首启安装都会给出警告，但**不会阻止**打包或安装；该版本可能无法被当前客户端正常驱动，风险由构建者自行承担。

### 安装后的行为

首次安装内置 dsh 时，客户端会先校验 `runtime.zip` 的文件名与 sha256，再用系统解压工具（Windows 优先自带 `tar.exe`、失败回退 PowerShell `Expand-Archive`；macOS/Linux 依次尝试 `unzip`、`tar`、`python3 -m zipfile`——Linux 的 GNU tar 不能直接解 zip，最小化系统也可能没有 `unzip`）把 `dsh/<版本>` 与 `node/<版本>` 解压到应用数据目录下可写的 `runtime/`（与联网安装完全相同的目录结构），随后即可离线启动。在 macOS/Linux 上，由于 Windows 打出的 zip 不携带 Unix 可执行位，解压后会自动给 `node` 二进制与 `node_modules/.bin/*` 启动脚本补上 `0755` 权限。解压在后台线程执行并先落临时目录，校验两个可执行文件存在后，再按组件同盘改名；已经完整的组件不会被重复覆盖，半成品也不会被版本扫描误判为“已安装”。校验失败、解压失败、资源缺失或操作系统/架构不匹配时，会自动回退到原有的联网下载流程。运行时仍可在“设置 → 高级 → 运行时来源”中切换、升级，或改用系统 dsh。

> 不要把 `src-tauri/resources/bundled-runtime/` 提交到仓库；在未确认第三方许可、安装包体积与后续更新策略之前，也不要把含内置运行时的安装包作为官方 Release 发布。

### 切换系统 dsh 失败时的自动回退

**触发范围仅限用户主动切换运行时**：在设置里选择“系统 dsh”、指定 / 移除自定义系统路径、切换内置版本等动作中，若新选的系统 dsh 无法启动，客户端才会按下面的策略自动回退。普通启动、手动重启与开机自启**不会**因为系统 dsh 损坏或超时就擅自更改来源——前端按既有策略重试（共 3 次，间隔从 1.5s 起线性递增），进程崩溃后的自动重启另有上限（5 次）；重试耗尽后把错误展示给用户，由用户决定是否切换来源。其中普通启动 / 重启遇到**静默超时**时的重试可在「设置 → 高级 → 运行时来源」底部通过「启动超时自动重试」关闭（默认开启）：关闭后首次判定超时即直接提示失败，不再重复等待；该开关只控制重试，不影响切换运行时的自动回退。

当用户主动切换到“系统 dsh”，或在“自动”模式下实际命中了系统 PATH / `DSH_BIN` 的 dsh 时，若出现以下两类情况且对应开关开启，客户端会自动切换到可用运行时：

- **明确损坏**：进程启动后立即退出，且 stderr 明确指向入口自身损坏（例如 `MODULE_NOT_FOUND` / `Cannot find module`、Windows 的“不是内部或外部命令 / 找不到文件”，或 spawn 阶段的 `ENOENT` / `EACCES`）。
- **静默挂起（启动超时）**：进程能被拉起，但在静默宽限（Web profile 为 150 秒；只要端口回过任何 HTTP 响应，就不再按“无响应”判死，而是继续等到总就绪上限 240 秒）内既没有输出 `dsh web:`、端口也没有任何 HTTP 响应，且当前不是终端 / TUI 型 profile。常见诱因是启动依赖挂起、锁文件残留，或 CPU / 内存被占满。

恢复动作：

1. 先终止挂起的进程树并确认端口释放（必要时清理残留的 dsh 进程），把 CPU、端口与锁让出来；
2. 弹出提示并发送系统通知，说明系统 dsh 无法运行或启动超时；
3. 把运行时来源**持久化**切换为“自动”（保留用户选定的系统路径、内置版本锁定与自定义路径，之后可在设置里一键切回系统 dsh）；
4. 优先复用已安装的托管版本或离线 `runtime.zip`，本机没有可用版本时再联网下载，随后自动重启 Harness。

**静默超时在一次应用会话内只自动回退一次**：若切换后仍再次静默超时（例如“自动”来源也回落到同一份系统 dsh，或可用运行时本身异常），客户端不会反复冷启动，而是停止自动切换并提示用户手动选择；用户在设置里主动重新选择系统来源（或选定另一份系统 dsh）后，该熔断会复位，新的选择仍享有一次自动兜底。明确损坏不受“只一次”限制——每次用户主动切到损坏版本时都会尝试恢复。

**损坏与超时是两个独立开关**：在「设置 → 高级 → 运行时来源」底部提供「切换时损坏自动回退」与「切换时超时自动回退」两个复选框（默认均开启，旧配置缺少字段时也视为开启）。关闭某一类后，切换遇到该类失败时不会自动更改来源、也不做回退重试，直接把原因展示给用户；另一类不受影响。无人值守的崩溃自愈守护在系统 dsh 明确损坏时同样受「损坏」开关约束：关闭后发送通知并挂起、等待用户手动启动；静默超时本就不进入崩溃自愈流程。用户手动选择任意运行时（自动 / 内置 / 系统）的动作本身不受开关限制。

端口被占用（进程仍在监听并返回 HTTP）、终端 / TUI 型 profile、工作台插件不兼容等**不属于运行时损坏或静默挂起**的情况不会触发自动切换，仍按原有错误提示展示，避免擅自更改用户的来源选择。

## 功能特性

- 启动、停止、重启 Harness；自动选择 `3080–3099` 端口；异步 HTTP 健康检查；stdout/stderr 日志；固定单窗口；透明自定义顶栏；菜单栏/系统托盘唤醒；Dock 图标开关；macOS、Windows、Linux 窗口控制。
- 为降低内存占用，应用提供多级内存释放策略（均在“设置 → 高级 → 内存与性能”中可开关）：关闭窗口到菜单栏/托盘时卸载 Harness 网页（释放 WebView 数百 MB 内存）；窗口失焦 20 秒后也自动卸载页面，回到窗口时重新加载；窗口可见但 Harness 持续空闲（约 10 分钟无事件、无交互）时自动重新加载页面，回收渲染进程长期运行累积的内存。同时为 Harness 后端限制 V8 堆上限，避免长时间运行的会话把内存撑到数 GB。这些操作都只释放渲染页面（WebView）的内存，Harness 后台服务与全部会话状态保持运行，重新加载后自动恢复。
- 应用内置任务提醒：通过订阅 Harness 的实时事件流，当 Harness 完成任务、向你提问或请求批准时，会在应用图标上显示角标（macOS Dock 角标 / Linux 启动器角标）并发送系统通知；仅当窗口未聚焦时才提醒，回到窗口后角标自动清除。可在“设置 → 高级 → 通知提醒”中分别开关。
- 应用界面支持国际化（中文 / English）：默认跟随系统语言，也可在“设置 → 通用 → 界面语言”手动切换；托盘菜单和系统通知会随语言一起切换。Harness 网页本身按系统语言显示（由 Harness 内部提供）。
- 主窗口支持快捷键缩放：macOS 使用 `⌘ +` / `⌘ -` / `⌘ 0`，Windows 和 Linux 使用 `Ctrl +` / `Ctrl -` / `Ctrl 0`，缩放范围为 75%–175%，设置会自动保存。
- macOS 会分别发布 Apple Silicon（arm64）和 Intel（x86_64）安装包，用户可按处理器架构下载；Windows 和 Linux 也会随版本提供对应安装包。

DeepSeek Harness 由 DeepSeek AI 开发。Wall Harness Desk 是独立的第三方项目，不隶属于 DeepSeek AI，也未获得其认可或赞助。

## 贡献与许可

欢迎通过 Issue 与 Pull Request 参与贡献，提交前请阅读[贡献指南](CONTRIBUTING.md)。本项目基于 [MIT 许可证](LICENSE)发布；本项目是 misswell 原始作品的衍生开发，归属与版权说明见 [NOTICE](NOTICE.zh-CN.md)，第三方依赖、运行时与系统级外部服务的许可说明见[第三方许可声明](THIRD_PARTY_NOTICES.zh-CN.md)，npm/Rust 依赖与内置运行时清单见[DEPENDENCIES.md](DEPENDENCIES.md)。安全漏洞请按[安全策略](SECURITY.md)私下报告，不要公开披露。

## 致谢与上游

本项目基于 [misswell/deepseek-harness-desk](https://github.com/misswell/deepseek-harness-desk)（MIT）二次开发，原始版权与许可声明完整保留于 [LICENSE](LICENSE) 与 [NOTICE](NOTICE.zh-CN.md)。感谢原作者 misswell 的开源工作。

## 外部服务（由服务端或用户自行提供）

桌面端本身**不内置、不下载**下列服务；它们用于云端管控、实时推送与可选的 AI 可观测能力：

- **dsh-manager**：云端管控台（OIDC 登录、能力目录、上报统计等），桌面端通过 HTTP / WebSocket 连接。部署、凭据与离线安装见 [dsh-manager 文档](https://github.com/sduwall/dsh-manager)。
- **Centrifugo**：实时推送服务，由 dsh-manager 通过 Docker Compose 编排，使用官方镜像 `centrifugo/centrifugo:v6.10.3`（Apache-2.0），配置由后端生成并挂载。
- **Langfuse**：AI 可观测为可选项，通过 `@sduwall/dsh-langfuse` 插件接入，可使用 Langfuse Cloud 或自行部署。Langfuse 核心采用 MIT 许可，其 `ee/` 等目录为单独的商业许可；自建与离线部署说明见 [dsh-manager 外部服务文档](https://github.com/sduwall/dsh-manager/blob/main/docs/EXTERNAL_SERVICES.zh-CN.md)。

## 关于维护者

由 [sduwall](https://github.com/sduwall) 维护，GitHub 与 Gitee 双平台等权维护：[GitHub](https://github.com/sduwall/wall-deepseek-harness-desk) · [Gitee](https://gitee.com/sduwall/wall-deepseek-harness-desk)。
