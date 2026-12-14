#!/usr/bin/env node
// 可选的「离线内置运行时」构建脚本。
//
// 默认构建（pnpm build / build:debug）不会调用本脚本，安装包只含客户端 UI，
// dsh 与 Node 在首次启动时联网下载。只有显式开启内置打包时才会：
//   1. 解析（或使用显式指定的）dsh 版本；
//   2. 优先复用本机已安装的同版本运行时，否则下载匹配的 Node；
//   3. 用该 Node 把 @deepseek-ai/dsh 安装到 staging 目录；
//   4. 生成 manifest.json，供 Tauri resources 打进安装包、供首启离线复制。
//
// 一次只内置一个 dsh 版本（dsh/<version> 与 node/<version> 各一份）。
// 显式指定兼容区间外的版本时只警告、不阻止（作者自担风险）。
//
// 纯函数（parseArgs / 版本比较 / 兼容过滤 / config 解析 / URL 拼接 / 本地复用）
// 导出供 tests/bundle-runtime.test.mjs 直接测试；只有作为脚本直接运行时才执行 main。

import { spawnSync, spawn } from "node:child_process";
import { createHash } from "node:crypto";
import {
  createReadStream,
  createWriteStream,
  cpSync,
  existsSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  rmSync,
  renameSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { pipeline } from "node:stream/promises";
import { Readable } from "node:stream";
import { dirname, join, resolve } from "node:path";
import os from "node:os";
import { fileURLToPath } from "node:url";

const __dirname = dirname(fileURLToPath(import.meta.url));
export const APP_ROOT = resolve(__dirname, "..");
const CONFIG_RS = join(APP_ROOT, "src-tauri", "src", "config.rs");
export const DEFAULT_OUT_DIR = join("src-tauri", "resources", "bundled-runtime");
// 运行时被打成单个 zip 作为 Tauri resource：node_modules 路径极深（300+ 字符），
// 散文件会让 WiX/MSI 与 NSIS 的 makensis 因传统 260 路径限制打包失败。
// zip 内部只保留相对短路径，安装包构建与首启解压都不再触碰超长源路径。
export const ARCHIVE_NAME = "runtime.zip";
// zip 内顶层目录（相对 staging 根）；manifest.json 不打进归档，单独作为 resource。
export const ARCHIVE_ENTRY_ROOTS = ["dsh", "node"];
const DEFAULT_NPM_REGISTRY = "https://registry.npmjs.org";
const DEFAULT_NODE_MIRROR = "https://cdn.npmmirror.com/binaries/node";

// ---------------------------------------------------------------------------
// 版本解析 / 比较（口径与 src-tauri/src/version.rs 保持一致）
// ---------------------------------------------------------------------------

export function parseVersion(value) {
  const raw = String(value ?? "").trim().replace(/^[vV]/, "");
  const dash = raw.indexOf("-");
  const coreStr = dash === -1 ? raw : raw.slice(0, dash);
  const preStr = dash === -1 ? "" : raw.slice(dash + 1);
  const core = coreStr
    .split(".")
    .map((part) => {
      const n = Number.parseInt(part, 10);
      return Number.isFinite(n) ? n : 0;
    });
  const prerelease = preStr.split(".").filter(Boolean);
  return { raw, core, prerelease };
}

// 返回 -1 / 0 / 1，语义同 Rust compare_versions：
// 数字段按数值比；正式版（无 prerelease）高于预发布；预发布段数字 < 字符串。
export function compareVersions(a, b) {
  const left = parseVersion(a);
  const right = parseVersion(b);
  const coreLen = Math.max(left.core.length, right.core.length);
  for (let i = 0; i < coreLen; i += 1) {
    const x = left.core[i] ?? 0;
    const y = right.core[i] ?? 0;
    if (x !== y) return x < y ? -1 : 1;
  }
  if (left.prerelease.length === 0 && right.prerelease.length > 0) return 1;
  if (left.prerelease.length > 0 && right.prerelease.length === 0) return -1;
  const preLen = Math.max(left.prerelease.length, right.prerelease.length);
  for (let i = 0; i < preLen; i += 1) {
    const x = left.prerelease[i];
    const y = right.prerelease[i];
    if (x === undefined) return -1;
    if (y === undefined) return 1;
    const xNumeric = /^\d+$/.test(x);
    const yNumeric = /^\d+$/.test(y);
    if (xNumeric && yNumeric) {
      const dx = Number(x);
      const dy = Number(y);
      if (dx !== dy) return dx < dy ? -1 : 1;
    } else if (xNumeric && !yNumeric) {
      return -1;
    } else if (!xNumeric && yNumeric) {
      return 1;
    } else if (x !== y) {
      return x < y ? -1 : 1;
    }
  }
  return 0;
}

const SAFE_VERSION_RE = /^v?\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?$/;

export function isSafePackageVersion(version) {
  return SAFE_VERSION_RE.test(String(version ?? "").trim());
}

// 与 Rust is_compatible_dsh_version 同口径：主/次版本匹配，且不低于兼容下界。
export function isCompatibleVersion(version, compat) {
  if (!isSafePackageVersion(version)) return false;
  const { core } = parseVersion(version);
  if (core.length < 2) return false;
  return (
    core[0] === compat.major &&
    core[1] === compat.minor &&
    compareVersions(version, compat.min) >= 0
  );
}

// 从 npm 版本清单里选兼容区间内的最高版本；没有则返回 null。
export function selectHighestCompatible(versions, compat) {
  const compatible = (versions || []).filter((v) => isCompatibleVersion(v, compat));
  if (compatible.length === 0) return null;
  return compatible.sort((a, b) => compareVersions(a, b)).at(-1);
}

// 从 config.rs 文本解析常量，避免在 Node 侧硬编码一份会漂移的版本号。
export function parseConfigConstants(configRs) {
  const num = (name) => {
    const m = configRs.match(new RegExp(`pub\\(crate\\)\\s+const\\s+${name}\\s*:\\s*u64\\s*=\\s*(\\d+)`));
    return m ? Number(m[1]) : null;
  };
  const str = (name) => {
    const m = configRs.match(new RegExp(`pub\\(crate\\)\\s+const\\s+${name}\\s*:\\s*&str\\s*=\\s*"([^"]+)"`));
    return m ? m[1] : null;
  };
  return {
    nodeVersion: str("NODE_VERSION"),
    dshFallback: str("DSH_VERSION"),
    packageName: str("DSH_PACKAGE") ?? "@deepseek-ai/dsh",
    major: num("DSH_COMPATIBLE_MAJOR"),
    minor: num("DSH_COMPATIBLE_MINOR"),
    min: str("DSH_COMPATIBLE_MIN"),
  };
}

// ---------------------------------------------------------------------------
// 参数解析
// ---------------------------------------------------------------------------

const ENABLE_FLAGS = new Set(["--with-runtime", "--bundle-dsh", "--with-dsh", "--bundle"]);
const VALUE_FLAGS = new Set([
  "--dsh-version",
  "--node-version",
  "--registry",
  "--node-mirror",
  "--out",
  "--local-runtime-dir",
]);

export function parseArgs(argv, env = process.env) {
  const opts = {
    enabled: false,
    help: false,
    build: false,
    debug: false,
    force: false,
    clean: false,
    dshVersion: null,
    nodeVersion: null,
    registry: null,
    nodeMirror: null,
    outDir: null,
    localRuntimeDir: null,
    // 不属于本脚本的参数（如 --target、--bundles）原样透传给 tauri build。
    tauriArgs: [],
  };

  const setValue = (flag, value) => {
    switch (flag) {
      case "--dsh-version":
        opts.dshVersion = value;
        break;
      case "--node-version":
        opts.nodeVersion = value;
        break;
      case "--registry":
        opts.registry = value;
        break;
      case "--node-mirror":
        opts.nodeMirror = value;
        break;
      case "--out":
        opts.outDir = value;
        break;
      case "--local-runtime-dir":
        opts.localRuntimeDir = value;
        break;
      default:
        break;
    }
  };

  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--help" || arg === "-h") {
      opts.help = true;
    } else if (ENABLE_FLAGS.has(arg)) {
      opts.enabled = true;
    } else if (arg === "--build") {
      opts.build = true;
    } else if (arg === "--debug") {
      opts.debug = true;
    } else if (arg === "--force") {
      opts.force = true;
    } else if (arg === "--clean") {
      opts.clean = true;
    } else if (arg.startsWith("--")) {
      const eq = arg.indexOf("=");
      if (eq !== -1) {
        const flag = arg.slice(0, eq);
        if (VALUE_FLAGS.has(flag)) {
          setValue(flag, arg.slice(eq + 1));
        } else {
          opts.tauriArgs.push(arg);
        }
      } else if (VALUE_FLAGS.has(arg)) {
        const next = argv[i + 1];
        if (next === undefined || next.startsWith("--")) {
          throw new Error(`参数 ${arg} 需要一个值`);
        }
        setValue(arg, next);
        i += 1;
      } else {
        // 未知开关：当作 tauri 参数透传；若下一个 token 是值则一并带上。
        opts.tauriArgs.push(arg);
        const next = argv[i + 1];
        if (next !== undefined && !next.startsWith("-")) {
          opts.tauriArgs.push(next);
          i += 1;
        }
      }
    }
  }

  // 环境变量兜底（CI / 不便于传参的场景）。
  if (!opts.enabled && ["1", "true", "yes"].includes(String(env.DSH_BUNDLE ?? "").toLowerCase())) {
    opts.enabled = true;
  }
  if (!opts.dshVersion && env.DSH_DSH_VERSION) opts.dshVersion = env.DSH_DSH_VERSION;
  if (!opts.nodeVersion && env.DSH_NODE_VERSION) opts.nodeVersion = env.DSH_NODE_VERSION;
  if (!opts.registry && env.DSH_NPM_REGISTRY) opts.registry = env.DSH_NPM_REGISTRY;
  if (!opts.nodeMirror && env.DSH_NODE_MIRROR) opts.nodeMirror = env.DSH_NODE_MIRROR;
  if (!opts.outDir && env.DSH_BUNDLE_DIR) opts.outDir = env.DSH_BUNDLE_DIR;
  if (!opts.localRuntimeDir && env.DSH_LOCAL_RUNTIME_DIR) {
    opts.localRuntimeDir = env.DSH_LOCAL_RUNTIME_DIR;
  }

  // 只要显式给了版本/目录等构建参数，也视为要求启用，避免“传了版本却没反应”。
  if (
    !opts.enabled &&
    (opts.dshVersion ||
      opts.nodeVersion ||
      opts.registry ||
      opts.nodeMirror ||
      opts.outDir ||
      opts.localRuntimeDir)
  ) {
    opts.enabled = true;
  }

  return opts;
}

