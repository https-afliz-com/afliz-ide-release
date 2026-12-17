/**
 * Autoscale (crates/koy-gateway/src/autoscale.rs): agent tasks scale with how busy the computer is. Busy → fewer tasks
 * run: new ones wait in the queue and the one that started last is paused back to it. Room again → the limit rises and
 * the queue moves. The load is faked (POST /__test/autoscale) and the scaler stepped by hand; the model is held so the
 * tasks are really running while it acts.
 */
import { describe, it, expect, beforeAll, afterAll } from 'vitest';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { execSync } from 'node:child_process';
import { startServer, type RunningServer } from '../gateway';

let srv: RunningServer; let pid = '';
async function api(method: string, url: string, body?: unknown) {
  const r = await fetch(`${srv.url}/api/v1${url}`, { method, headers: { authorization: 'Bearer t', 'content-type': 'application/json', 'x-koy-project-id': pid }, body: body ? JSON.stringify(body) : undefined });
  const text = await r.text(); return { status: r.status, json: text ? JSON.parse(text) : null };
}
const until = async (fn: () => Promise<boolean>, ms = 20_000) => { const t = Date.now(); while (!(await fn())) { if (Date.now() - t > ms) throw new Error('timed out'); await new Promise((r) => setTimeout(r, 100)); } };
const task = async (id: string) => (await api('GET', `/tasks/${id}`)).json;
const load = (cpu: number, freeMem = 0.5) => api('POST', '/__test/autoscale', { cpu, freeMem });
const step = async () => (await api('POST', '/__test/autoscale', { step: true })).json;
const busy = () => load(97, 0.4);
const roomy = () => load(20, 0.6);
let release = false;

beforeAll(async () => {
  const repo = fs.mkdtempSync(path.join(os.tmpdir(), 'koy-autoscale-'));
  fs.mkdirSync(path.join(repo, 'src')); fs.writeFileSync(path.join(repo, 'src/a.js'), 'export const a = 1;\n');
  fs.writeFileSync(path.join(repo, 'package.json'), JSON.stringify({ name: 'a', type: 'module' }));
  execSync('git init -q -b main && git config user.email t@t && git config user.name t && git add -A && git commit -q -m init', { cwd: repo });
  srv = await startServer({ dataDir: fs.mkdtempSync(path.join(os.tmpdir(), 'koy-autoscale-data-')), port: 0, token: 't', stubLlm: true });
  pid = (await api('POST', '/projects/open', { path: repo, isNew: true })).json.project.id;
  await api('POST', '/trust/accept', { mode: 'trust-defaults' });
  // The model holds "slow" tasks until the test releases them (a task that is really running), then the stub answers.
  const run = srv.ctx.models.run.bind(srv.ctx.models);
  srv.ctx.models.run = async (id, input, meta) => {
    if (/GOAL: slow/.test(String(input.messages[0]?.content))) while (!release) await new Promise((r) => setTimeout(r, 50));
    return run(id, input, meta);
  };
});
afterAll(async () => { release = true; await api('POST', '/__test/autoscale', { reset: true }); await srv?.close(); });

const mk = async (goal: string) => (await api('POST', '/tasks', { goal, role: 'implement', scopePaths: ['src/**'], approvalPolicy: 'final-only' })).json.id as string;

