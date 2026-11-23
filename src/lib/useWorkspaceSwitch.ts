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
  const {
    call,
    state,
    applyWorkspaceProfile,
    setActiveWorkspace,
    setWorkspaceDisabledPluginIds,
    reportCapabilitySnapshot,
    restartHarness,
  } = useHarness();
  const [busyCode, setBusyCode] = useState<string | null>(null);

  /**
   * 切换成功后自动上报一次能力快照。
   *
   * 快照反映的是「当前生效上下文」：工作台模式下技能取工作台自己的技能目录、
   * 插件要排除隔离层禁用的那些。切换完不自动上报的话，服务端会一直缺这个
   * 环境的能力清单（用户还得自己去面板点一次「客户端快照」）。
   *
   * 上下文由调用方显式传入：刚切换完的同一 tick 里 React 还没重渲染，
   * store 里的 activeWorkspace 仍是切换前的值，直接读会报到旧环境去。
   *
   * 失败静默：上报是遥测，不该因为它失败就打断用户操作。
   */
  const reportAfterSwitch = useCallback(async (context: {
    profile: string;
    workspaceCode: string | null;
    disabledPluginIds: string[];
  }): Promise<void> => {
    try {
      const result = await reportCapabilitySnapshot(context);
      if (!result.ok) {
        console.warn("[workspace] 能力快照自动上报失败：", result.error);
      }
    } catch (error) {
      console.warn("[workspace] 能力快照自动上报异常：", error);
    }
  }, [reportCapabilitySnapshot]);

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
        // 只同步「当前生效 profile」，不改动普通模式的偏好（plainProfile）：
        // 工作台只是临时借用它的归属 profile，禁用时要把普通 profile 还回来。
        applyWorkspaceProfile(result.profileCode);
        // 回写共享状态：设置页面板与顶部胶囊都读这一份，避免两处显示不一致。
        setActiveWorkspace(workspace.workspaceCode);
        // 记下隔离层禁用的插件：它们在本工作台里并未生效，能力快照要排除。
        setWorkspaceDisabledPluginIds(result.disabledPluginIds);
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
        // 切换完成即上报一次该上下文的在用能力。
        await reportAfterSwitch({
          profile: result.profileCode,
          workspaceCode: workspace.workspaceCode,
          disabledPluginIds: result.disabledPluginIds,
        });
        return result;
      } finally {
        setBusyCode(null);
      }
    },
    [call, applyWorkspaceProfile, setActiveWorkspace, setWorkspaceDisabledPluginIds, restartHarness, reportAfterSwitch],
  );

  /**
   * 回到普通 profile 模式：清空工作台隔离层，并把 profile 还回普通模式的那个。
   *
   * 工作台启用时 profile 被临时切到工作台的归属 profile（如 wall）。禁用时若只
   * 清工作台、profile 仍留在那儿，用户看到的仍是工作台那个 profile（而实际已
   * 回到普通模式），表现为「已经退回到 web 了，界面却还显示 wall」。
   */
  const deactivate = useCallback(
    async (): Promise<void> => {
      setBusyCode("__none__");
      // 普通模式的 profile 已被删除时退回内置基线，保证有 profile 可启动
      // （列表还没拉起来时不做判断，避免误退回）。
      const plain =
        state.profiles.length > 0 && !state.profiles.includes(state.plainProfile)
          ? "web"
          : state.plainProfile;
      try {
        await call("set_active_workspace", {
          workspaceCode: "",
          profileCode: plain,
        });
        // 回到普通 Profile 模式：同步清空共享的工作台码，并恢复当前生效 profile。
        setActiveWorkspace("");
        // 隔离层已撤除，不再有被禁用的插件。
        setWorkspaceDisabledPluginIds([]);
        applyWorkspaceProfile(plain);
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
      // 回到普通模式后同样上报一次：普通上下文的在用能力与服务端记录要对上。
      try {
        await reportAfterSwitch({
          profile: plain,
          workspaceCode: null,
          disabledPluginIds: [],
        });
      } finally {
        setBusyCode(null);
      }
    },
    [
      call,
      state.plainProfile,
      state.profiles,
      applyWorkspaceProfile,
      setActiveWorkspace,
      setWorkspaceDisabledPluginIds,
      restartHarness,
      reportAfterSwitch,
    ],
  );

  return { activate, deactivate, busyCode };
}