export function helpText() {
  return `用法：node scripts/bundle-runtime.mjs [选项]

默认不内置 dsh（保持首启联网下载）。显式开启后才会准备离线运行时：

  --with-runtime            启用内置打包（也可用环境变量 DSH_BUNDLE=1）
  --dsh-version <版本>     指定唯一的 dsh 版本；不传则取 npm 兼容区间最高版
  --node-version <版本>     指定 Node 版本；不传则读 src-tauri/src/config.rs
  --registry <url>          npm registry（默认 ${DEFAULT_NPM_REGISTRY}）
  --node-mirror <url>       Node 下载镜像（默认 ${DEFAULT_NODE_MIRROR}）
  --local-runtime-dir <目录> 优先从本机已安装的 runtime 目录复制（默认自动探测）
  --out <目录>              产物目录（默认 ${DEFAULT_OUT_DIR}）
  --force                   忽略已有产物，重新下载/安装
  --clean                   构建前清空整个产物目录
  --build                   准备完成后直接调用 tauri build（其余参数透传，如 --target）
  --debug                   与 --build 配合，构建 debug 包
  -h, --help                显示本帮助

环境变量：DSH_BUNDLE / DSH_DSH_VERSION / DSH_NODE_VERSION /
DSH_NPM_REGISTRY / DSH_NODE_MIRROR / DSH_BUNDLE_DIR / DSH_LOCAL_RUNTIME_DIR

注意：一次只内置一个 dsh 版本；显式指定兼容区间外的版本仅警告、不阻止。`;
}

