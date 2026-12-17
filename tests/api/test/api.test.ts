import { describe, it, expect, beforeAll, afterAll } from 'vitest';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { execSync } from 'node:child_process';
import { startServer, type RunningServer } from '../gateway';
import { SHELL_APP } from './helpers';
// Only the repositories' own Git config counts (macOS ships a system-wide credential helper).
process.env.GIT_CONFIG_NOSYSTEM = '1';

let srv: RunningServer; let projectId = ''; let repo = '';
const H = { authorization: 'Bearer test-token', 'content-type': 'application/json' };
async function api(method: string, url: string, body?: unknown, extra: Record<string, string> = {}) {
  const r = await fetch(`${srv.url}/api/v1${url}`, { method, headers: { ...H, ...(projectId ? { 'x-koy-project-id': projectId } : {}), ...extra }, body: body ? JSON.stringify(body) : undefined });
  const text = await r.text();
  return { status: r.status, json: text ? JSON.parse(text) : null };
}
const waitFor = async (fn: () => Promise<boolean>, ms = 8000) => { const t = Date.now(); while (Date.now() - t < ms) { if (await fn()) return; await new Promise((r) => setTimeout(r, 100)); } throw new Error('timeout'); };

beforeAll(async () => {
  const data = fs.mkdtempSync(path.join(os.tmpdir(), 'koy-data-'));
  repo = fs.mkdtempSync(path.join(os.tmpdir(), 'koy-repo-'));
  execSync('git init -q -b main && git config user.email t@t && git config user.name t', { cwd: repo });
  fs.mkdirSync(path.join(repo, 'src')); fs.writeFileSync(path.join(repo, 'src/a.ts'), 'export const a = 1;\n'); fs.writeFileSync(path.join(repo, '.gitignore'), '.koy\n');
  execSync('git add -A && git commit -q -m init', { cwd: repo });
  srv = await startServer({ dataDir: data, port: 0, token: 'test-token', stubLlm: true });
});
afterAll(async () => { await srv.close(); });

