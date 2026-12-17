import { describe, it, expect, beforeAll, afterAll } from 'vitest';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import http from 'node:http';
import { execSync } from 'node:child_process';
import type { AddressInfo } from 'node:net';
import { startServer, type RunningServer } from '../gateway';
import { license } from './signing';

const BILLING = "The job was not started because recent account payments have failed or your spending limit needs to be increased.";
/** A fake GitHub whose Actions runs for a commit move from queued to completed as the test says. */
let runs: any[] = []; let jobs: Record<number, any[]> = {}; let release: any = null; let fake: http.Server; let srv: RunningServer; let pid = ''; let sha = '';
beforeAll(async () => {
  fake = http.createServer((req, res) => {
    const json = (x: unknown, s = 200) => { res.writeHead(s, { 'content-type': 'application/json' }); res.end(JSON.stringify(x)); };
    const u = new URL(req.url!, 'http://x');
    if (u.pathname === '/gh/user') return json({ login: 'dev' });
    if (u.pathname === '/gh/repos/https-afliz-com/koy-ide-releases/releases/tags/v9.9.9') return release ? json(release) : json({ message: 'Not Found' }, 404);
    if (u.pathname === '/gh/repos/acme/app/actions/runs') return json({ workflow_runs: runs.filter((r) => r.head_sha === u.searchParams.get('head_sha')) });
    const j = u.pathname.match(/^\/gh\/repos\/acme\/app\/actions\/runs\/(\d+)\/jobs$/);
    if (j) return json({ jobs: jobs[Number(j[1])] ?? [] });
    if (u.pathname === '/gh/repos/acme/app/check-runs/71/annotations') return json([{ annotation_level: 'failure', message: BILLING }]);
    json({ message: 'nope' }, 404);
  });
  const base = await new Promise<string>((r) => fake.listen(0, '127.0.0.1', () => r(`http://127.0.0.1:${(fake.address() as AddressInfo).port}`)));
  const repo = fs.mkdtempSync(path.join(os.tmpdir(), 'koy-aiops-'));
  execSync('git init -q -b develop && git config user.email t@t && git config user.name t && git commit -q --allow-empty -m one && git remote add origin https://github.com/acme/app.git', { cwd: repo });
  sha = execSync('git rev-parse HEAD', { cwd: repo, encoding: 'utf8' }).trim();
  srv = await startServer({ dataDir: fs.mkdtempSync(path.join(os.tmpdir(), 'koy-aiops-d-')), port: 0, token: 't', stubLlm: true, runAgents: false, githubEndpoints: { web: `${base}/gh`, api: `${base}/gh` } });
  pid = (await api('POST', '/projects/open', { path: repo, isNew: true })).json.project.id;
  await api('POST', '/trust/accept', { mode: 'trust-defaults' });
});
afterAll(async () => { await srv.close(); fake.close(); });
const api = async (m: string, u: string, b?: unknown) => {
  const r = await fetch(`${srv.url}/api/v1${u}`, { method: m, headers: { authorization: 'Bearer t', 'content-type': 'application/json', 'x-koy-project-id': pid }, body: b ? JSON.stringify(b) : undefined });
  return { status: r.status, json: await r.json() as any };
};
const say = async (text: string) => { const s = (await api('POST', '/chat/sessions', {})).json.id; return (await api('POST', `/chat/sessions/${s}/messages`, { text })).json.session.messages.at(-1).text as string; };
const run = (id: number, name: string, status: string, conclusion: string | null) => ({ id, name, status, conclusion, html_url: `https://github.com/acme/app/actions/runs/${id}`, event: 'push', head_branch: 'staging', head_sha: sha });

