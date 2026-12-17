import { describe, it, expect, beforeAll, afterAll } from 'vitest';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import http from 'node:http';
import type { AddressInfo } from 'node:net';
import { startServer, type RunningServer } from '../gateway';

/**
 * Settings → MCP servers (stdio and HTTP, checked live with initialize + tools/list) and Claude Code as a provider
 * (the user's Claude plan through the `claude` CLI, validated automatically). No network: a fake `claude` and fake
 * MCP servers stand in for the real ones.
 */
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'koy-mcp-cc-'));
const AUTH = path.join(tmp, 'auth.json');
const ARGS = path.join(tmp, 'args.json');

// A fake Claude Code CLI: --version, --help, `auth status` (from AUTH) and `-p` (records its args, env and stdin).
const FAKE_CLAUDE = path.join(tmp, process.platform === 'win32' ? 'claude.cmd' : 'claude');
const FAKE_CLAUDE_JS = path.join(tmp, 'claude.js');
fs.writeFileSync(FAKE_CLAUDE_JS, `
const fs = require('fs');
const a = process.argv.slice(2);
if (a[0] === '--version') { console.log('2.1.296 (Claude Code)'); process.exit(0); }
if (a[0] === '--help') { console.log('--tools <tools...> --system-prompt <p> --strict-mcp-config --no-session-persistence --include-partial-messages --max-turns --model --output-format'); process.exit(0); }
if (a[0] === 'auth') { const s = fs.readFileSync(${JSON.stringify(AUTH)}, 'utf8'); console.log(s); process.exit(JSON.parse(s).loggedIn ? 0 : 1); }
let input = ''; process.stdin.on('data', (c) => (input += c)); process.stdin.on('end', () => {
  fs.writeFileSync(${JSON.stringify(ARGS)}, JSON.stringify({ args: a, apiKey: process.env.ANTHROPIC_API_KEY ?? null, cwd: process.cwd(), input }));
  const model = a[a.indexOf('--model') + 1];
  const text = 'cc(' + model + '): ' + input.trim().split('\\n').pop();
  if (a.includes('stream-json')) {
    for (const t of [text.slice(0, 5), text.slice(5)]) console.log(JSON.stringify({ type: 'stream_event', event: { type: 'content_block_delta', delta: { type: 'text_delta', text: t } } }));
  }
  console.log(JSON.stringify({ type: 'result', subtype: 'success', is_error: false, result: text, usage: { input_tokens: 12, output_tokens: 3 } }));
});
`);
if (process.platform === 'win32') fs.writeFileSync(FAKE_CLAUDE, `@node "${FAKE_CLAUDE_JS}" %*\r\n`);
else { fs.writeFileSync(FAKE_CLAUDE, `#!/bin/sh\nexec node "${FAKE_CLAUDE_JS}" "$@"\n`); fs.chmodSync(FAKE_CLAUDE, 0o755); }
const signedIn = (plan: string | null, method = 'claude.ai') => fs.writeFileSync(AUTH, JSON.stringify({ loggedIn: true, authMethod: method, apiProvider: 'firstParty', email: 'dev@koy.test', ...(plan ? { subscriptionType: plan } : {}) }));

// A fake stdio MCP server: one `echo` tool; it needs ECHO_PREFIX in its environment.
const FAKE_MCP = path.join(tmp, 'mcp.js');
fs.writeFileSync(FAKE_MCP, `
const rl = require('readline').createInterface({ input: process.stdin });
const send = (m) => process.stdout.write(JSON.stringify(m) + '\\n');
console.error('fake mcp starting');
rl.on('line', (l) => {
  const m = JSON.parse(l);
  if (m.method === 'initialize') send({ jsonrpc: '2.0', id: m.id, result: { protocolVersion: '2025-06-18', capabilities: { tools: {} }, serverInfo: { name: 'fake-mcp', version: '1.0.0' } } });
  else if (m.method === 'tools/list') send({ jsonrpc: '2.0', id: m.id, result: { tools: [{ name: 'echo', description: 'Echo the text back', inputSchema: { type: 'object' } }] } });
  else if (m.method === 'tools/call') send({ jsonrpc: '2.0', id: m.id, result: { content: [{ type: 'text', text: (process.env.ECHO_PREFIX || '?') + ':' + m.params.arguments.text + ':' + (process.env.ECHO_TOKEN || '') }] } });
});
`);

