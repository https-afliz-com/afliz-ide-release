import { describe, it, expect, beforeAll, afterAll } from 'vitest';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import http from 'node:http';
import { execSync } from 'node:child_process';
import type { AddressInfo } from 'node:net';
import { startServer, type RunningServer } from '../gateway';

// The weekly GitHub report against a fake GitHub: a free organization's private repository, where code and secret
// scanning, billing and the 2FA filter are refused. Mail goes to the sandbox mailbox (mail/outbox.json).
const DAY = 86_400_000;
const monday = (() => { const d = new Date(); d.setHours(0, 0, 0, 0); d.setDate(d.getDate() - ((d.getDay() + 6) % 7)); return d.getTime(); })();
const start = monday - 7 * DAY;
const iso = (t: number) => new Date(t).toISOString();

let fake: http.Server; let base = ''; let srv: RunningServer; let pid = ''; let dataDir = '';
const asked: string[] = [];
const call = async (m: string, u: string, b?: unknown) => {
  const r = await fetch(`${srv.url}/api/v1${u}`, { method: m, headers: { authorization: 'Bearer t', 'content-type': 'application/json', 'x-koy-project-id': pid }, body: b ? JSON.stringify(b) : undefined });
  const text = await r.text(); return { status: r.status, json: text ? JSON.parse(text) : null };
};
const say = async (sid: string, text: string) => { const j = (await call('POST', `/chat/sessions/${sid}/messages`, { text })).json; return { text: j.session.messages.at(-1).text as string, effects: (j.effects ?? []) as any[] }; };

beforeAll(async () => {
  fake = http.createServer((req, res) => {
    const u = new URL(req.url!, 'http://x'); asked.push(`${u.pathname}${u.search}`);
    const json = (x: unknown, s = 200) => { res.writeHead(s, { 'content-type': 'application/json' }); res.end(JSON.stringify(x)); };
    const p = u.pathname;
    if (p === '/gh/user') return json({ login: 'anh', name: 'Anh', avatar_url: 'x' });
    if (p === '/gh/repos/o/r') return json({ full_name: 'o/r', private: true, open_issues_count: 4, owner: { login: 'o', type: 'Organization' } });
    if (p === '/gh/repos/o/r/issues') return json(u.searchParams.get('page') === '1' ? [
      { number: 1, title: 'Crash', created_at: iso(start + DAY), closed_at: iso(start + 2 * DAY), state: 'closed', state_reason: 'completed', assignees: [] },
      { number: 2, title: 'Popular', created_at: iso(start + 2 * DAY), state: 'open', assignees: [], reactions: { '+1': 9 }, html_url: 'https://github.com/o/r/issues/2' },
      { number: 3, title: 'Dup', created_at: iso(start + 3 * DAY), closed_at: iso(start + 3 * DAY), state: 'closed', state_reason: 'duplicate', assignees: [] },
      { number: 4, pull_request: { merged_at: iso(start + 4 * DAY) } },
    ] : []);
    if (p === '/gh/repos/o/r/pulls') return json([
      { number: 4, updated_at: iso(monday - 20 * DAY), draft: false, html_url: 'https://github.com/o/r/pull/4' },
      { number: 5, updated_at: iso(monday - DAY), draft: true },
    ]);
    if (p === '/gh/repos/o/r/commits') return json([{ author: { login: 'anh' } }, { author: { login: 'anh' } }, { author: { login: 'minh' } }]);
    if (p === '/gh/repos/o/r/dependabot/alerts') return json([
      { state: 'open', created_at: iso(start + DAY), security_advisory: { severity: 'critical' }, security_vulnerability: { first_patched_version: null }, dependency: { package: { name: 'left-pad' } }, html_url: 'https://github.com/o/r/security/dependabot/1' },
    ]);
    if (p.endsWith('/code-scanning/alerts')) return json({ message: 'Advanced Security must be enabled' }, 403);
    if (p.endsWith('/secret-scanning/alerts')) return json({ message: 'Not Found' }, 404);
    if (p === '/gh/organizations/o/settings/billing/usage') return json({ message: 'Must be an organization owner' }, 403);
    if (p === '/gh/orgs/o/members') return u.searchParams.get('filter') ? json({ message: 'owners only' }, 403) : json([{ login: 'anh' }, { login: 'minh' }]);
    json({ message: `unhandled ${p}` }, 404);
  });
  base = await new Promise((r) => fake.listen(0, '127.0.0.1', () => r(`http://127.0.0.1:${(fake.address() as AddressInfo).port}`)));
  const repo = fs.mkdtempSync(path.join(os.tmpdir(), 'koy-ghreport-repo-'));
  execSync('git init -q -b main && git config user.email t@t && git config user.name t && git remote add origin https://github.com/o/r.git && git commit -q --allow-empty -m init', { cwd: repo });
  dataDir = fs.mkdtempSync(path.join(os.tmpdir(), 'koy-ghreport-'));
  srv = await startServer({ dataDir, port: 0, token: 't', stubLlm: true, mailDriver: 'file', githubEndpoints: { web: `${base}/gh`, api: `${base}/gh` } });
  pid = (await call('POST', '/projects/open', { path: repo, isNew: true })).json.project.id;
  await call('POST', '/trust/accept', { mode: 'trust-defaults' });
  await call('POST', '/github/auth/token', { token: 'ghu_testtoken0123456789' });
});
afterAll(async () => { await srv.close(); fake.close(); });

