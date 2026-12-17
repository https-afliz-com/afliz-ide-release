import { describe, it, expect, beforeAll, afterAll } from 'vitest';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import http from 'node:http';
import type { AddressInfo } from 'node:net';
import { startServer, type RunningServer } from '../gateway';
import { fakeOllamaModels } from './helpers';

/** Fake Ollama: the light model is "broken" (forces a rotation), the 7B answers. */
let fake: http.Server; let fakeUrl = ''; const asked: string[] = [];
let srv: RunningServer; let pid = ''; let dataDir = '';
const call = async (m: string, u: string, b?: unknown) => {
  const r = await fetch(`${srv.url}/api/v1${u}`, { method: m, headers: { authorization: 'Bearer t', 'content-type': 'application/json', 'x-koy-project-id': pid }, body: b ? JSON.stringify(b) : undefined });
  const text = await r.text(); return { status: r.status, json: text ? JSON.parse(text) : null };
};
const say = async (sid: string, text: string) => (await call('POST', `/chat/sessions/${sid}/messages`, { text })).json;

beforeAll(async () => {
  fake = http.createServer((req, res) => {
    let body = ''; req.on('data', (c) => (body += c));
    req.on('end', () => {
      res.setHeader('content-type', 'application/json');
      if (req.url === '/api/chat') {
        const b = JSON.parse(body); asked.push(b.model);
        if (b.model === 'qwen2.5-coder:1.5b') { res.statusCode = 404; return res.end(JSON.stringify({ error: 'model "qwen2.5-coder:1.5b" not found' })); }
        if (!b.stream) return res.end(JSON.stringify({ message: { content: `hello from ${b.model}` }, prompt_eval_count: 5, eval_count: 3 }));
        // Streaming: one NDJSON line per word, slowly enough to stop mid-reply.
        const words = `streamed hello from ${b.model} with several more words to come`.split(' '); let i = 0;
        const tick = setInterval(() => {
          if (res.destroyed) return clearInterval(tick);
          if (i < words.length) res.write(JSON.stringify({ message: { content: (i ? ' ' : '') + words[i++] }, done: false }) + '\n');
          else { clearInterval(tick); res.end(JSON.stringify({ message: { content: '' }, done: true, prompt_eval_count: 5, eval_count: words.length }) + '\n'); }
        }, 15);
        return;
      }
      res.end(JSON.stringify({ models: [], version: 'fake' }));
    });
  });
  await new Promise<void>((r) => fake.listen(0, '127.0.0.1', () => { fakeUrl = `http://127.0.0.1:${(fake.address() as AddressInfo).port}`; r(); }));
  dataDir = fs.mkdtempSync(path.join(os.tmpdir(), 'koy-chatmail-'));
  const proj = fs.mkdtempSync(path.join(os.tmpdir(), 'koy-chatmail-proj-'));
  srv = await startServer({ env: 'development', dataDir, port: 0, token: 't', stubLlm: false, ollamaBin: null, mailDriver: 'file', ollamaModelsDir: fakeOllamaModels(['qwen2.5-coder:1.5b', 'qwen2.5-coder:7b']) });
  pid = (await call('POST', '/projects/open', { path: proj, isNew: true })).json.project.id;
  await call('PATCH', '/providers/ollama', { endpoint: fakeUrl });
  // These tests are about "Choose models myself" (Auto: lightest model first); router mode has its own (app-router.test.ts).
  await call('PATCH', '/settings', { modelMode: 'manual' });
});
afterAll(async () => { await srv.close(); fake.close(); });

