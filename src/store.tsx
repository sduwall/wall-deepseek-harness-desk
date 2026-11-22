import React, {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { invoke, listen, webview } from "./lib/tauri";
import { getVersion } from "@tauri-apps/api/app";
import { makeTranslator, resolveLang } from "./lib/i18n";
import { storedLanguagePreference, LANG_PREF_STORAGE_KEY } from "./i18n.js";
import { applyColorScheme, watchColorScheme, rememberColorScheme } from "./lib/theme";
import { DEFAULT_ZOOM, ZOOM_STEP, clampZoom, zoomFromShortcut } from "./zoom.js";
import { notificationPrefsPayload } from "./notification-prefs.js";
import { shouldShowAppUpdateBanner } from "./update-banner.js";
import { configSyncUpload as apiConfigSyncUpload, configSyncDownload as apiConfigSyncDownload, getDeviceId as apiGetDeviceId } from "./lib/configSyncApi";
import { CATALOG_OFFLINE_EVENT, startCatalogSync, type CatalogChangeMessage } from "./lib/catalogSync";
import { clientAccessQuery } from "./lib/marketApi";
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
  RuntimeStatus,
  ToastView,
  UpdateKind,
  UpdateSourceView,
  RecipeImportResult,
  RecipeImportProgress,
  PluginInstallStatus,
  ProfilePlugins,
  InstalledSkills,
  InstallOutcome,
} from "./types";

const ZOOM_STORAGE_KEY = "uiZoom";
const DOCK_ICON_VARIANT_STORAGE_KEY = "dockIconVariant";
const THEME_STORAGE_KEY = "windowTheme";
const ONBOARDING_STORAGE_KEY = "onboardingSeen";
const NOTIFICATIONS_STORAGE_KEY = "notificationCenter";
const NOTIFICATIONS_MAX = 200; // 历史通知最多保留条数，避免 localStorage 无限增长

