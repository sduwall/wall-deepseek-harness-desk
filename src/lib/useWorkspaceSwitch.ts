import { useCallback, useState } from "react";
import { invoke } from "./tauri";
import { useHarness } from "../store";
import type { CloudWorkspace } from "./marketApi";

/** 把 Tauri/JS 异常展开成可直接展示的文本，避免「请查看日志」却无日志可看。 */
function describeError(e: unknown): string {
  if (e instanceof Error) return e.message;
  if (typeof e === "string") return e;
  try {
    return JSON.stringify(e);
  } catch {
    return String(e);
  }
}

/**
 * 工作台切换动作，供「设置 → 工作台」面板与主界面顶部切换胶囊共用。
 *
 * 抽出来的原因：切换涉及四步（物化 patch → 设置工作台上 profile → 同步 store →
 * 重启 Harness），两处 UI 若各写一遍必然漂移。UI 层的确认态、忙碌态、提示文案
 * 留在各组件自己管理，这里只负责「执行切换」本身。
 */

/** Rust 侧物化结果（与 workspace.rs 的 WorkspaceMaterialization 对齐）。 */
export interface MaterializationResult {
  dir: string;
  patchPath: string;
  profileCode: string;
  skillsDir: string | null;
  sessionsDir: string;
  disabledPluginIds: string[];
  /** `dump` = 真实 entry 清单；`fallback` = 白名单并集降级。 */
  pluginInventorySource: string;
}

export function useWorkspaceSwitch() {
  const { call, setActiveProfile, restartHarness } = useHarness();
  const [busyCode, setBusyCode] = useState<string | null>(null);

  /**
   * 物化并切换到指定工作台。
   * `knownPluginIds` = 所有工作台插件白名单的并集，本地据此算禁用集合
   * （dump 可用时 Rust 侧会以真实清单覆盖它）。
   */
  const activate = useCallback(
    async (workspace: CloudWorkspace, allWorkspaces: CloudWorkspace[]): Promise<MaterializationResult> => {
      setBusyCode(workspace.workspaceCode);
      try {
        const knownPluginIds = Array.from(
          new Set(allWorkspaces.flatMap((w) => w.pluginIds ?? [])),
        );
        let result: MaterializationResult;
        try {
          result = await invoke<MaterializationResult>("materialize_workspace", {
            spec: {
              workspaceCode: workspace.workspaceCode,
              profileCode: workspace.profileCode,
              pluginIds: workspace.pluginIds ?? [],
              skills: workspace.skills ?? [],
            },
            knownPluginIds,
          });
        } catch (e) {
          const detail = `物化工作台失败：${describeError(e)}`;
          console.error("[workspace]", detail, e);
          void call("log_workspace_failure", { message: detail }).catch((logErr) =>
            console.error("[workspace] 写日志失败:", logErr),
          );
          throw new Error(detail);
        }
        // 工作台共享归属 profile 的依赖，因此 profile 必须一起切过去。
        try {
          await call("set_active_workspace", {
            workspaceCode: workspace.workspaceCode,
            profileCode: result.profileCode,
          });
        } catch (e) {
          const detail = `设置工作台状态失败：${describeError(e)}`;
          console.error("[workspace]", detail, e);
          void call("log_workspace_failure", { message: detail }).catch((logErr) =>
            console.error("[workspace] 写日志失败:", logErr),
          );
          throw new Error(detail);
        }
        setActiveProfile(result.profileCode);
        try {
          await restartHarness();
        } catch (e) {
          const detail = `重启 Harness 失败：${describeError(e)}`;
          console.error("[workspace]", detail, e);
          void call("log_workspace_failure", { message: detail }).catch((logErr) =>
            console.error("[workspace] 写日志失败:", logErr),
          );
          throw new Error(detail);
        }
        return result;
      } finally {
        setBusyCode(null);
      }
    },
    [call, setActiveProfile, restartHarness],
  );

  /** 回到普通 profile 模式：清空工作台隔离层。 */
  const deactivate = useCallback(
    async (profileCode: string): Promise<void> => {
      setBusyCode("__none__");
      try {
        await call("set_active_workspace", {
          workspaceCode: "",
          profileCode,
        });
      } catch (e) {
        const detail = `退出工作台失败：${describeError(e)}`;
        console.error("[workspace]", detail, e);
        void call("log_workspace_failure", { message: detail }).catch((logErr) =>
          console.error("[workspace] 写日志失败:", logErr),
        );
        throw new Error(detail);
      }
      try {
        await restartHarness();
      } catch (e) {
        const detail = `退出工作台后重启 Harness 失败：${describeError(e)}`;
        console.error("[workspace]", detail, e);
        void call("log_workspace_failure", { message: detail }).catch((logErr) =>
          console.error("[workspace] 写日志失败:", logErr),
        );
        throw new Error(detail);
      }
      finally {
        setBusyCode(null);
      }
    },
    [call, restartHarness],
  );

  return { activate, deactivate, busyCode };
}
