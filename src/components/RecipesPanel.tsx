import { useState } from "react";
import { useHarness } from "../store";
import type { PluginInstallStatus, RecipeImportResult } from "../types";

interface Recipe {
  id: string;
  title: { zh: string; en: string };
  description: { zh: string; en: string };
  suggestedProfile: string;
  bundles: string[];
}

// 精选的 dsh 工作配方：每个配方 = 一个预配置的 profile（插件栈）。
// bundles 全部取自 dsh 0.2 真实可用的包（内置模板 + 实验性 bundle），
// 保证导入时可被 `dsh plugin --profile <name> add <pkg>` 实际安装。
//
// 注意：每个包都显式钉到 `0.2.0-rc.2`（各包的 npm `next` dist-tag）。
// 不钉版本时 `dsh plugin add` 会解析到 `latest` 标签，而 dsh 0.2 当前
// 多数包的 `latest` 仍是 0.0.1-rc.1，与 dsh 0.2 的 peerDependencies 不兼容，
// 会被 dsh 0.2 的版本安全检查拒绝安装。钉版本可确保导入成功。
const RECIPES: Recipe[] = [
  {
    id: "web-workbench",
    title: { zh: "默认 Web 工作台", en: "Default Web Workbench" },
    description: {
      zh: "标准网页版工作台：基础运行时 + Web 应用，开箱即用。",
      en: "The standard web workbench: base runtime plus the web app, ready to use.",
    },
    suggestedProfile: "wall-web",
    bundles: ["@deepseek-ai/dsh-base@0.2.0-rc.2", "@deepseek-ai/dsh-web-app@0.2.0-rc.2"],
  },
  {
    id: "agent-team",
    title: { zh: "智能体团队", en: "Agent Team" },
    description: {
      zh: "在 Web 工作台基础上加入智能体团队编排与定时任务能力。",
      en: "Adds agent-team orchestration and scheduled tasks on top of the web workbench.",
    },
    suggestedProfile: "wall-agent-team",
    bundles: [
      "@deepseek-ai/dsh-base@0.2.0-rc.2",
      "@deepseek-ai/dsh-web-app@0.2.0-rc.2",
      "@deepseek-ai/dsh-experimental-agent-team-profile@0.2.0-rc.2",
      "@deepseek-ai/dsh-experimental-schedule-bundle@0.2.0-rc.2",
    ],
  },
  {
    id: "voice-review",
    title: { zh: "语音输入 + 自动审阅", en: "Voice Input + Auto Review" },
    description: {
      zh: "加入语音输入与对话自动审阅实验能力。",
      en: "Adds experimental voice input and automatic conversation review.",
    },
    suggestedProfile: "wall-voice-review",
    bundles: [
      "@deepseek-ai/dsh-base@0.2.0-rc.2",
      "@deepseek-ai/dsh-web-app@0.2.0-rc.2",
      "@deepseek-ai/dsh-experimental-voice-input-bundle@0.2.0-rc.2",
      "@deepseek-ai/dsh-experimental-auto-review@0.2.0-rc.2",
    ],
  },
  {
    id: "acp",
    title: { zh: "ACP 协议工作台", en: "ACP Protocol Workbench" },
    description: {
      zh: "面向 Agent Client Protocol 的轻量工作台。",
      en: "A lightweight workbench for the Agent Client Protocol.",
    },
    suggestedProfile: "wall-acp",
    bundles: ["@deepseek-ai/dsh-base@0.2.0-rc.2", "@deepseek-ai/dsh-acp-app@0.2.0-rc.2"],
  },
];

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

