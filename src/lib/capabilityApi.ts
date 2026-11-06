// 能力生态分析 API：复用 dsh-manager 的 /api/v1/capability/* 端点。
// 两个底层 Tauri 命令（cloud_capability_get / cloud_capability_upload）由 cloud.rs 提供，
// 仅允许 /api/v1/capability 前缀，上报自动注入 clientId/clientIp。
import { invoke } from "./tauri";

const BASE = "/api/v1/capability";

export type CapType = "PLUGIN" | "SKILL";

export interface CapabilityFilter {
  type?: CapType;
  rangeDays?: number;
  startTime?: string;
  endTime?: string;
  tenantId?: string;
  name?: string;
  capCode?: string;
}

export interface OverviewVO {
  type: string;
  count: number;
  installCount: number;
  invokeCount: number;
  useRatio: number | null;
  weekRatio: number | null;
  installWeekRatio: number | null;
  invokeWeekRatio: number | null;
  useRatioWeekRatio: number | null;
}

export interface TopItem {
  capCode: string;
  name: string;
  type: string;
  value: number;
}
export interface TopResult {
  metric: string;
  items: TopItem[];
}

export interface TrendItem {
  date: string;
  installCount: number;
  installGrowth: number | null;
  invokeCount: number;
  userCount: number;
}
export interface InstallTrendResult {
  metric: string;
  items: TrendItem[];
}
export interface InvokeTrendResult {
  items: TrendItem[];
}

export interface DistributionBucket {
  label: string;
  userCount: number;
  installCount: number;
}
export interface DistributionResult {
  metric: string;
  buckets: DistributionBucket[];
}

export interface DetailRow {
  capCode: string;
  name: string;
  type: string;
  invokeCount: number;
  userCount: number;
  useRatio: number;
  invokeSuccessRatio: number;
}
export interface DetailPage {
  list: DetailRow[];
  total: number;
  page: number;
  size: number;
}

/** 明细可排序列，与 dsh-manager 的 CapabilityService 白名单一一对应。 */
export type DetailSortBy = "invokeCount" | "userCount" | "useRatio" | "invokeSuccessRatio" | "name";
export type SortDir = "asc" | "desc";
export interface DetailSort {
  sortBy: DetailSortBy;
  sortDir: SortDir;
}

export interface TenantVO {
  id: string;
  name: string;
}
export interface TenantResult {
  list: TenantVO[];
}

export interface CapUsageItem {
  capCode?: string;
  capName?: string;
  capKind: CapType;
  capVersion?: string;
}

function toQuery(f: CapabilityFilter): [string, string][] {
  const q: [string, string][] = [];
  if (f.type) q.push(["type", f.type]);
  if (f.rangeDays != null) q.push(["rangeDays", String(f.rangeDays)]);
  if (f.startTime) q.push(["startTime", f.startTime]);
  if (f.endTime) q.push(["endTime", f.endTime]);
  if (f.tenantId) q.push(["tenantId", f.tenantId]);
  if (f.name) q.push(["name", f.name]);
  if (f.capCode) q.push(["capCode", f.capCode]);
  return q;
}

async function get<T>(path: string, query: [string, string][] = []): Promise<T> {
  return (await invoke("cloud_capability_get", { path, query })) as T;
}

export const capabilityApi = {
  getOverview: (f?: CapabilityFilter) => get<OverviewVO>(`${BASE}/overview`, toQuery(f ?? {})),
  getTop: (metric: string, f?: CapabilityFilter) =>
    get<TopResult>(`${BASE}/top`, [...toQuery(f ?? {}), ["metric", metric]]),
  getInstallTrend: (metric: string, f?: CapabilityFilter) =>
    get<InstallTrendResult>(`${BASE}/trend/install`, [...toQuery(f ?? {}), ["metric", metric]]),
  getInvokeTrend: (f?: CapabilityFilter) => get<InvokeTrendResult>(`${BASE}/trend/invoke`, toQuery(f ?? {})),
  getDistribution: (metric: string, f?: CapabilityFilter) =>
    get<DistributionResult>(`${BASE}/distribution`, [...toQuery(f ?? {}), ["metric", metric]]),
  getDetail: (page: number, size: number, f?: CapabilityFilter, sort?: DetailSort) => {
    const q: [string, string][] = [
      ...toQuery(f ?? {}),
      ["page", String(page)],
      ["size", String(size)],
    ];
    // 排序参数由后端白名单校验；不传时后端默认 useRatio DESC。
    if (sort) q.push(["sortBy", sort.sortBy], ["sortDir", sort.sortDir]);
    return get<DetailPage>(`${BASE}/detail`, q);
  },
  getTenants: () => get<TenantResult>(`${BASE}/tenants`),
  uploadUsed: (items: CapUsageItem[]) =>
    invoke("cloud_capability_upload", { path: `${BASE}/upload/used`, body: { items } }),
  uploadCalled: (items: CapUsageItem[]) =>
    invoke("cloud_capability_upload", { path: `${BASE}/upload/called`, body: { items } }),
};
