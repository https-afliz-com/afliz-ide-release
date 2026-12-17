import { describe, it, expect, beforeAll, afterAll } from 'vitest';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import http from 'node:http';
import { execSync } from 'node:child_process';
import type { AddressInfo } from 'node:net';
import { COMMUNITY, startServer, type RunningServer } from '../gateway';
import { SHELL_APP } from './helpers';

/** A fake GitHub (issues, comments, Actions logs, the releases repository's issues). */
const issues: any[] = []; const comments: any[] = []; const releaseIssues: any[] = [];
const patched: { path: string; body: any }[] = []; let ciConclusion = 'success';
let fake: http.Server; let base = ''; let srv: RunningServer; let pid = '';

beforeAll(async () => {
  fake = http.createServer((req, res) => {
    let b = ''; req.on('data', (c) => (b += c)); req.on('end', () => {
      const u0 = new URL(req.url!, 'http://x'); const u = { pathname: decodeURIComponent(u0.pathname), searchParams: u0.searchParams }; const json = (x: unknown, s = 200) => { res.writeHead(s, { 'content-type': 'application/json' }); res.end(JSON.stringify(x)); };
      const body = (() => { try { return JSON.parse(b); } catch { return Object.fromEntries(new URLSearchParams(b)); } })();
      // GitHub
      if (u.pathname === '/gh/repos/https-afliz-com/koy-ide-releases/issues' && req.method === 'POST') { const i = { number: 1 + releaseIssues.length, html_url: `https://github.com/https-afliz-com/koy-ide-releases/issues/${1 + releaseIssues.length}`, ...body }; releaseIssues.push(i); return json(i); }
      if (u.pathname.startsWith('/gh/repos/https-afliz-com/koy-ide-releases/labels')) return json({});
      if (u.pathname === '/gh/user') return json({ login: 'anh', name: 'Anh', avatar_url: 'x' });
      if (u.pathname === '/gh/repos/o/r/issues' && req.method === 'POST') { const i = { number: 100 + issues.length, html_url: `https://github.com/o/r/issues/${100 + issues.length}`, ...body }; issues.push(i); return json(i); }
      if (u.pathname === '/gh/repos/o/r/issues/5' && req.method === 'GET') return json({ number: 5, title: 'CI: e2e teardown timeout', state: 'open', labels: [{ name: 'ci' }], html_url: 'https://github.com/o/r/issues/5',
        body: '<!-- koy-ci:x -->\n**Failed** in [Release](https://github.com/o/r/actions/runs/9) · job [Verify](https://github.com/o/r/actions/runs/9/job/77)' });
      if (u.pathname === '/gh/repos/o/r/issues/5/comments' && req.method === 'POST') { comments.push(body); return json({}); }
      if (u.pathname === '/gh/repos/o/r/issues/5/comments') return json([]);
      if (u.pathname === '/gh/repos/o/r/actions/jobs/77/logs') { res.writeHead(200); return res.end('step 1\n##[error]Tearing down "app" exceeded the test timeout\n  at fixtures.ts:20 ghp_0123456789abcdefghijABCDEFGHIJ012345'); }
      if (u.pathname.startsWith('/gh/repos/o/r/labels')) return json({});
      // Closing / labelling issues, CI on a commit, Dependabot alerts.
      if (req.method === 'PATCH' && /^\/gh\/repos\/o\/r\/(issues|dependabot\/alerts)\/\d+$/.test(u.pathname)) { patched.push({ path: u.pathname, body }); return json({}); }
      if (/^\/gh\/repos\/o\/r\/issues\/\d+\/labels$/.test(u.pathname)) return json([]);
      if (u.pathname === '/gh/repos/o/r/issues/6' && req.method === 'GET') return json({ number: 6, title: 'CI: runner out of disk', state: 'open', labels: [{ name: 'ci' }], html_url: 'https://github.com/o/r/issues/6', body: 'The macOS runner ran out of disk space.' });
      if (/^\/gh\/repos\/o\/r\/issues\/6\/comments$/.test(u.pathname)) { if (req.method === 'POST') comments.push(body); return json([]); }
      if (/^\/gh\/repos\/o\/r\/commits\/\w+\/check-runs$/.test(u.pathname)) return json({ check_runs: [{ status: 'completed', conclusion: ciConclusion }, { status: 'completed', conclusion: 'skipped' }] });
      if (u.pathname === '/gh/repos/o/r/dependabot/alerts') return json([
        { number: 1, dependency: { package: { name: 'lodash', ecosystem: 'npm' }, manifest_path: 'package-lock.json' }, security_advisory: { severity: 'high', summary: 'Prototype pollution' }, security_vulnerability: { first_patched_version: { identifier: '4.17.21' } } },
        { number: 2, dependency: { package: { name: 'minimist', ecosystem: 'npm' } }, security_advisory: { severity: 'low', summary: 'Minor' }, security_vulnerability: { first_patched_version: { identifier: '1.2.6' } } },
        { number: 3, dependency: { package: { name: 'left-pad', ecosystem: 'npm' } }, security_advisory: { severity: 'critical', summary: 'No fix yet' }, security_vulnerability: { first_patched_version: null } },
      ]);
      json({ message: `unhandled ${u.pathname}` }, 404);
    });
  });
  base = await new Promise((r) => fake.listen(0, '127.0.0.1', () => r(`http://127.0.0.1:${(fake.address() as AddressInfo).port}`)));
  const repo = fs.mkdtempSync(path.join(os.tmpdir(), 'koy-integ-repo-'));
  execSync('git init -q -b main && git config user.email t@t && git config user.name t', { cwd: repo });
  fs.mkdirSync(path.join(repo, 'src')); fs.writeFileSync(path.join(repo, 'src/a.ts'), 'export const a = 1;\n'); fs.writeFileSync(path.join(repo, '.gitignore'), '.koy\n');
  execSync('git add -A && git commit -q -m init', { cwd: repo });
  srv = await startServer({ dataDir: fs.mkdtempSync(path.join(os.tmpdir(), 'koy-integ-')), port: 0, token: 't', stubLlm: true, version: '9.9.9',
    githubEndpoints: { web: `${base}/gh`, api: `${base}/gh` } });
  // The stub model's verify step reports PASS (like a real tester-2 would after a good fix).
  const run = srv.ctx.models.run.bind(srv.ctx.models);
  srv.ctx.models.run = async (id, input, meta) => {
    const r = await run(id, input, meta);
    return /· Verify/.test(input.messages[0]?.content ?? '') && /"tool":"finish"/.test(r.text) ? { ...r, text: JSON.stringify({ tool: 'finish', args: { summary: 'VERDICT: PASS — teardown finishes' } }) } : r;
  };
  pid = (await api('POST', '/projects/open', { path: repo, isNew: true })).json.project.id;
  await api('POST', '/trust/accept', { mode: 'trust-defaults' });
  await api('POST', `/apps/${SHELL_APP}/connect`, { grantedPerms: ['exec', 'fs'] });
});
afterAll(async () => { await srv.close(); fake.close(); });

