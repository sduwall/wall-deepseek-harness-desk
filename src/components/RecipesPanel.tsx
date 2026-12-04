import { useEffect, useState } from "react";
import { useHarness } from "../store";
import { getRecipes, type CloudRecipe } from "../lib/marketApi";
import type { PluginInstallStatus, RecipeImportResult } from "../types";
import AssetChips from "./AssetChips";
import { CompatFixNotice } from "./CompatFixNotice";

type PluginState = "pending" | "installing" | "ok" | "fail";

function PluginRow({
  lang,
  name,
  state,
  message,
}: {
  lang: "zh" | "en";
  name: string;
  state: PluginState;
  message?: string;
}) {
  const { t } = useHarness();
  const label =
    state === "ok"
      ? t("recipes.pluginOk")
      : state === "fail"
        ? t("recipes.pluginFail")
        : state === "installing"
          ? t("recipes.pluginInstalling")
          : t("recipes.pluginPending");
  return (
    <li className={`plugin-status plugin-status-${state}`} key={name}>
      <span className="plugin-status-name">{name}</span>
      <span className="plugin-status-state">{label}</span>
      {state === "fail" && message ? (
        <p className="plugin-status-message">{message}</p>
      ) : null}
    </li>
  );
}

/** 列表行内的小型导入状态摘要：让用户不展开也能看到进度/结果。 */
function ImportSummary({
  importing,
  liveProgress,
  result,
}: {
  importing: boolean;
  liveProgress: PluginInstallStatus[] | undefined;
  result: RecipeImportResult | undefined;
}) {
  const { t } = useHarness();
  if (importing) {
    const done = liveProgress?.filter(Boolean).length ?? 0;
    const total = liveProgress?.length ?? 0;
    return <span className="recipe-row-badge recipe-row-badge-active">{t("recipes.importing")}{total > 0 ? ` ${done}/${total}` : ""}</span>;
  }
  if (!result) return null;
  if (result.error && result.plugins.length === 0) {
    return <span className="recipe-row-badge recipe-row-badge-fail" title={result.error}>{t("recipes.pluginFail")}</span>;
  }
  const ok = result.plugins.filter((p) => p.ok).length;
  const allOk = ok === result.plugins.length;
  return (
    <span className={`recipe-row-badge ${allOk ? "recipe-row-badge-ok" : "recipe-row-badge-fail"}`}>
      {allOk ? t("recipes.pluginOk") : t("recipes.pluginFail")} {ok}/{result.plugins.length}
    </span>
  );
}

function RecipeDetail({
  recipe,
  lang,
  name,
  onNameChange,
  importing,
  liveProgress,
  result,
  onImport,
}: {
  recipe: CloudRecipe;
  lang: "zh" | "en";
  name: string;
  onNameChange: (value: string) => void;
  importing: boolean;
  liveProgress: PluginInstallStatus[] | undefined;
  result: RecipeImportResult | undefined;
  onImport: () => void;
}) {
  const { t } = useHarness();
  const showLive = importing;
  // 安装顺序固定「插件在前、技能在后」，与管控端下发的分组一致。
  const specs = [...(recipe.plugins ?? []), ...(recipe.skills ?? [])];
  return (
    <div className="recipe-list-detail" onClick={(event) => event.stopPropagation()}>
      <div className="recipe-field">
        <label className="recipe-field-label" htmlFor={`recipe-name-${recipe.recipeCode}`}>
          {t("recipes.profileName")}
          <small>{t("recipes.profileNameDesc")}</small>
        </label>
        <input
          id={`recipe-name-${recipe.recipeCode}`}
          className="recipe-name-input"
          type="text"
          value={name}
          spellCheck={false}
          disabled={importing}
          onChange={(event) => onNameChange(event.target.value.trim())}
        />
      </div>
      <AssetChips label={t("recipes.plugins")} specs={recipe.plugins ?? []} />
      <AssetChips label={t("recipes.skills")} specs={recipe.skills ?? []} />
      <div className="recipe-actions">
        <button
          className="primary-button compact-button"
          id={`import-recipe-${recipe.recipeCode}`}
          disabled={importing || name.length === 0 || specs.length === 0}
          onClick={onImport}
        >
          {importing ? t("recipes.importing") : t("recipes.import")}
        </button>
      </div>
      {showLive ? (
        <div className="recipe-result recipe-result-live">
          <ul className="plugin-status-list">
            {specs.map((spec, index) => {
              const done = liveProgress && liveProgress[index];
              if (done) {
                return (
                  <PluginRow
                    key={spec}
                    lang={lang}
                    name={done.name}
                    state={done.ok ? "ok" : "fail"}
                    message={done.ok ? undefined : done.message}
                  />
                );
              }
              const isCurrent = !liveProgress || liveProgress.slice(0, index).every((p) => p);
              return (
                <PluginRow
                  key={spec}
                  lang={lang}
                  name={spec}
                  state={isCurrent ? "installing" : "pending"}
                />
              );
            })}
          </ul>
        </div>
      ) : result ? (
        <div className={`recipe-result${result.error && result.plugins.length === 0 ? " error" : ""}`}>
          {result.error && result.plugins.length === 0 ? (
            <p className="recipe-result-error">{result.error}</p>
          ) : (
            <ul className="plugin-status-list">
              {result.plugins.map((plugin) => (
                <PluginRow
                  key={plugin.name}
                  lang={lang}
                  name={plugin.name}
                  state={plugin.ok ? "ok" : "fail"}
                  message={plugin.ok ? undefined : plugin.message}
                />
              ))}
            </ul>
          )}
        </div>
      ) : null}
      {/* 安装失败时 dsh 的版本拒绝已由 Rust 侧上报成工单；这里显示状态并提供撤单。 */}
      {!importing && result ? (
        <CompatFixNotice targetType="RECIPE" targetCode={recipe.recipeCode} refreshKey={result} />
      ) : null}
    </div>
  );
}

