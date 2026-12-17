import { describe, it, expect, beforeAll, afterAll } from 'vitest';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import http from 'node:http';
import type { AddressInfo } from 'node:net';
import { startServer, type RunningServer } from '../gateway';

/** A fake Ollama whose /api/pull streams progress slowly (1 MB a tick), leaving a "-partial" blob while it runs. */
const models = fs.mkdtempSync(path.join(os.tmpdir(), 'koy-ollama-models-'));
const pulls: string[] = [];
let fake: http.Server; let srv: RunningServer; let base = '';
beforeAll(async () => {
  fs.mkdirSync(path.join(models, 'blobs'), { recursive: true });
  fake = http.createServer((req, res) => {
    if (req.url === '/api/version') { res.writeHead(200, { 'content-type': 'application/json' }); return res.end('{"version":"0.12.0"}'); }
    if (req.url === '/api/tags') { res.writeHead(200, { 'content-type': 'application/json' }); return res.end('{"models":[]}'); }
    if (req.url === '/api/pull') {
      let body = ''; req.on('data', (c) => (body += c)); req.on('end', () => {
        pulls.push(JSON.parse(body).model);
        fs.writeFileSync(path.join(models, 'blobs', 'sha256-abc-partial'), 'x');
        res.writeHead(200, { 'content-type': 'application/x-ndjson' });
        let done = pulls.length > 1 ? 50 : 0; // a resumed pull continues from what was downloaded
        const t = setInterval(() => {
          done += 1;
          if (res.destroyed) return clearInterval(t);
          res.write(`${JSON.stringify({ status: 'pulling abc', total: 100e6, completed: done * 1e6 })}\n`);
          if (done >= 100) { clearInterval(t); res.end(`${JSON.stringify({ status: 'success' })}\n`); }
        }, 20);
        res.on('close', () => clearInterval(t));
      });
      return;
    }
    res.writeHead(404); res.end();
  });
  base = await new Promise((r) => fake.listen(0, '127.0.0.1', () => r(`http://127.0.0.1:${(fake.address() as AddressInfo).port}`)));
  srv = await startServer({ dataDir: fs.mkdtempSync(path.join(os.tmpdir(), 'koy-ollama-')), port: 0, token: 't', stubLlm: true, runAgents: false, ollamaBin: null, ollamaModelsDir: models });
  await api('PATCH', '/providers/ollama', { endpoint: base });
});
afterAll(async () => { await srv.close(); fake.close(); });
const api = async (m: string, u: string, b?: unknown) => {
  const r = await fetch(`${srv.url}/api/v1${u}`, { method: m, headers: { authorization: 'Bearer t', 'content-type': 'application/json' }, body: b ? JSON.stringify(b) : undefined });
  return { status: r.status, json: await r.json() as any };
};
const pull = async (name: string) => ((await api('GET', '/ollama')).json.pulls as any[]).find((p) => p.name === name);
const until = async (fn: () => Promise<boolean>) => { for (let i = 0; i < 200; i++) { if (await fn()) return; await new Promise((r) => setTimeout(r, 25)); } throw new Error('timeout'); };

describe('Ollama downloads: pause, resume, cancel', () => {
  it('pauses (keeps the part), resumes from it, and finishes', async () => {
    expect((await api('POST', '/ollama/pull', { name: 'qwen2.5-coder:7b' })).status).toBe(202);
    await until(async () => ((await pull('qwen2.5-coder:7b'))?.completed ?? 0) > 3e6);
    expect((await api('POST', '/ollama/pull/pause', { name: 'qwen2.5-coder:7b' })).json).toMatchObject({ paused: true, status: 'paused', done: false });
    const at = (await pull('qwen2.5-coder:7b')).completed;
    await new Promise((r) => setTimeout(r, 150));
    expect((await pull('qwen2.5-coder:7b')).completed).toBe(at); // really stopped
    expect(fs.existsSync(path.join(models, 'blobs', 'sha256-abc-partial'))).toBe(true); // the part is kept
    expect((await api('POST', '/ollama/pull', { name: 'qwen2.5-coder:7b' })).json).toMatchObject({ status: 'resuming', paused: false });
    await until(async () => (await pull('qwen2.5-coder:7b'))?.status === 'success');
    expect(pulls).toEqual(['qwen2.5-coder:7b', 'qwen2.5-coder:7b']);
  });

  it('cancels a running download and deletes what was downloaded', async () => {
    await api('POST', '/ollama/pull', { name: 'llama3.1:8b' });
    await until(async () => ((await pull('llama3.1:8b'))?.completed ?? 0) > 0);
    expect((await api('POST', '/ollama/pull/cancel', { name: 'llama3.1:8b' })).json).toMatchObject({ status: 'cancelled', done: true });
    expect(fs.existsSync(path.join(models, 'blobs', 'sha256-abc-partial'))).toBe(false);
    expect((await api('POST', '/ollama/pull/pause', { name: 'llama3.1:8b' })).json.error.code).toBe('NOT_DOWNLOADING');
  });
});
