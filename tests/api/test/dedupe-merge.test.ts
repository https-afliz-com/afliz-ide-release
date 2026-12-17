import { describe, it, expect, beforeAll, afterAll } from 'vitest';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { execSync } from 'node:child_process';
import { startServer, type RunningServer } from '../gateway';

/**
 * Agents in several folders at once (DeepSeek, multi-folder test): the same goal queued again for the same agent, and
 * change sets made against an older base that no longer apply once a parallel task's change landed.
 */
const tmp = (p: string) => fs.mkdtempSync(path.join(os.tmpdir(), p));
let srv: RunningServer; let pid = ''; let repo = '';
const api = async (m: string, u: string, b?: unknown) => {
  const r = await fetch(`${srv.url}/api/v1${u}`, { method: m, headers: { authorization: 'Bearer t', 'content-type': 'application/json', 'x-koy-project-id': pid }, body: b ? JSON.stringify(b) : undefined });
  return { status: r.status, json: await r.json() as any };
};
const until = async (fn: () => Promise<boolean>, ms = 20000) => { const e = Date.now() + ms; while (Date.now() < e) { if (await fn()) return; await new Promise((x) => setTimeout(x, 100)); } throw new Error('timeout'); };
const FIVE = 'line one\nline two\nline three\nline four\nline five\n';
/** A draft task (never deduplicated, never run) with one staged file change. */
const staged = async (goal: string, rel: string, content: string) => {
  const t = (await api('POST', '/tasks', { goal, role: 'implement', draft: true, scopePaths: ['src/**'] })).json;
  const cs = (await api('POST', `/tasks/${t.id}/changes`, { path: rel, content })).json;
  return { task: t, cs };
};
/** A project file as Git has it (CRLF on disk where Git converts line endings — Git for Windows' default). */
const read = (rel: string) => fs.readFileSync(path.join(repo, rel), 'utf8').replace(/\r\n/g, '\n');

beforeAll(async () => {
  repo = tmp('koy-dedupe-repo-');
  fs.writeFileSync(path.join(repo, 'README.md'), '# demo\n\nNotes app.\n');
  fs.mkdirSync(path.join(repo, 'src')); fs.writeFileSync(path.join(repo, 'src/five.js'), FIVE);
  fs.writeFileSync(path.join(repo, '.gitignore'), '.koy\n');
  execSync('git init -q -b main && git config user.email t@t && git config user.name t && git add -A && git commit -q -m init', { cwd: repo });
  srv = await startServer({ dataDir: tmp('koy-dedupe-data-'), port: 0, token: 't', stubLlm: true });
  pid = (await api('POST', '/projects/open', { path: repo, isNew: true })).json.project.id;
  await api('POST', '/trust/accept', { mode: 'trust-defaults' });
});
afterAll(async () => { await srv.close(); });

describe('duplicate dispatch', () => {
  it('the same goal for the same agent is merged into the open task, not queued again', async () => {
    const a = await api('POST', '/tasks', { goal: 'Implement src/notes.js with add and list', role: 'implement' });
    expect(a.status).toBe(201);
    const b = (await api('POST', '/tasks', { goal: 'implement  `src/notes.js` with add and list.', role: 'implement' })).json;
    expect(b.id).toBe(a.json.id);
    // Another agent, or another goal, is a new task.
    const q = (await api('POST', '/tasks', { goal: 'Implement src/notes.js with add and list', role: 'quality' })).json;
    expect(q.id).not.toBe(a.json.id);
    const other = (await api('POST', '/tasks', { goal: 'Implement src/todo.js with add and list', role: 'implement' })).json;
    expect(other.id).not.toBe(a.json.id);
    const events = (await api('GET', `/tasks/${a.json.id}/events`)).json;
    expect(events.some((e: any) => e.kind === 'task.duplicateMerged')).toBe(true);
    // Once it's finished, the same goal can be asked for again.
    await until(async () => (await api('GET', `/tasks/${a.json.id}`)).json.status === 'awaiting-approval');
    await api('POST', `/tasks/${a.json.id}/decline`, { reason: 'not now' });
    expect((await api('POST', '/tasks', { goal: 'Implement src/notes.js with add and list', role: 'implement' })).json.id).not.toBe(a.json.id);
  });

  it('/task plan with the same step twice queues it once', async () => {
    const s = (await api('POST', '/chat/sessions', {})).json.id;
    const n = (await api('GET', '/tasks')).json.length;
    const msgs = (await api('POST', `/chat/sessions/${s}/messages`, { text: '/task plan implement: write src/plan.js exporting plan() || implement: Write src/plan.js exporting plan()' })).json.session.messages as any[];
    expect((await api('GET', '/tasks')).json.length).toBe(n + 1);
    expect(msgs.at(-1).text).toMatch(/not queued again/);
  });

  it("a queued task whose work another task just committed is superseded, and plan steps after it go on", async () => {
    const gate = (await api('POST', '/tasks', { goal: 'Gate draft', role: 'implement', draft: true })).json;
    const q = (await api('POST', '/tasks', { goal: 'Write tests in src/conv.test.js for convert', role: 'implement', dependsOn: [gate.id] })).json;
    expect(q.status).toBe('queued');
    const p = await staged('Write the tests in src/conv.test.js for convert()', 'src/conv.test.js', 'test("convert", () => {});\n');
    expect((await api('POST', `/changesets/${p.cs.id}/approve`, { stepUp: true })).status).toBe(200);
    const after = (await api('GET', `/tasks/${q.id}`)).json;
    expect(after.status).toBe('done'); expect(after.nextAction).toMatch(/^Superseded — .*src\/conv\.test\.js/);
    expect(after.worktree).toBeNull();
  });

  it('a task waiting for approval whose change is already in the project is superseded', async () => {
    const x = (await api('POST', '/tasks', { goal: 'Add a greeting module', role: 'implement' })).json;
    await until(async () => (await api('GET', `/tasks/${x.id}`)).json.status === 'awaiting-approval');
    const xcs = (await api('GET', `/changesets?taskId=${x.id}`)).json[0];
    const file = xcs.files[0].path;
    const { content } = (await api('GET', `/changesets/${xcs.id}/files/content?path=${encodeURIComponent(file)}`)).json;
    const y = await staged('Land the same greeting', file, content);
    expect((await api('POST', `/changesets/${y.cs.id}/approve`, { stepUp: true })).json.commit).toBeTruthy();
    const after = (await api('GET', `/tasks/${x.id}`)).json;
    expect(after.status).toBe('done'); expect(after.nextAction).toMatch(/Superseded — its change is already in the project/);
    expect((await api('GET', `/changesets/${xcs.id}`)).json.status).toBe('rejected');
  });
});

