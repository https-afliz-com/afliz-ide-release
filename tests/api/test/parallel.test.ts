import { describe, it, expect, beforeAll, afterAll } from 'vitest';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import http from 'node:http';
import { execSync } from 'node:child_process';
import type { AddressInfo } from 'node:net';
import { startServer, type RunningServer } from '../gateway';
import { fakeOllamaModels } from './helpers';

/**
 * Several LLM runners at once: one fake server plays DeepSeek (OpenAI-compatible) and Ollama. Every model call takes
 * LATENCY ms, and the server records how many calls of each kind were in flight together and which task made them.
 */
// Long enough that tasks created back to back overlap even on a busy Windows machine (each makes a git worktree).
const LATENCY = 1000;
const live = { cloud: 0, local: 0 }; const peak = { cloud: 0, local: 0 };
const calls: { kind: 'cloud' | 'local'; model: string; note: string; start: number; end: number }[] = [];
let fake: http.Server; let fakeUrl = '';
let srv: RunningServer; let pid = ''; let repo = '';
const call = async (m: string, u: string, b?: unknown) => {
  const r = await fetch(`${srv.url}/api/v1${u}`, { method: m, headers: { authorization: 'Bearer t', 'content-type': 'application/json', 'x-koy-project-id': pid }, body: b ? JSON.stringify(b) : undefined });
  return r.json() as Promise<any>;
};

/** The agent's two turns: write notes/<name>.md (name taken from the goal), then finish. */
function agentReply(messages: { role: string; content: string }[]) {
  const note = /note (\w+)/.exec(messages.map((m) => m.content).join('\n'))?.[1] ?? 'x';
  const turn = messages.some((m) => m.role === 'assistant')
    ? { tool: 'finish', args: { summary: `Wrote ${note}` } }
    : { tool: 'write_file', args: { path: `notes/${note}.md`, content: `# ${note}\n` } };
  return { note, text: JSON.stringify(turn) };
}

beforeAll(async () => {
  fake = http.createServer((req, res) => {
    let body = ''; req.on('data', (c) => (body += c));
    req.on('end', () => {
      const send = (j: unknown) => { res.writeHead(200, { 'content-type': 'application/json' }); res.end(JSON.stringify(j)); };
      if (req.url === '/api/tags') return send({ models: [{ name: 'qwen2.5-coder:1.5b' }, { name: 'qwen2.5-coder:7b' }] });
      if (req.url === '/groq/models') return send({ object: 'list', data: [{ id: 'openai/gpt-oss-120b' }, { id: 'openai/gpt-oss-20b' }] });
      if (req.url === '/deepseek/models') {
        if (req.headers.authorization !== 'Bearer sk-test') { res.writeHead(401); return res.end('{"error":{"message":"Authentication Fails"}}'); }
        return send({ object: 'list', data: [{ id: 'deepseek-chat' }, { id: 'deepseek-reasoner' }] });
      }
      const kind = req.url === '/api/chat' ? 'local' : req.url === '/deepseek/chat/completions' ? 'cloud' : null;
      if (!kind) return send({});
      const b = JSON.parse(body); const { note, text } = agentReply(b.messages);
      const rec = { kind, model: b.model, note, start: Date.now(), end: 0 } as (typeof calls)[number];
      live[kind]++; peak[kind] = Math.max(peak[kind], live[kind]);
      setTimeout(() => {
        live[kind]--; rec.end = Date.now(); calls.push(rec);
        send(kind === 'local'
          ? { message: { content: text }, prompt_eval_count: 50, eval_count: 10 }
          : { choices: [{ message: { content: text } }], usage: { prompt_tokens: 50, completion_tokens: 10 } });
      }, LATENCY);
    });
  });
  await new Promise<void>((r) => fake.listen(0, '127.0.0.1', () => { fakeUrl = `http://127.0.0.1:${(fake.address() as AddressInfo).port}`; r(); }));
  repo = fs.mkdtempSync(path.join(os.tmpdir(), 'koy-par-'));
  execSync('git init -q -b main && git config user.email t@t && git config user.name t && mkdir notes && echo "# notes" > notes/README.md && git add -A && git commit -qm init', { cwd: repo });
  srv = await startServer({ env: 'development', dataDir: fs.mkdtempSync(path.join(os.tmpdir(), 'koy-par-data-')), port: 0, token: 't', stubLlm: false, ollamaBin: null,
    ollamaModelsDir: fakeOllamaModels(['qwen2.5-coder:1.5b', 'qwen2.5-coder:7b']) });
  pid = (await call('POST', '/projects/open', { path: repo, isNew: true })).project.id;
  await call('POST', '/trust/accept', { mode: 'trust-defaults' });
  await call('PATCH', '/providers/ollama', { endpoint: fakeUrl });
});
afterAll(async () => { await srv.close(); fake.close(); });

