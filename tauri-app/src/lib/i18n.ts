// A tiny `t()` factory bound to a resolved language. The pure i18n data/helpers
// live in `../i18n.js` (kept as plain JS so the Node test suite keeps working);
// import those directly when you need `translate`/`LANGUAGES`/etc.
import { translate, resolveLanguage } from "../i18n.js";
import type { Lang } from "../types";

/** Build a translator bound to a concrete language. */
export function makeTranslator(lang: Lang) {
  return (key: string, vars?: Record<string, string | number>): string =>
    translate(key, lang, vars);
}

export function resolveLang(pref: string): Lang {
  return resolveLanguage(pref) as Lang;
}
