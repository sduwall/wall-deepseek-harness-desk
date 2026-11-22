import { useState } from "react";
import { useHarness } from "../store";
import type { InstalledSkill, PluginInfo } from "../types";

type InstalledTabProps = {
  plugins: PluginInfo[];
  /** 全局技能目录（~/.dsh/skills）里的技能，不依赖 profile，只读不可卸载 */
  skills: InstalledSkill[];
  loading: boolean;
  refreshing: boolean;
  /** 卸载 / 手动刷新后重新拉取共享的已装列表。 */
  onRefresh: () => Promise<void>;
};

// 插件中心「已安装」tab：数据由 PluginCenterPanel 统一加载并与「市场」tab 共享，
// 避免两个面板各自请求 list_profile_plugins 造成状态不同步。
//
// 技能有两类来源，都归到下方「已安装技能」区：
//   1. 市场安装的 cordis 技能包——它们是 profile 依赖，后端按包内 SKILL.md 标成 capType=SKILL，
//      可从这里卸载（走 dsh plugin remove）；
//   2. ~/.dsh/skills 全局目录里的 SKILL.md——由 dsh 技能发现机制管理，本面板只读展示。
// 插件（capType=PLUGIN）单独归到上方「已安装插件」区。
export function InstalledTab({ plugins, skills, loading, refreshing, onRefresh }: InstalledTabProps) {
  const { state, t, uninstallPlugin } = useHarness();
  const [busy, setBusy] = useState(false);
  const [confirming, setConfirming] = useState<string | null>(null);

  const profile = state.activeProfile;
  const fetching = loading || refreshing;

  // 后端按包内 SKILL.md 判定 capType；旧版后端未返回字段时按插件处理。
  const cordisSkills = plugins.filter((p) => p.capType === "SKILL");
  const realPlugins = plugins.filter((p) => p.capType !== "SKILL");

  async function handleUninstall(name: string): Promise<void> {
    if (!profile || busy) return;
    setConfirming(null);
    setBusy(true);
    try {
      await uninstallPlugin(profile, name);
      await onRefresh();
    } finally {
      setBusy(false);
    }
  }

  function uninstallCell(name: string) {
    if (confirming === name) {
      return (
        <>
          <span className="plugin-confirm-text">{t("plugins.uninstallConfirm", { plugin: name })}</span>
          <button
            className="danger-button compact-button"
            id={`uninstall-confirm-${name}`}
            disabled={busy}
            onClick={() => void handleUninstall(name)}
          >
            {t("plugins.uninstall")}
          </button>
          <button
            className="toolbar-button compact-button"
            id={`uninstall-cancel-${name}`}
            disabled={busy}
            onClick={() => setConfirming(null)}
          >
            {t("plugins.cancel")}
          </button>
        </>
      );
    }
    return (
      <button
        className="danger-button compact-button"
        id={`uninstall-plugin-${name}`}
        disabled={busy}
        title={t("plugins.uninstallTitle")}
        onClick={() => setConfirming(name)}
      >
        {busy && confirming === name ? t("plugins.uninstalling") : t("plugins.uninstall")}
      </button>
    );
  }

  return (
    <>
      <div className="plugins-intro">
        <p>{t("plugins.intro")}</p>
        <p className="recipe-note">
          {t("plugins.profileLabel", { profile })}
        </p>
      </div>
      <div className="plugins-toolbar">
        <button className="toolbar-button" id="refresh-plugins-button" disabled={fetching || busy} onClick={() => void onRefresh()}>
          {fetching ? t("plugins.loading") : t("plugins.refresh")}
        </button>
      </div>

      {/* ===== 已安装插件 ===== */}
      <div className="installed-section-heading">{t("pluginCenter.pluginsTitle")}</div>
      <div className="plugins-list">
        {loading && plugins.length === 0 ? (
          <p className="setting-note">{t("plugins.loading")}</p>
        ) : realPlugins.length === 0 ? (
          <p className="setting-note">{t("plugins.empty")}</p>
        ) : (
          <ul className="plugin-list">
            {realPlugins.map((plugin) => (
              <li className="plugin-row" key={plugin.name}>
                <div className="plugin-meta">
                  <span className="plugin-name">{plugin.name}</span>
                  <span className="plugin-version">v{plugin.version}</span>
                  {plugin.protected ? <span className="plugin-badge">{t("plugins.protected")}</span> : null}
                  <span className="plugin-badge">{t("pluginCenter.envLabel", { profile })}</span>
                </div>
                <div className="plugin-actions">
                  {plugin.protected ? (
                    <button
                      className="danger-button compact-button"
                      disabled
                      title={t("plugins.protectedHint")}
                    >
                      {t("plugins.uninstall")}
                    </button>
                  ) : (
                    uninstallCell(plugin.name)
                  )}
                </div>
              </li>
            ))}
          </ul>
        )}
      </div>

      {/* ===== 已安装技能 ===== */}
      <div className="installed-section-heading">{t("pluginCenter.skillsTitle")}</div>
      <div className="plugins-list">
        {cordisSkills.length === 0 && skills.length === 0 ? (
          <p className="setting-note">{t("pluginCenter.skillEmpty")}</p>
        ) : (
          <ul className="plugin-list">
            {/* 市场安装的 cordis 技能包：可卸载，来自当前 profile */}
            {cordisSkills.map((skill) => (
              <li className="plugin-row" key={`cordis:${skill.name}`}>
                <div className="plugin-meta">
                  <span className="plugin-name">{skill.name}</span>
                  <span className="plugin-version">v{skill.version}</span>
                  <span className="plugin-badge">{t("pluginCenter.envLabel", { profile })}</span>
                </div>
                <div className="plugin-actions">{uninstallCell(skill.name)}</div>
              </li>
            ))}
            {/* ~/.dsh/skills 全局目录里的技能：只读，来自 dsh 技能发现机制 */}
            {skills.map((skill) => (
              <li className="plugin-row" key={`global:${skill.name}:${skill.path}`}>
                <div className="plugin-meta">
                  <span className="plugin-name">{skill.name}</span>
                  {skill.version ? <span className="plugin-version">v{skill.version}</span> : null}
                  <span className="plugin-badge">{t("pluginCenter.skillEnvLabel", { profile })}</span>
                </div>
              </li>
            ))}
          </ul>
        )}
      </div>
    </>
  );
}
