import { describe, it, expect, beforeAll, afterAll } from 'vitest';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import http from 'node:http';
import type { AddressInfo } from 'node:net';
import { execSync } from 'node:child_process';
import { startServer, type RunningServer } from '../gateway';

/** A fake GitHub (web + API) implementing just what KOY's sign-in uses. */
const grants: Record<string, any>[] = []; let tokenN = 0;
let fake: http.Server; let gh = ''; let bare = '';
let srv: RunningServer; let dataDir = '';
const api = async (m: string, u: string, b?: unknown) => {
  const r = await fetch(`${srv.url}/api/v1${u}`, { method: m, headers: { authorization: 'Bearer t', 'content-type': 'application/json' }, body: b ? JSON.stringify(b) : undefined });
  return { status: r.status, json: await r.json() as any };
};

beforeAll(async () => {
  fake = http.createServer((req, res) => {
    let body = ''; req.on('data', (c) => (body += c));
    req.on('end', () => {
      const json = (j: unknown, code = 200) => { res.writeHead(code, { 'content-type': 'application/json' }); res.end(JSON.stringify(j)); };
      if (req.url === '/app-manifests/ORGCODE/conversions' && req.method === 'POST')
        return json({ id: 43, slug: 'koy-acme-abc', name: 'KOY acme abc', client_id: 'Iv1.org', client_secret: 'app-secret', html_url: `${gh}/apps/koy-acme-abc`, owner: { login: 'acme', type: 'Organization' } }, 201);
      if (req.url === '/user/installations?per_page=100') return json({ installations: [{ id: 7, account: { login: 'acme', type: 'Organization' } }] });
      if (req.url === '/user/installations/7/repositories?per_page=100')
        return json({ repositories: [{ full_name: 'acme/web', owner: { login: 'acme', type: 'Organization' }, private: true, default_branch: 'main', html_url: `${gh}/acme/web`, permissions: { push: true } }] });
      if (req.url === '/repos/acme/web') return json({ full_name: 'acme/web', owner: { login: 'acme', type: 'Organization' }, private: true, default_branch: 'main', html_url: `${gh}/acme/web`, clone_url: `file://${bare}` });
      if (req.url === '/app-manifests/CODE1/conversions' && req.method === 'POST')
        return json({ id: 42, slug: 'koy-ide-abc', name: 'KOY IDE 2 abc', client_id: 'Iv1.fake', client_secret: 'app-secret', html_url: `${gh}/apps/koy-ide-abc` }, 201);
      if (req.url === '/login/oauth/access_token') {
        const g = JSON.parse(body); grants.push(g);
        if (g.client_secret !== 'app-secret') return json({ error: 'incorrect_client_credentials' });
        tokenN++;
        return json({ access_token: `ghu_${tokenN}`, expires_in: 28800, refresh_token: `ghr_${tokenN}`, token_type: 'bearer' });
      }
      if (req.url === '/user') return req.headers.authorization?.startsWith('Bearer ghu_') ? json({ login: 'octo', name: 'Octo Cat', avatar_url: 'https://x/a.png' }) : json({ message: 'Bad credentials' }, 401);
      json({ message: 'not found' }, 404);
    });
  });
  await new Promise<void>((r) => fake.listen(0, '127.0.0.1', () => { gh = `http://127.0.0.1:${(fake.address() as AddressInfo).port}`; r(); }));
  process.env.KOY_GITHUB_WEB = gh; process.env.KOY_GITHUB_API = gh;
  dataDir = fs.mkdtempSync(path.join(os.tmpdir(), 'koy-gh-'));
  // An existing organization repository (a local bare repo stands in for github.com/acme/web).
  const src = fs.mkdtempSync(path.join(os.tmpdir(), 'koy-gh-src-'));
  execSync('git init -q -b main && git config user.email t@t && git config user.name t && echo "# acme web" > README.md && git add -A && git commit -qm init', { cwd: src });
  bare = path.join(fs.mkdtempSync(path.join(os.tmpdir(), 'koy-gh-bare-')), 'web.git');
  execSync(`git clone -q --bare "${src}" "${bare}"`);
  srv = await startServer({ env: 'development', dataDir, port: 0, token: 't', stubLlm: true });
});
afterAll(async () => { await srv.close(); fake.close(); delete process.env.KOY_GITHUB_WEB; delete process.env.KOY_GITHUB_API; });

