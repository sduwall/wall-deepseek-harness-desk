#![allow(unused_imports)] // 兄弟模块 glob 导入属有意设计，未用到的不产生告警
use crate::prelude::*;

use crate::config::*;
use crate::net::*;
use crate::version::*;
use crate::util::*;
use crate::dsh::*;
use crate::runtime::*;
use crate::update::*;
use crate::window::*;
use crate::platform::*;
use crate::tray::*;

#[derive(Clone)]
pub(crate) struct HarnessState {
    pub(crate) lifecycle: Arc<Mutex<()>>,
    pub(crate) child: Arc<Mutex<Option<Child>>>,
    pub(crate) port: Arc<AtomicU16>,
    // 应用内同源代理监听端口：主窗口经此代理加载 /desk/（desk 界面），iframe 经同源根
    // / 加载 dsh。两者同 origin，使 dsh 的 SameSite=Strict 鉴权 cookie 为第一方、不再 401。
    pub(crate) proxy_port: Arc<AtomicU16>,
    pub(crate) memory_saver: Arc<AtomicBool>,
    pub(crate) keep_alive_after_window_destroy: Arc<AtomicBool>,
    pub(crate) main_window_recreating: Arc<AtomicBool>,
    pub(crate) dsh_path: Arc<Mutex<Option<PathBuf>>>,
    // dsh >= 0.1.5 在 `dsh web: <url>` 行里附带一个 process launch token
    // （query 参数 token=...）。浏览器根路径必须带它换取鉴权 cookie，否则
    // 根页面与 /api 一律 401。desk 从 stdout 解析后存这里；旧版 dsh 没有
    // token，此字段为 None，整条链路回退到旧的无鉴权行为。
    pub(crate) web_token: Arc<Mutex<Option<String>>>,
    // dsh 是否真的输出了 `dsh web:` 这一行（即它确实以 Web 服务模式启动、
    // 准备提供可内嵌的 Web 界面）。Web 型 profile 起来后必有此行；终端/TUI
    // 型 profile（如 tui / wall-acp）或其 Web 服务未能正常启动的 profile 永远
    // 不会输出。结合"端口是否实际监听"一起在宽限时间后判定"非 Web profile"
    // 并快速失败，避免空转。
    pub(crate) web_server_announced: Arc<AtomicBool>,
    // dsh 是否已经**真的能用**（打印了 `dsh web:` 行，且鉴权探活通过）。
    // 进程存活 ≠ 就绪：冷启动要先建 client bundles，这期间端口还没起，界面若提前
    // 挂 iframe 只会停在「反代 dsh 失败」。前端据此区分「启动中」与「运行中」。
    pub(crate) harness_ready: Arc<AtomicBool>,
    // 启动代际计数器：每次启动 dsh 递增。stdout 令牌读取线程只在自己所属代际有效，
    // 防止被强杀进程遗留的读取线程在管道关闭前延迟 flush 旧 token / 旧端口，污染新进程
    // 的 web_token / web_server_announced / 端口状态（表现为自动重启后探活拿到旧 token
    // 或 401、自愈卡死）。
    pub(crate) harness_epoch: Arc<AtomicU64>,
    pub(crate) logs: Arc<Mutex<VecDeque<HarnessLog>>>,
    pub(crate) last_error: Arc<Mutex<Option<String>>>,
    pub(crate) last_exit_code: Arc<Mutex<Option<i32>>>,
    // Unix-millis timestamp of the most recent backend event frame received by
    // the task watcher; 0 when no event has been seen yet. The shell uses this
    // to decide when the Harness has been idle long enough to safely recycle
    // the WebView page and reclaim the renderer's accumulated memory.
    pub(crate) last_event_at: Arc<AtomicI64>,
    pub(crate) runtime_installing: Arc<AtomicBool>,
    /// 用户请求取消当前 npm 安装（内置/自定义目录共用）。安装轮询检测到后终止 npm 进程树。
    pub(crate) runtime_install_cancel: Arc<AtomicBool>,
    pub(crate) runtime_message: Arc<Mutex<String>>,
    pub(crate) app_update_installing: Arc<AtomicBool>,
    // 已弹过系统通知的 App 新版本号（进程内去重，不落盘）。
    pub(crate) last_update_notice: Arc<Mutex<String>>,
    pub(crate) notify_enabled: Arc<AtomicBool>,
    pub(crate) notify_task_completed: Arc<AtomicBool>,
    pub(crate) notify_interaction: Arc<AtomicBool>,
    pub(crate) pending_attention: Arc<AtomicI64>,
    pub(crate) language: Arc<Mutex<String>>,
    // Set the first time we auto-start the Harness backend from the Rust
    // side of the app boot (see `auto_start_harness`). Frontend bootstrap
    // also kicks off a start, so this guard makes the Rust attempt fire at
    // most once per process even if setup re-runs.
    pub(crate) auto_started_dsh: Arc<AtomicBool>,
    // 用户主动停止 Harness（stop 命令 / 退出）时置 true；崩溃自愈守护据此跳过
    // 自愈，避免把"故意停掉"误判成崩溃去反复拉起。内部临时停止（更新/探活超时）不置。
    pub(crate) stop_requested: Arc<AtomicBool>,
    // 最近一次受控停止的 dsh 子进程 PID（0 = 无）。stop_harness_inner 在杀进程前写入。
    // 崩溃自愈守护用「本次等待到的 PID == 该标记」判断是不是受控重启/停止：
    // stop_requested 在 restart 的 stop→start 间隙会被立刻清掉，守护轮询可能读到 false，
    // 把 profile 切换误判成异常退出。PID 是代际唯一标识，不受标志清零时序影响。
    pub(crate) intentional_stop_pid: Arc<AtomicU64>,
    // 连续崩溃计数；达到上限后停止自愈，等待用户手动干预。用户主动 start/restart
    // 或登录自启成功时清零。
    pub(crate) consecutive_crashes: Arc<AtomicU16>,
    // 手动安全模式开关（前端下发）：开启后以干净的 web 基线 profile 启动 Harness，
    // 绕过自定义/实验性 profile。A3 多 Profile 上线后其价值才完整体现。
    pub(crate) safe_mode: Arc<AtomicBool>,
    // 崩溃自动触发的安全模式：连续崩溃达到阈值后由自愈守护置位，以安全模式重启；
    // 用户下次手动 start/restart 成功后清零。
    pub(crate) safe_mode_auto: Arc<AtomicBool>,
    // 上次启动的 profile 是否为 web 型（可被本应用内嵌 web 界面承载）。默认 true；
    // 当检测到 dsh 因 `unknown option '--port'` 立即退出（CLI 型 profile）时置为 false，
    // 崩溃自愈守护据此跳过自愈（CLI 型被本应用优雅停止不算崩溃）。
    pub(crate) last_profile_is_web: Arc<AtomicBool>,
    // 本轮退出是否由「系统/自定义 dsh 明确损坏」导致（入口模块缺失、shim 失效、
    // 无法执行）。与普通崩溃不同：退避重启或安全模式都救不了损坏的运行时，崩溃
    // 自愈守护据此熔断，改由自动恢复流程持久化切到 auto 并安装可用运行时。
    // 每次启动尝试开始时清零，命中损坏时置位，恢复成功（running）后由守护/启动复位。
    pub(crate) runtime_broken: Arc<AtomicBool>,
    // 本次应用会话内，系统/自定义 dsh「进程存活但静默不就绪」（端口无任何响应、未输出
    // `dsh web:`，超过静默宽限）已自动回退过一次。仅内存态、不持久化；用户手动重新
    // 选择系统来源时复位。用于阻断「超时→自动切 auto→仍超时→再自动切」的反复循环。
    pub(crate) hang_auto_fallback_used: Arc<AtomicBool>,
    // 最近一次启动 dsh 的 stderr 累积文本；用于启动时实时判断 profile 类型
    // （CLI 型会打印 `unknown option '--port'`）。每次启动前清空。
    pub(crate) last_stderr: Arc<Mutex<String>>,
    // App 启动时刻（Unix 毫秒），用于遥测上报在线时长与 loginTime。
    pub(crate) app_start_time: Arc<std::sync::atomic::AtomicI64>,
    // CLOSE 遥测上报守卫：整个进程生命周期只上报一次，避免 ExitRequested 与
    // RunEvent::Exit 重复触发导致双份 CLOSE。
    pub(crate) close_reported: Arc<AtomicBool>,
    // 当前选中的 dsh profile（默认 "web"）；非安全模式下以此 profile 启动 Harness。
    // 安全模式（手动或崩溃自动）会强制回退到干净的 web 基线，忽略此值。
    pub(crate) active_profile: Arc<Mutex<String>>,
    // 本次 dsh 进程实际加载的 profile。安全模式会把它强制成 web 基线，
    // 与用户选择（active_profile）可能不同，前端据此显示「实际运行的是哪个」。
    pub(crate) running_profile: Arc<Mutex<String>>,
    /// 当前选中的工作台码（空 = 未选工作台，按普通 profile 启动）。
    /// 工作台共享归属 profile 的依赖，但启用插件 / 技能 / 会话相互隔离；
    /// 隔离由启动时附加的工作台 patch 层（--patch）兑现。
    pub(crate) active_workspace: Arc<Mutex<String>>,
}


