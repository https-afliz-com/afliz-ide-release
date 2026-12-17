import { describe, it, expect } from 'vitest';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { execSync } from 'node:child_process';
import { startServer, type RunningServer } from '../gateway';
import crypto from 'node:crypto';

/** Where the gateway keeps a project's state on this device: <data>/projects/<sha256(real path)[:24]>/state.json. */
const projectStateFile = (data: string, repo: string) =>
  path.join(data, 'projects', crypto.createHash('sha256').update(fs.realpathSync(repo)).digest('hex').slice(0, 24), 'state.json');

const tmp = (p: string) => fs.mkdtempSync(path.join(os.tmpdir(), p));
const gitRepo = () => {
  const repo = tmp('koy-tasks-repo-');
  execSync('git init -q -b main && git config user.email t@t && git config user.name t', { cwd: repo });
  fs.mkdirSync(path.join(repo, 'src')); fs.writeFileSync(path.join(repo, 'src/a.ts'), 'export const a = 1;\n');
  execSync('git add -A && git commit -q -m init', { cwd: repo });
  return repo;
};
const client = (s: RunningServer, pid = '') => async (m: string, u: string, b?: unknown) => {
  const r = await fetch(`${s.url}/api/v1${u}`, { method: m, headers: { authorization: 'Bearer k', 'content-type': 'application/json', ...(pid ? { 'x-koy-project-id': pid } : {}) }, body: b ? JSON.stringify(b) : undefined });
  return r.json() as Promise<any>;
};
async function open(s: RunningServer, repo: string, isNew = false) {
  const pid = (await client(s)('POST', '/projects/open', { path: repo, isNew })).project.id;
  const api = client(s, pid);
  if (isNew) await api('POST', '/trust/accept', { mode: 'trust-defaults' });
  return api;
}

/** 20 tasks for 5 agents: 12 drafts, 8 launched, 3 of those cancelled. */
const PLAN: { goal: string; role: string; draft: boolean }[] = [
  ...['tokenizer', 'parser', 'evaluator', 'CLI', 'error messages', 'variables', 'functions', 'docs'].map((x, i) => ({ goal: `Implement the ${x} for the expression engine`, role: 'implement', draft: i >= 3 })),
  ...['parser', 'evaluator', 'CLI', 'errors'].map((x, i) => ({ goal: `Verify the ${x} with tests`, role: 'verify', draft: i >= 2 })),
  ...['parser', 'security', 'performance'].map((x, i) => ({ goal: `Review the ${x}`, role: 'review', draft: i >= 1 })),
  ...['tests layout', 'build scripts', 'dependencies'].map((x, i) => ({ goal: `Explore the ${x}`, role: 'explore', draft: i >= 1 })),
  ...['release', 'roadmap'].map((x, i) => ({ goal: `Plan the ${x}`, role: 'plan', draft: i >= 1 })),
];