describe('Sign in with GitHub — first run (nothing configured)', () => {
  it('always opens something: the GitHub App setup page', async () => {
    expect((await api('GET', '/github/auth')).json).toMatchObject({ signInMode: 'setup', app: null, state: 'signed-out' });
    const b = (await api('POST', '/github/auth/begin')).json;
    expect(b.mode).toBe('setup');
    expect(b.url).toMatch(new RegExp(`^${srv.url}/oauth/github/manifest\\?state=`));

    // The local page auto-posts a manifest to GitHub's "create app" form.
    const page = await (await fetch(b.url)).text();
    expect(page).toContain(`action="${gh}/settings/apps/new?state=`);
    const manifest = JSON.parse(page.match(/name="manifest" value="([^"]+)"/)![1]!.replace(/&quot;/g, '"').replace(/&amp;/g, '&'));
    expect(manifest).toMatchObject({
      public: false, request_oauth_on_install: true,
      redirect_url: `${srv.url}/oauth/github/manifest/callback`, callback_urls: [`${srv.url}/oauth/github/callback`],
      default_permissions: { contents: 'write', metadata: 'read' },
    });

    // GitHub created the app → KOY stores its credentials and sends the window to the install page.
    const state = new URL(b.url).searchParams.get('state')!;
    const created = await fetch(`${srv.url}/oauth/github/manifest/callback?code=CODE1&state=${state}`, { redirect: 'manual' });
    expect(created.status).toBe(302);
    expect(created.headers.get('location')).toBe(`${gh}/apps/koy-ide-abc/installations/new`);
    expect((await fetch(`${srv.url}/oauth/github/manifest/callback?code=CODE1&state=${state}`, { redirect: 'manual' })).status).toBe(200); // single use → error page
    const st = (await api('GET', '/github/auth')).json;
    expect(st).toMatchObject({ signInMode: 'web', app: { slug: 'koy-ide-abc', name: 'KOY IDE 2 abc' } });
    expect(JSON.stringify(st)).not.toContain('app-secret');
    expect(fs.readFileSync(path.join(dataDir, 'secrets.enc.json'), 'utf8')).not.toContain('app-secret');

    // Installing with "request OAuth on install" authorizes and calls back WITHOUT our state — accepted exactly once.
    const done = await (await fetch(`${srv.url}/oauth/github/callback?code=INSTALLCODE&installation_id=7&setup_action=install`)).text();
    expect(done).toContain('Signed in to GitHub as @octo');
    expect(grants.at(-1)).toMatchObject({ client_id: 'Iv1.fake', client_secret: 'app-secret', code: 'INSTALLCODE', redirect_uri: `${srv.url}/oauth/github/callback` });
    expect((await api('GET', '/github/auth')).json).toMatchObject({ state: 'signed-in', user: { login: 'octo' } });
    expect((await api('GET', '/apps')).json.find((a: any) => a.key === 'github')).toMatchObject({ connected: true, account: '@octo' });
    const again = await (await fetch(`${srv.url}/oauth/github/callback?code=X&setup_action=install`)).text();
    expect(again).toContain('expired or was already used');
  });

  it('later sign-ins use the app directly (PKCE, no scopes), and expiring tokens are refreshed', async () => {
    const b = (await api('POST', '/github/auth/begin')).json;
    expect(b.mode).toBe('web');
    const u = new URL(b.url);
    expect(u.origin + u.pathname).toBe(`${gh}/login/oauth/authorize`);
    expect(u.searchParams.get('client_id')).toBe('Iv1.fake');
    expect(u.searchParams.get('code_challenge_method')).toBe('S256');
    expect(u.searchParams.has('scope')).toBe(false);
    const ok = await (await fetch(`${srv.url}/oauth/github/callback?code=WEBCODE&state=${u.searchParams.get('state')}`)).text();
    expect(ok).toContain('@octo');
    expect(grants.at(-1)).toHaveProperty('code_verifier');

    // Force the token to look nearly expired: the next Git call refreshes it with the stored refresh token.
    expect(srv.ctx.global.data.github!.expiresAt).toBeGreaterThan(Date.now());
    (srv.ctx.global.data.github as any).expiresAt = Date.now() + 30_000;
    const before = tokenN;
    const fresh = await srv.ctx.github.freshToken();
    expect(grants.at(-1)).toMatchObject({ grant_type: 'refresh_token', refresh_token: `ghr_${before}` });
    expect(fresh).toBe(`ghu_${before + 1}`);
  });
});

