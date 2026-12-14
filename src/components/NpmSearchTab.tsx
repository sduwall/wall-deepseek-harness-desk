import { useEffect, useRef, useState } from "react";
import { useHarness } from "../store";
import type { LocalInstallOutcome, NpmPackageHit } from "../types";

/**
 * npm 搜索 tab：直接查 npm 官方仓库并安装。
 *
 * 为什么单独一个 tab：插件市场（market）的数据全部来自管控端目录，管控端没上架 / 连不上
 * 就什么都装不了。这里走 registry.npmjs.org，与管控端解耦——管控端只承担「装完之后登记」
 * 的角色，登记失败（离线、未登录）会在 Rust 侧排队补报，不影响插件本身已经装好。
 */

type InstallState =
  | { kind: "running" }
  | { kind: "done"; uploaded: boolean; note?: string }
  | { kind: "failed"; message: string };

function errorMessage(error: unknown): string {
  if (error instanceof Error) return error.message;
  return String(error);
}

function installNote(t: (key: string, vars?: Record<string, string | number>) => string, r: LocalInstallOutcome): string {
  if (r.uploaded) return t("npmSearch.reported");
  if (r.uploadError) return t("npmSearch.reportQueued", { msg: r.uploadError });
  return "";
}

export function NpmSearchTab({
  installedNames,
  onInstalled,
}: {
  installedNames: Set<string>;
  onInstalled: () => void;
}) {
  const { state, t, searchNpmPackages, installNpmPlugin, notifyUser, refreshProfiles } = useHarness();

  const [query, setQuery] = useState("");
  const [submitted, setSubmitted] = useState("");
  const [items, setItems] = useState<NpmPackageHit[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [states, setStates] = useState<Record<string, InstallState>>({});
  const inputRef = useRef<HTMLInputElement | null>(null);

  // 进入 tab 自动聚焦输入框：这个 tab 的唯一动作就是「输入关键词 → 回车」。
  useEffect(() => {
    inputRef.current?.focus();
  }, []);

  async function runSearch(next: string): Promise<void> {
    const text = next.trim();
    if (!text) return;
    setLoading(true);
    setError(null);
    setSubmitted(text);
    try {
      const hits = await searchNpmPackages(text, 20);
      setItems(hits);
    } catch (e) {
      setItems([]);
      setError(errorMessage(e));
    } finally {
      setLoading(false);
    }
  }

  async function handleInstall(hit: NpmPackageHit): Promise<void> {
    if (!state.activeProfile) return;
    setStates((prev) => ({ ...prev, [hit.name]: { kind: "running" } }));
    try {
      const outcome = await installNpmPlugin(hit);
      if (outcome.ok) {
        const note = installNote(t, outcome);
        setStates((prev) => ({
          ...prev,
          [hit.name]: { kind: "done", uploaded: Boolean(outcome.uploaded), note },
        }));
        onInstalled();
        await refreshProfiles();
        notifyUser(t("market.installedTitle"), t("market.installed", { name: hit.name, profile: state.activeProfile }));
      } else {
        const message = outcome.message ?? t("market.installFailUnknown");
        setStates((prev) => ({ ...prev, [hit.name]: { kind: "failed", message } }));
        notifyUser(t("market.installFailTitle"), t("market.installFail", { name: hit.name, msg: message }));
      }
    } catch (e) {
      const message = errorMessage(e);
      setStates((prev) => ({ ...prev, [hit.name]: { kind: "failed", message } }));
      notifyUser(t("market.installFailTitle"), t("market.installFail", { name: hit.name, msg: message }));
    }
  }

  return (
    <>
      <div className="recipe-intro">
        <p>{t("npmSearch.intro")}</p>
        <p className="recipe-note">{t("npmSearch.note")}</p>
      </div>

      <div className="npm-search-bar">
        <input
          ref={inputRef}
          type="text"
          className="recipe-name-input"
          placeholder={t("npmSearch.placeholder")}
          value={query}
          spellCheck={false}
          onChange={(event) => setQuery(event.target.value)}
          onKeyDown={(event) => {
            if (event.key === "Enter") void runSearch(query);
          }}
        />
        <button
          className="primary-button compact-button"
          disabled={loading || !query.trim()}
          onClick={() => void runSearch(query)}
        >
          {loading ? t("npmSearch.searching") : t("npmSearch.search")}
        </button>
      </div>

      <div className="recipe-grid">
        {error && (
          <p className="setting-note" style={{ color: "var(--danger)" }}>
            {error}
          </p>
        )}
        {!error && !loading && submitted === "" && <p className="setting-note">{t("npmSearch.hint")}</p>}
        {!error && !loading && submitted !== "" && items.length === 0 && (
          <p className="setting-note">{t("npmSearch.empty")}</p>
        )}

        {items.map((hit) => {
          const st = states[hit.name];
          const running = st?.kind === "running";
          const done = st?.kind === "done";
          const failed = st?.kind === "failed";
          const installed = done || installedNames.has(hit.name.toLowerCase());
          return (
            <article className="recipe-card market-card" key={hit.name} data-npm-name={hit.name}>
              <div className="recipe-card-heading">
                <h3>{hit.name}</h3>
                <span className="recipe-version-badge">{hit.version}</span>
              </div>
              <div className="recipe-meta">
                <span className="recipe-type-badge">{t("npmSearch.typePlugin")}</span>
                <span className="recipe-author">
                  {t("market.author")}: {hit.author || "—"}
                </span>
              </div>
              <p className="recipe-desc">{hit.description || t("npmSearch.noDescription")}</p>
              {hit.keywords.length > 0 && (
                <div className="bundle-list">
                  {hit.keywords.map((keyword) => (
                    <span className="bundle-chip" key={keyword}>
                      {keyword}
                    </span>
                  ))}
                </div>
              )}
              <p className="recipe-source-hint" title={hit.npmUrl}>
                {t("market.installSource")}: <code>{`npm:${hit.name}@${hit.version}`}</code>
                {hit.source ? ` · ${hit.source}` : ""}
              </p>
              {done && (
                <p className="recipe-install-result ok" role="status">
                  {t("market.installed", { name: hit.name, profile: state.activeProfile })}
                  {st.note ? ` ${st.note}` : ""}
                </p>
              )}
              {failed && (
                <p className="recipe-install-result fail" role="alert" title={st.message}>
                  {t("market.installFail", { name: hit.name, msg: st.message })}
                </p>
              )}
              <div className="recipe-actions">
                <button
                  className="primary-button compact-button"
                  disabled={running || installed || !state.activeProfile}
                  title={
                    !state.activeProfile
                      ? t("market.installNoProfile")
                      : installed
                        ? t("market.installedShort")
                        : t("market.install")
                  }
                  onClick={() => void handleInstall(hit)}
                >
                  {installed ? t("market.installedShort") : running ? t("market.installing") : t("market.install")}
                </button>
                <a className="recipe-hint" href={hit.npmUrl} target="_blank" rel="noreferrer">
                  {t("npmSearch.openNpm")}
                </a>
              </div>
            </article>
          );
        })}
      </div>
    </>
  );
}