describe('Weekly GitHub report', () => {
  it('builds last week from GitHub: counts, charts, links, and plan limits read as limits', async () => {
    const r = await call('GET', '/github/report');
    expect(r.status).toBe(200);
    const w = r.json.report;
    expect(w).toMatchObject({ repo: 'o/r', org: 'o', openIssues: 2, openPrs: 2, stalePrs: 1, draftPrs: 1, commitsTotal: 3, alertsFixed: 0 });
    expect(w.opened.at(-1)).toBe(3);
    expect(w.merged.at(-1)).toBe(1);
    expect(w.flow).toEqual({ newIssues: 3, newAlerts: 1, fixed: 1, assigned: 0, needsOwner: 2, noise: 1 });
    expect(w.codeScanning).toEqual({ kind: 'notOnPlan' });
    expect(w.secretScanning).toEqual({ kind: 'notOnPlan' });
    expect(w.spendCents).toEqual({ kind: 'needsOwner' });
    expect(w.members).toEqual({ kind: 'count', value: 2 });
    expect(w.needs.map((n: any) => n.text)).toEqual(['left-pad (critical) has no fix yet', 'PR #4 has waited 20 days', 'Issue #2 has 9 👍 and no owner']);
    // Saved in KOY's data folder, not the repository.
    expect(r.json.path.startsWith(dataDir)).toBe(true);
    expect(fs.readFileSync(r.json.path, 'utf8')).toBe(r.json.html);
    expect(r.json.html).toContain(`href="${base}/gh/o/r/security/dependabot"`);
    expect(r.json.html).not.toMatch(/<script|<svg|<img/);
    // Read-only: every call to GitHub was a GET on the repository or the organization.
    expect(asked.every((a) => /^\/gh\/(user|repos\/o\/r|orgs\/o|organizations\/o)/.test(a))).toBe(true);
  });

  it('sends only after you confirm, to the addresses you set in KOY, with the HTML report', async () => {
    const sid = (await call('GET', '/chat/sessions')).json[0].id;
    const off = await say(sid, '/report github send');
    expect(off.text).toMatch(/Who should get it/);
    // The weekly email needs the mail app, and turning it on needs a confirmation.
    const m = await say(sid, '/report github weekly ana@example.com, ci@example.com');
    const effect = m.effects.find((e: any) => e.type === 'confirm');
    expect(effect).toMatchObject({ method: 'PUT', url: '/github/report/settings', body: { to: 'ana@example.com, ci@example.com', enabled: true, schedule: '0 8 * * 1' } });
    expect((await call('PUT', '/github/report/settings', { ...effect.body, confirm: false })).json.error.code).toBe('CONFIRMATION_REQUIRED');
    expect((await call('PUT', '/github/report/settings', { to: 'nope', enabled: true, confirm: true })).status).toBe(400);
    expect((await call('PUT', '/github/report/settings', effect.body)).json).toMatchObject({ to: 'ana@example.com, ci@example.com', enabled: true, schedule: '0 8 * * 1' });
    expect((await say(sid, '/report github status')).text).toMatch(/goes to ana@example.com, ci@example.com every Monday at 08:00/);

    expect((await call('POST', '/github/report/send', {})).json.error.code).toBe('CONFIRMATION_REQUIRED');
    expect((await call('POST', '/github/report/send', { confirm: true })).json.error.code).toBe('MAIL_NOT_CONNECTED');
    await call('POST', '/apps/mail/connect', { grantedPerms: ['send'] });
    const sent = await call('POST', '/github/report/send', { confirm: true });
    expect(sent.status).toBe(200);
    const outbox = JSON.parse(fs.readFileSync(path.join(dataDir, 'mail/outbox.json'), 'utf8'));
    const mail = outbox.at(-1);
    expect(mail).toMatchObject({ to: ['ana@example.com', 'ci@example.com'], subject: expect.stringMatching(/^Weekly GitHub report · o\/r · /) });
    expect(mail.body).toMatch(/Pull requests: 2 open \(1 stale\) · 1 merged this week/);
    expect(mail.html).toContain('Where this week’s work went');
    expect(fs.existsSync(mail.attachment)).toBe(true);

    expect((await say(sid, '/report github off')).text).toMatch(/is off/);
    expect((await call('GET', '/github/report/settings')).json.enabled).toBe(false);
  });

  it('/report github builds it in chat; /report alone is still the team report', async () => {
    const sid = (await call('GET', '/chat/sessions')).json[0].id;
    const m = await say(sid, '/report github');
    expect(m.text).toMatch(/^Weekly GitHub report · o\/r · /);
    expect(m.text).toMatch(/The full report \(charts and links\) is saved at/);
    expect(m.effects.find((e: any) => e.type === 'confirm')).toMatchObject({ url: '/github/report/send' });
    expect((await say(sid, '/report')).text).not.toMatch(/GitHub report/);
  });
});
