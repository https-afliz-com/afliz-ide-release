import { describe, it, expect, beforeAll, afterAll } from 'vitest';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import http from 'node:http';
import { execSync } from 'node:child_process';
import type { AddressInfo } from 'node:net';
import { startServer, type RunningServer } from '../gateway';
import { fakeOllamaModels } from './helpers';

/** A fake Ollama that replays a fixed script of agent replies and records what it was sent. */
const script = [
  { tool: 'write_file', args: { path: 'src/math.js', content: 'oops' } },        // existing file, not read → refused
  { tool: 'read_file', args: { path: 'src/math.js' } },
  { tool: 'write_file', args: { path: 'docs/notes.md', content: 'x' } },         // outside scope → refused
  { tool: 'write_file', args: { path: '@src/math.js', content: 'export const add = (a, b) => a + b;\nexport const sq = (n) => n * n;\n' } }, // models echo @mentions
  { tool: 'write_file', args: { path: 'src/math.js', content: 'export const add = (a, b) => a + b;\nexport const sq = (n) => n * n;\n' } }, // repeat → not re-run
  { tool: 'run_command', args: { command: 'rm -rf /' } },                        // denied by the tool gateway
  { tool: 'finish', args: { summary: 'Added sq' } },
];
let fake: http.Server; let fakeUrl = ''; const seen: string[] = [];
let srv: RunningServer; let pid = ''; let repo = '';
const call = async (m: string, u: string, b?: unknown) => {
  const r = await fetch(`${srv.url}/api/v1${u}`, { method: m, headers: { authorization: 'Bearer t', 'content-type': 'application/json', 'x-koy-project-id': pid }, body: b ? JSON.stringify(b) : undefined });
  return r.json() as Promise<any>;
};

beforeAll(async () => {
  let i = 0;
  fake = http.createServer((req, res) => {
    let body = ''; req.on('data', (c) => (body += c));
    req.on('end', () => {
      res.writeHead(200, { 'content-type': 'application/json' });
      if (req.url === '/api/tags') return res.end(JSON.stringify({ models: [{ name: 'qwen2.5-coder:1.5b' }] }));
      if (req.url === '/api/chat') {
        const b = JSON.parse(body); seen.push(b.messages.at(-1).content);
        expect(b.format).toBe('json');
        return res.end(JSON.stringify({ message: { content: JSON.stringify(script[Math.min(i++, script.length - 1)]) }, prompt_eval_count: 100, eval_count: 20 }));
      }
      res.end('{}');
    });
  });
  await new Promise<void>((r) => fake.listen(0, '127.0.0.1', () => { fakeUrl = `http://127.0.0.1:${(fake.address() as AddressInfo).port}`; r(); }));
  repo = fs.mkdtempSync(path.join(os.tmpdir(), 'koy-run-'));
  execSync('git init -q -b main && git config user.email t@t && git config user.name t', { cwd: repo });
  fs.mkdirSync(path.join(repo, 'src')); fs.writeFileSync(path.join(repo, 'src/math.js'), 'export const add = (a, b) => a + b;\n');
  execSync('git add -A && git commit -qm init', { cwd: repo });
  srv = await startServer({ env: 'development', dataDir: fs.mkdtempSync(path.join(os.tmpdir(), 'koy-run-data-')), port: 0, token: 't', stubLlm: false, ollamaBin: null, ollamaModelsDir: fakeOllamaModels(['qwen2.5-coder:1.5b']) });
  pid = (await call('POST', '/projects/open', { path: repo, isNew: true })).project.id;
  await call('POST', '/trust/accept', { mode: 'trust-defaults' });
  await call('PATCH', '/providers/ollama', { endpoint: fakeUrl });
});
afterAll(async () => { await srv.close(); fake.close(); });

describe('agent runner (real loop, scripted model)', () => {
  it('enforces read-before-write, scope, loop and shell guards, then stages a reviewable diff', async () => {
    const t = await call('POST', '/tasks', { goal: 'Add sq()', role: 'coder', profile: 'private-local', approvalPolicy: 'every-change' });
    expect(t.status).toBe('running');
    for (let i = 0; i < 100 && (await call('GET', `/tasks/${t.id}`)).status === 'running'; i++) await new Promise((r) => setTimeout(r, 50));
    const done = await call('GET', `/tasks/${t.id}`);
    expect(done.status).toBe('awaiting-approval');
    // Every model call is metered against the budget (the script plus the finish that confirms the self-check).
    expect(done.budget.tokensUsed).toBe(120 * (script.length + 1));

    const results = seen.join('\n');
    expect(results).toContain('already exists — read_file it first');
    expect(results).toContain('outside the task scope');
    expect(results).toContain('You already did exactly that');
    expect(results).toContain('Denied');

    const [cs] = await call('GET', `/changesets?taskId=${t.id}`);
    expect(cs.files.map((f: any) => f.path)).toEqual(['src/math.js']);
    expect(cs.files[0].patch).toContain('+export const sq = (n) => n * n;');
    expect(cs.files[0].patch).not.toContain('-export const add'); // minimal git diff, not a whole-file rewrite
    // The user's branch is untouched until approval.
    expect(fs.readFileSync(path.join(repo, 'src/math.js'), 'utf8')).not.toContain('sq');
    // Approving the change (Source Control's "Approve & commit") is the review the task waited for: it finishes —
    // no second "Approve" on the task — so a plan's next step can start.
    expect((await fetch(`${srv.url}/api/v1/changesets/${cs.id}/approve`, { method: 'POST', headers: { authorization: 'Bearer t', 'content-type': 'application/json', 'x-koy-project-id': pid }, body: JSON.stringify({ stepUp: true }) })).status).toBe(200);
    for (let i = 0; i < 100 && ['awaiting-approval', 'running'].includes((await call('GET', `/tasks/${t.id}`)).status); i++) await new Promise((r) => setTimeout(r, 50));
    expect((await call('GET', `/tasks/${t.id}`)).status).not.toBe('awaiting-approval');
    expect(fs.readFileSync(path.join(repo, 'src/math.js'), 'utf8')).toContain('sq');
  });
});
