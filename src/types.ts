// Shared types for the Tauri command payloads and the React store. Fields are
// intentionally permissive (most optional) to avoid friction with the loosely
// structured JSON the Rust side returns.

export type Lang = "zh" | "en";

export interface HarnessStatus {
  running: boolean;
  url?: string;
  pid?: number;
  port?: number;
  dsh_path?: string;
  /** 本次 dsh 进程实际加载的 profile（安全模式回退时与用户选择不同） */
  profile?: string;
  error?: string;
  last_event_at?: number;
}

/** dsh 来源：bundled=应用安装托管 / system=系统 PATH / custom=DSH_BIN 指定 */
export type RuntimeSource = "bundled" | "system" | "custom";

/** 运行 dsh 时用哪一份：auto=内置优先（未装回退系统）/ bundled=只用内置 / system=只用系统环境。 */
export type RuntimeMode = "auto" | "bundled" | "system";

export interface RuntimeStatus {
  available?: boolean;
  installing?: boolean;
  version?: string;
  /** 当前实际生效的 Node 版本（探测不到为空串），不再是内置目标版本常量 */
  node_version?: string;
  /** dsh 来源分类 */
  source?: RuntimeSource;
  /** source === "bundled" 的派生标记 */
  managed?: boolean;
  /**
   * 已安装的内置 dsh 版本（与当前生效来源无关），未安装时为空。
   * 「安装内置 dsh」入口用它判断，而不是用 source —— 只有系统 dsh 时
   * source 是 system，但内置确实没装，入口不能消失。
   */
  bundled_version?: string | null;
  /** 内置 dsh 的兼容区间（客户端维护）：安装与更新只会选这个区间内的版本 */
  bundled_compatible_line?: string | null;
  /** 兼容区间的版本下界，与 bundled_compatible_line 合起来才是完整口径 */
  bundled_compatible_min?: string | null;
  runtime_root?: string;
  path?: string;
  message?: string;
  logs_directory?: string;
}

export interface AppUpdateStatus {
  available?: boolean;
  current_version?: string;
  latest_version?: string;
  status?: string;
  configured?: boolean;
  /** cloud=管控端分发，release=Gitee/GitHub 兜底，none=无可用源 */
  source?: string;
  release_url?: string;
  download_url?: string;
  asset_name?: string;
  notes?: string;
}

export interface DshUpdateStatus {
  available?: boolean;
  current_version?: string;
  latest_version?: string;
  status?: string;
}

export interface UpdateSourceView {
  provider: string;
  owner: string;
  repo: string;
  has_token: boolean;
  mirror: string;
}

export interface HarnessLog {
  stream?: string;
  message?: string;
}

export interface UpdateProgress {
  done?: boolean;
  message?: string;
  fraction?: number;
  error?: string;
}

export interface NotificationPrefs {
  enabled: boolean;
  taskCompleted: boolean;
  interaction: boolean;
}

export type Phase = "idle" | "starting" | "running" | "error";
export type BusyOperation = "start" | "stop" | "dsh-update" | "runtime-install" | null;
export type UpdateKind = "app" | "dsh" | null;

export interface ProgressView {
  title: string;
  message: string;
  fraction: number;
  done: boolean;
  error: string | null;
}

/** 客户端出网代理：跟随系统 / 自定义地址 / 直连。 */
export type ProxyMode = "system" | "custom" | "off";

export interface ProxyConfig {
  mode: ProxyMode;
  /** custom 模式下的代理地址，形如 http://127.0.0.1:7890 */
  url: string;
}

export interface ToastView {
  message: string;
  error: boolean;
}

/** 通知分类，用于通知中心的图标/配色与筛选。 */
export type NotificationCategory =
  | "catalog"    // 管控端目录变更（上架/下架）
  | "harness"    // Harness 启动/停止/崩溃自愈
  | "update"     // 应用/引擎更新
  | "plugin"     // 插件/配方安装卸载
  | "system"     // 系统级通知（窗口/云同步等）
  | "info"       // 普通操作反馈
  | "error";     // 错误提示

