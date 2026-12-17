// t('English text', { n: 3 }) → the text in the app's language ("{n}" filled in); missing text stays English, so a
// language can be added a screen at a time. useT() follows Settings › General › Language and re-renders on a change.
//
// The choice lives in localStorage ('koy.language', "" = Automatic): it's a per-device view preference like focus mode,
// it's read synchronously before the first paint (no English flash while /settings loads), and the desktop app's
// origin (tauri://localhost) is fixed, so it survives restarts.
import { useCallback, useSyncExternalStore } from 'react';
import { pickLocale, system } from './detect';
import { DEFAULT_LOCALE, LOCALES, type Locale } from './locales';
import { translate } from './translate';

export { LOCALES, type Locale } from './locales';

const KEY = 'koy.language';
const subs = new Set<() => void>();
let setting = (() => { try { return localStorage.getItem(KEY) ?? ''; } catch { return ''; } })();
let locale = resolve();

function resolve(): Locale { return pickLocale({ setting, ...system() }).locale; }
function apply() {
  locale = resolve();
  const el = document.documentElement; el.lang = locale; el.dir = LOCALES[locale].dir;
  subs.forEach((f) => f());
}
apply();
// "Automatic" follows the system: pick up a change of its languages without a restart.
if (typeof window !== 'undefined') window.addEventListener('languagechange', apply);
// Dev server: an edited language file reloads the page, so the language store stays one instance.
import.meta.hot?.accept(() => location.reload());

const subscribe = (f: () => void) => { subs.add(f); return () => { subs.delete(f); }; };

/** The Settings choice: "" = Automatic, else a locale code. */
export function useLanguageSetting(): [string, (v: string) => void] {
  return [useSyncExternalStore(subscribe, () => setting), setLanguage];
}
export function setLanguage(v: string) {
  setting = v in LOCALES ? v : '';
  try { localStorage.setItem(KEY, setting); } catch { /* storage off */ }
  apply();
}
/** The language Automatic resolves to on this computer. */
export const automaticLocale = () => pickLocale(system()).locale;
/** The app's language now, outside React (e.g. in callbacks). */
export const currentLocale = () => locale;
/** Outside components: t('Settings') in the current language. */
export const tNow = (text: string, vars?: Record<string, string | number>) => translate(locale ?? DEFAULT_LOCALE, text, vars);

export type T = (text: string, vars?: Record<string, string | number>) => string;
/** In components: const t = useT(); t('Settings'). */
export function useT(): T {
  const l = useSyncExternalStore(subscribe, () => locale);
  return useCallback((text: string, vars?: Record<string, string | number>) => translate(l, text, vars), [l]);
}

/** Marks English text for the catalog where it's defined (module-level constants); translate it where it's shown: t(x). */
export const tk = <S extends string>(text: S): S => text;
export { rich } from './rich';