#[derive(Serialize, Clone, Debug)]
pub(crate) struct NotificationPrefsView {
    pub(crate) enabled: bool,
    pub(crate) task_completed: bool,
    pub(crate) interaction: bool,
}


#[derive(Serialize, Clone, Debug)]
pub(crate) struct HarnessLog {
    pub(crate) stream: String,
    pub(crate) message: String,
}


#[derive(Serialize, Clone, Debug)]
pub(crate) struct HarnessStatus {
    pub(crate) running: bool,
    /// 进程活着但还没就绪时为 false（冷启动构建 client bundles 阶段）。
    pub(crate) ready: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) port: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) pid: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) dsh_path: Option<String>,
    /// 本次 dsh 进程实际加载的 profile（安全模式回退时与用户选择不同）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) profile: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) exit_code: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) last_event_at: Option<i64>,
}


#[derive(Serialize, Clone, Debug)]
pub(crate) struct RuntimeStatus {
    pub(crate) available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) version: Option<String>,
    /// 实际探测到的 Node 版本（来自当前生效的 node 可执行文件）；探测不到时为空字符串。
    /// 不再返回常量 NODE_VERSION —— 那是「内置 Node 的目标版本」，不代表当前实际在用的版本。
    pub(crate) node_version: String,
    /// dsh 来源分类：bundled（应用安装并托管）/ system（PATH）/ custom（DSH_BIN）。
    /// 前端据此显示准确文案，避免把系统 dsh 也标成「内置」。
    pub(crate) source: RuntimeSource,
    /// 当前 dsh 是否为应用托管（source == bundled）的派生标记，便于前端快速判断。
    pub(crate) managed: bool,
    /// 已安装的内置 dsh 版本（与当前生效来源无关），未安装时为空。
    /// 「安装内置 dsh」入口据此判断是否需要安装 —— 系统 PATH / DSH_BIN 里有 dsh
    /// 并不代表内置已安装，用 source 判断会让入口在只有系统 dsh 的机器上消失。
    /// 多版本并存时这里取「已装的最高版本」，仅作「内置已装」的判据与更新比较基准。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) bundled_version: Option<String>,
    /// 内置 dsh 当前被选中的版本（多版本并存时由用户指定，未指定则等于最高版本）。
    /// source 为 bundled 时 `version` 与它一致；system/custom 时它只表示「内置那份选的是谁」。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) active_dsh_version: Option<String>,
    /// 内置 dsh 的兼容区间（由客户端维护，见 config.rs）：前端在「安装内置 dsh」
    /// 旁边直接告诉用户能装哪些版本，而不是等装完才发现版本不对。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) bundled_compatible_line: Option<String>,
    /// 兼容区间的版本下界，与 bundled_compatible_line 合起来才是完整口径。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) bundled_compatible_min: Option<String>,
    pub(crate) runtime_root: String,
    pub(crate) logs_directory: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) path: Option<String>,
    pub(crate) installing: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub(crate) message: String,
}

