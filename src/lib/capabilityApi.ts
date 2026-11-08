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
  /**
   * 安装环境 / dsh Profile（可选）。
   * 不传 = 全部（默认，后端统计口径与改造前完全一致）；
   * 空串 = 只看「未指定」；具体值（如 web）= 只统计该环境。
   */
  profile?: string;
}

/** 「全部环境」哨兵：不下发 profile 参数。空串在后端表示「未指定」，不能复用。 */
export const ALL_PROFILES = "__ALL__";

export interface ProfileOption {
  value: string;
  label: string;
}

/** 把 /profiles 返回的原始环境值转成下拉选项（首项固定「全部环境」）。 */
export function toProfileOptions(values: string[] | null | undefined): ProfileOption[] {
  return [
    { value: ALL_PROFILES, label: "全部环境" },
    ...(values ?? []).map((v) => ({ value: v, label: v.trim() ? v : "未指定" })),
  ];
}

/** 清单行 / 标题里的环境文案。 */
export function profileLabel(value: string | null | undefined): string {
  if (value == null || value === ALL_PROFILES) return "全部环境";
  return value.trim() ? value : "未指定";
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

/**
 * 版本号规整：只接受 semver 规格，非版本规格一律返回 undefined（该项不参与上报）。
 *
 * profile 的 dependencies 里除了 `^1.2.3`，还会有 `link:/path/to/pkg`、
 * `file:C:/.../pkg-1.2.3.tgz`、`workspace:*`、`git+https://...` 等规格。
 * 旧实现 `raw.replace(/[^0-9.]/g, "")` 会把**路径里的数字和点**拼成假版本：
 *   `file:C:/.../lodash-4.17.21.tgz` → `..4.17.21.`，`link:/...` → 空串；
 * 同时会把 `1.2.3-rc.2` 削成 `1.2.3.2`（预发布标识被当成杂字符丢掉）。
 * 这里改为白名单提取：允许 `^ ~ >= <= v` 等范围前缀，保留 prerelease / build metadata，
 * 其余规格（尤其带 `:` 的路径类）判为无版本；真实版本由 Rust 从已安装包的
 * package.json 读取后传入，读不到版本的能力项会被跳过，而不是上报空版本。
 */
const SEMVER_SPEC =
  /^[v^~><=\s]*(\d+\.\d+\.\d+(?:-[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?)$/;
const NON_VERSION_SPEC = /\b(?:file|link|workspace|git|npm|https?):/i;

export function normalizeCapVersion(raw: unknown): string | undefined {
  if (typeof raw !== "string") return undefined;
  const spec = raw.trim();
  if (!spec || NON_VERSION_SPEC.test(spec)) return undefined;
  return SEMVER_SPEC.exec(spec)?.[1];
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
  // 空串有语义（「未指定」环境），必须用 !== undefined 而不是 truthy 判断。
  if (f.profile !== undefined) q.push(["profile", f.profile]);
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
  /** 安装环境下拉原始值（含空串「未指定」）；前端自行补首项「全部」。 */
  getProfiles: () => get<string[]>(`${BASE}/profiles`),
  // profile 是当前激活的 dsh 环境（如 web）：服务端按 (clientId, profile, capCode)
  // 存快照，切换环境上报不会互相覆盖。userId/userName/clientId/clientIp 由 Rust
  // 的 cloud_capability_upload 统一注入，这里只负责业务字段。
  uploadUsed: (items: CapUsageItem[], profile: string) =>
    invoke("cloud_capability_upload", { path: `${BASE}/upload/used`, body: { items, profile } }),
  uploadCalled: (items: CapUsageItem[], profile: string) =>
    invoke("cloud_capability_upload", { path: `${BASE}/upload/called`, body: { items, profile } }),
};
