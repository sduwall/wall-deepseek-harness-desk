import { HarnessFrame } from "./components/HarnessFrame";
import { StartupView } from "./components/StartupView";
import { UpdateBanner } from "./components/UpdateBanner";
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

export function App() {
  return (
    <SsoGate>
    <main className="app-shell">
      <div className="top-right-bar">
        <NotificationCenter />
        <NoticeSyncBridge />
        <AccountChip />
      </div>
      <WorkspaceSwitchChip />
      <AccountMenuGuard />
      <section className="harness-surface" aria-label="Wall Harness">
        <HarnessFrame />
        <StartupView />
      </section>

      <UpdateBanner />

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
