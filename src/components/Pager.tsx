import { useHarness } from "../store";
import type { UiPageSizePolicy } from "../lib/uiPolicy";

/**
 * 客户端统一分页条：共 N 条 · 每页 [档位] · 上一页 · 第 x / y 页 · 下一页。
 *
 * <p>档位来自 {@link UiPageSizePolicy}（管控端通用配置下发，读不到用本地默认），
 * 所以这里不接收硬编码的 size 清单。所有分页面板都用这一个组件，交互与文案保持一致。
 */
export function Pager({
  idPrefix,
  page,
  size,
  total,
  policy,
  disabled,
  onPageChange,
  onSizeChange,
}: {
  /** 用于生成稳定的元素 id（`${idPrefix}-prev-button` 等），便于测试与人工定位。 */
  idPrefix: string;
  page: number;
  size: number;
  total: number;
  policy: UiPageSizePolicy;
  disabled?: boolean;
  onPageChange: (page: number) => void;
  onSizeChange: (size: number) => void;
}) {
  const { t } = useHarness();
  const pages = Math.max(1, Math.ceil(Math.max(0, total) / Math.max(1, size)));
  // 云端刚改过档位、当前 size 已不在候选里时，把它临时补进下拉，避免选中项显示为空。
  const options = policy.options.includes(size)
    ? policy.options
    : [...policy.options, size].sort((a, b) => a - b);

  return (
    <div className="pager">
      <span className="pager-total">{t("pager.total", { total })}</span>
      <label className="pager-size-field">
        <span>{t("pager.pageSize")}</span>
        <select
          id={`${idPrefix}-size-select`}
          value={size}
          disabled={disabled}
          onChange={(e) => onSizeChange(Number(e.target.value))}
        >
          {options.map((value) => (
            <option key={value} value={value}>
              {value}
            </option>
          ))}
        </select>
      </label>
      <button
        type="button"
        className="toolbar-button compact-button"
        id={`${idPrefix}-prev-button`}
        disabled={disabled || page <= 1}
        onClick={() => onPageChange(Math.max(1, page - 1))}
      >
        {t("pager.prev")}
      </button>
      <span className="pager-info">{t("pager.pageInfo", { page: Math.min(page, pages), pages })}</span>
      <button
        type="button"
        className="toolbar-button compact-button"
        id={`${idPrefix}-next-button`}
        disabled={disabled || page >= pages}
        onClick={() => onPageChange(Math.min(pages, page + 1))}
      >
        {t("pager.next")}
      </button>
    </div>
  );
}
