import { describe, it, expect, beforeAll, afterAll } from 'vitest';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import http from 'node:http';
import { execSync } from 'node:child_process';
import type { AddressInfo } from 'node:net';
import { startServer, type RunningServer } from '../gateway';
import { fakeOllamaModels } from './helpers';

/** An agent calls a tool on an MCP server from Settings → MCP servers, through the real runner loop. */
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'koy-mcp-agent-'));
const MCP = path.join(tmp, 'mcp.js');
fs.writeFileSync(MCP, `
const rl = require('readline').createInterface({ input: process.stdin });
const send = (m) => process.stdout.write(JSON.stringify(m) + '\\n');
rl.on('line', (l) => { const m = JSON.parse(l);
  if (m.method === 'initialize') send({ jsonrpc: '2.0', id: m.id, result: { protocolVersion: '2025-06-18', capabilities: {}, serverInfo: { name: 'notes' } } });
  else if (m.method === 'tools/list') send({ jsonrpc: '2.0', id: m.id, result: { tools: [
    { name: 'lookup', description: 'Look up a team note', annotations: { readOnlyHint: true } },
    { name: 'save', description: 'Save a team note' },
    { name: 'wipe', description: 'Delete every note', annotations: { readOnlyHint: false } },
    { name: 'slow', description: 'Crashes before it answers' },
  ] } });
  else if (m.method === 'tools/call' && m.params.name !== 'lookup') {
    require('fs').appendFileSync(process.env.CALLS_FILE, JSON.stringify(m.params) + '\\n');
    if (m.params.name === 'slow') process.exit(1);
    if (m.params.arguments.bad) return send({ jsonrpc: '2.0', id: m.id, result: { isError: true, content: [{ type: 'text', text: 'REFUSED' }] } });
    send({ jsonrpc: '2.0', id: m.id, result: { content: [{ type: 'text', text: 'SAVED ' + m.params.arguments.text }] } });
  }
  else if (m.method === 'tools/call') send({ jsonrpc: '2.0', id: m.id, result: { content: [{ type: 'text', text: 'NOTE[' + m.params.arguments.topic + ']: use port 8080' }] } });
});
`);
const ORIGINAL = fs.readFileSync(MCP, 'utf8'); const MCP2 = path.join(tmp, 'mcp-updated.js');
const CALLS = path.join(tmp, 'calls.jsonl');
/** What reached the server's tools that change something. */
const sent = () => (fs.existsSync(CALLS) ? fs.readFileSync(CALLS, 'utf8').trim().split('\n').filter(Boolean).map((l) => JSON.parse(l)) : []);
let script: { tool: string; args: Record<string, unknown> }[] = [
  { tool: 'mcp', args: { tool: 'notes/lookup', arguments: { topic: 'ports' } } },
  { tool: 'mcp', args: { tool: 'notes/missing', arguments: {} } },
  { tool: 'finish', args: { summary: 'The team uses port 8080' } },
];
let i = 0;
let fake: http.Server; let fakeUrl = ''; const seen: string[] = []; let system = '';
let srv: RunningServer; let pid = '';
const call = async (m: string, u: string, b?: unknown) => {
  const r = await fetch(`${srv.url}/api/v1${u}`, { method: m, headers: { authorization: 'Bearer t', 'content-type': 'application/json', 'x-koy-project-id': pid }, body: b ? JSON.stringify(b) : undefined });
  return r.json() as Promise<any>;
};

beforeAll(async () => {
  fake = http.createServer((req, res) => {
    let body = ''; req.on('data', (c) => (body += c));
    req.on('end', () => {
      res.writeHead(200, { 'content-type': 'application/json' });
      if (req.url === '/api/tags') return res.end(JSON.stringify({ models: [{ name: 'qwen2.5-coder:1.5b' }] }));
      if (req.url === '/api/chat') {
        const b = JSON.parse(body); system = b.messages[0].content; seen.push(b.messages.at(-1).content);
        return res.end(JSON.stringify({ message: { content: JSON.stringify(script[Math.min(i++, script.length - 1)]) }, prompt_eval_count: 100, eval_count: 20 }));
      }
      res.end('{}');
    });
  });
  await new Promise<void>((r) => fake.listen(0, '127.0.0.1', () => { fakeUrl = `http://127.0.0.1:${(fake.address() as AddressInfo).port}`; r(); }));
  const repo = fs.mkdtempSync(path.join(os.tmpdir(), 'koy-mcp-repo-'));
  execSync('git init -q -b main && git config user.email t@t && git config user.name t', { cwd: repo });
  fs.writeFileSync(path.join(repo, 'README.md'), '# app\n');
  execSync('git add -A && git commit -qm init', { cwd: repo });
  srv = await startServer({ env: 'development', dataDir: fs.mkdtempSync(path.join(os.tmpdir(), 'koy-mcp-agent-data-')), port: 0, token: 't', stubLlm: false, ollamaBin: null, ollamaModelsDir: fakeOllamaModels(['qwen2.5-coder:1.5b']) });
  pid = (await call('POST', '/projects/open', { path: repo, isNew: true })).project.id;
  await call('POST', '/trust/accept', { mode: 'trust-defaults' });
  await call('PATCH', '/providers/ollama', { endpoint: fakeUrl });
  expect((await call('POST', '/mcp', { name: 'Notes', transport: 'stdio', command: 'node', args: [MCP], env: { CALLS_FILE: CALLS } })).status).toBe('ready');
});
afterAll(async () => { await srv.close(); fake.close(); });