// A fake streamable-HTTP MCP server: answers in SSE, needs a bearer token and keeps a session.
let httpMcp: http.Server; let httpUrl = '';
function startHttpMcp() {
  httpMcp = http.createServer((req, res) => {
    let body = ''; req.on('data', (c) => (body += c));
    req.on('end', () => {
      if (req.method === 'DELETE') { res.writeHead(200); return void res.end(); }
      if (req.headers.authorization !== 'Bearer s3cret') { res.writeHead(401); return void res.end('no'); }
      const m = JSON.parse(body);
      if (!m.id) { res.writeHead(202); return void res.end(); }
      if (m.method !== 'initialize' && req.headers['mcp-session-id'] !== 'sess-1') { res.writeHead(400); return void res.end('no session'); }
      const result = m.method === 'initialize' ? { protocolVersion: '2025-06-18', capabilities: {}, serverInfo: { name: 'remote-mcp' } }
        : m.method === 'tools/list' ? { tools: [{ name: 'search' }, { name: 'fetch' }] } : {};
      res.writeHead(200, { 'content-type': 'text/event-stream', 'mcp-session-id': 'sess-1' });
      res.end(`event: message\ndata: ${JSON.stringify({ jsonrpc: '2.0', id: m.id, result })}\n\n`);
    });
  });
  return new Promise<void>((r) => httpMcp.listen(0, '127.0.0.1', () => { httpUrl = `http://127.0.0.1:${(httpMcp.address() as AddressInfo).port}/mcp`; r(); }));
}

let srv: RunningServer;
const H = { authorization: 'Bearer t', 'content-type': 'application/json' };
async function api(method: string, url: string, body?: unknown, extra: Record<string, string> = {}) {
  const r = await fetch(`${srv.url}/api/v1${url}`, { method, headers: { ...H, ...extra }, body: body ? JSON.stringify(body) : undefined });
  const text = await r.text();
  return { status: r.status, json: text ? JSON.parse(text) : null };
}

beforeAll(async () => {
  await startHttpMcp();
  signedIn('max');
  process.env.KOY_CLAUDE_CLI = FAKE_CLAUDE;
  process.env.ANTHROPIC_API_KEY = 'sk-must-not-reach-the-cli';
  srv = await startServer({ env: 'sandbox', dataDir: fs.mkdtempSync(path.join(os.tmpdir(), 'koy-mcp-data-')), port: 0, token: 't', stubLlm: false, githubClientId: null });
});
afterAll(async () => { await srv.close(); httpMcp.close(); delete process.env.KOY_CLAUDE_CLI; delete process.env.ANTHROPIC_API_KEY; });

