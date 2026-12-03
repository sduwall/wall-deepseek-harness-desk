// 配方广场云端化契约回归：配方必须完全来自管控端，客户端不得再保留内置兜底。
//
// 锁定四件事：
//   1) marketApi 提供 getRecipes()，走 capability/recipe/list（落在 cloud GET 白名单内）；
//   2) RecipesPanel 从云端拉取、无硬编码 RECIPES 常量，失败显示提示且列表为空；
//   3) 两端 i18n 均具备加载中/空/失败三条文案，样式有失败提示；
//   4) Rust cloud_capability_get 保持 /api/v1/capability 前缀白名单，无需为配方改 Rust。
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = dirname(dirname(fileURLToPath(import.meta.url)));
const read = (...p) => readFileSync(join(root, ...p), "utf8");

const api = read("src", "lib", "marketApi.ts");
const panel = read("src", "components", "RecipesPanel.tsx");
const chips = read("src", "components", "AssetChips.tsx");
const i18n = read("src", "i18n.js");
const css = read("public", "styles.css");
const cloud = read("src-tauri", "src", "cloud.rs");

const problems = [];
const expect = (condition, message) => { if (!condition) problems.push(message); };

// ── 1. marketApi 云端配方接口 ──
expect(api.includes("getRecipes"), "marketApi 缺少 getRecipes()");
expect(
  api.includes('path: `${BASE}/recipe/list`'),
  "getRecipes 必须请求 capability/recipe/list",
);
expect(api.includes("plugins?: string[]"), "云端配方类型缺少 plugins 字段");
expect(api.includes("skills?: string[]"), "云端配方类型缺少 skills 字段");
expect(!api.includes("bundles"), "云端配方类型不应再保留 bundles 字段");

// ── 2. 配方广场：云端拉取 + 无内置兜底 + 失败提示 ──
expect(panel.includes("getRecipes()"), "RecipesPanel 未从云端拉取配方");
expect(!/const\s+RECIPES\s*[:=]/.test(panel), "RecipesPanel 仍有硬编码 RECIPES 常量（不允许内置兜底）");
expect(
  /setRecipes\(\[\]\)/.test(panel) && /setLoadError\(/.test(panel),
  "拉取失败时必须清空配方列表并设置错误提示",
);
expect(panel.includes("recipes.loadFailed"), "失败分支未展示 loadFailed 文案");
expect(panel.includes("recipes.empty"), "空列表未展示 empty 文案");
// 失败时不应渲染列表：map 前需同时满足 !loadError
expect(
  /!loading\s*&&\s*!loadError\s*&&\s*recipes\.map/.test(panel),
  "配方列表渲染必须排除错误态",
);

// ── 2b. 列表 + 点击展开详情交互 ──
expect(panel.includes('className="recipe-list"'), "配方广场未改用列表容器 recipe-list");
expect(panel.includes("recipe-list-row"), "缺少可点击的配方列表行 recipe-list-row");
expect(panel.includes("aria-expanded"), "列表行缺少 aria-expanded 无障碍属性");
expect(panel.includes("recipe-list-detail"), "缺少展开后按需渲染的详情区 recipe-list-detail");
expect(
  /setExpanded\(isExpanded\s*\?\s*null\s*:\s*recipe\.recipeCode\)/.test(panel),
  "点击列表行应切换展开态",
);
expect(
  /isExpanded\s*\?\s*\([^)]*RecipeDetail/s.test(panel),
  "详情区应仅在展开时渲染（包名 chips 不默认平铺）",
);
// 插件与技能分组展示，导入时合并为安装规格（顺序：插件在前）
expect(panel.includes("recipes.plugins"), "详情区缺少「包含插件」分组");
expect(panel.includes("recipes.skills"), "详情区缺少「包含技能」分组");
expect(!panel.includes("recipe.bundles"), "RecipesPanel 不应再读 bundles");
expect(
  /\[\.\.\.\(recipe\.plugins \?\? \[\]\), \.\.\.\(recipe\.skills \?\? \[\]\)\]/.test(panel),
  "导入规格应按 plugins → skills 合并",
);
expect(panel.includes("recipes.assetCount"), "列表行缺少插件/技能数量徽标文案");
// 插件/技能清单必须折叠：默认只露前几条 + 「继续展示」，展开后可滚动、可筛选
expect(panel.includes("AssetChips"), "配方详情应复用共享的插件/技能清单组件");
expect(
  /const ASSET_PREVIEW_LIMIT\s*=\s*\d+/.test(chips),
  "缺少折叠阈值常量 ASSET_PREVIEW_LIMIT（上百个包不能全平铺）",
);
expect(chips.includes("specs.slice(0, preview)"), "折叠态未截断规格列表");
expect(chips.includes("recipes.showAll") && chips.includes("recipes.collapse"), "缺少展开/收起文案");
expect(chips.includes("bundle-list-scroll"), "展开态缺少可滚动容器");
expect(chips.includes("recipes.filterPlaceholder"), "条目过多时缺少筛选框文案");
expect(
  /\[\.\.\.\(recipe\.plugins \?\? \[\]\), \.\.\.\(recipe\.skills \?\? \[\]\)\]/.test(panel),
  "导入规格应按 plugins → skills 合并",
);
expect(
  css.includes(".bundle-list-scroll") && /max-height/.test(css),
  "styles.css 缺少展开清单的限高滚动样式",
);
expect(
  /stopPropagation\(\)/.test(panel),
  "详情区点击需阻止冒泡，避免点输入框/按钮时误折叠行",
);

// ── 3. 中英文案与样式 ──
for (const key of ["recipes.loadFailed", "recipes.empty", "recipes.loading", "recipes.plugins", "recipes.skills",
  "recipes.showAll", "recipes.collapse", "recipes.filterPlaceholder", "recipes.noMatch", "recipes.assetCount"]) {
  const count = i18n.split(`"${key}"`).length - 1;
  expect(count >= 2, `i18n 缺少中英双份文案：${key}（找到 ${count} 份）`);
}
expect(!i18n.includes('"recipes.bundles"'), "i18n 不应保留 recipes.bundles 文案");
expect(!i18n.includes('"recipes.bundleCount"'), "i18n 不应保留 recipes.bundleCount 文案");
expect(css.includes(".recipe-load-error"), "styles.css 缺少 .recipe-load-error 失败提示样式");

// ── 4. Rust 白名单未放宽（配方复用现有 capability 前缀） ──
expect(
  cloud.includes('path.starts_with("/api/v1/capability")'),
  "cloud_capability_get 的 /api/v1/capability 前缀白名单被改动",
);

if (problems.length) {
  console.error("配方广场云端化契约失败：");
  for (const p of problems) console.error(" - " + p);
  process.exit(1);
}
console.log(`配方广场云端化契约通过（${api.length + panel.length} 字节源码核对）`);
