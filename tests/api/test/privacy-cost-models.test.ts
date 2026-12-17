import { describe, it, expect, beforeAll, afterAll } from 'vitest';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import http from 'node:http';
import { execSync } from 'node:child_process';
import type { AddressInfo } from 'node:net';
import { startServer, type RunningServer } from '../gateway';

/**
 * Bring your own model (llama.cpp through the custom provider, MLX), Privacy mode and the cost meter, against the real
 * gateway with no network: one local server stands in for llama.cpp's `llama-server`, mlx-lm's `mlx_lm.server` and a
 * "cloud" OpenAI endpoint, and records every request it gets.
 */
type Hit = { url: string; auth?: string; body: any };
const hits: Hit[] = [];
let fake: http.Server; let fakeUrl = '';
function startFake() {
  fake = http.createServer((req, res) => {
    let raw = ''; req.on('data', (c) => (raw += c));
    req.on('end', () => {
      const body = raw ? JSON.parse(raw) : null;
      hits.push({ url: req.url ?? '', auth: req.headers.authorization, body });
      const json = (j: unknown) => { res.writeHead(200, { 'content-type': 'application/json' }); res.end(JSON.stringify(j)); };
      const u = req.url ?? '';
      // llama-server: GET /v1/models answers in the OpenAI shape (plus its own "models" list)
      if (u === '/llama/v1/models') return json({ object: 'list', models: [{ name: 'qwen2.5-coder-7b-instruct-q4_k_m.gguf', model: 'qwen2.5-coder-7b-instruct-q4_k_m.gguf' }], data: [{ id: 'qwen2.5-coder-7b-instruct-q4_k_m.gguf', object: 'model', owned_by: 'llamacpp', meta: { n_ctx_train: 32768 } }] });
      if (u === '/mlx/v1/models') return json({ object: 'list', data: [{ id: 'mlx-community/Qwen2.5-Coder-7B-Instruct-4bit', object: 'model', created: 1 }] });
      if (u === '/cloud/v1/models') return json({ data: [{ id: 'gpt-5-mini' }] });
      if (u.endsWith('/v1/chat/completions')) {
        const who = u.split('/')[1];
        const text = `${who}(${body.model}): ${body.messages.at(-1).content}`;
        if (body.stream) {
          // llama-server streams OpenAI-style SSE, ending with [DONE]
          res.writeHead(200, { 'content-type': 'text/event-stream' });
          for (const piece of [text.slice(0, 5), text.slice(5)]) res.write(`data: ${JSON.stringify({ choices: [{ index: 0, delta: { content: piece } }] })}\n\n`);
          return res.end('data: [DONE]\n\n');
        }
        return json({ id: 'chatcmpl-1', object: 'chat.completion', choices: [{ index: 0, message: { role: 'assistant', content: text }, finish_reason: 'stop' }], usage: { prompt_tokens: 7, completion_tokens: 5, total_tokens: 12 } });
      }
      res.writeHead(404); res.end('{}');
    });
  });
  return new Promise<void>((r) => fake.listen(0, '127.0.0.1', () => { fakeUrl = `http://127.0.0.1:${(fake.address() as AddressInfo).port}`; r(); }));
}

let srv: RunningServer; let pid = '';
async function api(method: string, url: string, body?: unknown) {
  const r = await fetch(`${srv.url}/api/v1${url}`, { method, headers: { authorization: 'Bearer t', 'content-type': 'application/json', ...(pid ? { 'x-koy-project-id': pid } : {}) }, body: body === undefined ? undefined : JSON.stringify(body) });
  const text = await r.text();
  return { status: r.status, json: text ? JSON.parse(text) : null };
}
/** One model call through the gateway's gate (models::run), as an agent task makes it. */
async function run(modelId: string, content = 'hello') {
  return api('POST', '/__test/models/run', { id: modelId, input: { messages: [{ role: 'user', content }] } });
}
const appleSilicon = process.platform === 'darwin' && process.arch === 'arm64';

