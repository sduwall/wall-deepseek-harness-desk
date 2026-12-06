// 会话模式（账号 / 访客）的全局镜像。
//
// 权威判定在 Rust：`sso_bootstrap` 会返回当前模式与「管控端是否可达」，
// 这里只是把它做成前端可订阅的状态，供登录门之外的组件（账号胶囊、工作台面板、
// 设置页、各处云功能入口）读取，避免每个组件各自调 sso_get_status 造成状态漂移。
//
// 为什么不用 store.tsx：那份 store 是「主界面业务状态」，体量大且被登录门依赖；
// 会话模式属于登录门自己产生的状态，放在独立模块里可以用 useSyncExternalStore
// 让 SsoGate 与任意深层组件共享同一份值，不必把字段透传进 store 的 Context。
import { useSyncExternalStore } from "react";

/** 与 Rust 的 SessionMode 序列化值一一对应（lowercase）。 */
export type SessionMode = "account" | "guest";

export interface SessionState {
  /** 账号态（持有 OIDC 令牌）或访客态（无身份、仅本地能力）。 */
  mode: SessionMode;
  /**
   * 登录门是否已完成一次权威判定。
   * 未判定前不要用它做任何破坏性门控，否则启动瞬间会把正常账号误判成访客。
   */
  ready: boolean;
  /** 最近一次管控端探测是否可达。 */
  cloudReachable: boolean;
  /** 探测失败原因（可达时为空串），登录门会原样展示，便于用户排查地址/网络。 */
  cloudError: string;
}

const INITIAL: SessionState = {
  mode: "account",
  ready: false,
  cloudReachable: true,
  cloudError: "",
};

let current: SessionState = INITIAL;
const listeners = new Set<() => void>();

/** 非 React 环境（store 的回调、工具函数）读取当前模式的入口。 */
export function getSessionState(): SessionState {
  return current;
}

/** 由登录门在每次 bootstrap 后写入；值未变化时不触发重渲染。 */
export function setSessionState(partial: Partial<SessionState>): void {
  const next = { ...current, ...partial };
  if (
    next.mode === current.mode &&
    next.ready === current.ready &&
    next.cloudReachable === current.cloudReachable &&
    next.cloudError === current.cloudError
  ) {
    return;
  }
  current = next;
  for (const listener of listeners) listener();
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

/** 是否处于访客模式。给非组件代码（store 的动作、云同步模块）用的快捷判断。 */
export function isGuestMode(): boolean {
  return current.mode === "guest";
}

/** 组件侧读取会话模式；返回值为不可变快照，可直接用于渲染分支。 */
export function useSession(): SessionState {
  return useSyncExternalStore(subscribe, getSessionState, getSessionState);
}

/** 访客模式下点击管控端功能的统一提示（Toast 文案），与 Rust 侧拒绝文案保持同义。 */
export const GUEST_BLOCKED_MESSAGE =
  "当前为访客模式：该功能依赖管控端，登录账号后即可恢复。";

/**
 * 访客模式下不可用的能力清单。
 *
 * 只在两处使用：登录门的「确认进入访客」弹窗、设置页的访客提示。
 * 集中成一份文案，避免不同入口对「哪些功能不可用」说法不一致。
 */
export const GUEST_LIMITED_FEATURES: readonly string[] = [
  "工作台（目录、切换与隔离层）",
  "能力清单与 Profile 上报",
  "意见反馈、版本修正工单",
  "插件中心的市场目录与在线安装",
  "配置跨设备同步、通知与目录实时推送",
];

/** 访客模式下本地仍然可用的能力，用于在确认弹窗里安抚用户。 */
export const GUEST_AVAILABLE_FEATURES: readonly string[] = [
  "dsh 对话（本地模型与自带能力）",
  "已安装插件 / 技能的本地管理与本地安装",
  "日志、启动参数、更新检查等本机设置",
];