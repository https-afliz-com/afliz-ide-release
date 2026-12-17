import { describe, it, expect, beforeAll, afterAll } from 'vitest';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import http from 'node:http';
import type { AddressInfo } from 'node:net';
import { startServer, type RunningServer } from '../gateway';
import { fakeOllamaModels } from './helpers';

/**
 * Files attached in chat (dropped, pasted or picked): they go to the model with the question — text as text, images
 * as images to a model that can see them — and are never copied into the project. A fake Ollama records what each
 * model was sent: llava sees images, qwen2.5-coder doesn't.
 */
let fake: http.Server; let srv: RunningServer; let pid = ''; let proj = '';
const requests: { model: string; last: any; all: any[] }[] = [];
const call = async (m: string, u: string, b?: unknown) => {
  const r = await fetch(`${srv.url}/api/v1${u}`, { method: m, headers: { authorization: 'Bearer t', 'content-type': 'application/json', 'x-koy-project-id': pid }, body: b ? JSON.stringify(b) : undefined });
  const text = await r.text(); return { status: r.status, json: text ? JSON.parse(text) : null };
};
const PNG = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 1, 2, 3, 4]).toString('base64');
const log = { name: 'vite.log', kind: 'text', size: 31, text: 'ERROR boom at src/App.tsx:12\n' };
const shot = { name: 'loi-man-hinh.png', kind: 'image', size: 12, mime: 'image/png', data: PNG };

beforeAll(async () => {
  fake = http.createServer((req, res) => {
    let body = ''; req.on('data', (c) => (body += c));
    req.on('end', () => {
      res.setHeader('content-type', 'application/json');
      if (req.url !== '/api/chat') return res.end(JSON.stringify({ models: [], version: 'fake' }));
      const b = JSON.parse(body); requests.push({ model: b.model, last: b.messages.at(-1), all: b.messages });
      const text = `answer from ${b.model}`;
      if (!b.stream) return res.end(JSON.stringify({ message: { content: text }, prompt_eval_count: 5, eval_count: 3 }));
      res.write(JSON.stringify({ message: { content: text }, done: false }) + '\n');
      res.end(JSON.stringify({ message: { content: '' }, done: true, eval_count: 3 }) + '\n');
    });
  });
  const url = await new Promise<string>((r) => fake.listen(0, '127.0.0.1', () => r(`http://127.0.0.1:${(fake.address() as AddressInfo).port}`)));
  proj = fs.mkdtempSync(path.join(os.tmpdir(), 'koy-chatfiles-proj-'));
  fs.writeFileSync(path.join(proj, 'README.md'), '# app\n');
  srv = await startServer({ env: 'development', dataDir: fs.mkdtempSync(path.join(os.tmpdir(), 'koy-chatfiles-')), port: 0, token: 't', stubLlm: false, ollamaBin: null, mailDriver: 'file',
    ollamaModelsDir: fakeOllamaModels(['qwen2.5-coder:7b', 'llava:7b']) });
  pid = (await call('POST', '/projects/open', { path: proj, isNew: true })).json.project.id;
  await call('PATCH', '/providers/ollama', { endpoint: url });
  for (const m of (await call('GET', '/models')).json) if (m.providerId === 'ollama' && !m.active) await call('PUT', `/models/${encodeURIComponent(m.id)}/active`, { active: true });
});
afterAll(async () => { await call('PUT', '/__test/auto-candidates', { ids: null }); await srv.close(); fake.close(); });

