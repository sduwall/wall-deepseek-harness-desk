#![allow(unused_imports)] // 兄弟模块 glob 导入属有意设计，未用到的不产生告警
use crate::prelude::*;

use crate::models::*;
use crate::net::*;
use crate::version::*;
use crate::util::*;
use crate::dsh::*;
use crate::runtime::*;
use crate::update::*;
use crate::window::*;
use crate::platform::*;
use crate::tray::*;

pub const PORT_START: u16 = 3080;

pub const PORT_END: u16 = 3099;

pub(crate) const MAX_LOG_LINES: usize = 500;

pub(crate) const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

/// 注入到所有 frame（含 Harness iframe）的兼容脚本。
/// macOS 12 自带 WebKit（Safari 15.x）缺少 `AbortSignal.timeout`（Safari 16+ 才有），
/// dsh 前端调用它会抛 "AbortSignal.timeout is not a function"，导致模型提供方目录加载失败。
pub(crate) const LEGACY_WEBKIT_POLYFILL: &str = r#"
(function () {
  if (typeof AbortSignal === "undefined") {
    return;
  }
  // AbortSignal.timeout 需要 Safari 16+，macOS 12 自带 WebKit（Safari 15.x）没有
  if (typeof AbortSignal.timeout !== "function") {
    AbortSignal.timeout = function (ms) {
      var controller = new AbortController();
      setTimeout(function () {
        try {
          controller.abort(new DOMException("The operation timed out.", "TimeoutError"));
        } catch (_) {
          controller.abort();
        }
      }, ms);
      return controller.signal;
    };
  }
  // AbortSignal.any 需要 Safari 17.4+，macOS 12 自带 WebKit（Safari 15.x）没有
  if (typeof AbortSignal.any !== "function") {
    AbortSignal.any = function (signals) {
      var controller = new AbortController();
      if (!signals || signals.length === 0) {
        return controller.signal;
      }
      for (var i = 0; i < signals.length; i++) {
        (function (signal) {
          if (!signal || signal.aborted) {
            if (signal && signal.aborted) {
              try { controller.abort(signal.reason); } catch (_) { controller.abort(); }
            }
            return;
          }
          signal.addEventListener("abort", function () {
            try { controller.abort(signal.reason); } catch (_) { controller.abort(); }
          }, { once: true });
        })(signals[i]);
      }
      return controller.signal;
    };
  }
})();
"#;

/// Wall 品牌图标（128px PNG 的 base64），编译进二进制，供注入脚本内嵌使用。
pub(crate) const WALL_LOGO_B64: &str = include_str!("../brand/wall-logo-128.b64");


