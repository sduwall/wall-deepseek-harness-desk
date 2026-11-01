/**
 * Recharts 趋势图（独立模块，供 CapabilityAnalyticsPanel 懒加载）。
 *
 * 为什么单独成文件：recharts + d3 体积较大（min 后 ~500KB），如果在本文件
 * 顶层静态 import，整包会被打进首屏主 chunk。这里把图表实现隔离到单独模块，
 * 由调用方用 `React.lazy(() => import("./CapabilityTrendChart"))` 动态引入，
 * 打包器会把它拆成独立 chunk —— 只有真正要渲染趋势图时才下载/执行。
 *
 * 主题跟随：描边/渐变/坐标轴经 public/styles.css 覆盖 `recharts-*` 类名，
 * 用 CSS 变量（--blue / --green / --separator …）实现，明暗主题自动切换。
 */
import {
  ResponsiveContainer,
  AreaChart,
  Area,
  XAxis,
  YAxis,
  CartesianGrid,
  Tooltip,
} from "recharts";
import type { TooltipProps } from "recharts";

export type TrendChartProps = {
  items: Array<Record<string, unknown>>;
  getLabel: (it: Record<string, unknown>) => string;
  getV: (it: Record<string, unknown>) => number;
  variant: "install" | "invoke";
  emptyText: string;
};

/** 短日期：YYYY-MM-DD / YYYY/MM/DD → 月-日 */
function shortDate(s: string): string {
  const m = /(\d{4})[-/](\d{1,2})[-/](\d{1,2})/.exec(s);
  return m ? `${m[2]}-${m[3].padStart(2, "0")}` : s;
}

/** Recharts 悬浮提示（跟随主题，不耦合 t） */
function ChartTooltip({ active, payload, label }: TooltipProps<number, string>) {
  if (!active || !payload || payload.length === 0) return null;
  return (
    <div className="cap-chart-tip">
      <div className="cap-chart-tip-label">{shortDate(String(label))}</div>
      <div className="cap-chart-tip-value">{payload[0].value}</div>
    </div>
  );
}

/** Recharts 面积折线趋势图（描边/渐变/坐标轴经 CSS 覆盖 recharts-* 跟随主题）。 */
export default function TrendChart({
  items,
  getLabel,
  getV,
  variant,
  emptyText,
}: TrendChartProps) {
  if (items.length === 0) return <p className="setting-note">{emptyText}</p>;

  const data = items.map((it) => ({ date: getLabel(it), value: getV(it) }));

  return (
    <div className={`cap-chart cap-chart-${variant}`}>
      <ResponsiveContainer width="100%" height={220}>
        <AreaChart data={data} margin={{ top: 8, right: 14, left: 0, bottom: 0 }}>
          <defs>
            <linearGradient id={`capGrad-${variant}`} x1="0" y1="0" x2="0" y2="1">
              <stop offset="0%" className="cap-chart-grad-top" />
              <stop offset="100%" className="cap-chart-grad-bottom" />
            </linearGradient>
          </defs>
          <CartesianGrid strokeDasharray="3 3" className="cap-chart-grid" />
          <XAxis
            dataKey="date"
            tickFormatter={shortDate}
            tickLine={false}
            axisLine={false}
            minTickGap={16}
            className="cap-chart-axis"
          />
          <YAxis
            allowDecimals={false}
            width={36}
            tickLine={false}
            axisLine={false}
            className="cap-chart-axis"
          />
          <Tooltip content={<ChartTooltip />} cursor={{ stroke: "var(--separator)" }} />
          <Area
            type="monotone"
            dataKey="value"
            strokeWidth={2}
            strokeLinejoin="round"
            strokeLinecap="round"
            fill={`url(#capGrad-${variant})`}
            activeDot={{ r: 4 }}
            className="cap-chart-area"
          />
        </AreaChart>
      </ResponsiveContainer>
    </div>
  );
}
