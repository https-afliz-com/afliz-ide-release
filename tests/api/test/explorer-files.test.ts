import { describe, it, expect, beforeAll, afterAll } from 'vitest';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { startServer, type RunningServer } from '../gateway';

// The Explorer opens text in the editor, images in the viewer and other binary files as a note — and never writes
// text over a binary file.
let srv: RunningServer; let projectId = ''; let repo = '';
const H = { authorization: 'Bearer test-token', 'content-type': 'application/json' };
async function api(method: string, url: string, body?: unknown) {
  const r = await fetch(`${srv.url}/api/v1${url}`, { method, headers: { ...H, ...(projectId ? { 'x-koy-project-id': projectId } : {}) }, body: body ? JSON.stringify(body) : undefined });
  const text = await r.text();
  return { status: r.status, json: text ? JSON.parse(text) : null };
}
// A 1×1 transparent PNG.
const PNG = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==', 'base64');
const SVG = '<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><rect width="4" height="4"/></svg>\n';

beforeAll(async () => {
  repo = fs.mkdtempSync(path.join(os.tmpdir(), 'koy-files-'));
  fs.writeFileSync(path.join(repo, 'a.ts'), 'export const a = 1;\n');
  fs.writeFileSync(path.join(repo, 'logo.png'), PNG);
  fs.writeFileSync(path.join(repo, 'icon.svg'), SVG);
  fs.writeFileSync(path.join(repo, 'data.bin'), Buffer.from([0, 1, 2, 255, 0, 7]));
  srv = await startServer({ dataDir: fs.mkdtempSync(path.join(os.tmpdir(), 'koy-data-')), port: 0, token: 'test-token', stubLlm: true });
  projectId = (await api('POST', '/projects/open', { path: repo, isNew: true })).json.project.id;
});
afterAll(async () => { await srv.close(); });

describe('Explorer: opening files', () => {
  it('text comes back as text', async () => {
    expect((await api('GET', '/fs/content?path=a.ts')).json).toMatchObject({ content: 'export const a = 1;\n', binary: false, size: 20 });
  });
  it('an image comes back for the viewer: binary, its MIME type and its bytes', async () => {
    const r = (await api('GET', '/fs/content?path=logo.png')).json;
    expect(r).toMatchObject({ content: '', binary: true, mime: 'image/png', size: PNG.length });
    expect(Buffer.from(r.data, 'base64').equals(PNG)).toBe(true);
  });
  it('an SVG is an image and still text (its source can be edited)', async () => {
    expect((await api('GET', '/fs/content?path=icon.svg')).json).toMatchObject({ content: SVG, binary: false, mime: 'image/svg+xml' });
    expect((await api('PUT', '/fs/content', { path: 'icon.svg', content: SVG.replace('4"/>', '3"/>') })).status).toBe(200);
  });
  it('another binary file: only its size, no data', async () => {
    const r = (await api('GET', '/fs/content?path=data.bin')).json;
    expect(r).toMatchObject({ content: '', binary: true, size: 6 }); expect(r.data).toBeUndefined(); expect(r.mime).toBeUndefined();
  });
  it('never writes text over a binary file', async () => {
    const r = await api('PUT', '/fs/content', { path: 'logo.png', content: 'oops' });
    expect(r.status).toBe(409); expect(r.json.error.code).toBe('BINARY_FILE');
    expect(fs.readFileSync(path.join(repo, 'logo.png')).equals(PNG)).toBe(true);
  });
});
