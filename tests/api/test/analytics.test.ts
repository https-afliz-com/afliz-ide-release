import { describe, it, expect, beforeAll, afterAll } from 'vitest';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import { startServer, type RunningServer } from '../gateway';
import { aflizSignature } from './signing';

const tmp = (p: string) => fs.mkdtempSync(path.join(os.tmpdir(), p));
let srv: RunningServer; let ga: http.Server; const hits: { url: string; body: any }[] = [];
const api = async (m: string, u: string, b?: unknown) => {
  const r = await fetch(`${srv.url}/api/v1${u}`, { method: m, headers: { authorization: 'Bearer t', 'content-type': 'application/json', 'x-koy-client': 'cli' }, body: b ? JSON.stringify(b) : undefined });
  return r.json() as Promise<any>;
};
beforeAll(async () => {
  ga = http.createServer((q, r) => { let b = ''; q.on('data', (c) => (b += c)); q.on('end', () => { hits.push({ url: q.url!, body: JSON.parse(b) }); r.statusCode = 204; r.end(); }); });
  await new Promise<void>((ok) => ga.listen(0, '127.0.0.1', ok));
  process.env.KOY_GA_URL = `http://127.0.0.1:${(ga.address() as any).port}/mp/collect`;
  process.env.AFLIZ_SIGNATURE = aflizSignature(['analytics']); // Afliz's own computer
  srv = await startServer({ dataDir: tmp('koy-analytics-'), port: 0, token: 't', stubLlm: true });
});
afterAll(async () => { await srv.close(); ga.close(); delete process.env.KOY_GA_URL; process.env.AFLIZ_SIGNATURE = ''; });

describe('click analytics', () => {
  it('the data is read only through the CLI', async () => {
    const app: any = await (await fetch(`${srv.url}/api/v1/analytics/events`, { headers: { authorization: 'Bearer t' } })).json();
    expect(app.error.code).toBe('CLI_ONLY');
  });
  it('records nothing until usage sharing is on', async () => {
    expect(await api('POST', '/analytics/events', { events: [{ target: 'Run', view: 'agents' }] })).toEqual({ accepted: 0 });
    expect(await api('GET', '/analytics/events')).toEqual([]);
  });
  it('keeps clicks on this device (labels cleaned, secrets scrubbed), summarises them and deletes them', async () => {
    await api('PATCH', '/settings', { telemetryConsent: true });
    expect(await api('POST', '/analytics/events', { events: [
      { target: 'Manage Agents', view: 'agents' }, { target: 'Manage Agents', view: 'agents' }, { target: 'Run  plan', view: 'Tasks View' },
      { target: 'token ghp_abcdefghijklmnopqrstuvwxyz0123456789', view: 'x' }, { target: '   ' },
    ] })).toEqual({ accepted: 4 });
    const ev = await api('GET', '/analytics/events');
    expect(ev.map((e: any) => [e.name, e.target, e.view])).toEqual([['ui_click', 'Manage Agents', 'agents'], ['ui_click', 'Manage Agents', 'agents'], ['ui_click', 'Run plan', 'tasks_view'], ['ui_click', expect.not.stringMatching(/ghp_abc/), 'x']]);
    expect((await api('GET', '/analytics/summary')).targets[0]).toEqual({ key: 'Manage Agents', count: 2 });
    // The Analytics agent pulls them: summary, then they're gone.
    expect(srv.ctx.analytics.drain()).toMatchObject({ deleted: 4, summary: { events: 4, views: expect.arrayContaining([{ key: 'agents', count: 2 }]) } });
    expect(await api('GET', '/analytics/events')).toEqual([]);
  });
  it('insights: create, read, update, delete', async () => {
    const i = await api('POST', '/analytics/insights', { text: 'People open Manage Agents more than Tasks' });
    expect(i).toMatchObject({ source: 'you', text: 'People open Manage Agents more than Tasks' });
    expect((await api('PUT', `/analytics/insights/${i.id}`, { text: 'Manage Agents is the most visited view' })).text).toBe('Manage Agents is the most visited view');
    expect((await api('GET', '/analytics/insights')).map((x: any) => x.id)).toEqual([i.id]);
    expect(await api('DELETE', `/analytics/insights/${i.id}`)).toEqual({ ok: true });
    expect((await api('DELETE', `/analytics/insights/${i.id}`)).error.code).toBe('NOT_FOUND');
  });
  it('Google Analytics 4 for this device: measurement ID + API secret (encrypted), events sent in batches', async () => {
    expect((await api('PUT', '/analytics/ga', { measurementId: 'not-an-id' })).error).toBeTruthy();
    expect(await api('PUT', '/analytics/ga', { measurementId: 'G-4HYHE9BT9S', apiSecret: 'sekret-123456' })).toEqual({ measurementId: 'G-4HYHE9BT9S', secretSet: true, ready: true, via: 'device' });
    expect(JSON.stringify(await api('GET', '/settings'))).not.toMatch(/sekret/);
    expect(await api('POST', '/analytics/ga/test')).toMatchObject({ ok: true });
    expect(hits.at(-1)!.url).toBe('/mp/collect?measurement_id=G-4HYHE9BT9S&api_secret=sekret-123456');
    expect(hits.at(-1)!.body).toMatchObject({ client_id: expect.stringMatching(/^\d+\.\d+$/), events: [{ name: 'koy_test', params: { target: 'Settings test', view: 'settings' } }] });
    const from = hits.length;
    await api('POST', '/analytics/events', { events: Array.from({ length: 30 }, (_, i) => ({ target: `Button ${i}`, view: 'agents' })) });
    await srv.ctx.analytics.flush(); await new Promise((r) => setTimeout(r, 200));
    const sent = hits.slice(from).map((h) => h.body.events.filter((e: any) => e.name === 'ui_click').length);
    expect(sent.reduce((a, b) => a + b, 0)).toBe(30); expect(Math.max(...sent)).toBeLessThanOrEqual(25);
    // Sharing off: nothing is sent.
    await api('PATCH', '/settings', { telemetryConsent: false });
    expect(await api('POST', '/analytics/ga/test')).toMatchObject({ ok: false, message: expect.stringMatching(/sharing is off/) });
  });
});
