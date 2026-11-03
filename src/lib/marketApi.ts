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