describe('chat Auto mode', () => {
  it('new sessions are Auto; free text goes to the lightest usable model and rotates on failure', async () => {
    const s = (await call('GET', '/chat/sessions')).json[0];
    expect(s.modelId).toBe('auto');
    // No cloud keys here, so Auto = local models, lightest first: 1.5B (fails) → 7B (answers).
    const r = await say(s.id, 'hi');
    expect(asked.slice(-2)).toEqual(['qwen2.5-coder:1.5b', 'qwen2.5-coder:7b']);
    const reply = r.session.messages.at(-1);
    expect(reply).toMatchObject({ role: 'agent', text: 'hello from qwen2.5-coder:7b', modelId: 'qwen2.5-coder:7b' });
  });
  it('switching the model keeps the same session (no split)', async () => {
    const s = (await call('GET', '/chat/sessions')).json[0];
    const before = (await call('GET', '/chat/sessions')).json.length;
    const p = await call('PATCH', `/chat/sessions/${s.id}`, { modelId: 'qwen2.5-coder:7b' });
    expect(p.json).toMatchObject({ id: s.id, modelId: 'qwen2.5-coder:7b' });
    expect((await call('GET', '/chat/sessions')).json.length).toBe(before);
    // Chat follows the routing profiles: a stored model is ignored and the session answers on Auto.
    const r = await say(s.id, 'again');
    expect(r.session.id).toBe(s.id); expect(r.session.messages.length).toBe(4); expect(r.session.modelId).toBe('auto');
    expect((await call('PATCH', `/chat/sessions/${s.id}`, { modelId: 'claude-sonnet-5' })).status).toBe(404);
    await call('PATCH', `/chat/sessions/${s.id}`, { modelId: 'auto' });
  });
  it('@commands work without any usable model', async () => {
    await call('PUT', '/models/qwen2.5-coder:7b/active', { active: false, confirm: true });
    await call('PUT', '/models/qwen2.5-coder:1.5b/active', { active: false, confirm: true });
    const s = (await call('GET', '/chat/sessions')).json[0];
    expect((await call('POST', `/chat/sessions/${s.id}/messages`, { text: 'hello' })).json.error.code).toBe('NO_ACTIVE_MODEL');
    expect((await say(s.id, '/llmprovider status')).session.messages.at(-1).text).toContain('Ollama');
    await call('PUT', '/models/qwen2.5-coder:7b/active', { active: true });
    await call('PUT', '/models/qwen2.5-coder:1.5b/active', { active: true });
  });
});

describe('streaming chat (SSE)', () => {
  /** POST the message and collect the server-sent events (optionally aborting after N deltas). */
  async function stream(sid: string, text: string, abortAfter?: number) {
    const ac = new AbortController();
    const r = await fetch(`${srv.url}/api/v1/chat/sessions/${sid}/messages/stream`, { method: 'POST', signal: ac.signal,
      headers: { authorization: 'Bearer t', 'content-type': 'application/json', 'x-koy-project-id': pid }, body: JSON.stringify({ text }) });
    const events: { event: string; data: any }[] = []; let buf = ''; let deltas = 0;
    try {
      for await (const chunk of r.body as any) {
        buf += Buffer.from(chunk).toString();
        let i; while ((i = buf.indexOf('\n\n')) >= 0) {
          const block = buf.slice(0, i); buf = buf.slice(i + 2);
          const ev = /^event: (.+)$/m.exec(block)?.[1]; const data = /^data: (.+)$/m.exec(block)?.[1];
          if (ev && data) { events.push({ event: ev, data: JSON.parse(data) }); if (ev === 'delta' && ++deltas === abortAfter) ac.abort(); }
        }
      }
    } catch { /* aborted */ }
    return events;
  }
  it('streams tokens as they are generated, rotating Auto before the first token', async () => {
    const s = (await call('POST', '/chat/sessions', {})).json;
    const ev = await stream(s.id, 'say hi');
    expect(ev.filter((e) => e.event === 'model').map((e) => e.data.modelId)).toEqual(['qwen2.5-coder:1.5b', 'qwen2.5-coder:7b']);
    const deltas = ev.filter((e) => e.event === 'delta');
    expect(deltas.length).toBeGreaterThan(5);
    const done = ev.at(-1)!;
    expect(done.event).toBe('done');
    expect(done.data.session.messages.at(-1)).toMatchObject({ role: 'agent', modelId: 'qwen2.5-coder:7b', text: deltas.map((d) => d.data.text).join('') });
  });
  it('stopping mid-reply keeps what was generated, marked as stopped', async () => {
    const s = (await call('POST', '/chat/sessions', {})).json;
    await stream(s.id, 'say hi', 3);
    await new Promise((r) => setTimeout(r, 300));
    const last = (await call('GET', `/chat/sessions/${s.id}`)).json.messages.at(-1);
    expect(last.text).toMatch(/^streamed hello from .*_\(stopped\)_$/);
    expect(last.text.split(' ').length).toBeLessThan(10);
  });
  it('commands stream their reply too, and errors arrive as an event', async () => {
    const s = (await call('POST', '/chat/sessions', {})).json;
    const ev = await stream(s.id, '/llmprovider status');
    expect(ev.at(-1)).toMatchObject({ event: 'done' }); expect(ev.at(-1)!.data.session.messages.at(-1).text).toContain('Ollama');
    expect((await stream('s-nope', 'hi')).at(-1)).toMatchObject({ event: 'error', data: { code: 'NOT_FOUND' } });
  });
});

