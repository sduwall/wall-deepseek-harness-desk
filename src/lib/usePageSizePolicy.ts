import { useEffect, useState } from "react";
import { LOCAL_PAGE_POLICY, loadPageSizePolicy, type UiPageSizePolicy } from "./uiPolicy";

/**
 * 客户端统一的分页口径。
 *
 * <p>所有会分页的面板（工单汇总、能力分析明细、我的反馈…）都吃这一份：候选档位和上限
 * 由管控端「通用配置」下发，读不到就退回本地默认 10/20/50。不要在面板里再写死一套
 * PAGE_SIZE，否则改一次配置要满仓找常量。
 *
 * <p>`active` 传「面板是否打开」：只在真正要展示时读一次，避免每个面板都打一次云端。
 */
export function usePageSizePolicy(active: boolean): UiPageSizePolicy {
  const [policy, setPolicy] = useState<UiPageSizePolicy>(LOCAL_PAGE_POLICY);
  useEffect(() => {
    if (!active) return;
    let cancelled = false;
    void loadPageSizePolicy().then((next) => {
      if (!cancelled) setPolicy(next);
    });
    return () => {
      cancelled = true;
    };
  }, [active]);
  return policy;
}

/**
 * 面板内维护「每页条数」：口径变化（云端改了档位）后，若当前值已不在候选里，
 * 自动回落到默认档，避免下拉显示空白、请求带一个非法 size。
 */
export function usePageSize(active: boolean): { size: number; setSize: (n: number) => void; policy: UiPageSizePolicy } {
  const policy = usePageSizePolicy(active);
  const [size, setSize] = useState<number>(LOCAL_PAGE_POLICY.defaultSize);
  useEffect(() => {
    setSize((prev) => (policy.options.includes(prev) ? prev : policy.defaultSize));
  }, [policy]);
  return { size, setSize, policy };
}
