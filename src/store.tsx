import React, {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { invoke, listen, logDebug, webview } from "./lib/tauri";
import { getVersion } from "@tauri-apps/api/app";
import { makeTranslator, resolveLang } from "./lib/i18n";
import { storedLanguagePreference, LANG_PREF_STORAGE_KEY } from "./i18n.js";
import { applyColorScheme, watchColorScheme, rememberColorScheme } from "./lib/theme";
import { DEFAULT_ZOOM, ZOOM_STEP, clampZoom, zoomFromShortcut } from "./zoom.js";
import { notificationPrefsPayload } from "./notification-prefs.js";
import { shouldShowAppUpdateBanner } from "./update-banner.js";
import { configSyncUpload as apiConfigSyncUpload, configSyncDownload as apiConfigSyncDownload, getDeviceId as apiGetDeviceId } from "./lib/configSyncApi";
import { CATALOG_OFFLINE_EVENT, startCatalogSync, type CatalogChangeMessage } from "./lib/catalogSync";
import {
  getNoticeClientId,
  markAllNoticesReadOnServer,
  markNoticeReadOnServer,
} from "./lib/noticeApi";
import { clientAccessQuery, getWorkspaces, type CloudWorkspace } from "./lib/marketApi";
import { isGuestMode, GUEST_BLOCKED_MESSAGE } from "./lib/session";
import {
  capabilityApi,
  normalizeCapVersion,
  type CapType,
  type CapUsageItem,
} from "./lib/capabilityApi";
import type {
  AppUpdateStatus,
  BusyOperation,
  DshUpdateStatus,
  HarnessLog,
  HarnessStatus,
  Lang,
  AppNotification,
  NotificationCategory,
  NotificationPrefs,
  Phase,
  ProgressView,
  ProxyConfig,
  RuntimeStatus,
  RuntimeMode,
  ToastView,
  UpdateKind,
  UpdateSourceView,
  RecipeImportResult,
  RecipeImportProgress,
  PluginInstallStatus,
  ProfilePlugins,
  InstalledSkills,
  InstallOutcome,
  CapabilitySnapshotReport,
  LocalCapabilityItem,
  LocalSkillInstallResult,
  LocalInstallOutcome,
  NpmPackageHit,
  NpmRegistry,
  DshVersionInfo,
  SystemDshVersionInfo,
  DshVersionOption,
  InstallHistoryEntry,
} from "./types";

const ZOOM_STORAGE_KEY = "uiZoom";
const DOCK_ICON_VARIANT_STORAGE_KEY = "dockIconVariant";
const THEME_STORAGE_KEY = "windowTheme";
const ONBOARDING_STORAGE_KEY = "onboardingSeen";
// 欢迎页「以后启动不再自动显示」的选择（与 onboardingSeen 分离：seen 只是「看过」，
// opt-out 才是「明确要求别再弹」）。欢迎页内容随版本与本机状态变化，因此默认每次启动
// 都展示，用户勾选忽略后才彻底静默；仍可从 设置 → 通用 手动打开。
const ONBOARDING_OPT_OUT_KEY = "onboardingOptOut";
const NOTIFICATIONS_STORAGE_KEY = "notificationCenter";
const NOTIFICATIONS_MAX = 200; // 历史通知最多保留条数，避免 localStorage 无限增长

// npm 仓库默认顺序（与后端 `NpmRegistryConfig::default()` 保持一致）：
// 先 npmmirror，搜不到再走 npm 官方。仅用于首帧占位，真实值来自后端 npm.json。
const DEFAULT_NPM_REGISTRIES: NpmRegistry[] = [
  { id: "npmmirror", name: "npmmirror", url: "https://registry.npmmirror.com", enabled: true, builtin: true },
  { id: "npmjs", name: "npm 官方", url: "https://registry.npmjs.org", enabled: true, builtin: true },
];

// A6 跨设备继续：导出/导入时迁移的应用偏好键（均为 localStorage 键名）。
const EXPORT_PREFS_KEYS = [
  "activeProfile",
  "plainProfile",
  THEME_STORAGE_KEY,
  LANG_PREF_STORAGE_KEY,
  "safeMode",
  "runtimeMode",
  "launchAtLogin",
  "restoreLastWindow",
  "showDockIcon",
  DOCK_ICON_VARIANT_STORAGE_KEY,
  "autoCheckForUpdates",
  "autoCheckHarnessUpdates",
  "autoInstallHarnessUpdates",
  "autoCheckInterval",
  "notifyEnabled",
  "notifyTask",
  "notifyInteraction",
  "memorySaver",
  "memorySaverUnfocus",
  "memorySaverRecycle",
  "settingsTab",
  ZOOM_STORAGE_KEY,
];

const UPDATE_INTERVALS: Record<string, number> = {
  hourly: 60 * 60 * 1000,
  daily: 24 * 60 * 60 * 1000,
  weekly: 7 * 24 * 60 * 60 * 1000,
};

// How long the window may stay unfocused before the Harness page is unloaded
// to release memory; the page reloads automatically when you return.
const UNFOCUS_UNLOAD_DELAY = 20 * 1000;

// Idle page recycling ("extreme" memory mode): while the window is visible and
// focused, if the Harness produces no backend events and the shell sees no
// interaction for this long, reload the page so the WebKit renderer flushes the
// memory it accumulated while rendering long sessions.
const PAGE_RECYCLE_IDLE_MS = 10 * 60 * 1000;
const PAGE_RECYCLE_COOLDOWN_MS = 10 * 60 * 1000;
const PAGE_RECYCLE_CHECK_MS = 30 * 1000;

const INTERACTION_EVENTS = ["mousedown", "mousemove", "keydown", "wheel", "touchstart", "pointerdown"];

// 启动期一过性失败（dsh 起来又秒退、上一轮端口还没释放、依赖装到一半等）先小步
// 自动重试，重试期间界面保持「启动中」。只有全部尝试都失败才切到致命错误页，
// 避免刚好撞上一次抖动就把「Wall Harness 无法启动」摊到用户脸上。
const STARTUP_ATTEMPTS = 3;
const STARTUP_RETRY_BASE_MS = 1500;

interface StoreState {
  phase: Phase;
  status: HarnessStatus | null;
  /**
   * 启动期自动重试进度：非空表示上一轮启动尝试失败、正在进行第 attempt 次退避重试。
   * 期间 phase 保持 starting（不切 error），避免把一过性故障渲染成「无法启动」。
   */
  startupRetry: { attempt: number; total: number; error: string } | null;
  runtime: RuntimeStatus | null;
  logs: HarnessLog[];
  busy: boolean;
  busyOperation: BusyOperation;
  frameUrl: string;
  framePid: number | null;
  frameUnloaded: boolean;
  // 运行时切换（停止旧进程+冷启动新进程）进行中。期间主动卸载 iframe，
  // 避免旧 dsh 页面在服务重启的几十秒里疯狂重连占满渲染进程、导致窗口未响应。
  runtimeSwitching: boolean;
  appUpdate: AppUpdateStatus | null;
  dshUpdate: DshUpdateStatus | null;
  updateSource: UpdateSourceView | null;
  updateKind: UpdateKind;
  updateProgress: ProgressView | null;
  appUpdateChecking: boolean;
  dshUpdateChecking: boolean;
  autoCheckApp: boolean;
  autoCheckDsh: boolean;
  autoInstallDsh: boolean;
  autoCheckInterval: string;
  settingsTab: string;
  zoom: number;
  memorySaver: boolean;
  memorySaverUnfocus: boolean;
  memorySaverRecycle: boolean;
  notifyEnabled: boolean;
  notifyTask: boolean;
  notifyInteraction: boolean;
  windowHidden: boolean;
  windowFocused: boolean;
  lang: Lang;
  langPref: string;
  showDockIcon: boolean;
  dockIconVariant: "blue" | "black";
  launchAtLogin: boolean;
  restoreLastWindow: boolean;
  logsOpen: boolean;
  settingsOpen: boolean;
  /** 意见反馈面板（提交表单 + 我的反馈 + 聊天记录） */
  feedbackOpen: boolean;
  /** 我的版本修正工单面板（本机上报过的工单汇总，分页 + 撤单） */
  compatFixOpen: boolean;
  recipesOpen: boolean;
  pluginCenterOpen: boolean;
  pluginCenterTab: "installed" | "market" | "local" | "npm" | "history";
  capabilityOpen: boolean;
  safeMode: boolean;
  /** 运行 dsh 时用哪一份：auto（内置优先）/ bundled（只用内置）/ system（只用系统环境）。 */
  runtimeMode: RuntimeMode;
  /** 切换到系统 dsh 时明确损坏是否自动回退一次；权威值在后端偏好，默认 true。 */
  autoFallbackOnBroken: boolean;
  /** 切换到系统 dsh 时静默超时是否自动回退一次；权威值在后端偏好，默认 true。 */
  autoFallbackOnHang: boolean;
  /** 普通启动/重启遇静默超时是否按既有策略重试（默认 3 次）；关闭则首次超时直接失败。 */
  retryOnStartupHang: boolean;
  /** 已安装的内置 dsh 版本列表（多版本并存，顺序为从新到旧）。 */
  dshVersions: DshVersionInfo[];
  /** 本机可用的系统 / 自定义 dsh 列表（DSH_BIN、PATH、npm 全局）。 */
  systemDshVersions: SystemDshVersionInfo[];
  /** 客户端出网代理配置（null 表示还没从后端读回来）。 */
  proxyConfig: ProxyConfig | null;
  /** npm 仓库列表（顺序即优先级；插件中心 npm 搜索按此顺序找包）。 */
  npmRegistries: NpmRegistry[];
  onboardingOpen: boolean;
  recipeProgress: Record<string, PluginInstallStatus[]>;
  profiles: string[];
  activeProfile: string;
  /**
   * 普通 Profile 模式使用的 profile（未启用工作台时生效）。
   *
   * 工作台启用会连带把 profile 临时切到工作台的归属 profile（如 wall），那只是
   * 「当前生效的 profile」，不该覆盖用户对普通模式的偏好；禁用工作台时要恢复的
   * 就是这个值。单独持久化在 localStorage 的 plainProfile 键——旧版把工作台归属
   * profile 写进了 activeProfile，若继续沿用会把被污染的值当成用户的选择。
   */
  plainProfile: string;
  /**
   * 当前启用的工作台码；空串表示处于「普通 Profile 模式」。
   *
   * 与后端 `active_workspace` 保持同步：设置页「工作台」面板与主界面顶部切换胶囊
   * 是同一份状态的两种呈现，必须共用单一数据源，否则两处会显示不一致
   * （例如面板已切到某工作台，胶囊仍显示「普通 Profile」）。
   */
  activeWorkspace: string;
  /**
   * 工作台目录（云端上架列表）。
   *
   * 设置页面板与顶部胶囊共用同一份列表：胶囊收起时也要显示当前工作台名称，
   * 若各自拉取会出现「面板有数据、胶囊查不到名称而回退成普通 Profile」的不一致。
   */
  workspaces: CloudWorkspace[];
  workspacesLoading: boolean;
  workspacesError: boolean;
  /**
   * 当前工作台在隔离层里禁用的插件 id 集合。
   *
   * 工作台启用时会物化 patch，把不属于该工作台的插件置为 disabled —— 这些插件
   * 在该工作台里并未生效，能力快照不能把它们算成「在用」。普通 Profile 模式下
   * 该集合为空（隔离层不存在，所有插件都生效）。
   */
  workspaceDisabledPluginIds: string[];
  toast: ToastView | null;
  /** 通知中心：历史通知（新→旧）与面板开关。 */
  notifications: AppNotification[];
  notificationCenterOpen: boolean;
}

function boolPref(key: string, fallback: boolean): boolean {
  const value = localStorage.getItem(key);
  if (value === null) return fallback;
  return value !== "false";
}

/// 运行时来源收敛：以后端 / localStorage / 旧备份里读到的任意值，非法一律当 auto。
/// 旧版本只有 preferBundled 布尔，调用方负责先把它翻译成 "bundled"。
function normalizeRuntimeMode(value: unknown): RuntimeMode {
  return value === "bundled" || value === "system" ? value : "auto";
}

function storedZoom(): number {
  const value = Number.parseFloat(localStorage.getItem(ZOOM_STORAGE_KEY) || "");
  return Number.isFinite(value) ? clampZoom(value) : DEFAULT_ZOOM;
}

/** 从 localStorage 恢复历史通知；校验结构，坏数据直接丢弃不影响启动。 */
function storedNotifications(): AppNotification[] {
  try {
    const raw = localStorage.getItem(NOTIFICATIONS_STORAGE_KEY);
    if (!raw) return [];
    const parsed: unknown = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    return parsed
      .filter(
        (item): item is AppNotification =>
          !!item &&
          typeof item === "object" &&
          typeof (item as AppNotification).id === "string" &&
          typeof (item as AppNotification).body === "string" &&
          typeof (item as AppNotification).timestamp === "number",
      )
      .slice(0, NOTIFICATIONS_MAX);
  } catch {
    return [];
  }
}

function createInitialState(): StoreState {
  return {
    phase: "idle",
    status: null,
    startupRetry: null,
    runtime: null,
    logs: [],
    busy: false,
    busyOperation: null,
    frameUrl: "",
    framePid: null,
    frameUnloaded: false,
    runtimeSwitching: false,
    appUpdate: null,
    dshUpdate: null,
    updateSource: null,
    updateKind: null,
    updateProgress: null,
    appUpdateChecking: false,
    dshUpdateChecking: false,
    autoCheckApp: boolPref("autoCheckForUpdates", true),
    autoCheckDsh: boolPref("autoCheckHarnessUpdates", true),
    autoInstallDsh: boolPref("autoInstallHarnessUpdates", true),
    autoCheckInterval: localStorage.getItem("autoCheckInterval") || "hourly",
    settingsTab: localStorage.getItem("settingsTab") || "general",
    zoom: storedZoom(),
    memorySaver: boolPref("memorySaver", true),
    memorySaverUnfocus: boolPref("memorySaverUnfocus", true),
    memorySaverRecycle: boolPref("memorySaverRecycle", true),
    notifyEnabled: boolPref("notifyEnabled", true),
    notifyTask: boolPref("notifyTask", true),
    notifyInteraction: boolPref("notifyInteraction", true),
    windowHidden: false,
    windowFocused: true,
    lang: resolveLang(storedLanguagePreference()),
    langPref: storedLanguagePreference(),
    showDockIcon: boolPref("showDockIcon", true),
    dockIconVariant: localStorage.getItem(DOCK_ICON_VARIANT_STORAGE_KEY) === "black" ? "black" : "blue",
    launchAtLogin: boolPref("launchAtLogin", false),
    restoreLastWindow: boolPref("restoreLastWindow", true),
    logsOpen: false,
    settingsOpen: false,
    feedbackOpen: false,
    compatFixOpen: false,
    recipesOpen: false,
    pluginCenterOpen: false,
    pluginCenterTab: "installed",
    capabilityOpen: false,
    safeMode: boolPref("safeMode", false),
    // 初值以后端 runtime-preference.json 为准（initialize 时会拉取并对齐），
    // 这里先用 localStorage 兜底，避免首帧闪烁。
    runtimeMode: normalizeRuntimeMode(localStorage.getItem("runtimeMode")),
    // 权威值以后端 runtime-preference.json 为准（initialize 时拉取），首帧先按默认开启。
    autoFallbackOnBroken: true,
    autoFallbackOnHang: true,
    retryOnStartupHang: true,
    // 已装的内置 dsh 版本列表由后端扫描 runtime/dsh/ 得到，首帧为空，进设置页时拉取。
    dshVersions: [],
    // 系统 dsh 列表要探测版本号（每份一次子进程），首帧为空，进设置页时拉取。
    systemDshVersions: [],
    // 代理配置以后端 proxy.json 为准（initialize 时拉取），默认跟随系统。
    proxyConfig: { mode: "system", url: "" },
    // npm 仓库顺序以后端 npm.json 为准（initialize 时拉取），首帧先用默认口径兜底。
    npmRegistries: DEFAULT_NPM_REGISTRIES,
    // 欢迎页随版本与本机状态变化，默认每次启动都展示；只有用户勾选「以后不再显示」
    // 才彻底静默（设置页随时可手动打开）。
    onboardingOpen: localStorage.getItem(ONBOARDING_OPT_OUT_KEY) !== "true",
    recipeProgress: {},
    profiles: ["web"],
    // 普通模式的 profile 单独存：旧版把工作台归属 profile 写进了 activeProfile，
    // 沿用它会把被污染的值当成用户选择（表现为「已退回 web，界面却还显示 wall」）。
    activeProfile: localStorage.getItem("plainProfile") || "web",
    plainProfile: localStorage.getItem("plainProfile") || "web",
    // 工作台状态只存在于后端进程内存（重启客户端即回到普通模式），因此不落
    // localStorage；首帧先用空串，由 refreshActiveWorkspace 从后端拉取对齐。
    activeWorkspace: "",
    workspaces: [],
    workspacesLoading: false,
    workspacesError: false,
    workspaceDisabledPluginIds: [],
    toast: null,
    notifications: storedNotifications(),
    notificationCenterOpen: false,
  };
}

interface StoreContextValue {
  state: StoreState;
  t: (key: string, vars?: Record<string, string | number>) => string;
  call: (command: string, args?: Record<string, unknown>) => Promise<unknown>;
  // actions
  startHarness: () => Promise<void>;
  restartHarness: () => Promise<boolean>;
  stopHarness: () => Promise<void>;
  installRuntime: () => Promise<void>;
  checkAppUpdate: (interactive?: boolean) => Promise<AppUpdateStatus | null>;
  installAppUpdate: () => Promise<void>;
  setUpdateSourceProvider: (provider: "gitee" | "github") => Promise<void>;
  setUpdateSourceMirror: (mirror: string) => Promise<void>;
  checkDshUpdate: (automaticallyInstall?: boolean, interactive?: boolean) => Promise<DshUpdateStatus | null>;
  installDshUpdate: (automatically?: boolean) => Promise<void>;
  refreshStatus: () => Promise<void>;
  refreshRuntime: () => Promise<void>;
  loadLogs: () => Promise<void>;
  setLanguage: (pref: string) => Promise<void>;
  toggleDockIcon: (visible: boolean) => Promise<void>;
  toggleDockIconVariant: (variant: "blue" | "black") => Promise<void>;
  toggleLaunchAtLogin: (enabled: boolean) => Promise<void>;
  toggleRestoreLastWindow: (enabled: boolean) => void;
  syncNotificationPrefs: () => Promise<void>;
  notifyUser: (title: string, body: string) => Promise<void>;
  /** 通知中心：记录一条通知（Toast/系统通知统一入口自动调用）。 */
  pushNotification: (input: {
    title: string;
    body: string;
    category?: NotificationCategory;
    detail?: Record<string, string>;
    /** 服务端通知 id：带上后可把已读状态回写到通知中心 */
    noticeId?: number;
  }) => void;
  markNotificationRead: (id: string) => void;
  markAllNotificationsRead: () => void;
  clearNotifications: () => void;
  openNotificationCenter: () => void;
  closeNotificationCenter: () => void;
  openRuntimeDirectory: () => Promise<void>;
  openLogsDirectory: () => Promise<void>;
  selectSettingsTab: (tab: string) => void;
  openLogs: () => void;
  openRecipes: () => void;
  openCapabilityAnalytics: () => void;
  /** 打开插件中心并定位到「市场」tab（兼容旧 open-market 入口）。 */
  openMarket: () => void;
  /** 切换插件中心的 tab，五个 tab 共享同一份已装插件列表。 */
  selectPluginCenterTab: (tab: "installed" | "market" | "local" | "npm" | "history") => void;
  /** 本机安装历史（本地文件，不依赖管控端；最新在前）。 */
  listInstallHistory: (limit?: number) => Promise<InstallHistoryEntry[]>;
  /** 清空本机安装历史，返回删除条数（不动管控端已落库记录）。 */
  clearInstallHistory: () => Promise<number>;
  /** 搜索 npm 官方仓库（不依赖管控端，管控端连不上也能用）。 */
  searchNpmPackages: (query: string, limit?: number) => Promise<NpmPackageHit[]>;
  /** 下载 npm 包的 tarball 到本机缓存，返回本地绝对路径（供按本地插件上报）。 */
  downloadNpmPackage: (name: string, version: string) => Promise<string>;
  /** 安装 npm 包到当前 profile，并按「本地插件」上报管控端（离线则排队补报）。 */
  installNpmPlugin: (hit: NpmPackageHit) => Promise<LocalInstallOutcome>;
  installPlugin: (
    profile: string,
    spec: string,
    capCode: string,
    options?: {
      capKind?: string;
      capSource?: string;
      /** 首选 npm 仓库根地址：只有「npm 搜索来源」的安装才带，其它安装不传。 */
      registryUrl?: string | null;
    }
  ) => Promise<InstallOutcome>;
  /** 从云端分发中枢下载插件 .tgz 到本机缓存目录，返回本地绝对路径（供 file: 安装）。 */
  downloadPlugin: (capCode: string, version: string, capType?: string) => Promise<string>;
  /** 把本机安装包登记到管控端（本地安装默认上传，开关可关）。 */
  uploadLocalCapability: (
    capType: "PLUGIN" | "SKILL",
    name: string,
    version: string,
    description: string,
    filePath: string
  ) => Promise<unknown>;
  /** 下载「共享给我的」本地能力包，返回本地缓存路径。 */
  downloadLocalCapability: (capUid: string, name: string) => Promise<string>;
  /** 拉取「我的 + 共享给我」的本地能力清单（按当前 profile / 工作台判定）。 */
  listLocalCapabilities: () => Promise<LocalCapabilityItem[]>;
  /** 从共享技能包（.tar.gz）安装技能。 */
  installLocalSkillPackage: (
    packagePath: string,
    options?: { workspaceCode?: string | null }
  ) => Promise<LocalSkillInstallResult>;
  /** 本地装插件（.tgz）：先查同名再装，装完按开关上传。 */
  installLocalPluginFromFile: (fileName: string, dataBase64: string) => Promise<LocalInstallOutcome>;
  /** 本地装技能（选中目录的整棵文件树）：拷贝进技能根，装完按开关上传。 */
  installLocalSkillFromFiles: (
    files: Array<{ path: string; dataBase64: string }>
  ) => Promise<LocalInstallOutcome>;
  /** 下载并安装共享给我的本地能力。 */
  installSharedLocalCapability: (item: LocalCapabilityItem) => Promise<LocalInstallOutcome>;
  /** 卸载技能根下的本地技能。 */
  removeLocalSkill: (name: string) => Promise<void>;
  importRecipe: (name: string, bundles: string[], targetCode?: string) => Promise<RecipeImportResult>;
  closePanels: () => void;
  /** 打开意见反馈面板（与设置/日志等面板互斥） */
  openFeedback: () => void;
  /** 打开「我的版本修正工单」面板（本机上报过的工单汇总，分页 + 撤单） */
  openCompatFixes: () => void;
  clearLogs: () => Promise<void>;
  closeOnboarding: () => void;
  replayOnboarding: () => void;
  setMemorySaver: (enabled: boolean) => void;
  setMemorySaverUnfocus: (enabled: boolean) => void;
  setMemorySaverRecycle: (enabled: boolean) => void;
  setNotifyEnabled: (enabled: boolean) => void;
  setNotifyTask: (enabled: boolean) => void;
  setNotifyInteraction: (enabled: boolean) => void;
  setAutoCheckApp: (enabled: boolean) => void;
  setAutoCheckDsh: (enabled: boolean) => void;
  setAutoInstallDsh: (enabled: boolean) => void;
  setAutoCheckInterval: (value: string) => void;
  setSafeMode: (enabled: boolean) => void;
  /** 切换「优先使用内置运行时」：持久化到后端并立即刷新运行时状态。 */
  setRuntimeMode: (mode: RuntimeMode) => Promise<void>;
  /** 开关：系统 dsh 启动失败时是否自动回退到可用运行时并重试一次。 */
  setAutoFallbackOnBroken: (enabled: boolean) => Promise<void>;
  setAutoFallbackOnHang: (enabled: boolean) => Promise<void>;
  setRetryOnStartupHang: (enabled: boolean) => Promise<void>;
  /** 重新扫描 runtime/dsh/ 目录，刷新版本列表。 */
  refreshDshVersions: () => Promise<void>;
  /** 切换内置 dsh 使用的版本；null 表示跟随最高版本。 */
  setActiveDshVersion: (version: string | null) => Promise<void>;
  /** 删除某个已安装的内置 dsh 版本（当前使用的版本不可删）。 */
  removeDshVersion: (version: string) => Promise<void>;
  /** 安装并切到指定版本的内置 dsh；allowIncompatible=true 时仅警告、不拦截。 */
  installDshVersion: (version: string, allowIncompatible?: boolean) => Promise<void>;
  /** 重新探测本机可用的系统 dsh（DSH_BIN / PATH / npm 全局）。 */
  refreshSystemDshVersions: () => Promise<void>;
  /** 手动添加一个系统 dsh 可执行文件路径（只存应用偏好，不改系统环境变量）。 */
  addSystemDshPath: (path: string) => Promise<string[]>;
  /** 移除一个手动添加的系统 dsh 路径；若它正在使用则回退自动探测并重启。 */
  removeSystemDshPath: (path: string) => Promise<void>;
  /** 从 npm/npmmirror 拉取可安装的 dsh 版本（含发布时间/预发布/latest 标记）。 */
  fetchDshVersionOptions: () => Promise<DshVersionOption[]>;
  /** 把指定版本 npm 安装到用户自选目录，装完自动登记为系统 dsh；不自动切换。 */
  installSystemDshToDir: (version: string, targetDir: string, registryUrl?: string) => Promise<string>;
  /** 请求取消当前 npm 安装（内置/自定义目录共用）。 */
  cancelInstallSystemDsh: () => Promise<void>;
  /**
   * 一次选定「实际跑哪一份 dsh」：`auto` / `bundled:<version>` / `system:<path>`。
   * 来源与具体那一份一起写，设置页只需要这一张列表。
   */
  selectDshRuntime: (selection: string) => Promise<void>;
  /** 保存客户端出网代理配置：立即写入后端并生效，返回是否成功。 */
  saveProxyConfig: (config: ProxyConfig) => Promise<boolean>;
  /** 保存 npm 仓库列表（顺序即优先级）。 */
  saveNpmRegistries: (registries: NpmRegistry[]) => Promise<boolean>;
  /** 恢复默认 npm 仓库顺序（npmmirror → npm 官方）。 */
  resetNpmRegistries: () => Promise<boolean>;
  /** 从后端重新读取代理配置（设置页打开时对齐）。 */
  refreshProxyConfig: () => Promise<void>;
  profiles: string[];
  /** 当前生效的 profile：工作台启用时为工作台的归属 profile。 */
  activeProfile: string;
  /** 普通 Profile 模式使用的 profile（禁用工作台后恢复到它）。 */
  plainProfile: string;
  /** 用户在设置页显式选择 profile：同时更新当前生效 profile 与普通模式偏好。 */
  setActiveProfile: (name: string) => Promise<void>;
  /**
   * 工作台切换时同步「当前生效 profile」，只改显示态与后端生效态，
   * 不改动普通模式偏好（否则禁用工作台后无处可退）。
   */
  applyWorkspaceProfile: (name: string) => void;
  /**
   * 当前启用的工作台码（空串 = 普通 Profile 模式）。
   * 设置页面板与顶部胶囊共用，避免两处显示不一致。
   */
  activeWorkspace: string;
  /** 从后端拉取当前工作台码，对齐前端状态。 */
  refreshActiveWorkspace: () => Promise<void>;
  /** 切换工作台成功后回写当前工作台码（空串 = 回到普通 Profile 模式）。 */
  setActiveWorkspace: (code: string) => void;
  /** 工作台目录：面板与胶囊共用同一份列表。 */
  workspaces: CloudWorkspace[];
  workspacesLoading: boolean;
  workspacesError: boolean;
  refreshWorkspaces: () => Promise<void>;
  /** 记录当前工作台隔离层禁用的插件（切换工作台时回写，退出时清空）。 */
  setWorkspaceDisabledPluginIds: (ids: string[]) => void;
  /**
   * 上报当前生效上下文的能力快照。
   *
   * 「当前生效上下文」= 普通 Profile 模式下的 profile，或工作台模式下的
   * `profile@工作台码`。工作台模式下技能取工作台自己的技能目录、插件要排除
   * 隔离层禁用的那些 —— 否则快照会把没生效的能力算成「在用」。
   *
   * 面板手动上报与切换后的自动上报共用这一份逻辑，避免两处口径漂移。
   *
   * `override` 供刚完成切换的调用方显式指定上下文：同一 tick 内 React 还没
   * 重渲染，stateRef 里仍是切换前的值。
   */
  reportCapabilitySnapshot: (override?: {
    profile?: string;
    workspaceCode?: string | null;
    disabledPluginIds?: string[];
  }) => Promise<CapabilitySnapshotReport>;
  refreshProfiles: () => Promise<void>;
  applyZoom: (zoom: number, opts?: { persist?: boolean; announce?: boolean }) => Promise<number>;
  showUpdatesPanel: () => void;
  unloadHarnessFrame: () => void;
  restoreHarnessFrame: () => void;
  bindFrameZoomShortcuts: (frameWindow: Window | null) => void;
  exportConfig: () => Promise<void>;
  listBackups: () => Promise<string[]>;
  importConfig: (fileName: string) => Promise<number>;
  backupDirPath: () => Promise<string>;
  configSyncUpload: () => Promise<string>;
  configSyncDownload: () => Promise<number>;
  fetchDeviceId: () => Promise<string>;
  /** 打开插件中心并定位到「已安装」tab（兼容旧 open-plugins 入口）。 */
  openPlugins: () => void;
  listProfilePlugins: (name: string) => Promise<ProfilePlugins>;
  /** C3 能力快照：列出本机 dsh 已安装技能（<dshHome>/skills，无该目录时返回空数组）。 */
  listInstalledSkills: (workspaceCode?: string | null) => Promise<InstalledSkills>;
  uninstallPlugin: (name: string, plugin: string) => Promise<void>;
  deleteProfile: (name: string) => Promise<void>;
}

const StoreContext = createContext<StoreContextValue | null>(null);

export function useHarness(): StoreContextValue {
  const ctx = useContext(StoreContext);
  if (!ctx) throw new Error("useHarness must be used within HarnessProvider");
  return ctx;
}

export function HarnessProvider({ children }: { children: ReactNode }) {
  const [state, setState] = useState<StoreState>(createInitialState);
  const stateRef = useRef(state);
  stateRef.current = state;

  const timers = useRef({
    statusInterval: null as number | null,
    recycleTimer: null as number | null,
    unfocusTimer: null as number | null,
    toastTimer: null as number | null,
    updateProgressTimer: null as number | null,
    automaticUpdateTimer: null as number | null,
    logFlushTimer: null as number | null,
    catalogSyncStop: null as (() => void) | null,
    lastInteractionAt: Date.now(),
    lastRecycleAt: 0,
  });

  // 全屏独占面板：同一时刻只允许一个处于打开状态。通知中心是右上角浮层，
  // 不参与互斥（它由 NotificationCenter 自行管理）。
  const EXCLUSIVE_PANEL_KEYS = [
    "logsOpen",
    "settingsOpen",
    "recipesOpen",
    "pluginCenterOpen",
    "capabilityOpen",
    "onboardingOpen",
    "feedbackOpen",
    "compatFixOpen",
  ] as const;

  // 稳定引用：patch 只依赖 setState（本身稳定）与模块级常量。若不 memo，
  // 每次 provider 重渲染都会生成新的 patch，进而让依赖它的 refresh 函数、
  // 设置页挂载 effect 反复重跑（打开设置即触发 IPC 风暴、CPU 打满）。
  const patch = useCallback((partial: Partial<StoreState>) =>
    setState((prev) => {
      // 本次更新若打开了任一全屏面板，就把其余“未显式指定”的独占面板关闭。
      // 否则两个全屏视图会同时挂载、后渲染的盖住先打开的（例如插件中心开着时
      // 再从托盘点“设置”，设置被插件中心遮住，表现为点了没切换）。显式传入
      // false 的面板保持 false；只切换同一面板内部 tab（如 pluginCenterTab）
      // 时其 Open 仍为 true，不会误关自己。
      const opensExclusive = EXCLUSIVE_PANEL_KEYS.some(
        (key) => partial[key] === true,
      );
      if (!opensExclusive) {
        return { ...prev, ...partial };
      }
      const next: Partial<StoreState> = { ...partial };
      for (const key of EXCLUSIVE_PANEL_KEYS) {
        if (partial[key] === undefined) {
          next[key] = false;
        }
      }
      // 全屏面板打开时右上角常驻栏（含通知铃铛）会被隐藏，顺手收起可能正展开
      // 的通知下拉，避免关闭面板后下拉残留。显式传入的 notificationCenterOpen
      // 不覆盖（当前无此调用，仅作防御）。
      if (partial.notificationCenterOpen === undefined) {
        next.notificationCenterOpen = false;
      }
      return { ...prev, ...next };
    }), []);

  // `t` 必须是稳定引用：设置页等组件以 [call, t] 作为加载 effect 的依赖。
  // makeTranslator 每次调用都返回新闭包；若直接作为 t 暴露，状态轮询（每 2.5s
  // 一次 patch({status})）会让 Provider 重渲染 → t 引用变化 → 加载 effect 重跑 →
  // 用后端旧配置覆盖用户正在编辑的开关/输入框（表现为按钮点不动、输入被清空）。
  // 与 `call` 采用同样的 ref 模式：函数身份不变，内部经 ref 读取最新语言。
  const currentTranslator = makeTranslator(state.lang);
  const translatorRef = useRef(currentTranslator);
  translatorRef.current = currentTranslator;
  const t = useCallback(
    (key: string, vars?: Record<string, string | number>): string =>
      translatorRef.current(key, vars),
    [],
  );

  function errorMessage(error: unknown): string {
    if (typeof error === "string") return error;
    if (error && typeof error === "object" && "message" in error) {
      return String((error as { message: unknown }).message);
    }
    try {
      return JSON.stringify(error);
    } catch {
      return t("common.unknown");
    }
  }

  // `call` 必须是稳定引用：多处 useEffect 以 [call] 作为依赖（如启动登录门
  // 判定、设置页拉取云端版本）。若每次渲染都重建函数，这些副作用会随状态轮询
  // （每 2.5s 一次）反复重跑，导致登录门在「检查中 / 已登录」之间来回闪烁。
  // translatorRef 已在上方建立（与 t 共用），call 身份在整个生命周期内不变。
  const call = useCallback(
    async (command: string, args?: Record<string, unknown>): Promise<unknown> => {
      if (!invoke) throw new Error(translatorRef.current("error.notTauri"));
      return invoke(command, args);
    },
    [],
  );

  // 通知历史用独立 ref 同步更新：patch 是异步 setState，同一 tick 内连续
  // push（如 notifyUser + setToast 成对出现）必须读到最新值才能正确去重。
  const notificationsRef = useRef(state.notifications);
  notificationsRef.current = state.notifications;

  function updateNotifications(next: AppNotification[]): void {
    const trimmed = next.slice(0, NOTIFICATIONS_MAX);
    notificationsRef.current = trimmed;
    patch({ notifications: trimmed });
    try {
      localStorage.setItem(NOTIFICATIONS_STORAGE_KEY, JSON.stringify(trimmed));
    } catch {
      /* localStorage 不可用时仅在内存保留，不影响本次会话 */
    }
  }

  /**
   * 记录一条通知到历史。带去重：3 秒内正文相同视为同一事件，
   * 避免 notifyUser + setToast 成对调用产生重复条目。
   */
  function pushNotification(input: {
    title: string;
    body: string;
    category?: NotificationCategory;
    detail?: Record<string, string>;
    noticeId?: number;
  }): void {
    const { title, body } = input;
    if (!body) return;
    const now = Date.now();
    const current = notificationsRef.current;
    // 服务端同一条通知可能因轮询重叠被拉两次，按 noticeId 去重；
    // 本地事件通知没有 noticeId，退回原来的「3 秒内同正文」去重。
    if (input.noticeId !== undefined && current.some((n) => n.noticeId === input.noticeId)) return;
    const latest = current[0];
    if (latest && latest.body === body && now - latest.timestamp < 3000) return;
    const item: AppNotification = {
      id: `${now}-${Math.random().toString(36).slice(2, 8)}`,
      title,
      body,
      category: input.category ?? "info",
      timestamp: now,
      read: false,
      ...(input.detail ? { detail: input.detail } : {}),
      ...(input.noticeId !== undefined ? { noticeId: input.noticeId } : {}),
    };
    updateNotifications([item, ...current]);
  }

  function markNotificationRead(id: string): void {
    const target = notificationsRef.current.find((n) => n.id === id);
    updateNotifications(
      notificationsRef.current.map((n) => (n.id === id ? { ...n, read: true } : n)),
    );
    // 服务端已读按 reader（本机 clientId）独立记录，失败不影响本地已读态。
    if (target?.noticeId !== undefined) {
      const noticeId = target.noticeId as number;
      void getNoticeClientId()
        .then((clientId) => {
          logDebug(`[notice] 回写已读 id=${noticeId} clientId=${clientId || "(空，由 Rust 兜底)"}`);
          return markNoticeReadOnServer(noticeId, clientId);
        })
        .catch((error) => {
          // 离线时留待下次打开通知中心再标；把原因写进日志，便于排查「管控端已读一直是 0」。
          logDebug(`[notice] 回写已读失败 id=${noticeId}：${String(error)}`);
        });
    }
  }

  function markAllNotificationsRead(): void {
    updateNotifications(notificationsRef.current.map((n) => (n.read ? n : { ...n, read: true })));
    if (notificationsRef.current.some((n) => n.noticeId !== undefined)) {
      void getNoticeClientId()
        .then((clientId) => markAllNoticesReadOnServer(clientId))
        .catch(() => {
          /* 未登录/离线：只保留本地已读 */
        });
    }
  }

  function clearNotifications(): void {
    updateNotifications([]);
  }

  function openNotificationCenter(): void {
    patch({
      notificationCenterOpen: true,
      logsOpen: false,
      settingsOpen: false,
      compatFixOpen: false,
      recipesOpen: false,
      pluginCenterOpen: false,
      capabilityOpen: false,
    });
  }

  function closeNotificationCenter(): void {
    patch({ notificationCenterOpen: false });
  }

  function setToast(message: string, isError = false): void {
    if (!message) return;
    pushNotification({
      title: t(isError ? "notification.titleError" : "notification.titleInfo"),
      body: message,
      category: isError ? "error" : "info",
    });
    patch({ toast: { message, error: isError } });
    if (timers.current.toastTimer) window.clearTimeout(timers.current.toastTimer);
    timers.current.toastTimer = window.setTimeout(() => {
      patch({ toast: null });
    }, 3800);
  }

  async function applyZoom(
    zoom: number,
    opts: { persist?: boolean; announce?: boolean } = {},
  ): Promise<number> {
    const { persist = true, announce = false } = opts;
    const nextZoom = clampZoom(zoom);
    patch({ zoom: nextZoom });
    if (persist) localStorage.setItem(ZOOM_STORAGE_KEY, String(nextZoom));

    let appliedByWebview = false;
    if (webview?.setZoom) {
      try {
        await webview.setZoom(nextZoom);
        appliedByWebview = true;
      } catch (error) {
        console.warn("无法设置原生 WebView 缩放，改用页面缩放", error);
      }
    }
    if (!appliedByWebview) {
      document.documentElement.style.zoom = String(nextZoom);
    }

    if (announce) setToast(t("toast.zoom", { percent: `${Math.round(nextZoom * 100)}%` }));
    return nextZoom;
  }

  function handleZoomShortcut(event: KeyboardEvent): void {
    const nextZoom = zoomFromShortcut(event, stateRef.current.zoom);
    if (nextZoom === null) return;
    event.preventDefault();
    event.stopPropagation();
    void applyZoom(nextZoom, { announce: true }).catch((error) => {
      setToast(errorMessage(error), true);
    });
  }

  function setUpdateProgress(p: {
    title?: string;
    message?: string;
    fraction?: number;
    done?: boolean;
    error?: string | null;
  }): void {
    if (timers.current.updateProgressTimer) {
      window.clearTimeout(timers.current.updateProgressTimer);
      timers.current.updateProgressTimer = null;
    }
    const current = stateRef.current.updateProgress;
    const baseFraction = current?.fraction ?? 0;
    const value = typeof p.fraction === "number"
      ? Math.min(1, Math.max(0, p.fraction))
      : baseFraction;
    const error = p.error ?? null;
    patch({
      updateProgress: {
        title: error ? t("update.progress.failedTitle") : p.title ?? t("update.progress.updating"),
        message: error || p.message || t("update.progress.preparing"),
        fraction: value,
        done: p.done ?? false,
        error,
      },
    });
    if (p.done && !error) {
      timers.current.updateProgressTimer = window.setTimeout(() => {
        patch({ updateProgress: null });
        timers.current.updateProgressTimer = null;
      }, 2400);
    }
  }

  function showUpdatesPanel(): void {
    patch({ settingsOpen: true, settingsTab: "updates" });
  }

  function closePanels(): void {
    patch({ logsOpen: false, settingsOpen: false, feedbackOpen: false, compatFixOpen: false, recipesOpen: false, pluginCenterOpen: false, capabilityOpen: false });
  }

  function openFeedback(): void {
    // 反馈走管控端工单（要带身份和附件）：访客下直接提示，不打开空面板。
    if (isGuestMode()) {
      setToast(GUEST_BLOCKED_MESSAGE, false);
      return;
    }
    patch({ feedbackOpen: true, settingsOpen: false, logsOpen: false, compatFixOpen: false, recipesOpen: false, pluginCenterOpen: false, capabilityOpen: false });
  }

  // 我的版本修正工单：独立入口，列出本机上报过的全部工单（分页），可直接撤单。
  function openCompatFixes(): void {
    if (isGuestMode()) {
      setToast(GUEST_BLOCKED_MESSAGE, false);
      return;
    }
    patch({ compatFixOpen: true, settingsOpen: false, logsOpen: false, feedbackOpen: false, recipesOpen: false, pluginCenterOpen: false, capabilityOpen: false, notificationCenterOpen: false });
  }

  function closeOnboarding(): void {
    localStorage.setItem(ONBOARDING_STORAGE_KEY, "true");
    patch({ onboardingOpen: false });
  }

  function replayOnboarding(): void {
    closePanels();
    patch({ onboardingOpen: true });
  }

  function openLogs(): void {
    patch({ logsOpen: true, compatFixOpen: false, settingsTab: stateRef.current.settingsTab });
    void loadLogs();
  }

  function openRecipes(): void {
    patch({ recipesOpen: true, compatFixOpen: false });
  }

  // C3 能力生态分析：打开分析看板面板。访客也允许打开——面板内展示登录引导，
  // 而不是点击后只弹一条易被忽略的 toast（与工作台的访客空状态保持一致）。
  function openCapabilityAnalytics(): void {
    patch({ capabilityOpen: true, compatFixOpen: false });
  }

  // 插件中心：原「插件管理」与「插件市场」融合为一个面板，两个 tab 共享已装列表。
  // 保留 openMarket / openPlugins 两个旧入口，分别定位到对应 tab。
  function openMarket(): void {
    // 市场目录与在线安装都依赖管控端；访客下提示，但「已装 / 本地安装」仍可进。
    if (isGuestMode()) {
      setToast(GUEST_BLOCKED_MESSAGE, false);
      return;
    }
    patch({ pluginCenterOpen: true, pluginCenterTab: "market", compatFixOpen: false });
  }

  function selectPluginCenterTab(tab: "installed" | "market" | "local" | "npm" | "history"): void {
    patch({ pluginCenterOpen: true, pluginCenterTab: tab, compatFixOpen: false });
  }

  // ===== 本机安装历史（插件中心「安装记录」tab）=====
  //
  // 数据是 Rust 侧维护的本地流水（install_history.json），上报成功与否都记，
  // 所以管控端连不上时也能回看「这台机器装过什么、从哪个仓库、花了多久」。

  async function listInstallHistory(limit?: number): Promise<InstallHistoryEntry[]> {
    return (await call("list_install_history", { limit: limit ?? null })) as InstallHistoryEntry[];
  }

  async function clearInstallHistory(): Promise<number> {
    return (await call("clear_install_history", {})) as number;
  }

  // C3 收尾：把市场目录项安装到指定 profile（底层 dsh plugin --profile <name> add <spec>）。
  //
  // `spec` 是真实的 pnpm 依赖规格（npm 包名 / git+URL#path:子目录 / file:本地路径），
  // 不是能力码——能力码在 npm 上并不存在，直接拿去 add 必然 404。`capCode` 仅用于安装事件上报。
  // 返回结构化结果（而非抛错），让面板能内联展示失败原因。
  async function installPlugin(
    profile: string,
    spec: string,
    capCode: string,
    options?: { capKind?: string; capSource?: string; registryUrl?: string | null }
  ): Promise<InstallOutcome> {
    return (await call("install_plugin", {
      name: profile,
      spec,
      capCode,
      // 本地安装（含从管控端共享下载后再装）走 LOCAL_PLUGIN + capSource=LOCAL；
      // 市场安装不传，保持既有 PLUGIN 口径。
      capKind: options?.capKind ?? null,
      capSource: options?.capSource ?? null,
      // 只有 npm 搜索来源的安装才带仓库：传了 Rust 侧按「该仓库 → 其余启用仓库」取包，
      // 不传则完全走 profile 里既有的 .npmrc（本地 .tgz / 市场包 / 共享包不受影响）。
      registryUrl: options?.registryUrl ?? null,
    })) as InstallOutcome;
  }

  // ===== npm 直连（不依赖管控端）=====
  //
  // 管控端没上架、或者管控端连不上时，用户仍然可以从 npm 官方仓库搜索并安装插件。
  // 安装成功后按「本地插件」上报管控端：上报失败不影响使用，Rust 侧会写日志 + 排队补报。

  async function searchNpmPackages(query: string, limit?: number): Promise<NpmPackageHit[]> {
    const text = query.trim();
    if (!text) return [];
    return (await call("search_npm_packages", { query: text, limit: limit ?? null })) as NpmPackageHit[];
  }

  async function downloadNpmPackage(name: string, version: string): Promise<string> {
    return (await call("download_npm_package", { name, version })) as string;
  }

  async function installNpmPlugin(hit: NpmPackageHit): Promise<LocalInstallOutcome> {
    const profile = stateRef.current.activeProfile;
    const name = hit.name;
    try {
      const installed = await listProfilePlugins(profile);
      if (installed.plugins.some((p) => p.name.toLowerCase() === name.toLowerCase())) {
        return { ok: false, name, message: `当前 profile 已装「${name}」，请先卸载后重装` };
      }
    } catch {
      // 已装清单读取失败不阻塞：真正的冲突由 pnpm 报出来
    }
    const spec = hit.version ? `${name}@${hit.version}` : name;
    const outcome = await installPlugin(profile, spec, name, {
      capKind: "LOCAL_PLUGIN",
      capSource: "LOCAL",
      // 搜索结果来自哪个仓库，就从哪个仓库取包（其余启用仓库作为回落）。
      registryUrl: hit.registryUrl ?? null,
    });
    if (!outcome.ok) {
      return { ok: false, name, message: outcome.message ?? "安装失败" };
    }
    // 上报是可选的增强：先把 tarball 落一份到本机缓存，再交给管控端登记。
    // 任何一步失败都只提示「待补报」，绝不动已经装好的插件。
    let uploaded = false;
    let uploadError: string | undefined;
    try {
      const pkg = await downloadNpmPackage(name, hit.version);
      await uploadLocalCapability("PLUGIN", name, hit.version, hit.description, pkg);
      uploaded = true;
    } catch (error) {
      uploadError = errorMessage(error);
    }
    return { ok: true, name, uploaded, uploadError };
  }

  // ===== 本地安装（非管控端目录的插件/技能） =====
  //
  // 这一组不做「必须成功」的强约束：本地安装本身优先，上传到管控端是可选增强。
  // 上传失败只提示，不回滚本地安装。

  async function uploadLocalCapability(
    capType: "PLUGIN" | "SKILL",
    name: string,
    version: string,
    description: string,
    filePath: string
  ): Promise<unknown> {
    return await call("upload_local_capability", { capType, name, version, description, filePath });
  }

  async function downloadLocalCapability(capUid: string, name: string): Promise<string> {
    return (await call("download_local_capability", {
      capUid,
      name,
      clientId: null,
      profile: stateRef.current.activeProfile || null,
      workspace: stateRef.current.activeWorkspace || null,
    })) as string;
  }

  async function listLocalCapabilities(): Promise<LocalCapabilityItem[]> {
    const access = Object.fromEntries(await clientAccessQuery()) as Record<string, string>;
    const query: [string, string][] = [];
    if (access.clientId) query.push(["clientId", access.clientId]);
    if (stateRef.current.activeProfile) query.push(["profile", stateRef.current.activeProfile]);
    if (stateRef.current.activeWorkspace) query.push(["workspace", stateRef.current.activeWorkspace]);
    return (await call("cloud_capability_get", {
      path: "/api/v1/capability/local/available",
      query,
    })) as LocalCapabilityItem[];
  }

  async function installLocalSkillPackage(
    packagePath: string,
    options?: { workspaceCode?: string | null }
  ): Promise<LocalSkillInstallResult> {
    const workspaceCode =
      options?.workspaceCode !== undefined
        ? options.workspaceCode
        : stateRef.current.activeWorkspace || null;
    return (await call("install_local_skill_package", {
      packagePath,
      workspaceCode,
      profile: stateRef.current.activeProfile,
    })) as LocalSkillInstallResult;
  }

  /** 本地安装插件：暂存 .tgz → file: 安装 → 视开关决定是否上传管控端。 */
  async function installLocalPluginFromFile(
    fileName: string,
    dataBase64: string
  ): Promise<LocalInstallOutcome> {
    const name = fileName.replace(/\.(tar\.gz|tgz)$/i, "").trim();
    if (!name) {
      return { ok: false, name: "", message: "无法从文件名识别插件名，请改成 <插件名>.tgz" };
    }
    const profile = stateRef.current.activeProfile;
    try {
      const installed = await listProfilePlugins(profile);
      if (installed.plugins.some((p) => p.name.toLowerCase() === name.toLowerCase())) {
        return {
          ok: false,
          name,
          message: `当前 profile 已装同名插件「${name}」，请先卸载或改用不同名字的包`,
        };
      }
    } catch {
      // 读取已装清单失败不阻塞安装：真正的冲突会由 pnpm 报出来
    }
    const path = (await call("stage_local_file", { fileName, dataBase64 })) as string;
    const outcome = await installPlugin(profile, `file:${path}`, name, {
      capKind: "LOCAL_PLUGIN",
      capSource: "LOCAL",
    });
    if (!outcome.ok) {
      return { ok: false, name, message: outcome.message ?? "安装失败" };
    }
    let uploaded = false;
    let uploadError: string | undefined;
    try {
      await uploadLocalCapability("PLUGIN", name, "", "", path);
      uploaded = true;
    } catch (error) {
      uploadError = errorMessage(error);
    }
    return { ok: true, name, uploaded, uploadError };
  }

  /** 本地安装技能：把选中的目录文件暂存 → 拷进技能根 → 视开关上传 .tar.gz。 */
  async function installLocalSkillFromFiles(
    files: Array<{ path: string; dataBase64: string }>
  ): Promise<LocalInstallOutcome> {
    const profile = stateRef.current.activeProfile;
    const workspaceCode = stateRef.current.activeWorkspace || null;
    const staged = (await call("stage_local_skill", { files })) as {
      dirName: string;
      name: string;
      version: string | null;
      dirPath: string;
      packagePath: string;
    };
    try {
      const existing = await listInstalledSkills(workspaceCode);
      if (existing.skills.some((s) => s.name.toLowerCase() === staged.dirName.toLowerCase())) {
        return {
          ok: false,
          name: staged.name,
          message: `技能根里已存在同名技能「${staged.dirName}」，请先卸载旧技能`,
        };
      }
    } catch {
      // 清单读取失败交给后端冲突检查兜底
    }
    await call("install_local_skill", {
      sourceDir: staged.dirPath,
      workspaceCode,
      profile,
    });
    let uploaded = false;
    let uploadError: string | undefined;
    try {
      await uploadLocalCapability("SKILL", staged.name, staged.version ?? "", "", staged.packagePath);
      uploaded = true;
    } catch (error) {
      uploadError = errorMessage(error);
    }
    return { ok: true, name: staged.name, uploaded, uploadError };
  }

  /** 下载并安装「共享给我的」本地能力（插件走 file: 安装，技能走 tar 解到技能根）。 */
  async function installSharedLocalCapability(item: LocalCapabilityItem): Promise<LocalInstallOutcome> {
    try {
      const pkg = await downloadLocalCapability(item.capUid, item.capName);
      if (item.capType === "SKILL") {
        await installLocalSkillPackage(pkg);
        return { ok: true, name: item.capName };
      }
      const profile = stateRef.current.activeProfile;
      const installed = await listProfilePlugins(profile);
      if (installed.plugins.some((p) => p.name.toLowerCase() === item.capName.toLowerCase())) {
        return {
          ok: false,
          name: item.capName,
          message: `当前 profile 已装同名插件「${item.capName}」，请先卸载`,
        };
      }
      // 共享下载后再装：埋点来源仍是「本地」，与用户口径一致。
      const outcome = await installPlugin(profile, `file:${pkg}`, item.capName, {
        capKind: "LOCAL_PLUGIN",
        capSource: "LOCAL",
      });
      return { ok: outcome.ok, name: item.capName, message: outcome.message ?? undefined };
    } catch (error) {
      return { ok: false, name: item.capName, message: errorMessage(error) };
    }
  }

  /** 卸载本地技能（技能根下的目录）。 */
  async function removeLocalSkill(name: string): Promise<void> {
    await call("uninstall_local_skill", {
      name,
      workspaceCode: stateRef.current.activeWorkspace || null,
      profile: stateRef.current.activeProfile,
    });
  }

  // 自研市场：从管控端分发中枢下载插件包到本机缓存，返回本地绝对路径。
  // 仅当目录项 installMethod === "server" 时调用，随后以 file:<path> 交给 installPlugin。
  async function downloadPlugin(capCode: string, version: string, capType = "PLUGIN"): Promise<string> {
    // V24：下载时上报与目录查询同一份客户端上下文，供服务端二次校验访问条件。
    const access = Object.fromEntries(await clientAccessQuery());
    return (await call("download_plugin", { capCode, version, capType, ...access })) as string;
  }

  // `targetCode`（配方码/工作台码）只用于失败时把「dsh 版本不兼容」上报管控端；
  // 不传则退回 profile 名，保持向后兼容。
  async function importRecipe(name: string, bundles: string[], targetCode?: string): Promise<RecipeImportResult> {
    try {
      const result = (await call("import_recipe", { name, bundles, targetCode })) as RecipeImportResult;
      // 配方导入会新建 profile 目录；刷新列表让新 profile 立即出现在切换器/管理页。
      await refreshProfiles();
      if (result.error) {
        setToast(result.error, true);
      } else if (result.plugins.some((plugin) => !plugin.ok)) {
        setToast(t("toast.recipePartialFail"), true);
      } else {
        setToast(t("toast.recipeImported", { name, count: result.plugins.length }));
        void notifyUser(t("notify.appTitle"), t("toast.recipeImported", { name, count: result.plugins.length }));
      }
      return result;
    } catch (error) {
      const message = errorMessage(error);
      setToast(message, true);
      return { profile: name, created: false, plugins: [], error: message };
    }
  }

  function selectSettingsTab(tab: string): void {
    patch({ settingsTab: tab, settingsOpen: true });
    localStorage.setItem("settingsTab", tab);
  }

  async function refreshRuntime(): Promise<void> {
    try {
      const runtime = (await call("runtime_status")) as RuntimeStatus;
      patch({ runtime });
    } catch (error) {
      patch({ runtime: { available: false, message: errorMessage(error) } });
    }
  }

  async function loadLogs(): Promise<void> {
    cancelLogFlush();
    try {
      const logs = (await call("harness_logs")) as HarnessLog[];
      patch({ logs: Array.isArray(logs) ? logs : [] });
    } catch {
      patch({ logs: [] });
    }
  }

  // dsh 启动/重启时会逐行推送 harness-output（每秒可能数十行）。若每行都
  // setState，Provider 下所有组件（含体积很大的设置面板）都会高频重渲染，切换
  // 运行时期间点击关闭/按钮会被排队，表现为「点不动、像进程假死」。这里先入缓冲，
  // 按 ~120ms 合并成一次状态更新；日志面板最多晚 120ms 显示，用户基本无感知。
  const logBufferRef = useRef<HarnessLog[]>([]);

  function flushLogBuffer(): void {
    timers.current.logFlushTimer = null;
    const batch = logBufferRef.current;
    if (batch.length === 0) return;
    logBufferRef.current = [];
    setState((prev) => {
      const logs = prev.logs.concat(batch);
      if (logs.length > 500) logs.splice(0, logs.length - 500);
      return { ...prev, logs };
    });
  }

  function cancelLogFlush(): void {
    if (timers.current.logFlushTimer !== null) {
      window.clearTimeout(timers.current.logFlushTimer);
      timers.current.logFlushTimer = null;
    }
    logBufferRef.current = [];
  }

  function appendLog(log: HarnessLog): void {
    logBufferRef.current.push(log);
    if (timers.current.logFlushTimer === null) {
      timers.current.logFlushTimer = window.setTimeout(flushLogBuffer, 120);
    }
  }

  async function clearLogs(): Promise<void> {
    try {
      await call("clear_harness_logs");
    } catch (error) {
      setToast(errorMessage(error), true);
      return;
    }
    cancelLogFlush();
    patch({ logs: [] });
  }

  // 把 dsh 的回环地址改写成同源相对路径（去掉 scheme+host，仅留 path+query），
  // 让 iframe 落在应用代理 origin 上：dsh 的 SameSite=Strict 鉴权 cookie 成为
  // 第一方，WebView2 不再把它当第三方拦截 → 不再 401。
  function proxyRelativeUrl(url: string): string {
    try {
      const parsed = new URL(url);
      return parsed.pathname + parsed.search;
    } catch {
      return url;
    }
  }

  // Decide whether the iframe needs (re)navigation based on the latest status.
  function syncFrame(status: HarnessStatus | null): void {
    const s = stateRef.current;
    // ready === false：进程活着但 Web 服务还没起来（冷启动在构建 bundles）。
    // 这时候挂 iframe 只会得到一张「反代 dsh 失败」，所以先不导航，等就绪再挂。
    if (!status?.running || !status.url || status.ready === false) {
      if (s.frameUrl) patch({ frameUrl: "", framePid: null });
      return;
    }
    const frameUrl = proxyRelativeUrl(status.url);
    const nextPid = status.pid ?? null;
    const urlChanged = s.frameUrl !== frameUrl;
    const pidChanged = nextPid != null && nextPid !== s.framePid;
    if (urlChanged || pidChanged) {
      if (s.windowHidden) {
        // Keep the heavy Harness UI unloaded while the window is hidden so the
        // WebView can release its rendering memory; restore on the next show.
        patch({ frameUnloaded: true, framePid: nextPid });
      } else {
        patch({ frameUrl, framePid: nextPid });
      }
    }
  }

  async function refreshStatus(): Promise<void> {
    try {
      const status = (await call("harness_status")) as HarnessStatus;
      const wasRunning = stateRef.current.status?.running === true;
      if (status.running) {
        // While a start/restart command is in flight, don't let this poller
        // jump to "running" and navigate early: for token-protected dsh the
        // snapshot url is token-less until the launch token is parsed, which
        // would make the iframe hit a 401 before self-healing. The awaited
        // start/restart command returns the finalized (token) url and drives
        // the transition; just mirror the raw status meanwhile.
        // 切换运行时（runtimeSwitching）期间后端会先停旧进程再冷启动新进程，
        // 轮询拿到的 running/url 会在 stop 间隙抖动。此时只镜像原始 status，
        // 不切 phase、不 syncFrame/重挂 iframe，避免 iframe 反复重连占满渲染进程、
        // 面板点击卡顿；最终状态由 selectDshRuntime 的 finally refreshStatus 校正。
        if (
          (stateRef.current.busy &&
            stateRef.current.busyOperation === "start") ||
          stateRef.current.runtimeSwitching
        ) {
          patch({ status });
          return;
        }
        patch({ status, phase: status.ready === false ? "starting" : "running" });
        if (!wasRunning) {
          // Switching from not-running/starting to running: clear the frame
          // marker so the iframe re-navigates even if the URL is unchanged.
          syncFrame({ ...status, url: "" });
          patch({ frameUrl: "", framePid: null });
        }
      } else if (!stateRef.current.busy && stateRef.current.phase === "running") {
        patch({ status, phase: "idle", frameUrl: "", framePid: null });
      } else {
        patch({ status });
      }
      syncFrame(status);
    } catch (error) {
      if (!stateRef.current.busy) setToast(errorMessage(error), true);
    }
  }

  /**
   * 带重试的启动：一过性失败先退避重试，重试期间状态停在 starting 并记录进度，
   * 由启动卡片提示「第 n/N 次重试」；全部失败才把错误抛给调用方切成 error。
   */
  async function startWithRetry(run: () => Promise<HarnessStatus>): Promise<HarnessStatus> {
    for (let attempt = 1; ; attempt += 1) {
      try {
        const status = await run();
        if (!status.running) throw new Error(status.error || t("startup.failedToStart"));
        patch({ startupRetry: null });
        return status;
      } catch (error) {
        const message = errorMessage(error);
        // 后端在「关闭启动超时重试」时会带快速失败标记：首次超时即停止重试，
        // 剥离控制标记后把干净的中文错误抛给外层展示。
        if (message.includes("RUNTIME_STARTUP_HANG_NO_RETRY")) {
          patch({ startupRetry: null });
          throw new Error(
            message.replace(/\[RUNTIME_STARTUP_HANG_NO_RETRY\]/g, "").trim(),
          );
        }
        // 普通启动 / 重启沿用原有退避重试（STARTUP_ATTEMPTS 次）。主动切换运行时的
        // 失败由后端切换命令内部按开关自动回退，不经过本重试循环。
        if (attempt >= STARTUP_ATTEMPTS) {
          patch({ startupRetry: null });
          throw error;
        }
        patch({
          phase: "starting",
          status: { running: false, error: message },
          startupRetry: { attempt, total: STARTUP_ATTEMPTS, error: message },
        });
        await new Promise((resolve) => {
          window.setTimeout(resolve, STARTUP_RETRY_BASE_MS * attempt);
        });
      }
    }
  }

  // 系统/自定义 dsh 明确损坏（后端返回 RUNTIME_SYSTEM_BROKEN 标记）时的自动恢复：
  // 持久化切到「自动」→ 优先复用/解压离线内置包或已装托管版本，缺失再联网 →
  // 用新运行时重启。恢复后 mode 已是 auto，且内置来源不会再打该标记，因此不会
  // 形成重复恢复循环；用户仍可在设置里手动切回系统 dsh。
  async function recoverBrokenSystemRuntime(hang = false): Promise<void> {
    // hang=true：进程活着但静默不就绪（超时/锁/资源）；否则是入口损坏。两者措辞不同。
    const recoveringKey = hang
      ? "toast.systemRuntimeHangRecovering"
      : "toast.systemRuntimeBrokenRecovering";
    patch({
      phase: "starting",
      status: { running: false },
      startupRetry: null,
    });
    setToast(t(recoveringKey));
    void notifyUser(t("notify.appTitle"), t(recoveringKey));
    try {
      const runtime = (await call("recover_system_runtime")) as RuntimeStatus;
      patch({ runtime, runtimeMode: "auto" });
      // 与后端持久化保持一致，避免下次启动前端仍按旧的 system 初始值走。
      localStorage.setItem("runtimeMode", "auto");
      const status = await startWithRetry(() => call("start_harness") as Promise<HarnessStatus>);
      if (status.ready === false) {
        patch({ status, phase: "starting", startupRetry: null });
        return;
      }
      patch({ status, phase: "running", startupRetry: null });
      setToast(t("toast.systemRuntimeRecovered"));
      void notifyUser(t("notify.appTitle"), t("toast.systemRuntimeRecovered"));
    } catch (recoveryError) {
      const message = errorMessage(recoveryError);
      patch({
        status: { running: false, error: message },
        phase: "error",
        startupRetry: null,
      });
      setToast(message, true);
    }
  }

  async function startHarness(): Promise<void> {
    const s = stateRef.current;
    // 运行时切换（select_dsh_runtime）正在 stop→start 时，禁止再并发启动：否则两个
    // 启动流程竞争，可能在新进程刚 spawn（running 但 ready=false）时就提前发出
    // 「Harness 已启动」通知，而界面仍停在「启动中」。
    if (s.busy || s.status?.running || s.runtimeSwitching) return;
    patch({ phase: "starting", busy: true, busyOperation: "start", status: { running: false }, startupRetry: null });
    try {
      // 只有「自动 / 内置」模式才在启动时自动补装内置运行时；用户明确选了
      // 「系统 dsh」时不能偷偷给他装一份内置的进去（那会违背选择）。
      if (!s.runtime?.available && s.runtimeMode !== "system") {
        const runtime = (await call("install_runtime")) as RuntimeStatus;
        patch({ runtime });
      }
      await call("set_safe_mode", { enabled: s.safeMode }).catch(() => {});
      const status = await startWithRetry(() => call("start_harness") as Promise<HarnessStatus>);
      // running 只代表进程已拉起；Web 服务/ token 就绪（ready）才是真正可用。
      // 若后端因并发启动等原因提前返回了 ready=false，保持「启动中」，不发完成通知，
      // 由 2.5s 状态轮询在 ready 后切到运行态。
      if (status.ready === false) {
        patch({ status, phase: "starting", startupRetry: null });
        return;
      }
      patch({ status, phase: "running", startupRetry: null });
      setToast(t("toast.harnessStarted"));
      void notifyUser(t("notify.appTitle"), t("toast.harnessStarted"));
    } catch (error) {
      const message = errorMessage(error);
      // 仅当后端判定为「系统 dsh 明确损坏」且当前不是内置来源时自动恢复；
      // 端口占用、profile 不兼容、启动超时等不带该标记，仍按普通错误展示。
      if (
        message.includes("RUNTIME_SYSTEM_BROKEN") &&
        stateRef.current.runtimeMode !== "bundled"
      ) {
        await recoverBrokenSystemRuntime(message.includes("RUNTIME_SYSTEM_HANG"));
        return;
      }
      patch({
        status: { running: false, error: message },
        phase: "error",
        startupRetry: null,
      });
      setToast(message, true);
    } finally {
      patch({ busy: false, busyOperation: null });
      await loadLogs();
      await refreshRuntime();
      await refreshStatus();
    }
  }

  // 返回 true 表示本次重启因「系统 dsh 明确损坏」触发了自动回退（调用方不应再弹
  // 「已切换/已重启」之类会覆盖恢复提示的 toast）。
  async function restartHarness(): Promise<boolean> {
    const s = stateRef.current;
    if (s.busy) return false;
    patch({ phase: "starting", busy: true, busyOperation: "start", status: { running: false }, startupRetry: null });
    try {
      await call("set_safe_mode", { enabled: s.safeMode }).catch(() => {});
      const status = await startWithRetry(() => call("restart_harness") as Promise<HarnessStatus>);
      patch({ status, phase: "running", startupRetry: null });
      setToast(t("toast.harnessRestarted"));
      void notifyUser(t("notify.appTitle"), t("toast.harnessRestarted"));
      return false;
    } catch (error) {
      const message = errorMessage(error);
      if (
        message.includes("RUNTIME_SYSTEM_BROKEN") &&
        stateRef.current.runtimeMode !== "bundled"
      ) {
        await recoverBrokenSystemRuntime(message.includes("RUNTIME_SYSTEM_HANG"));
        return true;
      }
      patch({ status: { running: false, error: message }, phase: "error", startupRetry: null });
      setToast(message, true);
      return false;
    } finally {
      patch({ busy: false, busyOperation: null });
      await loadLogs();
      await refreshStatus();
    }
  }

  async function stopHarness(): Promise<void> {
    const s = stateRef.current;
    if (s.busy || !s.status?.running) return;
    patch({ busy: true, busyOperation: "stop" });
    try {
      const status = (await call("stop_harness")) as HarnessStatus;
      patch({ status, phase: "idle", frameUrl: "", framePid: null });
      setToast(t("toast.harnessStopped"));
      void notifyUser(t("notify.appTitle"), t("toast.harnessStopped"));
    } catch (error) {
      setToast(errorMessage(error), true);
    } finally {
      patch({ busy: false, busyOperation: null });
      await loadLogs();
      await refreshStatus();
    }
  }

  async function installRuntime(): Promise<void> {
    const s = stateRef.current;
    if (s.busy) return;
    // 安装内置 dsh 也是「更新 dsh」的一种：标成 updateKind=dsh 之后，
    // 进度卡片会出现在 dsh 区块里紧贴安装按钮，用户不会以为「点了没反应」。
    patch({ updateKind: "dsh", busy: true, busyOperation: "runtime-install" });
    setUpdateProgress({
      title: t("runtime.installingTitle"),
      message: t("update.progress.preparing"),
      fraction: 0.01,
    });
    setState((prev) => ({ ...prev, runtime: prev.runtime ? { ...prev.runtime, installing: true } : prev.runtime }));
    let failed = false;
    try {
      const runtime = (await call("install_runtime")) as RuntimeStatus;
      patch({ runtime });
      // 只有系统 dsh 在跑时，装完内置还需要重启 Harness 才会真的切过去，
      // 否则用户会以为「装了但没生效」。
      const switched = runtime.source === "bundled" && stateRef.current.status?.running === true;
      setToast(t(switched ? "toast.runtimeInstalledRestart" : "toast.runtimeInstalled"));
    } catch (error) {
      failed = true;
      const message = errorMessage(error);
      setState((prev) => ({
        ...prev,
        runtime: prev.runtime
          ? { ...prev.runtime, installing: false, message }
          : prev.runtime,
      }));
      // 失败原因留在进度卡片里（不清空），否则只剩一闪而过的 toast，
      // 用户回头看卡片已经没了，等于没有线索。
      setUpdateProgress({ message, error: message, done: true });
      setToast(message, true);
    } finally {
      patch({ busy: false, busyOperation: null, ...(failed ? {} : { updateProgress: null }) });
      await refreshRuntime();
      await refreshStatus();
    }
  }

  async function loadAppVersion(): Promise<void> {
    try {
      const version = await getVersion();
      patch({ appUpdate: { ...(stateRef.current.appUpdate || {}), current_version: version } });
    } catch {
      // 非 Tauri 环境（如纯浏览器调试）拿不到版本，忽略。
    }
  }

  async function loadUpdateSource(): Promise<void> {
    try {
      const view = (await call("get_update_source_config")) as UpdateSourceView | null;
      patch({ updateSource: view });
    } catch {
      patch({ updateSource: null });
    }
  }

  async function checkAppUpdate(interactive = true): Promise<AppUpdateStatus | null> {
    const s = stateRef.current;
    if (s.appUpdateChecking) {
      // 已有 App 检查在飞行：手动点击不再静默吞掉，给出提示。
      if (interactive) setToast(t("toast.updateCheckInProgress"));
      return s.appUpdate;
    }
    patch({ appUpdateChecking: true });
    try {
      const update = (await call("check_app_update")) as AppUpdateStatus;
      patch({ appUpdate: update });
      if (update.available && interactive) {
        showUpdatesPanel();
        setToast(t("toast.appNewVersion", { version: update.latest_version ?? "" }));
      } else if (interactive) {
        setToast(update.status || t("toast.appUpToDate"));
      }
      return update;
    } catch (error) {
      const message = errorMessage(error);
      // 失败不再只靠瞬时 toast：把错误持久写进状态行，避免左侧一直停在“未检查”。
      patch({ appUpdate: { ...(stateRef.current.appUpdate || {}), available: false, status: message } });
      // 启动/定时检查是后台行为，失败不该弹「操作失败」打扰用户：
      // 状态行已经写明原因，Rust 侧也已把带 cause 链的详情写进 logs/client.log。
      // 只有用户主动点「检查更新」时才弹通知。
      if (interactive) setToast(message, true);
      return null;
    } finally {
      patch({ appUpdateChecking: false });
    }
  }

  async function installAppUpdate(): Promise<void> {
    const s = stateRef.current;
    if (s.busy) return;
    showUpdatesPanel();
    patch({ updateKind: "app" });
    setUpdateProgress({ title: t("update.app.title"), message: t("update.app.preparing"), fraction: 0.01 });
    try {
      const update = (await call("install_app_update")) as AppUpdateStatus;
      patch({ appUpdate: update });
      if (update?.status) setToast(update.status);
    } catch (error) {
      const message = errorMessage(error);
      setUpdateProgress({ title: t("update.app.failed"), message, error: message, done: true });
      setToast(message, true);
    }
  }

  async function setUpdateSourceProvider(provider: "gitee" | "github"): Promise<void> {
    try {
      const view = (await call("save_update_source_provider", { provider })) as UpdateSourceView;
      patch({ updateSource: view });
      setToast(t("toast.updateSourceSaved", { provider: view.provider === "github" ? "GitHub" : "Gitee" }));
    } catch (error) {
      setToast(errorMessage(error), true);
    }
  }

  async function setUpdateSourceMirror(mirror: string): Promise<void> {
    try {
      const view = (await call("save_update_source_mirror", { mirror })) as UpdateSourceView;
      patch({ updateSource: view });
      setToast(t("toast.updateSourceMirrorSaved"));
    } catch (error) {
      setToast(errorMessage(error), true);
    }
  }

  async function checkDshUpdate(
    automaticallyInstall = false,
    interactive = true,
  ): Promise<DshUpdateStatus | null> {
    const s = stateRef.current;
    if (s.dshUpdateChecking) {
      if (interactive) setToast(t("toast.updateCheckInProgress"));
      return s.dshUpdate;
    }
    patch({ dshUpdateChecking: true });
    try {
      const update = (await call("check_dsh_update")) as DshUpdateStatus;
      patch({ dshUpdate: update });
      if (update.available && automaticallyInstall) {
        await installDshUpdate(true);
      } else if (interactive) {
        showUpdatesPanel();
        setToast(update.status || t("toast.appUpToDate"));
      }
      return update;
    } catch (error) {
      const message = errorMessage(error);
      patch({ dshUpdate: { ...(stateRef.current.dshUpdate || {}), available: false, status: message } });
      // 与 App 检查同口径：自动检查失败只落状态行，不弹错误通知。
      if (interactive) setToast(message, true);
      return null;
    } finally {
      patch({ dshUpdateChecking: false });
    }
  }

  async function installDshUpdate(automatically = false): Promise<void> {
    const s = stateRef.current;
    const version = s.dshUpdate?.latest_version;
    if (s.busy || !version) return;
    if (!automatically) showUpdatesPanel();
    patch({ updateKind: "dsh", busy: true, busyOperation: "dsh-update" });
    setUpdateProgress({
      title: t("update.dsh.title"),
      message: t("update.dsh.preparing", { version }),
      fraction: 0.02,
    });
    try {
      const runtime = (await call("install_dsh_update", { version })) as RuntimeStatus;
      patch({
        runtime,
        dshUpdate: {
          ...(s.dshUpdate || {}),
          current_version: runtime.version,
          available: false,
          status: t("update.dsh.done", { version: runtime.version || version }),
        },
      });
      setToast(
        automatically ? t("update.dsh.autoToast", { version }) : t("update.dsh.toast", { version }),
      );
    } catch (error) {
      const message = errorMessage(error);
      setUpdateProgress({ title: t("update.dsh.failed"), message, error: message, done: true });
      setToast(message, true);
    } finally {
      patch({ busy: false, busyOperation: null });
      await refreshStatus();
      await loadLogs();
      await refreshRuntime();
      await refreshStatus();
    }
  }

  function scheduleAutomaticUpdateChecks(): void {
    if (timers.current.automaticUpdateTimer) {
      window.clearTimeout(timers.current.automaticUpdateTimer);
      window.clearInterval(timers.current.automaticUpdateTimer);
      timers.current.automaticUpdateTimer = null;
    }
    const s = stateRef.current;
    const appEnabled = s.autoCheckApp;
    const dshEnabled = s.autoCheckDsh;
    if (!appEnabled && !dshEnabled) return;
    const interval = UPDATE_INTERVALS[s.autoCheckInterval] || UPDATE_INTERVALS.hourly;
    timers.current.automaticUpdateTimer = window.setTimeout(async () => {
      // 启动瞬间网络/代理常常还没就绪（尤其是开机自启），首轮检查失败很常见。
      // 自动检查不再弹通知，但仍补一次：60 秒后重试，避免「明明有网却一直显示检查失败」。
      if (s.autoCheckApp) {
        const first = await checkAppUpdate(false);
        if (!first) {
          window.setTimeout(() => {
            void checkAppUpdate(false);
          }, 60_000);
        }
      }
      if (s.autoCheckDsh) await checkDshUpdate(true, false);
      timers.current.automaticUpdateTimer = window.setInterval(async () => {
        if (stateRef.current.autoCheckApp) await checkAppUpdate(false);
        if (stateRef.current.autoCheckDsh) await checkDshUpdate(true, false);
      }, interval);
    }, 3500);
  }

  function unloadHarnessFrame(): void {
    const s = stateRef.current;
    if (!s.status?.running || s.frameUnloaded) return;
    patch({ frameUnloaded: true, frameUrl: "", framePid: null });
  }

  function restoreHarnessFrame(): void {
    if (!stateRef.current.frameUnloaded) return;
    patch({ frameUnloaded: false });
    void refreshStatus();
  }

  function pauseStatusPolling(): void {
    if (timers.current.statusInterval) {
      window.clearInterval(timers.current.statusInterval);
      timers.current.statusInterval = null;
    }
  }

  function resumeStatusPolling(): void {
    if (timers.current.statusInterval) return;
    timers.current.statusInterval = window.setInterval(() => {
      void refreshStatus();
    }, 2500);
  }

  function recycleHarnessFrame(): void {
    const s = stateRef.current;
    if (!s.status?.running || !s.status?.url) return;
    patch({ frameUrl: "", framePid: null });
    void refreshStatus();
  }

  function checkPageRecycle(): void {
    const s = stateRef.current;
    if (!s.memorySaverRecycle) return;
    if (s.windowHidden || !s.windowFocused) return;
    if (s.phase !== "running" || !s.status?.running || s.busy) return;
    if (s.frameUnloaded || !s.frameUrl) return;
    const now = Date.now();
    if (now - timers.current.lastInteractionAt < PAGE_RECYCLE_IDLE_MS) return;
    const lastEventAt = s.status?.last_event_at ?? 0;
    if (lastEventAt > 0 && now - lastEventAt < PAGE_RECYCLE_IDLE_MS) return;
    if (now - timers.current.lastRecycleAt < PAGE_RECYCLE_COOLDOWN_MS) return;
    recycleHarnessFrame();
    timers.current.lastRecycleAt = now;
    setToast(t("toast.memoryRecycled"));
  }

  function scheduleUnfocusUnload(): void {
    if (!stateRef.current.memorySaverUnfocus) return;
    if (timers.current.unfocusTimer) window.clearTimeout(timers.current.unfocusTimer);
    timers.current.unfocusTimer = window.setTimeout(() => {
      timers.current.unfocusTimer = null;
      const s = stateRef.current;
      if (!s.windowFocused && !s.windowHidden) {
        unloadHarnessFrame();
        pauseStatusPolling();
      }
    }, UNFOCUS_UNLOAD_DELAY);
  }

  function cancelUnfocusUnload(): void {
    if (timers.current.unfocusTimer) {
      window.clearTimeout(timers.current.unfocusTimer);
      timers.current.unfocusTimer = null;
    }
  }

  async function setLanguage(pref: string): Promise<void> {
    const lang = resolveLang(pref);
    localStorage.setItem(LANG_PREF_STORAGE_KEY, pref);
    patch({ lang, langPref: pref });
    document.documentElement.lang = lang === "zh" ? "zh-CN" : "en";
    await call("set_language", { language: lang }).catch(() => {});
  }

  async function toggleDockIcon(visible: boolean): Promise<void> {
    localStorage.setItem("showDockIcon", String(visible));
    patch({ showDockIcon: visible });
    try {
      await call("set_dock_visibility", { visible });
      setToast(visible ? t("toast.dockOn") : t("toast.dockOff"));
    } catch (error) {
      setToast(errorMessage(error), true);
    }
  }

  async function toggleDockIconVariant(variant: "blue" | "black"): Promise<void> {
    const previousVariant = variant === "black" ? "blue" : "black";
    localStorage.setItem(DOCK_ICON_VARIANT_STORAGE_KEY, variant);
    patch({ dockIconVariant: variant });
    try {
      await call("set_dock_icon_variant", { variant });
      setToast(variant === "black" ? t("toast.dockIconBlack") : t("toast.dockIconBlue"));
    } catch (error) {
      localStorage.setItem(DOCK_ICON_VARIANT_STORAGE_KEY, previousVariant);
      patch({ dockIconVariant: previousVariant });
      setToast(errorMessage(error), true);
    }
  }

  async function toggleLaunchAtLogin(enabled: boolean): Promise<void> {
    localStorage.setItem("launchAtLogin", String(enabled));
    patch({ launchAtLogin: enabled });
    try {
      await call("set_launch_at_login", { enabled });
      setToast(enabled ? t("toast.launchOn") : t("toast.launchOff"));
    } catch (error) {
      setToast(errorMessage(error), true);
    }
  }

  function toggleRestoreLastWindow(enabled: boolean): void {
    localStorage.setItem("restoreLastWindow", String(enabled));
    patch({ restoreLastWindow: enabled });
  }

  async function syncNotificationPrefs(): Promise<void> {
    const s = stateRef.current;
    const payload: NotificationPrefs = {
      enabled: s.notifyEnabled,
      taskCompleted: s.notifyTask,
      interaction: s.notifyInteraction,
    };
    try {
      await call("set_notification_prefs", notificationPrefsPayload(payload));
    } catch (error) {
      setToast(errorMessage(error), true);
    }
  }

  // 前端触发的系统通知：原生通知由 Rust 侧统一门控（总开关 + 窗口未聚焦），
  // 失败静默不影响主流程。用于生命周期事件在网页 toast 之外的系统级提示。
  async function notifyUser(title: string, body: string): Promise<void> {
    // 系统级通知同样进历史（有具体标题，不重复兜底为通用标题）。
    pushNotification({ title, body, category: "system" });
    try {
      await call("notify_user", { title, body });
    } catch {
      /* 通知通道不可用时静默忽略 */
    }
  }

  async function openRuntimeDirectory(): Promise<void> {
    try {
      await call("open_runtime_directory");
    } catch (error) {
      setToast(errorMessage(error), true);
    }
  }

  async function openLogsDirectory(): Promise<void> {
    try {
      await call("open_logs_directory");
    } catch (error) {
      setToast(errorMessage(error), true);
    }
  }

  function setMemorySaver(enabled: boolean): void {
    patch({ memorySaver: enabled });
    localStorage.setItem("memorySaver", String(enabled));
    void call("set_memory_saver", { enabled }).catch((error) => setToast(errorMessage(error), true));
  }

  function setMemorySaverUnfocus(enabled: boolean): void {
    patch({ memorySaverUnfocus: enabled });
    localStorage.setItem("memorySaverUnfocus", String(enabled));
    if (!enabled) cancelUnfocusUnload();
  }

  function setMemorySaverRecycle(enabled: boolean): void {
    patch({ memorySaverRecycle: enabled });
    localStorage.setItem("memorySaverRecycle", String(enabled));
  }

  function setSafeMode(enabled: boolean): void {
    patch({ safeMode: enabled });
    localStorage.setItem("safeMode", String(enabled));
    void call("set_safe_mode", { enabled }).catch((error) => setToast(errorMessage(error), true));
  }

  // 切换运行时来源（内置 / 系统 / 自动）：写后端偏好文件，刷新运行时状态，
  // 让启动页与设置页立刻反映新的 dsh 来源；Harness 正在跑就重启，否则它还会
  // 用旧的那份 dsh 跑着，用户会以为切换没生效。
  async function setRuntimeMode(mode: RuntimeMode): Promise<void> {
    if (stateRef.current.busy || stateRef.current.runtimeSwitching) return;
    try {
      const pref = (await call("set_runtime_preference", { mode })) as { mode?: RuntimeMode };
      const applied = normalizeRuntimeMode(pref?.mode ?? mode);
      patch({ runtimeMode: applied });
      localStorage.setItem("runtimeMode", applied);
      await refreshRuntime();
      if (stateRef.current.status?.running) {
        const recovered = await restartHarness();
        // 已自动回退到可用运行时时，恢复函数自己会提示，这里不再覆盖成「已切换」。
        if (!recovered) setToast(t("toast.runtimeModeRestart"));
      } else {
        setToast(t("toast.runtimeModeChanged"));
      }
    } catch (error) {
      setToast(errorMessage(error), true);
    }
  }

  // 开关：主动切换到系统 dsh 时，明确损坏是否自动回退一次。
  // 乐观更新，后端持久化失败时回滚；后端返回的最新值为准。
  async function setAutoFallbackOnBroken(enabled: boolean): Promise<void> {
    const previous = stateRef.current.autoFallbackOnBroken;
    patch({ autoFallbackOnBroken: enabled });
    try {
      const pref = (await call("set_auto_fallback_on_broken", { enabled })) as {
        auto_fallback_on_broken?: boolean;
      } | null;
      if (typeof pref?.auto_fallback_on_broken === "boolean") {
        patch({ autoFallbackOnBroken: pref.auto_fallback_on_broken });
      }
    } catch (error) {
      patch({ autoFallbackOnBroken: previous });
      setToast(errorMessage(error), true);
    }
  }

  // 开关：主动切换到系统 dsh 时，静默超时是否自动回退一次（会话内仍只回退一次）。
  async function setAutoFallbackOnHang(enabled: boolean): Promise<void> {
    const previous = stateRef.current.autoFallbackOnHang;
    patch({ autoFallbackOnHang: enabled });
    try {
      const pref = (await call("set_auto_fallback_on_hang", { enabled })) as {
        auto_fallback_on_hang?: boolean;
      } | null;
      if (typeof pref?.auto_fallback_on_hang === "boolean") {
        patch({ autoFallbackOnHang: pref.auto_fallback_on_hang });
      }
    } catch (error) {
      patch({ autoFallbackOnHang: previous });
      setToast(errorMessage(error), true);
    }
  }

  // 开关：普通启动/重启遇到静默超时是否按既有策略重试。关闭后后端返回快速失败标记，
  // 前端首次超时即停止重试并直接展示错误。
  async function setRetryOnStartupHang(enabled: boolean): Promise<void> {
    const previous = stateRef.current.retryOnStartupHang;
    patch({ retryOnStartupHang: enabled });
    try {
      const pref = (await call("set_retry_on_startup_hang", { enabled })) as {
        retry_on_startup_hang?: boolean;
      } | null;
      if (typeof pref?.retry_on_startup_hang === "boolean") {
        patch({ retryOnStartupHang: pref.retry_on_startup_hang });
      }
    } catch (error) {
      patch({ retryOnStartupHang: previous });
      setToast(errorMessage(error), true);
    }
  }

  // 内置 dsh 多版本：目录本来就是 runtime/dsh/<version>，后端扫描后返回列表，
  // 「用哪一份」由 runtime-preference.json 的 dsh_version 决定。
  const refreshDshVersions = useCallback(async (): Promise<void> => {
    try {
      const versions = (await call("list_dsh_versions")) as DshVersionInfo[];
      patch({ dshVersions: Array.isArray(versions) ? versions : [] });
    } catch {
      // 老后端没有该命令时保持空列表，设置页会退化成只显示单一版本。
    }
  }, [call, patch]);

  // 切换内置版本：后端写偏好并按需重启 Harness，这里只同步前端状态。
  async function setActiveDshVersion(version: string | null): Promise<void> {
    if (stateRef.current.busy || stateRef.current.runtimeSwitching) return;
    try {
      await call("set_active_dsh_version", { version });
      await Promise.all([refreshRuntime(), refreshDshVersions()]);
      if (stateRef.current.status?.running) {
        setToast(t("toast.dshVersionRestart"));
      } else {
        setToast(t("toast.dshVersionChanged"));
      }
    } catch (error) {
      setToast(errorMessage(error), true);
    }
  }

  async function removeDshVersion(version: string): Promise<void> {
    if (stateRef.current.busy) return;
    try {
      const versions = (await call("remove_dsh_version", { version })) as DshVersionInfo[];
      patch({ dshVersions: Array.isArray(versions) ? versions : [] });
      setToast(t("toast.dshVersionRemoved", { version }));
    } catch (error) {
      setToast(errorMessage(error), true);
    }
  }

  async function installDshVersion(version: string, allowIncompatible = false): Promise<void> {
    if (stateRef.current.busy) return;
    try {
      await call("install_dsh_version", { version, allowIncompatible });
      await Promise.all([refreshRuntime(), refreshDshVersions()]);
      setToast(t("toast.dshVersionInstalled", { version }));
    } catch (error) {
      const message = errorMessage(error);
      // 用户主动取消不算错误，不弹红色 toast。
      if (!message.includes("取消")) {
        setToast(message, true);
      }
    }
  }

  // 系统 dsh 也可能有多份（DSH_BIN、PATH 里不同目录、npm 全局各一份），
  // 后端逐份探测版本；「用哪一份」由 runtime-preference.json 的 system_dsh_path 决定。
  const refreshSystemDshVersions = useCallback(async (): Promise<void> => {
    try {
      const versions = (await call("list_system_dsh_versions")) as SystemDshVersionInfo[];
      patch({ systemDshVersions: Array.isArray(versions) ? versions : [] });
    } catch {
      // 老后端没有该命令时保持空列表，设置页只显示「自动选择」。
    }
  }, [call, patch]);

  // 手动添加系统 dsh 路径：后端校验可执行、非内置并去重，只写应用偏好。
  async function addSystemDshPath(path: string): Promise<string[]> {
    const trimmed = path.trim();
    if (!trimmed) return [];
    try {
      const added = (await call("add_system_dsh_path", { path: trimmed })) as string[];
      await refreshSystemDshVersions();
      const count = Array.isArray(added) ? added.length : 0;
      setToast(
        count > 1
          ? t("advanced.systemDshAddedCount", { count })
          : t("advanced.systemDshAdded"),
      );
      return Array.isArray(added) ? added : [];
    } catch (error) {
      setToast(errorMessage(error), true);
      return [];
    }
  }

  // 移除自定义路径；若删的是当前选中项，后端会回退自动探测并按需重启。
  async function removeSystemDshPath(path: string): Promise<void> {
    if (stateRef.current.busy) return;
    try {
      await call("remove_system_dsh_path", { path });
      await Promise.all([refreshSystemDshVersions(), refreshRuntime()]);
      setToast(t("advanced.systemDshRemoved"));
    } catch (error) {
      setToast(errorMessage(error), true);
    }
  }

  // 从启用的 npm 仓库（默认 npmmirror 优先、npmjs 兜底）拉取全部已发布版本。
  async function fetchDshVersionOptions(): Promise<DshVersionOption[]> {
    const options = (await call("list_dsh_versions_for_install")) as DshVersionOption[];
    return Array.isArray(options) ? options : [];
  }

  // 安装到自定义目录：后端用内置 Node 跑 npm --prefix，装完把 dsh 可执行文件
  // 登记进自定义系统路径。这里不自动切换，用户在列表点「使用」才重启生效。
  async function installSystemDshToDir(
    version: string,
    targetDir: string,
    registryUrl?: string,
  ): Promise<string> {
    try {
      const path = (await call("install_system_dsh_to_dir", {
        version,
        targetDir,
        registryUrl: registryUrl ?? null,
      })) as string;
      // 列表刷新会对每个候选跑版本探测（旧版 dsh --version 可能挂起数秒），
      // 不能 await 它阻塞成功提示与面板收起；后台静默刷新即可。
      void refreshSystemDshVersions();
      setToast(t("advanced.systemDshInstalled", { version }));
      return path;
    } catch (error) {
      const message = errorMessage(error);
      // 用户主动取消不算错误，不弹红色 toast。
      if (!message.includes("取消")) {
        setToast(message, true);
      }
      throw error;
    }
  }

  async function cancelInstallSystemDsh(): Promise<void> {
    try {
      await call("cancel_install_runtime");
    } catch (error) {
      setToast(errorMessage(error), true);
    }
  }

  // 统一的「运行用哪份 dsh」：一行一次选择，来源与具体版本/路径一起写，
  // 后端只重启一次 Harness，前端再把三份列表和运行时状态刷新回来。
  async function selectDshRuntime(selection: string): Promise<void> {
    // 切换（尤其冷启动一个挂起的系统 dsh）可能持续数分钟；期间禁止再次触发，
    // 否则并发的 stop/start 会叠加出大量子进程与探活请求。
    if (stateRef.current.busy || stateRef.current.runtimeSwitching) return;
    const wasRunning = stateRef.current.status?.running === true;
    // 点击瞬间就卸载旧 iframe 并标记切换中：后端会先停掉旧 dsh、再冷启动新进程
    // （可能 1–2 分钟）。这段时间旧 iframe 里的 dsh 页面会持续重连失败，可能占满
    // WebView2 渲染进程，导致设置面板点击延迟、窗口标题栏显示「未响应」。先清空
    // frameUrl 让 iframe 导航到空白页，切换结束、新进程就绪后再按新 token 挂回。
    // 切换会先停旧进程再冷启动（数十秒）。立即进入 starting：关闭设置面板后，主界面
    // 直接显示「正在启动」卡片，而不是先空白、或闪一下「已停止」再变成启动中。
    patch({
      runtimeSwitching: true,
      frameUrl: "",
      framePid: null,
      ...(wasRunning ? { phase: "starting" as const } : {}),
    });
    try {
      await call("select_dsh_runtime", { selection });
      // 「当前使用」标记读的是 runtimeMode：这里必须把偏好重新读回来，
      // 否则刚切换完列表还指着旧的来源（看起来像点了没生效）。
      try {
        const pref = (await call("get_runtime_preference")) as { mode?: RuntimeMode } | null;
        const applied = normalizeRuntimeMode(pref?.mode);
        patch({ runtimeMode: applied });
        localStorage.setItem("runtimeMode", applied);
      } catch {
        // 老后端没有该命令：保留原来的 runtimeMode，只刷新列表。
      }
      await Promise.all([refreshRuntime(), refreshDshVersions(), refreshSystemDshVersions()]);
      setToast(wasRunning ? t("toast.dshRuntimeRestart") : t("toast.dshRuntimeChanged"));
    } catch (error) {
      const message = errorMessage(error);
      // 主动切到的系统/自定义版本若明确损坏：按既定策略持久化回退到自动来源并重启，
      // 不停在错误页；finally 仍会复位切换态并刷新状态。
      if (message.includes("RUNTIME_SYSTEM_BROKEN")) {
        await recoverBrokenSystemRuntime(message.includes("RUNTIME_SYSTEM_HANG"));
        await Promise.all([
          refreshRuntime(),
          refreshDshVersions(),
          refreshSystemDshVersions(),
        ]).catch(() => {});
        return;
      }
      setToast(message, true);
      // 偏好校验失败等场景下旧进程可能仍在运行：此时不切错误页，交给 finally 的
      // refreshStatus 按真实状态恢复。只有进程确实没在跑时才落错误态，避免一直停在
      // 「启动中」。
      if (stateRef.current.status?.running !== true) {
        patch({
          phase: "error",
          status: {
            ...stateRef.current.status,
            running: false,
            error: errorMessage(error),
          },
        });
      }
    } finally {
      patch({ runtimeSwitching: false });
      // 后端命令在新进程健康检查通过后才返回；这里再拉一次状态，让 iframe 按新
      // token/URL 重新挂载。若仍在冷启动（ready=false），后续状态轮询会自动挂载。
      void refreshStatus();
    }
  }

  async function refreshProxyConfig(): Promise<void> {
    try {
      const config = (await call("get_proxy_config")) as ProxyConfig | null;
      if (config) patch({ proxyConfig: config });
    } catch {
      // 老后端没有该命令时保持默认值，不打扰用户。
    }
  }

  // 保存代理配置：立即生效（后端重设环境变量），已在跑的连接/进程不追溯，
  // 因此提示「重启运行时后完全生效」，避免用户以为改完还慢是配置没生效。
  async function saveProxyConfig(config: ProxyConfig): Promise<boolean> {
    try {
      const saved = (await call("set_proxy_config", { config })) as ProxyConfig;
      patch({ proxyConfig: saved });
      setToast(t("toast.proxySaved"));
      return true;
    } catch (error) {
      setToast(errorMessage(error), true);
      return false;
    }
  }

  // npm 仓库列表：顺序即优先级，后端每次搜索/下载都会读一次 npm.json，
  // 所以保存后立即生效，不需要重启，也不需要给 Rust 侧加缓存。
  async function refreshNpmRegistries(): Promise<void> {
    try {
      const config = (await call("get_npm_registry_config")) as { registries?: NpmRegistry[] } | null;
      if (config?.registries?.length) patch({ npmRegistries: config.registries });
    } catch {
      // 老后端没有该命令时保持默认顺序，不打扰用户。
    }
  }

  /** 保存 npm 仓库顺序/启用状态；后端会做地址与「至少启用一个」校验。 */
  async function saveNpmRegistries(registries: NpmRegistry[]): Promise<boolean> {
    try {
      const saved = (await call("set_npm_registry_config", { config: { registries } })) as {
        registries: NpmRegistry[];
      };
      patch({ npmRegistries: saved.registries });
      setToast(t("toast.npmRegistrySaved"));
      return true;
    } catch (error) {
      setToast(errorMessage(error), true);
      return false;
    }
  }

  /** 恢复默认仓库（npmmirror 优先，npm 官方兜底）。 */
  async function resetNpmRegistries(): Promise<boolean> {
    try {
      const saved = (await call("reset_npm_registry_config")) as { registries: NpmRegistry[] };
      patch({ npmRegistries: saved.registries });
      setToast(t("toast.npmRegistryReset"));
      return true;
    } catch (error) {
      setToast(errorMessage(error), true);
      return false;
    }
  }

  /**
   * 用户在设置页显式选择 profile。
   *
   * 这是用户对「普通 Profile 模式用哪个 profile」的表态，因此同时更新
   * activeProfile（当前生效）与 plainProfile（普通模式偏好），并落盘。
   *
   * 返回 Promise：调用方若紧接着要重启 Harness，必须等后端 active_profile
   * 真正落定再重启，否则重启可能读到旧 profile（界面显示 wall、实际起的是 web）。
   */
  async function setActiveProfile(name: string): Promise<void> {
    patch({ activeProfile: name, plainProfile: name });
    localStorage.setItem("plainProfile", name);
    // 兼容旧版本与旧备份里的键名。
    localStorage.setItem("activeProfile", name);
    try {
      await call("set_active_profile", { name });
    } catch (error) {
      // 后端拒绝（profile 不存在等）时把前端状态回滚，避免界面显示一个
      // 后端并不认可的 profile。
      const fallback = stateRef.current.profiles.includes(stateRef.current.plainProfile)
        ? stateRef.current.plainProfile
        : "web";
      patch({ activeProfile: fallback, plainProfile: fallback });
      localStorage.setItem("plainProfile", fallback);
      localStorage.setItem("activeProfile", fallback);
      setToast(errorMessage(error), true);
      throw error;
    }
  }

  /**
   * 工作台切换时同步「当前生效 profile」。
   *
   * 只改前端的当前生效态（后端生效 profile 由 set_active_workspace 一并写入），
   * 不动 plainProfile：工作台只是临时借用它的归属 profile，禁用时要把普通模式
   * 的 profile 还回来。
   */
  function applyWorkspaceProfile(name: string): void {
    patch({ activeProfile: name });
  }

  /**
   * 读取后端当前工作台码并同步到前端状态。
   *
   * 后端把工作台状态放在进程内存（重启客户端即回到空串），前端这份只是镜像：
   * 两处 UI 都读它，保证「设置 → 工作台」面板与顶部胶囊显示一致。
   */
  async function refreshActiveWorkspace(): Promise<void> {
    try {
      const code = (await call("get_active_workspace")) as unknown;
      patch({ activeWorkspace: typeof code === "string" ? code : "" });
    } catch {
      // 后端不可用时保留当前值，不阻塞启动。
    }
  }

  /** 切换工作台成功后回写当前工作台码（空串 = 回到普通 Profile 模式）。 */
  function setActiveWorkspace(code: string): void {
    patch({ activeWorkspace: code });
  }

  /**
   * 拉取工作台目录。
   *
   * 面板与胶囊共用这一份：胶囊收起时也要显示当前工作台名称，若各自维护列表，
   * 会出现「面板已切换、胶囊仍显示普通 Profile」的不一致。
   */
  const refreshWorkspaces = useCallback(async (): Promise<void> => {
    // 工作台目录来自管控端：访客模式没有身份，直接给出空列表 + 错误态，
    // 让面板显示「访客模式下不可用」，而不是等一次注定失败的请求。
    if (isGuestMode()) {
      patch({ workspaces: [], workspacesLoading: false, workspacesError: true });
      return;
    }
    patch({ workspacesLoading: true, workspacesError: false });
    try {
      const list = await getWorkspaces();
      // 后端异常时 /workspace/list 可能返回 null 或非数组（如鉴权失败时 Rust 层
      // 直接给出 null）。原样写进 state 会让读 workspaces.length 的组件抛
      // "Cannot read properties of null"，React 整棵树崩掉、客户端白屏。
      // 这里统一兜底成空数组，失败语义交给 workspacesError 表达。
      patch({ workspaces: Array.isArray(list) ? list : [] });
    } catch {
      patch({ workspacesError: true });
    } finally {
      patch({ workspacesLoading: false });
    }
  }, []);

  /** 记录当前工作台隔离层禁用的插件 id（切换工作台时回写，退出时清空）。 */
  function setWorkspaceDisabledPluginIds(ids: string[]): void {
    patch({ workspaceDisabledPluginIds: Array.isArray(ids) ? ids : [] });
  }

  /**
   * 当前生效上下文的「环境」标识由 reportCapabilitySnapshot 内部按上下文拼装：
   * 普通 Profile 模式是 profile 名（如 web），工作台模式带工作台码
   * （如 wall@wall-web）—— 服务端快照唯一键是 client_id + profile + cap_code，
   * 两个上下文共用同一个 profile 名会互相覆盖，而工作台与普通模式完全可能
   * 挂在同一个 profile 上。
   */

  /**
   * 上报当前生效上下文的能力快照。
   *
   * 口径：
   * - 插件：取当前 profile 已安装的插件，**排除**工作台隔离层禁用的那些
   *   （它们在该工作台里并未生效，算成「在用」是错的）；
   * - 技能：普通模式取全局技能目录，工作台模式取工作台自有技能目录
   *   （隔离层把发现根指向那里并关掉了默认根）；
   * - 版本：读不到有效 semver 的能力项直接跳过，不上传「无版本」脏数据。
   *
   * 手动上报（面板按钮）与自动上报（切换 profile / 工作台后）共用这一份逻辑，
   * 避免两处口径漂移。
   *
   * `override` 用于显式指定上下文：工作台刚切换完的同一 tick 里 React 还没
   * 重渲染，stateRef 里仍是切换前的值，只能由调用方把新值直接传进来，
   * 否则会上报到旧的环境去。
   */
  const reportCapabilitySnapshot = useCallback(async (override?: {
    profile?: string;
    workspaceCode?: string | null;
    disabledPluginIds?: string[];
  }): Promise<CapabilitySnapshotReport> => {
    const s = stateRef.current;
    const workspaceCode =
      override?.workspaceCode !== undefined ? override.workspaceCode : s.activeWorkspace || null;
    const profileName = override?.profile ?? s.activeProfile;
    const profile = workspaceCode ? `${profileName}@${workspaceCode}` : profileName;
    const empty: CapabilitySnapshotReport = {
      ok: false, profile, itemCount: 0, pluginCount: 0, skillCount: 0, skipped: 0,
    };
    // 能力/Profile 上报需要真实身份（服务端按 sub 归属）：访客直接返回失败态，
    // 不再做本地清单枚举这种无意义的准备工作。
    if (isGuestMode()) {
      return { ...empty, error: "访客模式下不上报能力：登录账号后自动恢复" };
    }
    if (!profileName) return { ...empty, error: "未选择 Profile" };
    try {
      const disabled = new Set(override?.disabledPluginIds ?? s.workspaceDisabledPluginIds);
      const [pluginRes, skillRes] = await Promise.all([
        listProfilePlugins(profileName),
        listInstalledSkills(workspaceCode),
      ]);
      // dsh 自带的核心运行时（@deepseek-ai/dsh-base 等）不是用户安装的能力，
      // 过滤掉，避免把运行时当成插件写进能力目录与快照。
      const candidates = [
        ...(pluginRes.plugins || [])
          .filter((p) => !p.protected && !p.name.startsWith("@deepseek-ai/"))
          // 工作台隔离层禁用的插件在本工作台里并未生效，不能算作「在用」。
          .filter((p) => !disabled.has(p.name))
          .map((p) => ({
            capCode: p.name,
            capName: p.name,
            capKind: "PLUGIN" as CapType,
            rawVersion: p.installedVersion ?? p.version,
          })),
        ...(skillRes.skills || []).map((s2) => ({
          capCode: s2.name,
          capName: s2.name,
          capKind: "SKILL" as CapType,
          rawVersion: s2.version,
        })),
      ];
      // 同类型同编码只保留一条；插件与技能同名则各留一条（capKind 不同）。
      const seen = new Set<string>();
      const items: CapUsageItem[] = [];
      let skipped = 0;
      for (const c of candidates) {
        const key = `${c.capKind}:${c.capCode}`;
        if (seen.has(key)) continue;
        seen.add(key);
        const capVersion = normalizeCapVersion(c.rawVersion);
        if (!capVersion) {
          skipped += 1;
          continue;
        }
        items.push({
          capCode: c.capCode,
          capName: c.capName,
          capKind: c.capKind,
          capVersion,
        });
      }
      // 有能力却全部缺版本时不发请求：空快照会把服务端在用清单整体清零。
      if (candidates.length > 0 && items.length === 0) {
        return { ...empty, skipped, allSkipped: true, error: `${skipped} 项能力缺少有效版本` };
      }
      await capabilityApi.uploadUsed(items, profile);
      return {
        ok: true,
        profile,
        itemCount: items.length,
        pluginCount: items.filter((it) => it.capKind === "PLUGIN").length,
        skillCount: items.filter((it) => it.capKind === "SKILL").length,
        skipped,
      };
    } catch (error) {
      return { ...empty, error: errorMessage(error) };
    }
  }, []);

  async function exportConfig(): Promise<void> {
    const prefs: Record<string, string | null> = {};
    for (const k of EXPORT_PREFS_KEYS) {
      prefs[k] = localStorage.getItem(k);
    }
    try {
      const path = (await call("export_config", { prefsJson: JSON.stringify(prefs) })) as string;
      setToast(t("crossdevice.exportSuccess", { path }), false);
      void notifyUser(t("notify.appTitle"), t("crossdevice.exportSuccess", { path }));
    } catch (error) {
      setToast(t("crossdevice.exportFail", { msg: errorMessage(error) }), true);
    }
  }

  // A6 跨设备继续：列出本机备份目录中的配置文件名。
  const listBackups = useCallback(async (): Promise<string[]> => {
    return (await call("list_backups")) as string[];
  }, [call]);

  // A6 跨设备继续：返回备份目录的绝对路径，供 UI 明确展示文件位置。
  async function backupDirPath(): Promise<string> {
    return (await call("backup_dir_path")) as string;
  }

  // A7 插件管理：打开插件中心的「已安装」tab。
  function openPlugins(): void {
    patch({ pluginCenterOpen: true, pluginCenterTab: "installed" });
  }

  // A7 插件管理：列出某个 profile 已安装的插件。
  async function listProfilePlugins(name: string): Promise<ProfilePlugins> {
    return (await call("list_profile_plugins", { name })) as ProfilePlugins;
  }

  // C3 能力快照：列出当前生效上下文里已安装的技能。
  // 普通 Profile 模式读全局根 <dshHome>/skills；工作台模式下读工作台自有目录
  // <dshHome>/workspaces/<code>/skills —— 隔离层把技能发现根指向那里并关掉了
  // 默认根，dsh 实际只看得到工作台目录里的技能。
  //
  // workspaceCode 可显式指定：工作台切换的同一 tick 里 React 还没重渲染，
  // stateRef 仍是旧值，只能由调用方把「刚切到的那个工作台」直接传进来。
  async function listInstalledSkills(workspaceCode?: string | null): Promise<InstalledSkills> {
    const code =
      workspaceCode !== undefined ? workspaceCode : stateRef.current.activeWorkspace || null;
    return (await call("list_installed_skills", { workspaceCode: code })) as InstalledSkills;
  }

  // A7 插件管理：从某个 profile 卸载一个插件。
  async function uninstallPlugin(name: string, plugin: string): Promise<void> {
    try {
      await call("uninstall_plugin", { name, plugin });
      setToast(t("plugins.uninstallSuccess", { plugin }), false);
      void notifyUser(t("notify.appTitle"), t("plugins.uninstallSuccess", { plugin }));
    } catch (error) {
      setToast(t("plugins.uninstallFail", { plugin, msg: errorMessage(error) }), true);
    }
  }

  // A8 删除 Profile：移除某个 profile 目录（后端带护栏防误删），成功后刷新列表。
  async function deleteProfile(name: string): Promise<void> {
    try {
      const removedPath = (await call("delete_profile", { name })) as string;
      await refreshProfiles();
      setToast(t("profiles.deleteSuccess", { profile: name, path: removedPath }), false);
      void notifyUser(t("notify.appTitle"), t("profiles.deleteSuccess", { profile: name, path: removedPath }));
    } catch (error) {
      setToast(t("profiles.deleteFail", { profile: name, msg: errorMessage(error) }), true);
    }
  }

  // 把解密后的偏好键值对写回 localStorage，并让主题/语言/当前 profile/安全模式等关键项立即生效。
  // A6 本地导入与 C1 云端下载共用此逻辑。
  async function applyImportedPrefs(prefs: Record<string, string | null>): Promise<void> {
    for (const [k, v] of Object.entries(prefs)) {
      if (v === null || v === undefined) localStorage.removeItem(k);
      else localStorage.setItem(k, v);
    }
    // 主题立即生效（index.html 在启动时读取 windowTheme，这里同步当前渲染）。
    const theme = prefs[THEME_STORAGE_KEY];
    if (theme === "dark" || theme === "light") {
      document.documentElement.dataset.theme = theme;
      document.documentElement.style.colorScheme = theme;
    }
    if (prefs[LANG_PREF_STORAGE_KEY]) {
      await setLanguage(prefs[LANG_PREF_STORAGE_KEY] as string).catch(() => {});
    }
    // 普通模式的 profile：新键优先，旧备份只有 activeProfile 时回退读它。
    const importedProfile = prefs["plainProfile"] ?? prefs["activeProfile"];
    if (importedProfile) await setActiveProfile(importedProfile as string);
    if (prefs["safeMode"] !== undefined) setSafeMode(prefs["safeMode"] === "true");
    // 旧备份只有偏好布尔值的按 bundled 处理，新键优先。
    const importedMode = prefs["runtimeMode"] ?? (prefs["preferBundled"] === "true" ? "bundled" : undefined);
    if (importedMode !== undefined) {
      await setRuntimeMode(normalizeRuntimeMode(importedMode as string)).catch(() => {});
    }
    // 恢复会把 profile 配置写回磁盘；刷新列表让恢复的 profile 立即出现在切换器。
    await refreshProfiles();
  }

  // A6 跨设备继续：从指定备份文件恢复 profile 配置与应用偏好，并让关键项立即生效；返回导入的 profile 数量。
  async function importConfig(fileName: string): Promise<number> {
    try {
      const raw = (await call("import_config", { fileName })) as string;
      const parsed = JSON.parse(raw) as { prefs: Record<string, string | null>; profile_count: number };
      await applyImportedPrefs(parsed.prefs);
      setToast(
        t("crossdevice.importSuccess", { count: String(parsed.profile_count ?? 0) }),
        false,
      );
      return parsed.profile_count ?? 0;
    } catch (error) {
      setToast(t("crossdevice.importFail", { msg: errorMessage(error) }), true);
      return 0;
    }
  }

  // C1 配置云同步：收集当前应用偏好，交由 Rust 加密后上传到云端；返回云端接收时戳。
  async function configSyncUpload(): Promise<string> {
    const prefs: Record<string, string | null> = {};
    for (const k of EXPORT_PREFS_KEYS) {
      prefs[k] = localStorage.getItem(k);
    }
    try {
      const ts = await apiConfigSyncUpload(JSON.stringify(prefs));
      localStorage.setItem("configSyncLastAt", ts);
      setToast(t("cloud.sync.uploadSuccess", { time: ts }), false);
      return ts;
    } catch (error) {
      const msg = errorMessage(error);
      setToast(t("cloud.sync.uploadFail", { msg }), true);
      throw error;
    }
  }

  // C1 配置云同步：从云端下载并解密本机备份，还原 profile 与应用偏好；返回还原的 profile 数量。
  async function configSyncDownload(): Promise<number> {
    try {
      const res = await apiConfigSyncDownload();
      await applyImportedPrefs(res.prefs);
      setToast(t("cloud.sync.downloadSuccess", { count: String(res.profileCount ?? 0) }), false);
      return res.profileCount ?? 0;
    } catch (error) {
      const msg = errorMessage(error);
      setToast(t("cloud.sync.downloadFail", { msg }), true);
      throw error;
    }
  }

  // C1 配置云同步：获取稳定设备指纹（用于「当前设备」展示）。
  const fetchDeviceId = useCallback(async (): Promise<string> => {
    try {
      return await apiGetDeviceId();
    } catch {
      return "";
    }
  }, []);

  async function refreshProfiles(): Promise<void> {
    try {
      const list = (await call("list_profiles")) as string[];
      console.log("[refreshProfiles] list_profiles returned:", list);
      if (Array.isArray(list) && list.length > 0) {
        patch({ profiles: list });
        // 存的普通模式 profile 已不存在（例如被删除）：退回内置基线，
        // 否则下拉框选不出有效值、启动时也没有 profile 可用。
        const plain = stateRef.current.plainProfile;
        if (plain && !list.includes(plain)) {
          patch({ plainProfile: "web" });
          localStorage.setItem("plainProfile", "web");
          // 普通模式下生效的 profile 就是它，一并回退；工作台生效时不动
          // （工作台自带归属 profile，由工作台切换流程维护）。
          if (stateRef.current.activeProfile === plain) {
            patch({ activeProfile: "web" });
          }
        }
      }
      if (Array.isArray(list) && list.length <= 1) {
        setToast(
          t("profiles.emptyHint") ||
            "只发现内置 web profile，请查看运行日志中的 list_profiles 诊断行并检查 DSH_HOME / HOME 路径。",
          true,
        );
      }
    } catch (error) {
      console.error("[refreshProfiles] list_profiles failed:", error);
      setToast(
        `${t("profiles.refreshFailed") || "刷新 profile 列表失败"}: ${errorMessage(error)}`,
        true,
      );
    }
  }

  function setNotifyEnabled(enabled: boolean): void {
    patch({ notifyEnabled: enabled });
    localStorage.setItem("notifyEnabled", String(enabled));
    void syncNotificationPrefs();
  }

  function setNotifyTask(enabled: boolean): void {
    patch({ notifyTask: enabled });
    localStorage.setItem("notifyTask", String(enabled));
    void syncNotificationPrefs();
  }

  function setNotifyInteraction(enabled: boolean): void {
    patch({ notifyInteraction: enabled });
    localStorage.setItem("notifyInteraction", String(enabled));
    void syncNotificationPrefs();
  }

  function setAutoCheckApp(enabled: boolean): void {
    patch({ autoCheckApp: enabled });
    localStorage.setItem("autoCheckForUpdates", String(enabled));
    scheduleAutomaticUpdateChecks();
  }

  function setAutoCheckDsh(enabled: boolean): void {
    patch({ autoCheckDsh: enabled });
    localStorage.setItem("autoCheckHarnessUpdates", String(enabled));
    scheduleAutomaticUpdateChecks();
  }

  function setAutoInstallDsh(enabled: boolean): void {
    patch({ autoInstallDsh: enabled });
    localStorage.setItem("autoInstallHarnessUpdates", String(enabled));
  }

  function setAutoCheckInterval(value: string): void {
    patch({ autoCheckInterval: value });
    localStorage.setItem("autoCheckInterval", value);
    scheduleAutomaticUpdateChecks();
  }

  // 设置面板原先只有托盘菜单能打开（窗口里没有任何入口），加一个通用的
  // Ctrl/Cmd + , —— 和大多数桌面应用一致，也不用先去摸托盘。
  function handleSettingsShortcut(event: KeyboardEvent): void {
    const isComma = event.key === "," || event.key === "，" || event.code === "Comma";
    if ((event.ctrlKey || event.metaKey) && !event.altKey && isComma) {
      event.preventDefault();
      patch({ settingsOpen: true });
    }
  }

  function bindFrameZoomShortcuts(frameWindow: Window | null): void {
    try {
      frameWindow?.addEventListener("keydown", handleZoomShortcut as EventListener, true);
      // iframe 是同源的，但里面的按键不会冒泡到父窗口：设置快捷键也绑一份进去，
      // 否则焦点在 Harness 界面里时按 Ctrl+, 没反应。
      frameWindow?.addEventListener("keydown", handleSettingsShortcut as EventListener, true);
    } catch {
      // Cross-origin Harness frames do not expose their event target; the
      // native menu accelerators still handle shortcuts while the frame is focused.
    }
  }

  // ---- Effects: global wiring (run once) ----

  useEffect(() => {
    window.addEventListener("keydown", handleZoomShortcut as EventListener, true);
    // 设置快捷键（Ctrl/Cmd + ,）见 handleSettingsShortcut。
    window.addEventListener("keydown", handleSettingsShortcut as EventListener, true);
    const interactionHandler = () => {
      timers.current.lastInteractionAt = Date.now();
    };
    for (const eventName of INTERACTION_EVENTS) {
      window.addEventListener(eventName, interactionHandler, { capture: true, passive: true });
    }
    return () => {
      window.removeEventListener("keydown", handleZoomShortcut as EventListener, true);
      window.removeEventListener("keydown", handleSettingsShortcut as EventListener, true);
      for (const eventName of INTERACTION_EVENTS) {
        window.removeEventListener(eventName, interactionHandler);
      }
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    let unlisteners: Array<() => void> = [];
    let cancelled = false;
    // npm 安装会逐行推送 runtime-progress。120ms 合批：同一窗口只保留最后一条进度
    // 做一次 patch / setUpdateProgress，避免高频事件让整棵设置树反复重渲染；
    // done/error 立即冲刷，保证结束态、错误提示与状态同步不延迟。
    let runtimeProgressTimer: number | undefined;
    let runtimeProgressBuffer: {
      done?: boolean;
      message?: string;
      fraction?: number;
      error?: string;
    } | null = null;

    const flushRuntimeProgress = () => {
      runtimeProgressTimer = undefined;
      const progress = runtimeProgressBuffer;
      runtimeProgressBuffer = null;
      if (!progress) return;
      const s = stateRef.current;
      if (s.runtime) {
        patch({
          runtime: {
            ...s.runtime,
            installing: !progress.done,
            message: progress.message || s.runtime.message || "",
          },
        });
      }
      // runtime-progress 同时承载「更新内置 dsh」和「安装内置 dsh」两条链路，
      // 两者都归到 dsh 进度卡片；安装链路要优先，因为它有自己的标题与失败文案。
      if (s.busyOperation === "runtime-install") {
        setUpdateProgress({
          title: progress.error ? t("runtime.installFailed") : t("runtime.installingTitle"),
          message: progress.message ?? "",
          fraction: progress.fraction ?? 0,
          done: progress.done === true,
          error: progress.error,
        });
        if (progress.error) setToast(progress.error, true);
      } else if (s.updateKind === "dsh") {
        setUpdateProgress({
          title: progress.error ? t("update.dsh.failed") : t("update.dsh.title"),
          message: progress.message ?? "",
          fraction: progress.fraction,
          done: progress.done === true,
          error: progress.error,
        });
        if (progress.error) setToast(progress.error, true);
      }
    };

    async function setup() {
      const register = async () => {
        const unsub = await listen("harness-output", (event: { payload: HarnessLog }) => {
          appendLog(event.payload);
        });
        const unsubRuntime = await listen("runtime-progress", (event: { payload: unknown }) => {
          const progress = (event.payload as { done?: boolean; message?: string; fraction?: number; error?: string }) || {};
          runtimeProgressBuffer = progress;
          const finished = progress.done === true || !!progress.error;
          if (finished) {
            // 结束/失败立即冲刷，避免最终状态、错误 toast 与版本列表刷新被合批延迟。
            if (runtimeProgressTimer != null) {
              window.clearTimeout(runtimeProgressTimer);
              runtimeProgressTimer = undefined;
            }
            flushRuntimeProgress();
            // npm 安装会逐行推送进度：若每条都 invoke runtime_status，会形成 IPC 风暴并
            // 让整棵设置树高频重渲染，表现为按钮/关闭点不动、像进程假死。进度文本已由
            // 合批的 patch/setUpdateProgress 实时更新，这里只在结束或失败时同步一次状态。
            void refreshRuntime();
          } else if (runtimeProgressTimer == null) {
            runtimeProgressTimer = window.setTimeout(flushRuntimeProgress, 120);
          }
        });
        const unsubOpenSettings = await listen("open-settings", () => patch({ settingsOpen: true }));
        const unsubZoomIn = await listen("zoom-in", () =>
          applyZoom(stateRef.current.zoom + ZOOM_STEP, { announce: true }),
        );
        const unsubZoomOut = await listen("zoom-out", () =>
          applyZoom(stateRef.current.zoom - ZOOM_STEP, { announce: true }),
        );
        const unsubZoomReset = await listen("zoom-reset", () =>
          applyZoom(DEFAULT_ZOOM, { announce: true }),
        );
        const unsubCheckApp = await listen("check-app-update", () => {
          patch({ settingsOpen: true, settingsTab: "updates" });
          void checkAppUpdate(true);
        });
        const unsubCheckDsh = await listen("check-dsh-update", () => {
          patch({ settingsOpen: true, settingsTab: "updates" });
          void checkDshUpdate(false, true);
        });
        const unsubOpenLogs = await listen("open-logs", () => openLogs());
        const unsubOpenRecipes = await listen("open-recipes", () => openRecipes());
        const unsubOpenPlugins = await listen("open-plugins", () => openPlugins());
        const unsubOpenCapability = await listen("open-capability", () => openCapabilityAnalytics());
        const unsubOpenMarket = await listen("open-market", () => openMarket());
        const unsubRecipeProgress = await listen(
          "recipe-import-progress",
          (event: { payload: RecipeImportProgress }) => {
            const progress = event.payload;
            if (!progress || !progress.profile) return;
            const existing = stateRef.current.recipeProgress[progress.profile] || [];
            const next = existing.slice();
            next[progress.index] = progress.plugin;
            patch({
              recipeProgress: {
                ...stateRef.current.recipeProgress,
                [progress.profile]: next,
              },
            });
          },
        );
        const unsubStart = await listen("start-harness", () => startHarness());
        const unsubRestart = await listen("restart-harness", () => restartHarness());
        const unsubStop = await listen("stop-harness", () => stopHarness());
        const unsubRefresh = await listen("refresh-status", () =>
          Promise.all([refreshStatus(), refreshRuntime()]),
        );
        const unsubUpdateProgress = await listen("update-progress", (event: { payload: unknown }) => {
          const progress = (event.payload as { done?: boolean; message?: string; fraction?: number; error?: string }) || {};
          setUpdateProgress({
            title: t("update.app.title"),
            message: progress.message ?? "",
            fraction: progress.fraction,
            done: progress.done === true,
            error: progress.error,
          });
          if (progress.error) setToast(progress.error, true);
          else if (progress.done && progress.message) setToast(progress.message);
          if (progress.message && stateRef.current.settingsTab === "updates") {
            // app update status text handled by checkAppUpdate render
          }
        });
        const unsubHidden = await listen("window-hidden", () => {
          rememberColorScheme();
          patch({ windowHidden: true, windowFocused: false });
          cancelUnfocusUnload();
          pauseStatusPolling();
          if (stateRef.current.memorySaver) unloadHarnessFrame();
        });
        const unsubShown = await listen("window-shown", () => {
          patch({ windowHidden: false, windowFocused: true });
          resumeStatusPolling();
          restoreHarnessFrame();
        });
        const unsubUnfocused = await listen("window-unfocused", () => {
          patch({ windowFocused: false });
          scheduleUnfocusUnload();
        });
        const unsubFocused = await listen("window-focused", () => {
          patch({ windowFocused: true });
          cancelUnfocusUnload();
          resumeStatusPolling();
          restoreHarnessFrame();
        });
        const unsubRecovered = await listen(
          "harness-recovered",
          (event: { payload: { crashes: number; safeMode: boolean } }) => {
            const { crashes, safeMode } = event.payload;
            const body = safeMode
              ? t("toast.harnessRecoveredSafeMode", { crashes })
              : t("toast.harnessRecovered", { crashes });
            void notifyUser(t("notify.appTitle"), body);
            setToast(body, false);
          },
        );
        const onCatalogOffline = (event: Event) => {
          const message = (event as CustomEvent<CatalogChangeMessage>).detail;
          if (!message) return;
          const name = message.capCode || t("catalogPush.unknownCapability");
          const title = t("catalogPush.offlineTitle");
          const body = t("catalogPush.offlineBody", { name });
          // 先记一条带结构化详情的 catalog 通知；随后 notifyUser/setToast 的
          // 相同正文会在 3 秒去重窗口内被吞掉，历史里只留这条最完整的。
          const detail: Record<string, string> = {
            [t("notification.field.capCode")]: name,
          };
          if (message.capType) detail[t("notification.field.capType")] = String(message.capType);
          if (message.version) detail[t("notification.field.version")] = message.version;
          if (message.eventTime) {
            detail[t("notification.field.eventTime")] = new Date(message.eventTime).toLocaleString();
          }
          pushNotification({ title, body, category: "catalog", detail });
          void notifyUser(title, body);
          setToast(body);
        };
        window.addEventListener(CATALOG_OFFLINE_EVENT, onCatalogOffline);
        unlisteners = [
          unsub,
          unsubRuntime,
          unsubOpenSettings,
          unsubZoomIn,
          unsubZoomOut,
          unsubZoomReset,
          unsubCheckApp,
          unsubCheckDsh,
          unsubOpenLogs,
          unsubOpenRecipes,
          unsubOpenCapability,
          unsubRecipeProgress,
          unsubStart,
          unsubRestart,
          unsubStop,
          unsubRefresh,
          unsubUpdateProgress,
          unsubHidden,
          unsubShown,
          unsubUnfocused,
          unsubFocused,
          unsubRecovered,
          () => window.removeEventListener(CATALOG_OFFLINE_EVENT, onCatalogOffline),
        ];
      };
      void register();
    }

    void setup();

    return () => {
      cancelled = true;
      if (runtimeProgressTimer != null) window.clearTimeout(runtimeProgressTimer);
      for (const u of unlisteners) u();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // Initial startup sequence.
  useEffect(() => {
    let mounted = true;
    async function initialize() {
      watchColorScheme(() => applyColorScheme());
      rememberColorScheme();
      await applyZoom(stateRef.current.zoom, { persist: false });
      document.documentElement.lang = stateRef.current.lang === "zh" ? "zh-CN" : "en";
      await call("set_memory_saver", { enabled: stateRef.current.memorySaver }).catch((error) => {
        setToast(errorMessage(error), true);
      });
      await Promise.all([refreshStatus(), refreshRuntime(), loadLogs()]);
      await loadAppVersion();
      await loadUpdateSource();
      // 代理配置的权威值在后端 proxy.json：读回来让设置页显示真实设置。
      await refreshProxyConfig();
      // npm 仓库顺序同理（npm.json），首帧用的是内置默认口径。
      await refreshNpmRegistries();
      // 运行时来源偏好的权威值在后端 runtime-preference.json，这里拉取对齐，
      // 避免 localStorage 兜底值与后端不一致导致启动页来源显示错误。
      try {
        const pref = (await call("get_runtime_preference")) as {
          mode?: RuntimeMode;
          auto_fallback_on_broken?: boolean;
          auto_fallback_on_hang?: boolean;
          retry_on_startup_hang?: boolean;
        };
        const runtimeMode = normalizeRuntimeMode(pref?.mode);
        patch({
          runtimeMode,
          autoFallbackOnBroken: pref?.auto_fallback_on_broken ?? true,
          autoFallbackOnHang: pref?.auto_fallback_on_hang ?? true,
          retryOnStartupHang: pref?.retry_on_startup_hang ?? true,
        });
        localStorage.setItem("runtimeMode", runtimeMode);
      } catch {
        /* 后端不可用时保留 localStorage 兜底值，不阻塞启动 */
      }
      await syncNotificationPrefs();
      await call("set_language", { language: stateRef.current.lang }).catch(() => {});
      await refreshProfiles();
      // 把本地保存的普通模式 profile 下发给后端：后端只在进程内存里存 active_profile，
      // 不下发的话每次启动 Harness 都会退回内置 web 基线，界面里选的 profile 形同虚设
      // （界面显示 wall、实际跑的是 web）。
      await call("set_active_profile", { name: stateRef.current.plainProfile }).catch(() => {});
      // 工作台状态在后端进程内存里，启动时拉一次对齐前端：面板与胶囊共用这份状态。
      await refreshActiveWorkspace();
      if (mounted) timers.current.catalogSyncStop = startCatalogSync();

      const s = stateRef.current;
      if (s.status?.running) {
        // 启动时后端可能已经在冷启动 dsh：running 但未就绪时仍显示「启动中」，等刷新轮询就绪。
        patch({ phase: s.status.ready === false ? "starting" : "running" });
      } else {
        await startHarness();
      }

      if (!s.memorySaver) {
        // dock visibility handled below
      }
      await call("set_dock_visibility", { visible: false }).catch((error) => setToast(errorMessage(error), true));
      const variant = localStorage.getItem(DOCK_ICON_VARIANT_STORAGE_KEY) === "black" ? "black" : "blue";
      await call("set_dock_icon_variant", { variant }).catch((error) => setToast(errorMessage(error), true));
      await call("set_launch_at_login", { enabled: boolPref("launchAtLogin", false) }).catch(() => {});
      if (boolPref("autoCheckForUpdates", true)) await checkAppUpdate(false);
      if (boolPref("autoCheckHarnessUpdates", true)) await checkDshUpdate(false, false);
      scheduleAutomaticUpdateChecks();
      timers.current.recycleTimer = window.setInterval(checkPageRecycle, PAGE_RECYCLE_CHECK_MS);
      resumeStatusPolling();
    }
    void initialize();
    return () => {
      mounted = false;
      timers.current.catalogSyncStop?.();
      timers.current.catalogSyncStop = null;
      if (timers.current.statusInterval) window.clearInterval(timers.current.statusInterval);
      if (timers.current.recycleTimer) window.clearInterval(timers.current.recycleTimer);
      if (timers.current.automaticUpdateTimer) {
        window.clearTimeout(timers.current.automaticUpdateTimer);
        window.clearInterval(timers.current.automaticUpdateTimer);
      }
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const value: StoreContextValue = {
    state,
    t,
    call,
    startHarness,
    restartHarness,
    stopHarness,
    installRuntime,
    checkAppUpdate,
    installAppUpdate,
    setUpdateSourceProvider,
    setUpdateSourceMirror,
    checkDshUpdate,
    installDshUpdate,
    refreshStatus,
    refreshRuntime,
    loadLogs,
    setLanguage,
    toggleDockIcon,
    toggleDockIconVariant,
    toggleLaunchAtLogin,
    toggleRestoreLastWindow,
    syncNotificationPrefs,
    notifyUser,
    pushNotification,
    markNotificationRead,
    markAllNotificationsRead,
    clearNotifications,
    openNotificationCenter,
    closeNotificationCenter,
    openRuntimeDirectory,
    openLogsDirectory,
    selectSettingsTab,
    openLogs,
    openRecipes,
    openCapabilityAnalytics,
    openMarket,
    selectPluginCenterTab,
    installPlugin,
    searchNpmPackages,
    downloadNpmPackage,
    installNpmPlugin,
    downloadPlugin,
    uploadLocalCapability,
    downloadLocalCapability,
    listLocalCapabilities,
    installLocalSkillPackage,
    installLocalPluginFromFile,
    installLocalSkillFromFiles,
    installSharedLocalCapability,
    removeLocalSkill,
    importRecipe,
    closePanels,
    openFeedback,
    openCompatFixes,
    clearLogs,
    closeOnboarding,
    replayOnboarding,
    setMemorySaver,
    setMemorySaverUnfocus,
    setMemorySaverRecycle,
    setSafeMode,
    setRuntimeMode,
    setAutoFallbackOnBroken,
    setAutoFallbackOnHang,
    setRetryOnStartupHang,
    refreshDshVersions,
    setActiveDshVersion,
    removeDshVersion,
    installDshVersion,
    refreshSystemDshVersions,
    addSystemDshPath,
    removeSystemDshPath,
    fetchDshVersionOptions,
    installSystemDshToDir,
    cancelInstallSystemDsh,
    selectDshRuntime,
    saveProxyConfig,
    saveNpmRegistries,
    resetNpmRegistries,
    refreshProxyConfig,
    profiles: state.profiles,
    activeProfile: state.activeProfile,
    plainProfile: state.plainProfile,
    setActiveProfile,
    applyWorkspaceProfile,
    activeWorkspace: state.activeWorkspace,
    refreshActiveWorkspace,
    setActiveWorkspace,
    workspaces: state.workspaces,
    workspacesLoading: state.workspacesLoading,
    workspacesError: state.workspacesError,
    refreshWorkspaces,
    setWorkspaceDisabledPluginIds,
    reportCapabilitySnapshot,
    listInstallHistory,
    clearInstallHistory,
    refreshProfiles,
    setNotifyEnabled,
    setNotifyTask,
    setNotifyInteraction,
    setAutoCheckApp,
    setAutoCheckDsh,
    setAutoInstallDsh,
    setAutoCheckInterval,
    applyZoom,
    showUpdatesPanel,
    unloadHarnessFrame,
    restoreHarnessFrame,
    bindFrameZoomShortcuts,
    exportConfig,
    listBackups,
    importConfig,
    backupDirPath,
    configSyncUpload,
    configSyncDownload,
    fetchDeviceId,
    openPlugins,
    listProfilePlugins,
    listInstalledSkills,
    uninstallPlugin,
    deleteProfile,
  };

  return <StoreContext.Provider value={value}>{children}</StoreContext.Provider>;
}
