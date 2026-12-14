# 贡献指南

[English](CONTRIBUTING.en.md) · 简体中文

感谢你对 Wall Harness Desk 的兴趣！本项目是一个基于 Tauri v2 + React + TypeScript + Rust 的跨平台桌面客户端，欢迎提交 Issue、Pull Request、文档翻译与测试用例。

参与本项目即表示你同意遵守[《行为准则》](CODE_OF_CONDUCT.md)。

## 目录

- [开发环境](#开发环境)
- [常用命令](#常用命令)
- [代码结构](#代码结构)
- [提交信息规范](#提交信息规范)
- [Pull Request 流程](#pull-request-流程)
- [跨平台注意事项](#跨平台注意事项)
- [不要提交的内容](#不要提交的内容)
- [文档与国际化](#文档与国际化)

## 开发环境

- **Node.js** 18 或更高版本（推荐 LTS）
- **pnpm** 11（仓库通过 `packageManager` 字段锁定版本，可用 `corepack enable` 后自动使用）
- **Rust** stable 工具链（含 `cargo`）
- 各平台的 Tauri 系统依赖：
  - **Windows**：WebView2（Windows 10/11 通常已内置）、MSVC 构建工具
  - **macOS**：Xcode Command Line Tools
  - **Linux**：`libwebkit2gtk-4.1-dev`、`libayatana-appindicator3-dev`、`librsvg2-dev`、`patchelf` 等，以 [Tauri 官方文档](https://v2.tauri.app/start/prerequisites/)为准

```bash
pnpm install
pnpm tauri dev
```

> pnpm 10/11 默认禁止依赖运行 install/postinstall 脚本。若提示 `ERR_PNPM_IGNORED_BUILDS`，运行 `pnpm approve-builds` 并放行必要的构建脚本（如 esbuild）。

## 常用命令

```bash
pnpm dev              # 仅启动 Vite 前端开发服务器（http://localhost:1420）
pnpm build:ui         # 构建前端到 dist/
pnpm typecheck        # TypeScript 类型检查
pnpm tauri dev        # 启动完整桌面应用（前端 + Rust）
pnpm build:debug      # 构建 debug 安装包
pnpm build            # 构建正式安装包

# Rust 侧测试与检查（在 src-tauri 目录或用 --manifest-path）
cargo test --lib --features tauri/custom-protocol
cargo check --bins --features tauri/custom-protocol

# 前端 Node 契约测试（tests/*.test.mjs）
pnpm test:bundle-runtime   # 示例：离线运行时打包脚本测试
```

完整脚本见 `package.json`。

## 代码结构

- `src/`：React 前端。`store.tsx` 集中状态与 Tauri 命令调用；`components/` 为 UI 组件；`i18n.js` 为中英文案；`tests/` 为可直接用 Node 运行的契约测试。
- `src-tauri/src/`：Rust 后端。`lib.rs` 注册命令与插件，`dsh.rs` 负责 Harness 进程生命周期、探活、超时与恢复，`runtime.rs` 负责运行时来源偏好、系统 dsh 路径与自动回退，`models.rs` 为共享状态。
- `scripts/`：构建、离线运行时打包、诊断等 Node 脚本。
- `docs/`：补充文档与营销素材。

修改 Rust 命令时，请同步更新 `src-tauri/capabilities/default.json` 与 `src-tauri/permissions/` 下的权限声明（Tauri v2 要求显式授权）。

## 提交信息规范

采用 [Conventional Commits](https://www.conventionalcommits.org/)，建议格式：

```
<type>: <简短描述>
```

常用 `type`：`feat`（新功能）、`fix`（缺陷修复）、`docs`（文档）、`test`（测试）、`refactor`（重构）、`build`/`ci`（构建与 CI）、`chore`（杂项）。

示例：`fix: 切换系统 dsh 超时后不再重复冷启动`。

## Pull Request 流程

1. Fork 仓库并从最新 `main`（或默认分支）创建特性分支。
2. 保持改动聚焦：一个 PR 只解决一类问题，避免无关的大规模格式化。
3. 本地验证通过：
   - `pnpm typecheck`
   - `cargo test --lib --features tauri/custom-protocol`
   - 与改动相关的 `pnpm test:*`
   - 涉及 UI/进程/打包的改动，尽量在对应操作系统上实际运行验证。
4. 为用户可见的改动补充中英文案（`src/i18n.js`）与必要的文档。
5. 提交 PR 时填写模板，说明**改动动机、实现方式、测试方法与风险**；若有界面变化，请附截图。
6. 如改动涉及运行时来源、自动回退、端口、进程清理等敏感状态机，请在 PR 描述中说明边界条件与回滚方式。

## 跨平台注意事项

- 本项目支持 Windows、macOS、Linux。涉及路径、进程树、信号、权限位、解压工具时，请考虑三平台差异（例如 Windows 无 Unix 可执行位、Linux 最小化系统可能缺少 `unzip`）。
- dsh 的 `node-pty`、`koffi` 等含原生二进制，**无法跨操作系统或跨 CPU 架构交叉编译**；离线内置包必须在目标系统与架构上构建。
- 不要在代码或测试中硬编码开发者本机用户名、绝对路径、令牌或签名身份；测试夹具请使用临时目录或相对路径。

## 不要提交的内容

- `node_modules/`、`target/`、`dist/`、`*.log`、`*.zip`、`src-tauri/resources/bundled-runtime/`
- 本地更新配置 `update.json`（可能含私人令牌）、`.env` 及任何密钥、证书私钥（`scripts/fixtures/` 下仅用于本地测试的自签证书除外）
- 个人路径、真实姓名、邮箱、内部发布记录等与开源无关的信息

## 文档与国际化

- 面向用户的主要文档同时提供中文与英文版本（如 `README.md` / `README.en.md`），并在文件顶部互相链接。
- 新增用户可见文案时，中英文必须同时添加到 `src/i18n.js`，不要只写一种语言。
- 文档中的命令、版本号、默认值与实际代码保持一致；不确定的行为请标注为“以实际版本为准”。

再次感谢你的贡献！
