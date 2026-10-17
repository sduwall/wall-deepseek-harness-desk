import { useHarness } from "../store";

// First-launch welcome overlay: introduces Wall Harness Desk and its three
// headline shell features, then dismisses (persisting a seen flag) so it never
// reappears unless the user replays it from Settings → General.
export function Onboarding() {
  const { state, t, closeOnboarding } = useHarness();
  if (!state.onboardingOpen) return null;
  return (
    <section
      className="onboarding-overlay"
      id="onboarding-overlay"
      role="dialog"
      aria-modal="true"
      aria-label={t("onboarding.title")}
    >
      <div className="onboarding-card">
        <div className="brand-mark" aria-hidden="true">H</div>
        <h1>{t("onboarding.title")}</h1>
        <p className="onboarding-intro">{t("onboarding.intro")}</p>
        <div className="onboarding-cards">
          <div className="onboarding-feature">
            <h3>{t("onboarding.card1Title")}</h3>
            <p>{t("onboarding.card1Desc")}</p>
          </div>
          <div className="onboarding-feature">
            <h3>{t("onboarding.card2Title")}</h3>
            <p>{t("onboarding.card2Desc")}</p>
          </div>
          <div className="onboarding-feature">
            <h3>{t("onboarding.card3Title")}</h3>
            <p>{t("onboarding.card3Desc")}</p>
          </div>
        </div>
        <div className="onboarding-actions">
          <button className="primary-button" id="onboarding-start-button" onClick={closeOnboarding}>
            {t("onboarding.start")}
          </button>
        </div>
      </div>
    </section>
  );
}
