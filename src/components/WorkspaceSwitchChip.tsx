import { useCallback, useEffect, useRef, useState } from "react";
import { getWorkspaces, type CloudWorkspace } from "../lib/marketApi";
import { invoke } from "../lib/tauri";
import { useWorkspaceSwitch } from "../lib/useWorkspaceSwitch";
import { useHarness } from "../store";

/**
 * 主界面顶部的工作台切换胶囊。
 *
 * 「标准模式」(agent preset) 下拉是 dsh web UI 在 iframe 内渲染的，客户端不往
 * iframe 插控件，而是用绝对定位的覆盖层贴到它右侧。iframe 经同源代理加载，父页
 * 能读到 iframe DOM：这里按 aria-haspopup + title 找到 preset 按钮，把它的右边缘
 * 换算成父页坐标后写进 CSS 变量；窗口缩放 / dsh 重渲染时会重新对齐。找不到锚点
 * 时保留 CSS 变量兜底，避免整块控件消失。
 *
 * 切换工作台会连带把 profile 切到工作台归属 profile，并重启 Harness——因此点选后
 * 先进入确认态、写明会切到哪个 profile，用户确认才执行。切换动作与「设置 → 工作台」
 * 面板共用 `useWorkspaceSwitch`，避免两处逻辑漂移。
 */
export function WorkspaceSwitchChip() {
  const { t, state } = useHarness();
  const { activate, deactivate, busyCode } = useWorkspaceSwitch();
  // 该胶囊绝对定位贴在 dsh 对话页 iframe 内的 preset 座位旁。打开任意覆盖面板
  // （插件中心 / 设置 / 日志 / 配方 / 能力分析 / 引导）时面板会盖住 iframe，
  // 此时胶囊应隐藏，避免悬浮在其它页面上方——只有回到对话页面才显示。
  const overlayOpen =
    state.logsOpen || state.settingsOpen || state.recipesOpen ||
    state.pluginCenterOpen || state.capabilityOpen || state.onboardingOpen;
  const [workspaces, setWorkspaces] = useState<CloudWorkspace[]>([]);
  const [activeCode, setActiveCode] = useState<string>("");
  const [open, setOpen] = useState(false);
  const [confirmingCode, setConfirmingCode] = useState<string | null>(null);
  const [message, setMessage] = useState<string | null>(null);
  const chipRef = useRef<HTMLDivElement | null>(null);

  /**
   * 把胶囊贴到 dsh 新建任务页的「标准模式」下拉右侧。
   * 锚点优先用 title（dsh 的 seat 按钮固定带 "agent 预设 / agent preset"），
   * 文案兜底匹配包含「模式 / mode」的短菜单按钮；都找不到时保留 CSS 兜底坐标。
   */
  const alignToPresetSeat = useCallback((): void => {
    const chip = chipRef.current;
    if (!chip) return;
    let frame: HTMLIFrameElement | null = null;
    let anchor: HTMLElement | null = null;
    try {
      frame = document.getElementById("harness-frame") as HTMLIFrameElement | null;
      const doc = frame?.contentDocument;
      if (doc) {
        const seats = Array.from(doc.querySelectorAll<HTMLElement>('button[aria-haspopup="menu"]'));
        anchor = seats.find((button) => /agent\s*(预设|preset)/i.test(button.title || "")) ?? null;
        if (!anchor) {
          anchor = seats.find((button) => {
            const text = (button.textContent || "").trim();
            return text.length > 0 && text.length <= 24 && /(模式|mode)/i.test(text);
          }) ?? null;
        }
      }
    } catch {
      // iframe 尚未加载完成或跨域时读不到 contentDocument，维持兜底定位。
    }
    if (!frame || !anchor) {
      delete chip.dataset.anchored;
      return;
    }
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
  const refreshActive = useCallback(async () => {
    try {
      setActiveCode(await invoke<string>("get_active_workspace"));
    } catch {
      setActiveCode("");
    }
  }, []);

  useEffect(() => {
    void refreshActive();
  }, [refreshActive]);

  // 覆盖面板打开（离开对话页）时收起菜单，避免隐藏后菜单状态残留。
  useEffect(() => {
    if (overlayOpen) setOpen(false);
  }, [overlayOpen]);

  // 胶囊展开时才拉列表，避免每次渲染都访问云端；面板改数据后下次展开即为最新。
  useEffect(() => {
    if (!open) return;
    let disposed = false;
    void getWorkspaces()
      .then((list) => { if (!disposed) setWorkspaces(list); })
      .catch(() => { if (!disposed) setWorkspaces([]); });
    return () => { disposed = true; };
  }, [open]);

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
  const currentLabel = current
    ? current.titleZh || current.workspaceCode
    : t("workspaces.chipPlain");

  async function doActivate(workspace: CloudWorkspace): Promise<void> {
    setMessage(null);
    setConfirmingCode(null);
    try {
      const result = await activate(workspace, workspaces);
      await refreshActive();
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
      await deactivate(state.activeProfile);
      await refreshActive();
      setOpen(false);
      setMessage(t("workspaces.deactivated"));
    } catch (e) {
      const detail = e instanceof Error ? e.message : String(e);
      console.error("[workspace] 退出失败:", e);
      setMessage(`${t("workspaces.activateFailed")}（${detail}）`);
    }
  }

  // 只在对话页展示：任一覆盖面板打开时整块隐藏（含绝对定位与遮罩）。
  if (overlayOpen) return null;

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
        title={t("workspaces.chipTitle")}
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
          {workspaces.length === 0 ? (
            <p className="workspace-chip-empty">{t("workspaces.empty")}</p>
          ) : (
            workspaces.map((workspace) => {
              const confirming = confirmingCode === workspace.workspaceCode;
              const willSwitchProfile = workspace.profileCode !== state.activeProfile;
              const isActive = workspace.workspaceCode === activeCode;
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
                    disabled={busyCode !== null}
                    onClick={() => {
                      setMessage(null);
                      setConfirmingCode(workspace.workspaceCode);
                    }}
                  >
                    <span className="workspace-chip-item-name">
                      {workspace.titleZh || workspace.workspaceCode}
                      {isActive ? <span className="workspace-chip-current"> · {t("workspaces.chipCurrent")}</span> : null}
                    </span>
                    <small className="workspace-chip-item-meta">{workspace.profileCode}</small>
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
            disabled={busyCode !== null}
            onClick={() => void doDeactivate()}
          >
            {t("workspaces.usePlainProfile")}
          </button>
          {message ? <p className="workspace-chip-message">{message}</p> : null}
        </div>
      ) : null}
      </div>
    </>
  );
}
