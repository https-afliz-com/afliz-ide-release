import { describe, it, expect, beforeAll, afterAll } from 'vitest';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { execSync } from 'node:child_process';
import { COMMUNITY, startServer, type RunningServer } from '../gateway';
import { aflizSignature, license } from './signing';

const tmp = (p: string) => fs.mkdtempSync(path.join(os.tmpdir(), p));

describe('/improve', () => {
  let srv: RunningServer; let pid = ''; let repo = '';
  const api = async (m: string, u: string, b?: unknown) => {
    const r = await fetch(`${srv.url}/api/v1${u}`, { method: m, headers: { authorization: 'Bearer t', 'content-type': 'application/json', 'x-koy-project-id': pid }, body: b ? JSON.stringify(b) : undefined });
    return r.json() as Promise<any>;
  };
  beforeAll(async () => {
    repo = tmp('koy-improve-repo-');
    fs.writeFileSync(path.join(repo, 'package.json'), JSON.stringify({ name: 'imp', type: 'module', scripts: { test: 'node --test' } }));
    fs.writeFileSync(path.join(repo, 'koy.yaml'), "loops:\n  improve:\n    schedule: '0 8 * * *'\n    options:\n      auto-merge: 'off'\n");
    execSync('git init -q -b main && git config user.email t@t && git config user.name t && git add -A && git commit -q -m init', { cwd: repo });
    // An Afliz developer's computer: the Researcher and Analytics are available.
    process.env.AFLIZ_SIGNATURE = aflizSignature(['research', 'analytics', 'developer']);
    srv = await startServer({ dataDir: tmp('koy-improve-data-'), port: 0, token: 't', stubLlm: true });
    pid = (await api('POST', '/projects/open', { path: repo, isNew: true })).project.id;
    await api('POST', '/trust/accept', { mode: 'trust-defaults' });
  });
  afterAll(async () => { await srv.close(); process.env.AFLIZ_SIGNATURE = ''; });

  it("adds Explore's and AIOps' sub-agents, and runs signals → research → backlog without usage when sharing is off", async () => {
    const s = (await api('GET', '/chat/sessions'))[0].id;
    const msgs = (await api('POST', `/chat/sessions/${s}/messages`, { text: '/improve' })).session.messages as any[];
    expect(msgs.at(-1).text).toMatch(/no usage \(sharing is off/);
    const roster = await api('GET', '/agents');
    // Sub-agents follow their parent in the roster.
    expect(roster.map((a: any) => a.key)).toEqual(['orchestrator', 'explore', 'analytics', 'research', 'po', 'ba', 'implement', 'troubleshoot', 'quality', 'aiops', 'github']);
    expect(roster.find((a: any) => a.key === 'po')).toMatchObject({ name: 'Product Owner', parent: 'explore', readOnly: false, writeScope: ['docs/BACKLOG.md'] });
    expect(roster.find((a: any) => a.key === 'ba')).toMatchObject({ name: 'Business Analyst', parent: 'explore', readOnly: false, writeScope: ['docs/PRD.md', 'docs/mockups/**'] });
    expect(roster.find((a: any) => a.key === 'analytics')).toMatchObject({ name: 'Analytics', parent: 'explore', readOnly: true });
    expect(roster.find((a: any) => a.key === 'research')).toMatchObject({ name: 'Researcher', parent: 'explore', readOnly: true, toolPermissions: expect.arrayContaining(['web:read (Browser connector)']) });
    expect(roster.find((a: any) => a.key === 'github')).toMatchObject({ name: 'GitHub Agent', parent: 'aiops', readOnly: true });
    const run = (await api('GET', '/loops'))[0];
    expect(run.loop).toBe('improve');
    expect(run.steps.map((x: any) => x.id)).toEqual(['usage', 'signals', 'analyze', 'research', 'prioritise', 'specify', 'decide', 'repair', 'verify', 'report']);
    // Started from the app, not the CLI: Analytics sits out (it runs only from the afliz CLI).
    expect(run.steps[0]).toMatchObject({ status: 'skipped', summary: expect.stringMatching(/only from the afliz CLI/) });
    expect(run.steps[1].summary).toMatch(/not read: sign in to GitHub/);
    expect(run.steps[2]).toMatchObject({ status: 'skipped', summary: expect.stringMatching(/only from the afliz CLI/) });
    // The GitHub Agent's collection is its own work in Tasks, under AIOps' task for the run.
    const gh = await api('GET', `/tasks/${run.steps[1].taskId}`);
    expect(gh.role).toBe('github');
    expect((await api('GET', `/tasks/${gh.parentId}`)).role).toBe('aiops');
    // The stub model proposes no low-risk fix: the run ends with the report, no fix and no check.
    let fin = run; for (let i = 0; i < 200 && fin.status === 'running'; i++) { await new Promise((x) => setTimeout(x, 100)); fin = await api('GET', `/loops/${run.id}`); }
    expect(fin.status).toBe('done');
    // The stub model lists no features and no low-risk fixes: no specification, fix or check — Explore still decides.
    expect(fin.steps.map((x: any) => [x.id, x.status])).toEqual([['usage', 'skipped'], ['signals', 'done'], ['analyze', 'skipped'], ['research', 'done'], ['prioritise', 'done'], ['specify', 'skipped'], ['decide', 'done'], ['repair', 'skipped'], ['verify', 'skipped'], ['report', 'done']]);
    // Every Explore sub-agent's task and Explore's decision sit under Explore's task, which finished with the run.
    const lead = await api('GET', `/tasks/${(await api('GET', `/tasks/${fin.steps.find((x: any) => x.id === 'research').taskId}`)).parentId}`);
    expect(lead).toMatchObject({ role: 'explore', status: 'done' });
    for (const id of ['research', 'prioritise', 'decide']) expect((await api('GET', `/tasks/${fin.steps.find((x: any) => x.id === id).taskId}`)).parentId).toBe(lead.id);
    expect((await api('GET', `/tasks/${fin.steps.at(-1).taskId}`)).parentId).toBe(gh.parentId);
    const list = await api('GET', '/tasks?view=compact');
    expect(list.find((t: any) => t.id === gh.id).parentId).toBe(gh.parentId);
    // The Product Owner's backlog is applied at once (a document, not code); without GitHub the report stays in chat.
    const po = await api('GET', `/tasks/${fin.steps[4].taskId}`);
    expect(po.status).toBe('done');
    expect(po.evidence.filesChanged.every((f: string) => f === 'docs/BACKLOG.md')).toBe(true);
    expect(fin.steps.at(-1).summary).toBe('Reported in chat');
    expect((await api('GET', `/tasks/${fin.steps.at(-1).taskId}`)).role).toBe('github');
  });

  it('Connections → Browser: verified with the browser program, then the Researcher (only) gets web_search and read_page', async () => {
    const bad = await api('POST', '/apps/browser/connect', { grantedPerms: ['read'], credentials: { path: '/nope/chrome' } });
    expect(JSON.stringify(bad)).toMatch(/was not found/);
    const dir = tmp('koy-fake-browser-'); const win = process.platform === 'win32'; const bin = path.join(dir, win ? 'chrome.cmd' : 'chrome');
    fs.writeFileSync(bin, win ? '@echo Google Chrome 130.0.6723.91\r\n' : '#!/bin/sh\necho "Google Chrome 130.0.6723.91"\n', { mode: 0o755 });
    const app = await api('POST', '/apps/browser/connect', { grantedPerms: ['read'], credentials: { path: bin } });
    expect(app).toMatchObject({ key: 'browser', connected: true, account: 'Google Chrome 130.0.6723.91' });
    const rt = srv.ctx.projects.all().find((p) => p.id === pid)!;
    const system = (role: string) => (rt.tasks.runner as any).system({ role, access: { filesystem: 'read', shell: [], network: 'denied', mcpTools: [] } }) as string;
    expect(system('research')).toMatch(/web_search .*\n- read_page/);
    expect(system('analytics')).not.toMatch(/web_search|read_page/);
    await api('DELETE', '/apps/browser?confirm=true');
    expect(system('research')).not.toMatch(/web_search/);
  });

  it('from the afliz CLI, Analytics collects usage too; the Analytics agent refuses the app', async () => {
    await api('PATCH', '/settings', { telemetryConsent: true });
    const cli = async (m: string, u: string, b?: unknown): Promise<any> => (await fetch(`${srv.url}/api/v1${u}`, { method: m, headers: { authorization: 'Bearer t', 'content-type': 'application/json', 'x-koy-project-id': pid, 'x-koy-client': 'cli' }, body: b ? JSON.stringify(b) : undefined })).json();
    for (const r of await api('GET', '/loops')) if (['running', 'awaiting-input'].includes(r.status)) await api('POST', `/loops/${r.id}/cancel`);
    const run = await cli('POST', '/loops', { loop: 'improve', goal: '', options: { github: 'off' } });
    expect(run.options.via).toBe('cli');
    expect(run.steps[0]).toMatchObject({ status: 'done', summary: expect.stringMatching(/^USAGE \(this computer/) });
    expect((await api('GET', `/tasks/${run.steps[0].taskId}`)).role).toBe('analytics');
    await api('POST', `/loops/${run.id}/cancel`);
    // An Analytics task: refused from the app, accepted from the CLI.
    expect((await api('POST', '/tasks', { goal: 'Look at clicks', role: 'analytics', draft: true })).error.code).toBe('CLI_ONLY');
    expect((await cli('POST', '/tasks', { goal: 'Look at clicks', role: 'analytics', draft: true })).role).toBe('analytics');
    await api('PATCH', '/settings', { telemetryConsent: false });
  });

  it('removing Explore takes its sub-agents with it; adding a sub-agent brings its parent', async () => {
    await api('PUT', '/agents/library/explore/enabled', { enabled: false });
    let keys = (await api('GET', '/agents')).map((a: any) => a.key);
    expect(keys.filter((k: string) => ['explore', 'analytics', 'research', 'po', 'ba'].includes(k))).toEqual([]);
    expect(keys).toContain('github');
    await api('PUT', '/agents/library/ba/enabled', { enabled: true });
    keys = (await api('GET', '/agents')).map((a: any) => a.key);
    expect(keys).toEqual(expect.arrayContaining(['explore', 'ba']));
    expect(keys.indexOf('ba')).toBe(keys.indexOf('explore') + 1);
  });

  it('runs on a koy.yaml schedule once one is set, once per slot', async () => {
    for (const r of await api('GET', '/loops')) if (['running', 'awaiting-input'].includes(r.status)) await api('POST', `/loops/${r.id}/cancel`);
    const loops = srv.ctx.projects.all().find((p) => p.id === pid)!.loops;
    expect(loops.schedules()).toEqual([{ loop: 'improve', schedule: '0 8 * * *', options: { 'auto-merge': 'off' } }]);
    const day = new Date(); day.setHours(7, 0, 0, 0);
    expect(await loops.tick(day)).toEqual([]); // first sight: starts counting
    const next = new Date(day.getTime() + 2 * 3_600_000);
    const started = await loops.tick(next);
    expect(started).toHaveLength(1);
    expect((await api('GET', `/loops/${started[0]}`)).options['auto-merge']).toBe('off');
    expect(await loops.tick(next)).toEqual([]);
  });
});

describe('without the Afliz signature', () => {
  it('the Researcher, Analytics and the Browser connector are not there, and their work is refused', async () => {
    process.env.AFLIZ_SIGNATURE = '';
    const srv2 = await startServer({ dataDir: tmp('koy-unsigned-'), port: 0, token: 't', stubLlm: true });
    try {
      const repo2 = tmp('koy-unsigned-repo-'); execSync('git init -q -b main && git config user.email t@t && git config user.name t && git commit -q --allow-empty -m init', { cwd: repo2 });
      const call = async (m: string, u: string, b?: unknown, p = '', h: Record<string, string> = {}): Promise<any> => (await fetch(`${srv2.url}/api/v1${u}`, { method: m, headers: { authorization: 'Bearer t', 'content-type': 'application/json', ...(p ? { 'x-koy-project-id': p } : {}), ...h }, body: b ? JSON.stringify(b) : undefined })).json();
      const p2 = (await call('POST', '/projects/open', { path: repo2, isNew: true })).project.id;
      await call('POST', '/trust/accept', { mode: 'trust-defaults' }, p2);
      expect((await call('GET', '/agents/library', undefined, p2)).agents.map((a: any) => a.key)).not.toEqual(expect.arrayContaining(['research']));
      expect((await call('PUT', '/agents/library/research/enabled', { enabled: true }, p2)).error.code).toBe('NOT_FOUND');
      for (const role of ['research', 'analytics']) expect((await call('POST', '/tasks', { goal: 'Look into what users click most', role, draft: true }, p2, { 'x-koy-client': 'cli' })).error.code).toBe('AFLIZ_SIGNATURE_REQUIRED');
      expect((await call('GET', '/apps')).map((a: any) => a.key)).not.toContain('browser');
      expect((await call('GET', '/analytics/summary', undefined, '', { 'x-koy-client': 'cli' })).error.code).toBe('AFLIZ_SIGNATURE_REQUIRED');
      await call('PATCH', '/settings', { telemetryConsent: true });
      // With consent, usage is accepted for KOY's usage service (Google Analytics) — but never kept on this device.
      expect(await call('POST', '/analytics/events', { events: [{ target: 'Tasks' }] })).toEqual({ accepted: 1 });
      expect((await call('GET', '/analytics/events', undefined, '', { 'x-koy-client': 'cli' })).error.code).toBe('AFLIZ_SIGNATURE_REQUIRED');
      // /improve is the sub-agents' work: KOY Pro. With a Pro licence it runs; the Afliz-only steps are skipped.
      const locked = await call('POST', '/loops', { loop: 'improve', goal: '', options: { github: 'off' } }, p2);
      if (!COMMUNITY) expect(locked.error).toMatchObject({ code: 'PLAN_REQUIRED', details: { feature: 'subagents' } });
      srv2.ctx.secrets.set('account:license', license());
      const run = await call('POST', '/loops', { loop: 'improve', goal: '', options: { github: 'off' } }, p2);
      expect(run.steps.find((s: any) => s.id === 'research')).toBeTruthy();
      await new Promise((r) => setTimeout(r, 300));
      const now = await call('GET', `/loops/${run.id}`, undefined, p2);
      expect(now.steps.find((s: any) => s.id === 'research')).toMatchObject({ status: 'skipped', summary: expect.stringMatching(/Afliz signature/) });
      await call('POST', `/loops/${run.id}/cancel`, undefined, p2);
    } finally { await srv2.close(); }
  });
});
