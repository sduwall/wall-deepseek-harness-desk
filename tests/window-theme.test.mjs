import assert from "assert";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = dirname(dirname(fileURLToPath(import.meta.url)));
const html = readFileSync(join(root, "src", "index.html"), "utf8");
const styles = readFileSync(join(root, "public", "styles.css"), "utf8");
const main = readFileSync(join(root, "src", "main.tsx"), "utf8");

const preflightThemeScript = html.indexOf('localStorage.getItem("windowTheme")');
// The stylesheet href is document-relative ("./styles.css") in packaged builds
// and may be root-relative ("/styles.css") in dev. Match the <link> tag itself
// instead of a fixed href, so both forms are accepted — only its position
// relative to the preflight script matters for the no-flash guarantee.
const stylesheetTag = html.match(
  /<link\b(?=[^>]*\brel="stylesheet")(?=[^>]*\bhref="[^"]*styles\.css")[^>]*>/,
);
const stylesheet = stylesheetTag ? html.indexOf(stylesheetTag[0]) : -1;

assert.ok(preflightThemeScript >= 0, "the initial theme must be read from storage");
assert.ok(stylesheet >= 0, "the stylesheet link must be present in index.html");
assert.ok(
  preflightThemeScript < stylesheet,
  "the stored theme must be applied before the stylesheet loads",
);
assert.match(
  styles,
  /:root\[data-theme="dark"\]/,
  "dark theme CSS must support the restored theme attribute",
);
assert.match(
  main,
  /pagehide[\s\S]*rememberColorScheme|rememberColorScheme[\s\S]*pagehide/,
  "the current theme must be remembered before a WebView is destroyed",
);
assert.match(
  main,
  /window-hidden[\s\S]*rememberColorScheme|rememberColorScheme[\s\S]*window-hidden/,
  "window hiding must persist the current theme",
);

console.log("✓ dark theme is restored before a reopened WebView paints");
