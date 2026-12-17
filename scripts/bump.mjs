// npm run bump -- <patch|minor|major|x.y.z>
// Sets the version in every package.json and the README heading, and turns CHANGELOG.md's "Unreleased" entries into a
// dated section for the new version. Then commit it and run the release pipeline (koy.yaml → pipelines.release): every
// installer is built on the owner's own machines (macOS, Windows, Linux) into one draft release — no GitHub Actions.
import fs from 'node:fs';
import path from 'node:path';
import { CHANGELOG, PACKAGES, currentVersion, root, section } from './changelog.mjs';

const arg = process.argv[2];
const cur = currentVersion();
const [maj, min, pat] = cur.split('.').map(Number);
const next = arg === 'major' ? `${maj + 1}.0.0` : arg === 'minor' ? `${maj}.${min + 1}.0` : arg === 'patch' ? `${maj}.${min}.${pat + 1}`
  : /^\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?$/.test(arg ?? '') ? arg : null;
if (!next) { console.error('Usage: npm run bump -- <patch|minor|major|x.y.z>'); process.exit(1); }

let log = fs.readFileSync(CHANGELOG, 'utf8');
const unreleased = section(log, 'Unreleased');
if (!unreleased) { console.error('✖ CHANGELOG.md has nothing under "## [Unreleased]". Describe the changes in this release first.'); process.exit(1); }
if (section(log, next) !== null) { console.error(`✖ CHANGELOG.md already has a section for ${next}.`); process.exit(1); }

const date = new Date().toISOString().slice(0, 10);
log = log.replace(/^## \[Unreleased\][^\n]*\n[\s\S]*?(?=^## \[|^\[[^\]]+\]:)/m, `## [Unreleased]\n\n## [${next}] - ${date}\n\n${unreleased}\n\n`);
// Comparison links at the bottom.
const repo = 'https://github.com/https-afliz-com/afliz-ide';
log = log.replace(/^\[Unreleased\]:.*$/m, `[Unreleased]: ${repo}/compare/v${next}...HEAD\n[${next}]: ${repo}/compare/v${cur}...v${next}`);
fs.writeFileSync(CHANGELOG, log);

for (const f of PACKAGES) {
  const p = path.join(root, f);
  fs.writeFileSync(p, fs.readFileSync(p, 'utf8').replace(/("version":\s*")[^"]+(")/, `$1${next}$2`));
}
// The Rust workspace (gateway and desktop shell) shares the version.
const cargo = path.join(root, 'Cargo.toml');
fs.writeFileSync(cargo, fs.readFileSync(cargo, 'utf8').replace(/(\[workspace\.package\][^[]*?\nversion\s*=\s*")[^"]+(")/, `$1${next}$2`));
// LICENSE names the version it covers (Business Source License 1.1 → "Licensed Work: KOY IDE x.y.z").
const license = path.join(root, 'LICENSE');
// …and each version becomes GPL-2.0-or-later four years after it is released (Change Date).
const changeDate = (() => { const d = new Date(); d.setUTCFullYear(d.getUTCFullYear() + 4); return d.toISOString().slice(0, 10); })();
if (fs.existsSync(license)) fs.writeFileSync(license, fs.readFileSync(license, 'utf8').replace(/^(Licensed Work:\s+KOY IDE ).+$/m, `$1${next}`).replace(/^(Change Date:\s+)\d{4}-\d{2}-\d{2}$/m, `$1${changeDate}`));
const readme = path.join(root, 'README.md');
fs.writeFileSync(readme, fs.readFileSync(readme, 'utf8').replace(/^(# KOY IDE.*\(v)[^)]+(\))/m, `$1${next.split('.').slice(0, 2).join('.')}$2`));
// Keep package-lock.json's workspace versions in step.
try { (await import('node:child_process')).execSync('npm install --package-lock-only --ignore-scripts', { cwd: root, stdio: 'ignore' }); } catch { /* lockfile refresh is best effort */ }
// …and Cargo.lock's (only the workspace's own crates; offline, no dependency changes), or the first build after the
// bump rewrites it and leaves the release commit dirty.
try { (await import('node:child_process')).execSync('cargo update --workspace --offline', { cwd: root, stdio: 'ignore' }); } catch { /* best effort */ }

console.log(`✔ ${cur} → ${next}. Release notes:\n\n${unreleased}\n\nNext: git add -A && git commit -m "release: v${next}" && npm run afliz -- pipeline release --trust --yes\n(the Mac builds and uploads to the draft; the Windows and Linux machines run release-platform on release/v${next}; then publish — docs/UPDATES.md)`);