// ---------------------------------------------------------------------------
// Node 下载 / npm 元数据
// ---------------------------------------------------------------------------

export function nodePlatformArch(platform = process.platform, arch = process.arch) {
  const p = platform === "win32" ? "win" : platform === "darwin" ? "darwin" : "linux";
  const a = arch === "x64" ? "x64" : arch === "arm64" ? "arm64" : arch;
  return { p, a };
}

export function nodeArchiveName(version, p, a) {
  if (p === "win") return `node-v${version}-win-${a}.zip`;
  if (p === "darwin") return `node-v${version}-darwin-${a}.tar.gz`;
  return `node-v${version}-linux-${a}.tar.xz`;
}

export function nodeDownloadUrl(mirror, version, p, a) {
  const base = (mirror || DEFAULT_NODE_MIRROR).replace(/\/+$/, "");
  return `${base}/v${version}/${nodeArchiveName(version, p, a)}`;
}

export async function fetchDshVersions(registry, packageName, fetchImpl = fetch) {
  const base = (registry || DEFAULT_NPM_REGISTRY).replace(/\/+$/, "");
  const url = `${base}/${encodeURIComponent(packageName)}`;
  const response = await fetchImpl(url, {
    headers: { accept: "application/json" },
  });
  if (!response.ok) {
    throw new Error(`查询 npm 版本清单失败：HTTP ${response.status} ${url}`);
  }
  const json = await response.json();
  return Object.keys(json.versions || {});
}

// ---------------------------------------------------------------------------
// 本机已安装 runtime 复用（避免重新下载数百 MB）
// ---------------------------------------------------------------------------

