// Shared CHANGELOG.md / version helpers for scripts/bump.mjs and scripts/release.mjs.
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

export const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
export const CHANGELOG = path.join(root, 'CHANGELOG.md');
/** Every package.json that carries the product version (kept identical). */
/** Every package.json that carries the version: the root and each workspace (apps/*, packages/*), so new packages are never missed. */
export const PACKAGES = ['package.json', ...['apps', 'packages', 'tests'].flatMap((d) => fs.readdirSync(path.join(root, d)).map((p) => `${d}/${p}/package.json`).filter((f) => fs.existsSync(path.join(root, f))).sort())];

export const readJson = (f) => JSON.parse(fs.readFileSync(path.join(root, f), 'utf8'));
export const currentVersion = () => readJson('package.json').version;

/** The body of one `## [name]` section (without its heading), or null when the section is missing. */
export function section(text, name) {
  const esc = name.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
  const m = new RegExp(`^## \\[${esc}\\][^\\n]*\\n([\\s\\S]*?)(?=^## \\[|^\\[[^\\]]+\\]:|(?![\\s\\S]))`, 'm').exec(text);
  return m ? m[1].trim() : null;
}

/** Package versions that differ from the root one, as "file: version". */
export function versionMismatches() {
  const v = currentVersion();
  const cargo = /\[workspace\.package\][^[]*?\nversion\s*=\s*"([^"]+)"/.exec(fs.readFileSync(path.join(root, 'Cargo.toml'), 'utf8'))?.[1];
  return [...PACKAGES.map((f) => [f, readJson(f).version]), ['Cargo.toml', cargo]].filter(([, x]) => x !== v).map(([f, x]) => `${f}: ${x}`);
}

export const RELEASES_URL = 'https://github.com/https-afliz-com/koy-ide-releases';
/** Added to every GitHub release body: GitHub always attaches source archives, but here they hold no KOY IDE 2 source. */
export const ARCHIVE_NOTE = '> The installers above are the product. “Source code (zip / tar.gz)” is added to every release by GitHub and only '
  + 'contains this repository’s README, LICENSE and CHANGELOG — KOY IDE 2’s source code is not published.';

/**
 * The changelog for the public releases repository: released versions only (Unreleased work stays private), a preamble
 * for people downloading the app, and version links to the public release pages instead of the private repository.
 */
/**
 * The key points of a changelog section, for the public releases repository: each entry becomes its bold title or its
 * first clause (no implementation detail), at most `max` per heading. The app's What's New keeps the full notes.
 */
/**
 * A version's notes as users see them: what changed in the app (features, changes, fixes, security). Entries under
 * "### Internal" — the release pipeline, CI, tooling — stay in CHANGELOG.md but never reach What's New, release pages
 * or the public changelog.
 */
