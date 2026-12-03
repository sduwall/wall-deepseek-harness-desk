import { useState } from "react";
import { useHarness } from "../store";

/** 折叠态最多直接展示几条规格；再多就只给「查看全部」。 */
const ASSET_PREVIEW_LIMIT = 6;
/** 展开后规格超过这个数量才出现筛选框，避免几十条里翻找。 */
const ASSET_FILTER_THRESHOLD = 12;

/**
 * 插件 / 技能清单（配方详情、工作台详情共用）。
 *
 * <p>一个配方或工作台可能带上百条规格，全部平铺会把面板撑成一面墙：
 * 折叠时只显示前 N 条 + 「+剩余」，点「查看全部」才展开成可滚动清单，
 * 条目多时再给一个筛选框。
 */
export default function AssetChips({
  label,
  specs,
  emptyText = "—",
  preview = ASSET_PREVIEW_LIMIT,
}: {
  label: string;
  specs: string[];
  /** 清单为空时的说明（如「未配置白名单＝启用全部」）。 */
  emptyText?: string;
  /** 折叠态直接展示的条数，默认 6。 */
  preview?: number;
}) {
  const { t } = useHarness();
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const collapsible = specs.length > preview;
  const keyword = query.trim().toLowerCase();
  const matched = open && keyword
    ? specs.filter((spec) => spec.toLowerCase().includes(keyword))
    : specs;
  const visible = open ? matched : specs.slice(0, preview);
  const hidden = specs.length - visible.length;

  return (
    <div className="recipe-field">
      <div className="asset-head">
        <span className="recipe-field-label">{label}</span>
        <span className="asset-count">{specs.length}</span>
        {collapsible ? (
          <button
            type="button"
            className="asset-toggle"
            aria-expanded={open}
            onClick={() => {
              setOpen(!open);
              setQuery("");
            }}
          >
            {open ? t("recipes.collapse") : t("recipes.showAll", { count: specs.length })}
          </button>
        ) : null}
      </div>
      {specs.length === 0 ? (
        <span className="setting-note">{emptyText}</span>
      ) : (
        <div className={`bundle-list${open ? " bundle-list-scroll" : ""}`}>
          {open && specs.length > ASSET_FILTER_THRESHOLD ? (
            <input
              className="asset-search"
              type="text"
              spellCheck={false}
              value={query}
              placeholder={t("recipes.filterPlaceholder")}
              onChange={(event) => setQuery(event.target.value)}
            />
          ) : null}
          {visible.map((spec) => (
            <span className="bundle-chip" key={spec} title={spec}>
              {spec}
            </span>
          ))}
          {!open && hidden > 0 ? (
            <button
              type="button"
              className="bundle-chip bundle-chip-more"
              onClick={() => setOpen(true)}
              title={t("recipes.showAll", { count: specs.length })}
            >
              +{hidden}
            </button>
          ) : null}
          {open && visible.length === 0 ? (
            <span className="setting-note">{t("recipes.noMatch")}</span>
          ) : null}
        </div>
      )}
    </div>
  );
}
