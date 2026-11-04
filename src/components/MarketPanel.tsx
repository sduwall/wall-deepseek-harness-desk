import { useEffect, useState } from "react";
import { useHarness } from "../store";
import { getMarketList, type CatalogItem, type MarketType } from "../lib/marketApi";

const FILTERS: Array<{ key: MarketType | "ALL"; labelKey: string }> = [
  { key: "ALL", labelKey: "market.filterAll" },
  { key: "PLUGIN", labelKey: "market.filterPlugin" },
  { key: "SKILL", labelKey: "market.filterSkill" },
  { key: "RECIPE", labelKey: "market.filterRecipe" },
];

/** 每条目录项的安装结果：进行中 / 成功 / 失败（失败带原因）。 */
type InstallState =
  | { kind: "running" }
  | { kind: "done"; installed: string }
  | { kind: "failed"; message: string };

function errorMessage(e: unknown): string {
  if (e instanceof Error) return e.message;
  return String(e);
}

/** 该类型是否支持一键安装（PLUGIN / SKILL 走 dsh plugin add；RECIPE 走配方广场）。 */
function installable(type: MarketType): boolean {
  return type === "PLUGIN" || type === "SKILL";
}

export function MarketPanel() {
  const { state, t, closePanels, installPlugin, downloadPlugin, notifyUser, refreshProfiles, listProfilePlugins } =
    useHarness();
  const lang = state.lang;

  const [filter, setFilter] = useState<MarketType | "ALL">("ALL");
  const [items, setItems] = useState<CatalogItem[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // 每条目录项一个状态机；键为 capCode。
  const [states, setStates] = useState<Record<string, InstallState>>({});
  // 当前 profile 已安装的依赖名（小写匹配），用于标记「已安装」。
  const [installedNames, setInstalledNames] = useState<Set<string>>(new Set());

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

  // 读取当前 profile 的已装插件，让目录能标出「已安装」（而不是只有本次会话的记忆）。
  useEffect(() => {
    if (!state.marketOpen || !state.activeProfile) return;
    let cancelled = false;
    void (async () => {
      try {
        const result = await listProfilePlugins(state.activeProfile);
        if (cancelled) return;
        setInstalledNames(new Set(result.plugins.map((p) => p.name.toLowerCase())));
      } catch {
        // 读不到已装列表不影响浏览，仅不显示「已安装」标记。
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [state.marketOpen, state.activeProfile, listProfilePlugins]);

  if (!state.marketOpen) return null;

  async function handleInstall(item: CatalogItem): Promise<void> {
    const profile = state.activeProfile;
    // installSpec 才是真正能装的东西（capCode 只是能力标识，在 npm 上不存在）；
    // 而 installMethod === "server" 时由管控端存储分发：先下载 .tgz 再本地 file: 安装。
    if (!profile || !installable(item.capType)) return;
    let spec: string;
    if (item.installMethod === "server") {
      spec = "";
    } else if (item.installSpec) {
      spec = item.installSpec;
    } else {
      return;
    }
    setStates((prev) => ({ ...prev, [item.capCode]: { kind: "running" } }));
    try {
      if (spec === "") {
        // server 分发：先下载到本机缓存，再交回 installPlugin 以 file: 规格安装。
        const localPath = await downloadPlugin(item.capCode, item.version);
        spec = `file:${localPath}`;
      }
      const outcome = await installPlugin(profile, spec, item.capCode);
      if (outcome.ok) {
        setStates((prev) => ({
          ...prev,
          [item.capCode]: { kind: "done", installed: outcome.installed ?? spec },
        }));
        await refreshProfiles();
        notifyUser(t("market.installedTitle"), t("market.installed", { name: item.name, profile }));
      } else {
        const message = outcome.message ?? t("market.installFailUnknown");
        setStates((prev) => ({ ...prev, [item.capCode]: { kind: "failed", message } }));
        notifyUser(t("market.installFailTitle"), t("market.installFail", { name: item.name, msg: message }));
      }
    } catch (e) {
      const message = errorMessage(e);
      setStates((prev) => ({ ...prev, [item.capCode]: { kind: "failed", message } }));
      notifyUser(t("market.installFailTitle"), t("market.installFail", { name: item.name, msg: message }));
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
            // 无安装规格 = 该条目暂不可一键安装（例：插件尚未发布到 npm）；
            // 但 installMethod === "server" 由管控端存储分发，无需 npm 规格。
            const hasSpec = Boolean(item.installSpec);
            const fromServer = item.installMethod === "server";
            const installableHere = canInstall && (hasSpec || fromServer);
            const st = states[item.capCode];
            const running = st?.kind === "running";
            const done = st?.kind === "done";
            const failed = st?.kind === "failed";
            // 已安装判定：本会话装成功过，或当前 profile 的依赖里已有同名包。
            const alreadyInstalled =
              done ||
              installedNames.has(item.installSpec?.toLowerCase() ?? "") ||
              installedNames.has(item.capCode.toLowerCase());
            const tags = item.tags
              ? item.tags
                  .split(",")
                  .map((s) => s.trim())
                  .filter(Boolean)
              : [];
            const disabledReason = !state.activeProfile
              ? t("market.installNoProfile")
              : !hasSpec && !fromServer
                ? t("market.installNoSpec")
                : null;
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
                {fromServer ? (
                  <p className="recipe-source-hint">
                    {t("market.installSource")}: <code>{t("market.sourceServer")}</code>
                  </p>
                ) : item.installSpec ? (
                  <p className="recipe-source-hint">
                    {t("market.installSource")}: <code>{item.installSpec}</code>
                  </p>
                ) : null}
                {/* 安装结果就地展示：成功 / 失败（含原因），不依赖系统通知。 */}
                {done && (
                  <p className="recipe-install-result ok" role="status">
                    {t("market.installed", { name: item.name, profile: state.activeProfile })}
                  </p>
                )}
                {failed && (
                  <p className="recipe-install-result fail" role="alert">
                    {t("market.installFail", { name: item.name, msg: st.message })}
                  </p>
                )}
                <div className="recipe-actions">
                  {canInstall ? (
                    <button
                      className="primary-button compact-button"
                      id={`install-market-${item.capCode}`}
                      disabled={running || alreadyInstalled || !installableHere}
                      title={disabledReason ?? (alreadyInstalled ? t("market.installedShort") : t("market.install"))}
                      onClick={() => void handleInstall(item)}
                    >
                      {done || alreadyInstalled
                        ? t("market.installedShort")
                        : running
                          ? t("market.installing")
                          : t("market.install")}
                    </button>
                  ) : (
                    <span className="recipe-hint">{t("market.recipeHint")}</span>
                  )}
                  {!hasSpec && canInstall && !fromServer && (
                    <span className="recipe-hint">{t("market.installNoSpec")}</span>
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