/// 内置 dsh 的一个已安装版本（`<runtime>/dsh/<version>/` 目录）。
///
/// 目录天然按版本并列，因此多份可以同时存在；「用哪一份」由
/// `runtime-preference.json` 的 `dsh_version` 决定，未指定时取最高版本。
#[derive(Serialize, Clone, Debug)]
pub(crate) struct DshVersionInfo {
    pub(crate) version: String,
    /// 版本目录的绝对路径，便于「打开目录」与排查。
    pub(crate) path: String,
    /// 目录 mtime（秒级），前端格式化成本地时间。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) installed_at: Option<i64>,
    /// 目录占用字节数（递归求和；前端显示成 MB）。
    pub(crate) size_bytes: u64,
    /// 是否在客户端兼容区间内（区间外的版本能装不能选）。
    pub(crate) compatible: bool,
    /// 是否是当前被选中的那一份。
    pub(crate) active: bool,
}


/// 本机「系统 / 自定义」来源里被发现的一份 dsh。
///
/// 系统的 dsh 不像内置那份有 `runtime/dsh/<version>` 目录可枚举，只能从
/// DSH_BIN、PATH 与 npm 全局目录里找可执行文件再探测版本，因此版本可能未知。
#[derive(Serialize, Clone, Debug)]
pub(crate) struct SystemDshVersionInfo {
    /// 探测到的版本号；`.cmd` 垫片或 probe 失败时为 None。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) version: Option<String>,
    /// 可执行文件（Windows 上是 `.cmd` 垫片）的绝对路径。
    pub(crate) path: String,
    /// 展示用的来源描述：`DSH_BIN`、`npm 全局`、`PATH`、`custom`（手动添加）。
    pub(crate) origin: String,
    /// 是否是当前实际在用的那一份（偏好里选中的，或按优先级命中的）。
    pub(crate) active: bool,
    /// 是否在客户端兼容区间内。
    pub(crate) compatible: bool,
    /// 是否由用户在设置页手动添加（区别于 DSH_BIN / PATH 自动探测）。
    /// 手动添加的行允许移除；自动探测的行只能选择，不能删除系统环境里的文件。
    #[serde(default)]
    pub(crate) custom: bool,
}

