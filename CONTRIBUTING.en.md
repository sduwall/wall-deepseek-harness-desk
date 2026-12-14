# Contributing Guide

English · [简体中文](CONTRIBUTING.md)

Thank you for your interest in Wall Harness Desk! This is a cross-platform desktop client built with Tauri v2, React, TypeScript and Rust. Issues, pull requests, documentation translations and tests are all welcome.

By participating, you agree to follow our [Code of Conduct](CODE_OF_CONDUCT.en.md).

## Table of Contents

- [Development Setup](#development-setup)
- [Common Commands](#common-commands)
- [Code Layout](#code-layout)
- [Commit Message Convention](#commit-message-convention)
- [Pull Request Workflow](#pull-request-workflow)
- [Cross-Platform Notes](#cross-platform-notes)
- [Do Not Commit](#do-not-commit)
- [Documentation and i18n](#documentation-and-i18n)

## Development Setup

- **Node.js** 18+ (LTS recommended)
- **pnpm** 11 (the version is pinned via the `packageManager` field; `corepack enable` can provide it)
- **Rust** stable toolchain (including `cargo`)
- Tauri system dependencies for your platform:
  - **Windows**: WebView2 (usually preinstalled on Windows 10/11) and the MSVC build tools
  - **macOS**: Xcode Command Line Tools
  - **Linux**: `libwebkit2gtk-4.1-dev`, `libayatana-appindicator3-dev`, `librsvg2-dev`, `patchelf`, etc. See the [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/).

```bash
pnpm install
pnpm tauri dev
```

> pnpm 10/11 blocks dependency install/postinstall scripts by default. If you see `ERR_PNPM_IGNORED_BUILDS`, run `pnpm approve-builds` and allow the required build scripts (e.g. esbuild).

## Common Commands

```bash
pnpm dev              # Vite dev server only (http://localhost:1420)
pnpm build:ui         # Build the frontend into dist/
pnpm typecheck        # TypeScript type checking
pnpm tauri dev        # Full desktop app (frontend + Rust)
pnpm build:debug      # Debug installer
pnpm build            # Release installer

# Rust tests and checks (run from src-tauri or pass --manifest-path)
cargo test --lib --features tauri/custom-protocol
cargo check --bins --features tauri/custom-protocol

# Frontend Node contract tests (tests/*.test.mjs)
pnpm test:bundle-runtime   # Example: offline runtime packaging script test
```

See `package.json` for the full script list.

## Code Layout

- `src/`: React frontend. `store.tsx` holds central state and Tauri command calls; `components/` contains UI components; `i18n.js` holds Chinese/English strings; `tests/` contains Node-runnable contract tests.
- `src-tauri/src/`: Rust backend. `lib.rs` registers commands and plugins; `dsh.rs` manages the Harness process lifecycle, probing, timeouts and recovery; `runtime.rs` handles runtime-source preferences, system dsh paths and auto-fallback; `models.rs` holds shared state.
- `scripts/`: build, offline-runtime packaging and diagnostic Node scripts.
- `docs/`: supplementary documentation and marketing assets.

When adding or changing a Rust command, update `src-tauri/capabilities/default.json` and the permission declarations under `src-tauri/permissions/` (Tauri v2 requires explicit permissions).

## Commit Message Convention

We use [Conventional Commits](https://www.conventionalcommits.org/), for example:

```
<type>: <short description>
```

Common types: `feat`, `fix`, `docs`, `test`, `refactor`, `build`, `ci`, `chore`.

Example: `fix: stop repeatedly cold-starting after a system dsh switch timeout`.

## Pull Request Workflow

1. Fork the repository and create a feature branch from the latest `main` (or the default branch).
2. Keep changes focused: one PR addresses one concern; avoid unrelated mass formatting.
3. Verify locally:
   - `pnpm typecheck`
   - `cargo test --lib --features tauri/custom-protocol`
   - relevant `pnpm test:*` scripts
   - for UI/process/packaging changes, run the app on the affected OS when possible.
4. Add both Chinese and English strings (`src/i18n.js`) and update docs for user-visible changes.
5. Fill in the PR template: motivation, implementation, testing and risks. Attach screenshots for UI changes.
6. For changes to runtime sources, auto-fallback, ports or process cleanup (sensitive state machines), describe edge cases and rollback options in the PR.

## Cross-Platform Notes

- The project supports Windows, macOS and Linux. Consider platform differences for paths, process trees, signals, executable bits and extraction tools (e.g. Windows has no Unix executable bit; minimal Linux images may lack `unzip`).
- Native dependencies such as `node-pty` and `koffi` cannot be cross-compiled between operating systems or CPU architectures; offline bundled runtimes must be built on the target OS and architecture.
- Do not hardcode developer usernames, absolute paths, tokens or signing identities in code or tests; use temporary directories or relative paths in test fixtures.

## Do Not Commit

- `node_modules/`, `target/`, `dist/`, `*.log`, `*.zip`, `src-tauri/resources/bundled-runtime/`
- Local update config `update.json` (may contain private tokens), `.env` and any secrets or private keys (the self-signed certificates under `scripts/fixtures/` are test-only and are an exception)
- Personal paths, real names, emails, internal release history or other information unrelated to open source

## Documentation and i18n

- Main user-facing docs are provided in both Chinese and English (e.g. `README.md` / `README.en.md`) with language switch links at the top.
- Add both languages to `src/i18n.js` for every new user-visible string; do not add only one language.
- Keep commands, version numbers and defaults in docs consistent with the code; mark uncertain behavior as "subject to the actual version".

Thank you for contributing!
