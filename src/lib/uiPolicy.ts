// 客户端界面策略：分页档位（口径与管控端「通用配置」一致）。
//
// 为什么不在客户端写死 10/20/50：候选档位和单页上限都在管控端维护，两边各写一套迟早
// 对不上（下拉里能选、后端 40001 拒）。这里优先读管控端下发的口径，读不到才退回本地默认，
// 保证面板在后端旧版本 / 断网时依然能用。
import { invoke } from "./tauri";

/** 本地兜底档位：读不到管控端配置时使用。 */
export const LOCAL_PAGE_SIZES = [10, 20, 50];

/** 本地兜底默认档：与管控端 {@code PageQuery} 的默认值一致。 */
export const LOCAL_DEFAULT_PAGE_SIZE = 10;

export interface UiPageSizePolicy {
  /** 每页条数候选档位（去重升序、都不超过 maxSize）。 */
  options: number[];
  /** 默认档位（必定在 options 里）。 */
  defaultSize: number;
  /** 单页条数上限。 */
  maxSize: number;
  /** 数据来源：云端配置还是本地兜底（便于排查“为什么档位不对”）。 */
  source: "cloud" | "local";
}

export const LOCAL_PAGE_POLICY: UiPageSizePolicy = {
  options: LOCAL_PAGE_SIZES,
  defaultSize: LOCAL_DEFAULT_PAGE_SIZE,
  maxSize: 100,
  source: "local",
};

function toPositiveInt(value: unknown): number | null {
  const n = typeof value === "number" ? value : Number(value);
  if (!Number.isFinite(n) || !Number.isInteger(n) || n < 1) return null;
  return n;
}

/**
 * 把后端返回的策略收敛成可直接渲染的形状：档位去重升序、裁掉超过上限的项，
 * 结果为空就整体退回本地默认。任何一项不合法都只影响那一项，不让面板报错。
 */
export function normalizePageSizePolicy(raw: unknown): UiPageSizePolicy {
  if (!raw || typeof raw !== "object") return LOCAL_PAGE_POLICY;
  const record = raw as Record<string, unknown>;
  const maxSize = toPositiveInt(record.maxPageSize) ?? LOCAL_PAGE_POLICY.maxSize;

  const rawOptions = Array.isArray(record.pageSizeOptions) ? record.pageSizeOptions : [];
  const options = Array.from(
    new Set(
      rawOptions
        .map(toPositiveInt)
        .filter((n): n is number => n !== null && n <= maxSize),
    ),
  ).sort((a, b) => a - b);

  if (options.length === 0) {
    const fallback = LOCAL_PAGE_SIZES.filter((n) => n <= maxSize);
    return {
      options: fallback.length ? fallback : [maxSize],
      defaultSize: fallback.length ? LOCAL_DEFAULT_PAGE_SIZE : maxSize,
      maxSize,
      source: "local",
    };
  }

  const wanted = toPositiveInt(record.defaultPageSize);
  const defaultSize = wanted !== null && options.includes(wanted) ? wanted : options[0];
  return { options, defaultSize, maxSize, source: "cloud" };
}

/** 读一次当前分页口径；命令失败（旧后端 / 断网）直接返回本地兜底。 */
export async function loadPageSizePolicy(): Promise<UiPageSizePolicy> {
  try {
    const raw = await invoke<unknown>("ui_policy");
    return normalizePageSizePolicy(raw);
  } catch {
    return LOCAL_PAGE_POLICY;
  }
}
