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
  return { status: r.status, json: await r.json() as any };
};
const say = async (sid: string, text: string) => (await api('POST', `/chat/sessions/${sid}/messages`, { text })).json.session.messages as any[];
const until = async (fn: () => Promise<boolean>, ms = 20000) => { const e = Date.now() + ms; while (Date.now() < e) { if (await fn()) return; await new Promise((x) => setTimeout(x, 100)); } throw new Error('timeout'); };

beforeAll(async () => {
  repo = tmp('koy-changes-repo-');
  fs.writeFileSync(path.join(repo, 'package.json'), JSON.stringify({ name: 'demo', type: 'module', scripts: { test: 'node -e "console.log(1)"' } }));
  fs.writeFileSync(path.join(repo, 'README.md'), '# demo\n\nA tiny calculator library.\n');
  fs.mkdirSync(path.join(repo, 'src')); fs.writeFileSync(path.join(repo, 'src/math.js'), 'export const add = (a, b) => a + b;\n');
  fs.writeFileSync(path.join(repo, '.gitignore'), '.koy\n');
  execSync('git init -q -b main && git config user.email t@t && git config user.name t && git add -A && git commit -q -m init', { cwd: repo });
  srv = await startServer({ dataDir: tmp('koy-changes-data-'), port: 0, token: 't', stubLlm: true });
  pid = (await api('POST', '/projects/open', { path: repo, isNew: true })).json.project.id;
  await api('POST', '/trust/accept', { mode: 'trust-defaults' });
  await api('POST', `/apps/${SHELL_APP}/connect`, { grantedPerms: ['exec', 'fs'] });
});
afterAll(async () => { await srv.close(); });

describe('file changes in Tasks', () => {
  it('create a file change in a task, edit it, and apply it — the requirements doc follows in the same commit', async () => {
    const t = (await api('POST', '/tasks', { goal: 'Add a subtract function', role: 'implement', draft: true, scopePaths: ['src/**'] })).json;
    const cs = (await api('POST', `/tasks/${t.id}/changes`, { path: 'src/math.js', content: 'export const add = (a, b) => a + b;\nexport const sub = (a, b) => a - b;\n' })).json;
    expect(cs.files.map((f: any) => f.path)).toEqual(['src/math.js']); expect(cs.files[0].patch).toContain('+export const sub');
    // A second file joins the same open change set; editing a staged file replaces its content.
    await api('POST', `/tasks/${t.id}/changes`, { path: 'src/new.js', content: 'export const x = 1;\n' });
    const edited = (await api('POST', `/changesets/${cs.id}/files/content`, { path: 'src/new.js', content: 'export const x = 2;\n' })).json;
    expect(edited.files.map((f: any) => f.path)).toEqual(['src/math.js', 'src/new.js']);
    expect((await api('GET', `/changesets/${cs.id}/files/content?path=src/new.js`)).json).toMatchObject({ content: 'export const x = 2;\n', original: null });
    // Paths outside the project or secret files are refused.
    expect((await api('POST', `/tasks/${t.id}/changes`, { path: '../evil.js', content: 'x' })).json.error.code).toBe('PATH_OUTSIDE_PROJECT');
    expect((await api('POST', `/tasks/${t.id}/changes`, { path: '.env', content: 'A=1' })).json.error.code).toBe('SECRET_PATH');
    // Its tests haven't run: approving asks for confirmation (the UI's "Approve anyway").
    expect((await api('POST', `/changesets/${cs.id}/approve`, { stepUp: false })).json.error.code).toBe('TESTS_NOT_PASSING');
    const ok = (await api('POST', `/changesets/${cs.id}/approve`, { stepUp: true })).json;
    expect(ok.commit).toBeTruthy();
    expect(fs.readFileSync(path.join(repo, 'src/new.js'), 'utf8').replace(/\r\n/g, '\n')).toBe('export const x = 2;\n'); // CRLF where Git converts line endings
    const committed = execSync('git show --name-only --format= HEAD', { cwd: repo, encoding: 'utf8' }).trim().split('\n');
    expect(committed.sort()).toEqual(['docs/PRD.md', 'docs/TRD.md', 'src/math.js', 'src/new.js']);
    expect(fs.readFileSync(path.join(repo, 'docs/PRD.md'), 'utf8')).toMatch(/## Overview and goals\n\nA tiny calculator library\./); // a new PRD starts from the README
    const doc = fs.readFileSync(path.join(repo, 'docs/TRD.md'), 'utf8');
    expect(doc).toMatch(new RegExp(`· ${t.id} \\(Implement\\): Add a subtract function — \`src/math.js\`, \`src/new.js\``));
    expect(doc).toMatch(/<!-- koy:auto tech-stack -->\n- Node\.js project "demo"[\s\S]*ESM[\s\S]*<!-- \/koy:auto -->/);
  });
});

describe('file changes in chat and agent runs in Tasks', () => {
  it('/task change: Implement edits only that file and the change comes back to apply', async () => {
    const s = (await api('POST', '/chat/sessions', {})).json.id;
    const msgs = await say(s, '/task change src/math.js add a multiply function');
    expect(msgs.at(-1).text).toMatch(/Role:\*\* implement/);
    expect(msgs.at(-1).text).toContain('The change to `src/math.js` appears here');
    const t = (await api('GET', '/tasks')).json.at(-1);
    expect(t.scope.paths).toEqual(['src/math.js']);
    await until(async () => (await api('GET', `/tasks/${t.id}`)).json.status === 'awaiting-approval');
    expect((await api('GET', `/changesets?taskId=${t.id}`)).json[0].files.map((f: any) => f.path)).toEqual(['src/math.js']);
  });

  it('an Orchestrator reply that plans is recorded in Tasks, and its plan goes to every step', async () => {
    const s = (await api('POST', '/chat/sessions', {})).json.id;
    const msgs = await say(s, 'add a divide(a, b) function to src/math.js');
    const reply = msgs.at(-1);
    expect(reply.actions[0].label).toMatch(/Run plan \(3 steps: Explore → Implement → Quality\)/);
    const run = (await api('GET', '/tasks')).json.filter((t: any) => t.role === 'orchestrator').at(-1);
    expect(run).toMatchObject({ status: 'done', goal: 'add a divide(a, b) function to src/math.js' });
    expect(run.result.findings).toHaveLength(3);
    expect((await api('GET', `/tasks/${run.id}/events`)).json.map((e: any) => e.kind)).toEqual(expect.arrayContaining(['plan', 'task.done']));
    // A plain answer that didn't read or plan anything isn't a task.
    const before = (await api('GET', '/tasks')).json.length;
    await say(s, 'thanks');
    expect((await api('GET', '/tasks')).json.length).toBe(before);
    // Run plan: each step gets the Orchestrator's plan.
    await say(s, reply.actions[0].command);
    const steps = (await api('GET', '/tasks')).json.slice(-3);
    expect(steps.map((t: any) => t.role)).toEqual(['explore', 'implement', 'quality']);
    for (const t of steps) expect(t.context).toContain("THE ORCHESTRATOR'S PLAN");
    expect(steps[0].scope.paths).toEqual(['docs/PRD.md', 'docs/TRD.md', 'docs/REQUIREMENTS.md']); // Explore writes only the PRD and TRD
    for (const t of steps) await api('POST', `/tasks/${t.id}/cancel`);
  });
});