describe('organizations and existing repositories', () => {
  it('sets up an app owned by an organization (a private personal app cannot be installed on an org)', async () => {
    expect((await api('POST', '/github/auth/begin', { org: 'bad name!' })).json.error.code).toBe('INVALID_ORG');
    const b = (await api('POST', '/github/auth/begin', { org: 'acme' })).json;
    expect(b.mode).toBe('setup');
    const page = await (await fetch(b.url)).text();
    expect(page).toContain(`action="${gh}/organizations/acme/settings/apps/new?state=`);
    expect(page).toContain('the <b>acme</b> organization');
    const state = new URL(b.url).searchParams.get('state')!;
    const created = await fetch(`${srv.url}/oauth/github/manifest/callback?code=ORGCODE&state=${state}`, { redirect: 'manual' });
    expect(created.headers.get('location')).toBe(`${gh}/apps/koy-acme-abc/installations/new`);
    expect((await api('GET', '/github/auth')).json.app).toMatchObject({ owner: 'acme', ownerType: 'Organization', installUrl: `${gh}/apps/koy-acme-abc/installations/new` });
    expect(await (await fetch(`${srv.url}/oauth/github/callback?code=ORGINSTALL&setup_action=install`)).text()).toContain('@octo');
  });

  it('lists the organization repositories the app was installed on', async () => {
    const repos = (await api('GET', '/github/repos')).json;
    expect(repos).toEqual([expect.objectContaining({ fullName: 'acme/web', owner: 'acme', ownerType: 'Organization', private: true, pushable: true })]);
    expect((await api('GET', '/github/repos?q=nothing')).json).toEqual([]);
  });

  it('clones an existing repository and opens it, or connects the current project to it', async () => {
    const parent = fs.mkdtempSync(path.join(os.tmpdir(), 'koy-gh-clone-'));
    expect((await api('POST', '/github/clone', { fullName: 'acme/web', parentDir: 'relative/dir' })).json.error.code).toBe('INVALID_PATH');
    const c = (await api('POST', '/github/clone', { fullName: 'acme/web', parentDir: parent })).json;
    expect(c.path).toBe(path.join(parent, 'web'));
    expect(fs.readFileSync(path.join(c.path, 'README.md'), 'utf8')).toContain('acme web');
    expect((await api('POST', '/github/clone', { fullName: 'acme/web', parentDir: parent })).json.error.code).toBe('ALREADY_EXISTS');
    expect((await api('POST', '/github/clone', { fullName: '../../etc', parentDir: parent })).json.error.code).toBe('INVALID_REPO');

    // An existing local project gets acme/web as its origin and is fetched.
    const proj = fs.mkdtempSync(path.join(os.tmpdir(), 'koy-gh-proj-'));
    execSync('git init -q -b main && git config user.email t@t && git config user.name t && git commit -q --allow-empty -m start', { cwd: proj });
    const pid = (await api('POST', '/projects/open', { path: proj, isNew: false })).json.project.id;
    const r = await fetch(`${srv.url}/api/v1/git/remote`, { method: 'POST', headers: { authorization: 'Bearer t', 'content-type': 'application/json', 'x-koy-project-id': pid }, body: JSON.stringify({ fullName: 'acme/web' }) });
    expect(await r.json()).toEqual({ origin: `file://${bare}`, fetched: true });
    expect(execSync('git branch -r', { cwd: proj, encoding: 'utf8' })).toContain('origin/main');
  });
});
