import { describe, it, expect, beforeAll, afterAll } from 'vitest';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import http from 'node:http';
import { execSync } from 'node:child_process';
import type { AddressInfo } from 'node:net';
import { startServer, type RunningServer } from '../gateway';

/** A fake Atlassian: OAuth (authorize, token with rotating refresh tokens), accessible-resources, /me and the Jira API. */
const issues: Record<string, { summary: string; status: string; category: string; description?: any }> = {
  'KOY-1': { summary: 'Add a multiply(a, b) function to src/math.js', status: 'To Do', category: 'new', description: { type: 'doc', content: [{ type: 'paragraph', content: [{ type: 'text', text: 'Return a * b, with tests.' }] }] } },
  'KOY-2': { summary: 'Document the math module in README.md', status: 'To Do', category: 'new' },
};
const STATUS = { new: ['11', 'To Do'], indeterminate: ['21', 'In Progress'], done: ['31', 'Done'] } as Record<string, [string, string]>;
const tokens: any[] = []; const comments: { key: string; body: any }[] = []; let refreshN = 0;
let fake: http.Server; let base = ''; let srv: RunningServer; let pid = '';

beforeAll(async () => {
  fake = http.createServer((req, res) => {
    let b = ''; req.on('data', (c) => (b += c)); req.on('end', () => {
      const u = new URL(req.url!, 'http://x'); const json = (x: unknown, s = 200) => { res.writeHead(s, { 'content-type': 'application/json' }); res.end(JSON.stringify(x)); };
      const body = b ? JSON.parse(b) : {};
      if (u.pathname === '/auth/oauth/token') {
        tokens.push(body);
        if (body.client_secret !== 'jira-secret-0123456789') return json({ error: 'invalid_client' }, 401);
        return json({ access_token: `jira-access-${++refreshN}-abcdefghij`, refresh_token: `jira-refresh-${refreshN}-abcdefghij`, expires_in: 3600 });
      }
      if (req.headers.authorization !== `Bearer jira-access-${refreshN}-abcdefghij`) return json({ message: 'unauthorized' }, 401);
      if (u.pathname === '/api/oauth/token/accessible-resources') return json([{ id: 'cloud-1', url: 'https://acme.atlassian.net', name: 'acme', scopes: ['read:jira-work', 'write:jira-work'] }]);
      if (u.pathname === '/api/me') return json({ email: 'dev@acme.test', name: 'Dev' });
      const api = '/api/ex/jira/cloud-1/rest/api/3';
      const view = (key: string) => ({ key, fields: { summary: issues[key]!.summary, description: issues[key]!.description ?? null, issuetype: { name: 'Task' }, status: { name: issues[key]!.status, statusCategory: { key: issues[key]!.category } } } });
      if (u.pathname === `${api}/search/jql`) return json({ issues: Object.keys(issues).filter((k) => issues[k]!.category !== 'done').map(view) });
      const m = new RegExp(`^${api}/issue/([A-Z]+-\\d+)(/transitions|/comment)?$`).exec(u.pathname);
      if (m && !m[2]) return json(view(m[1]!));
      if (m && m[2] === '/transitions' && req.method === 'GET') return json({ transitions: Object.entries(STATUS).map(([cat, [id, name]]) => ({ id, name, to: { name, statusCategory: { key: cat } } })) });
      if (m && m[2] === '/transitions') { const [cat, [, name]] = Object.entries(STATUS).find(([, [id]]) => id === body.transition.id)!; Object.assign(issues[m[1]!]!, { category: cat, status: name }); res.writeHead(204); return res.end(); }
      if (m && m[2] === '/comment') { comments.push({ key: m[1]!, body: body.body }); return json({ id: '1' }); }
      json({ message: `unhandled ${u.pathname}` }, 404);
    });
  });
  base = await new Promise((r) => fake.listen(0, '127.0.0.1', () => r(`http://127.0.0.1:${(fake.address() as AddressInfo).port}`)));
  const repo = fs.mkdtempSync(path.join(os.tmpdir(), 'koy-jira-repo-'));
  fs.writeFileSync(path.join(repo, 'package.json'), JSON.stringify({ name: 'j', type: 'module', scripts: { test: 'node -e 1' } }));
  fs.mkdirSync(path.join(repo, 'src')); fs.writeFileSync(path.join(repo, 'src/math.js'), 'export const add = (a, b) => a + b;\n');
  execSync('git init -q -b main && git config user.email t@t && git config user.name t && git add -A && git commit -q -m init', { cwd: repo });
  srv = await startServer({ dataDir: fs.mkdtempSync(path.join(os.tmpdir(), 'koy-jira-')), port: 0, token: 't', stubLlm: true, runAgents: false,
    jiraEndpoints: { auth: `${base}/auth`, api: `${base}/api` }, jiraCallbackPort: 0 });
  pid = (await api('POST', '/projects/open', { path: repo, isNew: true })).json.project.id;
  await api('POST', '/trust/accept', { mode: 'trust-defaults' });
});
afterAll(async () => { await srv.close(); fake.close(); });

