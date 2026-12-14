// 离线内置运行时构建脚本的纯逻辑契约：
// 版本比较/兼容过滤必须与 src-tauri/src/version.rs 同口径；参数解析要支持
// 开关、显式版本、环境变量；Node 下载地址按平台/架构拼接。
import assert from "node:assert/strict";
import { mkdtempSync, mkdirSync, writeFileSync, rmSync, readFileSync, existsSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, dirname } from "node:path";
import {
  parseVersion,
  compareVersions,
  isCompatibleVersion,
  selectHighestCompatible,
  parseConfigConstants,
  parseArgs,
  nodePlatformArch,
  nodeArchiveName,
  nodeDownloadUrl,
  buildManifest,
  localRuntimeRoots,
  findLocalRuntime,
  isPrunableArtifact,
  pruneRuntimeArtifacts,
  ARCHIVE_NAME,
  ARCHIVE_ENTRY_ROOTS,
  buildZipCommand,
} from "../scripts/bundle-runtime.mjs";

let passed = 0;
const check = (name, fn) => {
  try {
    fn();
    passed += 1;
    console.log(`✓ ${name}`);
  } catch (error) {
    console.error(`✗ ${name}`);
    console.error(error?.stack || error);
    process.exitCode = 1;
  }
};

const compat = { major: 0, minor: 2, min: "0.2.2-rc.5" };

check("parseVersion 去掉前导 v 并拆分 prerelease", () => {
  assert.deepEqual(parseVersion("v0.2.3-alpha.4"), {
    raw: "0.2.3-alpha.4",
    core: [0, 2, 3],
    prerelease: ["alpha", "4"],
  });
});

check("compareVersions：预发布低于正式、数字段按数值", () => {
  assert.equal(compareVersions("0.2.3-alpha.4", "0.2.2-rc.5"), 1);
  assert.equal(compareVersions("0.2.3", "0.2.3-alpha.4"), 1);
  assert.equal(compareVersions("0.2.2-rc.5", "0.2.2"), -1);
  assert.equal(compareVersions("0.2.10", "0.2.9"), 1);
  assert.equal(compareVersions("0.2.2", "0.2.2"), 0);
});

check("isCompatibleVersion：同主次且不低于下界，拒绝越界/非法", () => {
  assert.equal(isCompatibleVersion("0.2.2-rc.5", compat), true);
  assert.equal(isCompatibleVersion("0.2.3-alpha.4", compat), true);
  assert.equal(isCompatibleVersion("0.2.3", compat), true);
  assert.equal(isCompatibleVersion("0.3.0", compat), false);
  assert.equal(isCompatibleVersion("0.1.9", compat), false);
  assert.equal(isCompatibleVersion("0.2.1-rc.1", compat), false);
  assert.equal(isCompatibleVersion("../evil", compat), false);
  assert.equal(isCompatibleVersion("", compat), false);
});

check("selectHighestCompatible：忽略不兼容版本并取最高", () => {
  const versions = [
    "0.2.2-rc.5",
    "0.2.3-alpha.4",
    "0.3.0",
    "0.2.3",
    "0.2.1",
  ];
  assert.equal(selectHighestCompatible(versions, compat), "0.2.3");
  assert.equal(
    selectHighestCompatible(["0.2.3-alpha.4", "0.2.2-rc.5"], compat),
    "0.2.3-alpha.4",
  );
  assert.equal(selectHighestCompatible(["0.3.0", "0.1.9"], compat), null);
  assert.equal(selectHighestCompatible([], compat), null);
});

check("parseConfigConstants 从 config.rs 提取版本与兼容区间", () => {
  const rs = `
pub(crate) const NODE_VERSION: &str = "24.23.0";
pub(crate) const DSH_VERSION: &str = "0.2.2-rc.5";
pub(crate) const DSH_PACKAGE: &str = "@deepseek-ai/dsh";
pub(crate) const DSH_COMPATIBLE_MAJOR: u64 = 0;
pub(crate) const DSH_COMPATIBLE_MINOR: u64 = 2;
pub(crate) const DSH_COMPATIBLE_MIN: &str = "0.2.2-rc.5";
`;
  const cfg = parseConfigConstants(rs);
  assert.equal(cfg.nodeVersion, "24.23.0");
  assert.equal(cfg.dshFallback, "0.2.2-rc.5");
  assert.equal(cfg.packageName, "@deepseek-ai/dsh");
  assert.equal(cfg.major, 0);
  assert.equal(cfg.minor, 2);
  assert.equal(cfg.min, "0.2.2-rc.5");
});

