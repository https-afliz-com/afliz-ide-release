import { describe, it, expect, beforeAll, afterAll } from 'vitest';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import { execSync } from 'node:child_process';
import YAML from 'yaml';
import { startServer, type RunningServer } from '../gateway';
import { license } from './signing';

const tmp = (p: string) => fs.mkdtempSync(path.join(os.tmpdir(), p));
let srv: RunningServer; let pid = ''; let repo = ''; let health = 200; let app: http.Server; let appUrl = '';
const api = async (m: string, u: string, b?: unknown) => {
  const r = await fetch(`${srv.url}/api/v1${u}`, { method: m, headers: { authorization: 'Bearer t', 'content-type': 'application/json', 'x-koy-project-id': pid }, body: b ? JSON.stringify(b) : undefined });
  return r.json() as Promise<any>;
};

beforeAll(async () => {
  app = http.createServer((_q, r) => { r.statusCode = health; r.end(health === 200 ? 'ok' : 'down'); });
  await new Promise<void>((ok) => app.listen(0, '127.0.0.1', ok));
  appUrl = `http://127.0.0.1:${(app.address() as any).port}/health`;
  repo = tmp('koy-monitor-repo-');
  fs.writeFileSync(path.join(repo, 'package.json'), JSON.stringify({ name: 'm', type: 'module', scripts: { test: 'node -e "process.exit(0)"' } }));
  fs.writeFileSync(path.join(repo, 'koy.yaml'), '# my settings\npipelines: {}\n');
  fs.mkdirSync(path.join(repo, 'logs')); fs.writeFileSync(path.join(repo, 'logs/app.log'), 'started\n');
  execSync('git init -q -b main && git config user.email t@t && git config user.name t && git add -A && git commit -q -m init', { cwd: repo });
  srv = await startServer({ dataDir: tmp('koy-monitor-data-'), port: 0, token: 't', stubLlm: true });
  srv.ctx.secrets.set('account:license', license()); // KOY Pro: the Monitor is a sub-agent
  pid = (await api('POST', '/projects/open', { path: repo, isNew: true })).project.id;
  await api('POST', '/trust/accept', { mode: 'trust-defaults' });
});
afterAll(async () => { await srv.close(); app.close(); });

