import { lazy, Suspense, useEffect, useState } from "react";
import { useHarness } from "../store";
import { LazyErrorBoundary } from "./LazyErrorBoundary";
import {
  capabilityApi,
  normalizeCapVersion,
  ALL_PROFILES,
  toProfileOptions,
  profileLabel,
  type CapType,
  type OverviewVO,
  type TopResult,
  type InstallTrendResult,
  type InvokeTrendResult,
  type DistributionResult,
  type DetailPage,
  type DetailSortBy,
  type SortDir,
  type TenantResult,
  type ProfileOption,
  type CapUsageItem,
} from "../lib/capabilityApi";

const RANGES = [7, 30, 90];
/** 能力明细分页大小（与后端 size 上限一致，翻页只重拉明细）。 */
const PAGE_SIZE = 10;

/**
 * recharts 走懒加载（标准实践）：图表实现隔离在独立模块，
 * 打包成独立 chunk —— 只有真正要渲染趋势图时才下载/解析，
 * 首屏主包不再包含 recharts + d3。
 */
const LazyTrendChart = lazy(() => import("./CapabilityTrendChart"));

/** 图表 chunk 预取：面板打开即在后台拉取，等数据到达时图表秒出。 */
function prefetchTrendChart(): void {
  void import("./CapabilityTrendChart").catch(() => {
    /* 预取失败忽略，真正渲染时 lazy 会再次尝试 */
  });
}

/** 图表加载中的骨架屏（占位高度与真实图表一致，避免布局跳动）。 */
function ChartSkeleton() {
  return <div className="cap-chart-skeleton" aria-hidden="true" />;
}


function errorMessage(e: unknown): string {
  if (e instanceof Error) return e.message;
  return String(e);
}

function pct(v: number | null): string {
  return v == null ? "—" : `${v.toFixed(1)}%`;
}

function delta(v: number | null): string {
  if (v == null) return "新增";
  return `${v >= 0 ? "+" : ""}${v.toFixed(1)}%`;
}

function BarList({
  items,
  getLabel,
  getV,
  unit = "",
}: {
  items: Array<Record<string, unknown>>;
  getLabel: (it: Record<string, unknown>) => string;
  getV: (it: Record<string, unknown>) => number;
  unit?: string;
}) {
  const max = Math.max(1, ...items.map(getV));
  if (items.length === 0) return <p className="setting-note">{""}</p>;
  return (
    <div className="cap-bar-list">
      {items.map((it, i) => {
        const v = getV(it);
        return (
          <div className="cap-bar-row" key={i}>
            <span className="cap-bar-label" title={getLabel(it)}>
              {getLabel(it)}
            </span>
            <span className="cap-bar-track">
              <span className="cap-bar-fill" style={{ width: `${((v / max) * 100).toFixed(1)}%` }} />
            </span>
            <span className="cap-bar-val">
              {v}
              {unit}
            </span>
          </div>
        );
      })}
    </div>
  );
}