// 与 Rust legacy_runtime_root / application_runtime_root 的常见位置对齐。
// 显式目录（--local-runtime-dir / DSH_LOCAL_RUNTIME_DIR）优先级最高。
export function localRuntimeRoots(
  env = process.env,
  platform = process.platform,
  home = os.homedir(),
) {
  const roots = [];
  const push = (candidate) => {
    if (!candidate) return;
    const resolved = resolve(candidate);
    if (!roots.includes(resolved)) roots.push(resolved);
  };

  if (env.DSH_LOCAL_RUNTIME_DIR) push(env.DSH_LOCAL_RUNTIME_DIR);

  if (platform === "win32") {
    const appData = env.APPDATA || join(home, "AppData", "Roaming");
    push(join(appData, "Wall Harness Desk", "runtime"));
    push(join(appData, "com.sduwall.wall-deepseek-harness-desk", "runtime"));
  } else if (platform === "darwin") {
    const appSupport = join(home, "Library", "Application Support");
    push(join(appSupport, "Wall Harness Desk", "runtime"));
    push(join(appSupport, "com.sduwall.wall-deepseek-harness-desk", "runtime"));
  } else {
    const dataHome = env.XDG_DATA_HOME || join(home, ".local", "share");
    push(join(dataHome, "Wall Harness Desk", "runtime"));
    push(join(dataHome, "com.sduwall.wall-deepseek-harness-desk", "runtime"));
  }

  // 旧版 / home 下的兜底位置。
  push(join(home, ".wall-deepseek-harness-desk", "runtime"));
  return roots;
}

// 在候选 runtime 根里找同时含指定 dsh 与 Node 可执行文件的一份。
export function findLocalRuntime(roots, { dshVersion, nodeVersion, p }) {
  for (const root of roots) {
    const dshDir = join(root, "dsh", dshVersion);
    const nodeDir = join(root, "node", nodeVersion);
    if (
      existsSync(dshExecutable(dshDir, p)) &&
      existsSync(nodeExecutable(nodeDir, p))
    ) {
      return { root, dshDir, nodeDir };
    }
  }
  return null;
}

// ---------------------------------------------------------------------------
// 目录 / 进程辅助
// ---------------------------------------------------------------------------

function nodeExecutable(nodeDir, p) {
  return p === "win" ? join(nodeDir, "node.exe") : join(nodeDir, "bin", "node");
}

function dshExecutable(dshDir, p) {
  return p === "win"
    ? join(dshDir, "node_modules", ".bin", "dsh.cmd")
    : join(dshDir, "node_modules", ".bin", "dsh");
}

function npmCliPath(nodeDir, p) {
  return p === "win"
    ? join(nodeDir, "node_modules", "npm", "bin", "npm-cli.js")
    : join(nodeDir, "lib", "node_modules", "npm", "bin", "npm-cli.js");
}

function isDirectory(path) {
  try {
    return statSync(path).isDirectory();
  } catch {
    return false;
  }
}

// 只保留当前版本目录，删除 dsh/ 与 node/ 下的其他版本，保证安装包只有一份。
function pruneOtherVersions(parentDir, keepVersion) {
  if (!isDirectory(parentDir)) return;
  for (const name of readdirSync(parentDir)) {
    if (name === keepVersion) continue;
    const child = join(parentDir, name);
    if (isDirectory(child)) {
      rmSync(child, { recursive: true, force: true });
    }
  }
}

async function downloadToFile(url, dest) {
  const response = await fetch(url);
  if (!response.ok || !response.body) {
    throw new Error(`下载失败：HTTP ${response.status} ${url}`);
  }
  await pipeline(Readable.fromWeb(response.body), createWriteStream(dest));
}

function extractArchive(archive, destDir) {
  mkdirSync(destDir, { recursive: true });
  // Windows 10+ 自带 bsdtar，可直接解 zip；macOS/Linux 的 tar 可识别 tar.gz/xz。
  const result = spawnSync("tar", ["-xf", archive, "-C", destDir], { stdio: "inherit" });
  if (result.error) {
    throw new Error(`无法调用 tar 解压（${result.error.message}）。Windows 10 1803+ 自带 tar。`);
  }
  if (result.status !== 0) {
    throw new Error(`解压 Node 失败（退出码 ${result.status}）`);
  }
}

function findSingleTopDir(extractDir) {
  const entries = readdirSync(extractDir).filter((name) => isDirectory(join(extractDir, name)));
  if (entries.length !== 1) {
    throw new Error(`Node 解压后顶层目录不唯一：${entries.join(", ")}`);
  }
  return join(extractDir, entries[0]);
}