const model = async (re: RegExp) => (await call('GET', '/models')).find((m: any) => re.test(m.id));
const task = (note: string, modelId: string) => call('POST', '/tasks', { goal: `Write note ${note}`, profile: 'balanced', modelId, scopePaths: ['notes/**'], approvalPolicy: 'every-change' });
async function settle(ids: string[]) {
  for (let i = 0; i < 1200; i++) { // up to a minute: one local runner takes the tasks in turn
    const st = await Promise.all(ids.map(async (id) => (await call('GET', `/tasks/${id}`)).status));
    if (st.every((s) => s !== 'running' && s !== 'queued')) return st;
    await new Promise((r) => setTimeout(r, 50));
  }
  throw new Error('tasks did not finish');
}
/** Most calls of `kind` in flight at the same moment (sweep over the recorded intervals; an end before a start at the same ms). */
const overlap = (kind: string, notes?: string[]) => {
  const xs = calls.filter((c) => c.kind === kind && (!notes || notes.includes(c.note)));
  const ev = xs.flatMap((c) => [[c.start, 1], [c.end, -1]] as const).sort((p, q) => p[0] - q[0] || p[1] - q[1]);
  let n = 0, max = 0; for (const [, d] of ev) max = Math.max(max, (n += d));
  return max;
};

describe('Groq provider', () => {
  it('connects with an API key (OpenAI-compatible) and lists its models', async () => {
    const p = await call('POST', '/providers', { type: 'groq', apiKey: 'gsk_test', endpoint: `${fakeUrl}/groq`, dataTransferAllowed: true });
    expect(p).toMatchObject({ id: 'groq', name: 'Groq', kind: 'cloud' });
    expect((await call('POST', '/providers/groq/test')).ok).toBe(true);
    expect(await model(/^openai\/gpt-oss-120b$/)).toMatchObject({ providerId: 'groq', active: true });
  });
});

describe('DeepSeek provider', () => {
  it('connects with an API key (OpenAI-compatible) and lists its models', async () => {
    const types = await call('GET', '/providers/types').catch(() => null);
    if (Array.isArray(types)) expect(types.map((t: any) => t.type ?? t.key)).toContain('deepseek');
    const p = await call('POST', '/providers', { type: 'deepseek', apiKey: 'sk-test', endpoint: `${fakeUrl}/deepseek`, dataTransferAllowed: true });
    expect(p).toMatchObject({ id: 'deepseek', name: 'DeepSeek', kind: 'cloud' });
    expect((await call('POST', '/providers/deepseek/test')).ok).toBe(true);
    expect(await model(/^deepseek-chat$/)).toMatchObject({ providerId: 'deepseek', active: true });
  });
});

describe('several LLM runners at the same time', () => {
  it('runs cloud and local agent tasks in parallel, capping local runners at the device limit', async () => {
    expect((await call('PATCH', '/settings', { maxLocalRunners: 2 })).maxLocalRunners).toBe(2);
    const small = (await model(/1\.5b/)).id; const big = (await model(/coder:7b/)).id;

    // 3 tasks on DeepSeek, 2 on the small local model, 1 on the 7B — all created back to back.
    const cloud = [await task('c1', 'deepseek-chat'), await task('c2', 'deepseek-chat'), await task('c3', 'deepseek-chat')];
    const local = [await task('s1', small), await task('s2', small), await task('b1', big)];
    expect(cloud.map((t) => t.modelId)).toEqual(['deepseek-chat', 'deepseek-chat', 'deepseek-chat']);
    expect(local.map((t) => t.modelId)).toEqual([small, small, big]);
    expect(local[0].resolution.reason).toContain('chosen by you');

    const st = await settle([...cloud, ...local].map((t) => t.id));
    expect(st).toEqual(Array(6).fill('awaiting-approval'));

    expect(overlap('cloud')).toBe(3);   // cloud runners never wait for each other
    expect(peak.local).toBe(2);         // three local tasks, at most two at once
    expect(overlap('local')).toBe(2);
    // The waiting task said why.
    const queued = await Promise.all(local.map(async (t) => (await call('GET', `/tasks/${t.id}/events`).catch(() => [])) as any[]));
    expect(JSON.stringify(queued)).toContain('Waiting for a local runner');

    // Every task worked in its own worktree and produced only its own file.
    const sets = await call('GET', '/changesets');
    for (const t of [...cloud, ...local]) {
      const cs = sets.find((c: any) => c.taskId === t.id);
      const note = /note (\w+)/.exec(t.goal)![1];
      expect(cs.files.map((f: any) => f.path)).toEqual([`notes/${note}.md`]);
    }
    const trees = (await Promise.all([...cloud, ...local].map((t) => call('GET', `/tasks/${t.id}`)))).map((t) => t.worktree.path);
    expect(new Set(trees).size).toBe(6);
  }, 90_000);

  it('runs local tasks one after another when the limit is 1', async () => {
    await call('PATCH', '/settings', { maxLocalRunners: 1 });
    const small = (await model(/1\.5b/)).id;
    const ts = [await task('q1', small), await task('q2', small), await task('q3', small)];
    expect(await settle(ts.map((t) => t.id))).toEqual(Array(3).fill('awaiting-approval'));
    expect(overlap('local', ['q1', 'q2', 'q3'])).toBe(1);
  }, 90_000);

  it('refuses a pinned model the profile cannot use, and says why', async () => {
    const r = await call('POST', '/tasks', { goal: 'Write note p1', profile: 'private-local', modelId: 'deepseek-chat', scopePaths: ['notes/**'] });
    expect(r.error.message + JSON.stringify(r.error.details ?? '')).toContain('not usable with');
  });
});

describe('first-launch device recommendation', () => {
  it('reports this computer through the API', async () => {
    const r = await call('GET', '/system/device');
    expect(r.device.cpu.cores).toBeGreaterThan(0);
    expect(r.device.memoryGb).toBeGreaterThan(0);
    expect(r.recommendation.reasons.length).toBeGreaterThan(0);
    expect((await call('GET', '/settings')).deviceCheckDone).toBe(false);
  });
});