// A6 跨设备继续：导出/导入时迁移的应用偏好键（均为 localStorage 键名）。
const EXPORT_PREFS_KEYS = [
  "activeProfile",
  THEME_STORAGE_KEY,
  LANG_PREF_STORAGE_KEY,
  "safeMode",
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

interface StoreState {
  phase: Phase;
  status: HarnessStatus | null;
  runtime: RuntimeStatus | null;
  logs: HarnessLog[];
  busy: boolean;
  busyOperation: BusyOperation;
  frameUrl: string;
  framePid: number | null;
  frameUnloaded: boolean;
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
  recipesOpen: boolean;
  pluginCenterOpen: boolean;
  pluginCenterTab: "installed" | "market";
  capabilityOpen: boolean;
  safeMode: boolean;
  onboardingOpen: boolean;
  recipeProgress: Record<string, PluginInstallStatus[]>;
  profiles: string[];
  activeProfile: string;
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
    runtime: null,
    logs: [],
    busy: false,
    busyOperation: null,
    frameUrl: "",
    framePid: null,
    frameUnloaded: false,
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
    recipesOpen: false,
    pluginCenterOpen: false,
    pluginCenterTab: "installed",
    capabilityOpen: false,
    safeMode: boolPref("safeMode", false),
    onboardingOpen: localStorage.getItem(ONBOARDING_STORAGE_KEY) !== "true",
    recipeProgress: {},
    profiles: ["web"],
    activeProfile: localStorage.getItem("activeProfile") || "web",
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
  restartHarness: () => Promise<void>;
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
  /** 切换插件中心的 tab，两个 tab 共享同一份已装插件列表。 */
  selectPluginCenterTab: (tab: "installed" | "market") => void;
  installPlugin: (profile: string, spec: string, capCode: string) => Promise<InstallOutcome>;
  /** 从云端分发中枢下载插件 .tgz 到本机缓存目录，返回本地绝对路径（供 file: 安装）。 */
  downloadPlugin: (capCode: string, version: string, capType?: string) => Promise<string>;
  importRecipe: (name: string, bundles: string[]) => Promise<RecipeImportResult>;
  closePanels: () => void;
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
  profiles: string[];
  activeProfile: string;
  setActiveProfile: (name: string) => void;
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
  listInstalledSkills: () => Promise<InstalledSkills>;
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
    catalogSyncStop: null as (() => void) | null,
    lastInteractionAt: Date.now(),
    lastRecycleAt: 0,
  });

  const patch = (partial: Partial<StoreState>) =>
    setState((prev) => ({ ...prev, ...partial }));

  const t = makeTranslator(state.lang);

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
  // 这里用 ref 读取最新翻译函数，使 call 的身份在整个生命周期内保持不变。
  const translatorRef = useRef(t);
  translatorRef.current = t;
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
  }): void {
    const { title, body } = input;
    if (!body) return;
    const now = Date.now();
    const current = notificationsRef.current;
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
    };
    updateNotifications([item, ...current]);
  }

  function markNotificationRead(id: string): void {
    updateNotifications(
      notificationsRef.current.map((n) => (n.id === id ? { ...n, read: true } : n)),
    );
  }

  function markAllNotificationsRead(): void {
    updateNotifications(notificationsRef.current.map((n) => (n.read ? n : { ...n, read: true })));
  }

  function clearNotifications(): void {
    updateNotifications([]);
  }

  function openNotificationCenter(): void {
    patch({
      notificationCenterOpen: true,
      logsOpen: false,
      settingsOpen: false,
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
    patch({ logsOpen: false, settingsOpen: false, recipesOpen: false, pluginCenterOpen: false, capabilityOpen: false });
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
    patch({ logsOpen: true, settingsTab: stateRef.current.settingsTab });
    void loadLogs();
  }

  function openRecipes(): void {
    patch({ recipesOpen: true });
  }

  // C3 能力生态分析：打开分析看板面板。
  function openCapabilityAnalytics(): void {
    patch({ capabilityOpen: true });
  }

  // 插件中心：原「插件管理」与「插件市场」融合为一个面板，两个 tab 共享已装列表。
  // 保留 openMarket / openPlugins 两个旧入口，分别定位到对应 tab。
  function openMarket(): void {
    patch({ pluginCenterOpen: true, pluginCenterTab: "market" });
  }

  function selectPluginCenterTab(tab: "installed" | "market"): void {
    patch({ pluginCenterOpen: true, pluginCenterTab: tab });
  }

  // C3 收尾：把市场目录项安装到指定 profile（底层 dsh plugin --profile <name> add <spec>）。
  //
  // `spec` 是真实的 pnpm 依赖规格（npm 包名 / git+URL#path:子目录 / file:本地路径），
  // 不是能力码——能力码在 npm 上并不存在，直接拿去 add 必然 404。`capCode` 仅用于安装事件上报。
  // 返回结构化结果（而非抛错），让面板能内联展示失败原因。
  async function installPlugin(
    profile: string,
    spec: string,
    capCode: string
  ): Promise<InstallOutcome> {
    return (await call("install_plugin", { name: profile, spec, capCode })) as InstallOutcome;
  }

  // 自研市场：从管控端分发中枢下载插件包到本机缓存，返回本地绝对路径。
  // 仅当目录项 installMethod === "server" 时调用，随后以 file:<path> 交给 installPlugin。
  async function downloadPlugin(capCode: string, version: string, capType = "PLUGIN"): Promise<string> {
    // V24：下载时上报与目录查询同一份客户端上下文，供服务端二次校验访问条件。
    const access = Object.fromEntries(await clientAccessQuery());
    return (await call("download_plugin", { capCode, version, capType, ...access })) as string;
  }

  async function importRecipe(name: string, bundles: string[]): Promise<RecipeImportResult> {
    try {
      const result = (await call("import_recipe", { name, bundles })) as RecipeImportResult;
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
    try {
      const logs = (await call("harness_logs")) as HarnessLog[];
      patch({ logs: Array.isArray(logs) ? logs : [] });
    } catch {
      patch({ logs: [] });
    }
  }

  function appendLog(log: HarnessLog): void {
    setState((prev) => {
      const logs = [...prev.logs, log];
      if (logs.length > 500) logs.shift();
      return { ...prev, logs };
    });
  }

  async function clearLogs(): Promise<void> {
    try {
      await call("clear_harness_logs");
    } catch (error) {
      setToast(errorMessage(error), true);
      return;
    }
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
    if (!status?.running || !status.url) {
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
        if (stateRef.current.busy &&
            (stateRef.current.busyOperation === "start")) {
          patch({ status });
          return;
        }
        patch({ status, phase: "running" });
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

  async function startHarness(): Promise<void> {
    const s = stateRef.current;
    if (s.busy || s.status?.running) return;
    patch({ phase: "starting", busy: true, busyOperation: "start", status: { running: false } });
    try {
      if (!s.runtime?.available) {
        const runtime = (await call("install_runtime")) as RuntimeStatus;
        patch({ runtime });
      }
      await call("set_safe_mode", { enabled: s.safeMode }).catch(() => {});
      const status = (await call("start_harness")) as HarnessStatus;
      if (!status.running) throw new Error(status.error || t("startup.failedToStart"));
      patch({ status, phase: "running" });
      setToast(t("toast.harnessStarted"));
      void notifyUser(t("notify.appTitle"), t("toast.harnessStarted"));
    } catch (error) {
      patch({
        status: { running: false, error: errorMessage(error) },
        phase: "error",
      });
      setToast(errorMessage(error), true);
    } finally {
      patch({ busy: false, busyOperation: null });
      await loadLogs();
      await refreshRuntime();
      await refreshStatus();
    }
  }

  async function restartHarness(): Promise<void> {
    const s = stateRef.current;
    if (s.busy) return;
    patch({ phase: "starting", busy: true, busyOperation: "start", status: { running: false } });
    try {
      await call("set_safe_mode", { enabled: s.safeMode }).catch(() => {});
      const status = (await call("restart_harness")) as HarnessStatus;
      if (!status.running) throw new Error(status.error || t("startup.failedToStart"));
      patch({ status, phase: "running" });
      setToast(t("toast.harnessRestarted"));
      void notifyUser(t("notify.appTitle"), t("toast.harnessRestarted"));
    } catch (error) {
      patch({ status: { running: false, error: errorMessage(error) }, phase: "error" });
      setToast(errorMessage(error), true);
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
    patch({ busy: true, busyOperation: "runtime-install" });
    setState((prev) => ({ ...prev, runtime: prev.runtime ? { ...prev.runtime, installing: true } : prev.runtime }));
    try {
      const runtime = (await call("install_runtime")) as RuntimeStatus;
      patch({ runtime });
      setToast(t("toast.runtimeInstalled"));
    } catch (error) {
      setState((prev) => ({
        ...prev,
        runtime: prev.runtime
          ? { ...prev.runtime, installing: false, message: errorMessage(error) }
          : prev.runtime,
      }));
      setToast(errorMessage(error), true);
    } finally {
      patch({ busy: false, busyOperation: null });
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
      setToast(message, true);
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
      setToast(message, true);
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
      if (s.autoCheckApp) await checkAppUpdate(false);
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

  function setActiveProfile(name: string): void {
    patch({ activeProfile: name });
    localStorage.setItem("activeProfile", name);
    void call("set_active_profile", { name }).catch((error) => setToast(errorMessage(error), true));
  }

  // A6 跨设备继续：把当前应用偏好收集并交给 Rust 导出到备份目录，结果以 toast 反馈。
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
  async function listBackups(): Promise<string[]> {
    return (await call("list_backups")) as string[];
  }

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

  // C3 能力快照：dsh 技能不依赖 profile，读取 <dshHome>/skills 全局目录。
  async function listInstalledSkills(): Promise<InstalledSkills> {
    return (await call("list_installed_skills")) as InstalledSkills;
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
    if (prefs["activeProfile"]) setActiveProfile(prefs["activeProfile"] as string);
    if (prefs["safeMode"] !== undefined) setSafeMode(prefs["safeMode"] === "true");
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
  async function fetchDeviceId(): Promise<string> {
    try {
      return await apiGetDeviceId();
    } catch {
      return "";
    }
  }

  async function refreshProfiles(): Promise<void> {
    try {
      const list = (await call("list_profiles")) as string[];
      console.log("[refreshProfiles] list_profiles returned:", list);
      if (Array.isArray(list) && list.length > 0) {
        patch({ profiles: list });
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

  function bindFrameZoomShortcuts(frameWindow: Window | null): void {
    try {
      frameWindow?.addEventListener("keydown", handleZoomShortcut as EventListener, true);
    } catch {
      // Cross-origin Harness frames do not expose their event target; the
      // native menu accelerators still handle shortcuts while the frame is focused.
    }
  }

  // ---- Effects: global wiring (run once) ----

  useEffect(() => {
    window.addEventListener("keydown", handleZoomShortcut as EventListener, true);
    const interactionHandler = () => {
      timers.current.lastInteractionAt = Date.now();
    };
    for (const eventName of INTERACTION_EVENTS) {
      window.addEventListener(eventName, interactionHandler, { capture: true, passive: true });
    }
    return () => {
      window.removeEventListener("keydown", handleZoomShortcut as EventListener, true);
      for (const eventName of INTERACTION_EVENTS) {
        window.removeEventListener(eventName, interactionHandler);
      }
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    let unlisteners: Array<() => void> = [];
    let cancelled = false;

    async function setup() {
      const register = async () => {
        const unsub = await listen("harness-output", (event: { payload: HarnessLog }) => {
          appendLog(event.payload);
        });
        const unsubRuntime = await listen("runtime-progress", (event: { payload: unknown }) => {
          const progress = (event.payload as { done?: boolean; message?: string; fraction?: number; error?: string }) || {};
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
          if (s.phase === "starting" && progress.message) {
            // surfaced via startup view re-render
          }
          if (progress.message && s.busy) {
            // dsh update status text handled by updateProgress
          }
          if (s.updateKind === "dsh") {
            setUpdateProgress({
              title: progress.error ? t("update.dsh.failed") : t("update.dsh.title"),
              message: progress.message ?? "",
              fraction: progress.fraction,
              done: progress.done === true,
              error: progress.error,
            });
            if (progress.error) setToast(progress.error, true);
          }
          void refreshRuntime();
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
      await syncNotificationPrefs();
      await call("set_language", { language: stateRef.current.lang }).catch(() => {});
      await refreshProfiles();
      if (mounted) timers.current.catalogSyncStop = startCatalogSync();

      const s = stateRef.current;
      if (s.status?.running) {
        patch({ phase: "running" });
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
    downloadPlugin,
    importRecipe,
    closePanels,
    clearLogs,
    closeOnboarding,
    replayOnboarding,
    setMemorySaver,
    setMemorySaverUnfocus,
    setMemorySaverRecycle,
    setSafeMode,
    profiles: state.profiles,
    activeProfile: state.activeProfile,
    setActiveProfile,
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
