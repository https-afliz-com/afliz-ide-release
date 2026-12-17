import { describe, it, expect, beforeAll, afterAll } from 'vitest';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import http from 'node:http';
import type { AddressInfo } from 'node:net';
import { startServer, type RunningServer } from '../gateway';

/** Fake Ollama + OpenAI-compatible (LM Studio) in one local server — no network, no real credentials. */
let fake: http.Server; let fakeUrl = '';
const installed = new Set(['llama3.1:8b']);
function startFake() {
  fake = http.createServer((req, res) => {
    let body = ''; req.on('data', (c) => (body += c));
    req.on('end', () => {
      const json = (code: number, j: unknown) => { res.writeHead(code, { 'content-type': 'application/json', 'x-jenkins': '2.462' }); res.end(JSON.stringify(j)); };
      const u = req.url ?? '';
      if (u === '/api/version') return json(200, { version: '0.12.0' });
      if (u === '/api/tags') return json(200, { models: [...installed].map((name) => ({ name, size: 4.7e9, details: { family: 'llama', parameter_size: '8B', quantization_level: 'Q4_K_M' } })) });
      if (u === '/api/ps') return json(200, { models: [] });
      if (u === '/api/pull') {
        const { model } = JSON.parse(body);
        res.writeHead(200, { 'content-type': 'application/x-ndjson' });
        res.write(JSON.stringify({ status: 'pulling manifest' }) + '\n');
        res.write(JSON.stringify({ status: 'downloading', total: 100, completed: 50 }) + '\n');
        installed.add(model);
        return void res.end(JSON.stringify({ status: 'success' }) + '\n');
      }
      if (u === '/api/delete') { installed.delete(JSON.parse(body).model); return json(200, {}); }
      if (u === '/v1/models') return json(200, { data: [{ id: 'qwen/qwen3-coder-30b' }] });
      if (u === '/v1/chat/completions') {
        const b = JSON.parse(body);
        return json(200, { choices: [{ message: { content: `echo(${b.model}): ${b.messages.at(-1).content} [system:${b.messages[0].role === 'system'}]` } }] });
      }
      json(404, { error: 'not found' });
    });
  });
  return new Promise<void>((r) => fake.listen(0, '127.0.0.1', () => { fakeUrl = `http://127.0.0.1:${(fake.address() as AddressInfo).port}`; r(); }));
}

let srv: RunningServer; let dataDir = '';
const H = { authorization: 'Bearer t', 'content-type': 'application/json' };
async function api(method: string, url: string, body?: unknown) {
  const r = await fetch(`${srv.url}/api/v1${url}`, { method, headers: H, body: body ? JSON.stringify(body) : undefined });
  const text = await r.text();
  return { status: r.status, json: text ? JSON.parse(text) : null };
}

beforeAll(async () => {
  await startFake();
  dataDir = fs.mkdtempSync(path.join(os.tmpdir(), 'koy-conn-'));
  // A global.json written by an older build, with the placeholder model IDs.
  fs.writeFileSync(path.join(dataDir, 'global.json'), JSON.stringify({
    providers: [{ id: 'anthropic', type: 'anthropic', name: 'Anthropic', kind: 'cloud', status: 'not-configured', dataTransferAllowed: true, endpoint: null },
      { id: 'ollama', type: 'ollama', name: 'Ollama / local', kind: 'local', status: 'no-key-needed', dataTransferAllowed: null, endpoint: fakeUrl }],
    models: [
      { id: 'claude-sonnet-5', name: 'Claude Sonnet 5', providerId: 'anthropic', kind: 'cloud', active: true, policies: [{ id: 'p1', modelId: 'claude-sonnet-5', text: 'Allowed for: Coder', enabled: true }] },
      { id: 'deepseek-v3', name: 'DeepSeek-V3', providerId: 'ollama', kind: 'local', active: true, policies: [] },
      { id: 'kimi-k2', name: 'Kimi-K2', providerId: 'ollama', kind: 'local', active: false, policies: [] },
    ],
    apps: { github: { connected: true, grantedPerms: ['read', 'branches'] } },
    settings: { theme: 'dark', textScale: 'medium', telemetryConsent: false, tier: 'community', railOrder: ['explorer', 'scm', 'agents', 'tasks', 'connections'],
      selectedModelId: 'claude-sonnet-5', routingProfile: 'balanced', notifications: { approvalNeeded: true, changeRejected: true, warningRaised: true, taskFailed: true } },
    recent: [], notifications: [], trust: {}, seq: 3,
  }));
  // Sandbox mode: this suite checks migrations of the demo seed and connectors, not real-data discovery.
  srv = await startServer({ env: 'sandbox', dataDir, port: 0, token: 't', stubLlm: false, githubClientId: null });
});
afterAll(async () => { await srv.close(); fake.close(); });