describe('autoscale: agent tasks scale with the computer\'s load', () => {
  it('is on by default and reports the load and the limit', async () => {
    await api('POST', '/__test/autoscale', { reset: true, cpu: 20, freeMem: 0.6 }); await step();
    const s = (await api('GET', '/system/load')).json;
    expect(s).toMatchObject({ enabled: true, running: 0, cpu: 20, freeMemory: 60 });
    expect(s.limit).toBe(s.max); expect(s.max).toBeGreaterThanOrEqual(2);
  });

  it('busy: the newest running task is paused back to the queue, and new ones wait', async () => {
    const a = await mk('slow A'); await until(async () => (await task(a)).status === 'running');
    const b = await mk('slow B'); await until(async () => (await task(b)).status === 'running');
    // Busy for one sample: nothing yet. Two in a row: the limit drops below what runs, and the newest (B) is paused.
    await busy();
    expect((await step()).action).toBe('none');
    const r = await step();
    expect(r).toMatchObject({ action: 'paused', taskId: b, limit: 1 });
    const pb = await task(b);
    expect(pb.status).toBe('queued');
    expect(pb.nextAction).toMatch(/^Paused: the computer is busy \(CPU 97%, 40% of memory free\)/);
    expect(((await api('GET', `/tasks/${b}/events`)).json as any[]).some((e) => e.kind === 'task.paused')).toBe(true);
    expect((await task(a)).status).toBe('running'); // never the last one
    // A new task waits in the queue while the limit is reached.
    const c = await mk('slow C');
    await until(async () => /^Waiting for the computer: 1 agent task running/.test((await task(c)).nextAction));
    expect((await task(c)).status).toBe('queued');
    // Still busy, one running: no more pauses (at least one keeps going).
    expect((await step()).action).toBe('lowered');
    expect((await task(a)).status).toBe('running');
    expect((await api('GET', '/system/load')).json).toMatchObject({ running: 1, limit: 1, waiting: 2 });

    // Room again for three samples: the limit rises step by step and the queue moves — B goes on first.
    await roomy();
    await step(); await step();
    expect(await step()).toMatchObject({ action: 'raised', limit: 2 });
    await until(async () => (await task(b)).status === 'running');
    expect((await task(c)).status).toBe('queued');
    await step(); await step();
    expect(await step()).toMatchObject({ action: 'raised', limit: 3 });
    await until(async () => (await task(c)).status === 'running');

    // Paused work isn't lost: B finishes like any task.
    release = true;
    for (const id of [a, b, c]) await until(async () => ['done', 'failed'].includes((await task(id)).status));
    for (const id of [a, b, c]) expect((await task(id)).status, id).toBe('done');
  });

  it('still busy: a paused task goes on once the one before it finishes (the limit never has to rise)', async () => {
    // A Mac with little free memory stays "busy" for good — it never gets roomy, so the limit never rises. The queue
    // still moves under the limit: when a task finishes, and on every sample while nothing fills the room (a pause
    // that raced the finish is picked up there).
    release = false;
    await api('POST', '/__test/autoscale', { reset: true });
    const a = await mk('slow F'); await until(async () => (await task(a)).status === 'running');
    const b = await mk('slow G'); await until(async () => (await task(b)).status === 'running');
    await busy(); await step();
    expect(await step()).toMatchObject({ action: 'paused', taskId: b, limit: 1 });
    release = true;
    for (const id of [a, b]) await until(async () => ['done', 'failed'].includes((await task(id)).status));
    for (const id of [a, b]) expect((await task(id)).status, id).toBe('done');
    expect((await api('GET', '/system/load')).json).toMatchObject({ running: 0, limit: 1, waiting: 0 });
  });

  it('off in Settings: no limit, nothing paused', async () => {
    release = false;
    await api('POST', '/__test/autoscale', { reset: true, cpu: 97, freeMem: 0.4 });
    expect((await api('PATCH', '/settings', { autoscale: false })).status).toBe(200);
    await busy(); await step(); await step();
    const a = await mk('slow D'); const b = await mk('slow E');
    await until(async () => (await task(a)).status === 'running' && (await task(b)).status === 'running');
    expect((await step()).action).toBe('off');
    expect((await task(b)).status).toBe('running');
    expect((await api('GET', '/system/load')).json.enabled).toBe(false);
    release = true;
    for (const id of [a, b]) await until(async () => ['done', 'failed'].includes((await task(id)).status));
    await api('PATCH', '/settings', { autoscale: true });
  });
});
