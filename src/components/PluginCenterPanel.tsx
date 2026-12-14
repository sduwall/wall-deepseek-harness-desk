import { useEffect, useRef, useState } from "react";
import { useHarness } from "../store";
import type { InstalledSkill, PluginInfo } from "../types";
import { InstalledTab } from "./PluginsPanel";
import { MarketTab } from "./MarketPanel";
import { LocalCapabilityTab } from "./LocalCapabilityTab";
import { NpmSearchTab } from "./NpmSearchTab";
import { InstallHistoryTab } from "./InstallHistoryTab";

// 插件中心：已安装 / 插件市场（管控端目录）/ 本地安装 / npm 搜索 / 安装记录 五个 tab。
// 已装插件列表在这里统一加载一次，两个 tab 共享；安装 / 卸载后统一刷新，
// 避免两个独立面板各自持有状态导致「市场显示已装、管理里已卸载」的不同步窗口。
export function PluginCenterPanel() {
  const { state, t, closePanels, selectPluginCenterTab, listProfilePlugins, listInstalledSkills } = useHarness();
  const profile = state.activeProfile;
  const tab = state.pluginCenterTab;

  const [plugins, setPlugins] = useState<PluginInfo[]>([]);
  const [skills, setSkills] = useState<InstalledSkill[]>([]);
  // loading：首次加载某 profile（无数据可展示，显示占位）；
  // refreshing：后台静默刷新（保留现有列表，避免被「加载中」整体替换而闪烁）。
  const [loading, setLoading] = useState(false);
  const [refreshing, setRefreshing] = useState(false);
  const loadedProfileRef = useRef<string | null>(null);
  const refreshingRef = useRef(false);

  // listProfilePlugins 是 provider 内的普通函数，状态轮询（每 2.5s）导致 provider
  // 重渲染时会重建它。用 ref 持有最新引用，避免把它放进 effect 依赖而使列表被反复重拉。
  const listRef = useRef(listProfilePlugins);
  listRef.current = listProfilePlugins;
  const skillsRef = useRef(listInstalledSkills);
  skillsRef.current = listInstalledSkills;

  // 技能来自 <dshHome>/skills 全局目录，不按 profile 分库；这里只拉清单，
  // 每行标注「上报环境」说明快照会按当前 activeProfile 上报。
  useEffect(() => {
    if (!state.pluginCenterOpen) return;
    let cancelled = false;
    void skillsRef.current()
      .then((r) => { if (!cancelled) setSkills(r.skills ?? []); })
      .catch(() => { /* 拉取失败保留上次清单 */ });
    return () => { cancelled = true; };
  }, [state.pluginCenterOpen, profile]);

  async function refresh(): Promise<void> {
    if (!profile || refreshingRef.current) return;
    refreshingRef.current = true;
    setRefreshing(true);
    try {
      const result = await listRef.current(profile);
      setPlugins(result.plugins);
      loadedProfileRef.current = profile;
    } catch {
      // 刷新失败：保留当前列表，避免误清空。
    } finally {
      refreshingRef.current = false;
      setRefreshing(false);
    }
  }

  useEffect(() => {
    let cancelled = false;
    void (async () => {
      if (!state.pluginCenterOpen || !profile) return;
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
  }, [state.pluginCenterOpen, profile]);

  if (!state.pluginCenterOpen) return null;

  // 目录项的 installSpec 可能是 npm 包名，capCode 只是能力标识，两者都纳入匹配。
  const installedNames = new Set(plugins.map((p) => p.name.toLowerCase()));

  return (
    <section className="panel" id="plugins-panel" aria-label={t("pluginCenter.title")}>
      <div className="panel-heading">
        <div>
          <span className="panel-kicker">PLUGINS</span>
          <h2>{t("pluginCenter.title")}</h2>
        </div>
        <div className="panel-actions">
          <button className="icon-button" id="close-plugins-button" title={t("pluginCenter.closeTitle")} onClick={closePanels}>
            ×
          </button>
        </div>
      </div>

      <div className="plugin-center-tabs">
        <div className="cap-seg" role="group" aria-label={t("pluginCenter.title")}>
          <button
            id="plugin-center-tab-installed"
            className={`cap-seg-btn${tab === "installed" ? " active" : ""}`}
            onClick={() => selectPluginCenterTab("installed")}
          >
            {t("pluginCenter.tabInstalled")}
          </button>
          <button
            id="plugin-center-tab-market"
            className={`cap-seg-btn${tab === "market" ? " active" : ""}`}
            onClick={() => selectPluginCenterTab("market")}
          >
            {t("pluginCenter.tabMarket")}
          </button>
          <button
            id="plugin-center-tab-local"
            className={`cap-seg-btn${tab === "local" ? " active" : ""}`}
            onClick={() => selectPluginCenterTab("local")}
          >
            {t("pluginCenter.tabLocal")}
          </button>
          <button
            id="plugin-center-tab-npm"
            className={`cap-seg-btn${tab === "npm" ? " active" : ""}`}
            onClick={() => selectPluginCenterTab("npm")}
          >
            {t("pluginCenter.tabNpm")}
          </button>
          <button
            id="plugin-center-tab-history"
            className={`cap-seg-btn${tab === "history" ? " active" : ""}`}
            onClick={() => selectPluginCenterTab("history")}
          >
            {t("pluginCenter.tabHistory")}
          </button>
        </div>
        <span className="recipe-note">{t("pluginCenter.hint")}</span>
      </div>

      <div className="plugin-center-body">
        {tab === "installed" ? (
          <InstalledTab plugins={plugins} skills={skills} loading={loading} refreshing={refreshing} onRefresh={refresh} />
        ) : tab === "local" ? (
          <LocalCapabilityTab installedNames={installedNames} onInstalled={() => { void refresh(); }} />
        ) : tab === "npm" ? (
          <NpmSearchTab installedNames={installedNames} onInstalled={() => { void refresh(); }} />
        ) : tab === "history" ? (
          <InstallHistoryTab />
        ) : (
          <MarketTab installedNames={installedNames} onInstalled={() => { void refresh(); }} />
        )}
      </div>
    </section>
  );
}
