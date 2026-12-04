import { useCallback, useEffect, useRef, useState } from "react";
import type { CloudWorkspace } from "../lib/marketApi";
import { useWorkspaceSwitch } from "../lib/useWorkspaceSwitch";
import { useHarness } from "../store";

/**
 * 判断 dsh 对话页是否「已经开始对话」（有用户发出的消息）。
 *
 * 依据 dsh-client-ui-chat 源码的稳定 DOM 标记：
 *   - `[data-message-bubble]`：UserContent 在 showBubble 时渲染的用户消息气泡，
 *     只有用户真的发出消息才存在；空会话/新建任务页绝对没有。
 *   - `[data-chat-turn]`：ChatGroupSeat / ChatNodeSeat 的对话轮次节点。
 * 用 querySelector 而非 class（CSS module class 带 hash，不稳定）。
 * 抽出为纯函数，便于契约测试用最小 DOM 替身锁住判据。
 */
/** 后端下发的是 64x64 PNG base64；菜单里只做内联展示，固定 24x24。 */
function workspaceIconSrc(workspace: CloudWorkspace): string | null {
  return workspace.iconBase64 ? `data:image/png;base64,${workspace.iconBase64}` : null;
}

export function detectConversationActive(doc: Document | null | undefined): boolean {
  if (!doc) return false;
  try {
    return (
      doc.querySelector("[data-message-bubble]") !== null ||
      doc.querySelector("[data-chat-turn]") !== null
    );
  } catch {
    return false;
  }
}

/**
 * 主界面顶部的工作台切换胶囊。
 *
 * 「标准模式」(agent preset) 下拉是 dsh web UI 在 iframe 内渲染的，客户端不往
 * iframe 插控件，而是用绝对定位的覆盖层贴到它右侧。iframe 经同源代理加载，父页
 * 能读到 iframe DOM：这里按 aria-haspopup + title 找到 preset 按钮，把它的右边缘
 * 换算成父页坐标后写进 CSS 变量；窗口缩放 / dsh 重渲染时会重新对齐。找不到锚点
 * （插件 / 自动化任务等功能页）时隐藏 DOM，避免沿用对话页旧坐标。
 *
 * 切换工作台会连带把 profile 切到工作台归属 profile，并重启 Harness——因此点选后
 * 先进入确认态、写明会切到哪个 profile，用户确认才执行。切换动作与「设置 → 工作台」
 * 面板共用 `useWorkspaceSwitch`，避免两处逻辑漂移。
 */
