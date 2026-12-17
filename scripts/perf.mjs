#!/usr/bin/env node
// Performance test for the KOY gateway (`npm run perf`): a sandbox gateway (stub model, throwaway data and project),
// timed the way the app uses it. Prints a table and exits 1 if anything is over its budget.
//   node scripts/perf.mjs [--tasks 500] [--json out.json]
import { spawn } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import { performance } from 'node:perf_hooks';
import { fileURLToPath, pathToFileURL } from 'node:url';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const arg = (k, d) => { const i = process.argv.indexOf(`--${k}`); return i > 0 ? process.argv[i + 1] : d; };
const N = Number(arg('tasks', 500));
const { createWorkspace } = await import(pathToFileURL(path.join(ROOT, 'scripts/fixture.mjs')).href);
const box = fs.mkdtempSync(path.join(os.tmpdir(), 'koy-perf-'));
const ws = createWorkspace(path.join(box, 'workspace'));
const PORT = 4419 + Math.floor(Math.random() * 400); const TOKEN = 'perf-token-0123456789';
const BASE = `http://127.0.0.1:${PORT}/api/v1`; let pid = '';

const t0 = performance.now();
const GATEWAY = process.env.KOY_GATEWAY_BIN ?? path.join(ROOT, 'target', 'release', process.platform === 'win32' ? 'koy-gateway.exe' : 'koy-gateway');
if (!fs.existsSync(GATEWAY)) { console.error(`${GATEWAY} is missing — run \`cargo build --release -p koy-gateway\` first`); process.exit(1); }
const gw = spawn(GATEWAY, [], { cwd: ROOT, env: { ...process.env, KOY_ENV: 'sandbox', KOY_DATA_DIR: path.join(box, 'data'), KOY_PORT: String(PORT), KOY_TOKEN: TOKEN }, stdio: ['ignore', 'pipe', 'pipe'] });
let log = ''; gw.stdout.on('data', (d) => (log += d)); gw.stderr.on('data', (d) => (log += d));
const api = async (method, url, body) => {
  const r = await fetch(BASE + url, { method, headers: { authorization: `Bearer ${TOKEN}`, 'content-type': 'application/json', ...(pid ? { 'x-koy-project-id': pid } : {}) }, body: body ? JSON.stringify(body) : undefined });
  const text = await r.text(); return { status: r.status, bytes: text.length, json: text ? JSON.parse(text) : null };
};
for (let i = 0; i < 240; i++) { try { if ((await fetch(`${BASE}/health`)).ok) break; } catch {} await new Promise((r) => setTimeout(r, 250)); }
const startup = performance.now() - t0;

/** Time `fn` `runs` times; report median and p95 in ms. */
async function time(runs, fn) {
  const ms = [];
  for (let i = 0; i < runs; i++) { const s = performance.now(); await fn(i); ms.push(performance.now() - s); }
  ms.sort((a, b) => a - b);
  return { median: ms[Math.floor(ms.length / 2)], p95: ms[Math.min(ms.length - 1, Math.floor(ms.length * 0.95))], runs };
}
const results = [];
const record = (name, r, budget, extra = '') => { results.push({ name, ...r, budget, ok: r.p95 <= budget, extra }); };

record('gateway start (to /health)', { median: startup, p95: startup, runs: 1 }, 15_000);
// /health does almost nothing, so its time is mostly this client's: a bare local server timed the same way takes about 16 ms
// on Windows, which alone would miss a 15 ms budget. The budget is for what the gateway adds on top.
const bare = http.createServer((_, res) => res.end('{}'));
await new Promise((ok) => bare.listen(0, '127.0.0.1', ok));
const client = await time(200, async () => (await fetch(`http://127.0.0.1:${bare.address().port}/`)).text());
bare.close();
record('GET /health', await time(200, () => api('GET', '/health')), Math.ceil(15 + client.p95), `${client.p95.toFixed(1)} ms of it the client`);
let s = performance.now();
pid = (await api('POST', '/projects/open', { path: ws, isNew: true })).json.project.id;
record('open project', { median: performance.now() - s, p95: performance.now() - s, runs: 1 }, 2_000);
await api('POST', '/trust/accept', { mode: 'trust-defaults' });

