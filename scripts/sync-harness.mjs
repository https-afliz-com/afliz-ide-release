// npm run harness:sync [-- <path>] [--no-pull]
//
// Brings the latest AI Harness (github.com/https-afliz-com/ai-harness, private; Anh Luu Services Co. Ltd., Business
// Source License 1.1) into KOY IDE 2's agent library:
//   1. Gets the code: `git pull` in the clone at ../ai-harness (cloned from GitHub on first run — uses your git login),
//      or reads the folder you pass (e.g. a downloaded ai-harness-main) as is.
//   2. Merges the harness's sub-agent templates into ONE agent per job (explore, plan, implement, verify, review, …).
//      Where both teams have a template for the same job, the AFLIZ (team 2) version is used and the other is kept as
//      a variant; identical copies are dropped.
//   3. Reads the AFLIZ orchestrator loops and the `afliz` CLI's commands and options (pm, build, review, aiops,
//      configure), which KOY runs natively (/afliz … in chat, Run in Manage Agents).
// The result is JSON (crates/koy-gateway/data/harness.json), compiled into the gateway — commit it.
// Nothing from the harness is executed; templates are prompt text.
import { execFileSync } from 'node:child_process';
import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { root } from './changelog.mjs';

const REPO = 'https://github.com/https-afliz-com/ai-harness.git';
const args = process.argv.slice(2);
const given = args.find((a) => !a.startsWith('--'));
const src = path.resolve(given ?? path.join(root, '..', 'ai-harness'));
const out = path.join(root, 'crates/koy-gateway/data/harness.json');
const git = (...a) => execFileSync('git', a, { cwd: src, encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'] }).trim();

// ── 1. Source ───────────────────────────────────────────────────────────────────────────────────────────────────────
if (!fs.existsSync(src)) {
  if (given) { console.error(`✖ ${src} not found`); process.exit(1); }
  console.log(`Cloning ${REPO} → ${src} …`);
  try { execFileSync('git', ['clone', '--quiet', REPO, src], { stdio: 'inherit' }); }
  catch {
    console.error(`✖ Couldn't clone ${REPO}. The repository is private: your git login (the token saved in Keychain) needs\n  read access to https-afliz-com/ai-harness — edit the token on github.com to include it, then rerun.`);
    process.exit(1);
  }
}
const isGit = fs.existsSync(path.join(src, '.git'));
let commit = null; let branch = null;
if (isGit) {
  if (!args.includes('--no-pull')) {
    try { execFileSync('git', ['pull', '--ff-only', '--quiet'], { cwd: src, stdio: 'inherit' }); }
    catch { console.error('✖ git pull failed (local changes, a diverged branch, or no access) — fix it in that folder, or rerun with --no-pull.'); process.exit(1); }
  }
  commit = git('rev-parse', '--short=12', 'HEAD'); branch = git('rev-parse', '--abbrev-ref', 'HEAD');
} else console.warn(`⚠ ${src} is not a git checkout — using its files as they are (run without a path to sync from GitHub).`);

const read = (rel) => fs.readFileSync(path.join(src, rel), 'utf8');
const exists = (rel) => fs.existsSync(path.join(src, rel));
const mdFiles = (rel) => (exists(rel) ? fs.readdirSync(path.join(src, rel)).filter((f) => f.endsWith('.md')).sort() : []);
const sectionOf = (md, title) => new RegExp(`^## ${title}[^\\n]*\\n([\\s\\S]*?)(?=^## |(?![\\s\\S]))`, 'm').exec(md)?.[1].trim() ?? '';
const bullets = (text) => text.split('\n').filter((l) => /^\s*-\s+/.test(l)).map((l) => l.replace(/^\s*-\s+/, '').trim());
const hash = (s) => crypto.createHash('sha1').update(s).digest('hex');

// ── 2. One agent per job ────────────────────────────────────────────────────────────────────────────────────────────
const TEAMS = { h1: { name: 'Harness team 1', agents: 'harness-team-1/agents' }, h2: { name: 'AFLIZ (team 2)', agents: 'harness-team-2/assistant/agents' }, h3: { name: 'Harness team 3', agents: 'harness-team-3' } };
/** Jobs in roster order. `from`: harness templates for the job, preferred first. `legacy`: older KOY roster keys. */
const JOBS = [
  { key: 'explore', name: 'Explore', icon: '🔎', from: ['h2/coder-1', 'h1/explore'], legacy: ['h1-explore', 'h2-coder-1'], profile: 'fast', core: true },
  { key: 'plan', name: 'Plan', icon: '🗺', from: ['h2/coder-2', 'h1/plan'], legacy: ['planner', 'h1-plan', 'h2-coder-2'], profile: 'balanced', core: true },
  { key: 'implement', name: 'Implement', icon: '＜＞', from: ['h2/coder-3', 'h1/implement'], legacy: ['coder', 'h1-implement', 'h2-coder-3'], profile: 'balanced', core: true },
  { key: 'verify', name: 'Verify', icon: '🧪', from: ['h2/tester-2'], legacy: ['tester', 'h2-tester-2'], profile: 'private-local', core: true },
  { key: 'review', name: 'Review', icon: '🛡', from: ['h2/pr-review', 'h1/pr-review'], legacy: ['security', 'h1-pr-review', 'h2-pr-review'], profile: 'review-only', core: true },
  { key: 'fix', name: 'Fix review findings', icon: '🩹', from: ['h2/pr-fix', 'h1/pr-fix'], legacy: ['h1-pr-fix', 'h2-pr-fix'], profile: 'balanced' },
  { key: 'pr', name: 'Create pull request', icon: '⇪', from: ['h1/pr-create'], legacy: ['h1-pr-create'], profile: 'fast' },
  { key: 'requirements', name: 'Requirements', icon: '📋', from: ['h2/pm-agent-1'], legacy: ['h2-pm-agent-1'], profile: 'balanced' },
  { key: 'tasks', name: 'Task breakdown', icon: '🗂', from: ['h2/pm-agent-2'], legacy: ['h2-pm-agent-2'], profile: 'balanced' },
  { key: 'configure', name: 'Configure', icon: '⚙', from: ['h2/config-agent'], legacy: ['h2-config-agent'], profile: 'fast' },
  { key: 'notify', name: 'Notify', icon: '🔔', from: ['h2/notification-agent'], legacy: ['h2-notification-agent'], profile: 'fast' },
];
/** Templates that are orchestrators, not agents — KOY runs them as loops instead. */
const ORCHESTRATOR_TEMPLATES = { 'pr-review-cycle': 'review' };

const files = new Map(); // "h1/explore" → { md, rel, team }
for (const [id, t] of Object.entries(TEAMS)) for (const f of mdFiles(t.agents)) {
  const md = read(`${t.agents}/${f}`).trim();
  files.set(`${id}/${f.replace(/\.md$/, '')}`, { md, rel: `${t.agents}/${f}`, team: id, empty: !md });
}

/** Read-only unless the template says the agent writes code; verify-style agents may also run allow-listed commands. */
function access(md, job) {
  const head = md.split('## Prompt Template')[0].toLowerCase();
  const readOnly = /must not write|does not write|does not make code changes|read-only|reads code but does not/.test(head) || job === 'notify';
  const runs = job === 'verify' || /runs, observes|run tests/.test(head);
  return { readOnly, tools: readOnly ? (runs ? ['fs:read', 'shell:allowlisted'] : ['fs:read']) : ['fs:read', 'fs:write', 'shell:allowlisted'] };
}
/** Capabilities a template expects that KOY's task runner doesn't provide (warned about, never granted). */
function requires(md) {
  const t = md.toLowerCase(); const r = [];
  if (/\bgh (pr|api|issue)\b|gh pr create/.test(t)) r.push('GitHub CLI (gh)');
  if (/git push|and push/.test(t)) r.push('git push');
  if (/\blinear (get|list|add|update|fetch)/.test(t)) r.push('Linear CLI');
  if (/slack|teams|telegram|webhook/.test(t)) r.push('chat webhooks (Slack / Teams / Telegram)');
  if (/\bcurl\b|api key|llm-config\.json/.test(t)) r.push('network / provider credentials');
  return r;
}
const parseTemplate = (md) => ({
  description: md.split('\n').slice(1).join('\n').split(/\n---|\n## /)[0].replace(/\s+/g, ' ').trim(),
  template: /## Prompt Template[\s\S]*?```[a-z]*\n([\s\S]*?)```/.exec(md)?.[1].trim() ?? '',
  rules: bullets(sectionOf(md, 'Rules')), whenToUse: bullets(sectionOf(md, 'When to use')),
});

const used = new Set(); const agents = []; const notes = [];
for (const job of JOBS) {
  const found = job.from.filter((k) => files.has(k) && !files.get(k).empty);
  job.from.forEach((k) => used.add(k));
  if (!found.length) { notes.push(`job "${job.key}": no template found (${job.from.join(', ')})`); continue; }
  const main = files.get(found[0]);
  const others = found.slice(1).map((k) => files.get(k));
  const a = access(main.md, job.key);
  agents.push({
    key: job.key, name: job.name, icon: job.icon, team: main.team, ...parseTemplate(main.md), readOnly: a.readOnly, tools: a.tools,
    profile: job.profile, requires: requires(main.md), source: main.rel, core: !!job.core, legacy: job.legacy,
    variants: others.filter((v) => hash(v.md) !== hash(main.md)).map((v) => ({ team: v.team, source: v.rel, ...parseTemplate(v.md) })),
    duplicates: others.filter((v) => hash(v.md) === hash(main.md)).map((v) => v.rel),
  });
}
for (const [k, f] of files) {
  if (used.has(k)) continue;
  const slug = k.split('/')[1];
  if (f.empty) { notes.push(`skipped ${f.rel} (empty)`); continue; }
  if (ORCHESTRATOR_TEMPLATES[slug]) { notes.push(`${f.rel} is an orchestrator → runs as the "${ORCHESTRATOR_TEMPLATES[slug]}" loop`); continue; }
  // A template the job map doesn't know yet still becomes an agent of its own.
  const a = access(f.md, slug);
  notes.push(`new template ${f.rel} → agent "${slug}" (add it to JOBS in scripts/sync-harness.mjs to merge it)`);
  agents.push({ key: slug, name: slug.replace(/(^|-)(\w)/g, (_, s, c) => `${s ? ' ' : ''}${c.toUpperCase()}`), icon: '◈', team: f.team, ...parseTemplate(f.md),
    readOnly: a.readOnly, tools: a.tools, profile: 'auto', requires: requires(f.md), source: f.rel, core: false, legacy: [], variants: [], duplicates: [] });
}

// ── 3. Loops = the AFLIZ orchestrators, started by the afliz CLI's commands ────────────────────────────────────────
const LOOP_FILES = { pm: 'AFLIZ-pm-orchestrator', build: 'AFLIZ-code-builder', review: 'AFLIZ-review-orchestrator', aiops: 'AFLIZ-aiops-agent-loop', configure: 'AFLIZ-configuration-agent' };
const cmdDir = 'harness-team-2/assistant/commands'; const cliDir = 'harness-team-2/bin/commands';
const loops = [];
for (const [key, file] of Object.entries(LOOP_FILES)) {
  if (!exists(`${cmdDir}/${file}.md`)) { notes.push(`loop "${key}": ${cmdDir}/${file}.md not found`); continue; }
  const md = read(`${cmdDir}/${file}.md`);
  const chain = /(?:Agent loop|Pattern):\s*\*\*(.+?)\*\*/.exec(md)?.[1];
  // CLI options from the afliz command's usage text: "  --ticket <id>   Ticket ID (…)".
  const usage = /cat <<EOF\n([\s\S]*?)\nEOF/.exec(exists(`${cliDir}/${key}.sh`) ? read(`${cliDir}/${key}.sh`) : '')?.[1] ?? '';
  const options = [...usage.matchAll(/^\s+(--[a-z-]+)(?:\s+<([^>]+)>)?\s{2,}(.+)$/gm)].filter((m) => m[1] !== '--help')
    .map((m) => ({ flag: m[1], value: m[2] ?? null, description: m[3].trim() }));
  loops.push({
    key, name: file.replace(/^AFLIZ-/, ''), command: `afliz ${key}`,
    description: md.split('\n').slice(1).join('\n').split(/\n\n/).find((p) => p.trim() && !/^(Agent loop|Pattern|Outcome|Mode)/.test(p.trim()))?.trim().replace(/\s+/g, ' ') ?? '',
    outcome: /^Outcome:\s*(.+)$/m.exec(md)?.[1].trim() ?? null,
    chain: chain ? chain.split('→').map((s) => s.trim()) : [],
    whenToRun: bullets(sectionOf(md, 'When to run')), options, source: `${cmdDir}/${file}.md`,
  });
}

// ── Skills (merged by name; identical copies dropped) ───────────────────────────────────────────────────────────────
const skills = []; const skillHash = new Map();
for (const [team, dir] of [['h2', 'harness-team-2/assistant/skills'], ['core', '.claude/skills']]) for (const f of mdFiles(dir)) {
  const md = read(`${dir}/${f}`).trim(); const key = f.replace(/\.md$/, '');
  const prev = skills.find((s) => s.key === key);
  if (prev) { if (skillHash.get(key) !== hash(md)) prev.variants.push({ source: `${dir}/${f}`, body: md }); else prev.duplicates.push(`${dir}/${f}`); continue; }
  skillHash.set(key, hash(md));
  skills.push({ key, team, name: /^#\s+(?:Skill:\s*)?(.+)$/m.exec(md)?.[1].trim() ?? key, body: md, source: `${dir}/${f}`, variants: [], duplicates: [] });
}

const library = {
  version: commit ?? hash(JSON.stringify({ agents, loops, skills })).slice(0, 12), commit, branch, repo: isGit ? REPO.replace(/\.git$/, '') : null,
  syncedAt: new Date().toISOString(), license: 'Business Source License 1.1 — Anh Luu Services Co. Ltd.',
  rules: exists('harness-team-2/assistant/rules/rules.md') ? read('harness-team-2/assistant/rules/rules.md').trim() : null,
  teams: Object.entries(TEAMS).map(([id, t]) => ({ id, name: t.name })), agents, loops, skills, notes,
};
fs.mkdirSync(path.dirname(out), { recursive: true });
// AI Harness © 2026 Anh Luu Services Co. Ltd., Business Source License 1.1. Generated — rerun `npm run harness:sync`.
fs.writeFileSync(out, `${JSON.stringify(library, null, 2)}\n`);
console.log(`✔ AI Harness ${library.version}${branch ? ` (${branch})` : ''}: ${agents.length} agents, ${loops.length} loops, ${skills.length} skills`);
console.log(`  agents: ${agents.map((a) => `${a.key}${a.variants.length ? ` (+${a.variants.length} variant)` : ''}`).join(', ')}`);
console.log(`  loops:  ${loops.map((l) => `${l.command} [${l.options.map((o) => o.flag).join(' ')}]`).join(' · ')}`);
for (const n of notes) console.log(`  · ${n}`);
console.log(`→ ${path.relative(root, out)}`);