describe('Claude Code (paid Claude plan)', () => {
  it('validates the CLI, the sign-in and the plan automatically, and is added as soon as it is ready', async () => {
    const r = (await api('GET', '/claude-code?refresh=1')).json;
    expect(r.status).toMatchObject({ installed: true, loggedIn: true, plan: 'max', account: 'dev@koy.test', ok: true, version: '2.1.296' });
    expect(r.added).toBe(true);
    expect(r.models.map((m: string[]) => m[0])).toContain('claude-code:sonnet');
  });

  it('needs no key and answers through the CLI on the plan, not an API key', async () => {
    const p = (await api('GET', '/providers')).json.find((x: any) => x.id === 'claude-code');
    expect(p).toMatchObject({ status: 'connected', hasKey: false, dataTransferAllowed: true });
    const c = await srv.ctx.llm.completeWith('claude-code', 'claude-code:sonnet', { system: 'Be brief', messages: [{ role: 'user', content: 'hi' }, { role: 'assistant', content: 'hello' }, { role: 'user', content: '2+2?' }] });
    expect(c.text).toBe('cc(sonnet): 2+2?'); expect(c.inputTokens).toBe(12);
    const sent = JSON.parse(fs.readFileSync(ARGS, 'utf8'));
    expect(sent.apiKey).toBeNull();
    // claude.cmd (Windows) is a batch file, which takes no multi-line arguments: the instructions come on stdin there.
    const viaStdin = process.platform === 'win32';
    expect(sent.args).toEqual(expect.arrayContaining(['-p', ...(viaStdin ? [] : ['--system-prompt', 'Be brief']), '--tools', '', '--strict-mcp-config', '--no-session-persistence']));
    if (viaStdin) { expect(sent.args).not.toContain('--system-prompt'); expect(sent.input).toContain('<instructions>\nBe brief\n</instructions>'); }
    expect(sent.input).toContain('<assistant>\nhello\n</assistant>');
    expect(path.basename(sent.cwd)).toBe('koy-claude-code');
  });

  it('refuses accounts without a paid plan, and API-key logins', async () => {
    signedIn('free');
    let r = (await api('GET', '/claude-code?refresh=1')).json;
    expect(r.status.ok).toBe(false); expect(r.status.message).toMatch(/does not include Claude Code/);
    expect((await api('GET', '/providers')).json.find((p: any) => p.id === 'claude-code').status).toBe('failed');
    signedIn(null, 'api_key');
    r = (await api('GET', '/claude-code?refresh=1')).json;
    expect(r.status.ok).toBe(false); expect(r.status.message).toMatch(/API key/);
    fs.writeFileSync(AUTH, JSON.stringify({ loggedIn: false, authMethod: 'none' }));
    r = (await api('GET', '/claude-code?refresh=1')).json;
    expect(r.status.ok).toBe(false); expect(r.status.fix).toMatch(/sign in/);
    signedIn('pro');
    const t = (await api('POST', '/providers/claude-code/test')).json;
    expect(t.ok).toBe(true); expect(t.models).toContain('claude-code:opus');
  });

  it('runs the Orchestrator while it is ready, unless the Orchestrator is kept private/local', async () => {
    // "Choose models myself" (KOY AI Router makes Claude Code one candidate among the others).
    await api('PATCH', '/settings', { modelMode: 'manual' });
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'koy-cc-orch-'));
    const pid = (await api('POST', '/projects/open', { path: dir, isNew: true })).json.project.id;
    const P = { 'x-koy-project-id': pid };
    const orch = async () => (await api('GET', '/agents', undefined, P)).json.find((a: any) => a.key === 'orchestrator').resolution;
    expect(await orch()).toMatchObject({ modelId: 'claude-code:opus', reason: expect.stringMatching(/^Claude Code is ready/) });
    const s = (await api('POST', '/chat/sessions', {}, P)).json;
    const reply = (await api('POST', `/chat/sessions/${s.id}/messages`, { text: 'hello there' }, P)).json.session.messages.at(-1);
    expect(reply.modelId).toBe('claude-code:opus'); expect(reply.text).toMatch(/^cc\(opus\)/);
    // Opus switched off → the next Claude Code model.
    expect((await api('PUT', '/models/claude-code:opus/active', { active: false, confirm: true })).status).toBe(200);
    expect((await orch()).modelId).toBe('claude-code:sonnet');
    await api('PUT', '/models/claude-code:opus/active', { active: true });
    // Kept private/local → never Claude Code.
    await api('PUT', '/agents/orchestrator/profile', { profile: 'private-local' }, P);
    expect((await orch()).modelId ?? '').not.toMatch(/^claude-code:/);
    await api('PUT', '/agents/orchestrator/profile', { profile: 'auto' }, P);
    // Not ready (no paid plan) → normal routing.
    signedIn('free'); await api('GET', '/claude-code?refresh=1');
    expect((await orch()).modelId ?? '').not.toMatch(/^claude-code:/);
    signedIn('pro'); await api('GET', '/claude-code?refresh=1');
    expect((await orch()).modelId).toBe('claude-code:opus');
    await api('PATCH', '/settings', { modelMode: 'router' });
    expect((await orch()).via).toBe('router');
  });

  it('stays removed once the user removes it, until they add it again', async () => {
    expect((await api('DELETE', '/providers/claude-code?confirm=true')).status).toBe(200);
    expect((await api('GET', '/claude-code?refresh=1')).json.added).toBe(false);
    expect((await api('POST', '/providers', { type: 'claude-code', dataTransferAllowed: true })).status).toBe(201);
    await api('DELETE', '/providers/claude-code?confirm=true');
    await api('GET', '/claude-code?refresh=1');
    expect((await api('GET', '/claude-code?refresh=1')).json.added).toBe(false);
  });
});

