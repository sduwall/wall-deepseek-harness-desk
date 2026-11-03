import { useEffect, useState } from "react";
import { useHarness } from "../store";
import { getMarketList, type CatalogItem, type MarketType } from "../lib/marketApi";

const FILTERS: Array<{ key: MarketType | "ALL"; labelKey: string }> = [
  { key: "ALL", labelKey: "market.filterAll" },
  { key: "PLUGIN", labelKey: "market.filterPlugin" },
  { key: "SKILL", labelKey: "market.filterSkill" },
  { key: "RECIPE", labelKey: "market.filterRecipe" },
];

function errorMessage(e: unknown): string {
  if (e instanceof Error) return e.message;
  return String(e);
}

/** 该类型是否支持一键安装（PLUGIN / SKILL 走 dsh plugin add；RECIPE 走配方广场）。 */
function installable(type: MarketType): boolean {
  return type === "PLUGIN" || type === "SKILL";
}

export function MarketPanel() {
  const { state, t, closePanels, installPlugin, notifyUser, refreshProfiles } = useHarness();
  const lang = state.lang;

  const [filter, setFilter] = useState<MarketType | "ALL">("ALL");
  const [items, setItems] = useState<CatalogItem[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [installing, setInstalling] = useState<string | null>(null);
  const [installed, setInstalled] = useState<Set<string>>(new Set());

  // 面板打开或切换筛选时拉取目录。
  useEffect(() => {
    if (!state.marketOpen) return;
    let cancelled = false;
    setLoading(true);
    setError(null);
    void (async () => {
      try {
        const list = await getMarketList(filter === "ALL" ? undefined : filter);
        if (!cancelled) setItems(list);
      } catch (e) {
        if (!cancelled) setError(errorMessage(e));
      } finally {
        if (!cancelled) setLoading(false);
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [state.marketOpen, filter]);

  if (!state.marketOpen) return null;

  async function handleInstall(item: CatalogItem): Promise<void> {
    const profile = state.activeProfile;
    if (!profile || installing) return;
    setInstalling(item.capCode);
    try {
      await installPlugin(profile, item.capCode);
      setInstalled((prev) => new Set(prev).add(item.capCode));
      await refreshProfiles();
      notifyUser(t("market.installedTitle"), t("market.installed", { name: item.name, profile }));
    } catch (e) {
      notifyUser(t("market.installFailTitle"), t("market.installFail", { name: item.name, msg: errorMessage(e) }));
    } finally {
      setInstalling(null);
    }
  }

  async function handleCopySource(item: CatalogItem): Promise<void> {
    try {
      await navigator.clipboard.writeText(item.downloadUrl);
      notifyUser(t("market.sourceCopiedTitle"), t("market.sourceCopied", { name: item.name }));
    } catch {
      notifyUser(t("market.sourceCopiedTitle"), item.downloadUrl);
    }
  }

  return (
    <section className="panel" id="market-panel" aria-label={t("market.title")}>
      <div className="panel-heading">
        <div>
          <span className="panel-kicker">MARKET</span>
          <h2>{t("market.title")}</h2>
        </div>
        <div className="panel-actions">
          <button className="icon-button" id="close-market-button" title={t("market.closeTitle")} onClick={closePanels}>
            ×
          </button>
        </div>
      </div>

      <div className="recipe-intro">
        <p>{t("market.intro")}</p>
        <p className="recipe-note">{t("market.note")}</p>
      </div>

      <div className="cap-filterbar">
        <div className="cap-seg" role="group" aria-label={t("market.filterType")}>
          {FILTERS.map((f) => (
            <button
              key={f.key}
              className={`cap-seg-btn${filter === f.key ? " active" : ""}`}
              onClick={() => setFilter(f.key)}
            >
              {t(f.labelKey)}
            </button>
          ))}
        </div>
      </div>

      <div className="recipe-grid">
        {loading && <p className="setting-note">{t("market.loading")}</p>}
        {error && (
          <p className="setting-note" style={{ color: "var(--danger)" }}>
            {error}
          </p>
        )}
        {!loading && !error && items.length === 0 && <p className="setting-note">{t("market.empty")}</p>}

        {!loading &&
          !error &&
          items.map((item) => {
            const canInstall = installable(item.capType);
            const isInstalled = installed.has(item.capCode);
            const tags = item.tags
              ? item.tags
                  .split(",")
                  .map((s) => s.trim())
                  .filter(Boolean)
              : [];
            return (
              <article className="recipe-card" data-cap-code={item.capCode} key={item.id}>
                <div className="recipe-card-heading">
                  <h3>{item.name}</h3>
                  <span className="recipe-version-badge">{item.version}</span>
                </div>
                <div className="recipe-meta">
                  <span className="recipe-type-badge">
                    {item.capType === "PLUGIN"
                      ? t("market.typePlugin")
                      : item.capType === "SKILL"
                        ? t("market.typeSkill")
                        : t("market.typeRecipe")}
                  </span>
                  <span className="recipe-author">{t("market.author")}: {item.author}</span>
                </div>
                <p className="recipe-desc">{item.description}</p>
                {tags.length > 0 && (
                  <div className="bundle-list">
                    {tags.map((tag) => (
                      <span className="bundle-chip" key={tag}>
                        {tag}
                      </span>
                    ))}
                  </div>
                )}
                <div className="recipe-actions">
                  {canInstall ? (
                    <button
                      className="primary-button compact-button"
                      id={`install-market-${item.capCode}`}
                      disabled={installing != null || isInstalled || !state.activeProfile}
                      title={state.activeProfile ? t("market.install") : t("market.installNoProfile")}
                      onClick={() => void handleInstall(item)}
                    >
                      {isInstalled
                        ? t("market.installedShort")
                        : installing === item.capCode
                          ? t("market.installing")
                          : t("market.install")}
                    </button>
                  ) : (
                    <span className="recipe-hint">{t("market.recipeHint")}</span>
                  )}
                  {item.downloadUrl ? (
                    <button
                      className="secondary-button compact-button"
                      id={`market-source-${item.capCode}`}
                      onClick={() => void handleCopySource(item)}
                      title={item.downloadUrl}
                    >
                      {t("market.source")}
                    </button>
                  ) : null}
                </div>
              </article>
            );
          })}
      </div>
    </section>
  );
}