async function api(method: string, url: string, body?: unknown) {
  const r = await fetch(`${srv.url}${url.startsWith('/oauth') ? '' : '/api/v1'}${url}`, { method, headers: { authorization: 'Bearer t', 'content-type': 'application/json', 'x-koy-project-id': pid }, body: body ? JSON.stringify(body) : undefined });
  const text = await r.text(); try { return { status: r.status, json: JSON.parse(text) }; } catch { return { status: r.status, json: text as any }; }
}

describe('Feedback never goes to GitHub', () => {
  it('needs KOY ID — signed in to GitHub or not, nothing is filed in a public repository', async () => {
    await api('POST', '/github/auth/token', { token: 'ghu_testtoken0123456789' });
    await api('PATCH', '/settings', { issuesRepo: 'o/r' }); // troubleshooting issues (below)
    // the community edition keeps feedback with the project (no KOY ID there)
    if (!COMMUNITY) expect((await api('POST', '/feedback', { text: 'Please add support for dark mode in the terminal' })).json.error.code).toBe('FEEDBACK_SIGN_IN');
    expect(releaseIssues).toEqual([]);
    // Google sign-in and the Google feedback sheet are gone.
    expect((await api('POST', '/integrations/google/sign-in')).status).toBe(404);
  });
});

describe('/troubleshoot: the agents collect, analyze and fix a GitHub issue', () => {
  it('collects the issue and its CI job log (secrets scrubbed), runs the agents, comments the result on the issue', async () => {
    const s = (await api('POST', '/chat/sessions', {})).json;
    const r = (await api('POST', `/chat/sessions/${s.id}/messages`, { text: '/troubleshoot 5' })).json;
    if (!/Started/.test(r.session.messages.at(-1).text)) throw new Error(r.session.messages.at(-1).text);
    const id = /Started \*\*(L-\d+)\*\*/.exec(r.session.messages.at(-1).text)![1]!;
    const get = async () => (await api('GET', `/loops/${id}`)).json;
    for (let i = 0; i < 150; i++) {
      const run = await get(); if (!['running'].includes(run.status)) break;
      for (const st of run.steps.filter((x: any) => x.status === 'waiting' && x.taskId)) {
        const t = (await api('GET', `/tasks/${st.taskId}`)).json;
        if (t.status === 'awaiting-approval') await api('POST', `/tasks/${t.id}/approve`);
        for (const cs of (await api('GET', `/changesets?taskId=${t.id}`)).json.filter((c: any) => !['applied', 'rejected'].includes(c.status))) {
          for (const f of cs.files) await api('POST', `/changesets/${cs.id}/review-file`, { path: f.path });
          await api('POST', `/changesets/${cs.id}/approve`, { stepUp: true });
        }
      }
      await new Promise((res) => setTimeout(res, 100));
    }
    const run = await get();
    expect(run.goal).toBe('o/r#5: CI: e2e teardown timeout');
    expect(run.steps[0]).toMatchObject({ id: 'collect', status: 'done' });
    expect(run.steps[0].summary).toContain('Tearing down "app" exceeded'); expect(run.steps[0].summary).not.toContain('ghp_0123');
    const locate = (await api('GET', `/tasks/${run.steps[1].taskId}`)).json;
    expect(locate.context).toContain('CI job 77 log');
    if (run.steps.at(-1).status !== 'done') throw new Error(JSON.stringify({ status: run.status, message: run.message, steps: run.steps.map((x: any) => [x.id, x.status, (x.summary ?? '').slice(0, 80)]) }));
    expect(run.steps.at(-1)).toMatchObject({ id: 'report', status: 'done' });
    expect(comments.at(-1).body).toContain(`KOY IDE 2 troubleshooting (${id})`);
  }, 30_000);
});

