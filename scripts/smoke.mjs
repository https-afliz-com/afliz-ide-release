// node scripts/smoke.mjs [app executable] — smoke-test the production KOY IDE 2 built in release/ (this computer's app):
// starts it on fresh smoke data (scripts/smoke-data.mjs, in .smoke/run) and runs e2e/smoke.spec.ts. Runs inside a KOY
// pipeline (`npm run afliz -- smoke`, the release pipeline) after the stub-data tests passed. Exits non-zero on failure.
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { currentVersion, root } from './changelog.mjs';
import { SMOKE_DIR } from './smoke-data.mjs';

function findApp() {
  const rel = path.join(root, 'release');
  const candidates = process.platform === 'darwin' ? [path.join(rel, 'macos', 'KOY IDE 2.app', 'Contents', 'MacOS', 'koy-ide')]
    : process.platform === 'win32' ? [path.join(rel, 'windows', 'koy-ide.exe')] : [path.join(rel, 'linux', 'koy-ide')];
  return candidates.find((p) => fs.existsSync(p));
}

// The smoke test runs from KOY (a pipeline step, so every run is a task KOY learns from) on the production app built
// here — and only after the stub-data tests and system tests of the same commit passed (their artifacts).
if (!process.env.KOY_PIPELINE) {
  console.error('smoke: run it with KOY — `npm run afliz -- smoke` (or the release pipeline).');
  process.exit(2);
}
const git = (...a) => spawnSync('git', a, { cwd: root, encoding: 'utf8' }).stdout.trim();
const head = git('rev-parse', 'HEAD');
let built = null; try { built = JSON.parse(fs.readFileSync(path.join(root, 'release', 'build-info.json'), 'utf8')); } catch { /* not packaged here */ }
const art = (k) => { try { return JSON.parse(fs.readFileSync(path.join(root, '.smoke', 'artifacts', `${k}-${head}.json`), 'utf8')).ok; } catch { return false; } };
if (!process.argv[2]) {
  if (!built || built.commit !== head || built.dirty) { console.error(`smoke: the app in release/ isn't a production build of ${head.slice(0, 7)} — package it first (the package step)`); process.exit(1); }
  const missing = ['tests', 'system'].filter((k) => !art(k));
  if (missing.length) { console.error(`smoke: the stub-data ${missing.join(' and ')} of ${head.slice(0, 7)} haven't passed — run them first (they come before the smoke test)`); process.exit(1); }
}
const exe = process.argv[2] ? path.resolve(process.argv[2]) : findApp();
if (!exe || !fs.existsSync(exe)) { console.error('smoke: no packaged app found in release/ — run `npm run package` first, or pass the executable path'); process.exit(1); }
console.log(`smoke: ${exe} (expecting ${process.env.KOY_SMOKE_VERSION ?? currentVersion()})`);
const t0 = Date.now();
const r = spawnSync(process.platform === 'win32' ? 'npx.cmd' : 'npx', ['playwright', 'test', '-c', 'e2e/playwright.config.ts', 'smoke.spec.ts', '--retries=0', '--reporter=line'],
  { cwd: root, stdio: 'inherit', shell: process.platform === 'win32', env: { ...process.env, KOY_SMOKE_APP: exe, KOY_SMOKE_VERSION: process.env.KOY_SMOKE_VERSION ?? currentVersion() } });
// The report becomes the commit's smoke artifact: .smoke/artifacts/local-<commit>.json — publishing needs it.
let report = null; try { report = JSON.parse(fs.readFileSync(path.join(SMOKE_DIR, 'report.json'), 'utf8')); } catch { /* the run didn't get that far */ }
// The smoke artifact of this commit (publishing needs it).
const key = process.env.KOY_SMOKE_ARTIFACT ?? (!process.argv[2] ? `local-${head}` : null);
if (report) {
  report.seconds = Math.round((Date.now() - t0) / 1000);
  const slow = [...(report.checks ?? [])].sort((a, b) => b.ms - a.ms)[0];
  console.log(`smoke: ${report.ok ? 'passed' : 'FAILED'} — ${(report.checks ?? []).filter((c) => c.ok).length}/${(report.checks ?? []).length} checks in ${report.seconds}s${slow ? ` (slowest: ${slow.check}, ${(slow.ms / 1000).toFixed(1)}s)` : ''}; screenshots in ${path.join(SMOKE_DIR, 'shots')}`);
  if (key && report.ok && r.status === 0) {
    fs.mkdirSync(path.join(root, '.smoke', 'artifacts'), { recursive: true });
    fs.writeFileSync(path.join(root, '.smoke', 'artifacts', `${key}.json`), JSON.stringify(report, null, 2));
    console.log(`smoke: artifact .smoke/artifacts/${key}.json`);
  }
}
process.exit(r.status ?? 1);
