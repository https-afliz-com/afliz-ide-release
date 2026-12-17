import { describe, it, expect, afterAll } from 'vitest';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { execSync } from 'node:child_process';
import { startServer, type RunningServer } from '../gateway';


describe('retries in the app', () => {
  let srv: RunningServer; let pid = '';
  const api = async (m: string, u: string, b?: unknown) => (await fetch(`${srv.url}/api/v1${u}`, { method: m, headers: { authorization: 'Bearer t', 'content-type': 'application/json', 'x-koy-project-id': pid }, body: b ? JSON.stringify(b) : undefined })).json() as Promise<any>;
  const until = async (fn: () => Promise<boolean>) => { for (let i = 0; i < 150 && !(await fn()); i++) await new Promise((r) => setTimeout(r, 100)); };
  afterAll(async () => { await srv?.close(); });

  it('a failed agent task runs again as a new task that knows why the last one failed; the plan follows it', async () => {
    const repo = fs.mkdtempSync(path.join(os.tmpdir(), 'koy-retry-'));
    execSync('git init -q -b main && git config user.email t@t && git config user.name t && mkdir src && echo "export const a = 1;" > src/a.js && git add -A && git commit -q -m init', { cwd: repo });
    srv = await startServer({ dataDir: fs.mkdtempSync(path.join(os.tmpdir(), 'koy-retry-data-')), port: 0, token: 't', stubLlm: true });
    pid = (await api('POST', '/projects/open', { path: repo, isNew: true })).project.id;
    await api('POST', '/trust/accept', { mode: 'trust-defaults' });
    // First attempt: the model finishes without changing anything → "No changes" failure. Later attempts work.
    const run = srv.ctx.models.run.bind(srv.ctx.models); const briefs: string[] = [];
    srv.ctx.models.run = async (id, input, meta) => {
      const brief = String(input.messages[0]?.content ?? ''); briefs.push(brief);
      if (/TASK_ID: t-1\b/.test(brief)) return { text: JSON.stringify({ tool: 'finish', args: { summary: 'nothing to do' } }), inputTokens: 1, outputTokens: 1 };
      return run(id, input, meta);
    };
    const t1 = await api('POST', '/tasks', { goal: 'Write a note about a', role: 'implement', scopePaths: ['src/**'], approvalPolicy: 'final-only' });
    const t2 = await api('POST', '/tasks', { goal: 'Check the note', role: 'review', scopePaths: ['src/**'], dependsOn: [t1.id] });
    await until(async () => !!(await api('GET', `/tasks/${t1.id}`)).retriedBy);
    const failed = await api('GET', `/tasks/${t1.id}`);
    // First the Orchestrator looked into why it failed (t-3); then the retry (t-4) ran with its advice.
    expect(failed).toMatchObject({ status: 'failed', retryNote: 'retrying (attempt 2 of 3)', advisedBy: 't-3', retriedBy: 't-4' });
    expect(await api('GET', '/tasks/t-3')).toMatchObject({ role: 'orchestrator', advisorFor: 't-1', status: 'done' });
    expect(briefs.find((b) => /TASK_ID: t-3\b/.test(b))).toMatch(/Failed: No changes/);
    await until(async () => (await api('GET', '/tasks/t-4')).status === 'done');
    const retry = await api('GET', '/tasks/t-4');
    expect(retry).toMatchObject({ status: 'done', retryOf: 't-1', attempt: 2, goal: 'Write a note about a', role: 'implement' });
    const brief = briefs.find((b) => /TASK_ID: t-4\b/.test(b));
    expect(brief).toMatch(/PREVIOUS ATTEMPT \(t-1, attempt 1\) FAILED: No changes/);
    expect(brief).toMatch(/THE ORCHESTRATOR'S ADVICE/);
    expect((await api('GET', `/tasks/${t2.id}`)).dependsOn).toEqual(['t-4']); // the plan waits on the retry
    srv.ctx.models.run = run;
  });

  it('a duplicate is not retried', async () => {
    const run = srv.ctx.models.run.bind(srv.ctx.models);
    srv.ctx.models.run = async (id, input, meta) => (/GOAL: Same work twice/.test(String(input.messages[0]?.content)) && /TASK_ID: t-6\b/.test(String(input.messages[0]?.content))
      ? { text: JSON.stringify({ tool: 'finish', args: { summary: 'x' } }), inputTokens: 1, outputTokens: 1 } : run(id, input, meta));
    const first = (await api('POST', '/tasks', { goal: 'Same work twice', role: 'implement', scopePaths: ['src/**'], approvalPolicy: 'every-change' })).id; // waits for approval
    await until(async () => (await api('GET', `/tasks/${first}`)).status === 'awaiting-approval');
    // Queuing it again is merged into the first; a draft of the same work, launched by hand, still runs and fails.
    expect((await api('POST', '/tasks', { goal: 'Same work twice', role: 'implement', scopePaths: ['src/**'], approvalPolicy: 'final-only' })).id).toBe(first);
    const second = (await api('POST', '/tasks', { goal: 'Same work twice', role: 'implement', scopePaths: ['src/**'], approvalPolicy: 'final-only', draft: true })).id;
    await api('POST', `/tasks/${second}/launch`);
    await until(async () => (await api('GET', `/tasks/${second}`)).status === 'failed');
    expect((await api('GET', `/tasks/${second}`)).retryNote).toBe(`not retried: a duplicate is already awaiting-approval (${first})`);
    srv.ctx.models.run = run;
  });
});