describe('AIOps watches GitHub', () => {
  it('needs the GitHub sign-in', async () => {
    expect(await say('/aiops')).toMatch(/Sign in to GitHub in KOY so AIOps can read GitHub Actions/);
  });

  it('without a sign-in, a tagged push is followed through its public release', async () => {
    const t = await (srv.ctx.aiops as any).watch(srv.ctx.projects.all()[0], { sha, label: 'main ← v9.9.9' });
    expect(t).toMatchObject({ role: 'aiops', status: 'running' });
    await new Promise((r) => setTimeout(r, 1500));
    release = { draft: false, prerelease: false, assets: [{ name: 'KOY-IDE-9.9.9-arm64.zip' }] };
    for (let i = 0; i < 400 && (await api('GET', `/tasks/${t.id}`)).json.status === 'running'; i++) await new Promise((r) => setTimeout(r, 100));
    const done = (await api('GET', `/tasks/${t.id}`)).json;
    expect(done.status).toBe('done'); expect(done.result.summary).toMatch(/v9\.9\.9 is published, 1 files/);
    expect((await api('GET', `/tasks/${t.id}/events`)).json.map((e: any) => e.text).join('\n')).toMatch(/v9\.9\.9: not created yet/);
  }, 60_000);

  it('/aiops shows the commit\'s runs; a watch is a task that ends with the workflows', async () => {
    await api('POST', '/github/auth/token', { token: 'ghu_testtoken0123456789' });
    runs = [run(1, 'Release', 'in_progress', null), run(2, 'Branch guard', 'completed', 'success')];
    const status = await say('/aiops');
    expect(status).toContain(`GitHub Actions for develop @ ${sha.slice(0, 7)}`);
    expect(status).toMatch(/◐ \[Release\]\(https:\/\/github\.com\/acme\/app\/actions\/runs\/1\) — in_progress/);
    expect(status).toMatch(/✓ \[Branch guard\]/);
    const srvAiops = srv.ctx.aiops as any; // poll fast in the test
    const t = await srvAiops.watch(srv.ctx.projects.all()[0], { sha, label: 'staging ← v9.9.9-beta.1' });
    expect(t).toMatchObject({ role: 'aiops', status: 'running', goal: `Watch GitHub for staging ← v9.9.9-beta.1 (${sha.slice(0, 7)})` });
    runs = [run(1, 'Release', 'completed', 'failure'), run(2, 'Branch guard', 'completed', 'success')];
    for (let i = 0; i < 100 && (await api('GET', `/tasks/${t.id}`)).json.status === 'running'; i++) await new Promise((r) => setTimeout(r, 100));
    const done = (await api('GET', `/tasks/${t.id}`)).json;
    expect(done.status).toBe('failed');
    expect(done.result.findings).toEqual(['Release: failure — https://github.com/acme/app/actions/runs/1']);
    const log = (await api('GET', `/tasks/${t.id}/events`)).json.map((e: any) => e.text).join('\n');
    expect(log).toMatch(/◐ Release — in_progress|✖ Release — failure/);
    expect((await api('GET', '/memory')).json.lessons).toBeGreaterThanOrEqual(1);
  }, 30_000);

  it('a job GitHub never started is "didn\'t run", not a code failure: no incident and no lesson', async () => {
    srv.ctx.secrets.set('account:license', license()); // KOY Pro: the Monitor is a sub-agent
    await api('PUT', '/monitor', { enabled: true, autoFix: false });
    const before = (await api('GET', '/memory')).json.lessons;
    // As GitHub reports a billing block: the run failed, its job has no runner and no steps.
    runs = [run(7, 'CI', 'completed', 'failure')];
    jobs = { 7: [{ id: 71, conclusion: 'failure', runner_id: 0, runner_name: '', steps: [] }] };
    const t = await (srv.ctx.aiops as any).watch(srv.ctx.projects.all()[0], { sha, label: 'blocked build' });
    for (let i = 0; i < 100 && (await api('GET', `/tasks/${t.id}`)).json.status === 'running'; i++) await new Promise((r) => setTimeout(r, 100));
    const done = (await api('GET', `/tasks/${t.id}`)).json;
    expect(done.status).toBe('failed'); // nothing was checked, so it mustn't read as passed
    expect(done.result.summary).toMatch(/^CI didn't run/);
    expect(done.result.summary).toContain(BILLING);
    await new Promise((r) => setTimeout(r, 300));
    expect((await api('GET', '/monitor')).json.incidents ?? []).toEqual([]);
    expect((await api('GET', '/memory')).json.lessons).toBe(before);
  }, 30_000);

  it('a job that ran and failed is still a failure, with its incident', async () => {
    const repo = srv.ctx.projects.all()[0];
    runs = [run(8, 'CI', 'completed', 'failure')];
    jobs = { 8: [{ id: 81, conclusion: 'failure', runner_id: 12, runner_name: 'GitHub Actions 12', steps: [{ name: 'test', conclusion: 'failure' }] }] };
    const t = await (srv.ctx.aiops as any).watch(repo, { sha, label: 'broken build' });
    for (let i = 0; i < 100 && (await api('GET', `/tasks/${t.id}`)).json.status === 'running'; i++) await new Promise((r) => setTimeout(r, 100));
    expect((await api('GET', `/tasks/${t.id}`)).json.result.summary).toMatch(/1 workflow failed/);
    await new Promise((r) => setTimeout(r, 300));
    expect((await api('GET', '/monitor')).json.incidents.map((i: any) => i.title)).toEqual([expect.stringMatching(/^CI failed: broken build/)]);
  }, 30_000);
});