/// 把 Harness 侧边栏的 DeepSeek 标识替换为 Wall 品牌标识（图标 + 文字）。
///
/// dsh 的 web 前端是 npm 包里的打包产物，升级/重装会被覆盖，所以不在磁盘上改它，
/// 而是在 App 侧注入脚本、运行时替换 DOM 节点：不碰 dsh 的任何文件，也不影响升级。
///
/// 定位依据是 wordmark 里两个裁剪路径的 id（鲸鱼 `...-whale-clip`、徽标 `...-badge-clip`），
/// 比 DOM 层级稳定；即使 dsh 改了这些 id，最坏情况只是标识回退成原样，页面功能不受影响。
///
/// 排版常量取自 wordmark SVG（viewBox `0 0 182 24`）的实测几何：字母区左边缘 26.96、
/// 徽标字母 HARNESS 的 path 包围盒高约 7.2、徽标 rect 的 x 为 129.348。
/// Wall 文字不再去拟合原 deepseek 字母，而是直接按 HARNESS 的实际高度做等比例缩放，
/// 因此换字体、换平台也不会跑版。
pub(crate) const HARNESS_BRAND_SCRIPT: &str = r#"
(function () {
  try {
    var NS = "http://www.w3.org/2000/svg";
    var WALL = "data:image/png;base64,__WALL_LOGO_B64__";
    var LABEL = "Wall";
    var WHALE_SEL = 'g[clip-path="url(#dsh-wordmark-whale-clip)"]';
    var BADGE_SEL = 'g[clip-path="url(#dsh-wordmark-badge-clip)"]';
    var TEXT_X = 26.96;     // 原 "deepseek" 字母区左边缘
    var GLYPH_GAP = 7.83;   // 字母末尾到徽标的间距
    var BADGE_X = 129.348;  // 徽标 rect 的 x
    var BADGE_H = 14;       // 徽标 rect 高度（兜底）
    var BADGE_CY = 12.5;    // 徽标 rect 垂直中心（兜底）

    function swapIcon(g) {
      if (g.getAttribute("data-wall-brand") === "1") return;
      g.setAttribute("data-wall-brand", "1");
      var kids = Array.prototype.slice.call(g.children);
      for (var i = 0; i < kids.length; i++) { kids[i].style.display = "none"; }
      var img = document.createElementNS(NS, "image");
      img.setAttribute("href", WALL);
      img.setAttribute("x", "0.1416");
      img.setAttribute("y", "3.52185");
      img.setAttribute("width", "23.16");
      img.setAttribute("height", "17.0435");
      img.setAttribute("preserveAspectRatio", "xMidYMid meet");
      // 万一被页面 CSP 拦下（罕见），恢复原来的鲸鱼：宁可不换，也不要留空白
      img.addEventListener("error", function () {
        for (var j = 0; j < kids.length; j++) { kids[j].style.display = ""; }
        if (img.parentNode) { img.parentNode.removeChild(img); }
        g.removeAttribute("data-wall-brand");
      });
      g.appendChild(img);
    }

    // 量出 wall 文字在给定字号下的包围盒
    function measureTextBBox(svg, size, weight) {
      var probe = document.createElementNS(NS, "text");
      probe.setAttribute("x", "-9999");
      probe.setAttribute("y", "-9999");
      probe.setAttribute("font-size", String(size));
      probe.setAttribute("font-weight", String(weight));
      probe.setAttribute("fill", "currentColor");
      probe.textContent = LABEL;
      svg.appendChild(probe);
      var bb = { width: 0, height: 0 };
      try { bb = probe.getBBox(); } catch (_) {}
      if (probe.parentNode) { probe.parentNode.removeChild(probe); }
      return bb;
    }

    // 以 HARNESS 徽标字母的实际 path 包围盒作为目标大小
    function getHarnessMetrics(svg) {
      var badge = svg.querySelector(BADGE_SEL);
      if (!badge) return null;
      try {
        var bb = badge.getBBox();
        if (bb.height > 1) {
          return { height: bb.height, cy: bb.y + bb.height / 2 };
        }
      } catch (_) {}
      return null;
    }

    function patchSvg(svg) {
      var whale = svg.querySelector(WHALE_SEL);
      if (!whale) return;                                   // 不是目标 wordmark
      if (svg.querySelector("text[data-wall-label]")) return; // 已替换过
      swapIcon(whale);

      // 隐藏 "deepseek" 字母（svg 直接子级的 path；徽标字母在 g 内不受影响）
      var kids = Array.prototype.slice.call(svg.children);
      for (var i = 0; i < kids.length; i++) {
        if (String(kids[i].tagName).toLowerCase() === "path") {
          kids[i].style.display = "none";
        }
      }

      var metrics = getHarnessMetrics(svg);
      var targetH = metrics ? metrics.height : BADGE_H;
      var targetCy = metrics ? metrics.cy : BADGE_CY;

      var weight = "600";
      var probeSize = 20;
      var probeBB = measureTextBBox(svg, probeSize, weight);
      var size = probeSize;
      if (probeBB.height > 0.5) {
        size = probeSize * targetH / probeBB.height;
      }
      if (!(size > 6 && size < 60)) { size = 20; }

      var t = document.createElementNS(NS, "text");
      t.setAttribute("data-wall-label", "1");
      t.setAttribute("x", String(TEXT_X));
      t.setAttribute("y", String(targetCy));
      t.setAttribute("dominant-baseline", "middle");
      t.setAttribute("font-size", String(size));
      t.setAttribute("font-weight", weight);
      t.setAttribute("fill", "currentColor");
      t.textContent = LABEL;
      svg.appendChild(t);

      // 徽标左移，贴着新文字排，避免中间留一大段空白
      try {
        var bb = t.getBBox();
        var dx = (TEXT_X + bb.width + GLYPH_GAP) - BADGE_X;
        if (isFinite(dx) && Math.abs(dx) > 0.5) {
          for (var m = 0; m < kids.length; m++) {
            var el = kids[m];
            if (el === whale || el === t) continue;
            var tag = String(el.tagName).toLowerCase();
            if (tag === "rect" || tag === "g") {
              el.setAttribute("transform", "translate(" + dx.toFixed(2) + " 0)");
            }
          }
        }
      } catch (_) {}
    }

    function patch() {
      var groups = document.querySelectorAll(WHALE_SEL);
      for (var i = 0; i < groups.length; i++) {
        var svg = groups[i].ownerSVGElement || groups[i].parentNode;
        if (svg) { patchSvg(svg); }
      }
    }

    var scheduled = false;
    function schedule() {
      if (scheduled) return;
      scheduled = true;
      setTimeout(function () { scheduled = false; patch(); }, 100);
    }
    function start() {
      patch();
      new MutationObserver(schedule).observe(document.documentElement, {
        childList: true,
        subtree: true
      });
    }
    if (document.documentElement) {
      start();
    } else {
      document.addEventListener("readystatechange", function onReady() {
        if (!document.documentElement) return;
        document.removeEventListener("readystatechange", onReady);
        start();
      });
    }
  } catch (_) {}
})();
"#;


