// node scripts/smoke-data.mjs [dir] — smoke-test data for a packaged build: an empty KOY data folder and a small,
// committed Git project with a passing test suite, a README, nested folders and a .gitignore. Prints the paths as JSON.
// Nothing in it needs a model, a key or the network. It lives in .smoke/ in this repository (git-ignored: it stays on
// this computer) and is recreated fresh for every run; the last run's data is kept there to inspect.
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';

const FILES = {
  'README.md': '# Smoke project\n\nA tiny calculator library used to smoke-test KOY IDE 2 builds.\n',
  'package.json': JSON.stringify({ name: 'koy-smoke-project', version: '1.0.0', private: true, type: 'module', scripts: { test: 'node --test' } }, null, 2) + '\n',
  '.gitignore': 'node_modules/\n.koy/\n',
  'src/math.js': 'export const add = (a, b) => a + b;\nexport const sub = (a, b) => a - b;\n',
  'src/format/money.js': "export const money = (n) => `$${n.toFixed(2)}`;\n",
  'test/math.test.js': "import test from 'node:test';\nimport assert from 'node:assert/strict';\nimport { add, sub } from '../src/math.js';\n\ntest('add', () => assert.equal(add(2, 3), 5));\ntest('sub', () => assert.equal(sub(5, 3), 2));\n",
};

/** The repository root (the folder holding scripts/smoke-data.mjs), found from the current folder. Works from ESM and
 *  from Playwright's CommonJS transform alike, so no import.meta / __dirname. */
function repoRoot() {
  for (let d = process.cwd(); ; d = path.dirname(d)) {
    if (fs.existsSync(path.join(d, 'scripts', 'smoke-data.mjs'))) return d;
    if (path.dirname(d) === d) return process.cwd();
  }
}
/** .smoke/run — recreated for every smoke test (the rest of .smoke/, e.g. the release pipeline's state, is left alone). */
export const SMOKE_DIR = path.join(repoRoot(), '.smoke', 'run');

export function createSmokeData(dir = SMOKE_DIR) {
  const root = path.resolve(dir);
  fs.rmSync(root, { recursive: true, force: true });
  const workspace = path.join(root, 'smoke-project'); const data = path.join(root, 'data');
  for (const [rel, body] of Object.entries(FILES)) { fs.mkdirSync(path.dirname(path.join(workspace, rel)), { recursive: true }); fs.writeFileSync(path.join(workspace, rel), body); }
  fs.mkdirSync(data, { recursive: true });
  const git = (...a) => execFileSync('git', a, { cwd: workspace, stdio: 'ignore' });
  git('init', '-q', '-b', 'main'); git('config', 'user.email', 'smoke@koy.local'); git('config', 'user.name', 'KOY Smoke');
  git('add', '-A'); git('commit', '-q', '-m', 'Smoke fixture');
  git('checkout', '-q', '-b', 'feature/smoke'); git('checkout', '-q', 'main');
  return { root, workspace, data };
}

// Run directly (not imported by e2e/smoke.spec.ts, which Playwright loads as CommonJS — so no import.meta here).
if (/smoke-data\.mjs$/.test(process.argv[1] ?? '')) {
  console.log(JSON.stringify(createSmokeData(process.argv[2] ?? SMOKE_DIR)));
}