/// 运行时来源：决定启动页该显示「内置」还是「系统 / 自定义」。
#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum RuntimeSource {
    /// 由应用安装到 runtime 目录并托管（随包/首装下载 + 后续自更新）。
    Bundled,
    /// 来自系统 PATH。
    System,
    /// 由 DSH_BIN 显式指定。
    Custom,
}


/// 运行 dsh 时用哪一份（设置页「运行时来源」三选一）。
///
/// 和 `RuntimeSource` 的区别：那是「当前实际生效的是谁」的探测结果，
/// 这是「用户要求用谁」的偏好。之前只有一个 `prefer_bundled` 布尔，
/// 关掉就变成「内置优先、没有才回退系统」，用户想明确指定系统那份时没有入口。
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum RuntimeMode {
    /// 内置优先；未安装内置时回退 DSH_BIN / 系统 PATH（历史行为）。
    #[default]
    Auto,
    /// 只用应用托管的内置 dsh；没有就提示安装，绝不偷偷换用系统那份。
    Bundled,
    /// 只用系统环境里的 dsh（DSH_BIN → PATH），忽略内置那份。
    System,
}


/// 客户端出网代理配置（设置 → 高级 → 客户端代理）。
///
/// 影响范围是「客户端自己发起的出网请求」：检查更新、拉发布说明、遥测，
/// 以及下载 Node / 安装内置 dsh 这些走 npm 的子进程（靠继承进程环境变量）。
/// 内嵌 WebView 到本机 dsh 的反向代理（`proxy.rs`）不受影响。
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ProxyMode {
    /// 跟随操作系统：Windows 读注册表 Internet Settings，macOS 读 scutil，
    /// 其它平台沿用环境变量里已有的代理。
    #[default]
    System,
    /// 用下面 `url` 里填的代理地址。
    Custom,
    /// 直连，忽略系统与环境的代理（「挂了代理反而更慢」时的自救开关）。
    Off,
}


#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProxyConfig {
    pub(crate) mode: ProxyMode,
    /// `custom` 模式下的代理地址，形如 `http://127.0.0.1:7890`。
    #[serde(default)]
    pub(crate) url: String,
}


/// npm 仓库条目（插件中心「npm 搜索」按顺序逐个尝试）。
///
/// 顺序即优先级：用户可以在 设置 → 高级 → npm 仓库 里上下调整，
/// 搜索与 tarball 下载都按同一份顺序走，避免「镜像搜到、官网下载」的不一致。
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NpmRegistry {
    /// 稳定标识：内置项为 `npmmirror` / `npmjs`，自定义项由后端生成。
    pub(crate) id: String,
    /// 展示名（默认值即 registry 域名，用户可改）。
    pub(crate) name: String,
    /// registry 根地址，只存 scheme + host（可带端口），不带路径/查询。
    pub(crate) url: String,
    /// 关掉即跳过该仓库，但仍保留在列表里，方便随时恢复。
    #[serde(default = "default_registry_enabled")]
    pub(crate) enabled: bool,
    /// 内置项不允许删除（只能禁用/排序）。
    #[serde(default)]
    pub(crate) builtin: bool,
}


fn default_registry_enabled() -> bool {
    true
}


/// npm 仓库配置（`npm.json`）。默认就是产品口径：npmmirror 优先、npm 官方兜底。
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NpmRegistryConfig {
    pub(crate) registries: Vec<NpmRegistry>,
}