beforeAll(async () => {
  await startFake();
  srv = await startServer({ env: 'development', dataDir: fs.mkdtempSync(path.join(os.tmpdir(), 'koy-byom-')), port: 0, token: 't', stubLlm: false, runAgents: false, ollamaBin: null });
});
afterAll(async () => { await srv.close(); fake.close(); });

describe('bring your own model', () => {
  it("llama.cpp's llama-server works through the custom OpenAI-compatible provider", async () => {
    const p = (await api('POST', '/providers', { type: 'custom', name: 'llama.cpp', endpoint: `${fakeUrl}/llama/v1`, apiKey: 'none', dataTransferAllowed: true })).json;
    expect(p).toMatchObject({ type: 'custom', kind: 'cloud', hasKey: true, status: 'connected' });
    // adding it tested it and discovered the model it serves
    expect(p.lastError).toBeNull();
    expect((await api('GET', '/models/qwen2.5-coder-7b-instruct-q4_k_m.gguf')).json).toMatchObject({ providerId: p.id, active: false });
    expect((await api('POST', `/providers/${p.id}/test`)).json).toMatchObject({ ok: true, models: ['qwen2.5-coder-7b-instruct-q4_k_m.gguf'] });
    expect(hits.at(-1)).toMatchObject({ url: '/llama/v1/models', auth: 'Bearer none' });
    // switched off when discovered; on, it answers a real call through the gateway's gate
    expect((await api('PUT', '/models/qwen2.5-coder-7b-instruct-q4_k_m.gguf/active', { active: true })).status).toBe(200);
    const r = await run('qwen2.5-coder-7b-instruct-q4_k_m.gguf');
    expect(r.status).toBe(200);
    expect(r.json).toMatchObject({ text: 'llama(qwen2.5-coder-7b-instruct-q4_k_m.gguf): hello', inputTokens: 7, outputTokens: 5 });
    const sent = hits.at(-1)!;
    expect(sent).toMatchObject({ url: '/llama/v1/chat/completions', auth: 'Bearer none' });
    expect(sent.body.messages).toEqual([{ role: 'user', content: 'hello' }]);
    // the provider adapter on its own, as the connection test and the chat use it
    const { text } = await srv.ctx.llm.completeWith(p.id, 'qwen2.5-coder-7b-instruct-q4_k_m.gguf', { system: 'be brief', messages: [{ role: 'user', content: 'hi' }] });
    expect(text).toBe('llama(qwen2.5-coder-7b-instruct-q4_k_m.gguf): hi');
    expect(hits.at(-1)!.body.messages[0]).toEqual({ role: 'system', content: 'be brief' });
  });

  it('MLX is a local provider on Apple silicon only', async () => {
    const types = (await api('GET', '/providers/types')).json as { type: string; kind: string; defaultEndpoint: string | null }[];
    expect(types.find((x) => x.type === 'lmstudio')).toMatchObject({ kind: 'local' });
    if (!appleSilicon) {
      expect(types.some((x) => x.type === 'mlx')).toBe(false);
      expect((await api('POST', '/providers', { type: 'mlx' })).json.error.code).toBe('MLX_UNSUPPORTED');
      return;
    }
    expect(types.find((x) => x.type === 'mlx')).toMatchObject({ kind: 'local', needsKey: false, defaultEndpoint: 'http://127.0.0.1:8080/v1' });
    const p = (await api('POST', '/providers', { type: 'mlx', endpoint: `${fakeUrl}/mlx/v1` })).json;
    expect(p).toMatchObject({ id: 'mlx', type: 'mlx', kind: 'local', status: 'no-key-needed', dataTransferAllowed: null });
    expect(p.lastError).toBeNull();
    expect((await api('POST', '/providers/mlx/test')).json).toMatchObject({ ok: true, models: ['mlx-community/Qwen2.5-Coder-7B-Instruct-4bit'] });
    const id = encodeURIComponent('mlx:mlx-community/Qwen2.5-Coder-7B-Instruct-4bit');
    expect((await api('GET', `/models/${id}`)).json).toMatchObject({ kind: 'local', active: false, remoteId: 'mlx-community/Qwen2.5-Coder-7B-Instruct-4bit' });
    await api('PUT', `/models/${id}/active`, { active: true });
    const r = await run('mlx:mlx-community/Qwen2.5-Coder-7B-Instruct-4bit');
    expect(r.json.text).toBe('mlx(mlx-community/Qwen2.5-Coder-7B-Instruct-4bit): hello');
    // mlx_lm.server ignores JSON mode: KOY asks for JSON in the prompt instead
    const j = await api('POST', '/__test/models/run', { id: 'mlx:mlx-community/Qwen2.5-Coder-7B-Instruct-4bit', input: { messages: [{ role: 'user', content: 'json please' }], json: true } });
    expect(j.status).toBe(200); expect(hits.at(-1)!.body.response_format).toBeUndefined();
  });
});

