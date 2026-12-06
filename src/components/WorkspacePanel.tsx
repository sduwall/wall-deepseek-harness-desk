import { useCallback, useEffect, useState } from "react";
import type { CloudWorkspace } from "../lib/marketApi";
import { useHarness } from "../store";
import { useWorkspaceSwitch } from "../lib/useWorkspaceSwitch";
import { useSession } from "../lib/session";
import AssetChips from "./AssetChips";
import { CompatFixNotice } from "./CompatFixNotice";
import { GuestNotice } from "./GuestNotice";

/**
 * 工作台（workspace）面板。
 *
 * 工作台归属一个 dsh profile，**共享**该 profile 的依赖（不重复安装，比 profile 更轻量），
 * 但启用插件、技能与会话存储相互隔离。隔离由客户端物化时写入的 cordis patch 层兑现：
 * 按插件 id 置 `disabled` 裁剪启用范围、把技能根与会话存储根指向工作台目录。
 *
 * 切换工作台需要重启 Harness（隔离层在启动时以 `--patch` 附加）。
 * 切换动作本身复用 `useWorkspaceSwitch`，与主界面顶部切换胶囊共享同一套逻辑。
 *
 * 当前工作台码与工作台列表都取自全局 store：面板与胶囊是同一份状态的两种呈现，
 * 各自维护副本必然漂移（面板已切换、胶囊仍显示「普通 Profile」）。
 */