impl Default for NpmRegistryConfig {
    fn default() -> Self {
        Self {
            registries: vec![
                NpmRegistry {
                    id: "npmmirror".to_string(),
                    name: "npmmirror".to_string(),
                    url: "https://registry.npmmirror.com".to_string(),
                    enabled: true,
                    builtin: true,
                },
                NpmRegistry {
                    id: "npmjs".to_string(),
                    name: "npm 官方".to_string(),
                    url: "https://registry.npmjs.org".to_string(),
                    enabled: true,
                    builtin: true,
                },
            ],
        }
    }
}


#[derive(Serialize, Clone, Debug)]
pub(crate) struct DshUpdateStatus {
    /// 内置 dsh 是否已安装（与当前运行的是不是它无关）。
    pub(crate) managed: bool,
    /// 内置已安装的最高版本：更新比较与「内置已装」判据都用它。
    /// 注意它**不是**当前生效版本 —— 用户可能选了系统 dsh 或锁定了某个内置版本。
    pub(crate) current_version: Option<String>,
    /// 当前实际生效的 dsh 版本（由命令行探测得到），来源见 active_source。
    /// 之前前端拿 current_version 当「当前生效版本」显示，选「系统 dsh」时会谎报成内置版本。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) active_version: Option<String>,
    /// 当前实际生效的 dsh 来源：bundled / system / custom。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) active_source: Option<RuntimeSource>,
    pub(crate) latest_version: Option<String>,
    pub(crate) available: bool,
    pub(crate) status: String,
}


#[derive(Serialize, Clone, Debug)]
pub(crate) struct AppUpdateStatus {
    pub(crate) configured: bool,
    pub(crate) current_version: String,
    pub(crate) latest_version: Option<String>,
    pub(crate) available: bool,
    pub(crate) status: String,
    /// 本次检查命中的更新源：cloud（管控端）/ release（Gitee·GitHub）/ none。
    pub(crate) source: String,
    pub(crate) release_url: Option<String>,
    pub(crate) download_url: Option<String>,
    pub(crate) asset_name: Option<String>,
    pub(crate) notes: Option<String>,
}


#[derive(Serialize, Clone, Debug)]
pub(crate) struct UpdateProgress {
    pub(crate) message: String,
    pub(crate) fraction: Option<f64>,
    pub(crate) done: bool,
    pub(crate) error: Option<String>,
}


#[derive(Deserialize, Clone, Debug)]
pub struct GithubRelease {
    pub tag_name: String,
    // GitHub 的 release 对象带 html_url；Gitee v5 的 release 对象没有该字段，
    // 缺省后由 fetch_latest_release 按仓库与 tag 构造发行版页面 URL。
    #[serde(default)]
    pub html_url: String,
    pub body: Option<String>,
    // GitHub 与 Gitee 的 release 对象都带有 draft / prerelease 字段，用于过滤非正式发布。
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub prerelease: bool,
    // GitHub 字段为 assets；Gitee v5 历史上返回 attach_files，两者兼容。
    #[serde(default, alias = "attach_files", alias = "attachments")]
    pub assets: Vec<GithubAsset>,
}


#[derive(Deserialize, Clone, Debug)]
pub struct GithubAsset {
    pub name: String,
    // GitHub 字段为 browser_download_url；Gitee 为 download_url。
    #[serde(alias = "download_url")]
    pub browser_download_url: String,
    // GitHub 提供 sha256 digest；Gitee 无此字段，缺省时跳过哈希校验。
    pub digest: Option<String>,
    pub size: Option<u64>,
}


/// App 更新源（二次开发的私有发布通道）。从 App 数据目录的 `update.json`
/// 读取，当前支持 Gitee（含私有库，查询与附件下载均通过 access_token 鉴权）
/// 和匿名/带 token 的 GitHub。
#[derive(Deserialize, Serialize, Clone, Debug)]
pub struct UpdateSourceConfig {
    /// "gitee"（默认）或 "github"。
    #[serde(default)]
    pub provider: String,
    pub owner: String,
    pub repo: String,
    /// Gitee 私人令牌（scope: projects）；私有库必填，公开库可留空。
    #[serde(default)]
    pub access_token: String,
    /// 可选备用下载源（基址，形如 https://mirror.example.com）。与主源同路径、
    /// 不同 host：主源不可达时回退到此源下载同一更新包，实现双源更新。
    /// 仅接受 https，其它值视为未配置（走单源）。
    #[serde(default)]
    pub mirror: String,
}


