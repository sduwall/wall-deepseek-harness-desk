// 插件市场 API：复用 dsh-manager 的 /api/v1/capability/catalog/* 端点。
// 底层 Tauri 命令（cloud_capability_get）由 cloud.rs 提供，仅允许 /api/v1/capability 前缀。
import { invoke } from "./tauri";

const BASE = "/api/v1/capability";

export type MarketType = "PLUGIN" | "SKILL" | "RECIPE";

export interface CatalogItem {
  id: number;
  capCode: string;
  name: string;
  description: string;
  capType: MarketType;
  version: string;
  author: string;
  downloadUrl: string;
  /**
   * 真正可安装的 pnpm 依赖规格（npm 包名 / git+URL#path:子目录）。
   * 与 capCode 严格区分：capCode 是能力标识，本身在 npm 上不存在。
   * 为空 = 该条目暂不可一键安装。
   */
  installSpec: string;
  installMethod: string;
  tags: string;
  cover: string;
  status: number;
  updateTime: string;
}

function toQuery(type?: MarketType): [string, string][] {
  const q: [string, string][] = [];
  if (type) q.push(["type", type]);
  return q;
}

/** 拉取上架市场目录（CatalogController.list 直接返回 CatalogVO[]）。 */
export async function getMarketList(type?: MarketType): Promise<CatalogItem[]> {
  return (await invoke("cloud_capability_get", {
    path: `${BASE}/catalog/list`,
    query: toQuery(type),
  })) as CatalogItem[];
}

/**
 * 云端配方广场条目（与后端 RecipeVO 对齐）。
 * 一个配方 = 建议 profile 名 + N 个包规格 + 中英双语文案，由管控端维护。
 */
export interface CloudRecipe {
  id: number;
  recipeCode: string;
  titleZh: string;
  titleEn: string;
  descZh: string;
  descEn: string;
  suggestedProfile: string;
  bundles: string[];
  sortOrder: number;
  status: number;
  updateTime?: string;
}

/** 拉取上架配方广场目录（仅 status=1，按 sort_order 升序）。 */
export async function getRecipes(): Promise<CloudRecipe[]> {
  return (await invoke("cloud_capability_get", {
    path: `${BASE}/recipe/list`,
    query: [],
  })) as CloudRecipe[];
}
