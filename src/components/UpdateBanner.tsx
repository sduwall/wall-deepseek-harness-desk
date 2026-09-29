import { useHarness } from "../store";
import { shouldShowAppUpdateBanner } from "../update-banner.js";

// The App update banner that slides in when a new version is available and the
// user has not ignored/dismissed that specific version.
export function UpdateBanner() {
  const { state, t, installAppUpdate } = useHarness();
  const update = state.appUpdate;
  const ignoredVersion = localStorage.getItem("ignoredAppUpdateVersion");
  const dismissedVersion = localStorage.getItem("dismissedAppUpdateVersion");
  const show = update ? shouldShowAppUpdateBanner(update, ignoredVersion, dismissedVersion) : false;

  if (!show || !update) return null;

  const ignore = () => {
    if (update.latest_version) {
      localStorage.setItem("ignoredAppUpdateVersion", update.latest_version);
      localStorage.removeItem("dismissedAppUpdateVersion");
    }
  };
  const dismiss = () => {
    if (update.latest_version) localStorage.setItem("dismissedAppUpdateVersion", update.latest_version);
  };

  return (
    <section className="update-banner" id="app-update-banner" aria-live="polite">
      <div className="update-banner-icon" aria-hidden="true">↓</div>
      <div className="update-banner-copy">
        <strong>Wall Harness Desk</strong>
        <span id="app-update-banner-text">{t("update.bannerWith", { version: update.latest_version ?? "" })}</span>
      </div>
      <button
        className="primary-button compact-button"
        id="app-update-banner-install"
        onClick={() => void installAppUpdate()}
      >
        {t("update.install")}
      </button>
      <button
        className="icon-button compact-icon-button"
        id="app-update-banner-ignore"
        title={t("update.ignoreTitle")}
        onClick={ignore}
      >
        ⌁
      </button>
      <button
        className="icon-button compact-icon-button"
        id="app-update-banner-dismiss"
        title={t("update.dismissTitle")}
        onClick={dismiss}
      >
        ×
      </button>
    </section>
  );
}