export function RecipesPanel() {
  const { state, t, closePanels, importRecipe } = useHarness();
  const lang = state.lang;

  // 配方目录完全来自管控端：拉不到时显示失败提示，列表为空（不保留内置兜底）。
  const [recipes, setRecipes] = useState<CloudRecipe[]>([]);
  const [loading, setLoading] = useState(false);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [names, setNames] = useState<Record<string, string>>({});
  const [importing, setImporting] = useState<string | null>(null);
  const [results, setResults] = useState<Record<string, RecipeImportResult>>({});
  const [expanded, setExpanded] = useState<string | null>(null);

  useEffect(() => {
    if (!state.recipesOpen) return;
    let cancelled = false;
    setLoading(true);
    setLoadError(null);
    void (async () => {
      try {
        const list = await getRecipes();
        if (cancelled) return;
        setRecipes(list);
        setNames(
          Object.fromEntries(list.map((r) => [r.recipeCode, r.suggestedProfile])),
        );
      } catch (e) {
        if (!cancelled) {
          setRecipes([]);
          setLoadError(e instanceof Error ? e.message : String(e));
        }
      } finally {
        if (!cancelled) setLoading(false);
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [state.recipesOpen]);

  if (!state.recipesOpen) return null;

  async function handleImport(recipe: CloudRecipe): Promise<void> {
    const name = names[recipe.recipeCode];
    if (!name || importing) return;
    setImporting(recipe.recipeCode);
    // 导入中的配方自动展开，方便实时看进度。
    setExpanded(recipe.recipeCode);
    try {
      const specs = [...(recipe.plugins ?? []), ...(recipe.skills ?? [])];
      const result = await importRecipe(name, specs, recipe.recipeCode);
      setResults((prev) => ({ ...prev, [recipe.recipeCode]: result }));
    } finally {
      setImporting(null);
    }
  }

  return (
    <section className="panel" id="recipes-panel" aria-label={t("recipes.title")}>
      <div className="panel-heading">
        <div>
          <span className="panel-kicker">RECIPES</span>
          <h2>{t("recipes.title")}</h2>
        </div>
        <div className="panel-actions">
          <button className="icon-button" id="close-recipes-button" title={t("recipes.closeTitle")} onClick={closePanels}>
            ×
          </button>
        </div>
      </div>
      <div className="recipe-intro">
        <p>{t("recipes.intro")}</p>
        <p className="recipe-note">{t("recipes.note")}</p>
      </div>
      {loadError ? (
        <p className="recipe-load-error" role="alert">
          {t("recipes.loadFailed")}
          <span className="recipe-load-error-detail" title={loadError}>{loadError}</span>
        </p>
      ) : null}
      {loading ? <p className="setting-note">{t("recipes.loading")}</p> : null}
      {!loading && !loadError && recipes.length === 0 ? (
        <>
          <p className="setting-note">{t("recipes.empty")}</p>
          <p className="recipe-note">{t("recipes.emptyHint")}</p>
        </>
      ) : null}
      <div className="recipe-list">
        {!loading &&
          !loadError &&
          recipes.map((recipe) => {
            const name = names[recipe.recipeCode];
            // 实时进度以后端广播的 profile 名称为键（与 recipeCode 不同）。
            const liveProgress = importing === recipe.recipeCode ? state.recipeProgress[name] : undefined;
            const isExpanded = expanded === recipe.recipeCode;
            const title = lang === "zh" ? recipe.titleZh : recipe.titleEn;
            const description = lang === "zh" ? recipe.descZh : recipe.descEn;
            return (
              <article
                className={`recipe-list-item${isExpanded ? " expanded" : ""}`}
                data-recipe-id={recipe.recipeCode}
                key={recipe.recipeCode}
              >
                <button
                  type="button"
                  className="recipe-list-row"
                  aria-expanded={isExpanded}
                  aria-controls={`recipe-detail-${recipe.recipeCode}`}
                  onClick={() => setExpanded(isExpanded ? null : recipe.recipeCode)}
                >
                  <span className="recipe-list-chevron" aria-hidden="true">{isExpanded ? "▾" : "▸"}</span>
                  <span className="recipe-list-main">
                    <span className="recipe-list-title-row">
                      <span className="recipe-list-title">{title}</span>
                      <span className="recipe-list-count">
                        {t("recipes.assetCount", {
                          plugins: recipe.plugins?.length ?? 0,
                          skills: recipe.skills?.length ?? 0,
                        })}
                      </span>
                    </span>
                    <span className="recipe-list-desc">{description}</span>
                  </span>
                  <ImportSummary
                    importing={importing === recipe.recipeCode}
                    liveProgress={liveProgress}
                    result={results[recipe.recipeCode]}
                  />
                </button>
                {isExpanded ? (
                  <div id={`recipe-detail-${recipe.recipeCode}`}>
                    <RecipeDetail
                      recipe={recipe}
                      lang={lang}
                      name={name}
                      onNameChange={(value) => setNames((prev) => ({ ...prev, [recipe.recipeCode]: value }))}
                      importing={importing === recipe.recipeCode}
                      liveProgress={liveProgress}
                      result={results[recipe.recipeCode]}
                      onImport={() => void handleImport(recipe)}
                    />
                  </div>
                ) : null}
              </article>
            );
          })}
      </div>
    </section>
  );
}
