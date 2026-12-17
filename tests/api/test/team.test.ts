/**
 * The agent team working together on one feature (stub model): who may do what, and how each step builds on the ones
 * before it. The real-model version of the same story is e2e/team.spec.ts.
 *
 *   Business Analyst → Explore → Backend (Implement) → Quality → Troubleshooter → CyberSecurity → AIOps
 */
import { describe, it, expect, beforeAll, afterAll } from 'vitest';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { execSync } from 'node:child_process';
import { COMMUNITY, startServer, type RunningServer } from '../gateway';
import { license } from './signing';

let srv: RunningServer; let pid = ''; let repo = '';
async function api(method: string, url: string, body?: unknown) {
  const r = await fetch(`${srv.url}/api/v1${url}`, { method, headers: { authorization: 'Bearer t', 'content-type': 'application/json', 'x-koy-project-id': pid }, body: body ? JSON.stringify(body) : undefined });
  const text = await r.text(); return { status: r.status, json: text ? JSON.parse(text) : null };
}
const waitFor = async (fn: () => Promise<boolean>, ms = 20000) => { const t = Date.now(); while (Date.now() - t < ms) { if (await fn()) return; await new Promise((r) => setTimeout(r, 100)); } throw new Error('timeout'); };
const task = async (id: string) => (await api('GET', `/tasks/${id}`)).json;
const done = (id: string) => waitFor(async () => ['done', 'failed', 'cancelled'].includes((await task(id)).status));

beforeAll(async () => {
  repo = fs.mkdtempSync(path.join(os.tmpdir(), 'koy-team-repo-'));
  execSync('git init -q -b main && git config user.email t@t && git config user.name t', { cwd: repo });
  fs.mkdirSync(path.join(repo, 'src')); fs.writeFileSync(path.join(repo, 'src/stats.js'), 'export const mean = (xs) => xs.reduce((a, b) => a + b, 0) / xs.length;\n');
  fs.writeFileSync(path.join(repo, '.gitignore'), '.koy\n');
  fs.writeFileSync(path.join(repo, 'package.json'), JSON.stringify({ name: 'team', type: 'module', scripts: { test: 'node -e "console.log(42)"' } }));
  execSync('git add -A && git commit -q -m init', { cwd: repo });
  srv = await startServer({ dataDir: fs.mkdtempSync(path.join(os.tmpdir(), 'koy-team-')), port: 0, token: 't', stubLlm: true });
  // KOY Pro: the sub-agents (Business Analyst, Backend, CyberSecurity) work in a team.
  if (!COMMUNITY) expect((await api('POST', '/account/license', { license: license() })).json).toMatchObject({ plan: 'pro' });
  const o = await api('POST', '/projects/open', { path: repo, isNew: true });
  pid = o.json.project.id;
  await api('POST', '/trust/accept', { mode: 'trust-defaults' });
});
afterAll(async () => { await srv?.close(); });