describe('troubleshooting closes what it fixed and waives what it should', () => {
  const runLoop = async (text: string, approve = true) => {
    const s = (await api('POST', '/chat/sessions', {})).json;
    const r = (await api('POST', `/chat/sessions/${s.id}/messages`, { text })).json;
    const id = /Started \*\*(L-\d+)\*\*/.exec(r.session.messages.at(-1).text)![1]!;
    for (let i = 0; i < 150; i++) {
      const run = (await api('GET', `/loops/${id}`)).json; if (run.status !== 'running') return run;
      for (const st of run.steps.filter((x: any) => x.status === 'waiting' && x.taskId && approve)) {
        const t = (await api('GET', `/tasks/${st.taskId}`)).json;
        for (const cs of (await api('GET', `/changesets?taskId=${t.id}`)).json.filter((c: any) => !['approved', 'committed', 'rejected'].includes(c.status))) {
          for (const f of cs.files) await api('POST', `/changesets/${cs.id}/review-file`, { path: f.path });
          await api('POST', `/changesets/${cs.id}/approve`, { stepUp: true });
        }
        if ((await api('GET', `/tasks/${t.id}`)).json.status === 'awaiting-approval') await api('POST', `/tasks/${t.id}/approve`);
      }
      await new Promise((res) => setTimeout(res, 100));
    }
    return (await api('GET', `/loops/${id}`)).json;
  };

  it('the fix commit says "Fixes #5", and the issue closes once CI passes on it', async () => {
    const root = srv.ctx.projects.get(pid).root;
    expect(execSync('git log -5 --format=%B', { cwd: root, encoding: 'utf8' })).toContain('Fixes #5');
    expect((await api('GET', '/loops')).json.some((x: any) => x.options.issue === '5' && x.status === 'done')).toBe(true);
    ciConclusion = 'failure';
    expect(await srv.ctx.issues.closeVerified()).toEqual([]); // CI failed → stays open, noted once
    expect(comments.at(-1).body).toMatch(/CI failed on the fix/);
    ciConclusion = 'success';
    expect(await srv.ctx.issues.closeVerified()).toEqual(['o/r#5']);
    expect(patched.find((p) => p.path === '/gh/repos/o/r/issues/5')!.body).toEqual({ state: 'closed', state_reason: 'completed' });
    expect(await srv.ctx.issues.closeVerified()).toEqual([]); // only once
    expect((await api('GET', '/loops')).json.find((x: any) => x.options.issue === '5').options).toMatchObject({ fixCommit: expect.stringMatching(/^[0-9a-f]{40}$/), closed: 'ci-passed' });
  }, 30_000);

  it('the Troubleshooter can waive an issue that is not a code problem: closed as not planned, labelled koy-waived', async () => {
    const run = srv.ctx.models.run.bind(srv.ctx.models);
    srv.ctx.models.run = async (id, input, meta) => (/^ROLE: troubleshoot/m.test(String(input.messages[0]?.content))
      ? { text: JSON.stringify({ tool: 'finish', args: { summary: 'WAIVE: the CI runner ran out of disk — infrastructure, not this code' } }), inputTokens: 1, outputTokens: 1 } : run(id, input, meta));
    try {
      const r = await runLoop('/troubleshoot 6');
      expect(r.status).toBe('done');
      expect(r.steps.find((x: any) => x.id === 'repair').status).toBe('done'); // the Troubleshooter waived it
      expect(r.steps.find((x: any) => x.id === 'verify').status).toBe('skipped');
      expect(patched.find((p) => p.path === '/gh/repos/o/r/issues/6')!.body).toEqual({ state: 'closed', state_reason: 'not_planned' });
      expect(comments.at(-1).body).toMatch(/Waived:\*\* the CI runner ran out of disk/);
    } finally { srv.ctx.models.run = run; }
  }, 30_000);

  it('/troubleshoot security: fixable alerts go to the agents, low and unfixable ones are waived', async () => {
    const s = (await api('POST', '/chat/sessions', {})).json;
    const r = (await api('POST', `/chat/sessions/${s.id}/messages`, { text: '/troubleshoot security' })).json;
    const id = /Started \*\*(L-\d+)\*\*/.exec(r.session.messages.at(-1).text)![1]!;
    let run: any; for (let i = 0; i < 100; i++) { run = (await api('GET', `/loops/${id}`)).json; if (run.steps[1].taskId || run.status !== 'running') break; await new Promise((x) => setTimeout(x, 100)); }
    expect(run.goal).toBe('Upgrade vulnerable dependencies: lodash → 4.17.21');
    expect(run.steps[0].summary).toMatch(/SECURITY SCAN — 1 to fix, 2 to waive/);
    const dismissed = patched.filter((p) => p.path.includes('dependabot/alerts'));
    expect(dismissed.map((p) => p.path)).toEqual(['/gh/repos/o/r/dependabot/alerts/2', '/gh/repos/o/r/dependabot/alerts/3']);
    expect(dismissed[1]!.body).toMatchObject({ state: 'dismissed', dismissed_reason: 'tolerable_risk', dismissed_comment: expect.stringMatching(/no patched version/) });
    await api('POST', `/loops/${id}/cancel`);
  }, 30_000);
});