function runNpmInstall(nodeExe, npmCli, dshDir, packageSpec, registry, cacheDir) {
  const args = [
    npmCli,
    "install",
    "--prefix",
    dshDir,
    "--no-audit",
    "--no-fund",
    "--no-update-notifier",
    "--no-package-lock",
    // 与 Rust install_dsh_package 一致：放行 node-pty/koffi 等原生依赖的安装脚本。
    "--dangerously-allow-all-scripts",
    packageSpec,
  ];
  const env = {
    ...process.env,
    PATH: `${dirname(nodeExe)}${process.platform === "win32" ? ";" : ":"}${process.env.PATH ?? ""}`,
    npm_config_cache: cacheDir,
    NPM_CONFIG_CACHE: cacheDir,
  };
  if (registry) {
    env.npm_config_registry = registry;
    env.NPM_CONFIG_REGISTRY = registry;
  }
  return new Promise((resolvePromise, rejectPromise) => {
    const child = spawn(nodeExe, args, { cwd: dshDir, env, stdio: "inherit" });
    child.on("error", rejectPromise);
    child.on("close", (code) => {
      if (code === 0) resolvePromise();
      else rejectPromise(new Error(`npm install 失败（退出码 ${code}）`));
    });
  });
}

function dirSizeBytes(target) {
  let total = 0;
  const walk = (dir) => {
    for (const name of readdirSync(dir)) {
      const child = join(dir, name);
      const st = statSync(child);
      if (st.isDirectory()) walk(child);
      else total += st.size;
    }
  };
  try {
    walk(target);
  } catch {
    return 0;
  }
  return total;
}

function formatMiB(bytes) {
  return `${(bytes / 1024 / 1024).toFixed(1)} MiB`;
}

// 从本机已装 runtime 复制一个组件到 staging；目标已完整则跳过。
function ensureLocalComponent({ label, srcDir, dstDir, exePath }) {
  if (existsSync(exePath)) {
    console.log(`✓ ${label} 目标已完整，跳过复制。`);
    return;
  }
  if (!existsSync(srcDir)) {
    throw new Error(`本机运行时缺少 ${label} 源目录：${srcDir}`);
  }
  console.log(`正在从本机已装运行时复制 ${label}（数百 MB，可能需要一两分钟）…`);
  // 目标可能是上次中断的半成品：先删再整体复制，避免残留文件污染。
  rmSync(dstDir, { recursive: true, force: true });
  mkdirSync(dirname(dstDir), { recursive: true });
  cpSync(srcDir, dstDir, { recursive: true });
  if (!existsSync(exePath)) {
    throw new Error(`复制 ${label} 后未找到可执行文件：${exePath}`);
  }
}

// 下载/安装过程产生的缓存不属于运行时，打包前清掉，避免安装包凭空增大数百 MB。
function cleanBuildCaches(outDir) {
  for (const name of [".cache", ".npm-cache"]) {
    const cacheDir = join(outDir, name);
    if (existsSync(cacheDir)) {
      rmSync(cacheDir, { recursive: true, force: true });
      console.log(`已清理构建缓存 ${name}/`);
    }
  }
}

// 运行时不需要的开发产物：TypeScript 声明文件与 sourcemap。
// 它们数量大、目录层级极深（@smithy 等包的 dist-types 路径可达 300+ 字符），
// 既拖慢复制/压缩，也会让 WiX/MSI 在 Windows 传统 260 路径限制下报 LGHT0103。
// Node 直接执行 .js，不会加载 .d.ts；sourcemap 仅在开启 source-map 调试时用于堆栈映射，
// 删除不影响 CLI 正常运行。
export function isPrunableArtifact(name) {
  return (
    /\.(?:d\.(?:ts|mts|cts)|(?:js|mjs|cjs))\.map$|\.d\.(?:ts|mts|cts)$/i.test(name)
  );
}

// 递归删除目录内的类型声明/sourcemap，返回删除数量与字节数。幂等：重复执行计数为 0。
export function pruneRuntimeArtifacts(rootDir) {
  let files = 0;
  let bytes = 0;
  const walk = (dir) => {
    let entries;
    try {
      entries = readdirSync(dir, { withFileTypes: true });
    } catch {
      return; // 目录不可读（权限/竞态）时跳过，不阻断打包
    }
    for (const entry of entries) {
      const full = join(dir, entry.name);
      if (entry.isDirectory()) {
        walk(full);
      } else if (entry.isFile() && isPrunableArtifact(entry.name)) {
        try {
          const size = statSync(full).size;
          rmSync(full, { force: true });
          files += 1;
          bytes += size;
        } catch {
          // 单个文件删除失败（占用/权限）不阻断整体，交由后续打包阶段暴露。
        }
      }
    }
  };
  walk(rootDir);
  return { files, bytes };
}

// 构造系统 tar 打 zip 的命令。Windows 10 1803+ 与 macOS 自带 bsdtar，`-a` 会按
// .zip 后缀选择 zip 格式；Linux 上 GNU tar 的 `-a` 会转调系统 zip（需安装 zip）。
// 只打包 dsh/node 两个顶层目录，manifest.json 与构建缓存不进归档。
export function buildZipCommand({
  archivePath,
  stagingDir,
  roots = ARCHIVE_ENTRY_ROOTS,
  platform = process.platform,
}) {
  const args = ["-a", "-cf", archivePath, "-C", stagingDir, ...roots];
  return { command: "tar", args, platform };
}