describe('the agent team', () => {
  it('each agent has one job: its own files, read-only where it only reviews', async () => {
    for (const k of ['ba', 'backend', 'cybersecurity']) expect((await api('PUT', `/agents/library/${k}/enabled`, { enabled: true })).status).toBe(200);
    const roster = new Map(((await api('GET', '/agents')).json as any[]).map((a) => [a.key, a]));
    const expected: Record<string, { readOnly: boolean; writes?: string[] }> = {
      orchestrator: { readOnly: true },
      ba: { readOnly: false, writes: ['docs/PRD.md', 'docs/mockups/**'] },
      explore: { readOnly: false, writes: ['docs/PRD.md', 'docs/TRD.md'] },
      backend: { readOnly: false },
      quality: { readOnly: false, writes: ['test/system/**', 'test/integration/**'] },
      troubleshoot: { readOnly: false },
      cybersecurity: { readOnly: true },
      aiops: { readOnly: true },
    };
    for (const [k, e] of Object.entries(expected)) {
      const a = roster.get(k);
      expect(a, `${k} in the roster`).toBeTruthy();
      expect(a.readOnly ?? false, `${k} read-only`).toBe(e.readOnly);
      for (const w of e.writes ?? []) expect(a.writeScope, `${k} writes ${w}`).toContain(w);
    }
    // A code-writing agent owns the unit tests: with no paths given, it may write the code, the tests and the files its goal names.
    const draft = (await api('POST', '/tasks', { goal: 'Implement median in src/stats.js with unit tests', role: 'backend', draft: true })).json;
    expect(draft.scope.paths).toEqual(expect.arrayContaining(['src/stats.js', 'src/**', 'test/**']));
    await api('DELETE', `/tasks/${draft.id}`);
    // Sub-agents belong to their lead.
    expect(roster.get('ba').parent).toBe('explore'); expect(roster.get('backend').parent).toBe('implement'); expect(roster.get('cybersecurity').parent).toBe('aiops');
  });

  it('a plan step builds on the earlier steps — their changes still waiting for review included', async () => {
    const mk = async (role: string, goal: string, dependsOn: string[] = [], scopePaths?: string[]) => {
      const r = await api('POST', '/tasks', { goal, role, dependsOn, approvalPolicy: 'final-only', ...(scopePaths ? { scopePaths } : {}) });
      expect(r.status, JSON.stringify(r.json)).toBe(201); return r.json.id as string;
    };
    // Backend changes src/stats.js (staged, not approved); Quality, after it, must see that change in its worktree.
    const impl = await mk('backend', 'Add median(xs) to src/stats.js', [], ['src/stats.js']);
    const qa = await mk('quality', 'System tests for mean and median', [impl]);
    const ts = await mk('troubleshoot', 'Fix what Quality found', [qa], ['src/stats.js']);
    await done(impl); await done(qa); await done(ts);
    for (const id of [impl, qa, ts]) expect((await task(id)).status, id).toBe('done');
    const ev = async (id: string) => ((await api('GET', `/tasks/${id}/events`)).json as any[]);
    const rebased = (await ev(qa)).find((e) => e.kind === 'worktree.rebased');
    expect(rebased?.text).toContain(`src/stats.js (${impl})`);
    // The Troubleshooter builds on both: Backend's change and Quality's test cases.
    const tsText = (await ev(ts)).find((e) => e.kind === 'worktree.rebased')?.text ?? '';
    expect(tsText).toContain(`src/stats.js (${impl})`); expect(tsText).toMatch(new RegExp(`test/system/agent-output/${qa}\\.md \\(${qa}\\)`));
    // Each change set is only what that step did — Quality's has no product code, the Troubleshooter's only its fix.
    const files = async (id: string) => ((await api('GET', `/changesets?taskId=${id}`)).json as any[]).flatMap((c) => c.files.map((f: any) => f.path));
    expect(await files(impl)).toEqual(['src/stats.js']);
    expect(await files(qa)).toEqual([`test/system/agent-output/${qa}.md`]);
    expect(await files(ts)).toEqual(['src/stats.js']);
    // Its context has the earlier steps' results.
    expect((await task(qa)).context).toContain(`RESULTS OF EARLIER STEPS\n${impl} (backend)`);
    // Approved in plan order, every change lands — the Troubleshooter's edit on top of Backend's.
    for (const id of [impl, qa, ts]) {
      for (const cs of (await api('GET', `/changesets?taskId=${id}`)).json) {
        for (const f of cs.files) await api('POST', `/changesets/${cs.id}/review-file`, { path: f.path });
        const a = await api('POST', `/changesets/${cs.id}/approve`, { stepUp: true });
        expect(a.status, `${id}: ${JSON.stringify(a.json)}`).toBe(200);
      }
    }
    const stats = fs.readFileSync(path.join(repo, 'src/stats.js'), 'utf8');
    expect(stats).toContain('KOY stub change: Add median(xs) to src/stats.js');
    expect(stats).toContain('KOY stub change: Fix what Quality found');
    expect(fs.existsSync(path.join(repo, `test/system/agent-output/${qa}.md`))).toBe(true);
  });

  it('koy.yaml docs.review: the Business Analyst\'s PRD stories wait for a person; without it they apply at once', async () => {
    const run = async (goal: string) => {
      const r = await api('POST', '/tasks', { goal, role: 'ba', scopePaths: ['docs/PRD.md'], approvalPolicy: 'final-only' });
      expect(r.status, JSON.stringify(r.json)).toBe(201);
      await waitFor(async () => ['done', 'failed', 'cancelled', 'awaiting-approval'].includes((await task(r.json.id)).status));
      return { status: (await task(r.json.id)).status, changes: ((await api('GET', `/changesets?taskId=${r.json.id}`)).json as any[]).map((c) => c.status) };
    };
    expect(await run('Write the user story for exporting stats')).toMatchObject({ status: 'done', changes: ['committed'] });
    fs.writeFileSync(path.join(repo, 'koy.yaml'), 'docs:\n  review: true\n');
    const before = fs.readFileSync(path.join(repo, 'docs/PRD.md'), 'utf8');
    expect((await run('Write the user story for importing stats')).changes).toEqual(['pending']); // waits for your review
    expect(fs.readFileSync(path.join(repo, 'docs/PRD.md'), 'utf8')).toBe(before); // nothing applied yet
    fs.rmSync(path.join(repo, 'koy.yaml'));
  });

  it('a reviewer reads the earlier steps\' work — and changes nothing', async () => {
    const mk = async (role: string, goal: string, dependsOn: string[] = [], scopePaths?: string[]) => (await api('POST', '/tasks', { goal, role, dependsOn, approvalPolicy: 'final-only', ...(scopePaths ? { scopePaths } : {}) })).json.id as string;
    const code = await mk('backend', 'Add mode(xs) to src/stats.js', [], ['src/stats.js']);
    const sec = await mk('cybersecurity', 'Review src/stats.js for security problems', [code]);
    const ops = await mk('aiops', 'Write the pull request for the stats work', [sec]);
    for (const id of [code, sec, ops]) await done(id);
    for (const id of [sec, ops]) {
      const t = await task(id);
      expect(t.status).toBe('done'); expect(t.access.filesystem).toBe('read');
      // Its own worktree, with Backend's change still waiting for review — read-only, so no change of its own.
      expect(t.worktree?.path).toBeTruthy();
      expect(((await api('GET', `/tasks/${id}/events`)).json as any[]).find((e) => e.kind === 'worktree.rebased')?.text).toContain(`src/stats.js (${code})`);
      expect((await api('GET', `/changesets?taskId=${id}`)).json).toEqual([]);
    }
    // A pull request without its five parts is sent back once (the stub's report has none of them).
    expect(((await api('GET', `/tasks/${ops}/events`)).json as any[]).find((e) => e.kind === 'runner.prIncomplete')?.text).toBe('Finish refused: the pull request has no TITLE, SUMMARY, TESTING, RISKS, ROLLBACK');
    // A reviewer on its own (no plan) reads the project as it is, without a worktree.
    const alone = await mk('aiops', 'Check the CI configuration');
    await done(alone);
    expect((await task(alone)).worktree ?? null).toBeNull();
  });

  it("Quality's FAIL is its hand-over to the Troubleshooter after it — and still a failure without one", async () => {
    // The project's tests now fail: Quality's verdict is FAIL.
    const pkg = path.join(repo, 'package.json');
    fs.writeFileSync(pkg, JSON.stringify({ name: 'team', type: 'module', scripts: { test: 'node -e "process.exit(1)"' } }));
    execSync('git commit -qam "tests fail"', { cwd: repo });
    const mk = async (role: string, goal: string, dependsOn: string[] = []) => (await api('POST', '/tasks', { goal, role, dependsOn, approvalPolicy: 'final-only' })).json.id as string;
    const qa = await mk('quality', 'System tests for the stats CLI');
    const fix = await mk('troubleshoot', 'Fix what Quality found', [qa]);
    await done(qa);
    const q = await task(qa);
    expect(q.status, q.nextAction).toBe('done');
    expect(q.nextAction).toBe(`Done — what fails is handed to the Troubleshooter (${fix})`);
    expect(q.result.summary).toMatch(/^VERDICT: FAIL/);
    // The Troubleshooter starts with Quality's verdict and its failing tests in its worktree.
    await waitFor(async () => (await task(fix)).status !== 'queued');
    expect((await task(fix)).context).toContain(`RESULTS OF EARLIER STEPS\n${qa} (quality): VERDICT: FAIL`);
    const rebased = async () => ((await api('GET', `/tasks/${fix}/events`)).json as any[]).find((e) => e.kind === 'worktree.rebased')?.text ?? '';
    await waitFor(async () => !!(await rebased()));
    expect(await rebased()).toContain(`test/system/agent-output/${qa}.md (${qa})`);
    await done(fix);
    // Alone, a FAIL is a failure (KOY retries it).
    const alone = await mk('quality', 'Check the stats CLI');
    await waitFor(async () => /Verify: VERDICT: FAIL|retrying/i.test(JSON.stringify(await task(alone))));
    expect((await task(alone)).status).not.toBe('done');
    await api('POST', `/tasks/${alone}/cancel`);
  });
});
