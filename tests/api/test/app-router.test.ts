import { describe, it, expect, beforeAll, afterAll } from 'vitest';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import type { AddressInfo } from 'node:net';
import { startServer, type RunningServer } from '../gateway';

/**
 * KOY AI Router (crates/koy-gateway/src/router.rs): two OpenAI-compatible fakes stand in for the user's own
 * providers. One reports its remaining requests in `x-ratelimit-*` headers, and the router moves the conversation to the
 * other one BEFORE that limit is reached; later it answers 429 with `retry-after`, and the router pauses it and moves on
 * within the same call.
 */
const tmp = (p: string) => fs.mkdtempSync(path.join(os.tmpdir(), p));
let srv: RunningServer; let fake: http.Server; let pid = '';
const seen: { a: number; b: number; a429: number; b429: number } = { a: 0, b: 0, a429: 0, b429: 0 };
let bMode: 'ok' | '429' = 'ok';
let aMode: 'ok' | '429' = 'ok';
let sid = '';
let aRemaining = 4;
const call = async (m: string, u: string, b?: unknown) => {
  const r = await fetch(`${srv.url}/api/v1${u}`, { method: m, headers: { authorization: 'Bearer t', 'content-type': 'application/json', ...(pid ? { 'x-koy-project-id': pid } : {}) }, body: b ? JSON.stringify(b) : undefined });
  return { status: r.status, json: await r.json() as any };
};
/** Every event since the test started (GET /events, read in the background). */
const seenEvents: { event: string; data: any }[] = [];
const ac = new AbortController();
const listen = async () => {
  const r = await fetch(`${srv.url}/api/v1/events`, { headers: { authorization: 'Bearer t' }, signal: ac.signal });
  let buf = '';
  (async () => {
    try {
      for await (const c of r.body as any) {
        buf += Buffer.from(c).toString(); let k;
        while ((k = buf.indexOf('\n\n')) >= 0) {
          const data = /^data: (.+)$/m.exec(buf.slice(0, k))?.[1]; buf = buf.slice(k + 2);
          if (data) { const e = JSON.parse(data); seenEvents.push({ event: e.type, data: e.payload }); }
        }
      }
    } catch { /* closed */ }
  })();
};
const events = async () => { await new Promise((r) => setTimeout(r, 200)); return seenEvents; };

beforeAll(async () => {
  fake = http.createServer((q, r) => { let raw = ''; q.on('data', (c) => (raw += c)); q.on('end', () => {
    r.setHeader('content-type', 'application/json');
    const which = q.url?.startsWith('/a/') ? 'a' : 'b';
    if (q.url?.endsWith('/models')) return r.end(JSON.stringify({ data: [{ id: `model-${which}` }] }));
    if (!q.url?.endsWith('/chat/completions')) { r.statusCode = 404; return r.end('{}'); }
    if (which === 'a' && aMode === '429') {
      seen.a429++; r.statusCode = 429; r.setHeader('retry-after', '30');
      return r.end(JSON.stringify({ error: { message: 'Rate limit reached for requests' } }));
    }
    if (which === 'b' && bMode === '429') {
      seen.b429++; r.statusCode = 429; r.setHeader('retry-after', '45'); r.setHeader('retry-after', '30');
      return r.end(JSON.stringify({ error: { message: 'Rate limit reached for requests' } }));
    }
    seen[which]++;
    if (which === 'a') {
      // 10 requests per window; `aRemaining` left after this one. The window resets in 2 s.
      aRemaining--;
      r.setHeader('x-ratelimit-limit-requests', '10'); r.setHeader('x-ratelimit-remaining-requests', String(aRemaining)); r.setHeader('x-ratelimit-reset-requests', '2s');
    }
    r.end(JSON.stringify({ choices: [{ message: { role: 'assistant', content: `hello from ${which}` } }], usage: { prompt_tokens: 50, completion_tokens: 5 } }));
  }); });
  await new Promise<void>((ok) => fake.listen(0, '127.0.0.1', ok));
  const base = `http://127.0.0.1:${(fake.address() as AddressInfo).port}`;
  srv = await startServer({ env: 'development', dataDir: tmp('koy-app-router-'), port: 0, token: 't', stubLlm: false, ollamaBin: null, ollamaModelsDir: tmp('koy-app-router-ollama-') });
  const proj = tmp('koy-app-router-proj-'); fs.writeFileSync(path.join(proj, 'README.md'), '# demo\n');
  await listen();
  pid = (await call('POST', '/projects/open', { path: proj, isNew: true })).json.project.id;
  await call('POST', '/trust/accept', { mode: 'trust-defaults' });
  for (const w of ['a', 'b']) {
    const p = (await call('POST', '/providers', { type: 'custom', name: `Fake ${w.toUpperCase()}`, endpoint: `${base}/${w}/v1`, apiKey: `key-${w}`, dataTransferAllowed: true })).json;
    // Adding it reads its model list (GET /models); add the model by hand if that didn't.
    expect([201, 409]).toContain((await call('POST', `/providers/${p.id}/models`, { id: `model-${w}`, name: `Model ${w.toUpperCase()}` })).status);
    expect((await call('PUT', `/models/model-${w}/active`, { active: true })).status).toBe(200);
  }
  expect((await call('GET', '/models')).json.filter((m: any) => m.active).map((m: any) => m.id).sort()).toEqual(['model-a', 'model-b']);
});
afterAll(async () => { ac.abort(); await srv?.close(); fake?.close(); });

