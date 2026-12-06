// 本轮契约：Node.js 安装包的下载要「能装完」，并且失败时讲得清。
//
// 线上问题（对应下面的断言）：
// 1) 点「安装内置 dsh」→「更新失败 / 读取 Node.js 下载内容失败：error decoding response body」。
//    实测 nodejs.org 本机只有 ~100 KB/s，38 MB 的包要六分钟；通过系统代理（127.0.0.1:10801）
//    长连接还会在中途停住（curl 400 秒只收到 3.6 MB）。而下载器用的是「整个请求 300 秒」
//    的总超时，超时发生在读 body 阶段，reqwest 就报成 error decoding response body。
// 2) 断了只能整包重下，没有任何续传。
// 3) 报错只有最外层一句话，看不出是超时还是被重置，也看不出该去调代理。
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = dirname(dirname(fileURLToPath(import.meta.url)));
const read = (...p) => readFileSync(join(root, ...p), "utf8");

const runtimeRs = read("src-tauri", "src", "runtime.rs");
const netRs = read("src-tauri", "src", "net.rs");
const configRs = read("src-tauri", "src", "config.rs");

const problems = [];
const expect = (ok, msg) => { if (!ok) problems.push(msg); };

const downloadSection = runtimeRs.slice(
  runtimeRs.indexOf("pub(crate) async fn download_runtime_archive"),
  runtimeRs.indexOf("pub(crate) fn extract_node_archive"),
);

// ── 1. 不再用「总超时 300 秒」下大包 ──
expect(
  !/outbound_http_client\(\s*Duration::from_secs\(300\)/.test(runtimeRs),
  "下载仍在用 outbound_http_client(300s)：总超时覆盖 body 读取，38 MB 的包在慢链路上必然被掐断并被报成 error decoding response body",
);
expect(
  netRs.includes("fn download_http_client") && /connect_timeout/.test(netRs),
  "缺少下载专用客户端（只限建连、不限总时长）",
);
expect(
  downloadSection.includes("download_http_client("),
  "下载路径没有使用 download_http_client",
);

// ── 2. 用「两次收数据之间的静默」判断连接废了，并支持断点续传 ──
expect(
  /DOWNLOAD_IDLE_TIMEOUT: Duration = Duration::from_secs\(\d+\)/.test(runtimeRs),
  "缺少块间静默超时：长连接停住时会一直挂着，进度卡永远停在同一格",
);
expect(
  downloadSection.includes("tokio::time::timeout") && downloadSection.includes("response.chunk()"),
  "没有对单次 chunk 读取加超时",
);
expect(
  /Range/.test(downloadSection) && /bytes=\{existing\}-/.test(downloadSection),
  "没有 Range 续传：断一次就得从 0 重下 38 MB",
);
expect(
  downloadSection.includes("OpenOptions::new()") && downloadSection.includes(".append(true)"),
  "续传没有以追加方式写文件：会把已下载的字节覆盖掉",
);
expect(
  /DOWNLOAD_SEGMENT_ATTEMPTS: usize = \d+/.test(runtimeRs),
  "缺少分段重试次数常量：断线后不会自动续传重试",
);
expect(
  /status == reqwest::StatusCode::OK[\s\S]{0,200}restart/.test(downloadSection) ||
    /let restart = status == reqwest::StatusCode::OK/.test(downloadSection),
  "服务端忽略 Range 返回 200 时没有从头写：会把整包接在旧文件后面，得到两份拼起来的坏包",
);
expect(
  downloadSection.includes("RANGE_NOT_SATISFIABLE"),
  "没有处理 416：本地文件已完整时会误判失败",
);
expect(
  /downloaded < total/.test(downloadSection),
  "没有校验下载长度：连接提前结束时会把半包当成功交给解压",
);

// ── 3. 下不动就换源：npmmirror 优先，官方兜底 ──
expect(
  configRs.includes("NODE_DIST_MIRRORS"),
  "缺少下载源列表：只能直连 nodejs.org",
);
const mirrorBlock = configRs.slice(
  configRs.indexOf("NODE_DIST_MIRRORS"),
  configRs.indexOf("NODE_DIST_MIRRORS") + 260,
);
expect(
  /npmmirror\.com/.test(mirrorBlock),
  "下载源里没有国内镜像：本机实测 nodejs.org 只有 ~100 KB/s",
);
const npmmirrorIndex = mirrorBlock.indexOf("npmmirror");
const officialIndex = mirrorBlock.indexOf("nodejs.org");
expect(
  npmmirrorIndex >= 0 && officialIndex > npmmirrorIndex,
  "下载源顺序不对：镜像应排在官方 nodejs.org 之前（实测镜像 6 MB/s，官方 100 KB/s 且中途会停）",
);
expect(
  downloadSection.includes("for (index, base) in NODE_DIST_MIRRORS.iter().enumerate()"),
  "download_runtime_archive 没有按源列表逐个尝试",
);
expect(
  downloadSection.includes("备用下载源"),
  "换源时没有提示：用户只会看到进度卡忽然从 40% 掉回 5%",
);
expect(
  !/https:\/\/nodejs\.org\/dist\/v\{NODE_VERSION\}/.test(runtimeRs),
  "调用处仍在手拼 nodejs.org 地址：镜像列表形同虚设",
);

// ── 4. 报错要能定位：带原因链、带已下载量、提示去调代理 ──
expect(
  runtimeRs.includes("fn describe_download_error") && /Error::source\(error\)/.test(runtimeRs),
  "没有展开 reqwest 的 source 链：日志里只剩 error decoding response body，看不出是超时",
);
expect(
  downloadSection.includes("客户端代理"),
  "最终报错没有引导用户去「高级 → 客户端代理」检查代理",
);
expect(
  downloadSection.includes("format_megabytes"),
  "进度/报错里没有人类可读的大小：38 MB 的包只说百分比，慢的时候看不出还在动",
);

// ── 5. 进度与文案一致 ──
expect(
  /正在从 \{label\} 下载 Node\.js/.test(downloadSection),
  "进度文案没有标明当前下载源",
);
expect(
  downloadSection.includes("已下载"),
  "不知道总大小时没有退化成「已下载 X MB」，进度条会一直卡在 5%",
);

if (problems.length > 0) {
  console.error("✗ Node.js 下载韧性契约不满足：");
  for (const problem of problems) console.error(`  - ${problem}`);
  process.exit(1);
}
console.log("✓ Node 包下载：多源(镜像优先)+续传+静默超时+可读报错");