// Collects every English text the UI translates — the literal first argument of t('…'), tk('…') or tNow('…') in
// apps/frontend/src, plus the fixed text the UI shows from @koy/shared (chat command help, routing profile names; rendered
// as t(x)) — into src/i18n/catalog.json (sorted, unique). Translators work from that file.
//   node apps/frontend/scripts/i18n-extract.mjs          write the catalog
//   node apps/frontend/scripts/i18n-extract.mjs --check  exit 1 when it's out of date
import { readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join, relative } from 'node:path';
import { fileURLToPath } from 'node:url';

export const SRC = fileURLToPath(new URL('../src', import.meta.url));
export const CATALOG = join(SRC, 'i18n', 'catalog.json');
const SHARED = fileURLToPath(new URL('../../../packages/shared/src', import.meta.url));
/** @koy/shared files → their properties the UI shows through t(x). */
const SHARED_TEXT = { 'commands.ts': ['summary', 'description'], 'constants.ts': ['label', 'hint'] };
const LIT = String.raw`('(?:[^'\\\n]|\\.)*'|"(?:[^"\\\n]|\\.)*"|` + '`' + String.raw`(?:[^` + '`' + String.raw`\\]|\\.)*` + '`)';
const CALL = new RegExp(String.raw`(?<![\w.$])(?:t|tk|tNow)\(\s*` + LIT, 'g');
const prop = (names) => new RegExp(String.raw`\b(?:${names.join('|')}):\s*` + LIT, 'g');

const files = (dir) => readdirSync(dir, { withFileTypes: true }).flatMap((e) =>
  e.isDirectory() ? (e.name === 'messages' ? [] : files(join(dir, e.name))) : /\.(tsx?|mjs|js)$/.test(e.name) ? [join(dir, e.name)] : []);

/** A JS string literal's text, or null for a template with ${…}. */
function text(lit) {
  if (lit.startsWith('`')) return lit.includes('${') ? null : lit.slice(1, -1);
  if (lit.startsWith('"')) return JSON.parse(lit);
  return JSON.parse(`"${lit.slice(1, -1).replace(/\\'/g, "'").replace(/"/g, '\\"')}"`);
}

/** { keys: sorted unique texts, problems: calls whose key isn't a plain literal } */
export function extract() {
  const keys = new Set(); const problems = [];
  const scan = (f, re) => {
    for (const m of readFileSync(f, 'utf8').matchAll(re)) {
      const s = text(m[1]); const where = relative(SRC, f);
      if (s === null) problems.push(`${where}: template key ${m[1].slice(0, 60)}`);
      else if (!s.trim()) problems.push(`${where}: empty key`);
      else keys.add(s);
    }
  };
  for (const f of files(SRC)) scan(f, CALL);
  for (const [f, names] of Object.entries(SHARED_TEXT)) scan(join(SHARED, f), prop(names));
  return { keys: [...keys].sort((a, b) => (a < b ? -1 : a > b ? 1 : 0)), problems };
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const { keys, problems } = extract();
  for (const p of problems) console.error(`i18n: ${p}`);
  const out = JSON.stringify(keys, null, 2) + '\n';
  if (process.argv.includes('--check')) {
    let cur = ''; try { cur = readFileSync(CATALOG, 'utf8'); } catch { /* none yet */ }
    if (cur !== out) { console.error('i18n: catalog.json is out of date — run npm run i18n:extract -w @koy/frontend'); process.exit(1); }
  } else { writeFileSync(CATALOG, out); console.log(`i18n: ${keys.length} texts → ${relative(process.cwd(), CATALOG)}`); }
  if (problems.length) process.exit(1);
}