export default function WorkspacePanel() {
  const { t, state, refreshWorkspaces } = useHarness();
  const { activate, deactivate, busyCode } = useWorkspaceSwitch();
  const session = useSession();
  const [message, setMessage] = useState<string | null>(null);
  /**
   * 待确认的工作台码。非空表示用户点了「启用」但尚未确认切换，
   * 因为启用工作台会连带把 Profile 切到该工作台的归属 Profile。
   */
  const [confirmingCode, setConfirmingCode] = useState<string | null>(null);
  /**
   * 展开的插件/技能清单：工作台卡片上的「N 个插件」「N 个技能」是入口，
   * 点一下在卡片内展开具体规格清单（再点收起），否则用户只能看到一个数字。
   */
  const [assetDetail, setAssetDetail] = useState<{ code: string; kind: "plugins" | "skills" } | null>(null);
  // 当前启用的工作台码来自全局 store（与顶部胶囊共用），空串 = 普通 Profile 模式。
  const activeCode = state.activeWorkspace;
  const workspaces = state.workspaces;
  const loading = state.workspacesLoading;
  const loadError = state.workspacesError;

  useEffect(() => {
    void refreshWorkspaces();
  }, [refreshWorkspaces]);

  /** 「刷新列表」按钮：重新拉取云端工作台目录。 */
  const load = useCallback(async () => {
    await refreshWorkspaces();
  }, [refreshWorkspaces]);

  /** 确认后物化并切换到指定工作台，切换动作由公共 hook 执行。 */
  async function doActivate(workspace: CloudWorkspace): Promise<void> {
    setMessage(null);
    setConfirmingCode(null);
    try {
      const result = await activate(workspace, workspaces);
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

  /** 后端下发的是 64x64 PNG base64；这里只拼内联展示用的 data URL，不做顶层导航。 */
function workspaceIconSrc(workspace: CloudWorkspace): string | null {
  return workspace.iconBase64 ? `data:image/png;base64,${workspace.iconBase64}` : null;
}

/** 回到普通 profile 模式：清空工作台隔离层，并把 profile 还回普通模式的那个。 */
  async function doDeactivate(): Promise<void> {
    setMessage(null);
    try {
      await deactivate();
      setMessage(t("workspaces.deactivated", { profile: state.plainProfile }));
    } catch (e) {
      const detail = e instanceof Error ? e.message : String(e);
      console.error("[workspace] 退出失败:", e);
      setMessage(`${t("workspaces.activateFailed")}（${detail}）`);
    }
  }

  // 当前工作台的展示名：列表里查得到就用标题，否则退回工作台码本身。
  const activeWorkspace = workspaces.find((w) => w.workspaceCode === activeCode);
  const activeLabel = activeWorkspace
    ? activeWorkspace.titleZh || activeWorkspace.workspaceCode
    : activeCode;

  // 访客模式：工作台目录、切换与隔离层物化都要管控端下发数据，整块替换成说明，
  // 比展示一个永远加载失败的列表更清楚。普通 Profile 模式（本地 dsh）不受影响。
  if (session.mode === "guest") {
    return (
      <section className="settings-page" data-settings-page="workspaces" role="tabpanel">
        <div className="settings-list">
          <div className="settings-section-heading">{t("workspaces.title")}</div>
          <GuestNotice note="工作台目录、启用与切换都由管控端下发，访客模式下不可用；本地 Profile 与对话不受影响。" />
        </div>
      </section>
    );
  }

  return (
    <section className="settings-page" data-settings-page="workspaces" role="tabpanel">
      <div className="settings-list">
        <div className="settings-section-heading">{t("workspaces.title")}</div>
        <p className="setting-note">{t("workspaces.note")}</p>

        <div className="settings-group">
          <div className="workspace-toolbar">
            <button
              className="ghost-button"
              onClick={() => void load()}
              disabled={loading || busyCode !== null}
            >
              {loading ? t("workspaces.loading") : t("workspaces.refresh")}
            </button>
            <button
              className="ghost-button"
              onClick={() => void doDeactivate()}
              disabled={busyCode !== null || activeCode === ""}
              title={activeCode === "" ? t("workspaces.alreadyPlain") : t("workspaces.usePlainProfile")}
            >
              {t("workspaces.usePlainProfile")}
            </button>
          </div>
          {/* 当前状态摘要：与主界面顶部胶囊显示同一份状态，避免两处不一致。 */}
          <p className="setting-note workspace-current-state">
            {activeCode === ""
              ? t("workspaces.currentPlain", { profile: state.plainProfile })
              : t("workspaces.currentWorkspace", { name: activeLabel })}
          </p>
        </div>

        {message ? <p className="setting-note workspace-message">{message}</p> : null}

        {/* 当前工作台生效后 dsh 若跳过了不兼容的插件包，Rust 侧已上报工单；这里显示状态 + 撤单。 */}
        {activeCode ? (
          <CompatFixNotice targetType="WORKSPACE" targetCode={activeCode} refreshKey={message} />
        ) : null}

        {loadError ? (
          <p className="setting-note workspace-error">{t("workspaces.loadFailed")}</p>
        ) : null}

        {!loading && !loadError && workspaces.length === 0 ? (
          <p className="setting-note">{t("workspaces.empty")}</p>
        ) : null}

        <div className="settings-group">
          <ul className="workspace-list">
            {workspaces.map((workspace) => {
              const busy = busyCode === workspace.workspaceCode;
              const confirming = confirmingCode === workspace.workspaceCode;
              const pluginCount = workspace.pluginIds?.length ?? 0;
              const skillCount = workspace.skills?.length ?? 0;
              // 是否会连带切换 Profile：工作台归属 Profile 与当前运行 Profile 不同即会切。
              const willSwitchProfile = workspace.profileCode !== state.activeProfile;
              // 是否就是当前正在运行的工作台。已启用的那个不能再点「启用」，
              // 应显示为「当前」并提供「禁用」（即退回普通 Profile 模式）。
              const isActive = workspace.workspaceCode === activeCode;
              const iconSrc = workspaceIconSrc(workspace);
              return (
                <li
                  className="workspace-row"
                  key={workspace.workspaceCode}
                  data-confirming={confirming ? "true" : undefined}
                  data-active={isActive ? "true" : undefined}
                >
                  <div className="workspace-meta">
                    {iconSrc ? (
                      <img className="workspace-icon" src={iconSrc} alt="" aria-hidden="true" />
                    ) : null}
                    <div className="workspace-meta-body">
                    <span className="workspace-name">
                      {workspace.titleZh || workspace.workspaceCode}
                      {isActive ? (
                        <span className="workspace-current-badge">{t("workspaces.currentBadge")}</span>
                      ) : null}
                    </span>
                    <span className="workspace-code">{workspace.workspaceCode}</span>
                    <div className="workspace-tags">
                      <span className="workspace-tag">
                        {t("workspaces.profileTag", { profile: workspace.profileCode })}
                      </span>
                      <button
                        type="button"
                        className="workspace-tag workspace-tag-button"
                        aria-expanded={assetDetail?.code === workspace.workspaceCode && assetDetail.kind === "plugins"}
                        aria-controls={`workspace-assets-${workspace.workspaceCode}`}
                        title={t("workspaces.assetHint")}
                        onClick={() =>
                          setAssetDetail((prev) =>
                            prev && prev.code === workspace.workspaceCode && prev.kind === "plugins"
                              ? null
                              : { code: workspace.workspaceCode, kind: "plugins" },
                          )
                        }
                      >
                        {pluginCount > 0
                          ? t("workspaces.pluginCount", { count: pluginCount })
                          : t("workspaces.pluginAll")}
                      </button>
                      {skillCount > 0 ? (
                        <button
                          type="button"
                          className="workspace-tag workspace-tag-button"
                          aria-expanded={assetDetail?.code === workspace.workspaceCode && assetDetail.kind === "skills"}
                          aria-controls={`workspace-assets-${workspace.workspaceCode}`}
                          title={t("workspaces.assetHint")}
                          onClick={() =>
                            setAssetDetail((prev) =>
                              prev && prev.code === workspace.workspaceCode && prev.kind === "skills"
                                ? null
                                : { code: workspace.workspaceCode, kind: "skills" },
                            )
                          }
                        >
                          {t("workspaces.skillCount", { count: skillCount })}
                        </button>
                      ) : null}
                    </div>
                    {assetDetail?.code === workspace.workspaceCode ? (
                      <div
                        className="workspace-asset-detail"
                        id={`workspace-assets-${workspace.workspaceCode}`}
                      >
                        <AssetChips
                          label={
                            assetDetail.kind === "plugins"
                              ? t("workspaces.pluginsDetail")
                              : t("workspaces.skillsDetail")
                          }
                          specs={
                            assetDetail.kind === "plugins"
                              ? workspace.pluginIds ?? []
                              : workspace.skills ?? []
                          }
                          emptyText={
                            assetDetail.kind === "plugins"
                              ? t("workspaces.pluginsEmpty")
                              : t("workspaces.skillsEmpty")
                          }
                        />
                      </div>
                    ) : null}
                    {workspace.descZh ? (
                      <small className="workspace-desc">{workspace.descZh}</small>
                    ) : null}
                    </div>
                  </div>
                  <div className="workspace-actions">
                    {confirming ? (
                      <>
                        <span className="workspace-confirm-text">
                          {willSwitchProfile
                            ? t("workspaces.switchProfileConfirm", {
                                from: state.activeProfile,
                                to: workspace.profileCode,
                              })
                            : t("workspaces.switchConfirm", {
                                name: workspace.titleZh || workspace.workspaceCode,
                              })}
                        </span>
                        <button
                          className="primary-button compact-button"
                          id={`workspace-confirm-${workspace.workspaceCode}`}
                          disabled={busyCode !== null}
                          onClick={() => void doActivate(workspace)}
                        >
                          {busy ? t("workspaces.activating") : t("workspaces.confirmSwitch")}
                        </button>
                        <button
                          className="toolbar-button compact-button"
                          id={`workspace-cancel-${workspace.workspaceCode}`}
                          disabled={busyCode !== null}
                          onClick={() => setConfirmingCode(null)}
                        >
                          {t("workspaces.cancel")}
                        </button>
                      </>
                    ) : isActive ? (
                      // 已在运行：不再提供「启用」，改为「禁用」（退回普通 Profile 模式）。
                      <button
                        className="toolbar-button compact-button"
                        id={`workspace-deactivate-${workspace.workspaceCode}`}
                        disabled={busyCode !== null}
                        onClick={() => void doDeactivate()}
                      >
                        {busy ? t("workspaces.deactivating") : t("workspaces.deactivate")}
                      </button>
                    ) : (
                      <button
                        className="primary-button compact-button"
                        id={`workspace-activate-${workspace.workspaceCode}`}
                        disabled={busyCode !== null}
                        onClick={() => {
                          setMessage(null);
                          setConfirmingCode(workspace.workspaceCode);
                        }}
                      >
                        {busy ? t("workspaces.activating") : t("workspaces.activate")}
                      </button>
                    )}
                  </div>
                </li>
              );
            })}
          </ul>
        </div>
      </div>
    </section>
  );
}