/// 内置 Node 版本。
///
/// 必须同时满足兼容区间内全部 dsh 的 `engines.node`：npm 上 0.2.3-alpha.x 要求
/// `^24.22.3`，而 0.2.2-rc.5 只要求 `>=24.9.0`，所以取 24 线的最新补丁版本。
/// 24.19.0 会让 0.2.3-alpha.4 装完就带 EBADENGINE（npm 只告警，功能不保证）。
pub(crate) const NODE_VERSION: &str = "24.23.0";

/// 内置 dsh 的兜底版本：仅在查不到 npm 版本清单时使用（正常走
/// `resolve_bundled_dsh_target`）。必须落在下面的兼容区间内，否则兜底也会装错。
pub(crate) const DSH_VERSION: &str = "0.2.2-rc.5";

/// 与当前客户端兼容的 dsh 版本区间：主版本/次版本都必须等于这两个值。
///
/// 为什么要有区间：dsh 的 CLI 与本地协议随版本演进，客户端按某一代的命令与
/// 参数写死。把 npm 上的「最新」无条件装进来（例如将来的 0.3.x），轻则功能
/// 对不上，重则 Harness 起不来，而用户只会看到「装完了但用不了」。
/// 升客户端时同步上调这里，并跑一遍 harness 冒烟。
pub(crate) const DSH_COMPATIBLE_MAJOR: u64 = 0;
pub(crate) const DSH_COMPATIBLE_MINOR: u64 = 2;

/// 兼容区间下界：0.2 线里更早的构建协议未定型，也不装。
pub(crate) const DSH_COMPATIBLE_MIN: &str = "0.2.2-rc.5";

/// 兼容区间的展示用简写（前端提示「只装哪些版本」时用）。
pub(crate) const DSH_COMPATIBLE_LINE: &str = "0.2.x";

pub(crate) const DSH_PACKAGE: &str = "@deepseek-ai/dsh";

/// 自定义更新源配置文件名，位于 App 数据目录
/// （Windows: %APPDATA%\com.sduwall.wall-deepseek-harness-desk\update.json）。
/// 存在且可解析时才检查 App 更新；不存在时完全跳过，永远不会请求上游仓库。
pub(crate) const UPDATE_SOURCE_CONFIG_FILE: &str = "update.json";

/// 客户端出网代理配置文件名，位于 App 数据目录
/// （Windows: %APPDATA%\com.sduwall.wall-deepseek-harness-desk\proxy.json）。
pub(crate) const PROXY_CONFIG_FILE: &str = "proxy.json";

/// 走代理时永远直连的地址：本机 dsh / 管控端 / WebView 反向代理都在这里，
/// 让它们绕道代理只会变慢甚至失败。
pub(crate) const PROXY_NO_PROXY: &str = "localhost,127.0.0.1,::1";

pub(crate) const NPM_METADATA_URL: &str = "https://registry.npmjs.org/@deepseek-ai%2fdsh";

/// Node.js 安装包的下载源，按顺序尝试（第一个成功后即停）。
///
/// 官方 `nodejs.org` 在国内经常只有 100 KB/s 上下，38 MB 的安装包要跑六七分钟，
/// 期间长连接被中途掐断就会整体失败；npmmirror 是官方 dist 的完整镜像，
/// 同一份文件实测能到 6 MB/s，所以放第一位，官方地址作为镜像不可用时的兜底。
pub(crate) const NODE_DIST_MIRRORS: [&str; 2] = [
    "https://cdn.npmmirror.com/binaries/node",
    "https://nodejs.org/dist",
];