describe('AIOps › Monitor', () => {
  it('is off until you turn it on; its settings live in koy.yaml (comments kept)', async () => {
    expect((await api('GET', '/monitor')).config).toMatchObject({ enabled: false, koy: true, ci: true, autoFix: true });
    const c = await api('PUT', '/monitor', { enabled: true, autoFix: false, app: { healthUrl: appUrl, logFile: 'logs/app.log', everySeconds: 60 } });
    expect(c).toMatchObject({ enabled: true, autoFix: false, app: { healthUrl: appUrl, logFile: 'logs/app.log' } });
    const yaml = fs.readFileSync(path.join(repo, 'koy.yaml'), 'utf8');
    expect(yaml).toMatch(/^# my settings/); expect(YAML.parse(yaml).monitor.app.logFile).toBe('logs/app.log');
    expect((await api('PUT', '/monitor', { app: { healthUrl: 'ftp://x', logFile: null, everySeconds: 60 } })).error.code).toBe('BAD_HEALTH_URL');
    expect((await api('PUT', '/monitor', { app: { healthUrl: null, logFile: '../../etc/passwd', everySeconds: 60 } })).error.code).toBe('BAD_LOG_FILE');
  });

  it('a failed KOY task becomes an incident; the same failure again raises its count', async () => {
    const rt = srv.ctx.projects.all()[0]!;
    for (const n of [1, 2]) {
      const t = await api('POST', '/tasks', { goal: `Build thing ${n}`, role: 'implement', draft: true });
      rt.tasks.get(t.id).status = 'running'; rt.tasks.failTask(t.id, `Model timed out after ${n * 30}s`);
    }
    // the Monitor hears of failures through events: wait for both rather than read at once
    const koy = async () => (await api('GET', '/monitor')).incidents.filter((i: any) => i.source === 'koy');
    await expect.poll(async () => (await koy())[0]?.count).toBe(2);
    const inc = await koy();
    expect(inc).toHaveLength(1);
    expect(inc[0]).toMatchObject({ status: 'open', count: 2, title: expect.stringMatching(/implement task failed: Model timed out/) });
  });

  it('the running app: a failing health check and new error lines in its log', async () => {
    expect(await api('POST', '/monitor/check')).toEqual({ health: 'up', logErrors: 0 }); // the log is read from its end
    health = 503;
    fs.appendFileSync(path.join(repo, 'logs/app.log'), 'GET / 200\nError: connect ECONNREFUSED 127.0.0.1:5432 token=ghp_abcdefghijklmnopqrstuvwxyz0123456789\n');
    expect(await api('POST', '/monitor/check')).toEqual({ health: 'down', logErrors: 1 });
    const app = (await api('GET', '/monitor')).incidents.filter((i: any) => i.source === 'app');
    expect(app.map((i: any) => i.title)).toEqual(expect.arrayContaining([expect.stringMatching(/health check fails: HTTP 503/), expect.stringMatching(/Error in logs\/app.log: Error: connect ECONNREFUSED/)]));
    expect(JSON.stringify(app)).not.toMatch(/ghp_abcdef/); // secrets scrubbed
    // Still down: no new incident for the same outage.
    await api('POST', '/monitor/check');
    expect((await api('GET', '/monitor')).incidents.filter((i: any) => /health check/.test(i.title))).toHaveLength(1);
    health = 200;
  });

  it('hands an incident to the Troubleshooter, watches the fix, and reopens it when the problem comes back', async () => {
    const rt = srv.ctx.projects.all()[0]!;
    const inc = (await api('GET', '/monitor')).incidents.find((i: any) => i.source === 'koy');
    const fixing = await api('POST', `/monitor/incidents/${inc.id}/fix`);
    expect(fixing).toMatchObject({ status: 'fixing', attempts: 1, loopRunId: expect.stringMatching(/^L-/) });
    const run = await api('GET', `/loops/${fixing.loopRunId}`);
    expect(run).toMatchObject({ loop: 'troubleshoot', options: { incident: inc.id } });
    expect(run.steps[0]).toMatchObject({ label: 'Incident from the Monitor', status: 'done', summary: expect.stringMatching(new RegExp(`INCIDENT ${inc.id}`)) });
    // The Incident Manager (AIOps) triages it first and writes the post-mortem after the fix.
    expect(run.steps.map((s: any) => s.id)).toEqual(['collect', 'triage', 'locate', 'repair', 'verify', 'postmortem', 'report']);
    expect(run.steps[1]).toMatchObject({ agent: 'incident' });
    expect((await api('GET', `/tasks/${run.steps[0].taskId}`)).role).toBe('monitor');
    // The fix finished: the Monitor watches it for a day.
    srv.ctx.bus.emit('loop.finished', { runId: run.id, status: 'done' }, { projectId: rt.id });
    await api('POST', `/loops/${run.id}/cancel`); // (stops the stub run; the incident stays watched)
    expect(rt.monitor.incident(inc.id)).toMatchObject({ status: 'watching', fixedAt: expect.any(String) });
    // It comes back: open again.
    const t = await api('POST', '/tasks', { goal: 'Build thing 3', role: 'implement', draft: true });
    rt.tasks.get(t.id).status = 'running'; rt.tasks.failTask(t.id, 'Model timed out after 90s');
    // the Monitor hears of the failure through an event: wait for it rather than read at once
    await expect.poll(() => rt.monitor.incident(inc.id)).toMatchObject({ status: 'open', count: 3 });
    // A fix that holds a day is resolved; dismissed ones stay dismissed.
    rt.monitor.incident(inc.id)!.status = 'watching'; rt.monitor.incident(inc.id)!.fixedAt = new Date().toISOString();
    expect(rt.monitor.sweep(Date.now() + 25 * 3_600_000)).toBe(1);
    expect(rt.monitor.incident(inc.id)!.status).toBe('resolved');
    const other = (await api('GET', '/monitor')).incidents.find((i: any) => i.source === 'app');
    expect((await api('POST', `/monitor/incidents/${other.id}/dismiss`)).status).toBe('dismissed');
  });
  it('a fix committed while the app is still down waits for the health check before it resolves', async () => {
    const rt = srv.ctx.projects.all()[0]!;
    await api('PUT', '/monitor', { enabled: true, autoFix: false, app: { healthUrl: appUrl, logFile: null, everySeconds: 60 } });
    health = 503;
    await api('POST', '/monitor/check');
    const inc = (await api('GET', '/monitor')).incidents.find((i: any) => /health check/.test(i.title));
    expect(inc).toBeTruthy();
    const fixing = await api('POST', `/monitor/incidents/${inc.id}/fix`);
    await api('POST', `/loops/${fixing.loopRunId}/cancel`);
    // The cancel is handled in the background (a cancelled fix with no commit reopens the incident): let it land first,
    // or it can arrive after the state set below and reopen it.
    for (let i = 0; i < 50 && rt.monitor.incident(inc.id)!.status === 'fixing'; i++) await new Promise((r) => setTimeout(r, 100));
    // The fix is committed and its run passed, but the app never came back up.
    Object.assign(rt.monitor.incident(inc.id)!, { status: 'fixing', loopRunId: fixing.loopRunId, fixCommit: 'abc1234def' });
    rt.store.data.loopRuns.find((r: any) => r.id === fixing.loopRunId).status = 'done';
    srv.ctx.bus.emit('loop.finished', { runId: fixing.loopRunId, status: 'done' }, { projectId: rt.id });
    await new Promise((r) => setTimeout(r, 200));
    expect(rt.monitor.incident(inc.id)!.status).toBe('watching');
    // A day passing doesn't close it while it's down either.
    expect(rt.monitor.sweep(Date.now() + 25 * 3_600_000)).toBe(0);
    await api('POST', '/monitor/check');
    expect(rt.monitor.incident(inc.id)!.status).toBe('watching');
    // Back up: now it's resolved.
    health = 200;
    await api('POST', '/monitor/check');
    expect(rt.monitor.incident(inc.id)!.status).toBe('resolved');
  });
});
