# 依赖与许可证说明（Wall Harness Desk 桌面客户端）

本文件列出 Tauri 桌面端的前端依赖（npm）、Rust 依赖（Cargo）以及随安装包/按需下载的运行时组件。

- 本项目自身代码基于 [MIT](LICENSE) 许可证发布；原始项目 misswell/deepseek-harness-desk 的版权与许可见 [LICENSE](LICENSE) 与 [NOTICE.md](NOTICE.md)。
- 完整的传递依赖与许可证清单请用文末命令生成；[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) 已汇总主要第三方组件的归属与分发边界。

## 1. 前端依赖（package.json）

Node.js ≥ 18（CI 使用 20）、pnpm 11（`packageManager` 已锁定 `pnpm@11.21.0`）。

### 1.1 运行时依赖（dependencies）

| 依赖 | 版本 | 用途 | 许可证 |
| --- | --- | --- | --- |
| react | ^18.3.1 | UI 框架 | MIT |
| react-dom | ^18.3.1 | React DOM 渲染 | MIT |
| recharts | ^2.13.0 | 图表（统计/趋势） | MIT |
| @tauri-apps/api | ^2.13.0 | Tauri 前端 IPC API | MIT OR Apache-2.0 |
| @tauri-apps/plugin-dialog | ^2.9.0 | 原生文件/目录选择对话框 | MIT OR Apache-2.0 |

### 1.2 开发/构建依赖（devDependencies）

| 依赖 | 版本 | 用途 | 许可证 |
| --- | --- | --- | --- |
| @tauri-apps/cli | ^2.13.0 | Tauri 构建/打包 CLI | MIT OR Apache-2.0 |
| @vitejs/plugin-react | ^4.3.4 | Vite React 支持 | MIT |
| vite | ^5.4.11 | 前端构建/开发服务器 | MIT |
| typescript | ^5.6.3 | 类型系统 | Apache-2.0 |
| @types/react | ^18.3.12 | React 类型 | MIT |
| @types/react-dom | ^18.3.1 | React DOM 类型 | MIT |

> 前端构建产物（`dist/`）会被嵌入 Tauri 安装包。对外分发安装包时，建议保留 npm 依赖的许可证文本，可用 `pnpm licenses list --prod` 或 `license-checker` 生成声明文件。

## 2. Rust 依赖（src-tauri/Cargo.toml）

Rust edition 2021，Tauri 2。以下为直接依赖（精确版本以 `Cargo.lock` 为准）。

| Crate | 版本 | 用途 | 许可证（以 Cargo 输出为准） |
| --- | --- | --- | --- |
| tauri | 2 | 桌面应用框架（tray-icon、macos-private-api、image-png） | MIT OR Apache-2.0 |
| tauri-build | 2（build-dependency） | 构建期代码生成 | MIT OR Apache-2.0 |
| tauri-plugin-opener | 2 | 打开外部链接/文件 | MIT OR Apache-2.0 |
| tauri-plugin-single-instance | 2.4.3 | 单实例运行 | MIT OR Apache-2.0 |
| tauri-plugin-notification | 2 | 系统通知 | MIT OR Apache-2.0 |
| tauri-plugin-dialog | 2.9.0 | 原生对话框 | MIT OR Apache-2.0 |
| serde / serde_json | 1 | 序列化/JSON | MIT OR Apache-2.0 |
| chrono | 0.4 | 时间处理 | MIT OR Apache-2.0 |
| reqwest | 0.12（rustls-tls、stream、multipart） | HTTP 客户端（使用 rustls，不依赖系统 OpenSSL） | MIT OR Apache-2.0 |
| tokio | 1（time/net/io-util/macros/rt） | 异步运行时 | MIT |
| tokio-tungstenite | 0.26 | WebSocket 客户端 | MIT OR Apache-2.0 |
| futures-util | 0.3 | 异步流/工具 | MIT OR Apache-2.0 |
| axum | 0.7（ws） | 本地 HTTP/WS 服务 | MIT |
| tower / tower-http | 0.5 / 0.6 | 中间件与静态文件服务 | MIT |
| network-interface | 2 | 本机网卡/IP 探测 | MIT OR Apache-2.0 |
| ring | 0.17 | 加密原语（TLS/签名） | ISC 风格（含 MIT/BSD 片段，见其 LICENSE） |
| base64 | 0.22 | Base64 编解码 | MIT OR Apache-2.0 |