describe('files attached in chat', () => {
  it('text goes to the model as text and images as images, to a model that can see them', async () => {
    const s = (await call('POST', '/chat/sessions', {})).json;
    const r = await call('POST', `/chat/sessions/${s.id}/messages`, { text: 'Fix the error on this screen', attachments: [log, shot] });
    expect(r.status).toBe(200);
    const q = requests.at(-1)!;
    expect(q.model).toBe('llava:7b');
    expect(q.last.content).toContain('Fix the error on this screen');
    expect(q.last.content).toContain('[Files attached to this message — not in the project]');
    expect(q.last.content).toContain('--- vite.log (text, 31 B) ---\nERROR boom at src/App.tsx:12');
    expect(q.last.content).toContain('--- loi-man-hinh.png (image, 12 B) ---');
    expect(q.last.images).toEqual([PNG]);
    // The session keeps the names, not the contents; nothing lands in the project.
    const user = r.json.session.messages.find((m: any) => m.role === 'user');
    expect(user.attachments).toEqual([{ name: 'vite.log', kind: 'text', size: 31 }, { name: 'loi-man-hinh.png', kind: 'image', size: 12 }]);
    expect(JSON.stringify(r.json.session)).not.toContain(PNG);
    expect(fs.existsSync(path.join(proj, 'vite.log')) || fs.existsSync(path.join(proj, 'loi-man-hinh.png'))).toBe(false);
    expect(fs.readFileSync(path.join(proj, r.json.session.filePath), 'utf8')).toContain('_Attached: vite.log, loi-man-hinh.png_');

    // A follow-up question still has them.
    await call('POST', `/chat/sessions/${s.id}/messages`, { text: 'and what about line 12?' });
    const f = requests.at(-1)!;
    const first = f.all.find((m: any) => m.role === 'user' && m.content.startsWith('Fix the error'));
    expect(first.content).toContain('ERROR boom'); expect(first.images).toEqual([PNG]);
    expect(f.last.images).toBeUndefined();
  });

  it("a model that can't see images gets the text, and the chat says so", async () => {
    await call('PUT', '/__test/auto-candidates', { ids: ['qwen2.5-coder:7b'] });
    const s = (await call('POST', '/chat/sessions', {})).json;
    const r = await call('POST', `/chat/sessions/${s.id}/messages`, { text: '', attachments: [shot, { name: 'report.pdf', kind: 'pdf', size: 2048 }] });
    expect(r.status).toBe(200);
    const q = requests.at(-1)!;
    expect(q.model).toBe('qwen2.5-coder:7b');
    expect(q.last.images).toBeUndefined();
    expect(q.last.content).toContain("this model can't see images: loi-man-hinh.png");
    expect(q.last.content).toContain("--- report.pdf (pdf, 2 KB) ---\n(Attached only: KOY doesn't read PDFs yet");
    const user = r.json.session.messages.find((m: any) => m.role === 'user');
    expect(user.text).toBe('');
    expect(user.attachments).toEqual([{ name: 'loi-man-hinh.png', kind: 'image', size: 12, note: 'not-seen' }, { name: 'report.pdf', kind: 'pdf', size: 2048, note: 'not-read' }]);
    expect(r.json.session.title).toBe('loi-man-hinh.png, report.pdf');
    await call('PUT', '/__test/auto-candidates', { ids: null });
  });

  it('streams too, with more than the 5 MB other requests may carry', async () => {
    const s = (await call('POST', '/chat/sessions', {})).json;
    const big = { name: 'big.png', kind: 'image', size: 6 * 1024 * 1024, mime: 'image/png', data: Buffer.alloc(6 * 1024 * 1024, 7).toString('base64') };
    const res = await fetch(`${srv.url}/api/v1/chat/sessions/${s.id}/messages/stream`, { method: 'POST', headers: { authorization: 'Bearer t', 'content-type': 'application/json', 'x-koy-project-id': pid }, body: JSON.stringify({ text: 'what is this?', attachments: [big] }) });
    expect(res.status).toBe(200);
    const body = await res.text();
    expect(body).toContain('event: done'); expect(body).not.toContain('event: error');
    expect(requests.at(-1)!.last.images[0].length).toBe(big.data.length);
  });

  it('refuses what is too much, and files with a /command', async () => {
    const s = (await call('POST', '/chat/sessions', {})).json;
    const send = (b: unknown) => call('POST', `/chat/sessions/${s.id}/messages`, b);
    const eleven = Array.from({ length: 11 }, (_, i) => ({ name: `${i}.txt`, kind: 'text', size: 1, text: 'x' }));
    let r = await send({ text: 'hi', attachments: eleven });
    expect(r.status).toBe(400); expect(r.json.error.message).toContain('at most 10 files');
    r = await send({ text: 'hi', attachments: [{ name: 'big.pdf', kind: 'pdf', size: 11 * 1024 * 1024 }] });
    expect(r.status).toBe(400); expect(r.json.error.message).toContain('larger than 10 MB');
    r = await send({ text: 'hi', attachments: [{ name: 'x.png', kind: 'image', mime: 'image/png', size: 3, data: '%%%' }] });
    expect(r.status).toBe(400); expect(r.json.error.message).toContain("isn't a readable image");
    r = await send({ text: '/git status', attachments: [log] });
    expect(r.status).toBe(400); expect(r.json.error.code).toBe('FILES_WITH_COMMAND');
    r = await send({ text: '' });
    expect(r.status).toBe(400);
    expect((await call('GET', `/chat/sessions/${s.id}`)).json.messages).toEqual([]);
  });
});