describe('privacy mode', () => {
  let cloud = '';
  beforeAll(async () => {
    // a cloud provider (OpenAI's API, pointed at the stand-in): KOY must never call it in privacy mode
    const p = (await api('POST', '/providers', { type: 'openai', endpoint: `${fakeUrl}/cloud/v1`, apiKey: 'sk-test', dataTransferAllowed: true })).json;
    cloud = p.id;
    await api('POST', `/providers/${cloud}/test`);
    await api('PUT', '/models/gpt-5-mini/active', { active: true });
  });

  it('is off by default, and then cloud calls go out', async () => {
    expect((await api('GET', '/settings')).json.privacyMode).toBeUndefined();
    expect((await run('gpt-5-mini')).json.text).toBe('cloud(gpt-5-mini): hello');
  });

  it('refuses every cloud model call, naming the switch, and sends nothing', async () => {
    expect((await api('PATCH', '/settings', { privacyMode: true })).json.privacyMode).toBe(true);
    const before = hits.filter((h) => h.url.startsWith('/cloud/')).length;
    const r = await run('gpt-5-mini');
    expect(r.status).toBe(409);
    expect(r.json.error.code).toBe('PRIVACY_MODE');
    expect(r.json.error.message).toMatch(/^Privacy mode is on, so KOY uses local models only and sent nothing to OpenAI\. Turn Privacy mode off \(Settings → Privacy, or the lock in the status bar\)/);
    // nor a connection test or model list from the cloud provider
    expect((await api('POST', `/providers/${cloud}/test`)).json).toMatchObject({ ok: false, message: expect.stringContaining('Privacy mode is on') });
    expect(hits.filter((h) => h.url.startsWith('/cloud/')).length).toBe(before);
    // routing never offers a cloud model, and says why
    const bal = (await api('GET', '/routing/profiles/performance/resolve')).json;
    expect(bal.candidates.find((c: any) => c.modelId === 'gpt-5-mini')).toMatchObject({ eligible: false, note: 'privacy mode is on — local models only' });
    expect(bal.modelId).not.toBe('gpt-5-mini');
  });

  it('lets local calls through: a server on this computer (llama.cpp) and MLX', async () => {
    const r = await run('qwen2.5-coder-7b-instruct-q4_k_m.gguf', 'still here?');
    expect(r.status).toBe(200);
    expect(r.json.text).toBe('llama(qwen2.5-coder-7b-instruct-q4_k_m.gguf): still here?');
    if (appleSilicon) expect((await run('mlx:mlx-community/Qwen2.5-Coder-7B-Instruct-4bit')).json.text).toMatch(/^mlx\(/);
    // Auto (chat's lightest-first order) keeps to local models too
    const auto = (await api('GET', '/__test/models/autoCandidates')).json.map((m: any) => m.id);
    expect(auto).toContain('qwen2.5-coder-7b-instruct-q4_k_m.gguf'); expect(auto).not.toContain('gpt-5-mini');
  });

  it('a custom provider elsewhere than this computer counts as cloud', async () => {
    const p = (await api('POST', '/providers', { type: 'custom', name: 'Notebook', endpoint: 'https://notebook.invalid/v1', apiKey: 'k', dataTransferAllowed: true })).json;
    await api('POST', `/providers/${p.id}/models`, { id: 'remote-coder' });
    await api('PUT', '/models/remote-coder/active', { active: true });
    expect((await run('remote-coder')).json.error).toMatchObject({ code: 'PRIVACY_MODE' });
  });

  it('turned off, cloud calls work again', async () => {
    await api('PATCH', '/settings', { privacyMode: false });
    expect((await run('gpt-5-mini')).json.text).toBe('cloud(gpt-5-mini): hello');
    expect((await api('PATCH', '/settings', { privacyMode: 'yes' })).status).toBe(400);
  });
});

describe('cost meter', () => {
  beforeAll(async () => {
    const repo = fs.mkdtempSync(path.join(os.tmpdir(), 'koy-cost-'));
    execSync('git init -q -b main && git config user.email t@t && git config user.name t && git commit -q --allow-empty -m init', { cwd: repo });
    pid = (await api('POST', '/projects/open', { path: repo, isNew: true })).json.project.id;
    await api('POST', '/trust/accept', { mode: 'trust-defaults' });
  });

  it('totals the per-task metering for the session and the month, in USD and approximate VND', async () => {
    const empty = (await api('GET', '/usage/cost')).json;
    expect(empty).toMatchObject({ session: { usd: 0, vnd: 0, tokens: 0, calls: 0 }, month: { usd: 0, vnd: 0 }, usdVndRate: 26000, rateIsDefault: true, defaultUsdVndRate: 26000, approximate: true });
    expect(empty.month.month).toMatch(/^\d{4}-\d{2}$/);
    const a = (await api('POST', '/tasks', { goal: 'Add a greeting', role: 'coder' })).json;
    const b = (await api('POST', '/tasks', { goal: 'Fix a typo in the readme', role: 'coder' })).json;
    await api('POST', `/tasks/${a.id}/usage`, { tokens: 1200, cost: 0.0125 });
    await api('POST', `/tasks/${b.id}/usage`, { tokens: 800, cost: 0.5 });
    await api('POST', `/tasks/${b.id}/usage`, { minutes: 2 }); // time alone isn't a model call
    const c = (await api('GET', '/usage/cost')).json;
    expect(c.session).toMatchObject({ usd: 0.5125, vnd: 13325, tokens: 2000, calls: 2 });
    expect(c.month).toMatchObject({ usd: 0.5125, vnd: 13325, tokens: 2000, calls: 2 });
    // the same numbers as the tasks' own budgets
    expect((await api('GET', `/tasks/${a.id}`)).json.budget.costUsed + (await api('GET', `/tasks/${b.id}`)).json.budget.costUsed).toBeCloseTo(0.5125, 6);
  });

  it('uses the rate the user sets', async () => {
    expect((await api('PATCH', '/settings', { usdVndRate: 24000 })).json.usdVndRate).toBe(24000);
    expect((await api('GET', '/usage/cost')).json).toMatchObject({ usdVndRate: 24000, rateIsDefault: false, session: { vnd: 12300 }, month: { vnd: 12300 } });
    expect((await api('PATCH', '/settings', { usdVndRate: 0 })).status).toBe(400);
    await api('PATCH', '/settings', { usdVndRate: null });
    expect((await api('GET', '/usage/cost')).json).toMatchObject({ usdVndRate: 26000, rateIsDefault: true });
  });

  it('keeps the month across a restart; the session starts again', async () => {
    const data = srv.ctx.cfg.dataDir;
    await srv.close();
    srv = await startServer({ env: 'development', dataDir: data, port: 0, token: 't', stubLlm: false, runAgents: false, ollamaBin: null });
    const c = (await api('GET', '/usage/cost')).json;
    expect(c.session).toMatchObject({ usd: 0, calls: 0 });
    expect(c.month).toMatchObject({ usd: 0.5125, calls: 2 });
  });
});
