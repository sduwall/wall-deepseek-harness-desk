import { useCallback, useEffect, useState } from "react";
import { getWorkspaces, type CloudWorkspace } from "../lib/marketApi";
import { useHarness } from "../store";
import { useWorkspaceSwitch } from "../lib/useWorkspaceSwitch";

/**
 * 工作台（workspace）面板。
 *
 * 工作台归属一个 dsh profile，**共享**该 profile 的依赖（不重复安装，比 profile 更轻量），
 * 但启用插件、技能与会话存储相互隔离。隔离由客户端物化时写入的 cordis patch 层兑现：
 * 按插件 id 置 `disabled` 裁剪启用范围、把技能根与会话存储根指向工作台目录。
 *
 * 切换工作台需要重启 Harness（隔离层在启动时以 `--patch` 附加）。
 * 切换动作本身复用 `useWorkspaceSwitch`，与主界面顶部切换胶囊共享同一套逻辑。
 */

export default function WorkspacePanel() {
  const { t, state } = useHarness();
  const { activate, deactivate, busyCode } = useWorkspaceSwitch();
  const [workspaces, setWorkspaces] = useState<CloudWorkspace[]>([]);
  const [loading, setLoading] = useState(false);
  const [loadError, setLoadError] = useState(false);
  const [message, setMessage] = useState<string | null>(null);
  /**
   * 待确认的工作台码。非空表示用户点了「启用」但尚未确认切换，
   * 因为启用工作台会连带把 Profile 切到该工作台的归属 Profile。
   */
  const [confirmingCode, setConfirmingCode] = useState<string | null>(null);

  const load = useCallback(async () => {
    setLoading(true);
    setLoadError(false);
    try {
      setWorkspaces(await getWorkspaces());
    } catch {
      setLoadError(true);
      setWorkspaces([]);
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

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

  /** 回到普通 profile 模式：清空工作台隔离层。 */
  async function doDeactivate(): Promise<void> {
    setMessage(null);
    try {
      await deactivate(state.activeProfile);
      setMessage(t("workspaces.deactivated"));
    } catch (e) {
      const detail = e instanceof Error ? e.message : String(e);
      console.error("[workspace] 退出失败:", e);
      setMessage(`${t("workspaces.activateFailed")}（${detail}）`);
    }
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
              disabled={busyCode !== null}
            >
              {t("workspaces.usePlainProfile")}
            </button>
          </div>
        </div>

        {message ? <p className="setting-note workspace-message">{message}</p> : null}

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
              return (
                <li
                  className="workspace-row"
                  key={workspace.workspaceCode}
                  data-confirming={confirming ? "true" : undefined}
                >
                  <div className="workspace-meta">
                    <span className="workspace-name">
                      {workspace.titleZh || workspace.workspaceCode}
                    </span>
                    <span className="workspace-code">{workspace.workspaceCode}</span>
                    <div className="workspace-tags">
                      <span className="workspace-tag">
                        {t("workspaces.profileTag", { profile: workspace.profileCode })}
                      </span>
                      <span className="workspace-tag">
                        {pluginCount > 0
                          ? t("workspaces.pluginCount", { count: pluginCount })
                          : t("workspaces.pluginAll")}
                      </span>
                      {skillCount > 0 ? (
                        <span className="workspace-tag">
                          {t("workspaces.skillCount", { count: skillCount })}
                        </span>
                      ) : null}
                    </div>
                    {workspace.descZh ? (
                      <small className="workspace-desc">{workspace.descZh}</small>
                    ) : null}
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
