import { useState } from "react";
import { useHarness } from "../store";
import type { InstalledSkill, PluginInfo } from "../types";

type InstalledTabProps = {
  plugins: PluginInfo[];
  /** 技能是 dsh 全局目录（不依赖 profile），按当前环境上报 */
  skills: InstalledSkill[];
  loading: boolean;
  refreshing: boolean;
  /** 卸载 / 手动刷新后重新拉取共享的已装列表。 */
  onRefresh: () => Promise<void>;
};

// 插件中心「已安装」tab：数据由 PluginCenterPanel 统一加载并与「市场」tab 共享，
// 避免两个面板各自请求 list_profile_plugins 造成状态不同步。
export function InstalledTab({ plugins, skills, loading, refreshing, onRefresh }: InstalledTabProps) {
  const { state, t, uninstallPlugin } = useHarness();
  const [busy, setBusy] = useState(false);
  const [confirming, setConfirming] = useState<string | null>(null);

  const profile = state.activeProfile;
  const fetching = loading || refreshing;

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
      <div className="plugins-list">
        {loading && plugins.length === 0 ? (
          <p className="setting-note">{t("plugins.loading")}</p>
        ) : plugins.length === 0 ? (
          <p className="setting-note">{t("plugins.empty")}</p>
        ) : (
          <ul className="plugin-list">
            {plugins.map((plugin) => (
              <li className="plugin-row" key={plugin.name}>
                <div className="plugin-meta">
                  <span className="plugin-name">{plugin.name}</span>
                  <span className="plugin-version">v{plugin.version}</span>
                  {plugin.protected ? <span className="plugin-badge">{t("plugins.protected")}</span> : null}
                  <span className="plugin-badge">{t("pluginCenter.envLabel", { profile })}</span>
                </div>
                <div className="plugin-actions">
                  {confirming === plugin.name ? (
                    <>
                      <span className="plugin-confirm-text">{t("plugins.uninstallConfirm", { plugin: plugin.name })}</span>
                      <button
                        className="danger-button compact-button"
                        id={`uninstall-confirm-${plugin.name}`}
                        disabled={busy}
                        onClick={() => void handleUninstall(plugin.name)}
                      >
                        {t("plugins.uninstall")}
                      </button>
                      <button
                        className="toolbar-button compact-button"
                        id={`uninstall-cancel-${plugin.name}`}
                        disabled={busy}
                        onClick={() => setConfirming(null)}
                      >
                        {t("plugins.cancel")}
                      </button>
                    </>
                  ) : (
                    <button
                      className="danger-button compact-button"
                      id={`uninstall-plugin-${plugin.name}`}
                      disabled={plugin.protected || busy}
                      title={plugin.protected ? t("plugins.protectedHint") : t("plugins.uninstallTitle")}
                      onClick={() => setConfirming(plugin.name)}
                    >
                      {busy && confirming === plugin.name ? t("plugins.uninstalling") : t("plugins.uninstall")}
                    </button>
                  )}
                </div>
              </li>
            ))}
          </ul>
        )}
      </div>

      <p className="recipe-note" style={{ marginTop: 18, fontWeight: 600 }}>{t("pluginCenter.skillsTitle")}</p>
      <div className="plugins-list">
        {skills.length === 0 ? (
          <p className="setting-note">{t("pluginCenter.skillEmpty")}</p>
        ) : (
          <ul className="plugin-list">
            {skills.map((skill) => (
              <li className="plugin-row" key={skill.name}>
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
