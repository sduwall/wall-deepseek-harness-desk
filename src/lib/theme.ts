// Theme helpers for the shell. Kept separate so both the React entry and the
// store can persist the active theme without a circular import.

export function systemTheme(): "light" | "dark" {
  return window.matchMedia?.("(prefers-color-scheme: dark)").matches ? "dark" : "light";
}

export function applyColorScheme(theme: "light" | "dark" = systemTheme()): void {
  const next = theme === "dark" ? "dark" : "light";
  document.documentElement.dataset.theme = next;
  document.documentElement.style.colorScheme = next;
  localStorage.setItem("windowTheme", next);
}

/** Persist the currently painted theme before the WebView is destroyed. */
export function rememberColorScheme(): void {
  const theme = document.documentElement.dataset.theme === "dark" ? "dark" : "light";
  localStorage.setItem("windowTheme", theme);
}

export function watchColorScheme(onChange: () => void): void {
  const mql = window.matchMedia?.("(prefers-color-scheme: dark)");
  if (!mql) return;
  if (mql.addEventListener) {
    mql.addEventListener("change", onChange);
  } else {
    mql.addListener?.(onChange);
  }
  // Re-sync shortly after the WebView finishes applying its native scheme.
  window.setTimeout(onChange, 250);
}