async function api(method: string, url: string, body?: unknown) {
  const r = await fetch(`${srv.url}/api/v1${url}`, { method, headers: { authorization: 'Bearer t', 'content-type': 'application/json', 'x-koy-project-id': pid }, body: body ? JSON.stringify(body) : undefined });
  const text = await r.text(); return { status: r.status, json: text ? JSON.parse(text) : null };
}
const until = async (fn: () => Promise<boolean> | boolean) => { for (let i = 0; i < 100; i++) { if (await fn()) return; await new Promise((r) => setTimeout(r, 50)); } throw new Error('timeout'); };

describe('Jira', () => {
  it('connects through the Atlassian sign-in page; the secret and tokens are never returned', async () => {
    expect((await api('POST', '/jira/sign-in')).json.error.code).toBe('JIRA_APP_MISSING');
    await api('PATCH', '/settings', { jiraClientId: 'jira-client-id' });
    await api('PUT', '/jira/client-secret', { clientSecret: 'jira-secret-0123456789' });
    const { url } = (await api('POST', '/jira/sign-in')).json;
    const q = new URL(url).searchParams;
    expect(url.startsWith(`${base}/auth/authorize?`)).toBe(true);
    expect(Object.fromEntries(q)).toMatchObject({ audience: 'api.atlassian.com', client_id: 'jira-client-id', response_type: 'code', prompt: 'consent' });
    expect(q.get('scope')).toContain('offline_access');
    // Atlassian sends the browser back to the local callback.
    const cb = await fetch(`${q.get('redirect_uri')}?code=auth-code&state=${q.get('state')}`);
    expect(await cb.text()).toContain('Connected to Jira (acme) as dev@acme.test');
    expect(tokens[0]).toMatchObject({ grant_type: 'authorization_code', code: 'auth-code', client_id: 'jira-client-id' });
    const st = (await api('GET', '/jira')).json;
    expect(st).toMatchObject({ connected: true, site: { name: 'acme' }, account: 'dev@acme.test' });
    expect(JSON.stringify(st)).not.toMatch(/jira-secret|jira-access|jira-refresh/);
    // The state is single-use.
    expect(await (await fetch(`${q.get('redirect_uri')}?code=again&state=${q.get('state')}`).catch(() => null))?.text() ?? 'closed').not.toContain('Connected');
  });

  it('pulls tickets as draft tasks (once), and statuses follow both ways', async () => {
    const r = (await api('POST', '/jira/pull')).json;
    expect(r.created.map((c: any) => c.key)).toEqual(['KOY-1', 'KOY-2']);
    expect((await api('POST', '/jira/pull')).json.created).toEqual([]); // each ticket once
    const tasks = (await api('GET', '/tasks')).json;
    const t1 = tasks.find((t: any) => t.goal.startsWith('KOY-1:')); const t2 = tasks.find((t: any) => t.goal.startsWith('KOY-2:'));
    expect(t1).toMatchObject({ status: 'drafted', role: 'implement' });
    expect(t1.context).toContain('https://acme.atlassian.net/browse/KOY-1'); expect(t1.context).toContain('Return a * b, with tests.');

    // KOY → Jira: launching the task moves the ticket to In Progress.
    await api('POST', `/tasks/${t1.id}/launch`);
    await until(() => issues['KOY-1']!.category === 'indeterminate');
    expect(issues['KOY-1']!.status).toBe('In Progress');

    // Jira → KOY: moving a ticket to In Progress starts its draft; closing it cancels the unfinished task.
    Object.assign(issues['KOY-2']!, { category: 'indeterminate', status: 'In Progress' });
    await api('POST', '/jira/pull');
    expect(['queued', 'running']).toContain((await api('GET', `/tasks/${t2.id}`)).json.status); // launched
    Object.assign(issues['KOY-2']!, { category: 'done', status: 'Done' });
    await api('POST', '/jira/pull');
    expect((await api('GET', `/tasks/${t2.id}`)).json.status).toBe('cancelled');
    expect((await api('GET', `/tasks/${t2.id}/events`)).json.map((e: any) => e.text).join('\n')).toMatch(/KOY-2 was closed in Jira/);

    // Chat: /jira lists the links.
    const s = (await api('POST', '/chat/sessions', {})).json;
    const reply = (await api('POST', `/chat/sessions/${s.id}/messages`, { text: '/jira' })).json.session.messages.at(-1).text;
    expect(reply).toMatch(/Jira: \*\*acme\*\* as dev@acme\.test/); expect(reply).toContain('**KOY-1** ↔');
  });

  it('disconnects', async () => {
    await api('POST', '/jira/sign-out');
    expect((await api('GET', '/jira')).json.connected).toBe(false);
    expect((await api('POST', '/jira/pull')).json.error.code).toBe('JIRA_NOT_CONNECTED');
  });
});
