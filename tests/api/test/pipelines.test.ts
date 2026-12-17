import { describe, it, expect, beforeAll, afterAll } from 'vitest';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { execSync } from 'node:child_process';
import { startServer, type RunningServer } from '../gateway';

const tmp = (p: string) => fs.mkdtempSync(path.join(os.tmpdir(), p));
let srv: RunningServer; let pid = ''; let repo = '';
const api = async (m: string, u: string, b?: unknown) => {
  const r = await fetch(`${srv.url}/api/v1${u}`, { method: m, headers: { authorization: 'Bearer t', 'content-type': 'application/json', 'x-koy-project-id': pid }, body: b ? JSON.stringify(b) : undefined });
  return { status: r.status, json: await r.json() as any };
};
const wait = async (id: string) => { for (let i = 0; i < 200; i++) { const r = (await api('GET', `/pipeline-runs/${id}`)).json; if (r.status !== 'running') return r; await new Promise((x) => setTimeout(x, 50)); } throw new Error('timeout'); };
const yaml = (fail: boolean) => `pipelines:
  ship:
    description: Build, check, publish
    steps:
      - { id: build, name: Build it, run: 'echo built > build.txt && echo KOY_PIPELINE=$KOY_PIPELINE', agent: aiops }
      - { id: check, name: Check it, run: '${fail ? 'echo "boom: the check failed" && exit 3' : 'cat build.txt'}', agent: quality }
      - { id: publish, name: Publish it, run: echo published, agent: aiops }
`;

beforeAll(async () => {
  repo = tmp('koy-pipe-repo-');
  fs.writeFileSync(path.join(repo, 'koy.yaml'), yaml(true));
  execSync('git init -q -b main && git config user.email t@t && git config user.name t && git add -A && git commit -q -m init', { cwd: repo });
  srv = await startServer({ dataDir: tmp('koy-pipe-data-'), port: 0, token: 't', stubLlm: true, runAgents: false });
  pid = (await api('POST', '/projects/open', { path: repo, isNew: true })).json.project.id;
  await api('POST', '/trust/accept', { mode: 'trust-defaults' });
});
afterAll(async () => { await srv.close(); });