describe('stale change sets', () => {
  it('a change made against an older base merges three ways when the edits touch different lines', async () => {
    const a = await staged('Edit line one', 'src/five.js', FIVE.replace('line one', 'LINE ONE'));
    const b = await staged('Edit line five', 'src/five.js', FIVE.replace('line five', 'LINE FIVE'));
    expect((await api('POST', `/changesets/${a.cs.id}/approve`, { stepUp: true })).status).toBe(200);
    const r = await api('POST', `/changesets/${b.cs.id}/approve`, { stepUp: true });
    expect(r.status).toBe(200); expect(r.json.commit).toBeTruthy();
    expect(read('src/five.js')).toBe('LINE ONE\nline two\nline three\nline four\nLINE FIVE\n');
    expect(execSync('git status --porcelain src', { cwd: repo, encoding: 'utf8' }).trim()).toBe('');
  });

  it('the same new file already committed by a parallel task counts as landed (no "already exists in working directory")', async () => {
    const a = await staged('Create notes', 'src/notes.js', 'export const notes = [];\n');
    const b = await staged('Create notes too', 'src/notes.js', 'export const notes = [];\n');
    expect((await api('POST', `/changesets/${a.cs.id}/approve`, { stepUp: true })).json.commit).toBeTruthy();
    const head = execSync('git rev-parse HEAD', { cwd: repo, encoding: 'utf8' }).trim();
    const r = await api('POST', `/changesets/${b.cs.id}/approve`, { stepUp: true });
    expect(r.status).toBe(200); expect(r.json.commit).toBeNull(); expect(r.json.changeset.status).toBe('approved');
    expect(execSync('git rev-parse HEAD', { cwd: repo, encoding: 'utf8' }).trim()).toBe(head);
  });

  it('a real conflict is refused with both sides shown, and nothing is written', async () => {
    const a = await staged('Create store A', 'src/store.js', 'export const store = new Map();\n');
    const b = await staged('Create store B', 'src/store.js', 'export const store = {};\n');
    const c = await staged('Edit line two', 'src/five.js', read('src/five.js').replace('line two', 'LINE TWO'));
    // b also touches five.js cleanly: a conflict in one file leaves the other unwritten too.
    await api('POST', `/tasks/${b.task.id}/changes`, { path: 'src/five.js', content: read('src/five.js').replace('line four', 'LINE FOUR') });
    expect((await api('POST', `/changesets/${a.cs.id}/approve`, { stepUp: true })).status).toBe(200);
    expect((await api('POST', `/changesets/${c.cs.id}/approve`, { stepUp: true })).status).toBe(200);
    const before = read('src/five.js');
    const r = await api('POST', `/changesets/${b.cs.id}/approve`, { stepUp: true });
    expect(r.status).toBe(409); expect(r.json.error.code).toBe('MERGE_CONFLICT');
    expect(r.json.error.message).toMatch(/src\/store\.js: another task created it since this task started/);
    expect(r.json.error.message).toContain('<<<<<<< current\nexport const store = new Map();\n=======\nexport const store = {};\n>>>>>>> ' + b.task.id);
    expect(r.json.error.message).not.toMatch(/five\.js:/);
    expect(read('src/store.js')).toBe('export const store = new Map();\n'); expect(read('src/five.js')).toBe(before);
    expect((await api('GET', `/changesets/${b.cs.id}`)).json.status).not.toBe('committed');
  });
});
