// KOY IDE's languages, each in its own name. To add one: list it here, add messages/<code>.ts (English text → that
// language; anything missing stays English) and register it in translate.ts. It's then picked automatically from the
// system's languages or region, and listed in Settings › General › Language.

export const LOCALES = {
  en: { name: 'English', english: 'English', dir: 'ltr' },
  vi: { name: 'Tiếng Việt', english: 'Vietnamese', dir: 'ltr' },
  ja: { name: '日本語', english: 'Japanese', dir: 'ltr' },
  ko: { name: '한국어', english: 'Korean', dir: 'ltr' },
  zh: { name: '简体中文', english: 'Chinese (Simplified)', dir: 'ltr' },
  th: { name: 'ไทย', english: 'Thai', dir: 'ltr' },
  id: { name: 'Bahasa Indonesia', english: 'Indonesian', dir: 'ltr' },
  ms: { name: 'Bahasa Melayu', english: 'Malay', dir: 'ltr' },
  fr: { name: 'Français', english: 'French', dir: 'ltr' },
  de: { name: 'Deutsch', english: 'German', dir: 'ltr' },
  es: { name: 'Español', english: 'Spanish', dir: 'ltr' },
  pt: { name: 'Português', english: 'Portuguese', dir: 'ltr' },
  it: { name: 'Italiano', english: 'Italian', dir: 'ltr' },
  nl: { name: 'Nederlands', english: 'Dutch', dir: 'ltr' },
  pl: { name: 'Polski', english: 'Polish', dir: 'ltr' },
  ru: { name: 'Русский', english: 'Russian', dir: 'ltr' },
  uk: { name: 'Українська', english: 'Ukrainian', dir: 'ltr' },
  tr: { name: 'Türkçe', english: 'Turkish', dir: 'ltr' },
  ar: { name: 'العربية', english: 'Arabic', dir: 'rtl' },
} as const satisfies Record<string, { name: string; english: string; dir: 'ltr' | 'rtl' }>;

export type Locale = keyof typeof LOCALES;
export const DEFAULT_LOCALE: Locale = 'en';

/** The main language of a country (ISO 3166-1 alpha-2), for a region whose language KOY has. */
export const REGION_LANGUAGE: Record<string, string> = {
  VN: 'vi', JP: 'ja', KR: 'ko', CN: 'zh', TW: 'zh', HK: 'zh', TH: 'th', ID: 'id', MY: 'ms', FR: 'fr', BE: 'fr',
  DE: 'de', AT: 'de', CH: 'de', ES: 'es', MX: 'es', AR: 'es', PT: 'pt', BR: 'pt', IT: 'it', NL: 'nl', PL: 'pl',
  RU: 'ru', UA: 'uk', TR: 'tr', SA: 'ar', AE: 'ar', US: 'en', GB: 'en', AU: 'en', CA: 'en', NZ: 'en', IE: 'en', SG: 'en', IN: 'en',
};
