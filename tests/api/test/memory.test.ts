import { describe, it, expect, afterAll } from 'vitest';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { execSync } from 'node:child_process';
import { startServer, type RunningServer } from '../gateway';

const tmp = (p: string) => fs.mkdtempSync(path.join(os.tmpdir(), p));

describe('agents use what they learned, every session', () => {
  let srv: RunningServer; let pid = '';
  const api = async (m: string, u: string, b?: unknown) => {
    const r = await fetch(`${srv.url}/api/v1${u}`, { method: m, headers: { authorization: 'Bearer t', 'content-type': 'application/json', ...(pid ? { 'x-koy-project-id': pid } : {}) }, body: b ? JSON.stringify(b) : undefined });
    return r.json() as Promise<any>;
  };
  afterAll(async () => { await srv?.close(); });

  it('a preference said in chat reaches the Orchestrator and every agent; the API only ever shows counts', async () => {
    const repo = tmp('koy-mem-repo-');
    execSync('git init -q -b main && git config user.email t@t && git config user.name t', { cwd: repo });
    fs.writeFileSync(path.join(repo, 'package.json'), JSON.stringify({ name: 'm', type: 'module', scripts: { test: 'node --test' } }));
    execSync('git add -A && git commit -q -m init', { cwd: repo });
    srv = await startServer({ dataDir: tmp('koy-mem-data-'), port: 0, token: 't', stubLlm: true });
    // Capture what the models are told.
    const systems: string[] = []; const briefs: string[] = [];
    const complete = srv.ctx.models.completeAuto.bind(srv.ctx.models); const one = srv.ctx.models.complete.bind(srv.ctx.models); const run = srv.ctx.models.run.bind(srv.ctx.models);
    srv.ctx.models.completeAuto = async (input, meta) => { systems.push(String(input.system ?? '')); return complete(input, meta); };
    srv.ctx.models.complete = async (id, input: any, meta) => { if (typeof input === 'object') systems.push(String(input.system ?? '')); return one(id, input, meta); };
    srv.ctx.models.run = async (id, input, meta) => { briefs.push(String(input.messages[0]?.content ?? '')); return run(id, input, meta); };

    pid = (await api('POST', '/projects/open', { path: repo, isNew: true })).project.id;
    await api('POST', '/trust/accept', { mode: 'trust-defaults' });
    const s = (await api('GET', '/chat/sessions'))[0];
    await api('POST', `/chat/sessions/${s.id}/messages`, { text: 'From now on never add comments to the code.' });
    await api('POST', `/chat/sessions/${s.id}/messages`, { text: 'What does this project do' });
    expect(systems.at(-1)).toContain('never add comments to the code');
    expect(systems.at(-1)).toContain('Modules: ESM'); // learned when the project opened

    const task = await api('POST', '/tasks', { goal: 'Write a note about the project', role: 'implement', scopePaths: ['notes/**'], approvalPolicy: 'final-only' });
    for (let i = 0; i < 100 && !['done', 'failed'].includes((await api('GET', `/tasks/${task.id}`)).status); i++) await new Promise((r) => setTimeout(r, 100));
    expect(briefs.find((b) => b.includes(`TASK_ID: ${task.id}`))).toContain('never add comments to the code');

    const status = await api('GET', '/memory');
    expect(status.enabled).toBe(true); expect(status.preferences).toBe(1);
    expect(JSON.stringify(status)).not.toMatch(/comments|ESM/);
    expect(JSON.stringify(await api('GET', '/settings'))).not.toMatch(/never add comments/);
    await api('POST', '/memory/forget');
    expect((await api('GET', '/memory')).preferences).toBe(0);
  });
});