impl UpdateSourceConfig {
    pub fn is_gitee(&self) -> bool {
        !self.provider.eq_ignore_ascii_case("github")
    }

    pub(crate) fn api_base(&self) -> &'static str {
        if self.is_gitee() {
            "https://gitee.com/api/v5/repos"
        } else {
            "https://api.github.com/repos"
        }
    }

    pub fn releases_latest_url(&self) -> String {
        format!("{}/{}/{}/releases/latest", self.api_base(), self.owner, self.repo)
    }

    pub fn releases_page_url(&self) -> String {
        if self.is_gitee() {
            format!("https://gitee.com/{}/{}/releases", self.owner, self.repo)
        } else {
            format!("https://github.com/{}/{}/releases", self.owner, self.repo)
        }
    }

    /// 备用源的同一资产下载地址：把主 URL 的 `scheme://host[:port]` 替换为
    /// `mirror` 基址，保留 `/path?query`。`mirror` 为空或非 https 时返回 None，
    /// 表示不启用备用源（单源模式）。
    pub fn mirror_asset_url(&self, asset: &GithubAsset) -> Option<String> {
        let mirror = self.mirror.trim();
        if mirror.is_empty() || !mirror.starts_with("https://") {
            return None;
        }
        // 跳过 scheme://，再取首个 / 之后的 path+query。
        let after_scheme = asset
            .browser_download_url
            .find("://")
            .map(|i| &asset.browser_download_url[i + 3..])?;
        let path = after_scheme.find('/').map(|j| &after_scheme[j..]).unwrap_or("");
        Some(format!("{}{}", mirror.trim_end_matches('/'), path))
    }
}


/// 更新源配置的对外视图（不回传 access_token 明文，仅回传是否存在）。
#[derive(Serialize, Clone, Debug)]
pub(crate) struct UpdateSourceView {
    /// "gitee"（默认）或 "github"。
    pub(crate) provider: String,
    pub(crate) owner: String,
    pub(crate) repo: String,
    pub(crate) has_token: bool,
    pub(crate) mirror: String,
}


/// owner/repo 只允许 URL 路径安全字符，防止配置注入路径或查询串。
pub fn is_safe_repo_segment(value: &str) -> bool {
    !value.is_empty()
        && value
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'))
}


pub(crate) fn load_update_source_config(app: &AppHandle) -> Option<UpdateSourceConfig> {
    let path = app
        .path()
        .app_data_dir()
        .ok()?
        .join(UPDATE_SOURCE_CONFIG_FILE);
    let contents = fs::read_to_string(path).ok()?;
    serde_json::from_str::<UpdateSourceConfig>(contents.trim())
        .ok()
        .filter(|cfg| is_safe_repo_segment(&cfg.owner) && is_safe_repo_segment(&cfg.repo))
}


/// 单个插件（bundle）在导入配方时的安装结果。
#[derive(Serialize, Clone, Debug)]
pub(crate) struct PluginInstallStatus {
    pub(crate) name: String,
    pub(crate) ok: bool,
    pub(crate) message: String,
}

/// `import_recipe` 命令的结果：把一份配方落成一个 dsh profile，并安装配方声明的
/// 插件（bundles）。前端据此逐条展示安装状态。
#[derive(Serialize, Clone, Debug)]
pub(crate) struct RecipeImportResult {
    pub(crate) profile: String,
    pub(crate) created: bool,
    pub(crate) plugins: Vec<PluginInstallStatus>,
    pub(crate) error: Option<String>,
}

/// `install_plugin` 命令的结果：安装成功时给出新装上的依赖名（前端可据此刷新
/// 「已安装」标记），失败时给出可读的原因。
///
/// 失败**不**用 `Err` 返回：命令本身执行成功、只是 pnpm 装不上属于业务结果，
/// 前端要在面板内联展示失败原因（而不是只弹一个系统通知）。
#[derive(Serialize, Clone, Debug)]
pub(crate) struct InstallOutcome {
    /// 是否安装成功。
    pub(crate) ok: bool,
    /// 成功时装上的真实依赖名（pnpm 解析后的包名），失败时为空。
    pub(crate) installed: Option<String>,
    /// 失败原因 / 附加说明（成功时为空）。
    pub(crate) message: Option<String>,
}

impl InstallOutcome {
    pub(crate) fn success(installed: String) -> Self {
        Self {
            ok: true,
            installed: Some(installed),
            message: None,
        }
    }

    pub(crate) fn failure(message: String) -> Self {
        Self {
            ok: false,
            installed: None,
            message: Some(message),
        }
    }
}

