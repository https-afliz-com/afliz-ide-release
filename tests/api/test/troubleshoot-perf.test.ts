import { describe, it, expect, beforeAll, afterAll } from 'vitest';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { execSync } from 'node:child_process';
import { startServer, type RunningServer } from '../gateway';
import { SHELL_APP } from './helpers';

const tmp = (p: string) => fs.mkdtempSync(path.join(os.tmpdir(), p));
let srv: RunningServer; let pid = ''; let repo = '';
const api = async (m: string, u: string, b?: unknown) => {
  const r = await fetch(`${srv.url}/api/v1${u}`, { method: m, headers: { authorization: 'Bearer t', 'content-type': 'application/json', 'x-koy-project-id': pid }, body: b ? JSON.stringify(b) : undefined });
  return r.json() as Promise<any>;
};
const say = async (sid: string, text: string) => (await api('POST', `/chat/sessions/${sid}/messages`, { text })).session.messages as any[];
const waitRun = async (id: string, ms = 20000) => { const e = Date.now() + ms; for (;;) { const r = await api('GET', `/loops/${id}`); if (!['running'].includes(r.status) || Date.now() > e) return r; await new Promise((x) => setTimeout(x, 100)); } };

beforeAll(async () => {
  repo = tmp('koy-ts-repo-');
  fs.writeFileSync(path.join(repo, 'package.json'), JSON.stringify({ name: 'ts', type: 'module', scripts: { test: 'node --test', lint: 'node -e "process.exit(0)"' } }));
  fs.mkdirSync(path.join(repo, 'src')); fs.mkdirSync(path.join(repo, 'test'));
  fs.writeFileSync(path.join(repo, 'src/math.js'), 'export const add = (a, b) => a + b;\n');
  fs.writeFileSync(path.join(repo, 'test/math.test.js'), "import test from 'node:test'; import assert from 'node:assert/strict'; import { add } from '../src/math.js';\ntest('add', () => assert.equal(add(2, 3), 5));\n");
  execSync('git init -q -b main && git config user.email t@t && git config user.name t && git add -A && git commit -q -m init', { cwd: repo });
  srv = await startServer({ dataDir: tmp('koy-ts-data-'), port: 0, token: 't', stubLlm: true });
  pid = (await api('POST', '/projects/open', { path: repo, isNew: true })).project.id;
  await api('POST', '/trust/accept', { mode: 'trust-defaults' });
  await api('POST', `/apps/${SHELL_APP}/connect`, { grantedPerms: ['exec', 'fs'] });
});
afterAll(async () => { await srv.close(); });

describe('Troubleshooter and Quality are in every roster', () => {
  it('with their skills and descriptions written for KOY', async () => {
    const roster = await api('GET', '/agents');
    expect(roster.find((a: any) => a.key === 'troubleshoot')).toMatchObject({ name: 'Troubleshooter', readOnly: false });
    expect(roster.find((a: any) => a.key === 'quality')).toMatchObject({ name: 'Quality', readOnly: false });
    expect(roster.find((a: any) => a.key === 'quality').role).toMatch(/performance/);
    expect(roster.some((a: any) => a.key === 'perf')).toBe(false); // the Performance tester is part of Quality
  });
});

describe('/troubleshoot without an issue scans the project', () => {
  it('a healthy project: checks run, no problems, done — no GitHub needed', async () => {
    const s = (await api('GET', '/chat/sessions'))[0].id;
    const msgs = await say(s, '/troubleshoot');
    expect(msgs.at(-1).text).toMatch(/scanning this project/);
    const run = await waitRun((await api('GET', '/loops'))[0].id);
    expect(run.status).toBe('done');
    expect(run.message).toMatch(/No problems found — npm run lint ✓, npm test ✓/);
    expect(run.steps[0].summary).toMatch(/PROJECT SCAN — no problems found/);
  });

  it('a failing test and a link out of the project: found, and the Troubleshooter diagnoses with the scan as context', async () => {
    fs.writeFileSync(path.join(repo, 'test/math.test.js'), "import test from 'node:test'; import assert from 'node:assert/strict'; import { add } from '../src/math.js';\ntest('add', () => assert.equal(add(2, 3), 6));\n");
    const outside = tmp('koy-ts-outside-'); fs.symlinkSync(outside, path.join(repo, 'secrets'), 'junction'); // a junction on Windows (no admin rights needed)
    const run0 = await api('POST', '/loops', { loop: 'troubleshoot', goal: '', options: {} });
    // The scan finds both problems and hands over to the agents.
    let run = await api('GET', `/loops/${run0.id}`);
    for (let i = 0; i < 250 && !run.steps.find((x: any) => x.id === 'repair')?.taskId && run.status === 'running'; i++) { await new Promise((x) => setTimeout(x, 100)); run = await api('GET', `/loops/${run0.id}`); }
    expect(run.steps[0].summary).toMatch(/`npm test` fails \(exit 1\)/);
    expect(run.steps[0].summary).toMatch(/Links that lead out of the project[^\n]*secrets →/);
    expect(run.goal).toMatch(/^Fix: `npm test` fails/);
    // The scan itself is recorded in Tasks, like every agent run.
    const scan = await api('GET', `/tasks/${run.steps[0].taskId}`);
    expect(scan).toMatchObject({ role: 'troubleshoot', status: 'done' }); expect(scan.result.summary).toMatch(/PROJECT SCAN/);
    const diag = await api('GET', `/tasks/${run.steps.find((x: any) => x.id === 'repair').taskId}`);
    expect(diag.role).toBe('troubleshoot');
    expect(diag.context).toContain('PROJECT SCAN — 2 problems');
    await api('POST', `/loops/${run0.id}/cancel`);
    fs.unlinkSync(path.join(repo, 'secrets'));
  }, 40_000);

  it('an issue number still needs GitHub', async () => {
    const s = (await api('GET', '/chat/sessions'))[0].id;
    expect((await say(s, '/troubleshoot 7')).at(-1).text).toMatch(/sign in to GitHub first/);
  });
});

describe('/perf gives the work to Quality', () => {
  it('creates a Quality task that may run the project checks, and commands report how long they took', async () => {
    const s = (await api('GET', '/chat/sessions'))[0].id;
    const reply = (await say(s, '/perf')).at(-1).text;
    expect(reply).toMatch(/Role:\*\* quality/);
    const t = (await api('GET', '/tasks')).at(-1);
    expect(t).toMatchObject({ role: 'quality', access: { projectCommands: true } });
    for (let i = 0; i < 150 && !['done', 'failed', 'awaiting-approval'].includes((await api('GET', `/tasks/${t.id}`)).status); i++) await new Promise((x) => setTimeout(x, 100));
    const ev = await api('GET', `/tasks/${t.id}/events`);
    expect(ev.map((e: any) => `${e.kind}: ${e.text}`).join('\n')).toMatch(/Ran `npm test`/);
  }, 30_000);
});