describe('model catalog', () => {
  it('migrates legacy model IDs, keeping policies and the chat selection', async () => {
    const ids = (await api('GET', '/models')).json.map((m: any) => m.id);
    expect(ids).toContain('claude-sonnet-5-5'); expect(ids).toContain('claude-opus-5-5'); expect(ids).toContain('qwen2.5-coder:7b');
    expect(ids).not.toContain('claude-sonnet-5'); expect(ids).not.toContain('deepseek-v3'); expect(ids).not.toContain('kimi-k2');
    expect((await api('GET', '/models/claude-sonnet-5-5')).json.policies[0].modelId).toBe('claude-sonnet-5-5');
    const s = (await api('GET', '/settings')).json;
    expect(s.selectedModelId).toBe('claude-sonnet-5-5'); expect(s.githubClientId).toBeNull();
    // No Anthropic key here: routing never picks it, and says why.
    const bal = (await api('GET', '/routing/profiles/balanced/resolve')).json;
    expect(bal.modelId).not.toBe('claude-sonnet-5-5');
    expect(bal.candidates.find((c: any) => c.modelId === 'claude-sonnet-5-5')).toMatchObject({ eligible: false, note: 'no Anthropic API key' });
  });
});

describe('LLM connectors', () => {
  it('sets and clears API keys; testing without a key fails clearly', async () => {
    expect((await api('POST', '/providers/anthropic/test')).json).toMatchObject({ ok: false, message: expect.stringContaining('API key') });
    const p = (await api('PATCH', '/providers/openai', { apiKey: 'x' })).json;
    expect(p.error?.code ?? null).toBe('NOT_FOUND'); // openai wasn't in this older global.json
    const c = (await api('POST', '/providers', { type: 'custom', name: 'Gateway', endpoint: `${fakeUrl}/v1`, apiKey: 'k', dataTransferAllowed: true })).json;
    expect(c.hasKey).toBe(true); expect(c.status).toBe('connected');
    const cleared = (await api('PATCH', `/providers/${c.id}`, { apiKey: '' })).json;
    expect(cleared.hasKey).toBe(false); expect(cleared.status).toBe('not-configured');
  });

  it('LM Studio: discovers served models (namespaced, turned off) and routes chat to them', async () => {
    const p = (await api('POST', '/providers', { type: 'lmstudio', endpoint: `${fakeUrl}/v1` })).json;
    expect(p.lastError).toBeNull(); expect(p.checkedAt).toBeTruthy();
    const m = (await api('GET', '/models/lmstudio:qwen%2Fqwen3-coder-30b')).json;
    expect(m).toMatchObject({ providerId: 'lmstudio', active: false, remoteId: 'qwen/qwen3-coder-30b' });
    const { text } = await srv.ctx.llm.completeWith(p.id, m.remoteId, { system: 'be brief', messages: [{ role: 'user', content: 'hi' }] });
    expect(text).toBe('echo(qwen/qwen3-coder-30b): hi [system:true]');
  });

  it('records the provider error when a local server is down', async () => {
    await api('PATCH', '/providers/lmstudio', { endpoint: 'http://127.0.0.1:9/v1' });
    const r = (await api('POST', '/providers/lmstudio/test')).json;
    expect(r.ok).toBe(false); expect(r.message).toMatch(/not running|unreachable/);
    expect((await api('GET', '/providers')).json.find((p: any) => p.id === 'lmstudio').lastError).toBe(r.message);
  });
});

describe('Ollama model manager', () => {
  it('lists, pulls (registers + activates) and deletes models', async () => {
    const st = (await api('GET', '/ollama')).json;
    expect(st).toMatchObject({ reachable: true, version: '0.12.0' });
    expect(st.models[0]).toMatchObject({ name: 'llama3.1:8b', parameterSize: '8B', quantization: 'Q4_K_M' });
    expect((await api('POST', '/ollama/pull', { name: 'bad name!' })).status).toBe(400);
    expect((await api('POST', '/ollama/pull', { name: 'phi4:14b' })).status).toBe(202);
    for (let i = 0; i < 50 && !(await api('GET', '/ollama')).json.pulls.find((p: any) => p.name === 'phi4:14b')?.done; i++) await new Promise((r) => setTimeout(r, 50));
    expect((await api('GET', '/ollama')).json.pulls[0]).toMatchObject({ name: 'phi4:14b', status: 'success', error: null });
    expect((await api('GET', '/models/phi4:14b')).json.active).toBe(true);
    expect((await api('DELETE', '/ollama/models?name=phi4%3A14b')).status).toBe(200);
    expect((await api('GET', '/models/phi4:14b')).status).toBe(404);
  });
});