describe('MCP servers (separate from App connectors)', () => {
  it('adds a local server and checks it live; credentials never go in plain config', async () => {
    const bad = await api('POST', '/mcp', { name: 'Leaky', transport: 'stdio', command: 'node', args: [FAKE_MCP], env: { API_TOKEN: 'x' } });
    expect(bad.status).toBe(400); expect(bad.json.error.code).toBe('SECRET_VIA_TERMINAL');
    const r = await api('POST', '/mcp', { name: 'Echo tools', transport: 'stdio', command: 'node', args: [FAKE_MCP], env: { ECHO_PREFIX: 'koy' } });
    expect(r.status).toBe(201);
    expect(r.json).toMatchObject({ id: 'echo-tools', status: 'ready', serverInfo: 'fake-mcp 1.0.0', tools: [{ name: 'echo', description: 'Echo the text back' }], agents: true });
    // Apps stay apps: MCP servers are not in /apps.
    expect((await api('GET', '/apps')).json.some((a: any) => a.key === 'echo-tools')).toBe(false);
  });

  it('takes secrets from the terminal only, then re-checks', async () => {
    const p = await api('PATCH', '/mcp/echo-tools', { secrets: ['ECHO_TOKEN'] });
    expect(p.json.status).toBe('needs-secret');
    const app = await api('PUT', '/secrets/mcp:echo-tools:ECHO_TOKEN', { value: 'tok' }, { 'x-koy-client': 'app' });
    expect(app.status).toBe(403);
    const cli = await api('PUT', '/secrets/mcp:echo-tools:ECHO_TOKEN', { value: 'tok' }, { 'x-koy-client': 'cli' });
    expect(cli.status).toBe(200); expect(cli.json.message).toMatch(/keychain.*1 tool/);
    expect(srv.ctx.secrets.get('mcp:echo-tools:ECHO_TOKEN')).toBe('tok');
    expect((await api('GET', '/mcp/echo-tools')).json).toMatchObject({ status: 'ready', secretsSet: ['ECHO_TOKEN'] });
  });

  it('adds a remote (HTTP/SSE) server with a secret header', async () => {
    const r = await api('POST', '/mcp', { name: 'Remote', transport: 'http', url: httpUrl, secrets: ['Authorization'] });
    expect(r.json.status).toBe('needs-secret');
    srv.ctx.secrets.set('mcp:remote:Authorization', 'Bearer s3cret');
    const t = (await api('POST', '/mcp/remote/test')).json;
    expect(t.ok).toBe(true); expect(t.message).toBe('remote-mcp answered — 2 tools');
    srv.ctx.secrets.set('mcp:remote:Authorization', 'Bearer wrong');
    const f = (await api('POST', '/mcp/remote/test')).json;
    expect(f.ok).toBe(false); expect(f.message).toMatch(/refused KOY \(401\)/);
    expect((await api('GET', '/mcp/remote')).json.status).toBe('error');
  });

  it('reports a server that does not start, turns servers off, and removes them with their secrets', async () => {
    const r = await api('POST', '/mcp', { name: 'Broken', transport: 'stdio', command: 'node', args: ['-e', 'console.error("boom: missing config"); process.exit(3)'] });
    expect(r.json.status).toBe('error'); expect(r.json.lastError).toMatch(/exited \(code 3\).*boom: missing config/);
    expect((await api('PATCH', '/mcp/broken', { enabled: false })).json.status).toBe('off');
    expect((await api('DELETE', '/mcp/remote')).status).toBe(200);
    expect(srv.ctx.secrets.get('mcp:remote:Authorization')).toBeNull();
    expect((await api('GET', '/mcp')).json.map((s: any) => s.id)).toEqual(['echo-tools', 'broken']);
  });
});