function RecipeCard({
  recipe,
  lang,
  name,
  onNameChange,
  importing,
  liveProgress,
  result,
  onImport,
}: {
  recipe: Recipe;
  lang: "zh" | "en";
  name: string;
  onNameChange: (value: string) => void;
  importing: boolean;
  // 后端在导入过程中逐条广播的安装状态（按 profile 名称索引），导入进行中时实时渲染。
  liveProgress: PluginInstallStatus[] | undefined;
  result: RecipeImportResult | undefined;
  onImport: () => void;
}) {
  const { t } = useHarness();
  // 导入进行中：优先用实时进度；否则展示最终结果。
  const showLive = importing;
  return (
    <article className="recipe-card" data-recipe-id={recipe.id}>
      <div className="recipe-card-heading">
        <h3>{recipe.title[lang]}</h3>
      </div>
      <p className="recipe-desc">{recipe.description[lang]}</p>
      <div className="recipe-field">
        <label className="recipe-field-label" htmlFor={`recipe-name-${recipe.id}`}>
          {t("recipes.profileName")}
          <small>{t("recipes.profileNameDesc")}</small>
        </label>
        <input
          id={`recipe-name-${recipe.id}`}
          className="recipe-name-input"
          type="text"
          value={name}
          spellCheck={false}
          disabled={importing}
          onChange={(event) => onNameChange(event.target.value.trim())}
        />
      </div>
      <div className="recipe-field">
        <span className="recipe-field-label">{t("recipes.bundles")}</span>
        <div className="bundle-list">
          {recipe.bundles.map((bundle) => (
            <span className="bundle-chip" key={bundle}>
              {bundle}
            </span>
          ))}
        </div>
      </div>
      <div className="recipe-actions">
        <button
          className="primary-button compact-button"
          id={`import-recipe-${recipe.id}`}
          disabled={importing || name.length === 0}
          onClick={onImport}
        >
          {importing ? t("recipes.importing") : t("recipes.import")}
        </button>
      </div>
      {showLive ? (
        <div className="recipe-result recipe-result-live">
          <ul className="plugin-status-list">
            {recipe.bundles.map((bundle, index) => {
              const done = liveProgress && liveProgress[index];
              if (done) {
                return (
                  <PluginRow
                    key={bundle}
                    lang={lang}
                    name={done.name}
                    state={done.ok ? "ok" : "fail"}
                    message={done.ok ? undefined : done.message}
                  />
                );
              }
              // 尚未广播：第一个空位表示「正在安装」，其余为「排队中」。
              const isCurrent = !liveProgress || liveProgress.slice(0, index).every((p) => p);
              return (
                <PluginRow
                  key={bundle}
                  lang={lang}
                  name={bundle}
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
    </article>
  );
}

export function RecipesPanel() {
  const { state, t, closePanels, importRecipe } = useHarness();
  const lang = state.lang;
  const [names, setNames] = useState<Record<string, string>>(() =>
    Object.fromEntries(RECIPES.map((recipe) => [recipe.id, recipe.suggestedProfile])),
  );
  const [importing, setImporting] = useState<string | null>(null);
  const [results, setResults] = useState<Record<string, RecipeImportResult>>({});

  if (!state.recipesOpen) return null;

  async function handleImport(recipe: Recipe): Promise<void> {
    const name = names[recipe.id];
    if (!name || importing) return;
    setImporting(recipe.id);
    try {
      const result = await importRecipe(name, recipe.bundles);
      setResults((prev) => ({ ...prev, [recipe.id]: result }));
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
      <div className="recipe-grid">
        {RECIPES.map((recipe) => {
          const name = names[recipe.id];
          // 实时进度以后端广播的 profile 名称为键（与 recipe.id 不同）。
          const liveProgress = importing === recipe.id ? state.recipeProgress[name] : undefined;
          return (
            <RecipeCard
              key={recipe.id}
              recipe={recipe}
              lang={lang}
              name={name}
              onNameChange={(value) => setNames((prev) => ({ ...prev, [recipe.id]: value }))}
              importing={importing === recipe.id}
              liveProgress={liveProgress}
              result={results[recipe.id]}
              onImport={() => void handleImport(recipe)}
            />
          );
        })}
      </div>
    </section>
  );
}