describe('GitHub sign-in', () => {
  it('is signed out; legacy "connected" GitHub without a token no longer counts', async () => {
    expect((await api('GET', '/github/auth')).json).toMatchObject({ state: 'signed-out', clientIdConfigured: false, user: null });
    expect((await api('GET', '/apps')).json.find((a: any) => a.key === 'github')).toMatchObject({ connected: false, auth: 'github' });
    expect((await api('POST', '/github/auth/device')).json.error.code).toBe('GITHUB_CLIENT_ID_MISSING');
    expect((await api('POST', '/apps/github/connect', { grantedPerms: ['read', 'branches'] })).json.error.code).toBe('GITHUB_SIGN_IN_REQUIRED');
  });
  it('browser sign-in: PKCE authorize URL, loopback redirect, single-use state, secret never returned', async () => {
    expect((await api('POST', '/github/auth/web')).json.error.code).toBe('GITHUB_OAUTH_APP_INCOMPLETE');
    const st = (await api('PUT', '/github/oauth-app', { clientId: 'Ov23liTEST', clientSecret: 'shh-secret' })).json;
    expect(st).toMatchObject({ clientIdConfigured: true, webFlowAvailable: true });
    expect(JSON.stringify(st)).not.toContain('shh-secret');
    expect(fs.readFileSync(path.join(dataDir, 'secrets.enc.json'), 'utf8')).not.toContain('shh-secret');

    const u = new URL((await api('POST', '/github/auth/web')).json.authorizeUrl);
    expect(u.origin + u.pathname).toBe('https://github.com/login/oauth/authorize');
    expect(u.searchParams.get('redirect_uri')).toBe(`${srv.url}/oauth/github/callback`);
    expect(u.searchParams.get('code_challenge_method')).toBe('S256');
    expect(u.searchParams.get('scope')).toBe('repo read:org');
    const state = u.searchParams.get('state')!;

    // Unknown state is refused; cancelling on GitHub reports it; a state can only be used once.
    const bad = await (await fetch(`${srv.url}/oauth/github/callback?code=x&state=nope`)).text();
    expect(bad).toContain('expired or was already used');
    const cancelled = await (await fetch(`${srv.url}/oauth/github/callback?error=access_denied&state=${state}`)).text();
    expect(cancelled).toContain('cancelled on GitHub');
    expect((await api('GET', '/github/auth')).json).toMatchObject({ state: 'error', error: 'Sign-in was cancelled on GitHub' });
    expect(await (await fetch(`${srv.url}/oauth/github/callback?code=x&state=${state}`)).text()).toContain('already used');
    await api('PUT', '/github/oauth-app', { clientId: '', clientSecret: '' });
  });
  it("lists only this OS's shell integration", async () => {
    const keys = (await api('GET', '/apps')).json.map((a: any) => a.key);
    expect(keys).toContain(process.platform === 'win32' ? 'powershell' : 'terminal');
    expect(keys).not.toContain(process.platform === 'win32' ? 'terminal' : 'powershell');
  });
});

describe('Apps connectors', () => {
  it('ArgoCD, Jira, Jenkins, Notion and Slack are gone', async () => {
    const keys = (await api('GET', '/apps')).json.map((a: any) => a.key);
    for (const k of ['argocd', 'jira', 'jenkins', 'notion', 'slack']) expect(keys).not.toContain(k);
    expect((await api('POST', '/apps/slack/connect', { grantedPerms: [] })).status).toBe(404);
    expect((await fetch(`${srv.url}/api/v1/integrations/slack/sign-in`, { method: 'POST', headers: { authorization: 'Bearer t' } })).status).toBe(404);
    expect((await api('POST', '/apps/jenkins/connect', { grantedPerms: [] })).status).toBe(404);
  });

  it('checks the local shell for the OS terminal integration', async () => {
    if (process.platform === 'win32') return;
    const t = (await api('POST', '/apps/terminal/connect', { grantedPerms: ['exec', 'fs'] })).json;
    expect(t.connected).toBe(true); expect(t.account).toMatch(/sh/);
  });
});
