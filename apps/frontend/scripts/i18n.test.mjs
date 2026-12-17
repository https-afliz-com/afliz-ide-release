// Checks every language file against the English catalog: run with npm run test:i18n -w @koy/frontend.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { CATALOG, SRC, extract } from './i18n-extract.mjs';

const I18N = join(SRC, 'i18n');
const catalog = JSON.parse(readFileSync(CATALOG, 'utf8'));
const inCatalog = new Set(catalog);
const codes = [...readFileSync(join(I18N, 'locales.ts'), 'utf8').matchAll(/^\s+(\w+): \{ name: /gm)].map((m) => m[1]);
// {placeholders} plus the <b>/<code> tags rich() turns into elements: a translation keeps the same ones
const holes = (s) => [...s.matchAll(/\{(\w+)\}|<\/?(b|code)>/g)].map((m) => m[0]).sort().join(',');
/** A messages/<code>.ts file is `export default { 'English': 'Translation', … } as Record<string, string>;` */
const load = (code) => {
  const src = readFileSync(join(I18N, 'messages', `${code}.ts`), 'utf8');
  const body = src.slice(src.indexOf('export default') + 'export default'.length).replace(/\s+as\s+Record<string,\s*string>\s*;?\s*$/, '');
  return Function(`"use strict"; return (${body});`)();
};

test('catalog.json matches the t() calls in src', () => {
  const { keys, problems } = extract();
  assert.deepEqual(problems, []);
  assert.deepEqual(catalog, keys, 'run npm run i18n:extract -w @koy/frontend');
});

test('19 languages, each with a messages file registered in translate.ts', () => {
  assert.equal(codes.length, 19); assert.equal(codes[0], 'en');
  const tr = readFileSync(join(I18N, 'translate.ts'), 'utf8');
  for (const c of codes) {
    assert.ok(readdirSync(join(I18N, 'messages')).includes(`${c}.ts`), `messages/${c}.ts`);
    assert.match(tr, new RegExp(`import ${c} from './messages/${c}'`)); assert.match(tr, new RegExp(`[{ ]${c}[,} ]`));
  }
});

for (const code of codes) {
  test(`messages/${code}.ts`, () => {
    const m = load(code); const keys = Object.keys(m);
    if (code === 'en') return assert.equal(keys.length, 0, 'English is the source: messages/en.ts stays empty');
    for (const k of keys) {
      assert.ok(inCatalog.has(k), `${code}: not in the catalog: ${JSON.stringify(k)}`);
      assert.equal(typeof m[k], 'string'); assert.ok(m[k].trim(), `${code}: empty translation for ${JSON.stringify(k)}`);
      assert.equal(holes(m[k]), holes(k), `${code}: placeholders differ for ${JSON.stringify(k)}`);
    }
    if (keys.length) assert.deepEqual(catalog.filter((k) => !(k in m)), [], `${code}: missing translations`);
  });
}
