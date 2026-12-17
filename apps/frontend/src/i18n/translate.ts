import type { Locale } from './locales';
import en from './messages/en';
import vi from './messages/vi';
import ja from './messages/ja';
import ko from './messages/ko';
import zh from './messages/zh';
import th from './messages/th';
import id from './messages/id';
import ms from './messages/ms';
import fr from './messages/fr';
import de from './messages/de';
import es from './messages/es';
import pt from './messages/pt';
import it from './messages/it';
import nl from './messages/nl';
import pl from './messages/pl';
import ru from './messages/ru';
import uk from './messages/uk';
import tr from './messages/tr';
import ar from './messages/ar';

const MESSAGES: Record<Locale, Record<string, string>> = { en, vi, ja, ko, zh, th, id, ms, fr, de, es, pt, it, nl, pl, ru, uk, tr, ar };

/** English text → the text in `locale` ("{n}" filled in from vars); missing text stays English. */
export function translate(locale: Locale, text: string, vars?: Record<string, string | number>): string {
  const out = MESSAGES[locale]?.[text] || text;
  return vars ? out.replace(/\{(\w+)\}/g, (m, k: string) => (k in vars ? String(vars[k]) : m)) : out;
}
