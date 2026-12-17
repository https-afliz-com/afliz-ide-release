// Files attached in chat (src/components/chatFiles.ts): what kind each one is, how long text is cut, what fits in one
// message. Run with npm run test:files -w @koy/frontend (Node loads the TypeScript file as it is).
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { admit, badge, clip, fileSize, kindOf, MAX_FILE_BYTES, MAX_FILES, noteOf, pastedName, TEXT_CAP } from '../src/components/chatFiles.ts';

test('the kind of a file: by its type, then its name', () => {
  assert.equal(kindOf('shot.png', 'image/png'), 'image');
  assert.equal(kindOf('photo.JPG', ''), 'image');
  assert.equal(kindOf('vite.log', ''), 'text');
  assert.equal(kindOf('data.csv', 'text/csv'), 'text');
  assert.equal(kindOf('package.json', 'application/json'), 'text');
  assert.equal(kindOf('App.tsx', ''), 'text');
  assert.equal(kindOf('Dockerfile', ''), 'text');
  assert.equal(kindOf('logo.svg', 'image/svg+xml'), 'text'); // SVG is text the model can read
  assert.equal(kindOf('report.pdf', 'application/pdf'), 'pdf');
  assert.equal(kindOf('photo.heic', 'image/heic'), 'file');
  assert.equal(kindOf('archive.zip', 'application/zip'), 'file');
});

test('long text keeps a quarter from the start and the rest from the end, as the gateway does', () => {
  assert.deepEqual(clip('short'), { text: 'short', truncated: false });
  const log = Array.from({ length: 20_000 }, (_, i) => `line ${i}`).join('\n');
  const c = clip(log);
  assert.ok(c.truncated && c.text.length <= TEXT_CAP, `${c.text.length}`);
  assert.ok(c.text.startsWith('line 0\n') && c.text.endsWith('line 19999'));
  assert.match(c.text, /\n… \[\d+ characters cut\] …\n/);
  const head = c.text.indexOf('\n…'); assert.ok(Math.abs(head - (TEXT_CAP - 100) / 4) < 2, `${head}`);
  // never half a character
  const emoji = '😀'.repeat(40_000); const e = clip(emoji);
  assert.ok(!/[\uD800-\uDBFF](?![\uDC00-\uDFFF])|(?<![\uD800-\uDBFF])[\uDC00-\uDFFF]/.test(e.text));
});

test('what fits: 10 files, 10 MB each, 25 MB in all; the same name replaces the file', () => {
  const mb = 1024 * 1024;
  const r = admit([], Array.from({ length: 12 }, (_, i) => ({ name: `${i}.txt`, size: 10 })));
  assert.equal(r.accepted.length, MAX_FILES);
  assert.deepEqual(r.rejected.map((x) => x.reason), ['too-many', 'too-many']);
  assert.deepEqual(admit([], [{ name: 'big.log', size: MAX_FILE_BYTES + 1 }]).rejected, [{ name: 'big.log', reason: 'too-big' }]);
  const three = admit([], [{ name: 'a', size: 9 * mb }, { name: 'b', size: 9 * mb }, { name: 'c', size: 9 * mb }]);
  assert.deepEqual(three.accepted, [0, 1]); assert.deepEqual(three.rejected, [{ name: 'c', reason: 'total' }]);
  const ten = Array.from({ length: 10 }, (_, i) => ({ name: `${i}.txt`, size: 10 }));
  assert.deepEqual(admit(ten, [{ name: '3.txt', size: 20 }]).accepted, [0]);
});

test('names, badges, sizes and notes', () => {
  assert.equal(pastedName('image.png', 'image/png', new Date(2026, 10, 11, 9, 5, 7)), 'pasted-090507.png');
  assert.equal(pastedName('loi-man-hinh.png', 'image/png'), 'loi-man-hinh.png');
  assert.equal(badge('vite.log'), 'LOG'); assert.equal(badge('Makefile'), '');
  assert.equal(fileSize(12), '12 B'); assert.equal(fileSize(2048), '2 KB'); assert.equal(fileSize(10 * 1024 * 1024), '10 MB');
  assert.equal(noteOf({ kind: 'text', truncated: true }), 'truncated');
  assert.equal(noteOf({ kind: 'pdf' }), 'not-read');
  assert.equal(noteOf({ kind: 'image' }), undefined);
  assert.equal(noteOf({ kind: 'image', note: 'not-seen' }), 'not-seen');
});
