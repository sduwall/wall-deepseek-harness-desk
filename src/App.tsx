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

export function App() {
  return (
    <main className="app-shell">
      <section className="harness-surface" aria-label="Wall Harness">
        <HarnessFrame />
        <StartupView />
      </section>

      <UpdateBanner />

      <LogsPanel />
      <SettingsPanel />
      <RecipesPanel />
      <PluginCenterPanel />
      <CapabilityAnalyticsPanel />
      <Onboarding />
      <Toast />
    </main>
  );
}
