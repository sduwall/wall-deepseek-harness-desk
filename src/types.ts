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
  error?: string;
  last_event_at?: number;
}

export interface RuntimeStatus {
  available?: boolean;
  installing?: boolean;
  version?: string;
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

// C3 能力快照：dsh 本机已安装的技能（<dshHome>/skills，见 dsh-skill-filesystem）。
// version 取自 SKILL.md frontmatter；为 null 表示该技能无版本，快照会跳过它。
export interface InstalledSkill {
  name: string;
  version: string | null;
  path: string;
}

export interface InstalledSkills {
  root: string;
  skills: InstalledSkill[];
}

// C3 市场：`install_plugin` 命令的结果。失败也返回（而非抛错），让面板能内联展示原因。
export interface InstallOutcome {
  ok: boolean;
  // 成功时装上的真实依赖名；失败时为空。
  installed: string | null;
  // 失败原因 / 附加说明；成功时为空。
  message: string | null;
}