describe('tasks are saved on this device and can be filtered', () => {
  it('20 tasks: filters by status group, agent and text; they survive a restart, even with .koy/ deleted', async () => {
    const data = tmp('koy-tasks-data-'); const repo = gitRepo();
    let s = await startServer({ dataDir: data, port: 0, token: 'k', runAgents: false, stubLlm: true });
    let api = await open(s, repo, true);
    const made: any[] = [];
    for (const p of PLAN) made.push(await api('POST', '/tasks', { goal: p.goal, role: p.role, draft: p.draft, scopePaths: ['src/**'] }));
    expect(made.map((t) => t.id)).toEqual(Array.from({ length: 20 }, (_, i) => `t-${i + 1}`)); // numbered without gaps
    const launched = made.filter((t) => t.status !== 'drafted');
    for (const t of launched.slice(0, 3)) await api('POST', `/tasks/${t.id}/cancel`);

    const ids = async (q: string) => (await api('GET', `/tasks${q}`)).map((t: any) => t.id);
    expect(await ids('')).toHaveLength(20);
    expect(await ids('?status=drafted')).toHaveLength(12);
    expect(await ids('?status=active')).toHaveLength(5);
    expect(await ids('?status=failed')).toHaveLength(3); // failed + cancelled
    expect(await ids('?status=active,failed')).toHaveLength(8);
    // Verify and Review are both Quality now; their old names (and tester) still filter.
    expect(await ids('?agent=quality')).toHaveLength(7);
    expect(await ids('?agent=verify')).toHaveLength(7);
    expect(await ids('?agent=tester')).toHaveLength(7);
    expect(await ids('?q=parser')).toHaveLength(3);
    expect(await ids('?q=parser&agent=review')).toEqual(['t-9', 't-13']);
    expect(await ids('?q=t-7')).toEqual(['t-7']);
    expect(await ids('?status=drafted&agent=plan')).toEqual(['t-17', 't-18', 't-20']); // Plan is part of Explore
    // The Tasks list asks for compact items: a fraction of the size, same order and filters.
    const full = await api('GET', '/tasks'); const compact = await api('GET', '/tasks?view=compact&status=drafted');
    expect(compact).toHaveLength(12); expect(Object.keys(compact[0]).sort()).toEqual(['archivedAt', 'createdAt', 'dependsOn', 'goal', 'id', 'modelName', 'nextAction', 'parentId', 'role', 'status', 'trashedAt', 'updatedAt']);
    expect(JSON.stringify(await api('GET', '/tasks?view=compact')).length).toBeLessThan(JSON.stringify(full).length / 5);

    await s.close(); // writes everything out
    // Saved in KOY's data folder on this device — not in the project.
    const file = projectStateFile(data, repo);
    expect(file.startsWith(path.join(data, 'projects'))).toBe(true);
    expect(JSON.parse(fs.readFileSync(file, 'utf8')).tasks).toHaveLength(20);
    expect(fs.existsSync(path.join(repo, '.koy', 'state.json'))).toBe(false);

    fs.rmSync(path.join(repo, '.koy'), { recursive: true, force: true }); // e.g. `git clean -xdf`
    s = await startServer({ dataDir: data, port: 0, token: 'k', runAgents: false, stubLlm: true });
    api = await open(s, repo);
    const after = await api('GET', '/tasks');
    expect(after).toHaveLength(20);
    expect(after.filter((t: any) => t.status === 'cancelled')).toHaveLength(3);
    expect((await api('POST', '/tasks', { goal: 'One more task after restart', draft: true })).id).toBe('t-21');
    await s.close();
  });

  it('moves tasks saved by older builds (<project>/.koy/state.json) to the device on first open', async () => {
    const data = tmp('koy-tasks-data-'); const repo = gitRepo();
    // An older build's state, written inside the project.
    const oldData = tmp('koy-tasks-old-');
    const s0 = await startServer({ dataDir: oldData, port: 0, token: 'k', runAgents: false, stubLlm: true });
    const old = await open(s0, repo, true);
    await old('POST', '/tasks', { goal: 'Task from an older build', draft: true });
    await s0.close();
    const legacy = path.join(repo, '.koy', 'state.json');
    fs.mkdirSync(path.dirname(legacy), { recursive: true });
    fs.copyFileSync(projectStateFile(oldData, repo), legacy);

    const s = await startServer({ dataDir: data, port: 0, token: 'k', runAgents: false, stubLlm: true });
    const api = await open(s, repo);
    expect((await api('GET', '/tasks')).map((t: any) => t.goal)).toContain('Task from an older build');
    expect(fs.existsSync(legacy)).toBe(false);
    expect(fs.existsSync(`${legacy}.moved-to-device`)).toBe(true);
    await s.close();
  });
});

describe('archive and Trash', () => {
  it('finished tasks are archived after the set days, then moved to the Trash; restore and empty the Trash', async () => {
    const s = await startServer({ dataDir: tmp('koy-tasks-shelf-'), port: 0, token: 'k', runAgents: false, stubLlm: true });
    try {
      const api = await open(s, gitRepo(), true);
      const a = await api('POST', '/tasks', { goal: 'Old finished task', role: 'implement', draft: true });
      const b = await api('POST', '/tasks', { goal: 'Still a draft', role: 'implement', draft: true });
      // Only finished tasks can be shelved.
      expect((await api('POST', `/tasks/${b.id}/archive`)).error.code).toBe('TASK_NOT_FINISHED');
      await api('POST', `/tasks/${a.id}/cancel`);
      const rt = s.ctx.projects.all()[0]!;
      const DAY = 86_400_000; const old = new Date(Date.now() - 20 * DAY).toISOString();
      rt.tasks.get(a.id).updatedAt = old;
      // Default: archived after 14 days; the draft stays.
      expect(rt.tasks.housekeeping()).toEqual({ archived: 1, trashed: 0 });
      expect((await api('GET', '/tasks?view=compact')).map((t: any) => t.id)).toEqual([b.id]);
      expect((await api('GET', '/tasks?view=compact&status=archived')).map((t: any) => t.id)).toEqual([a.id]);
      // 30 more days → the Trash.
      expect(rt.tasks.housekeeping(Date.now() + 31 * DAY)).toEqual({ archived: 0, trashed: 1 });
      expect((await api('GET', '/tasks?view=compact&status=archived'))).toEqual([]);
      expect((await api('GET', '/tasks?view=compact&status=trash')).map((t: any) => t.id)).toEqual([a.id]);
      // Restore brings it back; Settings → never archive keeps it there.
      expect((await api('POST', `/tasks/${a.id}/restore`))).toMatchObject({ archivedAt: null, trashedAt: null });
      await s.ctx.settings.patch({ taskArchiveDays: null });
      expect(rt.tasks.housekeeping()).toEqual({ archived: 0, trashed: 0 });
      // Move to the Trash by hand, then empty it: deleted for good.
      await api('POST', `/tasks/${a.id}/trash`);
      expect(await api('DELETE', '/tasks/trash')).toEqual({ deleted: 1 });
      expect((await api('GET', `/tasks/${a.id}`)).error.code).toBe('NOT_FOUND');
      expect((await api('GET', '/tasks?view=compact')).map((t: any) => t.id)).toEqual([b.id]);
    } finally { await s.close(); }
  });
});