check("parseArgs：默认不启用，开关/等号/空格/环境变量均可", () => {
  assert.equal(parseArgs([], {}).enabled, false);
  assert.equal(parseArgs(["--with-runtime"], {}).enabled, true);
  assert.equal(parseArgs(["--bundle-dsh"], {}).enabled, true);

  const eq = parseArgs(["--dsh-version=0.2.3-alpha.4"], {});
  assert.equal(eq.enabled, true);
  assert.equal(eq.dshVersion, "0.2.3-alpha.4");

  const space = parseArgs(["--dsh-version", "0.2.3"], {});
  assert.equal(space.dshVersion, "0.2.3");

  const env = parseArgs([], { DSH_BUNDLE: "1", DSH_DSH_VERSION: "0.2.2-rc.5" });
  assert.equal(env.enabled, true);
  assert.equal(env.dshVersion, "0.2.2-rc.5");

  const flags = parseArgs(["--force", "--clean", "--node-version=24.23.0"], {});
  assert.equal(flags.force, true);
  assert.equal(flags.clean, true);
  assert.equal(flags.nodeVersion, "24.23.0");

  const build = parseArgs(
    ["--with-runtime", "--build", "--debug", "--target", "x86_64-pc-windows-msvc", "--bundles=nsis"],
    {},
  );
  assert.equal(build.build, true);
  assert.equal(build.debug, true);
  assert.deepEqual(build.tauriArgs, [
    "--target",
    "x86_64-pc-windows-msvc",
    "--bundles=nsis",
  ]);
});

check("Node 下载地址按平台/架构与镜像拼接", () => {
  assert.deepEqual(nodePlatformArch("win32", "x64"), { p: "win", a: "x64" });
  assert.deepEqual(nodePlatformArch("darwin", "arm64"), { p: "darwin", a: "arm64" });
  assert.equal(
    nodeArchiveName("24.23.0", "win", "x64"),
    "node-v24.23.0-win-x64.zip",
  );
  assert.equal(
    nodeDownloadUrl("https://mirror.example/binaries/", "24.23.0", "win", "x64"),
    "https://mirror.example/binaries/v24.23.0/node-v24.23.0-win-x64.zip",
  );
});

check("buildManifest 记录唯一版本与来源", () => {
  const m = buildManifest({
    dshVersion: "0.2.3-alpha.4",
    nodeVersion: "24.23.0",
    p: "win",
    a: "x64",
    registry: null,
    compatible: true,
    source: "npm",
  });
  assert.equal(m.schema, 1);
  assert.equal(m.dsh_version, "0.2.3-alpha.4");
  assert.equal(m.node_version, "24.23.0");
  assert.equal(m.platform, "win");
  assert.equal(m.arch, "x64");
  assert.equal(m.compatible, true);
  assert.equal(m.source, "npm");
  assert.ok(m.created_at);
});

check("buildManifest 键名与 Rust BundledRuntimeManifest 字段一致（snake_case）", () => {
  // Rust 用 serde 默认按字段名反序列化，dsh_version/node_version 无 default；
  // 这里直接从源码提取结构体字段，防止 Node 侧改名后首启复制静默回退联网。
  const runtimeRs = readFileSync(
    new URL("../src-tauri/src/runtime.rs", import.meta.url),
    "utf8",
  );
  const start = runtimeRs.indexOf("struct BundledRuntimeManifest");
  const end = runtimeRs.indexOf("}", start);
  const block = runtimeRs.slice(start, end);
  const rustFields = [...block.matchAll(/^\s*([a-z_][a-z0-9_]*)\s*:/gm)].map((m) => m[1]);
  assert.ok(rustFields.includes("dsh_version"));
  assert.ok(rustFields.includes("node_version"));
  const m = buildManifest({
    dshVersion: "1.2.3",
    nodeVersion: "24.0.0",
    p: "win",
    a: "x64",
  });
  for (const field of rustFields) {
    assert.ok(
      Object.prototype.hasOwnProperty.call(m, field),
      `manifest 缺少 Rust 字段 ${field}`,
    );
  }
});

check("localRuntimeRoots：显式目录优先、去重，且含 home 兜底", () => {
  const home = tmpdir();
  const roots = localRuntimeRoots(
    { DSH_LOCAL_RUNTIME_DIR: join(home, "custom-runtime") },
    process.platform,
    home,
  );
  assert.equal(roots[0], join(home, "custom-runtime"));
  assert.ok(roots.includes(join(home, ".wall-deepseek-harness-desk", "runtime")));
  assert.equal(new Set(roots).size, roots.length);
});

if (process.platform === "win32") {
  check("localRuntimeRoots(win32) 探测产品名与 identifier 两个 AppData 目录", () => {
    const roots = localRuntimeRoots(
      { APPDATA: "C:\\Users\\t\\AppData\\Roaming" },
      "win32",
      "C:\\Users\\t",
    );
    assert.ok(
      roots.includes(
        join("C:\\Users\\t\\AppData\\Roaming", "Wall Harness Desk", "runtime"),
      ),
    );
    assert.ok(
      roots.includes(
        join("C:\\Users\\t\\AppData\\Roaming", "com.sduwall.wall-deepseek-harness-desk", "runtime"),
      ),
    );
  });
}

