import { useState, useEffect } from "react";
import { useHarness } from "../store";
import { formatLoginError } from "../lib/ssoErrors";
import { useSession } from "../lib/session";
import WorkspacePanel from "./WorkspacePanel";
import { GuestNotice } from "./GuestNotice";
import type { ProxyConfig, ProxyMode, RuntimeMode } from "../types";

interface CloudConfigView {
  baseUrl: string;
  token: string;
  telemetryEnabled?: boolean;
  /** 会话上报（LOGIN / HEARTBEAT / CLOSE）开关，与匿名遥测相互独立 */
  sessionReportEnabled?: boolean;
  /** 显式配置的用户 ID / 名称；空串表示走本机用户名自动采集 */
  userId?: string;
  userName?: string;
  /** 本机自动识别到的登录用户名，用于提示留空时的默认值 */
  detectedUserName?: string;
}

/** 统一身份认证（OIDC）登录态；字段与 Rust sso_get_status 保持一致（camelCase）。 */
interface SsoStatus {
  issuer: string;
  clientId: string;
  loggedIn: boolean;
  sub: string;
  userName: string;
  email: string;
  /** access_token 过期时间，毫秒 epoch */
  expiresAt: number;
  /** "account" | "guest"：访客模式下不发令牌，但会保留本页配置编辑能力。 */
  mode: "account" | "guest";
  controlPlaneReachable: boolean;
  controlPlaneError: string;
}

interface CloudStatus {
  reachable: boolean;
  authed: boolean;
  message: string;
  latestVersion: string | null;
}

interface ReleaseNote {
  id: number;
  version: string;
  title: string;
  releaseDate: string | null;
  status: string;
  latest: boolean;
  newFlag: boolean;
  contentMd: string;
  contentHtml: string;
}

const TABS = [
  { id: "general", labelKey: "tabs.general", glyph: "M10 2.7v2M10 15.3v2M17.3 10h-2M4.7 10h-2M15.15 4.85l-1.4 1.4M6.25 13.75l-1.4 1.4M15.15 15.15l-1.4-1.4M6.25 6.25l-1.4-1.4" },
  { id: "updates", labelKey: "tabs.updates", glyph: "M15.9 7.2A6.4 6.4 0 0 0 4.4 5.1L3 6.5M3 3.6v2.9h2.9M4.1 12.8a6.4 6.4 0 0 0 11.5 2.1l1.4-1.4M17 16.4v-2.9h-2.9" },
  { id: "harness", labelKey: "tabs.harness", glyph: "M3.2 3.2h13.6v13.6H3.2zM8 7.4l4.7 2.6L8 12.6z" },
  { id: "profiles", labelKey: "tabs.profiles", glyph: "M12 2l-8 4 8 4 8-4-8-4zM4 10l8 4 8-4M4 14l8 4 8-4" },
  { id: "workspaces", labelKey: "tabs.workspaces", glyph: "M3 4h7v6H3zM11 4h6v3h-6zM11 9h6v7h-6zM3 12h7v4H3z" },
  { id: "cloud", labelKey: "tabs.cloud", glyph: "M7 16a4 4 0 0 1-.8-7.9A5 5 0 0 1 16 7.5 3.5 3.5 0 0 1 15.5 16H7z" },
  { id: "observability", labelKey: "tabs.observability", glyph: "M3 17.5 7.5 11l3 3L14 8l3 4.5M3.5 3.5h13v13h-13z" },
  { id: "advanced", labelKey: "tabs.advanced", glyph: "M3.2 5.2h13.6M3.2 10h13.6M3.2 14.8h13.6" },
  { id: "about", labelKey: "tabs.about", glyph: "M10 10m-7 0a7 7 0M10 9.1v4.2M10 6.5h.01" },
] as const;

/**
 * dsh 来源标签（内置 / 系统 PATH / DSH_BIN）。
 *
 * 更新页的「当前版本」取的是**当前生效**的 dsh 版本，它可能是系统 PATH 里那份。
 * 如果把版本号直接摆在「内置 dsh」标题下而不标来源，用户会以为自己装的是内置 dsh
 * （截图里就出现过：标题写着内置，版本却是系统 dsh 的 0.2.2-rc.5）。
 */
function dshSourceTag(source: string | undefined, en: boolean): string {
  if (source === "bundled") return en ? "bundled" : "内置";
  if (source === "system") return en ? "system PATH" : "系统 PATH";
  if (source === "custom") return "DSH_BIN";
  return "";
}

function TabButton({ id, labelKey, glyph }: (typeof TABS)[number]) {
  const { state, t, selectSettingsTab } = useHarness();
  const active = state.settingsTab === id;
  return (
    <button
      className={`settings-tab${active ? " active" : ""}`}
      data-settings-tab={id}
      role="tab"
      aria-selected={active ? "true" : "false"}
      onClick={() => selectSettingsTab(id)}
    >
      <svg className="settings-tab-glyph" viewBox="0 0 20 20" aria-hidden="true" focusable="false">
        <path d={glyph} />
      </svg>
      <span>{t(labelKey)}</span>
    </button>
  );
}