export function CapabilityAnalyticsPanel() {
  const { state, t, closePanels, listProfilePlugins, listInstalledSkills, notifyUser } = useHarness();

  const [type, setType] = useState<CapType>("PLUGIN");
  const [rangeDays, setRangeDays] = useState<number>(7);
  const [tenantId, setTenantId] = useState<string>("");
  const [tenants, setTenants] = useState<TenantResult["list"]>([]);
  // 安装环境筛选：默认「全部环境」不下发 profile，统计口径与改造前完全一致。
  const [profileFilter, setProfileFilter] = useState<string>(ALL_PROFILES);
  const [profileOptions, setProfileOptions] = useState<ProfileOption[]>(toProfileOptions([]));

  const [overview, setOverview] = useState<OverviewVO | null>(null);
  const [top, setTop] = useState<TopResult | null>(null);
  const [installTrend, setInstallTrend] = useState<InstallTrendResult | null>(null);
  const [invokeTrend, setInvokeTrend] = useState<InvokeTrendResult | null>(null);
  const [distribution, setDistribution] = useState<DistributionResult | null>(null);
  const [detail, setDetail] = useState<DetailPage | null>(null);

  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  // 上报结果在页面内常驻，直到下次上报或手动关闭：系统原生通知受总开关 / 窗口焦点门控，
  // 且失败时静默，不能作为唯一的成功/失败反馈通道。
  const [snapshotResult, setSnapshotResult] = useState<{ ok: boolean; text: string } | null>(null);

  // 明细排序：默认与管控端一致（安装成功率降序），筛选栏下拉与表头点击共用这两个状态。
  const [sortBy, setSortBy] = useState<DetailSortBy>("useRatio");
  const [sortDir, setSortDir] = useState<SortDir>("desc");
  const [page, setPage] = useState(1);
  const [detailLoading, setDetailLoading] = useState(false);
  const [detailError, setDetailError] = useState<string | null>(null);

  const filter = {
    type,
    rangeDays,
    tenantId: tenantId || undefined,
    ...(profileFilter === ALL_PROFILES ? {} : { profile: profileFilter }),
  };
  const totalPages = Math.max(1, Math.ceil((detail?.total ?? 0) / PAGE_SIZE));

  // 打开时拉一次租户下拉，同时预取图表 chunk（recharts 体积大，
  // 后台预取让趋势图在数据到达时无需等待加载）。
  useEffect(() => {
    if (!state.capabilityOpen) return;
    prefetchTrendChart();
    let cancelled = false;
    void capabilityApi
      .getTenants()
      .then((r) => {
        if (!cancelled) setTenants(r.list);
      })
      .catch(() => {
        /* 租户下拉失败不阻断分析主流程 */
      });
    void capabilityApi
      .getProfiles()
      .then((values) => {
        if (!cancelled) setProfileOptions(toProfileOptions(values));
      })
      .catch(() => {
        /* 环境下拉失败时保留「全部环境」选项，不影响默认口径 */
      });
    return () => {
      cancelled = true;
    };
  }, [state.capabilityOpen]);

  // 筛选条件变化（或面板打开）时重载总览/趋势/分布。明细单独拉取，
  // 这样切换排序只发 1 个请求，不会重算与排序无关的 5 个接口。
  useEffect(() => {
    if (!state.capabilityOpen) return;
    let cancelled = false;
    setLoading(true);
    setError(null);
    void (async () => {
      try {
        const [ov, tp, it, ivt, dist] = await Promise.all([
          capabilityApi.getOverview(filter),
          capabilityApi.getTop("invokeCount", filter),
          capabilityApi.getInstallTrend("installGrowth", filter),
          capabilityApi.getInvokeTrend(filter),
          capabilityApi.getDistribution("INSTALL_DIST", filter),
        ]);
        if (cancelled) return;
        setOverview(ov);
        setTop(tp);
        setInstallTrend(it);
        setInvokeTrend(ivt);
        setDistribution(dist);
      } catch (e) {
        if (!cancelled) setError(errorMessage(e));
      } finally {
        if (!cancelled) setLoading(false);
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [state.capabilityOpen, type, rangeDays, tenantId, profileFilter]);

  // 明细分页/排序：与总览解耦，排序或筛选变化都回到第 1 页重新拉取。
  useEffect(() => {
    if (!state.capabilityOpen) return;
    let cancelled = false;
    setDetailLoading(true);
    setDetailError(null);
    void capabilityApi
      .getDetail(page, PAGE_SIZE, filter, { sortBy, sortDir })
      .then((dt) => {
        if (cancelled) return;
        setDetail(dt);
        // 目录被其它节点删减导致当前页越界时回到第 1 页，避免停在空白页。
        if (dt.list.length === 0 && page > 1) setPage(1);
      })
      .catch((e: unknown) => {
        if (!cancelled) setDetailError(errorMessage(e));
      })
      .finally(() => {
        if (!cancelled) setDetailLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [state.capabilityOpen, type, rangeDays, tenantId, profileFilter, sortBy, sortDir, page]);

  if (!state.capabilityOpen) return null;

  async function handleSnapshot(): Promise<void> {
    if (!state.activeProfile || busy) return;
    setBusy(true);
    setSnapshotResult(null);
    const at = new Date().toLocaleTimeString();
    try {
      const [pluginRes, skillRes] = await Promise.all([
        listProfilePlugins(state.activeProfile),
        listInstalledSkills(),
      ]);
      // dsh 自带的核心运行时（@deepseek-ai/dsh-base 等）不是用户安装的能力，
      // 过滤掉，避免把运行时当成插件写进能力目录与快照。
      // dependencies 里的值只是安装规格（file:/link:/workspace: 都不是版本），
      // installedVersion 才是从已安装包 package.json 读到的真实版本。
      const candidates = [
        ...(pluginRes.plugins || [])
          .filter((p) => !p.protected && !p.name.startsWith("@deepseek-ai/"))
          .map((p) => ({
            capCode: p.name,
            capName: p.name,
            capKind: "PLUGIN" as CapType,
            rawVersion: p.installedVersion ?? p.version,
          })),
        ...(skillRes.skills || []).map((s) => ({
          capCode: s.name,
          capName: s.name,
          capKind: "SKILL" as CapType,
          rawVersion: s.version,
        })),
      ];
      // 能力项必须有版本：读不到有效 semver 的项直接跳过，不上传「无版本」脏数据。
      // 同类型同编码只保留一条；插件与技能同名则各留一条（capKind 不同）。
      const seen = new Set<string>();
      const items: CapUsageItem[] = [];
      let skipped = 0;
      for (const c of candidates) {
        const key = `${c.capKind}:${c.capCode}`;
        if (seen.has(key)) continue;
        seen.add(key);
        const capVersion = normalizeCapVersion(c.rawVersion);
        if (!capVersion) {
          skipped += 1;
          continue;
        }
        items.push({
          capCode: c.capCode,
          capName: c.capName,
          capKind: c.capKind,
          capVersion,
        });
      }
      // 有能力却全部缺版本时不发请求：空快照会把服务端在用清单整体清零。
      if (candidates.length > 0 && items.length === 0) {
        const text = `${t("capability.snapshotAllSkipped", { count: skipped })} · ${at}`;
        setSnapshotResult({ ok: false, text });
        notifyUser(t("capability.snapshotFailTitle"), text);
        return;
      }
      // 带上当前激活的 dsh Profile：服务端据此区分 web / test 等环境的快照。
      const profile = state.activeProfile;
      await capabilityApi.uploadUsed(items, profile);
      const pluginCount = items.filter((it) => it.capKind === "PLUGIN").length;
      const skippedNote = skipped > 0
        ? ` · ${t("capability.snapshotSkipped", { count: skipped })}`
        : "";
      const text = items.length > 0
        ? `${t("capability.snapshotOk", {
            count: items.length,
            plugins: pluginCount,
            skills: items.length - pluginCount,
            profile,
          })}${skippedNote} · ${at}`
        : t("capability.snapshotResultEmpty", { time: at, profile });
      setSnapshotResult({ ok: true, text });
      notifyUser(t("capability.snapshotOkTitle"), text);
    } catch (e) {
      const text = t("capability.snapshotFail", { msg: errorMessage(e) });
      setSnapshotResult({ ok: false, text });
      notifyUser(t("capability.snapshotFailTitle"), text);
    } finally {
      setBusy(false);
    }
  }

  /** 表头点击：同列切换升降序；换列时数值列默认降序、名称默认升序。换排序回到第 1 页。 */
  function toggleSort(key: DetailSortBy): void {
    setPage(1);
    if (sortBy === key) {
      setSortDir((d) => (d === "asc" ? "desc" : "asc"));
    } else {
      setSortBy(key);
      setSortDir(key === "name" ? "asc" : "desc");
    }
  }

  /** 可排序表头：与筛选栏下拉共用同一状态，箭头指示当前列与方向。 */
  function sortHeader(key: DetailSortBy, label: string) {
    const active = sortBy === key;
    const ariaSort: "none" | "ascending" | "descending" = active
      ? sortDir === "asc" ? "ascending" : "descending"
      : "none";
    return (
      <th aria-sort={ariaSort}>
        <button
          type="button"
          className={`cap-sort-th${active ? " active" : ""}`}
          onClick={() => toggleSort(key)}
          title={t("capability.sortHeaderTip")}
        >
          {label}
          <span className="cap-sort-arrow">{active ? (sortDir === "asc" ? "↑" : "↓") : ""}</span>
        </button>
      </th>
    );
  }

  return (
    <section className="panel" id="capability-panel" aria-label={t("capability.title")}>
      <div className="panel-heading">
        <div>
          <span className="panel-kicker">CAPABILITY</span>
          <h2>{t("capability.title")}</h2>
        </div>
        <div className="panel-actions">
          <button
            className="toolbar-button"
            id="capability-snapshot-button"
            disabled={busy || !state.activeProfile}
            onClick={() => void handleSnapshot()}
            title={state.activeProfile ? t("capability.snapshot") : t("capability.snapshotNoProfile")}
          >
            {busy ? t("capability.snapshotting") : t("capability.snapshot")}
          </button>
          <button className="icon-button" id="close-capability-button" title={t("capability.closeTitle")} onClick={closePanels}>
            ×
          </button>
        </div>
      </div>

      {snapshotResult && (
        <div
          className={`cap-snapshot-result ${snapshotResult.ok ? "ok" : "fail"}`}
          role="status"
          aria-live="polite"
        >
          <span className="cap-snapshot-mark" aria-hidden="true">{snapshotResult.ok ? "✓" : "!"}</span>
          <div className="cap-snapshot-text">
            <div className="cap-snapshot-message">{snapshotResult.text}</div>
            {snapshotResult.ok && (
              <div className="cap-snapshot-note">{t("capability.snapshotResultNote")}</div>
            )}
          </div>
          <button
            type="button"
            className="cap-snapshot-dismiss"
            title={t("capability.snapshotDismiss")}
            aria-label={t("capability.snapshotDismiss")}
            onClick={() => setSnapshotResult(null)}
          >
            ×
          </button>
        </div>
      )}

      <div className="cap-filterbar">
        <div className="cap-seg" role="group" aria-label={t("capability.filterType")}>
          {(["PLUGIN", "SKILL"] as CapType[]).map((tp) => (
            <button
              key={tp}
              className={`cap-seg-btn${type === tp ? " active" : ""}`}
              onClick={() => { setType(tp); setPage(1); }}
            >
              {tp === "PLUGIN" ? t("capability.typePlugin") : t("capability.typeSkill")}
            </button>
          ))}
        </div>
        <select
          className="cap-select"
          aria-label={t("capability.filterRange")}
          value={rangeDays}
          onChange={(e) => { setRangeDays(Number(e.target.value)); setPage(1); }}
        >
          {RANGES.map((r) => (
            <option key={r} value={r}>
              {t(`capability.range${r}`)}
            </option>
          ))}
        </select>
        <select
          className="cap-select"
          aria-label={t("capability.filterTenant")}
          value={tenantId}
          onChange={(e) => { setTenantId(e.target.value); setPage(1); }}
        >
          {tenants.map((tn) => (
            <option key={tn.id} value={tn.id}>
              {tn.name}
            </option>
          ))}
        </select>
        <select
          className="cap-select"
          aria-label={t("capability.filterProfile")}
          value={profileFilter}
          onChange={(e) => { setProfileFilter(e.target.value); setPage(1); }}
        >
          {profileOptions.map((o) => (
            <option key={o.value} value={o.value}>
              {o.label}
            </option>
          ))}
        </select>
        <span className="cap-sort-label">{t("capability.sortLabel")}</span>
        <select
          className="cap-select"
          aria-label={t("capability.sortBy")}
          value={sortBy}
          onChange={(e) => { setSortBy(e.target.value as DetailSortBy); setPage(1); }}
        >
          <option value="invokeCount">{t("capability.sortInvoke")}</option>
          <option value="userCount">{t("capability.sortUser")}</option>
          <option value="useRatio">{t("capability.sortUseRatio")}</option>
          <option value="invokeSuccessRatio">{t("capability.sortInvokeRatio")}</option>
          <option value="name">{t("capability.sortName")}</option>
        </select>
        <select
          className="cap-select"
          aria-label={t("capability.sortDir")}
          value={sortDir}
          onChange={(e) => { setSortDir(e.target.value as SortDir); setPage(1); }}
        >
          <option value="desc">{t("capability.sortDesc")}</option>
          <option value="asc">{t("capability.sortAsc")}</option>
        </select>
      </div>

      <div className="cap-scroll">
      {loading && <p className="setting-note">{t("capability.loading")}</p>}
      {error && <p className="setting-note" style={{ color: "var(--danger)" }}>{error}</p>}

      {!loading && !error && overview && (
        <>
          <div className="cap-metric-grid">
            <div className="recipe-card cap-metric">
              <span className="cap-metric-label">{t("capability.cardCount")}</span>
              <span className="cap-metric-value">{overview.count}</span>
              <span className="cap-metric-delta">{t("capability.weekRatio")} {delta(overview.weekRatio)}</span>
            </div>
            <div className="recipe-card cap-metric">
              <span className="cap-metric-label">{t("capability.cardInstall")}</span>
              <span className="cap-metric-value">{overview.installCount}</span>
              <span className="cap-metric-delta">{t("capability.weekRatio")} {delta(overview.installWeekRatio)}</span>
            </div>
            <div className="recipe-card cap-metric">
              <span className="cap-metric-label">{t("capability.cardInvoke")}</span>
              <span className="cap-metric-value">{overview.invokeCount}</span>
              <span className="cap-metric-delta">{t("capability.weekRatio")} {delta(overview.invokeWeekRatio)}</span>
            </div>
            <div className="recipe-card cap-metric">
              <span className="cap-metric-label">{t("capability.cardUseRatio")}</span>
              <span className="cap-metric-value">{pct(overview.useRatio)}</span>
              <span className="cap-metric-delta">{t("capability.weekRatio")} {delta(overview.useRatioWeekRatio)}</span>
            </div>
          </div>

          <div className="cap-section">
            <h3>{t("capability.topTitle")} · {profileLabel(profileFilter)}</h3>
            {top && top.items.length > 0 ? (
              <ul className="plugin-list">
                {top.items.map((it, i) => (
                  <li className="plugin-row" key={`${it.capCode}-${i}`}>
                    <span className="plugin-name">
                      {i + 1}. {it.name}
                    </span>
                    <span className="cap-bar-val">{it.value}</span>
                  </li>
                ))}
              </ul>
            ) : (
              <p className="setting-note">{t("capability.empty")}</p>
            )}
          </div>

          <div className="cap-section">
            <h3>{t("capability.trendInstall")}</h3>
            {installTrend && (
              <LazyErrorBoundary fallback={t("capability.chartLoadFailed")} retryLabel={t("common.retry")}>
                <Suspense fallback={<ChartSkeleton />}>
                  <LazyTrendChart
                    items={installTrend.items as unknown as Array<Record<string, unknown>>}
                    getLabel={(it) => String(it.date)}
                    getV={(it) => Number(it.installCount)}
                    variant="install"
                    emptyText={t("capability.empty")}
                  />
                </Suspense>
              </LazyErrorBoundary>
            )}
          </div>

          <div className="cap-section">
            <h3>{t("capability.trendInvoke")}</h3>
            {invokeTrend && (
              <LazyErrorBoundary fallback={t("capability.chartLoadFailed")} retryLabel={t("common.retry")}>
                <Suspense fallback={<ChartSkeleton />}>
                  <LazyTrendChart
                    items={invokeTrend.items as unknown as Array<Record<string, unknown>>}
                    getLabel={(it) => String(it.date)}
                    getV={(it) => Number(it.invokeCount)}
                    variant="invoke"
                    emptyText={t("capability.empty")}
                  />
                </Suspense>
              </LazyErrorBoundary>
            )}
          </div>

          <div className="cap-section">
            <h3>{t("capability.distribution")}</h3>
            {distribution && (
              <BarList
                items={distribution.buckets as unknown as Array<Record<string, unknown>>}
                getLabel={(it) => String(it.label)}
                getV={(it) => Number(it.installCount)}
              />
            )}
          </div>

          <div className="cap-section">
            <div className="cap-detail-head">
              <h3>{t("capability.detailTitle")}</h3>
              {detail && (
                <span className="cap-detail-meta">
                  {t("capability.detailSummary", { total: detail.total })}
                  {detailLoading ? ` · ${t("capability.loading")}` : ""}
                </span>
              )}
            </div>
            {detailError && <p className="setting-note" style={{ color: "var(--danger)" }}>{detailError}</p>}
            {detail && detail.list.length > 0 ? (
              <table className="cap-table" aria-busy={detailLoading}>
                <thead>
                  <tr>
                    {sortHeader("name", t("capability.colName"))}
                    <th>{t("capability.colType")}</th>
                    <th>{t("capability.colProfile")}</th>
                    {sortHeader("invokeCount", t("capability.colInvoke"))}
                    {sortHeader("userCount", t("capability.colUser"))}
                    {sortHeader("useRatio", t("capability.colUseRatio"))}
                    {sortHeader("invokeSuccessRatio", t("capability.colInvokeRatio"))}
                  </tr>
                </thead>
                <tbody>
                  {detail.list.map((row) => (
                    <tr key={row.capCode}>
                      <td className="cap-cell-name">{row.name}</td>
                      <td>{row.type}</td>
                      <td>{profileLabel(profileFilter)}</td>
                      <td>{row.invokeCount}</td>
                      <td>{row.userCount}</td>
                      <td>{pct(row.useRatio)}</td>
                      <td>{pct(row.invokeSuccessRatio)}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            ) : (
              <p className="setting-note">{t("capability.empty")}</p>
            )}
            {detail && detail.list.length > 0 && (
              <div className="cap-pager">
                <button
                  className="toolbar-button"
                  type="button"
                  disabled={detailLoading || page <= 1}
                  onClick={() => setPage((p) => Math.max(1, p - 1))}
                >
                  {t("capability.pagePrev")}
                </button>
                <span className="cap-detail-meta">
                  {t("capability.pageInfo", { page, pages: totalPages })}
                </span>
                <button
                  className="toolbar-button"
                  type="button"
                  disabled={detailLoading || page >= totalPages}
                  onClick={() => setPage((p) => Math.min(totalPages, p + 1))}
                >
                  {t("capability.pageNext")}
                </button>
              </div>
            )}
          </div>
        </>
      )}
      </div>
    </section>
  );
}