/** 一条可持久化的通知（Toast 与系统通知的历史留存）。 */
export interface AppNotification {
  id: string;
  title: string;
  body: string;
  category: NotificationCategory;
  timestamp: number;
  read: boolean;
  /** 可选的结构化详情，点击通知展开查看。 */
  detail?: Record<string, string>;
  /** 服务端通知 id（来自通知中心）；本地事件通知没有该字段。 */
  noticeId?: number;
}

// Recipe plaza: a curated dsh profile + plugin stack imported with one click.
export interface PluginInstallStatus {
  name: string;
  ok: boolean;
  message: string;
}

export interface RecipeImportResult {
  profile: string;
  created: boolean;
  plugins: PluginInstallStatus[];
  error: string | null;
}

// 后端在导入过程中每装完一个插件就广播一次 `recipe-import-progress` 事件，
// 前端据此逐条显示进度，而不是等全部完成才出结果。
export interface RecipeImportProgress {
  profile: string;
  index: number;
  total: number;
  plugin: PluginInstallStatus;
}

// A7 插件管理：后端 `list_profile_plugins` 返回的单个已安装插件。
export interface PluginInfo {
  name: string;
  // dependencies 里的安装规格（可能是 file:/link:/workspace:，不一定是版本号）。
  version: string;
  // 从已安装包的 package.json 读到的真实版本；读不到时为 null（该项会被快照跳过）。
  installedVersion?: string | null;
  // @deepseek-ai/dsh-base 等核心运行时标记为保护项，前端禁用其卸载按钮。
  protected: boolean;
  // 类型由后端扫描包目录内是否含 SKILL.md 判定，用于「已安装」tab 分区展示。
  // 旧版后端未返回时按插件处理。
  capType?: "PLUGIN" | "SKILL";
}

// A7 插件管理：`list_profile_plugins` 的整体返回结构。
export interface ProfilePlugins {
  profile: string;
  plugins: PluginInfo[];
}

// C3 能力快照：当前生效上下文里已安装的技能。
//
// 普通 Profile 模式读全局根 <dshHome>/skills；启用工作台时读工作台自有目录
// <dshHome>/workspaces/<code>/skills（隔离层把发现根指向那里并关掉了默认根）。
export interface InstalledSkill {
  name: string;
  version: string | null;
  path: string;
}

export interface InstalledSkills {
  root: string;
  /** 技能来源：workspace=工作台隔离目录，global=全局目录。 */
  source?: "workspace" | "global" | string;
  skills: InstalledSkill[];
}

/**
 * 能力快照上报结果。
 *
 * 面板手动上报时据此渲染文案；切换 profile / 工作台后的自动上报只关心 ok 与
 * error（失败静默，不打扰用户）。
 */
export interface CapabilitySnapshotReport {
  ok: boolean;
  /** 上报时带的「环境」值：普通模式是 profile 名，工作台模式是 `profile@工作台码`。 */
  profile: string;
  /** 上报的能力项总数。 */
  itemCount: number;
  pluginCount: number;
  skillCount: number;
  /** 因缺版本被跳过的能力项数。 */
  skipped: number;
  /**
   * true = 采集到了能力但全部缺有效版本，因此**没有**发请求。
   *
   * 空快照会把服务端该环境的在用清单整体清零，这种情况必须让用户知道
   * 「本次没上报」，而不是显示成「上报成功但 0 项」。
   */
  allSkipped?: boolean;
  /** 失败原因（ok=false 时有值）。 */
  error?: string;
}

// C3 市场：`install_plugin` 命令的结果。失败也返回（而非抛错），让面板能内联展示原因。
export interface InstallOutcome {
  ok: boolean;
  // 成功时装上的真实依赖名；失败时为空。
  installed: string | null;
  // 失败原因 / 附加说明；成功时为空。
  message: string | null;
}