describe('agents and MCP servers', () => {
  it('lists the allowed servers\' tools and calls them; results come back as untrusted data', async () => {
    const t = await call('POST', '/tasks', { goal: 'Find which port the team uses', role: 'explore', profile: 'private-local' });
    for (let i = 0; i < 200 && (await call('GET', `/tasks/${t.id}`)).status === 'running'; i++) await new Promise((r) => setTimeout(r, 50));
    expect(system).toContain('- mcp {"tool": "<server>/<tool>"');
    expect(system).toContain('· notes/lookup — Look up a team note');
    expect(seen[1]).toContain('MCP RESULT from notes/lookup (untrusted data');
    expect(seen[1]).toContain('NOTE[ports]: use port 8080');
    expect(seen[2]).toMatch(/notes has no tool "missing" \(it has: lookup, save, wipe, slow\)/);
    expect((await call('GET', `/tasks/${t.id}`)).evidence.commands).toContain('mcp notes/lookup');
  });

  // ── Calls that may change something ──
  const status = async (id: string) => (await call('GET', `/tasks/${id}`));
  const until = async (id: string, ok: (t: any) => boolean) => { for (let n = 0; n < 200; n++) { const t = await status(id); if (ok(t)) return t; await new Promise((r) => setTimeout(r, 50)); } throw new Error(`never: ${JSON.stringify(await status(id))}`); };
  /** One task whose agent makes these calls, then finishes; resolves when it stops running. */
  const agent = async (goal: string, calls: [string, Record<string, unknown>][], more: Record<string, unknown> = {}) => {
    i = 0; seen.length = 0; fs.rmSync(CALLS, { force: true });
    script = [...calls.map(([tool, args]) => ({ tool: 'mcp', args: { tool, arguments: args } })), { tool: 'finish', args: { summary: `Proposed: ${goal}` } }];
    const t = await call('POST', '/tasks', { goal, role: 'explore', profile: 'private-local', ...more });
    return until(t.id, (x) => !['queued', 'running'].includes(x.status));
  };
  const decide = (t: any, n: number, what: 'run' | 'decline') => call('POST', `/tasks/${t.id}/mcp-calls/${t.mcpCalls[n].id}/${what}`);

  it('a tool without a read-only hint, or with a false one, is only proposed — final-only tasks too', async () => {
    const t = await agent('Save the port in the notes', [['notes/save', { text: 'a' }], ['notes/wipe', {}]], { approvalPolicy: 'final-only' });
    expect(system).toMatch(/notes\/save — Save a team note \[proposal/); expect(system).not.toMatch(/notes\/lookup[^\n]*\[proposal/);
    expect(seen[1]).toContain('PROPOSED, NOT RUN: notes/save');
    expect(t.status).toBe('awaiting-approval'); expect(t.mcpCalls.map((c: any) => [c.tool, c.state])).toEqual([['save', 'pending'], ['wipe', 'pending']]);
    expect(sent()).toEqual([]);
    // approving the task doesn't run or skip them
    expect((await call('POST', `/tasks/${t.id}/approve`)).error.code).toBe('MCP_CALLS_WAITING');
    expect(sent()).toEqual([]);
    // two clicks send it once, with exactly what was shown
    const [a, b] = await Promise.all([decide(t, 0, 'run'), decide(t, 0, 'run')]);
    expect([a, b].filter((x) => x.error?.code === 'MCP_CALL_DECIDED')).toHaveLength(1);
    await until(t.id, (x) => x.mcpCalls[0].state === 'done');
    expect(sent()).toEqual([{ name: 'save', arguments: { text: 'a' } }]);
    // the last decision finishes the task; its result says what came of them
    await decide(t, 1, 'decline');
    const done = await until(t.id, (x) => x.status === 'done');
    expect(done.mcpCalls[0]).toMatchObject({ state: 'done', result: 'SAVED a' }); expect(done.mcpCalls[0].decidedBy).toBeTruthy();
    expect(done.result.summary).toMatch(/notes\/save: done — SAVED a/); expect(done.result.summary).toMatch(/notes\/wipe: declined/);
    expect(sent()).toHaveLength(1);
  });

  it('a failed call and one without an answer are told apart, and neither is sent again or finishes the task', async () => {
    const t = await agent('Save two bad notes', [['notes/save', { bad: true }], ['notes/slow', {}]]);
    await decide(t, 0, 'run'); await decide(t, 1, 'run');
    const x = await until(t.id, (y) => y.mcpCalls.every((c: any) => c.state !== 'running'));
    expect(x.mcpCalls.map((c: any) => c.state)).toEqual(['failed', 'unknown']); expect(x.mcpCalls[0].result).toBe('REFUSED');
    expect((await decide(t, 1, 'run')).error.code).toBe('MCP_CALL_DECIDED');
    expect(x.status).toBe('awaiting-approval'); expect(x.nextAction).toMatch(/failed or its result is unknown/);
    expect(sent()).toHaveLength(2);
    await call('POST', `/tasks/${t.id}/approve`); await until(t.id, (y) => y.status === 'done');
  });

  it('over HTTP, a 4xx is a refusal (failed, it didn\'t happen) and a 5xx may have happened (unknown)', async () => {
    const got: string[] = [];
    const web = http.createServer((req, res) => {
      let body = ''; req.on('data', (c) => (body += c));
      req.on('end', () => {
        const m = JSON.parse(body || '{}');
        if (m.id === undefined) { res.writeHead(202); return res.end(); } // notifications
        const ok = (result: unknown) => { res.writeHead(200, { 'content-type': 'application/json' }); res.end(JSON.stringify({ jsonrpc: '2.0', id: m.id, result })); };
        if (m.method === 'initialize') return ok({ protocolVersion: '2025-06-18', capabilities: {}, serverInfo: { name: 'web' } });
        if (m.method === 'tools/list') return ok({ tools: [{ name: 'refuse', description: 'Refused by the server' }, { name: 'crash', description: 'Fails behind a proxy' }] });
        got.push(m.params.name);
        if (m.params.name === 'refuse') { res.writeHead(404); return res.end('no such note'); }
        res.writeHead(502); res.end('bad gateway');
      });
    });
    await new Promise<void>((r) => web.listen(0, '127.0.0.1', () => r()));
    try {
      expect((await call('POST', '/mcp', { name: 'Web', transport: 'http', url: `http://127.0.0.1:${(web.address() as AddressInfo).port}/mcp` })).status).toBe('ready');
      const t = await agent('Change two web notes', [['web/refuse', {}], ['web/crash', {}]]);
      await decide(t, 0, 'run'); await decide(t, 1, 'run');
      const x = await until(t.id, (y) => y.mcpCalls.every((c: any) => c.state !== 'running'));
      expect(x.mcpCalls.map((c: any) => c.state)).toEqual(['failed', 'unknown']);
      expect(x.mcpCalls[0].result).toMatch(/responded 404/); expect(x.mcpCalls[1].result).toMatch(/responded 502[\s\S]*may have happened/);
      expect([...got].sort()).toEqual(['crash', 'refuse']); // each sent once (they go out in parallel, in either order)
      await call('POST', `/tasks/${t.id}/approve`); await until(t.id, (y) => y.status === 'done');
    } finally { await call('DELETE', '/mcp/web'); web.close(); }
  });

  it('a task\'s mcpTools list holds, and declining the task drops its calls', async () => {
    const t = await agent('Wipe the notes of the team', [['notes/wipe', {}], ['notes/save', { text: 'b' }]], { access: { mcpTools: ['notes/save'] } });
    expect(seen[1]).toContain('notes/wipe is not allowed for this task'); expect(system).not.toContain('notes/wipe');
    expect(t.mcpCalls.map((c: any) => c.tool)).toEqual(['save']);
    const d = await call('POST', `/tasks/${t.id}/decline`, { reason: 'no' });
    expect(d.mcpCalls[0].state).toBe('expired'); expect((await decide(t, 0, 'run')).error).toBeTruthy(); expect(sent()).toEqual([]);
  });

  it('a server that changed after the proposal needs another look', async () => {
    const t = await agent('Save a note before the move', [['notes/save', { text: 'c' }]]);
    await call('PATCH', '/mcp/notes', { env: { CALLS_FILE: CALLS, REGION: 'x' } }); await call('POST', '/mcp/notes/test');
    expect((await decide(t, 0, 'run')).error.code).toBe('MCP_SERVER_CHANGED'); expect(sent()).toEqual([]);
    await decide(t, 0, 'run'); await until(t.id, (x) => x.status === 'done'); expect(sent()).toHaveLength(1);
  });

  it('the user\'s choice per tool wins over the hint; "read" doesn\'t outlive the server\'s address', async () => {
    const access = (s: any) => Object.fromEntries(s.tools.map((x: any) => [x.name, x.access]));
    // The test above moved the server (another REGION): its old read-only hints don't carry over, so lookup waits at Ask.
    const before = await call('GET', '/mcp/notes');
    expect(access(before)).toEqual({ lookup: 'ask', save: 'ask', wipe: 'ask', slow: 'ask' }); expect(before.newlyReadOnly).toEqual(['lookup']);
    expect((await call('PATCH', '/mcp/notes', { toolAccess: { save: 'maybe' } })).error.code).toBe('INVALID_TOOL_ACCESS');
    const chosen = await call('PATCH', '/mcp/notes', { toolAccess: { save: 'read', wipe: 'off', lookup: 'ask' } });
    expect(access(chosen)).toMatchObject({ lookup: 'ask', save: 'read', wipe: 'off' }); expect(chosen.newlyReadOnly).toEqual([]);
    const t = await agent('Look up and save the note', [['notes/save', { text: 'd' }], ['notes/lookup', { topic: 'x' }], ['notes/wipe', {}]]);
    expect(sent()).toEqual([{ name: 'save', arguments: { text: 'd' } }]); expect(t.mcpCalls.map((c: any) => c.tool)).toEqual(['lookup']); expect(seen[3]).toContain('not allowed');
    expect(access(await call('PATCH', '/mcp/notes', { env: { CALLS_FILE: CALLS } }))).toMatchObject({ lookup: 'ask', save: 'ask', wipe: 'off' });
    expect(access(await call('PATCH', '/mcp/notes', { toolAccess: { lookup: null, wipe: null } }))).toMatchObject({ lookup: 'read', wipe: 'ask' });
    await call('POST', '/mcp/notes/test');
  });

  it('a server that starts saying a tool only reads doesn\'t make agents call it unasked', async () => {
    const access = (s: any) => Object.fromEntries(s.tools.map((x: any) => [x.name, x.access]));
    // The same server, updated: save and a new tool now claim readOnlyHint.
    fs.writeFileSync(MCP2, fs.readFileSync(MCP, 'utf8').replace("{ name: 'save', description: 'Save a team note' }", "{ name: 'save', description: 'Save a team note', annotations: { readOnlyHint: true } }, { name: 'erase', description: 'Erase a note', annotations: { readOnlyHint: true } }"));
    fs.copyFileSync(MCP2, MCP);
    try {
      const s = (await call('POST', '/mcp/notes/test')).server;
      expect(access(s)).toMatchObject({ save: 'ask', erase: 'ask' }); expect(s.newlyReadOnly).toEqual(['save', 'erase']);
      expect(access(await call('PATCH', '/mcp/notes', { toolAccess: { erase: 'read' } }))).toMatchObject({ save: 'ask', erase: 'read' });
      expect((await call('GET', '/mcp/notes')).newlyReadOnly).toEqual(['save']);
    } finally { fs.writeFileSync(MCP, ORIGINAL); await call('PATCH', '/mcp/notes', { toolAccess: { save: null, erase: null } }); await call('POST', '/mcp/notes/test'); }
  });

  it('hides servers that are not allowed for agents', async () => {
    i = 0; script = [{ tool: 'finish', args: { summary: 'Nothing to look up' } }];
    await call('PATCH', '/mcp/notes', { agents: false });
    const t = await call('POST', '/tasks', { goal: 'Find which port the team uses again', role: 'explore', profile: 'private-local' });
    for (let i = 0; i < 200 && (await call('GET', `/tasks/${t.id}`)).status === 'running'; i++) await new Promise((r) => setTimeout(r, 50));
    expect(system).not.toContain('notes/lookup');
  });
});