// 同步执行打包（构建脚本本身是顺序流程，spawnSync 错误处理更直接）。
export function createRuntimeArchive({ archivePath, stagingDir, platform = process.platform }) {
  rmSync(archivePath, { force: true });
  const { command, args } = buildZipCommand({ archivePath, stagingDir, platform });
  const result = spawnSync(command, args, { stdio: "inherit" });
  if (result.error) {
    throw new Error(
      `无法调用 ${command} 打包运行时：${result.error.message}。` +
        "Windows 10 1803+ 自带 tar；Linux 请安装 tar 与 zip。",
    );
  }
  if (result.status !== 0) {
    throw new Error(`${command} 打包运行时失败，退出码 ${result.status}`);
  }
  if (!existsSync(archivePath)) {
    throw new Error(`打包结束但未找到归档：${archivePath}`);
  }
}

// 流式计算 sha256，避免把数百 MB 归档一次性读进内存。
export function hashFileSha256(filePath) {
  return new Promise((resolvePromise, rejectPromise) => {
    const hash = createHash("sha256");
    const stream = createReadStream(filePath);
    stream.on("error", rejectPromise);
    stream.on("data", (chunk) => hash.update(chunk));
    stream.on("end", () => resolvePromise(hash.digest("hex")));
  });
}

// 键名必须与 Rust src-tauri/src/runtime.rs 的 BundledRuntimeManifest 对齐
// （serde 默认按字段名反序列化，dsh_version/node_version 无 #[serde(default)]）。
export function buildManifest({
  dshVersion,
  nodeVersion,
  p,
  a,
  registry,
  compatible,
  source,
  archive = ARCHIVE_NAME,
  archiveSize = 0,
  archiveSha256 = null,
}) {
  return {
    schema: 1,
    dsh_version: dshVersion,
    node_version: nodeVersion,
    platform: p,
    arch: a,
    registry: registry ?? null,
    compatible,
    source,
    archive,
    archive_size: archiveSize,
    archive_sha256: archiveSha256,
    created_at: new Date().toISOString(),
  };
}

// ---------------------------------------------------------------------------
// 主流程
// ---------------------------------------------------------------------------

// 准备好资源后调用 Tauri 打包。固定使用 bundled 覆盖配置（注入 resources），
// 其余 tauri 参数（--target / --bundles 等）原样透传。
function runTauriBuild(opts) {
  const args = [
    "exec",
    "tauri",
    "build",
    "--config",
    "src-tauri/tauri.bundled.conf.json",
  ];
  if (opts.debug) args.push("--debug");
  args.push(...opts.tauriArgs);

  // Windows 上 pnpm 是 .cmd，spawn 需经 shell 解析；参数均由本脚本构造，
  // 版本号已做字符白名单校验。
  const command = process.platform === "win32" ? "pnpm.cmd" : "pnpm";
  return new Promise((resolvePromise, rejectPromise) => {
    const child = spawn(command, args, {
      cwd: APP_ROOT,
      stdio: "inherit",
      shell: process.platform === "win32",
      env: process.env,
    });
    child.on("error", rejectPromise);
    child.on("close", (code) => {
      if (code === 0) resolvePromise();
      else rejectPromise(new Error(`tauri build 退出码 ${code}`));
    });
  });
}

