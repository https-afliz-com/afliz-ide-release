import { describe, it, expect, beforeAll, afterAll } from 'vitest';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import type { AddressInfo } from 'node:net';
import { startServer, type RunningServer } from '../gateway';

/**
 * "Choose models myself" (crates/koy-gateway/src/chat.rs): a long chat is folded into a running summary before it
 * fills the context window of the model the chat uses, and that same model writes the summary. One OpenAI-compatible
 * fake stands in for the user's provider; it keeps every request it gets.
 */
const tmp = (p: string) => fs.mkdtempSync(path.join(os.tmpdir(), p));
let srv: RunningServer; let fake: http.Server; let pid = '';
const requests: { system: string; turns: { role: string; content: string }[] }[] = [];
const SUMMARIZER = 'You keep a running summary';
const call = async (m: string, u: string, b?: unknown) => {
  const r = await fetch(`${srv.url}/api/v1${u}`, { method: m, headers: { authorization: 'Bearer t', 'content-type': 'application/json', ...(pid ? { 'x-koy-project-id': pid } : {}) }, body: b ? JSON.stringify(b) : undefined });
  return { status: r.status, json: await r.json() as any };
};
const text = (c: unknown) => (typeof c === 'string' ? c : Array.isArray(c) ? c.map((x: any) => x.text ?? '').join('') : '');

beforeAll(async () => {
  fake = http.createServer((q, r) => { let raw = ''; q.on('data', (c) => (raw += c)); q.on('end', () => {
    r.setHeader('content-type', 'application/json');
    if (q.url?.endsWith('/models')) return r.end(JSON.stringify({ data: [{ id: 'model-a' }] }));
    if (!q.url?.endsWith('/chat/completions')) { r.statusCode = 404; return r.end('{}'); }
    const body = JSON.parse(raw);
    const msgs: { role: string; content: unknown }[] = body.messages ?? [];
    const system = msgs.filter((m) => m.role === 'system').map((m) => text(m.content)).join('\n');
    requests.push({ system, turns: msgs.filter((m) => m.role !== 'system').map((m) => ({ role: m.role, content: text(m.content) })) });
    const content = system.includes(SUMMARIZER) ? 'The user is writing down notes one by one.' : 'Noted.';
    if (body.stream) {
      r.setHeader('content-type', 'text/event-stream');
      r.write(`data: ${JSON.stringify({ choices: [{ delta: { role: 'assistant', content } }] })}\n\n`);
      return r.end('data: [DONE]\n\n');
    }
    r.end(JSON.stringify({ choices: [{ message: { role: 'assistant', content } }], usage: { prompt_tokens: 50, completion_tokens: 5 } }));
  }); });
  await new Promise<void>((ok) => fake.listen(0, '127.0.0.1', ok));
  const base = `http://127.0.0.1:${(fake.address() as AddressInfo).port}`;
  srv = await startServer({ env: 'development', dataDir: tmp('koy-chat-summary-'), port: 0, token: 't', stubLlm: false, ollamaBin: null, ollamaModelsDir: tmp('koy-chat-summary-ollama-') });
  const proj = tmp('koy-chat-summary-proj-'); fs.writeFileSync(path.join(proj, 'README.md'), '# demo\n');
  pid = (await call('POST', '/projects/open', { path: proj, isNew: true })).json.project.id;
  await call('POST', '/trust/accept', { mode: 'trust-defaults' });
  const p = (await call('POST', '/providers', { type: 'custom', name: 'Fake A', endpoint: `${base}/v1`, apiKey: 'key-a', dataTransferAllowed: true })).json;
  expect([201, 409]).toContain((await call('POST', `/providers/${p.id}/models`, { id: 'model-a', name: 'Model A' })).status);
  expect((await call('PUT', '/models/model-a/active', { active: true })).status).toBe(200);
  expect((await call('PATCH', '/settings', { modelMode: 'manual' })).json.modelMode).toBe('manual');
});
afterAll(async () => { await srv?.close(); fake?.close(); });

describe('"Choose models myself": a long chat', () => {
  it('is folded into a running summary before it fills the model\'s context window, by the same model', async () => {
    const sess = (await call('POST', '/chat/sessions', {})).json;
    // model-a is planned with a 32,768-token window: the summary starts at 60 % of it, about 59,000 characters of turns
    const note = (i: number) => `Note ${i}, please just remember it: ${'lorem ipsum dolor sit amet '.repeat(330)}`;
    for (let i = 1; i <= 9; i++) {
      const r = await call('POST', `/chat/sessions/${sess.id}/messages`, { text: note(i) });
      expect(r.status, JSON.stringify(r.json).slice(0, 300)).toBe(200);
      expect(r.json.session.messages.at(-1).via).toBeUndefined(); // not the router
    }
    const summaries = requests.filter((q) => q.system.includes(SUMMARIZER));
    expect(summaries.length).toBeGreaterThan(0);
    expect(summaries[0].turns[0].content).toContain('EARLIER TURNS');
    expect(summaries[0].turns[0].content).toContain('Note 1,');
    // after the fold the chat gets the summary and only the latest turns, word for word
    const last = requests.filter((q) => !q.system.includes(SUMMARIZER)).at(-1)!;
    expect(last.system).toContain('EARLIER IN THIS CONVERSATION (summary)');
    expect(last.system).toContain('The user is writing down notes one by one.');
    expect(last.turns.at(-1)!.content).toContain('Note 9,');
    expect(last.turns.some((t) => t.content.includes('Note 1,'))).toBe(false);
    // and no request ever went over 80 % of the window (characters / 3)
    for (const q of requests) expect((q.system.length + q.turns.reduce((n, t) => n + t.content.length, 0)) / 3).toBeLessThan(32_768 * 0.8);
  });
});