describe('KOY AI Router', () => {
  it('is the default, shows the pool, and agents show it instead of a missing-key warning', async () => {
    expect((await call('GET', '/settings')).json.modelMode).toBeUndefined(); // unset = router mode
    const s = (await call('GET', '/routing/app-router')).json;
    expect(s.mode).toBe('router');
    expect(s.models.map((m: any) => m.modelId).sort()).toEqual(['model-a', 'model-b']);
    expect(s.models.every((m: any) => m.left === 1 && m.limits.contextWindow === 32768)).toBe(true);
    expect(s.chat).toMatchObject({ via: 'router', modelId: 'model-a' });
    const agents = (await call('GET', '/agents')).json;
    expect(agents.length).toBeGreaterThan(3);
    for (const a of agents) expect(a.resolution).toMatchObject({ via: 'router', warning: null });
    // Green: it runs, on its own model first.
    for (const a of agents) expect(a.route).toMatchObject({ state: 'active', label: expect.stringMatching(/^(Model [AB]|model-[ab])$/) });
    expect((await call('GET', '/routing/profiles/performance/resolve')).json).toMatchObject({ via: 'router', warning: null, modelId: 'model-a' });
  });

  it('switches to another model before the provider\'s remaining limit runs out — no 429 needed', async () => {
    sid = (await call('POST', '/chat/sessions', {})).json.id;
    const say = async (text: string) => (await call('POST', `/chat/sessions/${sid}/messages`, { text })).json.session.messages.at(-1);
    // 1st call: A answers, 3 of 10 left → (3 - 1) / 10 = 20 % after the next call: still eligible, the chat stays on A.
    expect(await say('hi')).toMatchObject({ text: 'hello from a', modelId: 'model-a', via: 'router' });
    // 2nd call: A again, 2 of 10 left → one more would leave 10 % < 15 %.
    expect(await say('and again')).toMatchObject({ text: 'hello from a', modelId: 'model-a' });
    // 3rd call goes to B before A is ever over its limit.
    expect(await say('once more')).toMatchObject({ text: 'hello from b', modelId: 'model-b', via: 'router' });
    expect(seen).toEqual({ a: 2, b: 1, a429: 0, b429: 0 });
    const sw = (await events()).filter((e) => e.event === 'router.switched').map((e) => e.data);
    expect(sw.at(-1)).toMatchObject({ from: 'model-a', to: 'model-b', reason: expect.stringMatching(/requests \(provider\)/) });
    const pool = (await call('GET', '/routing/app-router')).json.models;
    expect(pool.find((m: any) => m.modelId === 'model-a').left).toBeLessThanOrEqual(0.2);
    expect(pool.find((m: any) => m.modelId === 'model-b').used).toMatchObject({ minuteRequests: 1, dayRequests: 1, dayTokens: 55 });
    // The usage record is saved with global state.
    await new Promise((r) => setTimeout(r, 300));
    const saved = JSON.parse(fs.readFileSync(path.join(srv.ctx.cfg.dataDir, 'global.json'), 'utf8'));
    expect(saved.routerUsage['model-a'].dayRequests).toBe(2);
  });

  it('on a 429 pauses the model for its retry-after and moves on within the same call; the status line says so in amber', async () => {
    await new Promise((r) => setTimeout(r, 2200)); // A's header window has reset: A has room again
    aMode = '429';
    // The Orchestrator's own model (A) comes first again; it answers 429 → paused for its retry-after, and B answers.
    const m = (await call('POST', `/chat/sessions/${sid}/messages`, { text: 'hello' })).json.session.messages.at(-1);
    expect(m).toMatchObject({ text: 'hello from b', modelId: 'model-b', via: 'router' });
    expect(seen.a429).toBe(1); // one try, no retries on the same model
    const st = (await call('GET', '/routing/app-router')).json;
    const a = st.models.find((x: any) => x.modelId === 'model-a');
    expect(a.pausedFor).toBeGreaterThan(25); expect(a.pausedFor).toBeLessThanOrEqual(30);
    expect(a.pauseReason).toMatch(/429/);
    // Amber, not "key missing": A is resting until <time>, KOY AI Router uses B.
    // Never "key missing". The Orchestrator's own model is the profile's pick: amber "A is resting until … — KOY AI Router
    // uses B" while A is its own, or green on B once A's failure has moved B ahead (measured reliability).
    const r = st.chat.route;
    if (r.state === 'switched') expect(r).toMatchObject({ why: 'resting', to: expect.stringMatching(/b$/i), until: expect.any(Number) });
    else expect(r).toMatchObject({ state: 'active', modelId: 'model-b' });
    const orch = (await call('GET', '/agents')).json.find((x: any) => x.key === 'orchestrator');
    expect(['switched', 'active']).toContain(orch.route.state);
    expect(JSON.stringify(orch)).not.toMatch(/API key/);
    // While paused it isn't tried again, even from a new chat.
    const fresh = (await call('POST', '/chat/sessions', {})).json;
    expect((await call('POST', `/chat/sessions/${fresh.id}/messages`, { text: 'still there?' })).json.session.messages.at(-1).modelId).toBe('model-b');
    expect(seen.a429).toBe(1);
    const ev = await events();
    expect(ev.find((e) => e.event === 'router.paused' && e.data.modelId === 'model-a')?.data.ms).toBe(30_000);
    expect(ev.filter((e) => e.event === 'router.switched').at(-1)?.data).toMatchObject({ from: 'model-a', to: 'model-b', reason: expect.stringMatching(/429/) });
  });

  it('every model rate-limited: amber "busy until", never "key missing"', async () => {
    bMode = '429';
    const fresh = (await call('POST', '/chat/sessions', {})).json;
    await call('POST', `/chat/sessions/${fresh.id}/messages`, { text: 'anyone?' }); // B answers 429 too; A is still resting
    expect(seen.b429).toBe(1);
    const st = (await call('GET', '/routing/app-router')).json;
    expect(st.chat.route).toMatchObject({ state: 'resting', model: null, until: expect.any(Number) });
    expect(st.chat.route.until).toBeGreaterThan(Date.now());
    const orch = (await call('GET', '/agents')).json.find((a: any) => a.key === 'orchestrator');
    expect(orch.route.state).toBe('resting');
    expect(JSON.stringify(orch)).not.toMatch(/API key/);
    expect(st.models.every((m: any) => m.pausedFor > 0)).toBe(true);
  });

  it('"Choose models myself" turns it off', async () => {
    aMode = 'ok'; bMode = 'ok';
    expect((await call('PATCH', '/settings', { modelMode: 'manual' })).json.modelMode).toBe('manual');
    expect((await call('GET', '/routing/app-router')).json).toMatchObject({ mode: 'manual', chat: { via: 'manual' } });
    expect((await call('PATCH', '/settings', { modelMode: 'sometimes' })).status).toBe(400);
    const sess = (await call('POST', '/chat/sessions', {})).json;
    const m = (await call('POST', `/chat/sessions/${sess.id}/messages`, { text: 'hi' })).json.session.messages.at(-1);
    expect(m.via).toBeUndefined();
    await call('PATCH', '/settings', { modelMode: 'router' });
  });

  it('Groq and Google Gemini can be added under Cloud providers, with their current models; keyless ones stay out of the pool', async () => {
    for (const type of ['groq', 'google']) expect((await call('POST', '/providers', { type, dataTransferAllowed: true })).status).toBe(201);
    const models = (await call('GET', '/models')).json.map((m: any) => m.id);
    expect(models).toEqual(expect.arrayContaining(['openai/gpt-oss-120b', 'openai/gpt-oss-20b', 'gemini-3.8-flash', 'gemini-3.5-flash-lite', 'gemini-4-argon']));
    // No key yet: not usable, so not in rotation (the owner adds their own key).
    const pool = (await call('GET', '/routing/app-router')).json.models.map((m: any) => m.modelId);
    expect(pool.some((id: string) => /gemini|gpt-oss/.test(id))).toBe(false);
  });
});
