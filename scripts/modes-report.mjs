#!/usr/bin/env node
/**
 * Compares the runs e2e/modes.spec.ts saved in .smoke/modes/*.json: one table for the coding task with each model and
 * mode, one for gateway response times, one for memory. Markdown on stdout (`> report.md`).
 */
import fs from 'node:fs';
import path from 'node:path';

const dir = path.resolve(import.meta.dirname, '..', '.smoke', 'modes');
const runs = fs.existsSync(dir) ? fs.readdirSync(dir).filter((f) => f.endsWith('.json')).map((f) => JSON.parse(fs.readFileSync(path.join(dir, f), 'utf8'))) : [];
if (!runs.length) { console.error(`No results in ${dir} — run e2e/modes.spec.ts first`); process.exit(1); }
const ORDER = ['anonymous', 'local-1.5b', 'local-7b', 'deepseek', 'login', 'paid-3-folders'];
runs.sort((a, b) => ORDER.indexOf(a.name) - ORDER.indexOf(b.name));

const n = (v, d = 1) => (v == null ? '—' : typeof v === 'number' ? v.toFixed(d) : String(v));
const table = (head, rows) => [`| ${head.join(' | ')} |`, `|${head.map(() => '---').join('|')}|`, ...rows.map((r) => `| ${r.join(' | ')} |`)].join('\n');
const out = [];

out.push('## The coding task (add multiply + its test), start to commit\n');
const task = [];
for (const r of runs) for (const t of r.runs ?? (r.run ? [r.run] : [])) {
  task.push([t.label, t.modelId, t.ok ? '✅' : `❌ ${t.status}`, n(t.queuedSec), n(t.workSec), n(t.totalSec), t.attempts, n(t.tokens, 0), t.costUsd ? `$${t.costUsd.toFixed(4)}` : '—', t.testsPass ? 'pass' : 'fail', n(t.peakAppMb, 0), n(t.peakModelMb, 0)]);
}
out.push(table(['Run', 'Model', 'Result', 'Queued s', 'Agent s', 'Total s', 'Attempts', 'Tokens', 'Cost', 'node --test', 'App MB', 'Model MB'], task));
const paid = runs.find((r) => r.name === 'paid-3-folders');
if (paid) out.push(`\nThree folders at once (${paid.model}): **${n(paid.wallSec)} s** wall-clock for work that took ${n(paid.sumOfTasksSec)} s added up — ${n(paid.sumOfTasksSec / paid.wallSec, 2)}× parallel.`);

out.push('\n## Gateway response time (median ms)\n');
const keys = [...new Set(runs.flatMap((r) => Object.keys(r.latencyMs ?? r.latencyUnderLoadMs ?? {})))];
out.push(table(['Mode', ...keys], runs.filter((r) => r.latencyMs || r.latencyUnderLoadMs).map((r) => [r.name + (r.latencyUnderLoadMs ? ' (after load)' : ''), ...keys.map((k) => n((r.latencyMs ?? r.latencyUnderLoadMs)[k]))])));

out.push('\n## Account per mode\n');
out.push(table(['Mode', 'Plan', 'Signed in', 'Features'], runs.map((r) => { const a = typeof r.account === 'string' ? { plan: r.account } : r.account ?? {}; return [r.name, a.uiPlan ? `${a.plan} (UI: ${a.uiPlan})` : n(a.plan), n(a.signedIn), (a.features ?? []).join(', ') || '—']; })));
console.log(out.join('\n'));