describe('mail (sandbox mailbox driver)', () => {
  it('is gated by the Mail connection and its permissions', async () => {
    expect((await call('GET', '/mail/status')).json).toMatchObject({ client: 'Sandbox mailbox', connected: false, canRead: true });
    expect((await call('GET', '/mail/inbox')).json.error.code).toBe('MAIL_NOT_CONNECTED');
    expect((await call('POST', '/apps/mail/connect', { grantedPerms: [] })).json.error.code).toBe('NO_PERMISSIONS');
    const app = (await call('POST', '/apps/mail/connect', { grantedPerms: ['read'] })).json;
    expect(app).toMatchObject({ connected: true, name: 'Sandbox mailbox', account: 'Sandbox mailbox · 2 messages' });
    expect((await call('POST', '/mail/send', { to: 'a@b.co', subject: 's', body: 'b', confirm: true })).json.error.code).toBe('MAIL_PERMISSION_MISSING');
  });
  it('reads the inbox, opens a message, and sends only with explicit confirmation', async () => {
    await call('POST', '/apps/mail/connect', { grantedPerms: ['read', 'send'] });
    const inbox = (await call('GET', '/mail/inbox?limit=5')).json;
    expect(inbox.map((m: any) => m.subject)).toEqual(['Review of the math module', 'Build passed']);
    const m = (await call('GET', `/mail/message?id=${encodeURIComponent(inbox[0].id)}`)).json;
    expect(m.body).toContain('multiply()');
    expect((await call('POST', '/mail/send', { to: 'a@b.co', subject: 's', body: 'b' })).status).toBe(400);           // no confirm
    expect((await call('POST', '/mail/send', { to: 'not-an-email', subject: 's', body: 'b', confirm: true })).status).toBe(400);
    const sent = (await call('POST', '/mail/send', { to: 'ana@example.com, ci@example.com', subject: 'Done', body: 'multiply() added', confirm: true })).json;
    expect(sent).toMatchObject({ sent: true, via: 'Sandbox mailbox' });
    const outbox = JSON.parse(fs.readFileSync(path.join(dataDir, 'mail/outbox.json'), 'utf8'));
    expect(outbox.at(-1)).toMatchObject({ to: ['ana@example.com', 'ci@example.com'], subject: 'Done' });
  });
  it('/mail in chat: status, inbox, read by number, send → confirm effect (never sends by itself)', async () => {
    const s = (await call('GET', '/chat/sessions')).json[0];
    expect((await say(s.id, '/mail')).session.messages.at(-1).text).toContain('Sandbox mailbox');
    expect((await say(s.id, '/mail inbox 2')).session.messages.at(-1).text).toMatch(/1\. \*\*●\*\* \*\*Review of the math module\*\*/);
    expect((await say(s.id, '/mail read 1')).session.messages.at(-1).text).toContain('Could you add multiply()');
    const before = JSON.parse(fs.readFileSync(path.join(dataDir, 'mail/outbox.json'), 'utf8')).length;
    const r = await say(s.id, '/mail send ana@example.com | Re: math | Added multiply() | thanks');
    expect(r.effects[0]).toMatchObject({ type: 'confirm', method: 'POST', url: '/mail/send', body: { to: 'ana@example.com', subject: 'Re: math', body: 'Added multiply() | thanks', confirm: true } });
    expect(JSON.parse(fs.readFileSync(path.join(dataDir, 'mail/outbox.json'), 'utf8')).length).toBe(before);
    expect((await say(s.id, '/mail send nobody | x | y')).session.messages.at(-1).text).toContain('not a valid email');
  });
});
