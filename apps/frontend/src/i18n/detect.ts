// The app's language: the one chosen in Settings › General › Language, else the system's preferred languages (a
// language KOY has, or the main language of the region one names — "fr-CA" → French), else the system region (on a Mac:
// System Settings › General › Language & Region), else English.
import { DEFAULT_LOCALE, LOCALES, REGION_LANGUAGE, type Locale } from './locales';

type Source = 'setting' | 'languages' | 'region' | 'default';

export function pickLocale(
  input: { setting?: string | null; languages?: readonly string[]; region?: string | null },
  supported: readonly string[] = Object.keys(LOCALES),
): { locale: Locale; source: Source } {
  const has = (v: unknown): v is Locale => typeof v === 'string' && supported.includes(v);
  if (has(input.setting)) return { locale: input.setting, source: 'setting' };
  for (const tag of input.languages ?? []) {
    const [lang, ...rest] = tag.toLowerCase().split('-');
    if (has(lang)) return { locale: lang, source: 'languages' };
    const r = rest.find(p => p.length === 2)?.toUpperCase();
    const byRegion = r ? REGION_LANGUAGE[r] : undefined;
    if (has(byRegion)) return { locale: byRegion, source: 'languages' };
  }
  const byRegion = input.region ? REGION_LANGUAGE[input.region.toUpperCase()] : undefined;
  if (has(byRegion)) return { locale: byRegion, source: 'region' };
  return { locale: DEFAULT_LOCALE, source: 'default' };
}

/** What this computer says: its preferred languages and its region. */
export function system(): { languages: readonly string[]; region: string | null } {
  const languages = typeof navigator === 'undefined' ? [] : navigator.languages?.length ? navigator.languages : [navigator.language];
  let region: string | null = null;
  try {
    region = new Intl.Locale(Intl.DateTimeFormat().resolvedOptions().locale).maximize().region ?? null;
  } catch {
    // older WebKit: no Intl.Locale — the languages still count
  }
  return { languages, region };
}
