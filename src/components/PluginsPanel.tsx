import { useEffect, useRef, useState } from "react";
import { useHarness } from "../store";
import type { PluginInfo } from "../types";

// A7 插件管理：列出当前 profile 已安装的插件，支持单个卸载（带二次确认）。
// 与「配方广场」不同，这里不导入整包 profile，而是对单个插件做查看 / 移除。
export function PluginsPanel() {
  const { state, t, closePanels, listProfilePlugins, uninstallPlugin } = useHarness();
  const [plugins, setPlugins] = useState<PluginInfo[]>([]);
  // loading：首次加载某 profile（无数据可展示，显示占位）；
  // refreshing：后台静默刷新（保留现有列表，避免被「加载中」整体替换而闪烁）。
  const [loading, setLoading] = useState(false);
  const [refreshing, setRefreshing] = useState(false);
  const [busy, setBusy] = useState(false);
  const [confirming, setConfirming] = useState<string | null>(null);
  // 记录已成功加载过的 profile，用于区分「首次加载」与「同一 profile 再次打开」。
  const loadedProfileRef = useRef<string | null>(null);

  const profile = state.activeProfile;

  // listProfilePlugins 是 provider 内的普通函数，状态轮询（每 2.5s）导致 provider
  // 重渲染时会重建它。用 ref 持有最新引用，避免把它放进 effect 依赖而使列表被反复
  // 重拉并闪成「加载中」。这里在渲染期同步赋值，保证 effect 触发时引用已最新。
  const listRef = useRef(listProfilePlugins);
  listRef.current = listProfilePlugins;

  useEffect(() => {
    let cancelled = false;
    void (async () => {
      if (!state.pluginsOpen || !profile) return;
      if (loadedProfileRef.current === profile) {
        // 同一 profile 再次打开：后台静默刷新，不闪列表。
        setRefreshing(true);
        try {
          const result = await listRef.current(profile);
          if (!cancelled) setPlugins(result.plugins);
        } catch {
          // 静默失败：保留当前列表，交由用户手动重试。
        } finally {
          if (!cancelled) setRefreshing(false);
        }
        return;
      }
      // 首次加载该 profile：清空可能属于上一个 profile 的旧列表，再显示加载态。
      setPlugins([]);
      setLoading(true);
      try {
        const result = await listRef.current(profile);
        if (cancelled) return;
        setPlugins(result.plugins);
        loadedProfileRef.current = profile;
      } catch {
        if (!cancelled) setPlugins([]);
      } finally {
        if (!cancelled) setLoading(false);
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [state.pluginsOpen, profile]);

  if (!state.pluginsOpen) return null;

  async function refresh(): Promise<void> {
    if (!profile || refreshing) return;
    setRefreshing(true);
    try {
      const result = await listRef.current(profile);
      setPlugins(result.plugins);
      loadedProfileRef.current = profile;
    } catch {
      // 刷新失败：保留当前列表，避免误清空。
    } finally {
      setRefreshing(false);
    }
  }

  async function handleUninstall(name: string): Promise<void> {
    if (!profile || busy) return;
    setConfirming(null);
    setBusy(true);
    try {
      await uninstallPlugin(profile, name);
      await refresh();
    } finally {
      setBusy(false);
    }
  }

  const fetching = loading || refreshing;

  return (
    <section className="panel" id="plugins-panel" aria-label={t("plugins.title")}>
      <div className="panel-heading">
        <div>
          <span className="panel-kicker">PLUGINS</span>
          <h2>{t("plugins.title")}</h2>
        </div>
        <div className="panel-actions">
          <button className="icon-button" id="close-plugins-button" title={t("plugins.closeTitle")} onClick={closePanels}>
            ×
          </button>
        </div>
      </div>
      <div className="plugins-intro">
        <p>{t("plugins.intro")}</p>
        <p className="recipe-note">
          {t("plugins.profileLabel", { profile })}
        </p>
      </div>
      <div className="plugins-toolbar">
        <button className="toolbar-button" id="refresh-plugins-button" disabled={fetching || busy} onClick={() => void refresh()}>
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
    </section>
  );
}