function GeneralTab() {
  const { state, t, toggleLaunchAtLogin, toggleRestoreLastWindow, toggleDockIcon, toggleDockIconVariant, setLanguage, replayOnboarding, exportConfig, listBackups, importConfig, backupDirPath } =
    useHarness();
  const [backupFiles, setBackupFiles] = useState<string[]>([]);
  const [selectedFile, setSelectedFile] = useState<string>("");
  const [backupDir, setBackupDir] = useState<string>("");
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    void (async () => {
      try {
        setBackupFiles(await listBackups());
      } catch {
        /* 备份目录可能为空或尚未创建，忽略 */
      }
    })();
  }, [listBackups]);

  // 备份目录的绝对路径在会话内不变，只在挂载时取一次，避免随 provider 重渲染反复调用。
  useEffect(() => {
    void (async () => {
      try {
        setBackupDir(await backupDirPath());
      } catch {
        /* 取不到绝对路径时不展示该行，忽略 */
      }
    })();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  async function handleExport(): Promise<void> {
    setBusy(true);
    try {
      await exportConfig();
    } finally {
      setBusy(false);
    }
  }

  async function handleImport(): Promise<void> {
    if (!selectedFile) return;
    setBusy(true);
    try {
      await importConfig(selectedFile);
      setBackupFiles(await listBackups());
    } finally {
      setBusy(false);
    }
  }

  return (
    <section className="settings-page" data-settings-page="general" role="tabpanel">
      <div className="settings-list">
        <div className="settings-section-heading">{t("general.section.startup")}</div>
        <div className="settings-group">
          <label className="setting-row">
            <span>
              <strong>{t("general.launchAtLogin")}</strong>
              <small>{t("general.launchAtLoginDesc")}</small>
            </span>
            <input
              type="checkbox"
              id="launch-at-login-toggle"
              checked={state.launchAtLogin}
              onChange={(e) => void toggleLaunchAtLogin(e.target.checked)}
            />
          </label>
          <label className="setting-row">
            <span>
              <strong>{t("general.restoreWindow")}</strong>
              <small>{t("general.restoreWindowDesc")}</small>
            </span>
            <input
              type="checkbox"
              id="restore-last-window-toggle"
              checked={state.restoreLastWindow}
              onChange={(e) => toggleRestoreLastWindow(e.target.checked)}
            />
          </label>
          <label className="setting-row">
            <span>
              <strong>{t("general.dockIcon")}</strong>
              <small>{t("general.dockIconDesc")}</small>
            </span>
            <input
              type="checkbox"
              id="dock-icon-toggle"
              checked={state.showDockIcon}
              onChange={(e) => void toggleDockIcon(e.target.checked)}
            />
          </label>
          <label className="setting-row">
            <span>
              <strong>{t("general.dockIconVariant")}</strong>
              <small>{t("general.dockIconVariantDesc")}</small>
            </span>
            <select
              id="dock-icon-variant-select"
              value={state.dockIconVariant}
              onChange={(e) => void toggleDockIconVariant(e.target.value === "black" ? "black" : "blue")}
            >
              <option value="blue">{t("general.dockIconBlue")}</option>
              <option value="black">{t("general.dockIconBlack")}</option>
            </select>
          </label>
          <label className="setting-row">
            <span>
              <strong>{t("general.language")}</strong>
              <small>{t("general.languageDesc")}</small>
            </span>
            <select id="language-select" value={state.langPref} onChange={(e) => void setLanguage(e.target.value)}>
              <option value="auto">{t("lang.auto")}</option>
              <option value="zh">{t("lang.zh")}</option>
              <option value="en">{t("lang.en")}</option>
            </select>
          </label>
          <label className="setting-row">
            <span>
              <strong>{t("settings.rewatchOnboarding")}</strong>
              <small>{t("settings.rewatchOnboardingDesc")}</small>
            </span>
            <button className="toolbar-button" id="rewatch-onboarding-button" onClick={() => void replayOnboarding()}>
              {t("settings.rewatchOnboarding")}
            </button>
          </label>
        </div>
        <p className="setting-note">{t("general.note")}</p>

        <div className="settings-section-heading">{t("crossdevice.title")}</div>
        <p className="setting-note">{t("crossdevice.desc")}</p>
        <div className="settings-group">
          <div className="setting-row">
            <span>
              <strong>{t("crossdevice.export")}</strong>
              <small>{t("crossdevice.exportDesc")}</small>
              {backupDir ? (
                <small className="backup-path">{t("crossdevice.backupLocation", { path: backupDir })}</small>
              ) : null}
            </span>
            <button className="toolbar-button" id="export-config-button" disabled={busy} onClick={() => void handleExport()}>
              {t("crossdevice.export")}
            </button>
          </div>
          <div className="setting-row">
            <span>
              <strong>{t("crossdevice.import")}</strong>
              <small>{t("crossdevice.importDesc")}</small>
            </span>
            <span className="setting-row-inline">
              <select id="backup-file-select" value={selectedFile} onChange={(e) => setSelectedFile(e.target.value)}>
                <option value="">{t("crossdevice.selectFile")}</option>
                {backupFiles.map((f) => (
                  <option key={f} value={f}>
                    {f}
                  </option>
                ))}
              </select>
              <button className="toolbar-button" id="import-config-button" disabled={busy || !selectedFile} onClick={() => void handleImport()}>
                {t("crossdevice.import")}
              </button>
            </span>
          </div>
          {backupFiles.length === 0 ? <p className="setting-note">{t("crossdevice.noBackup")}</p> : null}
        </div>
      </div>
    </section>
  );
}

/**
 * 更新/安装进度卡片。
 *
 * `scope` 决定它跟着哪条链路出现：app 更新放在页面顶部；dsh 相关的（更新内置
 * dsh、安装内置 dsh）贴在 dsh 区块里、紧挨安装按钮。之前统一钉在页面最顶部，
 * 安装内置 dsh 的进度出现在离按钮很远的地方，用户会以为「点了没反应」。
 */
function UpdateProgressCard({ scope }: { scope: "app" | "dsh" }) {
  const { state, t } = useHarness();
  const p = state.updateProgress;
  if (!p) return null;
  const visible = scope === "app" ? state.updateKind === "app" : state.updateKind === "dsh";
  if (!visible) return null;
  const percent = Math.round(p.fraction * 100);
  return (
    <div className="update-progress" id="update-progress-card" role="status" aria-live="polite">
      <div className="update-progress-heading">
        <strong>{p.title}</strong>
        <span>{p.error ? t("update.progress.failed") : `${percent}%`}</span>
      </div>
      <span title={p.message}>{p.message}</span>
      <progress id="update-progress-bar" max={1} value={p.fraction} aria-label={t("update.progress.label")} />
    </div>
  );
}

function UpdatesTab() {
  const { state, t, call, checkAppUpdate, installAppUpdate, checkDshUpdate, installDshUpdate, installRuntime, setUpdateSourceProvider, setUpdateSourceMirror, setAutoCheckApp, setAutoCheckDsh, setAutoInstallDsh, setAutoCheckInterval } =
    useHarness();
  const app = state.appUpdate;
  const updateSourceLabel = app?.source === "cloud"
    ? t("updates.source.cloud")
    : app?.source === "release"
      ? t("updates.source.release")
      : t("updates.source.none");
  const dsh = state.dshUpdate;
  // 「当前版本」取的是当前生效的 dsh，来源可能是系统 PATH / DSH_BIN —— 必须标出来，
  // 否则用户会把系统 dsh 的版本当成内置版本。
  const en = state.lang === "en";
  const runtimeSource = state.runtime?.source;
  const sourceTag = dshSourceTag(runtimeSource, en);
  const effectiveVersion = dsh?.current_version || state.runtime?.version || "";
  const usingNonBundled = state.runtime?.available === true && runtimeSource !== "bundled";
  // 内置 dsh 是否已装，看 bundled_version 而不是 source：只有系统 dsh 时 source 是
  // system，但内置其实没装，安装入口不能跟着消失（此前高级页就是这么消失的）。
  const bundledVersion = state.runtime?.bundled_version || "";
  const bundledInstalled = bundledVersion !== "";
  const installingBundled = state.runtime?.installing === true || state.busyOperation === "runtime-install";
  const appAvailable = app?.available === true;
  const dshAvailable = dsh?.available === true;
  const source = state.updateSource;
  const [mirrorDraft, setMirrorDraft] = useState(source?.mirror ?? "");
  useEffect(() => {
    setMirrorDraft(source?.mirror ?? "");
  }, [source?.mirror]);
  const [cloudRelease, setCloudRelease] = useState<ReleaseNote | null>(null);
  const [cloudReleaseErr, setCloudReleaseErr] = useState<string | null>(null);
  // 发布说明来自管控端：访客模式下没有身份，先在 UI 层挡掉，
  // 否则用户看到的是一条被包装成「加载失败」的噪音（之前还被卡片裁掉一半）。
  const session = useSession();
  const guest = session.mode === "guest";
  useEffect(() => {
    if (guest) {
      setCloudRelease(null);
      setCloudReleaseErr(null);
      return;
    }
    void (async () => {
      try {
        const note = (await call("cloud_release_latest")) as ReleaseNote;
        setCloudRelease(note);
        setCloudReleaseErr(null);
      } catch (error) {
        setCloudReleaseErr(String(error));
      }
    })();
  }, [call, guest]);
  return (
    <section className="settings-page" data-settings-page="updates" role="tabpanel">
      <div className="settings-list">
        <UpdateProgressCard scope="app" />
        <div className="settings-section-heading">{t("updates.section.source")}</div>
        {source ? (
          <div className="settings-group">
            <label className="setting-row">
              <span>
                <strong>{t("updates.sourceProvider")}</strong>
                <small>{t("updates.sourceProviderDesc")}</small>
              </span>
              <select
                id="update-source-provider"
                value={source.provider === "github" ? "github" : "gitee"}
                onChange={(e) => void setUpdateSourceProvider(e.target.value === "github" ? "github" : "gitee")}
              >
                <option value="gitee">{t("updates.source.gitee")}</option>
                <option value="github">{t("updates.source.github")}</option>
              </select>
            </label>
            <div className="setting-row stacked">
              <span>
                <strong>{t("updates.sourceRepo")}</strong>
                <small id="settings-update-source-repo">
                  {source.owner}/{source.repo}
                  {source.has_token ? ` · ${t("updates.sourceTokenSet")}` : ` · ${t("updates.sourceTokenMissing")}`}
                </small>
              </span>
            </div>
            <label className="setting-row">
              <span>
                <strong>{t("updates.sourceMirror")}</strong>
                <small>{t("updates.sourceMirrorDesc")}</small>
              </span>
              <span className="setting-row-inline">
                <input
                  type="text"
                  id="update-source-mirror"
                  placeholder={t("updates.sourceMirrorPlaceholder")}
                  value={mirrorDraft}
                  onChange={(e) => setMirrorDraft(e.target.value)}
                />
                <button
                  className="toolbar-button"
                  id="save-mirror-button"
                  disabled={state.busy || mirrorDraft.trim() === (source.mirror ?? "")}
                  onClick={() => void setUpdateSourceMirror(mirrorDraft)}
                >
                  {t("updates.saveMirror")}
                </button>
              </span>
            </label>
          </div>
        ) : (
          <p className="setting-note">{t("updates.sourceUnconfigured")}</p>
        )}
        <div className="settings-section-heading">{t("cloud.section.release")}</div>
        <p className="setting-note">{t("cloud.releaseDesc")}</p>
        {guest ? (
          <GuestNotice note="发布说明由 dsh-manager 管控端下发，访客模式下不加载；登录账号后自动显示最新版本说明。" />
        ) : (
          <div className="settings-group">
            {cloudReleaseErr ? (
              // 独立错误块：不用 .setting-note（它带负上边距，放在 overflow:hidden 的
              // 分组里会把首行裁掉一半），错误再长也能完整换行显示。
              <p className="cloud-release-error" id="cloud-release-error">
                {t("cloud.releaseLoadFail", { msg: cloudReleaseErr })}
              </p>
            ) : cloudRelease && cloudRelease.version ? (
              <div className="setting-row stacked cloud-release-card" id="cloud-release-card">
                <div className="cloud-release-head">
                  <strong>{cloudRelease.version}</strong>
                  {cloudRelease.latest ? <span className="profile-manage-badge">{t("cloud.releaseLatest")}</span> : null}
                  {cloudRelease.newFlag ? <span className="profile-manage-badge">{t("cloud.releaseNew")}</span> : null}
                  {cloudRelease.releaseDate ? (
                    <small>{t("cloud.releaseDate")}：{cloudRelease.releaseDate}</small>
                  ) : null}
                </div>
                {cloudRelease.title ? <div className="cloud-release-title">{cloudRelease.title}</div> : null}
                {cloudRelease.contentHtml ? (
                  <div
                    className="cloud-release-notes"
                    id="cloud-release-notes"
                    dangerouslySetInnerHTML={{ __html: cloudRelease.contentHtml }}
                  />
                ) : cloudRelease.contentMd ? (
                  <pre className="cloud-release-notes">{cloudRelease.contentMd}</pre>
                ) : null}
              </div>
            ) : (
              <p className="cloud-release-empty">{t("cloud.releaseEmpty")}</p>
            )}
          </div>
        )}
        <div className="settings-section-heading">{t("updates.section.app")}</div>
        <div className="settings-group">
          <div className="setting-row stacked update-setting-row">
            <div className="setting-info-grid">
              <span>
                <span>{t("updates.currentVersion")}</span>
                <strong>{app?.current_version || "—"}</strong>
              </span>
              <span>
                <span>{t("updates.latestVersion")}</span>
                <strong>{app?.configured !== false ? app?.latest_version || (app?.status ? "—" : t("common.notChecked")) : "—"}</strong>
              </span>
              <span>
                <span>{t("updates.status")}</span>
                <strong className="info-status" title={app?.status || undefined}>{app?.status || t("common.notChecked")}</strong>
              </span>
            </div>
            <div className="setting-actions">
              <button className="toolbar-button" id="check-app-update-button" disabled={state.busy || state.appUpdateChecking} onClick={() => void checkAppUpdate(true)}>
                {state.appUpdateChecking ? t("common.checking") : t("updates.checkApp")}
              </button>
              <button
                className="primary-button compact-button hidden"
                id="install-app-update-button"
                style={appAvailable ? undefined : { display: "none" }}
                onClick={() => void installAppUpdate()}
              >
                {t("updates.installApp")}
              </button>
              <button
                className="toolbar-button hidden"
                id="open-releases-page-button"
                style={app?.configured !== false ? undefined : { display: "none" }}
                onClick={() => void (async () => { try { await call("open_releases_page"); } catch { } })()}
              >
                {t("updates.openDownloads")}
              </button>
              <button
                className="toolbar-button hidden"
                id="open-release-page-button"
                style={app?.release_url ? undefined : { display: "none" }}
                onClick={() => void (async () => { try { await call("open_release_page", { url: app?.release_url }); } catch { } })()}
              >
                {t("updates.viewRelease")}
              </button>
            </div>
          </div>
          <label className="setting-row">
            <span>
              <strong>{t("updates.autoCheckApp")}</strong>
              <small>{t("updates.autoCheckAppDesc")}</small>
            </span>
            <input type="checkbox" id="auto-check-app-toggle" checked={state.autoCheckApp} onChange={(e) => setAutoCheckApp(e.target.checked)} />
          </label>
          <label className="setting-row">
            <span>
              <strong>{t("updates.autoCheckInterval")}</strong>
            </span>
            <select id="auto-check-interval" value={state.autoCheckInterval} onChange={(e) => setAutoCheckInterval(e.target.value)}>
              <option value="hourly">{t("updates.interval.hourly")}</option>
              <option value="daily">{t("updates.interval.daily")}</option>
              <option value="weekly">{t("updates.interval.weekly")}</option>
            </select>
          </label>
        </div>
        <p className="setting-note">
          {t("updates.sourceLabel")}：<strong>{updateSourceLabel}</strong> · {t("updates.sourceDesc")}
        </p>
        <p className="setting-note">{t("updates.note")}</p>

        <div className="settings-section-heading">{t("updates.section.dsh")}</div>
        {usingNonBundled ? (
          <p className="setting-note update-source-note" id="dsh-source-note">
            {bundledInstalled
              ? en
                ? `The active dsh comes from ${sourceTag} (${effectiveVersion || "unknown version"}); bundled dsh ${bundledVersion} is installed. Pick "Bundled dsh" under Advanced → Runtime source to switch.`
                : `当前生效的是${sourceTag}的 dsh（${effectiveVersion || "版本未知"}），内置 dsh ${bundledVersion} 已安装。到「高级 → 运行时来源」选「内置 dsh」即可切换。`
              : en
                ? `The active dsh comes from ${sourceTag || "elsewhere"} (${effectiveVersion || "unknown version"}); the bundled dsh is not installed. "Install bundled dsh" below downloads Node.js + dsh into the app's own directory — it never touches your global dsh or your PATH.`
                : `当前生效的是${sourceTag || "外部"}的 dsh（${effectiveVersion || "版本未知"}），内置 dsh 尚未安装。点下面的「安装内置 dsh」会把 Node.js + dsh 装进应用自己的目录，不改动你现在用的这一份，也不会写系统 PATH；装好后到「高级 → 运行时来源」自行选择用哪一份。`}
          </p>
        ) : null}
        <div className="settings-group">
          <div className="setting-row stacked update-setting-row">
            <div className="setting-info-grid">
              <span>
                <span>{en ? "Effective version" : "当前生效版本"}</span>
                <strong title={effectiveVersion || undefined}>{effectiveVersion || t("common.notInstalled")}</strong>
                {/* 徽标单独占一行：放在 strong 里会被 .setting-info-grid strong 的
                    nowrap + ellipsis 裁成「系统 PA…」，用户看不到全部信息。 */}
                {sourceTag ? <em className="dsh-source-tag" id="dsh-current-source">{sourceTag}</em> : null}
              </span>
              <span>
                <span>{t("updates.latestVersion")}</span>
                <strong>{dsh?.latest_version || (dsh?.status ? "—" : t("common.notChecked"))}</strong>
              </span>
              <span>
                <span>{t("updates.status")}</span>
                <strong className="info-status" title={dsh?.status || undefined}>{dsh?.status || t("common.notChecked")}</strong>
              </span>
            </div>
            <div className="setting-actions">
              {/* 内置 dsh 没装时，这里必须能一键安装：此前只有一个「检查更新」，
                  在有系统 dsh 的机器上「安装运行时」按钮也被隐藏，用户无处可点。 */}
              {!bundledInstalled ? (
                <button
                  className="primary-button compact-button"
                  id="install-bundled-dsh-button"
                  disabled={state.busy || installingBundled}
                  onClick={() => void installRuntime()}
                >
                  {installingBundled ? t("updates.installBundledDshBusy") : t("updates.installBundledDsh")}
                </button>
              ) : null}
              <button className="toolbar-button" id="check-dsh-update-button" disabled={state.busy || state.dshUpdateChecking || state.runtime?.available !== true} onClick={() => void checkDshUpdate(false, true)}>
                {state.dshUpdateChecking ? t("common.checking") : t("updates.checkDsh")}
              </button>
              <button
                className="primary-button compact-button hidden"
                id="install-dsh-update-button"
                style={dshAvailable ? undefined : { display: "none" }}
                disabled={state.busy}
                onClick={() => void installDshUpdate(false)}
              >
                {t("updates.updateDsh")}
              </button>
            </div>
          </div>
          {/* 进度紧跟按钮：点「安装内置 dsh」之后，下载 Node.js / 装 dsh 的过程
              就显示在这排按钮下方，不用回头去页面顶部找。 */}
          <UpdateProgressCard scope="dsh" />
          {/* 兼容口径写在安装按钮正下方：让「点安装前就知道会装哪个版本」成立，
              而不是等装完才发现 npm 上的最新版客户端根本不认。 */}
          <p className="dsh-compat-note" id="dsh-compat-note">
            {t("updates.dshCompatNote", {
              line: state.runtime?.bundled_compatible_line || "0.2.x",
              min: state.runtime?.bundled_compatible_min || "0.2.2-rc.5",
            })}
          </p>
          <label className="setting-row">
            <span>
              <strong>{t("updates.autoCheckDsh")}</strong>
              <small>{t("updates.autoCheckDshDesc")}</small>
            </span>
            <input type="checkbox" id="auto-check-dsh-toggle" checked={state.autoCheckDsh} onChange={(e) => setAutoCheckDsh(e.target.checked)} />
          </label>
          <label className="setting-row">
            <span>
              <strong>{t("updates.autoInstallDsh")}</strong>
              <small>{t("updates.autoInstallDshDesc")}</small>
            </span>
            <input type="checkbox" id="auto-install-dsh-toggle" checked={state.autoInstallDsh} onChange={(e) => setAutoInstallDsh(e.target.checked)} />
          </label>
        </div>
        <p className="setting-note">{t("updates.note2")}</p>
      </div>
    </section>
  );
}

function HarnessTab() {
  const { state, t, startHarness, restartHarness, stopHarness, openLogs, refreshStatus, setSafeMode } = useHarness();
  const running = state.status?.running === true;
  return (
    <section className="settings-page" data-settings-page="harness" role="tabpanel">
      <div className="settings-list">
        <div className="settings-section-heading">{t("harness.section.current")}</div>
        <div className="settings-group">
          <div className="setting-row stacked">
            <div className="setting-info-grid">
              <span>
                <span>{t("harness.status")}</span>
                <strong>{running ? t("common.running") : t("common.stopped")}</strong>
              </span>
              <span>
                <span>{t("harness.version")}</span>
                <strong>{state.runtime?.version || "—"}</strong>
                {dshSourceTag(state.runtime?.source, state.lang === "en") ? (
                  <em className="dsh-source-tag">{dshSourceTag(state.runtime?.source, state.lang === "en")}</em>
                ) : null}
              </span>
              <span>
                PID<strong>{state.status?.pid ? String(state.status.pid) : "—"}</strong>
              </span>
              <span>
                <span>{t("harness.port")}</span>
                <strong>{state.status?.port ? String(state.status.port) : "—"}</strong>
              </span>
            </div>
            <div className="setting-actions">
              <button className="primary-button compact-button" id="settings-start-harness-button" disabled={state.busy || running} onClick={() => void startHarness()}>
                {t("harness.start")}
              </button>
              <button className="toolbar-button" id="settings-restart-harness-button" disabled={state.busy || !running} onClick={() => void restartHarness()}>
                {t("harness.restart")}
              </button>
              <button className="toolbar-button" id="settings-stop-harness-button" disabled={state.busy || !running} onClick={() => void stopHarness()}>
                {t("harness.stop")}
              </button>
              <button className="toolbar-button" id="settings-open-logs-button" onClick={openLogs}>
                {t("harness.openLogs")}
              </button>
            </div>
          </div>
          <div className="setting-row stacked">
            <span>
              <strong>{t("harness.executable")}</strong>
              <small id="settings-harness-path">{state.status?.dsh_path || "—"}</small>
            </span>
            <button className="toolbar-button" id="settings-refresh-harness-button" onClick={() => void refreshStatus()}>
              {t("harness.refresh")}
            </button>
          </div>
        </div>
        <div className="settings-section-heading">{t("harness.section.safe")}</div>
        <div className="settings-group">
          <label className="setting-row">
            <span>
              <strong>{t("harness.safeMode")}</strong>
              <small>{t("harness.safeModeDesc")}</small>
            </span>
            <input
              type="checkbox"
              id="safe-mode-toggle"
              checked={state.safeMode}
              onChange={(e) => void setSafeMode(e.target.checked)}
            />
          </label>
        </div>
      </div>
    </section>
  );
}

function ProfilesTab() {
  const {
    state,
    t,
    setActiveProfile,
    deleteProfile,
    restartHarness,
    reportCapabilitySnapshot,
  } = useHarness();
  const running = state.status?.running === true;
  const [busyProfile, setBusyProfile] = useState<string | null>(null);
  // 工作台启用时 profile 跟随工作台的归属 profile（两者必须成对），此处不能另选，
  // 否则会出现「界面选的 profile」与「工作台实际用的 profile」对不上。
  const workspaceActive = state.activeWorkspace !== "";

  async function onChange(event: React.ChangeEvent<HTMLSelectElement>): Promise<void> {
    const name = event.target.value;
    // 先等后端把 active_profile 写定再重启：否则重启可能读到旧 profile，
    // 表现为「设置里选了 wall，Harness 实际还是用 web 启动」。
    try {
      await setActiveProfile(name);
    } catch {
      // setActiveProfile 已回滚状态并提示错误，这里不再重复提示。
      return;
    }
    // profile 换了就自动上报一次该上下文的在用能力：否则服务端要等用户手动
    // 去面板点「客户端快照」才知道环境变了。失败静默，不打断切换流程。
    // 上下文显式传入：同一 tick 内 React 还没重渲染，读 store 会拿到旧值。
    try {
      const report = await reportCapabilitySnapshot({
        profile: name,
        workspaceCode: state.activeWorkspace || null,
      });
      if (!report.ok) console.warn("[profile] 能力快照自动上报失败：", report.error);
    } catch (error) {
      console.warn("[profile] 能力快照自动上报异常：", error);
    }
    if (running && window.confirm(t("profiles.restartBody"))) {
      void restartHarness();
    }
  }

  // 删除某 profile 的禁用原因；返回 undefined 表示可删除。
  // 仅保护「正在使用中」的 profile（当前 active）；其余 profile 即使 Harness 运行中也可删。
  function deleteDisabledReason(profile: string): string | undefined {
    if (profile === state.activeProfile) return t("profiles.deleteActiveHint");
    if (profile === "web") return t("profiles.deleteBaselineHint");
    if (state.profiles.length <= 1) return t("profiles.deleteLastHint");
    return undefined;
  }

  async function handleDelete(name: string): Promise<void> {
    if (busyProfile) return;
    if (!window.confirm(t("profiles.deleteConfirm", { profile: name }))) return;
    setBusyProfile(name);
    try {
      await deleteProfile(name);
    } finally {
      setBusyProfile(null);
    }
  }

  return (
    <section className="settings-page" data-settings-page="profiles" role="tabpanel">
      <div className="settings-list">
        <div className="settings-section-heading">{t("profiles.title")}</div>
        <div className="settings-group">
          <label className="setting-row stacked">
            <span>
              <strong>{t("profiles.select")}</strong>
              <small>{workspaceActive ? t("profiles.workspaceLocked", { profile: state.activeProfile, plain: state.plainProfile }) : t("profiles.selectDesc")}</small>
            </span>
            <select id="profile-select" value={state.activeProfile} disabled={workspaceActive} onChange={(event) => void onChange(event)}>
              {state.profiles.map((profile) => (
                <option key={profile} value={profile}>
                  {profile}
                  {profile === "web" ? ` (${t("profiles.webBaseline")})` : ""}
                </option>
              ))}
            </select>
          </label>
          {/* 普通 Profile 模式用哪个 profile：启用工作台只是临时借用它的归属
              profile，禁用后要回到这里，单独显示一行避免与「当前生效」混淆。 */}
          <div className="setting-row stacked">
            <span>
              <strong>{t("profiles.plainMode")}</strong>
              <small>{t("profiles.plainModeDesc", { profile: state.plainProfile })}</small>
            </span>
          </div>
          {/* 实际运行的 profile 与上面的选择不一致时（安全模式强制回退 web 基线）
              如实提示，避免界面显示的「当前 Profile」与 Harness 实际加载的不一致。 */}
          {state.status?.running && state.status.profile && state.status.profile !== state.activeProfile ? (
            <div className="setting-row stacked">
              <span>
                <strong>{t("profiles.runningProfile")}</strong>
                <small>{t("profiles.runningProfileDesc", { profile: state.status.profile })}</small>
              </span>
            </div>
          ) : null}
        </div>
        <p className="setting-note">{t("profiles.note")}</p>

        <div className="settings-section-heading">{t("profiles.manage")}</div>
        <div className="settings-group">
          <ul className="profile-manage-list">
            {state.profiles.map((profile) => {
              const reason = deleteDisabledReason(profile);
              const isActive = profile === state.activeProfile;
              return (
                <li className="profile-manage-row" key={profile}>
                  <div className="profile-manage-meta">
                    <span className="profile-manage-name">{profile}</span>
                    {isActive ? <span className="profile-manage-badge">{t("profiles.currentBadge")}</span> : null}
                    {profile === "web" ? <span className="profile-manage-badge">{t("profiles.baselineBadge")}</span> : null}
                  </div>
                  <div className="profile-manage-actions">
                    <button
                      className="danger-button compact-button"
                      id={`delete-profile-${profile}`}
                      disabled={Boolean(reason) || busyProfile !== null}
                      title={reason ?? t("profiles.deleteTitle")}
                      onClick={() => void handleDelete(profile)}
                    >
                      {busyProfile === profile ? t("profiles.deleting") : t("profiles.delete")}
                    </button>
                  </div>
                </li>
              );
            })}
          </ul>
        </div>
      </div>
    </section>
  );
}

function CloudTab() {
  const { state, t, call, configSyncUpload, configSyncDownload, fetchDeviceId } = useHarness();
  // 访客模式：云端地址/SSO 地址仍可编辑（改地址是本地行为），
  // 但连接测试、跨设备同步、遥测开关这些需要身份的动作要禁用并表示原因。
  const session = useSession();
  const guest = session.mode === "guest";
  const [baseUrl, setBaseUrl] = useState("");
  const [status, setStatus] = useState<CloudStatus | null>(null);
  const [busy, setBusy] = useState(false);
  const [saveMsg, setSaveMsg] = useState<string | null>(null);
  const [telemetryEnabled, setTelemetryEnabled] = useState(false);
  const [sessionReportEnabled, setSessionReportEnabled] = useState(true);
  const [deviceId, setDeviceId] = useState<string>("");
  const [lastSyncAt, setLastSyncAt] = useState<string>("");
  const [syncMsg, setSyncMsg] = useState<string | null>(null);
  // 统一身份认证（OIDC）：登录态由 SSO 提供，cloud.json 不再保存 token/userId/userName。
  const [ssoIssuer, setSsoIssuer] = useState("http://127.0.0.1:9000");
  const [ssoClientId, setSsoClientId] = useState("wall-harness-desk");
  const [ssoStatus, setSsoStatus] = useState<SsoStatus | null>(null);
  // SSO 操作单独用 ssoBusy 控制 loading，避免耗时的 sso_login 卡住整个设置页。
  const [ssoBusy, setSsoBusy] = useState(false);
  const [ssoMsg, setSsoMsg] = useState<string | null>(null);
  const [ssoError, setSsoError] = useState<string | null>(null);
  // 客户端内直登：账号口令只在内存中参与本次校验，用完立即清空，不落盘。
  const [ssoUsername, setSsoUsername] = useState("");
  const [ssoPassword, setSsoPassword] = useState("");

  useEffect(() => {
    void (async () => {
      try {
        setDeviceId(await fetchDeviceId());
      } catch {
        /* 忽略：设备指纹不可用时仅不展示 */
      }
      try {
        setLastSyncAt(localStorage.getItem("configSyncLastAt") || "");
      } catch {
        /* 忽略 */
      }
    })();
  }, [fetchDeviceId]);

  async function handleSyncUpload(): Promise<void> {
    setBusy(true);
    setSyncMsg(null);
    try {
      const ts = await configSyncUpload();
      setLastSyncAt(ts);
    } catch {
      /* 错误已由 store 以 toast 反馈 */
    } finally {
      setBusy(false);
    }
  }

  async function handleSyncDownload(): Promise<void> {
    setBusy(true);
    setSyncMsg(null);
    try {
      await configSyncDownload();
    } catch {
      /* 错误已由 store 以 toast 反馈 */
    } finally {
      setBusy(false);
    }
  }

  // 页面加载时并行读取云端地址配置与 SSO 登录态，互不阻塞、各自容错。
  useEffect(() => {
    void (async () => {
      await Promise.all([
        (async () => {
          try {
            const cfg = (await call("get_cloud_config")) as CloudConfigView;
            setBaseUrl(cfg.baseUrl);
            setTelemetryEnabled(Boolean(cfg.telemetryEnabled));
            setSessionReportEnabled(cfg.sessionReportEnabled !== false);
          } catch {
            /* 忽略：使用默认空值 */
          }
        })(),
        (async () => {
          try {
            const s = (await call("sso_get_status")) as SsoStatus;
            setSsoStatus(s);
            setSsoIssuer(s.issuer || "http://127.0.0.1:9000");
            setSsoClientId(s.clientId || "wall-harness-desk");
          } catch {
            /* 忽略：SSO 状态不可用时保留默认配置 */
          }
        })(),
      ]);
    })();
  }, [call]);

  async function testConnection() {
    setBusy(true);
    setSaveMsg(null);
    try {
      const s = (await call("cloud_status")) as CloudStatus;
      setStatus(s);
    } catch (error) {
      setStatus({ reachable: false, authed: false, message: String(error), latestVersion: null });
    } finally {
      setBusy(false);
    }
  }

  async function save() {
    setBusy(true);
    setSaveMsg(null);
    try {
      // 只保存云端地址；令牌与真实用户由 OIDC 登录态提供，Rust 命令不再接收任何凭据字段。
      const cfg = (await call("save_cloud_config", { baseUrl })) as CloudConfigView;
      setBaseUrl(cfg.baseUrl);
      setSaveMsg(t("cloud.savedToast"));
    } catch (error) {
      setSaveMsg(String(error));
    } finally {
      setBusy(false);
    }
  }

  async function ssoSaveConfig(): Promise<void> {
    setSsoBusy(true);
    setSsoMsg(null);
    setSsoError(null);
    try {
      await call("sso_save_config", { issuer: ssoIssuer, clientId: ssoClientId });
      const s = (await call("sso_get_status")) as SsoStatus;
      setSsoStatus(s);
      setSsoMsg("配置已保存");
    } catch (error) {
      setSsoError(String(error));
    } finally {
      setSsoBusy(false);
    }
  }

  async function ssoLogin(): Promise<void> {
    setSsoBusy(true);
    setSsoMsg(null);
    setSsoError(null);
    try {
      // 客户端内直登：本地提交账号口令 → IdP /password_login 换一次性授权码
      // → 标准 /token 换令牌，全程不打开系统浏览器。
      await call("sso_login_with_password", {
        username: ssoUsername,
        password: ssoPassword,
      });
      const s = (await call("sso_get_status")) as SsoStatus;
      setSsoStatus(s);
      setSsoMsg("登录成功");
    } catch (error) {
      setSsoError(formatLoginError(String(error)));
    } finally {
      // 口令用完立即清空，不留在组件状态里。
      setSsoPassword("");
      setSsoBusy(false);
    }
  }

  async function ssoLogout(): Promise<void> {
    setSsoBusy(true);
    setSsoMsg(null);
    setSsoError(null);
    try {
      await call("sso_logout");
      const s = (await call("sso_get_status")) as SsoStatus;
      setSsoStatus(s);
      setSsoMsg("已退出登录");
    } catch (error) {
      setSsoError(String(error));
    } finally {
      setSsoBusy(false);
    }
  }

  return (
    <section className="settings-page" data-settings-page="cloud" role="tabpanel">
      <div className="settings-list">
        <div className="settings-section-heading">{t("cloud.title")}</div>
        <p className="setting-note">{t("cloud.sectionDesc")}</p>
        {guest ? (
          <GuestNotice note="跨设备同步、连接测试、遥测与会话上报都需要账号身份；云端地址与 OIDC 配置仍可在本页修改，登录后自动生效。" />
        ) : null}
        <div className="settings-group">
          <label className="setting-row">
            <span>
              <strong>{t("cloud.baseUrl")}</strong>
            </span>
            <span className="setting-row-inline">
              <input
                type="text"
                id="cloud-base-url"
                placeholder={t("cloud.baseUrlPlaceholder")}
                value={baseUrl}
                onChange={(e) => setBaseUrl(e.target.value)}
              />
            </span>
          </label>
          <div className="setting-row stacked">
            <span>
              <strong>{t("cloud.testConnection")}</strong>
              <small>
                {status
                  ? status.message
                  : t("cloud.statusDisconnected")}
              </small>
            </span>
            <div className="setting-actions">
              <button
                className="toolbar-button"
                id="cloud-test-button"
                disabled={busy || guest}
                title={guest ? "访客模式下不可用" : undefined}
                onClick={() => void testConnection()}
              >
                {t("cloud.testConnection")}
              </button>
              <button
                className="toolbar-button"
                id="cloud-save-button"
                disabled={busy}
                onClick={() => void save()}
              >
                {t("cloud.save")}
              </button>
            </div>
            {status ? (
              <small style={{ color: status.reachable ? "var(--green)" : "var(--danger)" }}>
                {status.reachable
                  ? t("cloud.statusConnected", { version: status.latestVersion || "—" })
                  : t("cloud.statusDisconnected")}
              </small>
            ) : null}
            {saveMsg ? <small>{saveMsg}</small> : null}
          </div>
          <label className="setting-row">
            <span>
              <strong>{t("cloud.telemetry")}</strong>
              <small>{t("cloud.telemetryDesc")}</small>
            </span>
            <input
              type="checkbox"
              id="cloud-telemetry-toggle"
              checked={telemetryEnabled}
              onChange={(e) =>
                void (async () => {
                  try {
                    const cfg = (await call("set_telemetry_enabled", { enabled: e.target.checked })) as CloudConfigView;
                    setTelemetryEnabled(Boolean(cfg.telemetryEnabled));
                  } catch {
                    /* 忽略：开关状态保持本地值 */
                  }
                })()
              }
            />
          </label>
          <label className="setting-row">
            <span>
              <strong>{t("cloud.sessionReport")}</strong>
              <small>{t("cloud.sessionReportDesc")}</small>
            </span>
            <input
              type="checkbox"
              id="cloud-session-report-toggle"
              checked={sessionReportEnabled}
              onChange={(e) =>
                void (async () => {
                  try {
                    const cfg = (await call("set_session_report_enabled", {
                      enabled: e.target.checked,
                    })) as CloudConfigView;
                    setSessionReportEnabled(cfg.sessionReportEnabled !== false);
                  } catch {
                    /* 忽略：开关状态保持本地值 */
                  }
                })()
              }
            />
          </label>
          <p className="setting-note">{t("cloud.sessionReportHint")}</p>
        </div>

        <div className="settings-section-heading">统一身份认证</div>
        <p className="setting-note">使用标准 OIDC 协议，可替换为任意兼容的身份提供方（Keycloak / dex 等）</p>
        <div className="settings-group">
          <div className="setting-row stacked">
            <span>
              <strong>当前状态</strong>
              <small>
                {ssoStatus && ssoStatus.loggedIn
                  ? `已登录：${ssoStatus.userName || ssoStatus.sub} · ${ssoStatus.email} · 过期时间 ${new Date(ssoStatus.expiresAt).toLocaleString()}`
                  : guest
                    ? "访客模式（无身份；本地对话可用，管控端功能需登录后恢复）"
                    : "未登录"}
              </small>
            </span>
          </div>
          <label className="setting-row">
            <span>
              <strong>OIDC Issuer</strong>
            </span>
            <span className="setting-row-inline">
              <input
                type="text"
                id="sso-issuer"
                value={ssoIssuer}
                onChange={(e) => setSsoIssuer(e.target.value)}
              />
            </span>
          </label>
          <label className="setting-row">
            <span>
              <strong>Client ID</strong>
            </span>
            <span className="setting-row-inline">
              <input
                type="text"
                id="sso-client-id"
                value={ssoClientId}
                onChange={(e) => setSsoClientId(e.target.value)}
              />
              <button
                className="toolbar-button"
                id="sso-save-config-button"
                disabled={ssoBusy}
                onClick={() => void ssoSaveConfig()}
              >
                保存配置
              </button>
            </span>
          </label>
          <div className="setting-row stacked">
            <span>
              <strong>账号登录</strong>
              <small>直接在客户端输入平台账号口令登录，不跳转浏览器</small>
            </span>
            <div className="setting-actions sso-login-form">
              <input
                type="text"
                id="sso-username"
                placeholder="用户名"
                autoComplete="username"
                value={ssoUsername}
                disabled={ssoBusy}
                onChange={(e) => setSsoUsername(e.target.value)}
              />
              <input
                type="password"
                id="sso-password"
                placeholder="密码"
                autoComplete="current-password"
                value={ssoPassword}
                disabled={ssoBusy}
                onChange={(e) => setSsoPassword(e.target.value)}
              />
              <button
                className="primary-button compact-button"
                id="sso-login-button"
                disabled={ssoBusy || !ssoUsername.trim() || !ssoPassword}
                onClick={() => void ssoLogin()}
              >
                {ssoBusy ? "登录中…" : "登录"}
              </button>
              <button
                className="toolbar-button"
                id="sso-logout-button"
                disabled={ssoBusy || !ssoStatus?.loggedIn}
                onClick={() => void ssoLogout()}
              >
                退出登录
              </button>
            </div>
          </div>
          {ssoMsg ? (
            <div className="setting-row">
              <small style={{ color: "var(--green)" }}>{ssoMsg}</small>
            </div>
          ) : null}
          {ssoError ? (
            <div className="setting-row">
              <small style={{ color: "var(--danger)" }}>{ssoError}</small>
            </div>
          ) : null}
        </div>

        <div className="settings-section-heading">{t("cloud.sync.title")}</div>
        <p className="setting-note">{t("cloud.sync.desc")}</p>
        <div className="settings-group">
          <div className="setting-row stacked">
            <span>
              <strong>{t("cloud.sync.device")}</strong>
              <small>
                {deviceId
                  ? `${deviceId.slice(0, 8)}…${deviceId.slice(-4)}`
                  : t("cloud.sync.loadingDevice")}
              </small>
            </span>
          </div>
          <div className="setting-row stacked">
            <span>
              <strong>{t("cloud.sync.lastSync")}</strong>
              <small>{lastSyncAt ? lastSyncAt : t("cloud.sync.never")}</small>
            </span>
          </div>
          <div className="setting-actions sync-actions">
            <button
              className="toolbar-button"
              id="sync-upload-button"
              disabled={busy || guest}
              title={guest ? "访客模式下不可用" : undefined}
              onClick={() => void handleSyncUpload()}
            >
              {t("cloud.sync.backup")}
            </button>
            <button
              className="toolbar-button"
              id="sync-download-button"
              disabled={busy || guest}
              title={guest ? "访客模式下不可用" : undefined}
              onClick={() => void handleSyncDownload()}
            >
              {t("cloud.sync.restore")}
            </button>
          </div>
          {syncMsg ? <small>{syncMsg}</small> : null}
        </div>
      </div>
    </section>
  );
}

interface LangfuseConfigView {
  enabled: boolean;
  mode: string;
  host: string;
  public_key: string;
  secret_key: string;
  include_input: boolean;
}

function LangfuseTab() {
  const { t, call } = useHarness();
  const [config, setConfig] = useState<LangfuseConfigView>({
    enabled: false,
    mode: "DISABLED",
    host: "",
    public_key: "",
    secret_key: "",
    include_input: false,
  });
  const [busy, setBusy] = useState(false);
  const [msg, setMsg] = useState<string | null>(null);
  const [err, setErr] = useState<string | null>(null);

  useEffect(() => {
    let alive = true;
    void (async () => {
      try {
        const loaded = (await call("get_langfuse_config")) as LangfuseConfigView;
        if (alive) setConfig(loaded);
      } catch (e) {
        if (alive) setErr(t("langfuse.loadFail", { msg: String(e) }));
      }
    })();
    return () => {
      alive = false;
    };
  }, [call, t]);

  function update<K extends keyof LangfuseConfigView>(key: K, value: LangfuseConfigView[K]) {
    setConfig((prev) => ({ ...prev, [key]: value }));
    setMsg(null);
  }

  async function save() {
    setBusy(true);
    setErr(null);
    setMsg(null);
    try {
      const saved = (await call("set_langfuse_config", { config })) as LangfuseConfigView;
      setConfig(saved);
      setMsg(t("langfuse.saved"));
    } catch (e) {
      setErr(t("langfuse.saveFail", { msg: String(e) }));
    } finally {
      setBusy(false);
    }
  }

  return (
    <section className="settings-page" data-settings-page="observability" role="tabpanel">
      <div className="settings-list">
        <div className="settings-section-heading">{t("langfuse.title")}</div>
        <p className="setting-note">{t("langfuse.sectionDesc")}</p>
        <div className="settings-group">
          <label className="setting-row">
            <span>
              <strong>{t("langfuse.enable")}</strong>
            </span>
            <span className="setting-row-inline">
              <input
                type="checkbox"
                id="langfuse-enabled"
                checked={config.enabled}
                onChange={(e) => update("enabled", e.target.checked)}
              />
            </span>
          </label>
          <label className="setting-row">
            <span>
              <strong>{t("langfuse.mode")}</strong>
            </span>
            <span className="setting-row-inline">
              <select
                id="langfuse-mode"
                value={config.mode}
                onChange={(e) => update("mode", e.target.value)}
              >
                <option value="FULL">{t("langfuse.mode.full")}</option>
                <option value="FEEDBACK_ONLY">{t("langfuse.mode.feedback")}</option>
                <option value="DISABLED">{t("langfuse.mode.disabled")}</option>
              </select>
            </span>
          </label>
          <label className="setting-row">
            <span>
              <strong>{t("langfuse.host")}</strong>
            </span>
            <span className="setting-row-inline">
              <input
                type="text"
                id="langfuse-host"
                placeholder={t("langfuse.hostPlaceholder")}
                value={config.host}
                onChange={(e) => update("host", e.target.value)}
              />
            </span>
          </label>
          <label className="setting-row">
            <span>
              <strong>{t("langfuse.publicKey")}</strong>
            </span>
            <span className="setting-row-inline">
              <input
                type="text"
                id="langfuse-public-key"
                value={config.public_key}
                onChange={(e) => update("public_key", e.target.value)}
              />
            </span>
          </label>
          <label className="setting-row">
            <span>
              <strong>{t("langfuse.secretKey")}</strong>
            </span>
            <span className="setting-row-inline">
              <input
                type="password"
                id="langfuse-secret-key"
                placeholder={t("langfuse.secretPlaceholder")}
                value={config.secret_key}
                onChange={(e) => update("secret_key", e.target.value)}
              />
            </span>
          </label>
          <label className="setting-row stacked">
            <span>
              <strong>{t("langfuse.includeInput")}</strong>
              <small>{t("langfuse.includeInputHint")}</small>
            </span>
            <span className="setting-row-inline">
              <input
                type="checkbox"
                id="langfuse-include-input"
                checked={config.include_input}
                onChange={(e) => update("include_input", e.target.checked)}
              />
            </span>
          </label>
          <p className="setting-note">{t("langfuse.contextHint")}</p>
          <div className="setting-row stacked">
            <div className="setting-actions">
              <button
                className="toolbar-button"
                id="langfuse-save-button"
                disabled={busy}
                onClick={() => void save()}
              >
                {busy ? t("langfuse.saving") : t("langfuse.save")}
              </button>
            </div>
            {msg ? <small style={{ color: "var(--green)" }}>{msg}</small> : null}
            {err ? <small style={{ color: "var(--danger)" }}>{err}</small> : null}
          </div>
        </div>
      </div>
    </section>
  );
}

function AdvancedTab() {
  const { state, t, installRuntime, refreshRuntime, openRuntimeDirectory, openLogsDirectory, setMemorySaver, setMemorySaverUnfocus, setMemorySaverRecycle, setNotifyEnabled, setNotifyTask, setNotifyInteraction, setRuntimeMode, saveProxyConfig } =
    useHarness();
  // 代理配置是「显式保存」型：改动先落在草稿里，点保存才写后端，
  // 避免输入到一半把无效地址推到环境变量里。
  const stored = state.proxyConfig;
  const [proxyDraft, setProxyDraft] = useState<ProxyConfig>({
    mode: stored?.mode ?? "system",
    url: stored?.url ?? "",
  });
  useEffect(() => {
    setProxyDraft({ mode: stored?.mode ?? "system", url: stored?.url ?? "" });
  }, [stored?.mode, stored?.url]);
  return (
    <section className="settings-page" data-settings-page="advanced" role="tabpanel">
      <div className="settings-list">
        <div className="settings-section-heading">{t("advanced.section.runtime")}</div>
        <div className="settings-group">
          <div className="setting-row stacked">
            <span>
              <strong>{t("advanced.runtimeDir")}</strong>
              <small id="settings-runtime-path">{state.runtime?.runtime_root || state.runtime?.path || state.runtime?.message || t("runtime.pathDefault")}</small>
            </span>
            <div className="setting-actions">
              {/* 只有「内置 dsh 已装」才隐藏；用 available 判断会让系统 dsh 顶替它，
                  导致真正想装内置的用户看不到按钮。 */}
              <button
                className="toolbar-button hidden"
                id="runtime-install-button"
                style={state.runtime?.bundled_version && state.runtime?.installing !== true ? { display: "none" } : undefined}
                disabled={state.busy || state.runtime?.installing === true}
                onClick={() => void installRuntime()}
              >
                {state.runtime?.installing ? t("runtime.installButtonBusy") : t("runtime.installButton")}
              </button>
              <button className="toolbar-button" id="refresh-runtime-button" onClick={() => void refreshRuntime()}>
                {t("advanced.recheck")}
              </button>
              <button className="toolbar-button" id="open-runtime-directory-button" onClick={() => void openRuntimeDirectory()}>
                {t("advanced.openDir")}
              </button>
            </div>
          </div>
          <label className="setting-row">
            <span>
              <strong>{t("advanced.runtimeMode")}</strong>
              <small>{t("advanced.runtimeModeDesc")}</small>
            </span>
            <select
              id="runtime-mode-select"
              value={state.runtimeMode}
              disabled={state.busy}
              onChange={(e) => void setRuntimeMode(e.target.value as RuntimeMode)}
            >
              <option value="auto">{t("advanced.runtimeMode.auto")}</option>
              <option value="bundled">{t("advanced.runtimeMode.bundled")}</option>
              <option value="system">{t("advanced.runtimeMode.system")}</option>
            </select>
          </label>
          <div className="setting-row stacked">
            <span>
              <strong>{t("advanced.runtimeSource")}</strong>
              <small id="settings-runtime-source">
                {state.runtime?.available
                  ? t("advanced.runtimeSourceValue", {
                      dsh:
                        state.runtime.source === "bundled"
                          ? t("runtime.bundled")
                          : state.runtime.source === "custom"
                            ? t("runtime.customDsh")
                            : t("runtime.systemDsh"),
                      node: state.runtime.node_version || t("advanced.runtimeUnknown"),
                    })
                  : t("runtime.installPending")}
              </small>
            </span>
          </div>
          <div className="setting-row stacked">
            <span>
              <strong>{t("advanced.logsDir")}</strong>
              <small id="settings-log-directory">{state.runtime?.logs_directory || "—"}</small>
            </span>
            <button className="toolbar-button" id="open-logs-directory-button" onClick={() => void openLogsDirectory()}>
              {t("advanced.openLogsDir")}
            </button>
          </div>
        </div>
        <p className="setting-note" id="runtime-install-status">
          {state.runtime?.message || (state.runtime?.available ? t("runtime.ready") : t("runtime.installHint"))}
        </p>

        <div className="settings-section-heading">{t("advanced.section.memory")}</div>
        <div className="settings-group">
          <label className="setting-row">
            <span>
              <strong>{t("advanced.memorySaver")}</strong>
              <small>{t("advanced.memorySaverDesc")}</small>
            </span>
            <input type="checkbox" id="memory-saver-toggle" checked={state.memorySaver} onChange={(e) => setMemorySaver(e.target.checked)} />
          </label>
          <label className="setting-row">
            <span>
              <strong>{t("advanced.memorySaverUnfocus")}</strong>
              <small>{t("advanced.memorySaverUnfocusDesc")}</small>
            </span>
            <input type="checkbox" id="memory-saver-unfocus-toggle" checked={state.memorySaverUnfocus} onChange={(e) => setMemorySaverUnfocus(e.target.checked)} />
          </label>
          <label className="setting-row">
            <span>
              <strong>{t("advanced.memorySaverRecycle")}</strong>
              <small>{t("advanced.memorySaverRecycleDesc")}</small>
            </span>
            <input type="checkbox" id="memory-saver-recycle-toggle" checked={state.memorySaverRecycle} onChange={(e) => setMemorySaverRecycle(e.target.checked)} />
          </label>
        </div>
        <p className="setting-note">{t("advanced.memorySaverNote")}</p>

        <div className="settings-section-heading">{t("advanced.section.network")}</div>
        <div className="settings-group">
          <label className="setting-row">
            <span>
              <strong>{t("advanced.proxyMode")}</strong>
              <small>{t("advanced.proxyModeDesc")}</small>
            </span>
            <select
              id="proxy-mode-select"
              value={proxyDraft.mode}
              onChange={(e) => setProxyDraft({ ...proxyDraft, mode: e.target.value as ProxyMode })}
            >
              <option value="system">{t("advanced.proxyMode.system")}</option>
              <option value="custom">{t("advanced.proxyMode.custom")}</option>
              <option value="off">{t("advanced.proxyMode.off")}</option>
            </select>
          </label>
          <label className="setting-row">
            <span>
              <strong>{t("advanced.proxyUrl")}</strong>
              <small>{t("advanced.proxyUrlDesc")}</small>
            </span>
            <input
              type="text"
              id="proxy-url-input"
              placeholder="http://127.0.0.1:7890"
              value={proxyDraft.url}
              disabled={proxyDraft.mode !== "custom"}
              onChange={(e) => setProxyDraft({ ...proxyDraft, url: e.target.value })}
            />
          </label>
          <div className="setting-row">
            <span>
              <strong>{t("advanced.proxyApply")}</strong>
              <small>{t("advanced.proxyApplyDesc")}</small>
            </span>
            <button className="toolbar-button" id="proxy-save-button" onClick={() => void saveProxyConfig(proxyDraft)}>
              {t("advanced.proxySave")}
            </button>
          </div>
        </div>
        <p className="setting-note" id="proxy-note">{t("advanced.proxyNote")}</p>

        <div className="settings-section-heading">{t("advanced.section.notify")}</div>
        <div className="settings-group">
          <label className="setting-row">
            <span>
              <strong>{t("advanced.notifyEnabled")}</strong>
              <small>{t("advanced.notifyEnabledDesc")}</small>
            </span>
            <input type="checkbox" id="notify-enabled-toggle" checked={state.notifyEnabled} onChange={(e) => setNotifyEnabled(e.target.checked)} />
          </label>
          <label className="setting-row">
            <span>
              <strong>{t("advanced.notifyTask")}</strong>
              <small>{t("advanced.notifyTaskDesc")}</small>
            </span>
            <input type="checkbox" id="notify-task-toggle" checked={state.notifyTask} onChange={(e) => setNotifyTask(e.target.checked)} />
          </label>
          <label className="setting-row">
            <span>
              <strong>{t("advanced.notifyInteraction")}</strong>
              <small>{t("advanced.notifyInteractionDesc")}</small>
            </span>
            <input type="checkbox" id="notify-interaction-toggle" checked={state.notifyInteraction} onChange={(e) => setNotifyInteraction(e.target.checked)} />
          </label>
        </div>
        <p className="setting-note">{t("advanced.notifyNote")}</p>
      </div>
    </section>
  );
}

function AboutTab() {
  const { state, t } = useHarness();
  return (
    <section className="settings-page" data-settings-page="about" role="tabpanel">
      <div className="about-content">
        <div className="about-mark" aria-hidden="true">H</div>
        <h3>Wall Harness Desk</h3>
        <p>{t("about.tagline")}</p>
        <p className="about-disclaimer">{t("about.disclaimer")}</p>
        <small id="about-version">
          {state.appUpdate?.current_version ? t("about.versionLabel", { version: state.appUpdate.current_version }) : t("about.version")}
        </small>
      </div>
    </section>
  );
}

export function SettingsPanel() {
  const { state, t, closePanels } = useHarness();
  if (!state.settingsOpen) return null;
  const tab = state.settingsTab;
  return (
    <section className="panel settings-panel" id="settings-panel" aria-label={t("settings.title")}>
      <div className="panel-heading">
        <div>
          <span className="panel-kicker">PREFERENCES</span>
          <h2>{t("settings.title")}</h2>
        </div>
        <button className="icon-button" id="close-settings-button" title={t("settings.closeTitle")} onClick={closePanels}>
          ×
        </button>
      </div>
      <div className="settings-layout">
        <nav className="settings-tabs" aria-label={t("settings.category")} role="tablist">
          {TABS.map((tab) => (
            <TabButton key={tab.id} {...tab} />
          ))}
        </nav>
        <div className="settings-pages">
          {tab === "general" && <GeneralTab />}
          {tab === "updates" && <UpdatesTab />}
          {tab === "harness" && <HarnessTab />}
          {tab === "profiles" && <ProfilesTab />}
          {tab === "workspaces" && <WorkspacePanel />}
          {tab === "cloud" && <CloudTab />}
          {tab === "observability" && <LangfuseTab />}
          {tab === "advanced" && <AdvancedTab />}
          {tab === "about" && <AboutTab />}
        </div>
      </div>
    </section>
  );
}