check("findLocalRuntime：dsh 与 node 同版本且可执行文件齐全才命中", () => {
  const tmp = mkdtempSync(join(tmpdir(), "dsh-local-"));
  try {
    const dshVersion = "0.2.3-alpha.4";
    const nodeVersion = "24.23.0";
    const p = process.platform === "win32" ? "win" : "linux";
    const dshExe =
      p === "win"
        ? join("dsh", dshVersion, "node_modules", ".bin", "dsh.cmd")
        : join("dsh", dshVersion, "node_modules", ".bin", "dsh");
    const nodeExe =
      p === "win"
        ? join("node", nodeVersion, "node.exe")
        : join("node", nodeVersion, "bin", "node");
    mkdirSync(join(tmp, dirname(dshExe)), { recursive: true });
    mkdirSync(join(tmp, dirname(nodeExe)), { recursive: true });
    writeFileSync(join(tmp, dshExe), "");
    writeFileSync(join(tmp, nodeExe), "");

    const hit = findLocalRuntime([tmp], { dshVersion, nodeVersion, p });
    assert.ok(hit, "应命中完整的本机 runtime");
    assert.equal(hit.dshDir, join(tmp, "dsh", dshVersion));
    assert.equal(hit.nodeDir, join(tmp, "node", nodeVersion));

    const missingNode = findLocalRuntime([tmp], {
      dshVersion,
      nodeVersion: "9.9.9",
      p,
    });
    assert.equal(missingNode, null, "Node 版本不匹配时不应命中");
  } finally {
    rmSync(tmp, { recursive: true, force: true });
  }
});

check("isPrunableArtifact：只删类型声明与 sourcemap，保留运行时文件", () => {
  for (const name of [
    "a.d.ts",
    "a.d.mts",
    "a.d.cts",
    "a.js.map",
    "a.mjs.map",
    "a.cjs.map",
    "a.d.ts.map",
  ]) {
    assert.equal(isPrunableArtifact(name), true, `${name} 应被精简`);
  }
  for (const name of [
    "a.js",
    "a.mjs",
    "a.cjs",
    "a.node",
    "a.json",
    "dsh.cmd",
    "README.md",
    "tsconfig.json",
    "a.d.ts.txt",
  ]) {
    assert.equal(isPrunableArtifact(name), false, `${name} 不应被删`);
  }
});

check("pruneRuntimeArtifacts：递归删除并计数，保留 JS/JSON，重复执行幂等", () => {
  const tmp = mkdtempSync(join(tmpdir(), "dsh-prune-"));
  try {
    mkdirSync(join(tmp, "node_modules", "@x", "dist"), { recursive: true });
    writeFileSync(join(tmp, "node_modules", "@x", "dist", "index.js"), "console.log(1)");
    writeFileSync(join(tmp, "node_modules", "@x", "dist", "index.d.ts"), "declare const x: number;");
    writeFileSync(join(tmp, "node_modules", "@x", "dist", "index.js.map"), "{}");
    writeFileSync(join(tmp, "node_modules", "@x", "dist", "index.d.ts.map"), "{}");
    writeFileSync(join(tmp, "node_modules", "@x", "package.json"), "{}");

    const first = pruneRuntimeArtifacts(tmp);
    assert.equal(first.files, 3, "应删除 .d.ts/.js.map/.d.ts.map 三个文件");
    assert.ok(first.bytes > 0);
    assert.ok(existsSync(join(tmp, "node_modules", "@x", "dist", "index.js")));
    assert.ok(existsSync(join(tmp, "node_modules", "@x", "package.json")));
    assert.ok(!existsSync(join(tmp, "node_modules", "@x", "dist", "index.d.ts")));

    const second = pruneRuntimeArtifacts(tmp);
    assert.equal(second.files, 0, "重复执行应幂等");
  } finally {
    rmSync(tmp, { recursive: true, force: true });
  }
});

check("归档常量与 zip 命令：只打包 dsh/node，使用系统 tar 自动格式", () => {
  assert.equal(ARCHIVE_NAME, "runtime.zip");
  assert.deepEqual(ARCHIVE_ENTRY_ROOTS, ["dsh", "node"]);
  const cmd = buildZipCommand({
    archivePath: "C:\\tmp\\runtime.zip",
    stagingDir: "C:\\tmp\\staging",
    platform: "win32",
  });
  assert.equal(cmd.command, "tar");
  assert.deepEqual(cmd.args, [
    "-a",
    "-cf",
    "C:\\tmp\\runtime.zip",
    "-C",
    "C:\\tmp\\staging",
    "dsh",
    "node",
  ]);
});

check("buildManifest 记录归档名/大小/sha256，且默认值安全", () => {
  const m = buildManifest({
    dshVersion: "1.2.3",
    nodeVersion: "24.0.0",
    p: "win",
    a: "x64",
    archiveSize: 12345,
    archiveSha256: "abc",
  });
  assert.equal(m.archive, "runtime.zip");
  assert.equal(m.archive_size, 12345);
  assert.equal(m.archive_sha256, "abc");

  const fallback = buildManifest({
    dshVersion: "1.2.3",
    nodeVersion: "24.0.0",
    p: "win",
    a: "x64",
  });
  assert.equal(fallback.archive, "runtime.zip");
  assert.equal(fallback.archive_size, 0);
  assert.equal(fallback.archive_sha256, null);
});

if (process.exitCode) {
  console.error(`\n${passed} 组通过，但存在失败用例`);
  process.exit(1);
}
console.log(`\n✓ bundle-runtime：${passed} 组断言全部通过`);