describe('pipelines (koy.yaml)', () => {
  it('needs your approval of its commands, once', async () => {
    const list = (await api('GET', '/pipelines')).json;
    expect(list).toMatchObject([{ name: 'ship', approved: false, steps: [{ id: 'build' }, { id: 'check' }, { id: 'publish' }] }]);
    const r = await api('POST', '/pipelines/ship/run', {});
    expect(r.status).toBe(409); expect(r.json.error.code).toBe('PIPELINE_APPROVAL_REQUIRED'); expect(r.json.error.message).toContain('exit 3');
  });

  it('runs each step as a task, stops at the first failure, and learns a lesson from it', async () => {
    const run = await wait((await api('POST', '/pipelines/ship/run', { approve: true })).json.id);
    expect(run.status).toBe('failed');
    expect(run.steps.map((s: any) => [s.id, s.status])).toEqual([['build', 'done'], ['check', 'failed'], ['publish', 'skipped']]);
    expect(run.message).toMatch(/Check it failed \(exit 3\) — fix it, then run again with --from check/);
    const build = (await api('GET', `/tasks/${run.steps[0].taskId}`)).json;
    expect(build).toMatchObject({ role: 'aiops', status: 'done', parentId: run.taskId, goal: 'ship › Build it' });
    expect(build.result.summary).toContain(`KOY_PIPELINE=${run.id}:build`);
    const check = (await api('GET', `/tasks/${run.steps[1].taskId}`)).json;
    expect(check).toMatchObject({ role: 'quality', status: 'failed' }); expect(check.result.findings[0]).toContain('boom: the check failed');
    expect((await api('GET', `/tasks/${run.taskId}`)).json.status).toBe('failed');
    const mem = (await api('GET', '/memory')).json;
    expect(mem.skills).toBeGreaterThanOrEqual(1); expect(mem.lessons).toBeGreaterThanOrEqual(1);
  });

  it('changed steps need approval again; --from resumes; --only runs one step', async () => {
    fs.writeFileSync(path.join(repo, 'koy.yaml'), yaml(false));
    expect((await api('POST', '/pipelines/ship/run', {})).json.error.code).toBe('PIPELINE_APPROVAL_REQUIRED');
    const run = await wait((await api('POST', '/pipelines/ship/run', { approve: true, from: 'check' })).json.id);
    expect(run.steps.map((s: any) => s.status)).toEqual(['skipped', 'done', 'done']);
    expect(run.status).toBe('done');
    const one = await wait((await api('POST', '/pipelines/ship/run', { only: 'publish' })).json.id);
    expect(one.steps.map((s: any) => s.status)).toEqual(['skipped', 'skipped', 'done']);
    expect((await api('POST', '/pipelines/ship/run', { only: 'nope' })).json.error.code).toBe('UNKNOWN_STEP');
  });

  it('chat: /pipeline lists them and asks before running one it has not approved', async () => {
    const s = (await api('POST', '/chat/sessions', {})).json.id;
    const list = (await api('POST', `/chat/sessions/${s}/messages`, { text: '/pipeline' })).json;
    expect(list.session.messages.at(-1).text).toContain('**ship** — Build, check, publish');
    fs.writeFileSync(path.join(repo, 'koy.yaml'), yaml(false).replace('echo published', 'echo published twice'));
    const ask = (await api('POST', `/chat/sessions/${s}/messages`, { text: '/pipeline ship' })).json;
    expect(ask.effects[0]).toMatchObject({ type: 'confirm', method: 'POST', url: '/pipelines/ship/run', body: { approve: true } });
  });

  it('secrets reach only the steps that name them, redacted; a missing one is a clear failure', async () => {
    fs.writeFileSync(path.join(repo, 'koy.yaml'), `pipelines:
  publish:
    steps:
      - { id: up, name: Upload, run: 'echo token=$RELEASES_TOKEN', agent: aiops, secrets: [RELEASES_TOKEN] }
  nothing:
    steps:
      - { id: plan, name: Decide, run: 'echo "release-flow: nothing new to release" && exit 78', agent: aiops }
      - { id: ship, name: Ship, run: 'echo shipped', agent: aiops }
`);
    expect((await api('GET', '/pipelines')).json.find((p: any) => p.name === 'publish').secrets).toEqual([{ name: 'RELEASES_TOKEN', set: false }]);
    let run = await wait((await api('POST', '/pipelines/publish/run', { approve: true })).json.id);
    expect(run.status).toBe('failed'); expect(run.steps[0].tail).toMatch(/The secret RELEASES_TOKEN isn't set/);
    expect((await api('PUT', '/pipeline-secrets/RELEASES_TOKEN', { value: 'ghp_secretvalue0123456789abcdef' })).status).toBe(200);
    expect(JSON.stringify((await api('GET', '/pipelines')).json)).not.toContain('ghp_secretvalue');
    run = await wait((await api('POST', '/pipelines/publish/run', {})).json.id);
    expect(run.status).toBe('done'); expect(run.steps[0].tail).toContain('token=[redacted'); expect(run.steps[0].tail).not.toContain('ghp_secretvalue');
    expect((await api('PUT', '/pipeline-secrets/bad-name', { value: 'x' })).json.error.code).toBe('BAD_SECRET_NAME');
    // Exit 78: nothing to do — the run passes and stops there.
    const n = await wait((await api('POST', '/pipelines/nothing/run', { approve: true })).json.id);
    expect(n).toMatchObject({ status: 'done', message: 'nothing new to release' });
    expect(n.steps.map((x: any) => x.status)).toEqual(['done', 'skipped']);
  });

  it('a schedule set in the app runs the pipeline when its time comes (a missed slot once)', async () => {
    expect((await api('PUT', '/pipelines/nothing/schedule', { cron: '0 9 32 * *' })).json.error.code).toBe('BAD_SCHEDULE');
    const p = (await api('PUT', '/pipelines/nothing/schedule', { cron: '0 9 1,15 * *' })).json;
    expect(p).toMatchObject({ schedule: '0 9 1,15 * *', scheduleText: 'on the 1st and 15th of every month at 09:00', approved: true });
    expect(new Date(p.nextRun).getHours()).toBe(9);
    const rt = srv.ctx.projects.all()[0]!;
    rt.store.data.pipelineScheduledAt!.nothing = new Date(Date.now() - 40 * 86_400_000).toISOString(); // KOY was closed for 40 days
    const before = (await api('GET', '/pipeline-runs')).json.length;
    (rt.pipelines as any).tick();
    const runs = (await api('GET', '/pipeline-runs')).json;
    expect(runs.length).toBe(before + 1); expect(runs[0].pipeline).toBe('nothing');
    (rt.pipelines as any).tick(); // the same slot never runs twice
    expect((await api('GET', '/pipeline-runs')).json.length).toBe(before + 1);
    await wait(runs[0].id);
    expect((await api('PUT', '/pipelines/nothing/schedule', { cron: null })).json.schedule).toBeNull();
  });
});