export function userFacing(sectionText) {
  return sectionText.replace(/^### Internal\b[\s\S]*?(?=^#{2,3} |(?![\s\S]))/gm, '').replace(/\n{3,}/g, '\n\n').trim();
}

export function keyPoints(sectionText) {
  sectionText = userFacing(sectionText);
  const out = []; const entries = []; let cur = null;
  for (const line of sectionText.split('\n')) {
    if (/^#{2,4} /.test(line)) { if (cur) entries.push(cur); cur = null; entries.push({ heading: line }); continue; }
    if (/^- /.test(line)) { if (cur) entries.push(cur); cur = { text: line.slice(2) }; continue; }
    if (cur && /^\s+\S/.test(line)) cur.text += ` ${line.trim()}`;
  }
  if (cur) entries.push(cur);
  // The first sentence: up to the first ". " outside `code` and "quotes" ("e.g." / "i.e." don't end it).
  const firstSentence = (x) => {
    let q = null;
    for (let i = 0; i < x.length; i++) {
      const c = x[i];
      if (c === '`' || c === '"') q = q === c ? null : q ?? c;
      if (!q && c === '.' && (i === x.length - 1 || /\s/.test(x[i + 1])) && !/\b(e\.g|i\.e|etc|vs)$/.test(x.slice(Math.max(0, i - 4), i))) return x.slice(0, i);
    }
    return x;
  };
  const short = (x) => (x.length > 160 ? `${x.slice(0, 157).replace(/\s+\S*$/, '')}…` : x);
  for (const e of entries) {
    if (e.heading) { if (out.length) out.push(''); out.push(e.heading, ''); continue; }
    // Every change of the version, one line each: "**Title** — what it does" or the entry's first sentence.
    const bold = /^\*\*([^*]+)\*\*\s*([\s\S]*)$/.exec(e.text);
    if (bold) {
      // "**X** (detail): …" reads as "**X** — detail: …".
      const rest = firstSentence(bold[2]).replace(/^\s*\(([^()]*)\)\s*([:;,])/, '$1$2').replace(/^[\s:;,.—–-]+/, '').trim();
      out.push(`- **${bold[1].replace(/[:.]$/, '')}**${rest ? ` — ${short(rest)}` : ''}`);
    } else out.push(`- ${short(firstSentence(e.text).trim())}`);
  }
  return out.join('\n').replace(/\n{3,}/g, '\n\n').trim();
}

/** Every released version's key points (Unreleased stays private). */
function summarized(body) {
  const parts = body.split(/^(?=## \[)/m);
  return parts.map((p) => { const [head, ...rest] = p.split('\n'); return /^## \[/.test(head) ? `${head}\n\n${keyPoints(rest.join('\n'))}\n` : p; }).join('\n').replace(/\n{3,}/g, '\n\n').trim();
}

export function publicChangelog(text) {
  const firstVersion = text.search(/^## \[(?!Unreleased\])/m);
  const body = (firstVersion >= 0 ? text.slice(firstVersion) : '')
    .replace(/^\[[^\]]+\]:.*$/gm, '').trimEnd();
  const versions = [...body.matchAll(/^## \[([^\]]+)\]/gm)].map((m) => m[1]);
  return `# KOY IDE 2 changelog

What changed in the app in each release of KOY IDE 2. Download a version from its [release page](${RELEASES_URL}/releases);
the app shows the full notes in **Help → What's New**.

${summarized(body)}

${versions.map((v) => `[${v}]: ${RELEASES_URL}/releases/tag/v${v}`).join('\n')}
`;
}

/** GitHub release body: the version's notes (or Unreleased for a nightly) plus the source-archive note. */
export function releaseBody(version, { sha = '' } = {}) {
  const text = fs.readFileSync(CHANGELOG, 'utf8');
  const notes = section(text, version) && keyPoints(section(text, version));
  if (!notes) throw new Error(`CHANGELOG.md has no "## [${version}]" section`);
  // Release pages show what changed in the app; the full notes are in the app (Help → What's New).
  return `${notes}${sha ? `\n\nCommit: ${sha}` : ''}\n\nFull notes: Help → What's New in the app · history: [CHANGELOG.md](${RELEASES_URL}/blob/main/CHANGELOG.md)\n\n${ARCHIVE_NOTE}\n`;
}

// CLI for the workflows:  node scripts/changelog.mjs notes <version> [--nightly] [--sha <commit>]  |  node scripts/changelog.mjs public
if (import.meta.url === pathToFileURL(process.argv[1] ?? '').href) {
  const [cmd, v] = process.argv.slice(2);
  const sha = process.argv.includes('--sha') ? process.argv[process.argv.indexOf('--sha') + 1] : '';
  if (cmd === 'notes') process.stdout.write(releaseBody(v, { sha }));
  else if (cmd === 'public') process.stdout.write(publicChangelog(fs.readFileSync(CHANGELOG, 'utf8')));
  else { console.error('Usage: node scripts/changelog.mjs notes <version> [--nightly] [--sha <commit>] | public'); process.exit(1); }
}

/**
 * The app's name carries its major version — "KOY IDE 2" is every 2.x.y — so an installed 2.x is never mistaken for 1.x
 * (Electron, "KOY IDE") or a future 3.x. Null when they fit, else why not. Side-by-side editions (--name) aren't checked.
 */
export function nameFitsVersion(name, v) {
  const major = String(v).split('.')[0];
  const m = /^KOY IDE (\d+)$/.exec(String(name ?? ''));
  if (!m) return `the app is named "${name}" — a release is named "KOY IDE ${major}" (its major version)`;
  return m[1] === major ? null : `the app is named "${name}" but this is version ${v} — rename it to "KOY IDE ${major}" (tauri.conf.json → productName, with a new identifier) or release a ${m[1]}.x version`;
}