const roles = ['implement', 'verify', 'review', 'explore', 'plan', 'troubleshoot', 'perf'];
record(`create ${N} tasks (draft)`, await time(N, (i) => api('POST', '/tasks', { goal: `Perf task ${i} for the parser and evaluator`, role: roles[i % roles.length], draft: true })), 60);
let size = 0;
record(`GET /tasks (${N} tasks)`, await time(30, async () => { size = (await api('GET', '/tasks')).bytes; }), 150, `${Math.round(size / 1024)} KB`);
let compact = 0;
record(`GET /tasks?view=compact (${N}, Tasks panel)`, await time(30, async () => { compact = (await api('GET', '/tasks?view=compact')).bytes; }), 60, `${Math.round(compact / 1024)} KB`);
record('GET /tasks?status=drafted&agent=verify&q=parser', await time(30, () => api('GET', '/tasks?status=drafted&agent=verify&q=parser')), 80);
record('GET /tasks/summary', await time(30, () => api('GET', '/tasks/summary')), 50);
record('GET /agents (roster + routing)', await time(30, () => api('GET', '/agents')), 120);
record('GET /models', await time(30, () => api('GET', '/models')), 60);
const sid = (await api('GET', '/chat/sessions')).json[0].id;
record('chat: /git status', await time(10, () => api('POST', `/chat/sessions/${sid}/messages`, { text: '/git status' })), 400);
record('chat: free text (stub model)', await time(10, () => api('POST', `/chat/sessions/${sid}/messages`, { text: 'What does this project do?' })), 400);
s = performance.now(); await Promise.all(Array.from({ length: 20 }, () => api('GET', '/tasks'))); const par = performance.now() - s;
record('20 × GET /tasks in parallel', { median: par, p95: par, runs: 1 }, 1_500);

// The project's state file on disk (written after every change, debounced).
await new Promise((r) => setTimeout(r, 300));
const stateDir = path.join(box, 'data', 'projects'); const stateFile = fs.readdirSync(stateDir).map((d) => path.join(stateDir, d, 'state.json')).find((f) => fs.existsSync(f));
const stateKB = Math.round(fs.statSync(stateFile).size / 1024);
s = performance.now(); for (let i = 0; i < 20; i++) JSON.parse(fs.readFileSync(stateFile, 'utf8')); const parse = (performance.now() - s) / 20;
record(`state file parse (${stateKB} KB)`, { median: parse, p95: parse, runs: 20 }, 50);

// wait for it to go: it may still be writing to the folder removed below
const gone = new Promise((r) => gw.once('exit', r));
gw.kill();
await gone;
const pad = (x, n) => String(x).padEnd(n); const f = (x) => `${x.toFixed(1)} ms`;
console.log(`\nKOY gateway performance — ${N} tasks, ${os.cpus()[0]?.model ?? 'cpu'}, Node ${process.version}\n`);
console.log(`${pad('measure', 50)}${pad('median', 12)}${pad('p95', 12)}${pad('budget', 12)}result`);
for (const r of results) console.log(`${pad(r.name, 50)}${pad(f(r.median), 12)}${pad(f(r.p95), 12)}${pad(`${r.budget} ms`, 12)}${r.ok ? 'ok' : 'SLOW'}${r.extra ? `  (${r.extra})` : ''}`);
const slow = results.filter((r) => !r.ok);
console.log(`\n${slow.length ? `VERDICT: SLOW — ${slow.map((r) => r.name).join(', ')}` : 'VERDICT: OK'}`);
const out = arg('json'); if (out) fs.writeFileSync(out, JSON.stringify({ tasks: N, results, stateKB }, null, 2));
fs.rmSync(box, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 });
process.exit(slow.length ? 1 : 0);
