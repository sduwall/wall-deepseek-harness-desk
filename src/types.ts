// Shared types for the Tauri command payloads and the React store. Fields are
// intentionally permissive (most optional) to avoid friction with the loosely
// structured JSON the Rust side returns.

export type Lang = "zh" | "en";

export interface HarnessStatus {
  running: boolean;
  /**
   * 进程活着且 Web 服务真的可用。冷启动（构建 client bundles）期间为 false：
   * 此时不能挂 Web UI，否者 iframe 会停在反代失败页面。
   */
  ready?: boolean;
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
  /**
   * 内置 dsh 当前被选中的版本（多版本并存时由用户指定；未指定等于已装的最高版本）。
   * source 为 bundled 时与 version 相同；选「系统 dsh」时它只表示内置那份选的是谁。
   */
  active_dsh_version?: string | null;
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
  /** 内置已安装的最高版本（更新比较口径），不是当前生效版本 */
  current_version?: string;
  /** 当前实际生效的 dsh 版本（探测得到），来源见 active_source */
  active_version?: string;
  active_source?: RuntimeSource;
  latest_version?: string;
  status?: string;
}

/** 内置 dsh 的一个已安装版本（runtime/dsh/<version>） */
export interface DshVersionInfo {
  version: string;
  path: string;
  /** 目录 mtime，秒级时间戳 */
  installed_at?: number;
  size_bytes: number;
  /** 是否在客户端兼容区间内 */
  compatible: boolean;
  /** 是否当前被选中 */
  active: boolean;
}

/**
 * 本机「系统 / 自定义」来源里被发现的一份 dsh。
 * 系统的 dsh 没有版本目录可枚举，版本靠 `--version` 探测，可能未知。
 */
export interface SystemDshVersionInfo {
  version?: string;
  /** 可执行文件（Windows 上是 .cmd 垫片）的绝对路径 */
  path: string;
  /** 来源标识：dsh_bin / npm_global / path / custom，前端负责翻译 */
  origin: string;
  active: boolean;
  compatible: boolean;
  /** 是否由用户在设置页手动添加（可移除）；自动探测的行不可移除 */
  custom?: boolean;
}

/** npm 上可安装的 dsh 版本（供「安装到本地目录」下拉使用）。 */
export interface DshVersionOption {
  version: string;
  /** 发布时间 ISO 字符串，可能为空 */
  date?: string;
  /** 预发布版本（alpha/beta/rc 等） */
  prerelease: boolean;
  /** dist-tags.latest 指向的版本 */
  latest: boolean;
  /** 是否在当前客户端兼容区间内；仅提示，不阻止安装 */
  compatible: boolean;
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

/**
 * npm 官方仓库的一条搜索结果（后端 `search_npm_packages` 返回值）。
 *
 * 只保留列表卡片需要的字段：registry 的原始对象带着完整 readme / 依赖树，
 * 直接透给前端既大又没必要。
 */
export interface NpmPackageHit {
  /** 包名，可能是 @scope/name。 */
  name: string;
  /** 该包当前最新版本（安装规格会拼成 name@version）。 */
  version: string;
  description: string;
  /** 发布者用户名（registry publisher.username）。 */
  author: string;
  /** 该版本发布时间（ISO 字符串，可能为空）。 */
  date: string;
  keywords: string[];
  npmUrl: string;
  homepage: string;
  repository: string;
  /** 命中该结果的仓库：npmmirror（优先）/ npmjs（镜像搜不到时的兜底）。 */
  source?: string;
  /** 命中该结果的仓库根地址：安装时用它当首选 registry，保证从同一个源取包。 */
  registryUrl?: string;
}

/**
 * npm 仓库条目（插件中心「npm 搜索」按列表顺序逐个尝试）。
 *
 * 顺序即优先级：默认 `npmmirror` → `npm 官方`，用户可在设置里上下调整。
 */
export interface NpmRegistry {
  /** 稳定标识；内置项为 `npmmirror` / `npmjs`，自定义项由后端生成。 */
  id: string;
  name: string;
  /** registry 根地址，只有 scheme + host（可带端口），不带路径。 */
  url: string;
  enabled: boolean;
  /** 内置项不可删除，只能禁用或调整顺序。 */
  builtin: boolean;
}

/** npm 仓库配置（对应客户端 `npm.json`）。 */
export interface NpmRegistryConfig {
  registries: NpmRegistry[];
}

/** 管控端「共享给我的 + 我自己上传的」本地能力条目。 */
export interface LocalCapabilityItem {
  capUid: string;
  capType: "PLUGIN" | "SKILL";
  capName: string;
  capVersion: string;
  description: string;
  ownerName: string;
  ownerClientId: string;
  sizeBytes: number;
  checksum: string;
  shareScope: "PRIVATE" | "SHARED";
  createTime: string;
  /** 命中方式：OWNER 表示自己上传；其余为共享主体类型（CLIENT / USER / GROUP / ROLE）。 */
  matchedBy?: string;
  downloadPath?: string;
}

/** `install_local_skill` / `install_local_skill_package` 的结果。 */
export interface LocalSkillInstallResult {
  name: string;
  version: string | null;
  root: string;
  /** workspace=装进工作台技能目录，global=装进全局技能目录。 */
  source?: "workspace" | "global" | string;
  path: string;
}
/**
 * 本机安装历史的一条记录（插件中心「安装记录」tab）。
 *
 * 数据来自客户端 `<App 数据目录>/install_history.json`，与是否成功上报管控端无关：
 * 断网 / 未登录时也能看到「自己在这台机器上装过什么、从哪个仓库装、花了多久」。
 */
export interface InstallHistoryEntry {
  /** 事件幂等键，同时用作列表 key。 */
  id: string;
  /** 能力编码（插件包名 / 技能名）。 */
  capCode: string;
  /** 展示名称；与 capCode 相同时列表不重复渲染。 */
  capName?: string | null;
  capKind: "PLUGIN" | "SKILL" | string;
  /** LOCAL 本机安装 / CATALOG 目录安装。 */
  capSource: string;
  /** 1 安装 / 0 卸载。 */
  action: number;
  /** 1 成功 / 0 失败。 */
  status: number;
  version?: string | null;
  /** 交给 pnpm 的原始依赖规格，如 `pkg@1.2.3`。 */
  packageSpec?: string | null;
  /** 实际取包的仓库根地址；走 profile 默认 .npmrc 时为空。 */
  registryUrl?: string | null;
  /** 本机实测安装耗时（毫秒）；卸载记录为空。 */
  durationMs?: number | null;
  /** 事件发生时刻 `yyyy-MM-dd HH:mm:ss`。 */
  occurredAt: string;
  profile: string;
  /** 上报状态：synced 已上报 / pending 待补报 / failed 上报失败。 */
  sync: "synced" | "pending" | "failed" | string;
}

/** 本地安装（插件/技能）的统一结果：失败也返回，便于面板内联提示。 */
export interface LocalInstallOutcome {
  ok: boolean;
  name: string;
  message?: string;
  /** 是否已把安装包上传到管控端（上传按钮关闭 / 未登录时为 false）。 */
  uploaded?: boolean;
  /** 上传失败原因：本地安装成功但共享前置条件没达成的提示。 */
  uploadError?: string;
}