import { HarnessFrame } from "./components/HarnessFrame";
import { StartupView } from "./components/StartupView";
import { UpdateBanner } from "./components/UpdateBanner";
import { ProjectDirNotice } from "./components/ProjectDirNotice";
import { LogsPanel } from "./components/LogsPanel";
import { SettingsPanel } from "./components/SettingsPanel";
import { RecipesPanel } from "./components/RecipesPanel";
import { CapabilityAnalyticsPanel } from "./components/CapabilityAnalyticsPanel";
import { PluginCenterPanel } from "./components/PluginCenterPanel";
import { Onboarding } from "./components/Onboarding";
import { Toast } from "./components/Toast";
import { SsoGate } from "./components/SsoGate";
import { AccountChip } from "./components/AccountChip";
import { NotificationCenter } from "./components/NotificationCenter";
import { WorkspaceSwitchChip } from "./components/WorkspaceSwitchChip";
import { AccountMenuGuard } from "./components/AccountMenuGuard";
import { FeedbackPanel } from "./components/FeedbackPanel";
import { CompatFixMinePanel } from "./components/CompatFixMinePanel";
import { NoticeSyncBridge } from "./lib/noticeSync";
import { useSession } from "./lib/session";
import { useHarness } from "./store";

export function App() {
  const { state } = useHarness();
  // 访客模式没有工作台目录：顶部切换胶囊整块隐藏（设置页里另有说明）。
  const session = useSession();
  // 全屏面板打开时，右上角常驻栏（铃铛 + 账号胶囊）会和面板自己的「刷新 / ×」挤在同一角落，
  // 两层按钮叠着看着像交叉。面板是独占视图，打开时把常驻栏收起来，关掉面板自然恢复。
  const panelOpen =
    state.logsOpen ||
    state.settingsOpen ||
    state.recipesOpen ||
    state.pluginCenterOpen ||
    state.capabilityOpen ||
    state.onboardingOpen ||
    state.feedbackOpen ||
    state.compatFixOpen;

  return (
    <SsoGate>
    <main className={`app-shell${panelOpen ? " panel-open" : ""}`}>
      <div className="top-right-bar">
        <NotificationCenter />
        <NoticeSyncBridge />
        <AccountChip />
      </div>
      {session.mode === "guest" ? null : <WorkspaceSwitchChip />}
      <AccountMenuGuard />
      <section className="harness-surface" aria-label="Wall Harness">
        <HarnessFrame />
        <StartupView />
      </section>

      <UpdateBanner />
      {/* 工作目录失效提示：不阻断主界面，但要一直可见，直到用户修好或选择稍后处理。 */}
      {panelOpen ? null : <ProjectDirNotice />}

      <LogsPanel />
      <FeedbackPanel />
      <CompatFixMinePanel />
      <SettingsPanel />
      <RecipesPanel />
      <PluginCenterPanel />
      <CapabilityAnalyticsPanel />
      <Onboarding />
      <Toast />
    </main>
    </SsoGate>
  );
}