export function WorkspaceSwitchChip() {
  const { t, state, refreshWorkspaces } = useHarness();
  const { activate, deactivate, busyCode } = useWorkspaceSwitch();
  // 该胶囊绝对定位贴在 dsh 对话页 iframe 内的 preset 座位旁。打开任意覆盖面板
  // （插件中心 / 设置 / 日志 / 配方 / 能力分析 / 引导 / 意见反馈）时面板会盖住 iframe，
  // 此时胶囊应隐藏，避免悬浮在其它页面上方——只有回到对话页面才显示。
  const overlayOpen =
    state.logsOpen || state.settingsOpen || state.recipesOpen ||
    state.pluginCenterOpen || state.capabilityOpen || state.onboardingOpen ||
    state.feedbackOpen || state.compatFixOpen;
  const [open, setOpen] = useState(false);
  const [confirmingCode, setConfirmingCode] = useState<string | null>(null);
  const [message, setMessage] = useState<string | null>(null);
  const chipRef = useRef<HTMLDivElement | null>(null);
  // dsh 自己的设置/插件等对话框开在 iframe 内，父页拿不到它们的 open 状态。
  // 胶囊是浮在 iframe 之上的覆盖层，模态打开时底层对话页的「标准模式」按钮仍
  // 在 DOM 里，定位会把它贴到模态面板上（表现为浮在设置页某个按钮旁）。
  // 这里主动读 iframe DOM 找模态，模态存在时整块隐藏。
  const [frameModalOpen, setFrameModalOpen] = useState(false);
  // 对话已开始（iframe 内有用户消息气泡/对话轮次）时隐藏胶囊：切换工作台会重启
  // Harness、丢弃当前会话，因此对话进行中不应再暴露切换入口。检测与模态共用
  // alignToPresetSeat 里的同一次 DOM 读取 + MutationObserver，不额外轮询。
  const [conversationActive, setConversationActive] = useState(false);
  // 当前启用的工作台码与工作台列表都来自全局 store，与「设置 → 工作台」面板共用。
  // 面板切过工作台后胶囊无需自行轮询后端，两处显示天然一致。
  const activeCode = state.activeWorkspace;
  const workspaces = state.workspaces;

  /**
   * 把胶囊贴到 dsh 新建任务页的「标准模式」下拉右侧。
   * 锚点优先用 title（dsh 的 seat 按钮固定带 "agent 预设 / agent preset"），
   * 文案兜底匹配包含「模式 / mode」的短菜单按钮；都找不到时保留 CSS 兜底坐标。
   */
  const alignToPresetSeat = useCallback((): void => {
    let frame: HTMLIFrameElement | null = null;
    let anchor: HTMLElement | null = null;
    try {
      frame = document.getElementById("harness-frame") as HTMLIFrameElement | null;
      const doc = frame?.contentDocument;
      if (doc) {
        // dsh 的设置/插件等对话框开在 iframe 内，父页没有它们的 open 状态。
        // aria-modal 只在模态真正挂载时存在（dsh 的 Modal 关闭时返回 null），
        // 因此用它判断「iframe 内有遮住内容的模态」，此时不应再贴定位。
        const modal = doc.querySelector('[aria-modal="true"]');
        setFrameModalOpen(modal !== null);
        // 同一帧里顺带判断对话是否已开始，避免再挂一个 observer / 定时器。
        setConversationActive(detectConversationActive(doc));
        if (modal) {
          const chip = chipRef.current;
          if (chip) delete chip.dataset.anchored;
          return;
        }
        const seats = Array.from(doc.querySelectorAll<HTMLElement>('button[aria-haspopup="menu"]'));
        anchor = seats.find((button) => /agent\s*(预设|preset)/i.test(button.title || "")) ?? null;
        if (!anchor) {
          anchor = seats.find((button) => {
            const text = (button.textContent || "").trim();
            return text.length > 0 && text.length <= 24 && /(模式|mode)/i.test(text);
          }) ?? null;
        }
        if (!anchor) {
          // dsh 自带功能页（插件 / 自动化任务 / 更多）没有 preset 座位。
          // 只隐藏 DOM、不卸载组件：既避免复用对话页旧坐标，也不会引入
          // 额外的 mount/unmount 状态，防止渲染抖动。
          const chip = chipRef.current;
          if (chip) {
            chip.style.display = "none";
            chip.style.removeProperty("--workspace-chip-left");
            chip.style.removeProperty("--workspace-chip-top");
            delete chip.dataset.anchored;
          }
          return;
        }
      } else {
        // iframe 尚未加载：先隐藏，load 后会重新对齐并显示。
        const chip = chipRef.current;
        if (chip) chip.style.display = "none";
      }
    } catch {
      // iframe 尚未加载完成或跨域时读不到 contentDocument：先隐藏胶囊，
      // 待 load / DOM 变化后重新判定，不会永久隐藏。
      const chip = chipRef.current;
      if (chip) chip.style.display = "none";
      setConversationActive(false);
    }
    // 胶囊在模态打开时已被整块隐藏，DOM 不在树上，无需（也无法）再定位。
    const chip = chipRef.current;
    if (!chip) return;
    if (!frame || !anchor) {
      chip.style.display = "none";
      delete chip.dataset.anchored;
      return;
    }
    // 回到会话/对话工程页：恢复显示后再量尺寸，否则 display:none 时高度为 0。
    chip.style.display = "";
    const seatRect = anchor.getBoundingClientRect();
    const frameRect = frame.getBoundingClientRect();
    if (seatRect.width === 0 || seatRect.height === 0) return;
    const chipHeight = chip.getBoundingClientRect().height;
    const left = Math.round(frameRect.left + seatRect.right + 8);
    const top = Math.round(frameRect.top + seatRect.top + (seatRect.height - chipHeight) / 2);
    chip.style.setProperty("--workspace-chip-left", `${left}px`);
    chip.style.setProperty("--workspace-chip-top", `${top}px`);
    chip.dataset.anchored = "preset-seat";
  }, []);

  // iframe 每次重载（切 profile / 工作台）都会重建 dsh DOM，重新挂 MutationObserver；
  // 用 rAF 合并观察回调，避免 dsh 高频重渲染时反复量尺寸。
  useEffect(() => {
    const frame = document.getElementById("harness-frame") as HTMLIFrameElement | null;
    let observer: MutationObserver | null = null;
    let raf = 0;
    const schedule = (): void => {
      cancelAnimationFrame(raf);
      raf = requestAnimationFrame(alignToPresetSeat);
    };
    const attach = (): void => {
      schedule();
      observer?.disconnect();
      observer = null;
      const doc = frame?.contentDocument;
      if (!doc?.body) return;
      observer = new MutationObserver(schedule);
      observer.observe(doc.body, {
        childList: true,
        subtree: true,
        attributes: true,
        attributeFilter: ["class", "title", "aria-expanded"],
      });
    };
    attach();
    window.addEventListener("resize", schedule);
    frame?.addEventListener("load", attach);
    return () => {
      cancelAnimationFrame(raf);
      observer?.disconnect();
      window.removeEventListener("resize", schedule);
      frame?.removeEventListener("load", attach);
    };
  }, [alignToPresetSeat, state.frameUrl]);

  // 启动与切换后读取 Rust 侧的当前工作台码（空串 = 普通 profile 模式）。
  // 当前工作台码已提升到全局 store（与设置页工作台面板共用），这里无需自行维护，
  // 面板侧切换后胶囊会自动同步。

  // 覆盖面板打开（离开对话页）时收起菜单，避免隐藏后菜单状态残留。
  useEffect(() => {
    if (overlayOpen) setOpen(false);
  }, [overlayOpen]);

  // dsh 的模态在 iframe 内开合，父页拿不到 open 状态，只能靠读 DOM 感知。
  // 模态打开时胶囊整块隐藏；关闭后重新挂载，内联的定位坐标会随卸载丢失，
  // 需要在挂载后再对齐一次，否则胶囊会停在 CSS 兜底坐标上。
  useEffect(() => {
    if (frameModalOpen) setOpen(false);
  }, [frameModalOpen]);

  // 对话开始（胶囊即将隐藏）时收起菜单，避免隐藏后菜单状态残留。
  useEffect(() => {
    if (conversationActive) {
      setOpen(false);
      setConfirmingCode(null);
    }
  }, [conversationActive]);

  useEffect(() => {
    if (overlayOpen || frameModalOpen || conversationActive) return;
    const raf = requestAnimationFrame(alignToPresetSeat);
    return () => cancelAnimationFrame(raf);
  }, [overlayOpen, frameModalOpen, conversationActive, alignToPresetSeat]);

  // 工作台列表由 store 统一维护：面板已加载过则直接复用，未加载时补拉一次。
  // 展开菜单时刷新，保证面板改过数据后下次展开即为最新。
  useEffect(() => {
    if (!open) return;
    void refreshWorkspaces();
  }, [open, refreshWorkspaces]);

  // 胶囊收起时也要显示当前工作台名称。若列表还没拉过（首次启动未进过面板），
  // 这里补拉一次——否则名字查不到会错误回退成「普通 Profile」。
  useEffect(() => {
    if (workspaces.length > 0) return;
    void refreshWorkspaces();
  }, [workspaces.length, refreshWorkspaces]);

  // Esc 收起菜单。点 iframe / 页面别处由下面的透明遮罩接管（跨 iframe 的
  // pointerdown 事件到不了父文档，只监听 document 会漏掉 dsh 页面内的点击）。
  useEffect(() => {
    if (!open) return;
    const onKeyDown = (event: KeyboardEvent): void => {
      if (event.key !== "Escape") return;
      setOpen(false);
      setConfirmingCode(null);
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [open]);

  const current = workspaces.find((w) => w.workspaceCode === activeCode);
  // 有当前工作台时优先显示它的名字；查不到名字（列表尚未加载）时退回工作台码，
  // 也不能回退成「普通 Profile」——那会谎报当前状态。
  //
  // 普通 Profile 模式下显示当前生效的 profile 名（如 wall）：此前这里固定显示
  // 「普通 Profile」，用户在设置页把 profile 换成 wall 后，聊天页这个胶囊仍是
  // 「普通 Profile」，与设置页对不上，看不出实际在跑哪个 profile。
  const currentLabel = activeCode === ""
    ? state.activeProfile
    : current
      ? current.titleZh || current.workspaceCode
      : activeCode;
  // 普通模式与工作台模式下胶囊的 tooltip 各自说明「现在是什么上下文」。
  const chipTooltip = activeCode === ""
    ? t("workspaces.chipPlainTitle", { profile: state.activeProfile })
    : t("workspaces.chipWorkspaceTitle", {
        name: currentLabel,
        profile: state.activeProfile,
      });

  async function doActivate(workspace: CloudWorkspace): Promise<void> {
    setMessage(null);
    setConfirmingCode(null);
    try {
      const result = await activate(workspace, workspaces);
      setOpen(false);
      setMessage(
        t("workspaces.activated", {
          name: workspace.titleZh || workspace.workspaceCode,
          count: result.disabledPluginIds.length,
          source: result.pluginInventorySource,
        }),
      );
    } catch (e) {
      const detail = e instanceof Error ? e.message : String(e);
      console.error("[workspace] 启用失败:", e);
      setMessage(`${t("workspaces.activateFailed")}（${detail}）`);
    }
  }

  async function doDeactivate(): Promise<void> {
    setMessage(null);
    setConfirmingCode(null);
    try {
      await deactivate();
      setOpen(false);
      setMessage(t("workspaces.deactivated", { profile: state.plainProfile }));
    } catch (e) {
      const detail = e instanceof Error ? e.message : String(e);
      console.error("[workspace] 退出失败:", e);
      setMessage(`${t("workspaces.activateFailed")}（${detail}）`);
    }
  }

  // 只在「空会话/新建任务」页展示。以下情况整块隐藏：
  //   1. 客户端覆盖面板打开（离开对话页）；
  //   2. dsh 在 iframe 内打开模态对话框（设置 / 插件等），面板盖住 iframe；
  //   3. 对话已开始——切换工作台会重启 Harness、丢弃当前会话，因此对话进行中
  //      不再暴露切换入口；回到新任务页（消息气泡消失）后自动恢复显示。
  if (overlayOpen || frameModalOpen || conversationActive) return null;

  return (
    <>
      {open ? (
        <div
          className="workspace-chip-backdrop"
          aria-hidden="true"
          onClick={() => { setOpen(false); setConfirmingCode(null); }}
        />
      ) : null}
      <div className="workspace-chip" data-workspace-chip ref={chipRef}>
      <button
        type="button"
        className="workspace-chip-trigger"
        id="workspace-chip-trigger"
        aria-haspopup="menu"
        aria-expanded={open}
        title={chipTooltip}
        disabled={busyCode !== null}
        onClick={() => setOpen((v) => !v)}
      >
        <span className="workspace-chip-glyph" aria-hidden="true">▦</span>
        <span className="workspace-chip-name">{currentLabel}</span>
        <span className="workspace-chip-caret" aria-hidden="true">▾</span>
      </button>

      {open ? (
        <div className="workspace-chip-menu" role="menu" id="workspace-chip-menu">
          <div className="workspace-chip-heading">{t("workspaces.chipTitle")}</div>
          {/* 当前上下文摘要：普通模式与工作台模式各自说明现在用的是哪个 profile，
              避免菜单里出现「普通 Profile」这种看不出具体 profile 的说法。 */}
          <p className="workspace-chip-context">
            {activeCode === ""
              ? `${t("workspaces.chipPlain")} · ${state.activeProfile}`
              : t("workspaces.chipWorkspaceContext", {
                  name: currentLabel,
                  profile: state.activeProfile,
                })}
          </p>
          {workspaces.length === 0 ? (
            <p className="workspace-chip-empty">{t("workspaces.empty")}</p>
          ) : (
            workspaces.map((workspace) => {
              const confirming = confirmingCode === workspace.workspaceCode;
              const willSwitchProfile = workspace.profileCode !== state.activeProfile;
              const isActive = workspace.workspaceCode === activeCode;
              const iconSrc = workspaceIconSrc(workspace);
              return (
                <div
                  className="workspace-chip-row"
                  key={workspace.workspaceCode}
                  data-confirming={confirming ? "true" : undefined}
                  data-active={isActive ? "true" : undefined}
                >
                  <button
                    type="button"
                    className="workspace-chip-item"
                    role="menuitem"
                    // 已在运行的工作台不再重复切换（会无谓重启 Harness）。
                    disabled={busyCode !== null || isActive}
                    onClick={() => {
                      if (isActive) return;
                      setMessage(null);
                      setConfirmingCode(workspace.workspaceCode);
                    }}
                  >
                    <span className="workspace-chip-item-main">
                      {iconSrc ? (
                        <img
                          className="workspace-chip-icon"
                          src={iconSrc}
                          alt=""
                          aria-hidden="true"
                        />
                      ) : null}
                      <span className="workspace-chip-item-name">
                        {workspace.titleZh || workspace.workspaceCode}
                        {isActive ? (
                          <span className="workspace-chip-current"> · {t("workspaces.chipCurrent")}</span>
                        ) : null}
                      </span>
                    </span>
                    <small
                      className="workspace-chip-item-meta"
                      data-profile={workspace.profileCode}
                    >
                      {t("workspaces.profileTag", { profile: workspace.profileCode })}
                    </small>
                  </button>
                  {confirming ? (
                    <div className="workspace-chip-confirm">
                      <span className="workspace-chip-confirm-text">
                        {willSwitchProfile
                          ? t("workspaces.switchProfileConfirm", {
                              from: state.activeProfile,
                              to: workspace.profileCode,
                            })
                          : t("workspaces.switchConfirm", {
                              name: workspace.titleZh || workspace.workspaceCode,
                            })}
                      </span>
                      <div className="workspace-chip-confirm-actions">
                        <button
                          type="button"
                          className="primary-button compact-button"
                          disabled={busyCode !== null}
                          onClick={() => void doActivate(workspace)}
                        >
                          {busyCode ? t("workspaces.activating") : t("workspaces.confirmSwitch")}
                        </button>
                        <button
                          type="button"
                          className="toolbar-button compact-button"
                          disabled={busyCode !== null}
                          onClick={() => setConfirmingCode(null)}
                        >
                          {t("workspaces.cancel")}
                        </button>
                      </div>
                    </div>
                  ) : null}
                </div>
              );
            })
          )}
          <button
            type="button"
            className="workspace-chip-plain"
            role="menuitem"
            // 已在普通 Profile 模式时无需再退回，直接禁用避免无谓重启。
            disabled={busyCode !== null || activeCode === ""}
            onClick={() => void doDeactivate()}
          >
            {t("workspaces.usePlainProfile")}
            <small className="workspace-chip-item-meta" data-profile={state.plainProfile}>
              {t("workspaces.profileTag", { profile: state.plainProfile })}
            </small>
          </button>
          {message ? <p className="workspace-chip-message">{message}</p> : null}
        </div>
      ) : null}
      </div>
    </>
  );
}
