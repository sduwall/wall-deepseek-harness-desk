# Wall Harness Desk

English · [简体中文](README.md)

[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](LICENSE)
[![Version](https://img.shields.io/badge/version-0.0.7-blue.svg)](package.json)
[![Platform](https://img.shields.io/badge/platform-Windows%20%7C%20macOS%20%7C%20Linux-lightgrey.svg)](#)

Wall Harness Desk is a cross-platform desktop client built with **Tauri v2**. It uses Rust, WebView and native OS capabilities and supports macOS, Windows and Linux.

Current version: 0.0.7. Source code and installers are maintained equally on **GitHub** and **Gitee**:

- GitHub: <https://github.com/sduwall/wall-deepseek-harness-desk> ([Releases](https://github.com/sduwall/wall-deepseek-harness-desk/releases))
- Gitee: <https://gitee.com/sduwall/wall-deepseek-harness-desk> ([Releases](https://gitee.com/sduwall/wall-deepseek-harness-desk/releases))

Both are official channels with no primary/backup relationship; release timing may differ slightly due to platform review.

Contributing: [Contributing Guide](CONTRIBUTING.en.md) · [Code of Conduct](CODE_OF_CONDUCT.en.md) · [Security Policy](SECURITY.en.md) · [Changelog](CHANGELOG.en.md) · [Third-Party Notices](THIRD_PARTY_NOTICES.md)

## Development

You need Node.js 18+, pnpm (the version is pinned via the `packageManager` field), Rust and Cargo:

```bash
pnpm install
pnpm tauri dev
```

By default the app looks for a system `dsh`, and is also compatible with a managed `dsh` installed in the app support directory. If none is found, clicking "Install and start" downloads an isolated Node.js and installs DeepSeek Harness automatically. You can also set `DSH_BIN` to point to an existing executable.

## Frontend (Vite + React + TypeScript)

The frontend source is in `src/`. Vite + React 18 + TypeScript build into `dist/` (`frontendDist` in `tauri.conf.json` points to `../dist`; in dev it is served at `http://localhost:1420`).

- `src/main.tsx`: app entry; mounts `HarnessProvider` and `App`, and registers `pagehide` / `beforeunload` / `window-hidden` to remember the theme.
- `src/store.tsx`: central state (`HarnessProvider` context), wrapping all Tauri command invocations (`invoke`), event subscriptions (`listen`) and UI actions.
- `src/components/*`: UI components (HarnessFrame / StartupView / UpdateBanner / LogsPanel / SettingsPanel / Toast).
- `src/lib/*`: Tauri interaction, theme and i18n helpers; `src/types.ts` holds shared types.
- `src/index.html`: Vite entry with a static first-paint shell and a preloaded theme script to avoid a white flash when reopening the WebView; `public/styles.css` is served at `/styles.css` in both dev and build.
- `src/zoom.js`, `src/i18n.js`, `src/notification-prefs.js`, `src/update-banner.js` are plain-logic modules kept as `.js` so the existing Node tests (`tests/*.test.mjs`) can import them directly.

## Common scripts

```bash
pnpm install        # Install dependencies (react / vite / @tauri-apps/api / typescript)
pnpm dev            # Vite dev server only (http://localhost:1420)
pnpm build:ui       # Vite production build -> dist/ (safe to delete; rebuilt on demand)
pnpm typecheck      # tsc --noEmit
pnpm tauri dev      # Vite dev server + Tauri app
pnpm build          # clean:packages && tauri build (beforeBuildCommand runs build:ui first)
pnpm build:debug    # Debug build (tauri build --debug)
pnpm build:bundled       # Optional: bundle one compatible dsh + Node runtime into the installer (off by default)
pnpm build:bundled:debug # Same, debug build
pnpm bundle:runtime      # Only prepare the offline runtime directory, without packaging (for inspection/reuse)
```

> pnpm v10.26+ / v11 blocks dependency install/postinstall scripts by default. The esbuild postinstall is explicitly allowed in `pnpm-workspace.yaml` (`allowBuilds`). If you see `ERR_PNPM_IGNORED_BUILDS` (for example after adding a dependency with a build script), run `pnpm approve-builds` or set the package to `true` under `allowBuilds` in `pnpm-workspace.yaml`.

`dist/` (build output) and `.logs/` (temporary verification logs) are ignored in `.gitignore` and are never committed.

## Build

```bash
pnpm build
```

For a test build use `pnpm build:debug`. Both commands first move historical test packages in `dist/` and the Tauri local bundle directory to the system trash, so only the latest output remains; they never delete official assets on GitHub Release.

## Optional: offline bundled dsh runtime (disabled by default)

The default build (`pnpm build` / `pnpm build:debug`) does **not** include dsh or Node.js: the installer contains only the client itself (about 7–11 MB). On first launch it downloads an isolated Node and a compatible dsh from the network. This is also the default form of the open-source repository and official GitHub Release artifacts.

### Why official open-source releases do not bundle dsh

- dsh (`@deepseek-ai/dsh`) and Node.js are third-party runtimes, each hundreds of MB, with their own licenses and distribution terms. Bundling them into the installer and git history would significantly increase size and compliance cost.
- dsh includes native dependencies such as `node-pty` and `koffi`, which require separate binaries per OS and CPU architecture, raising cross-platform maintenance cost.
- dsh evolves quickly and a bundled version becomes outdated fast; the project already supports both "managed multi-version" and "system dsh", so pinning one version into the installer conflicts with the multi-version switching mechanism.
- Therefore **official open-source Releases never publish installers with a bundled dsh**. The capabilities below are provided for maintainers, internal offline distribution, or users in restricted networks who accept the size and update cost.

### Building an offline package yourself

```bash
# Default: Node version from NODE_VERSION in src-tauri/src/config.rs;
# dsh picks the highest version in the npm compatibility range (0.2.x, not below
# DSH_COMPATIBLE_MIN); if the npm manifest is unavailable, the built-in fallback
# DSH_VERSION (currently 0.2.2-rc.5) is used.
# To pin the most conservative minimum compatible version explicitly:
pnpm build:bundled

# Debug package
pnpm build:bundled:debug

# Pin exactly one dsh version (only one version can be bundled)
pnpm build:bundled -- --dsh-version=0.2.3-alpha.4

# Pin the conservative minimum compatible version (lower bound / offline fallback, currently 0.2.2-rc.5)
pnpm build:bundled -- --dsh-version=0.2.2-rc.5

# Pass Tauri packaging args, e.g. NSIS only or a target architecture (use -- for pnpm args)
pnpm build:bundled -- --bundles nsis
pnpm build:bundled -- --target x86_64-pc-windows-msvc

# Specify Node version / npm registry / Node mirror / output directory / force rebuild
pnpm build:bundled -- --node-version=24.23.0 \
  --registry=https://registry.npmmirror.com \
  --node-mirror=https://cdn.npmmirror.com/binaries/node --force

# Only prepare the offline runtime directory without invoking Tauri packaging
# (same arguments as build:bundled)
pnpm bundle:runtime -- --dsh-version=0.2.2-rc.5 --force
```

Environment variables are mainly for CI or direct script invocation; `pnpm build:bundled` / `pnpm bundle:runtime` enable bundling by default, so `DSH_BUNDLE` is not required:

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

`scripts/bundle-runtime.mjs` prepares the runtime into `src-tauri/resources/bundled-runtime/` (ignored by `.gitignore`) and generates `manifest.json` plus a single `runtime.zip`. `src-tauri/tauri.bundled.conf.json` is merged into Tauri's `resources` only via `--config` during `build:bundled`, mapping just `manifest.json` and `runtime.zip`; a normal `pnpm build` does not reference this directory and behaves exactly as before. The script cleans other version directories under `dsh/` and `node/`, ensuring only one runtime is inside the package.

When preparing the runtime, if a matching dsh/Node already exists in the local app-data directory (e.g. from normal online installation), the script copies and reuses it instead of downloading; use `--force` to re-download or re-compress. After copying, `.d.ts` and `.js.map` files are removed (they do not affect runtime) to reduce size and avoid overly long paths.

The script then archives the top-level `dsh/` and `node/` directories into `runtime.zip` (short relative paths inside the archive), and writes `archive`, `archive_size` and `archive_sha256` into `manifest.json`. Rather than embedding tens of thousands of loose files into the installer (which breaks WiX/MSI and NSIS on Windows' traditional 260-character path limit and slows builds), a single archive keeps extraction to one compression/decompression step. For dsh 0.2.3-alpha.4 + Node 24.23.0, `runtime.zip` is about 201 MiB and the debug NSIS installer about 195 MiB (release builds are usually smaller); actual size varies by version and platform.

Packaging depends on the system `tar`: Windows 10 1803+ ships bsdtar, macOS includes it, and Linux needs `tar` and `zip` (`tar -a` delegates to the system `zip`).

**Build on the target OS and CPU architecture**: dsh's `node-pty`, `koffi` and similar native binaries cannot be cross-compiled from Windows to macOS/Linux, nor mixed across architectures (x64/arm64). Run `pnpm build:bundled` on the corresponding OS/architecture machine or CI runner. On macOS, without developer signing and notarization, users must allow the app in "System Settings → Privacy & Security" on first open. On Linux, Tauri system libraries such as `libwebkit2gtk` and `libgtk` are required (see the official Tauri docs).

> Specifying a dsh version outside the compatible range only produces a warning from the build script and first-run installer; it does not block packaging or installation. Such a version may not be drivable by the current client, and the risk is borne by the builder.

### Behavior after installation

On first install of a bundled dsh, the client verifies the `runtime.zip` filename and SHA-256, then extracts `dsh/<version>` and `node/<version>` into a writable `runtime/` directory under app data using system extraction tools (Windows: built-in `tar.exe` first, falling back to PowerShell `Expand-Archive`; macOS/Linux: `unzip`, `tar`, then `python3 -m zipfile` — GNU tar on Linux cannot extract zip directly, and minimal systems may lack `unzip`). Extraction runs on a background thread into a temporary directory first; after verifying both executables exist, components are renamed atomically on the same volume. Complete components are not overwritten, and half-finished ones are not misdetected as "installed" by version scanning. On verification/extraction failure, missing resources or OS/architecture mismatch, the client falls back to the normal online download flow. The runtime source can still be switched, upgraded or changed to a system dsh in Settings → Advanced → Runtime source.

> Do not commit `src-tauri/resources/bundled-runtime/`. Until third-party licenses, installer size and update strategy are confirmed, do not publish installers containing the bundled runtime as official Releases.

### Auto-fallback when switching to a system dsh fails

**This applies only to user-initiated runtime switching**: when selecting "System dsh", adding/removing a custom system path, or switching a bundled version, the client falls back according to the policy below only if the newly selected system dsh cannot start. Normal starts, manual restarts and autostart do **not** change the source just because the system dsh is broken or times out — the frontend retries with the existing strategy (3 attempts, linear backoff starting at 1.5s), and process-crash auto-restart has its own cap (5). After retries are exhausted, the error is shown and the user decides whether to switch sources. Retries on **silent timeout** during a normal start/restart can be disabled via "Retry on startup timeout" under Settings → Advanced → Runtime source (on by default): when off, the first timeout is reported as a startup failure without further waiting. This toggle only controls retries and does not affect auto-fallback when switching runtimes.

When the user actively switches to "System dsh", or an "Auto" mode actually hits a system PATH / `DSH_BIN` dsh, the client automatically switches to an available runtime if either of the following occurs and the corresponding toggle is enabled:

- **Clearly broken**: the process exits immediately after start and stderr clearly points to an entry-level failure (e.g. `MODULE_NOT_FOUND` / `Cannot find module`, Windows "is not recognized as an internal or external command / cannot find the file", or spawn-stage `ENOENT` / `EACCES`).
- **Silent hang (startup timeout)**: the process can be spawned, but within the silent grace period (150s for a Web profile; if any HTTP response is received on the port, it is no longer judged "unresponsive" and the client waits up to the total readiness deadline of 240s) it neither prints `dsh web:` nor responds over HTTP, and the current profile is not a terminal/TUI profile. Common causes are hung startup dependencies, stale lock files, or CPU/memory exhaustion.

Recovery steps:

1. Terminate the hung process tree and confirm the port is released (cleaning up leftover dsh processes if necessary) to free CPU, ports and locks;
2. Show a prompt and send a system notification explaining that the system dsh cannot run or timed out;
3. Persistently switch the runtime source to "Auto" (the selected system path, bundled-version lock and custom paths are preserved, so the user can switch back to the system dsh with one click later);
4. Prefer an already installed managed version or the offline `runtime.zip`; if none is available locally, download online, then restart Harness automatically.

**Silent timeout falls back at most once per app session**: if it times out again after switching (for example "Auto" also falls back to the same system dsh, or the available runtime itself is abnormal), the client does not repeatedly cold-start; it stops auto-switching and asks the user to choose manually. The circuit breaker resets when the user actively re-selects a system source (or picks another system dsh), and the new choice gets one automatic fallback. A clearly broken entry is not limited to "once" — every time the user actively switches to a broken version, recovery is attempted.

**Broken and timeout are independent toggles**: at the bottom of Settings → Advanced → Runtime source there are two checkboxes, "Auto-fallback when switching to a broken dsh" and "Auto-fallback when switching times out" (both on by default; missing fields in old configs are treated as on). Turning one off means a switch failure of that type does not change the source or retry, and the reason is shown directly; the other type is unaffected. The unattended crash supervisor is also governed by the "broken" toggle for clearly broken system dsh: when off it sends a notification and waits for a manual start; silent timeouts never enter the crash-supervision flow. The user's manual choice of any runtime (Auto / Bundled / System) is not restricted by these toggles.

A port already in use (the process is listening and returning HTTP), a terminal/TUI profile, or an incompatible workbench plugin are **not** runtime corruption or a silent hang; they do not trigger auto-switching and are shown as ordinary errors, avoiding unauthorized source changes.

## Features

- Start, stop and restart Harness; automatically choose a port in `3080–3099`; async HTTP health checks; stdout/stderr logs; single fixed window; transparent custom title bar; menu-bar/tray wake; Dock icon toggle; macOS/Windows/Linux window controls.
- To reduce memory usage, the app provides multi-level release strategies (toggleable under "Settings → Advanced → Memory & performance"): unload the Harness web page when closing the window to the menu bar/tray (freeing hundreds of MB of WebView memory); unload the page 20s after the window loses focus and reload on return; when the window is visible but Harness has been idle for about 10 minutes with no events or interaction, reload the page automatically to reclaim renderer memory accumulated over a long session. A V8 heap cap is also applied to the Harness backend to prevent memory from growing to several GB. These actions only release the rendered page (WebView) memory; the Harness backend service and all session state keep running and are restored after reload.
- Built-in task reminders: by subscribing to Harness's real-time event stream, the app shows a badge on the icon when Harness completes a task, asks a question or requests approval, and sends a system notification; reminders are only shown when the window is not focused, and the badge clears when the window returns. Each can be toggled under "Settings → Advanced → Notifications".
- The UI supports i18n (Chinese / English): it follows the system language by default and can be changed manually under "Settings → General → Language"; tray menus and system notifications switch language too. The Harness web page itself follows the system language (provided by Harness internally).
- Main-window keyboard zoom: macOS `⌘ +` / `⌘ -` / `⌘ 0`, Windows and Linux `Ctrl +` / `Ctrl -` / `Ctrl 0`, range 75%–175%; the setting is saved automatically.
- macOS publishes separate Apple Silicon (arm64) and Intel (x86_64) installers; Windows and Linux packages are provided as well.

DeepSeek Harness is developed by DeepSeek AI. Wall Harness Desk is an independent third-party project and is not affiliated with, endorsed by, or sponsored by DeepSeek AI.

## Contributing & License

Issues and pull requests are welcome; please read the [Contributing Guide](CONTRIBUTING.en.md) before submitting. The project is released under the [MIT License](LICENSE). It is a derivative work of the original project by misswell; see [NOTICE](NOTICE.md) for attribution, and [Third-Party Notices](THIRD_PARTY_NOTICES.md) for dependencies, runtimes and system-level external services. The npm/Rust dependency list and bundled runtimes are documented in [DEPENDENCIES.md](DEPENDENCIES.md) (currently in Chinese). Please report security vulnerabilities privately as described in the [Security Policy](SECURITY.en.md); do not disclose them publicly.

## Acknowledgements & Upstream

This project is a derivative work of [misswell/deepseek-harness-desk](https://github.com/misswell/deepseek-harness-desk) (MIT). The original copyright and license notices are preserved in [LICENSE](LICENSE) and [NOTICE](NOTICE.md). Thanks to the original author misswell for the open-source work.

## External Services (provided by the server or the user)

The desktop app does **not** bundle or download the following services. They provide cloud management, real-time push and optional AI observability:

- **dsh-manager**: the cloud management console (OIDC sign-in, capability catalog, reporting and statistics). The desktop app connects over HTTP/WebSocket. See the [dsh-manager docs](https://github.com/sduwall/dsh-manager) for deployment, credentials and offline installation.
- **Centrifugo**: real-time push service orchestrated by dsh-manager via Docker Compose, using the official image `centrifugo/centrifugo:v6.10.3` (Apache-2.0); its configuration is generated by the backend and mounted.
- **Langfuse**: optional AI observability integrated through the `@sduwall/dsh-langfuse` plugin. You can use Langfuse Cloud or self-host it. The Langfuse core is MIT-licensed, while its `ee/` directories carry a separate commercial license. See the [external services guide](https://github.com/sduwall/dsh-manager/blob/main/docs/EXTERNAL_SERVICES.md) for self-hosting and offline deployment.

## Maintainer

Maintained by [sduwall](https://github.com/sduwall), with GitHub and Gitee as equal, co-primary platforms: [GitHub](https://github.com/sduwall/wall-deepseek-harness-desk) · [Gitee](https://gitee.com/sduwall/wall-deepseek-harness-desk).