async function main() {
  const opts = parseArgs(process.argv.slice(2));
  if (opts.help) {
    console.log(helpText());
    return;
  }
  if (!opts.enabled) {
    console.log("未启用离线内置打包（默认构建不含 dsh/Node，保持首启联网下载）。");
    console.log("如需内置，请加 --with-runtime，或设置 DSH_BUNDLE=1。");
    return;
  }

  const configRs = readFileSync(CONFIG_RS, "utf8");
  const cfg = parseConfigConstants(configRs);
  const nodeVersion = opts.nodeVersion || cfg.nodeVersion;
  if (!nodeVersion) {
    throw new Error("未能从 config.rs 解析 NODE_VERSION，且未通过 --node-version 指定。");
  }

  const { p, a } = nodePlatformArch();
  const outDir = resolve(APP_ROOT, opts.outDir || DEFAULT_OUT_DIR);
  const dshRoot = join(outDir, "dsh");
  const nodeRoot = join(outDir, "node");
  const cacheDir = join(outDir, ".npm-cache");
  const manifestPath = join(outDir, "manifest.json");

  if (opts.clean && existsSync(outDir)) {
    rmSync(outDir, { recursive: true, force: true });
  }
  mkdirSync(dshRoot, { recursive: true });
  mkdirSync(nodeRoot, { recursive: true });
  mkdirSync(cacheDir, { recursive: true });

  // 1) 确定 dsh 版本：显式优先；否则查 npm 兼容最高版；网络失败回退随包常量。
  let dshVersion = opts.dshVersion;
  let versionSource = "explicit";
  let compatible = dshVersion ? isCompatibleVersion(dshVersion, cfg) : false;

  if (!dshVersion) {
    try {
      console.log("正在查询 npm 上的 dsh 版本清单…");
      const versions = await fetchDshVersions(opts.registry, cfg.packageName);
      const highest = selectHighestCompatible(versions, cfg);
      if (!highest) {
        throw new Error("npm 清单中没有落在兼容区间内的版本");
      }
      dshVersion = highest;
      versionSource = "npm";
      compatible = true;
    } catch (error) {
      if (!cfg.dshFallback) {
        throw new Error(`解析默认 dsh 版本失败且无兜底常量：${error.message}`);
      }
      dshVersion = cfg.dshFallback;
      versionSource = "fallback";
      compatible = isCompatibleVersion(dshVersion, cfg);
      console.warn(`⚠ 查询 npm 失败，回退到随包兜底版本 ${dshVersion}：${error.message}`);
    }
  }

  if (!isSafePackageVersion(dshVersion)) {
    throw new Error(`非法的 dsh 版本号：${dshVersion}`);
  }
  if (!compatible) {
    // 只警告、不阻止：作者显式指定了兼容区间外的版本，风险自担。
    console.warn(
      `⚠ dsh ${dshVersion} 不在当前客户端兼容区间（${cfg.major}.${cfg.minor}.x，下界 ${cfg.min}）内。`,
    );
    console.warn("  仍会继续打包，但该版本可能无法被当前客户端正常驱动。");
  }

  // 一次只保留一个版本。
  pruneOtherVersions(dshRoot, dshVersion);
  pruneOtherVersions(nodeRoot, nodeVersion);

  const dshDir = join(dshRoot, dshVersion);
  const nodeDir = join(nodeRoot, nodeVersion);
  const nodeExe = nodeExecutable(nodeDir, p);
  const dshBin = dshExecutable(dshDir, p);

  const manifestMatches = () => {
    if (!existsSync(manifestPath)) return false;
    try {
      const m = JSON.parse(readFileSync(manifestPath, "utf8"));
      return (
        m.dsh_version === dshVersion &&
        m.node_version === nodeVersion &&
        m.platform === p &&
        m.arch === a
      );
    } catch {
      return false;
    }
  };

  const runtimeReady = () =>
    existsSync(nodeExe) && existsSync(dshBin) && manifestMatches();

  // 2) 准备运行时：staging 已完整 → 直接复用；否则优先本机已装版本复制；
  //    都没有再联网下载 / npm install。
  if (!opts.force && runtimeReady()) {
    console.log(`✓ 已存在完整离线运行时：dsh ${dshVersion} / Node ${nodeVersion}，跳过下载安装。`);
  } else {
    const localEnv = { ...process.env };
    if (opts.localRuntimeDir) localEnv.DSH_LOCAL_RUNTIME_DIR = opts.localRuntimeDir;
    const localRoots = localRuntimeRoots(localEnv, process.platform);
    const local = findLocalRuntime(localRoots, { dshVersion, nodeVersion, p });

    if (local) {
      console.log(`发现本机已安装的匹配运行时，直接复制复用：${local.root}`);
      ensureLocalComponent({
        label: `Node ${nodeVersion}`,
        srcDir: local.nodeDir,
        dstDir: nodeDir,
        exePath: nodeExe,
      });
      ensureLocalComponent({
        label: `dsh ${dshVersion}`,
        srcDir: local.dshDir,
        dstDir: dshDir,
        exePath: dshBin,
      });
      versionSource = "local-runtime";
    } else {
      console.log("未发现可复用的本机运行时，开始联网准备。");

      // 2a) Node 运行时。
      if (opts.force || !existsSync(nodeExe)) {
        const archiveName = nodeArchiveName(nodeVersion, p, a);
        const url = nodeDownloadUrl(opts.nodeMirror, nodeVersion, p, a);
        const archive = join(outDir, ".cache", archiveName);
        const extractDir = join(outDir, ".cache", "node-extract");
        mkdirSync(dirname(archive), { recursive: true });
        rmSync(extractDir, { recursive: true, force: true });
        console.log(`正在下载 Node ${nodeVersion}（${p}-${a}）…`);
        console.log(`  ${url}`);
        await downloadToFile(url, archive);
        console.log("正在解压 Node…");
        extractArchive(archive, extractDir);
        const topDir = findSingleTopDir(extractDir);
        if (existsSync(nodeDir)) rmSync(nodeDir, { recursive: true, force: true });
        renameSync(topDir, nodeDir);
        rmSync(extractDir, { recursive: true, force: true });
        if (!existsSync(nodeExe)) {
          throw new Error(`Node 解压后未找到可执行文件：${nodeExe}`);
        }
      } else {
        console.log(`✓ Node ${nodeVersion} 已存在。`);
      }

      // 2b) dsh（用内置 Node 跑 npm，避免依赖系统 npm / cmd 转义）。
      if (opts.force || !existsSync(dshBin)) {
        mkdirSync(dshDir, { recursive: true });
        const npmCli = npmCliPath(nodeDir, p);
        if (!existsSync(npmCli)) {
          throw new Error(`Node 安装不完整，缺少 npm-cli.js：${npmCli}`);
        }
        console.log(`正在安装 dsh ${dshVersion}（可能需要数分钟）…`);
        await runNpmInstall(
          nodeExe,
          npmCli,
          dshDir,
          `${cfg.packageName}@${dshVersion}`,
          opts.registry,
          cacheDir,
        );
        if (!existsSync(dshBin)) {
          throw new Error(`npm 安装完成但未找到 dsh 命令：${dshBin}`);
        }
      } else {
        console.log(`✓ dsh ${dshVersion} 已存在。`);
      }
    }
  }

  if (!existsSync(nodeExe) || !existsSync(dshBin)) {
    throw new Error("离线运行时准备不完整：缺少 node.exe 或 dsh 命令。");
  }

  // 2.5) 剔除类型声明/sourcemap：减小体积、规避 Windows 超长路径导致的 MSI/WiX 打包失败。
  // 无论本次是复用已有 staging、本机复制还是联网安装，都幂等执行一次。
  const pruned = pruneRuntimeArtifacts(dshDir);
  if (pruned.files > 0) {
    console.log(
      `已精简 dsh 开发产物：删除 ${pruned.files} 个 .d.ts/.map 文件（约 ${formatMiB(pruned.bytes)}）。`,
    );
  }

  // 2.6) 打成单个 zip：Tauri 只嵌入一个归档，彻底规避散文件超长路径与海量小文件
  // 拖慢 build script / NSIS / WiX 的问题。zip 内是相对短路径，首启由 Rust 解压。
  const archivePath = join(outDir, ARCHIVE_NAME);
  let archiveSize = 0;
  let archiveSha256 = null;
  const canReuseArchive = !opts.force && existsSync(archivePath) && manifestMatches();
  if (canReuseArchive) {
    try {
      const previous = JSON.parse(readFileSync(manifestPath, "utf8"));
      if (previous.archive === ARCHIVE_NAME && previous.archive_sha256) {
        archiveSize = statSync(archivePath).size;
        archiveSha256 = previous.archive_sha256;
        console.log(`✓ 复用已有离线归档 ${ARCHIVE_NAME}（约 ${formatMiB(archiveSize)}），跳过压缩。`);
      }
    } catch {
      archiveSha256 = null;
    }
  }
  if (!archiveSha256) {
    console.log(`正在打包运行时归档 ${ARCHIVE_NAME}（数百 MB，可能需要几分钟）…`);
    createRuntimeArchive({ archivePath, stagingDir: outDir, platform: p });
    archiveSize = statSync(archivePath).size;
    archiveSha256 = await hashFileSha256(archivePath);
    console.log(
      `✓ 归档完成：约 ${formatMiB(archiveSize)}，sha256=${archiveSha256.slice(0, 16)}…`,
    );
  }

  // 3) manifest（键名与 Rust BundledRuntimeManifest 对齐）。
  const manifest = buildManifest({
    dshVersion,
    nodeVersion,
    p,
    a,
    registry: opts.registry,
    compatible,
    source: versionSource,
    archive: ARCHIVE_NAME,
    archiveSize,
    archiveSha256,
  });
  writeFileSync(manifestPath, `${JSON.stringify(manifest, null, 2)}\n`, "utf8");

  // 4) 清理下载/安装缓存，避免把数百 MB 缓存打进安装包。
  cleanBuildCaches(outDir);

  const totalBytes = dirSizeBytes(outDir);
  console.log("");
  console.log("✓ 离线运行时准备完成：");
  console.log(`  dsh  ${dshVersion}（${versionSource}${compatible ? "" : "，非兼容"}）`);
  console.log(`  Node ${nodeVersion}（${p}-${a}）`);
  console.log(`  目录 ${outDir}（约 ${formatMiB(totalBytes)}）`);
  console.log("");

  if (opts.build) {
    console.log("正在调用 tauri build（使用 bundled 资源配置）…");
    await runTauriBuild(opts);
    return;
  }

  console.log("下一步：pnpm build:bundled（或 build:bundled:debug）会把该目录打进安装包。");
}

const invokedDirectly =
  process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url);

if (invokedDirectly) {
  main().catch((error) => {
    console.error(`\n✗ ${error?.stack || error}`);
    process.exit(1);
  });
}