macOS 专属依赖（仅 `cfg(target_os = "macos")` 时编译）：`objc2`、`objc2-foundation`、`objc2-app-kit`、`objc2-web-kit`，均为 MIT OR Apache-2.0。

> 未启用 Tauri 自动更新插件：未引入 `tauri-plugin-updater` / `@tauri-apps/plugin-updater`，`tauri.conf.json` 也无 `updater` 段与签名公钥，因此不存在更新公钥/签名配置项。版本升级通过重装安装包或自研的运行时替换脚本完成；若将来要启用端内自动更新，需先生成 updater 签名密钥对并在配置中登记公钥。

> 完整传递依赖（含 Tauri 平台相关 crate、WebKit/GTK 系统库绑定等）与许可证请用 `cargo license` 或 `cargo about` 生成。

## 3. 内置 / 按需下载的运行时组件

桌面端会在本地运行 DeepSeek Harness（dsh）与 Node.js 运行时。二者**不属于本仓库源码**，许可证与分发方式如下：

| 组件 | 当前版本（本地资源目录） | 分发方式 | 许可证 |
| --- | --- | --- | --- |
| Node.js | 24.23.0 | 首次运行按需下载；离线打包时可放入 `src-tauri/resources/bundled-runtime/node/`（该目录被 `.gitignore` 忽略，不入库） | MIT 风格（Node.js 许可证，含第三方组件声明） |
| @deepseek-ai/dsh | 0.2.3-alpha.4 | 同上，按需下载或离线内置；其 `package.json`/LICENSE 随包携带 | 以 DeepSeek 官方包内 LICENSE 为准 |

- 默认在线安装包**不重新分发** Node.js 与 dsh（见 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)）。
- 若制作**离线安装包**（`bundle:runtime` / `build:bundled`），会把上述运行时一并打包分发，此时必须：
  1. 保留 Node.js 与 dsh 各自的 LICENSE / NOTICE；
  2. 在安装包的"关于/第三方声明"中列出其名称、版本与许可证；
  3. 确认 dsh 官方许可证允许再分发（若为专有或限制再分发条款，离线包需改为首次运行下载）。

## 4. 对接的外部服务

| 服务 | 用途 | 许可证 |
| --- | --- | --- |
| dsh-manager 服务端 | 管控台 API、上报、目录、通知等 | MIT（独立仓库） |
| Centrifugo | 实时推送通道（可选） | Apache-2.0 |
| Langfuse | LLM 可观测性（可选） | MIT Expat（核心），EE 部分为商业许可 |

## 5. 生成完整许可证清单

```bash
# npm 生产依赖
pnpm install --frozen-lockfile
pnpm licenses list --prod

# Rust 依赖（需先安装 cargo-license：cargo install cargo-license）
cd src-tauri
cargo license --authors --do-not-bundle

# 或生成关于页面数据
cargo about generate about.hbs > third-party.html
```

## 6. 合规建议

1. 每次发布前重新生成 npm 与 Cargo 许可证清单，核对新增依赖的许可证兼容性（尤其注意 GPL/AGPL/SSPL/RSAL 类条款）。
2. 离线安装包必须附带 Node.js、dsh 及全部 Rust/npm 依赖的许可证文本。
3. `ring`、`reqwest(rustls)` 等加密组件的版本应跟随 `Cargo.lock` 定期更新（`cargo audit`）。
4. 本项目 MIT 许可证仅覆盖本仓库自有代码；`@deepseek-ai/dsh`、Node.js、第三方服务的权利归各自权利人所有。
