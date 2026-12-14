# 第三方许可声明

[English](THIRD_PARTY_NOTICES.md) · 简体中文

本项目基于 MIT 许可证发布（见 [LICENSE](LICENSE)）。项目依赖或在运行时下载若干第三方软件。以下为非穷尽清单，具体许可证文本以各依赖随附的 LICENSE 为准。

## 主要直接依赖

- **Tauri**（`@tauri-apps/*`、Rust `tauri`）：MIT OR Apache-2.0 — <https://tauri.app>
- **React / React DOM**：MIT — <https://react.dev>
- **Vite、TypeScript、pnpm**：MIT
- **Rust crate**（如 `serde`、`tokio`、`reqwest`、`axum`、`tower`、`sha2`、`ring`、`chrono`、`network-interface`）：各自许可证不同，详见 `src-tauri/Cargo.lock` 与对应仓库。
- **Node.js**：首次运行时按需下载，许可证为 MIT 风格 — <https://nodejs.org>
- **`@deepseek-ai/dsh`（dsh）**：按需下载，**默认不内置**；其许可证与使用条款以其官方仓库 / npm 包为准。

默认发布包不重新分发 dsh 或 Node.js。若你自行构建离线内置包（`pnpm build:bundled`），需自行遵守 dsh、Node.js 及其原生依赖（如 `node-pty`、`koffi`）的许可证与分发条款。

## 系统级外部服务（不随桌面安装包分发）

下列服务由 dsh-manager 服务端编排，或由用户自行部署；桌面端不内置、不下载其二进制或镜像，因此不属于本安装包的再分发物。此处仅作归属与使用说明。

- **Centrifugo**（<https://github.com/centrifugal/centrifugo>）：Apache License 2.0。dsh-manager 默认通过官方镜像 `centrifugo/centrifugo:v6.10.3` 运行，未修改其源码；运行配置由 dsh-manager 后端生成并以挂载方式注入。若你修改 Centrifugo 并对外分发其镜像或源码，需按 Apache-2.0 保留版权、LICENSE 与 NOTICE，并标注所做修改。
- **Langfuse**（<https://github.com/langfuse/langfuse>）：核心代码采用 MIT Expat 许可（Copyright (c) 2023-2026 ClickHouse, Inc.）；但 `ee/`、`web/src/ee/`、`worker/src/ee/`、`packages/shared/src/server/ee/` 等目录适用其 `ee/LICENSE` 商业许可。桌面端仅通过 `@sduwall/dsh-langfuse` 插件以 OpenTelemetry 方式上报，不包含 Langfuse 源码或镜像。若你自行部署、修改或分发 Langfuse（尤其是包含 EE 目录的版本），请先确认相应授权；未经授权不得公开分发 EE 部分。
- **dsh-manager**：独立的服务端仓库（MIT），通过 HTTP/WebSocket 与桌面端通信，详见其仓库与部署文档。

## 生成完整许可清单

Rust 依赖（使用 [`cargo-about`](https://github.com/EmbarkStudios/cargo-about)）：

```bash
cargo install cargo-about
cargo about generate <你的模板.hbs> > THIRD_PARTY_LICENSES.html
```

前端依赖：

```bash
pnpm dlx license-checker --summary
# 或输出 JSON
pnpm dlx license-checker --json > licenses.json
```

每次公开发布前请重新生成并核对清单；若某依赖许可证要求随分发提供声明，请把生成的声明文件一并放入发布资产。

## 商标

“DeepSeek”“dsh”等名称是其各自权利人的商标或注册商标。本项目是独立的第三方客户端，不隶属于 DeepSeek AI，也未获得其认可或赞助。