describe('gateway', () => {
  it('rejects calls without the bearer token', async () => {
    const r = await fetch(`${srv.url}/api/v1/settings`);
    expect(r.status).toBe(401);
  });
  it('serves Swagger UI and a valid OpenAPI document', async () => {
    expect((await fetch(`${srv.url}/api/v1/docs/`)).status).toBe(200);
    const spec = await (await fetch(`${srv.url}/api/v1/openapi.json`)).json() as any;
    expect(spec.openapi).toBe('3.0.3');
    expect(Object.keys(spec.paths).length).toBeGreaterThan(40);
    expect(spec.components.schemas.Task).toBeTruthy();
    expect(spec.paths['/tasks'].post.requestBody.content['application/json'].schema.$ref).toBe('#/components/schemas/CreateTaskRequest');
    expect(JSON.stringify(spec)).not.toContain('"$ref":"#/definitions');
    expect(spec.paths['/git/checkout']).toBeTruthy();
    // Every documented operation is served (without the token: 401, never 404).
    const missing: string[] = [];
    for (const [p, ops] of Object.entries<any>(spec.paths)) {
      for (const m of Object.keys(ops).filter((k) => ['get', 'post', 'put', 'patch', 'delete'].includes(k))) {
        if (['/health', '/openapi.json'].includes(p)) continue;
        if (Array.isArray(ops[m].security) && ops[m].security.length === 0) continue; // open on purpose (e.g. an app asking to connect)
        const r = await fetch(`${srv.url}/api/v1${p.replace(/\{[^}]+\}/g, 'x')}`, { method: m.toUpperCase() });
        if (r.status !== 401) missing.push(`${m.toUpperCase()} ${p} → ${r.status}`);
      }
    }
    expect(missing).toEqual([]);
  });

  it('opens a new folder and requires Workspace Trust before agent tasks', async () => {
    const r = await api('POST', '/projects/open', { path: repo, isNew: true });
    expect(r.status).toBe(200); expect(r.json.trustRequired).toBe(true);
    projectId = r.json.project.id;
    const t = await api('POST', '/tasks', { goal: 'Add a greeting', role: 'coder' });
    expect(t.status).toBe(403); expect(t.json.error.code).toBe('TRUST_REQUIRED');
    expect((await api('POST', '/trust/accept', { mode: 'trust-defaults' })).status).toBe(200);
  });

  it('flags secret-like files and demands acknowledgement when risk is high', async () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'koy-risky-'));
    for (const f of ['.env', 'id_rsa', 'prod.pem']) fs.writeFileSync(path.join(dir, f), 'x');
    const o = await api('POST', '/projects/open', { path: dir, isNew: true }, { 'x-koy-project-id': '' });
    const pid = o.json.project.id;
    const r = await api('POST', '/trust/accept', { mode: 'trust-defaults' }, { 'x-koy-project-id': pid });
    expect(r.status).toBe(409); expect(r.json.error.code).toBe('ELEVATED_RISK_ACK_REQUIRED');
    const ok = await api('POST', '/trust/accept', { mode: 'trust-defaults', acknowledgeElevatedRisk: true }, { 'x-koy-project-id': pid });
    expect(ok.status).toBe(200); expect(ok.json.secretFindings.length).toBe(3);
  });

  it('runs a task through worktree → approval → review → commit', async () => {
    const c = await api('POST', '/tasks', { goal: 'Add a greeting module', role: 'coder', profile: 'balanced' });
    expect(c.status).toBe(201);
    const id = c.json.id;
    expect(fs.existsSync(path.join(repo, `.koy/tasks/${id}.md`))).toBe(true);
    await waitFor(async () => (await api('GET', `/tasks/${id}`)).json.status === 'awaiting-approval');
    const t = (await api('GET', `/tasks/${id}`)).json;
    expect(t.worktree.path).toContain('.koy/worktrees'); expect(fs.existsSync(t.worktree.path)).toBe(true);
    expect((await api('GET', '/tasks/summary')).json.needsDecision).toBe(1);

    const d = await api('POST', `/tasks/${id}/decline`, { reason: '  ' });
    expect(d.status).toBe(400);

    const cs = (await api('GET', `/changesets?taskId=${id}`)).json[0];
    const ap = await api('POST', `/changesets/${cs.id}/approve`, {});
    expect(ap.status).toBe(200); expect(ap.json.commit).toBeTruthy();
    expect(fs.readFileSync(path.join(repo, `src/agent-output/${id}.md`), 'utf8')).toContain('Add a greeting module');

    // Approving the change was the review the task waited for: it finishes by itself (no second "Approve").
    await waitFor(async () => (await api('GET', `/tasks/${id}`)).json.status === 'done');
    expect((await api('POST', `/tasks/${id}/approve`)).status).toBe(409);
    expect((await api('GET', `/tasks/${id}/evidence`)).json.completionState).toBe('complete');
    expect((await api('GET', '/tasks/summary')).json.needsDecision).toBe(0);
  });

  it('approve & commit while Source Control keeps polling status (smoke check for the index.lock race; the real e2e is the regression test)', async () => {
    const id = (await api('POST', '/tasks', { goal: 'Race the commit' })).json.id;
    await waitFor(async () => (await api('GET', `/tasks/${id}`)).json.status === 'awaiting-approval');
    const cs = (await api('GET', `/changesets?taskId=${id}`)).json[0];
    // The UI refetches status/branches on every event while the commit runs.
    let done = false;
    const poll = async () => { while (!done) await api('GET', '/git/status'); };
    const pollers = Array.from({ length: 6 }, poll);
    await new Promise((r) => setTimeout(r, 30));
    const ap = await api('POST', `/changesets/${cs.id}/approve`, {});
    done = true; await Promise.all(pollers);
    expect(ap.status).toBe(200); expect(ap.json.commit).toBeTruthy();
  });

  it('declines a task with a reason → cancelled and logged', async () => {
    const id = (await api('POST', '/tasks', { goal: 'Second task here' })).json.id;
    await waitFor(async () => (await api('GET', `/tasks/${id}`)).json.status === 'awaiting-approval');
    const d = await api('POST', `/tasks/${id}/decline`, { reason: 'wrong approach' });
    expect(d.json.status).toBe('cancelled');
    expect((await api('GET', `/tasks/${id}/events`)).json.some((e: any) => e.text.includes('wrong approach'))).toBe(true);
  });

  it('refuses completion without required evidence and respects DAG order', async () => {
    // The parent starts as a draft so the child provably waits for it.
    const a = (await api('POST', '/tasks', { goal: 'Parent task alpha', approvalPolicy: 'final-only', draft: true })).json.id;
    const b = (await api('POST', '/tasks', { goal: 'Child task beta', dependsOn: [a], approvalPolicy: 'final-only' })).json;
    expect(b.status).toBe('queued'); expect(b.nextAction).toContain('Waiting on');
    expect((await api('POST', `/tasks/${a}/launch`)).status).toBe(200);
    await waitFor(async () => (await api('GET', `/tasks/${b.id}`)).json.status === 'done');
    expect((await api('GET', `/tasks/${a}`)).json.status).toBe('done');
  });

  it('branch switching follows Git rules (dirty tree blocks, stash resolves, protected/current cannot be deleted)', async () => {
    execSync('git checkout -q -b feature/x', { cwd: repo });
    fs.writeFileSync(path.join(repo, 'src/a.ts'), 'export const a = 2;\n');
    const blocked = await api('POST', '/git/checkout', { name: 'main' });
    expect(blocked.status).toBe(409); expect(blocked.json.error.code).toBe('DIRTY_TREE');
    const ok = await api('POST', '/git/checkout', { name: 'main', dirtyResolution: 'stash' });
    expect(ok.status).toBe(200); expect(ok.json.stashed).toBe(true);
    expect((await api('DELETE', '/git/branches/main')).status).toBe(403);
    await api('POST', '/git/checkout', { name: 'feature/x' });
    expect((await api('DELETE', '/git/branches/feature%2Fx')).json.error.code).toBe('CURRENT_BRANCH');
    expect((await api('GET', '/git/branches')).json.every((b: any) => !b.remote)).toBe(true);
    expect((await api('POST', '/git/sync')).json.error.code).toBe('NO_REMOTE');
    // A GitHub origin with no GitHub sign-in and no Git credentials on this computer: remote actions say how to set one up.
    execSync('git remote add origin https://github.com/acme/koy.git', { cwd: repo });
    expect((await api('GET', '/git/status')).json.githubRepo).toBe('acme/koy');
    for (const action of ['sync', 'fetch', 'pull']) expect((await api('POST', `/git/${action}`)).json.error.code).toBe('GITHUB_NOT_CONNECTED');
    execSync('git remote remove origin', { cwd: repo });
  });

  it('routing: Auto reports what it resolved to; blocked provider fails closed', async () => {
    const r = (await api('GET', '/routing/profiles/auto/resolve')).json;
    expect(r.requested).toBe('auto'); expect(r.resolved).not.toBe('auto'); expect(r.autoReason).toBeTruthy();
    expect(r.reason).toBeTruthy(); expect(r.candidates.length).toBeGreaterThan(1);
    // The task itself shapes the choice: a typo fix goes to the fast profile, an architecture change weighs quality.
    expect((await api('GET', '/routing/profiles/auto/resolve?goal=fix%20a%20typo%20in%20the%20readme')).json).toMatchObject({ resolved: 'fast', complexity: 'simple' });
    expect((await api('GET', '/routing/profiles/auto/resolve?goal=refactor%20the%20architecture%20of%20the%20auth%20module')).json).toMatchObject({ resolved: 'balanced', complexity: 'complex' });
    // Blocking a provider fails closed: its models are never picked; the next best usable model is, with the reason shown.
    const b = await api('PUT', '/providers/anthropic/data-transfer', { allowed: false });
    expect(b.json.dataTransferAllowed).toBe(false);
    const bal = (await api('GET', '/routing/profiles/balanced/resolve')).json;
    expect(bal.modelId).not.toMatch(/^claude/);
    expect(bal.candidates.find((c: any) => c.modelId === 'claude-sonnet-5-5')).toMatchObject({ eligible: false, note: expect.stringContaining('blocked') });
    // With nothing usable at all, tasks are refused.
    await api('PUT', '/providers/openai/data-transfer', { allowed: false });
    for (const m of ['qwen2.5-coder:7b', 'qwen2.5-coder:1.5b']) await api('PUT', `/models/${m}/active`, { active: false, confirm: true });
    expect((await api('GET', '/routing/profiles/balanced/resolve')).json.warning).toContain('No usable model');
    const t = await api('POST', '/tasks', { goal: 'Should not launch', profile: 'balanced' });
    expect(t.status).toBe(409); expect(t.json.error.code).toBe('MODEL_UNAVAILABLE');
    for (const m of ['qwen2.5-coder:7b', 'qwen2.5-coder:1.5b']) await api('PUT', `/models/${m}/active`, { active: true });
    await api('PUT', '/providers/openai/data-transfer', { allowed: true, confirm: true });
    expect((await api('PUT', '/providers/anthropic/data-transfer', { allowed: true })).json.error.code).toBe('CONFIRMATION_REQUIRED');
    await api('PUT', '/providers/anthropic/data-transfer', { allowed: true, confirm: true });
    expect((await api('PUT', '/providers/ollama/data-transfer', { allowed: true, confirm: true })).status).toBe(400);
  });

  it('deactivation needs confirmation that names affected agents', async () => {
    const w = await api('PUT', '/models/qwen2.5-coder:7b/active', { active: false });
    expect(w.status).toBe(409); expect(w.json.error.details.agents).toContain('Explore');
    expect((await api('GET', '/models/qwen2.5-coder:7b')).json.active).toBe(true);
    expect((await api('PUT', '/models/qwen2.5-coder:7b/active', { active: false, confirm: true })).json.active).toBe(false);
    await api('PUT', '/models/qwen2.5-coder:7b/active', { active: true });
  });

  it('per-model policy CRUD, and "Allowed for" rules are enforced on tasks', async () => {
    // A policy that excludes a model makes the router pick another allowed one for that role…
    const local = ['qwen2.5-coder:7b', 'qwen2.5-coder:1.5b'];
    const best = (await api('GET', '/routing/profiles/private-local/resolve?role=coder')).json.modelId;
    const p = (await api('POST', `/models/${best}/policies`, { text: 'Allowed for: Planner' })).json;
    const next = (await api('GET', '/routing/profiles/private-local/resolve?role=coder')).json;
    expect(next.modelId).not.toBe(best);
    expect(next.candidates.find((c: any) => c.modelId === best)).toMatchObject({ eligible: false, note: "policy doesn't allow Implement" });
    // …and only when policies rule out every model is the task refused.
    const other = local.find((m) => m !== best)!;
    const p2 = (await api('POST', `/models/${other}/policies`, { text: 'Allowed for: Planner' })).json;
    const denied = await api('POST', '/tasks', { goal: 'Coder blocked by policy', role: 'coder', profile: 'private-local' });
    expect(denied.status).toBe(403); expect(denied.json.error.code).toBe('POLICY_DENIED');
    await api('PATCH', `/models/${best}/policies/${p.id}`, { enabled: false });
    expect((await api('POST', '/tasks', { goal: 'Coder now allowed', role: 'coder', profile: 'private-local', draft: true })).status).toBe(201);
    expect((await api('DELETE', `/models/${best}/policies/${p.id}`)).status).toBe(200);
    expect((await api('DELETE', `/models/${other}/policies/${p2.id}`)).status).toBe(200);
  });

  it('agent roster is read-only except routing profile', async () => {
    const list = (await api('GET', '/agents')).json;
    expect(list.map((a: any) => a.key)).toEqual(['orchestrator', 'explore', 'implement', 'troubleshoot', 'quality', 'aiops']);
    // Old keys still resolve (coder → Implement).
    const r = await api('PUT', '/agents/coder/profile', { profile: 'auto' });
    expect(r.json.profile).toBe('auto'); expect(r.json.resolution.resolved).not.toBe('auto'); expect(r.json.name).toBe('Implement');
  });

  it('chat: needs an active model; @commands go through the same actions', async () => {
    const s = (await api('GET', '/chat/sessions')).json[0];
    const send = (text: string) => api('POST', `/chat/sessions/${s.id}/messages`, { text });
    expect((await send('hello there')).json.session.messages.at(-1).text).toContain('stub reply');
    // /task <description> logs the request and creates the task right away, with a spec derived from the description.
    const t = await send('/task fix the login bug in src/a.ts so that wrong passwords show an error');
    const reply = t.json.session.messages.at(-1).text as string;
    expect(reply).toMatch(/Created \*\*t-\d+\*\*/);
    expect(reply).toContain('**Done when:** wrong passwords show an error');
    expect(reply).toContain('**Scope:** `src/a.ts`');
    expect(t.json.effects[0]).toMatchObject({ type: 'suggest-command', command: expect.stringMatching(/^\/task edit t-\d+$/) });
    expect(fs.readdirSync(path.join(repo, '.koy/tasks/requests')).length).toBe(1);
    // /task compose keeps the manual 6-step Composer.
    expect((await send('/task compose tidy the README')).json.effects[0].type).toBe('open-task-composer');
    // Plain language: read-only commands run, anything that changes state is offered as a one-click suggestion.
    expect((await send('what is the git status?')).json.session.messages.at(-1).text).toMatch(/^Ran `\/git status`/);
    const sug = await send('create a task to add a logout button');
    expect(sug.json.effects[0]).toMatchObject({ type: 'suggest-command', command: '/task add a logout button' });
    expect(sug.json.session.messages.at(-1).text).toContain('run it?');
    expect((await send('/task list')).json.session.messages.at(-1).text).not.toContain('Opening Task Composer');
    expect((await send('/run ls')).json.session.messages.at(-1).text).toContain('Connect');
    expect((await send('/git checkout main')).json.effects.length).toBeGreaterThan(0);
    expect((await send('/policy block openai')).json.session.messages.at(-1).text).toContain('Blocked');
    expect((await api('GET', '/chat/history?q=login')).json.length).toBe(1);
  });

  it('slash commands, @file mentions, and a chat-created task reporting back with its diff → /task apply', async () => {
    const s = (await api('POST', '/chat/sessions', {})).json;
    const send = async (text: string) => (await api('POST', `/chat/sessions/${s.id}/messages`, { text })).json;
    expect((await send('/help')).session.messages.at(-1).text).toContain('`/task`');
    // Old habit: "@task …" is now a file mention, so KOY points at the slash form.
    const legacy = await send('@task list');
    expect(legacy.session.messages.at(-1)).toMatchObject({ text: expect.stringContaining('Commands start with'), actions: [{ command: '/task list' }] });
    // "ok" runs what was offered — no clicking, no typing the command again — and the offer can't run twice.
    const ok = await send('ok');
    expect(ok.session.messages.at(-2).text).toBe('ok');
    expect(ok.session.messages.at(-3).actions).toBeUndefined();
    expect(ok.session.messages.at(-1).text).not.toContain('Commands start with');
    expect((await send('@task list')).session.messages.at(-1).actions).toEqual([{ command: '/task list', label: expect.any(String) }]);
    expect((await send('thôi')).session.messages.at(-1).text).toBe("OK — I didn't run anything.");
    // /skill teaches an agent you have; chat never makes a new one.
    expect((await send('/skill quality always run the e2e tests too')).session.messages.at(-1).text).toContain('**Quality** learned: “always run the e2e tests too”');
    expect((await send('/skill designer2 make every page blue please')).session.messages.at(-1).text).toContain("You don't have an agent called “designer2”");
    expect((await api('GET', '/agents/report')).json.find((r: any) => r.key === 'quality').skills).toBe(1);
    // The @ file picker endpoint.
    expect((await api('GET', '/fs/files?q=a.ts')).json[0]).toBe('src/a.ts');
    // @mentions set the task scope; the task's review-ready update lands back in this chat with the diff.
    const created = (await send('/task add a multiply function to @src/a.ts')).session.messages.at(-1).text as string;
    const id = /\*\*(t-\d+)\*\*/.exec(created)![1]!;
    expect(created).toContain('**Scope:** `src/a.ts`');
    await waitFor(async () => (await api('GET', `/tasks/${id}`)).json.status === 'awaiting-approval');
    const update = (await api('GET', `/chat/sessions/${s.id}`)).json.messages.at(-1);
    expect(update.text).toContain(`**${id}** is ready for review`);
    expect(update.text).toContain('+// KOY stub change: add a multiply function to src/a.ts');
    expect(update.actions.map((a: any) => a.command)).toEqual([`/task apply ${id}`, `/task diff ${id}`, `/task edit ${id}`]);
    // Applying from chat commits it and opens the changed file.
    const applied = await send(`/task apply ${id}`);
    expect(applied.session.messages.at(-1).text).toMatch(/^Applied and committed [0-9a-f]{7} — `src\/a\.ts` \(\+1 −0\)/);
    expect(applied.effects).toContainEqual({ type: 'select-file', path: 'src/a.ts' });
    expect(fs.readFileSync(path.join(repo, 'src/a.ts'), 'utf8')).toContain('KOY stub change');
    await waitFor(async () => (await api('GET', `/tasks/${id}`)).json.status === 'done');
  });

  it('/run in a task worktree; the gateway denies dangerous commands; /editfile is gone', async () => {
    await api('POST', `/apps/${SHELL_APP}/connect`, { grantedPerms: ['exec', 'fs'] });
    const s = (await api('GET', '/chat/sessions')).json[0];
    const send = async (text: string) => (await api('POST', `/chat/sessions/${s.id}/messages`, { text })).json.session.messages.at(-1).text as string;
    await api('POST', '/tasks', { goal: 'Worktree for chat commands', approvalPolicy: 'every-change' });
    expect(await send('/run ls')).toContain('exited 0');
    expect(await send('/run rm -rf /')).toContain('Denied');
    expect(await send('/run ls; cat /etc/passwd')).toContain('Denied');
    expect(await send('/run git push')).toContain('Denied');
    expect(await send('/editfile src/new.ts export const n = 1')).toContain('was removed');
    expect(fs.existsSync(path.join(repo, 'src/new.ts'))).toBe(false);
  });

  it('gateway restart moves running tasks to recovery-required', async () => {
    const data = fs.mkdtempSync(path.join(os.tmpdir(), 'koy-data2-'));
    const repo2 = fs.mkdtempSync(path.join(os.tmpdir(), 'koy-repo2-'));
    const s1 = await startServer({ dataDir: data, port: 0, token: 'k', runAgents: false, stubLlm: true });
    const h = { authorization: 'Bearer k', 'content-type': 'application/json' };
    const call = async (s: RunningServer, m: string, u: string, b?: unknown, pid?: string) => (await fetch(`${s.url}/api/v1${u}`, { method: m, headers: { ...h, ...(pid ? { 'x-koy-project-id': pid } : {}) }, body: b ? JSON.stringify(b) : undefined })).json() as Promise<any>;
    const pid = (await call(s1, 'POST', '/projects/open', { path: repo2, isNew: true })).project.id;
    await call(s1, 'POST', '/trust/accept', { mode: 'trust-defaults' }, pid);
    const t = await call(s1, 'POST', '/tasks', { goal: 'Interrupted task' }, pid);
    expect(t.status).toBe('running');
    await s1.close();
    const s2 = await startServer({ dataDir: data, port: 0, token: 'k', runAgents: false, stubLlm: true });
    const pid2 = (await call(s2, 'POST', '/projects/open', { path: repo2 })).project.id;
    expect((await call(s2, 'GET', `/tasks/${t.id}`, undefined, pid2)).status).toBe('recovery-required');
    await s2.close();
  });

  it('closing the folder while an agent is at work keeps the task going; the project unloads once it is done', async () => {
    // Queued behind a draft: an agent's task that hasn't finished.
    const first = (await api('POST', '/tasks', { goal: 'First step, not started yet', draft: true })).json.id;
    const id = (await api('POST', '/tasks', { goal: 'Still working when the folder closes', dependsOn: [first] })).json.id;
    expect((await api('GET', `/tasks/${id}`)).json.status).toBe('queued');
    await api('POST', `/projects/${projectId}/close`, undefined, {});
    expect((await api('GET', `/tasks/${id}`)).status).toBe(200); // still loaded: its tasks keep going
    await api('POST', `/tasks/${id}/cancel`);
    await waitFor(async () => (await api('GET', `/tasks/${id}`)).status === 404); // nothing left to do: unloaded
    await api('POST', '/projects/open', { path: repo }); // reopened for the next test
  });

  it('removes a task together with its .md file; closing a project returns to Recent', async () => {
    const id = (await api('POST', '/tasks', { goal: 'Throwaway draft task', draft: true })).json.id;
    const f = path.join(repo, `.koy/tasks/${id}.md`);
    expect(fs.existsSync(f)).toBe(true);
    await api('DELETE', `/tasks/${id}`);
    expect(fs.existsSync(f)).toBe(false);
    await api('POST', `/projects/${projectId}/close`, undefined, {});
    expect((await api('GET', '/projects/recent')).json.some((p: any) => p.path === repo)).toBe(true);
  });
});
