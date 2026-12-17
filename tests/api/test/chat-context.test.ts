import { describe, it, expect, beforeAll, afterAll } from 'vitest';
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import http from 'node:http';
import type { AddressInfo } from 'node:net';
import { startServer, type RunningServer } from '../gateway';
import { fakeOllamaModels, SHELL_APP } from './helpers';

/**
 * Fake Ollama that behaves like a model using KOY's chat tools: first it asks to read/search/run, then it answers from
 * the results. Every request is recorded so the test can check what the model was shown.
 */
let fake: http.Server; let srv: RunningServer; let pid = ''; let proj = '';
const requests: { system: string; last: string }[] = [];
function reply(system: string, last: string): string {
  if (last.includes('TOOL RESULTS')) return 'src/math.js exports add(a, b). [[suggest /task add a multiply(a, b) function to @src/math.js]]';
  if (/^(widget|answer-)/.test(last)) return system.includes('Do not ask again') ? '[[assign implement build the widget in src/widget.js with tests]]' : '[[ask Which colour? | red | blue]]';
  if (/your call/i.test(last)) return 'Defaults locked in.\n\n**Plan**\n1. **implement** — write `src/todos.js` and `test/todos.test.js`, then run `npm test`.\n\nSay the word to change anything.';
  if (/what does this project/i.test(last)) return 'Let me look.\n[[read src/math.js]]\n[[search add(]]\n[[run /git status]]\n[[read .env]]';
  return 'plain answer';
}
const call = async (m: string, u: string, b?: unknown) => {
  const r = await fetch(`${srv.url}/api/v1${u}`, { method: m, headers: { authorization: 'Bearer t', 'content-type': 'application/json', 'x-koy-project-id': pid }, body: b ? JSON.stringify(b) : undefined });
  const text = await r.text(); return { status: r.status, json: text ? JSON.parse(text) : null };
};

beforeAll(async () => {
  fake = http.createServer((req, res) => {
    let body = ''; req.on('data', (c) => (body += c));
    req.on('end', () => {
      res.setHeader('content-type', 'application/json');
      if (req.url !== '/api/chat') return res.end(JSON.stringify({ models: [], version: 'fake' }));
      const b = JSON.parse(body);
      const system = b.messages.find((m: any) => m.role === 'system')?.content ?? '';
      const last = b.messages.at(-1).content; requests.push({ system, last });
      const text = reply(system, last);
      if (!b.stream) return res.end(JSON.stringify({ message: { content: text }, prompt_eval_count: 5, eval_count: 3 }));
      // Stream in small pieces that split the [[tool calls]] across chunks.
      for (let i = 0; i < text.length; i += 3) res.write(JSON.stringify({ message: { content: text.slice(i, i + 3) }, done: false }) + '\n');
      res.end(JSON.stringify({ message: { content: '' }, done: true, eval_count: 3 }) + '\n');
    });
  });
  const url = await new Promise<string>((r) => fake.listen(0, '127.0.0.1', () => r(`http://127.0.0.1:${(fake.address() as AddressInfo).port}`)));
  proj = fs.mkdtempSync(path.join(os.tmpdir(), 'koy-chatctx-proj-'));
  fs.mkdirSync(path.join(proj, 'src')); fs.mkdirSync(path.join(proj, 'node_modules', 'dep'), { recursive: true });
  fs.writeFileSync(path.join(proj, 'src', 'math.js'), 'export function add(a, b) {\n  return a + b;\n}\n');
  fs.writeFileSync(path.join(proj, 'package.json'), JSON.stringify({ name: 'mathlib', scripts: { test: 'node --test' }, dependencies: { lodash: '^4' } }));
  fs.writeFileSync(path.join(proj, 'README.md'), '# mathlib\n\nTiny math helpers.\n');
  fs.writeFileSync(path.join(proj, '.env'), 'API_KEY=super-secret-value\n');
  fs.writeFileSync(path.join(proj, 'node_modules', 'dep', 'index.js'), 'module.exports = 1;\n');
  execFileSync('git', ['init', '-q', '-b', 'main'], { cwd: proj });
  execFileSync('git', ['-c', 'user.email=t@t', '-c', 'user.name=t', 'add', 'src', 'package.json', 'README.md'], { cwd: proj });
  execFileSync('git', ['-c', 'user.email=t@t', '-c', 'user.name=t', 'commit', '-qm', 'initial math helpers'], { cwd: proj });
  srv = await startServer({ env: 'development', dataDir: fs.mkdtempSync(path.join(os.tmpdir(), 'koy-chatctx-')), port: 0, token: 't', stubLlm: false, ollamaBin: null, mailDriver: 'file',
    ollamaModelsDir: fakeOllamaModels(['qwen2.5-coder:7b']) });
  pid = (await call('POST', '/projects/open', { path: proj, isNew: true })).json.project.id;
  await call('PATCH', '/providers/ollama', { endpoint: url });
});
afterAll(async () => { await srv.close(); fake.close(); });

describe('chat sees the open project', () => {
  it('every message carries a project overview: files, stack, Git, README and the file open in the editor', async () => {
    const s = (await call('GET', '/chat/sessions')).json[0];
    await call('POST', `/chat/sessions/${s.id}/messages`, { text: 'hello', activeFile: 'src/math.js', openFiles: ['src/math.js'] });
    const sys = requests.at(-1)!.system;
    expect(sys).toContain('Path: ');
    expect(sys).toContain('src/math.js'); expect(sys).toContain('package.json: mathlib');
    expect(sys).toContain('test: node --test'); expect(sys).toContain('dependencies: lodash');
    expect(sys).toContain('Git: branch main'); expect(sys).toContain('initial math helpers');
    expect(sys).toContain('Tiny math helpers.');
    expect(sys).toContain('The user is looking at src/math.js'); expect(sys).toContain('1| export function add(a, b) {');
    expect(sys).toContain('[[read path/to/file]]');
    // Dependencies and secrets stay out.
    expect(sys).not.toContain('node_modules/dep'); expect(sys).not.toContain('super-secret-value'); expect(sys).not.toMatch(/^\.env$/m);
  });

  it('the model reads, searches and runs read-only commands, then answers from the results', async () => {
    const s = (await call('POST', '/chat/sessions', {})).json;
    const before = requests.length;
    const r = (await call('POST', `/chat/sessions/${s.id}/messages`, { text: 'What does this project do?' })).json;
    expect(requests.length - before).toBe(2); // tool round + answer
    const results = requests.at(-1)!.last;
    expect(results).toContain('[[read src/math.js]]\n1| export function add(a, b) {');
    expect(results).toContain('src/math.js:1: export function add(a, b) {');
    expect(results).toMatch(/On branch|main/);
    expect(results).toContain('.env is a secret-like file'); expect(results).not.toContain('super-secret-value');
    const msg = r.session.messages.at(-1);
    expect(msg.text).toContain('_Looked at: read `src/math.js` · searched “add(” · ran `/git status` · read `.env`_');
    expect(msg.text).toContain('Let me look.'); expect(msg.text).toContain('src/math.js exports add(a, b).');
    expect(msg.text).not.toContain('[[');
    // Changes are offered, never run: the suggestion becomes a one-click action.
    expect(msg.actions).toEqual([{ command: '/task add a multiply(a, b) function to @src/math.js', label: expect.stringContaining('Run /task') }]);
    expect(r.effects).toContainEqual(expect.objectContaining({ type: 'suggest-command' }));
  });

  it('answering questions is not a vague request: after two rounds the Orchestrator decides and assigns', async () => {
    const s = (await call('POST', '/chat/sessions', {})).json;
    const send = async (text: string) => (await call('POST', `/chat/sessions/${s.id}/messages`, { text })).json.session.messages.at(-1);
    expect((await send('widget please')).text).toContain('Which colour?');
    expect((await send('answer-1 red')).text).toContain('Which colour?');
    expect(requests.at(-1)!.system).toContain('the user just answered your questions'); expect(requests.at(-1)!.system).not.toContain("request is missing");
    const last = await send('answer-2 blue');
    expect(requests.at(-1)!.system).toContain('Do not ask again');
    expect(last.actions).toEqual([expect.objectContaining({ label: expect.stringContaining('Assign to Implement') })]);
  });

  it("a plan written as prose (no [[assign]]) still gets its Assign button — even for one step", async () => {
    const s = (await call('POST', '/chat/sessions', {})).json;
    const r = (await call('POST', `/chat/sessions/${s.id}/messages`, { text: 'Your call — choose sensible defaults and assign the work now.' })).json;
    expect(r.session.messages.at(-1).actions).toEqual([expect.objectContaining({
      command: expect.stringMatching(/^\/task --agent implement (--from \S+ )?write `src\/todos.js` and `test\/todos.test.js`, then run `npm test`.$/), label: expect.stringContaining('Assign to Implement') })]);
  });

  it('streaming hides tool syntax and shows progress instead', async () => {
    const s = (await call('POST', '/chat/sessions', {})).json;
    const r = await fetch(`${srv.url}/api/v1/chat/sessions/${s.id}/messages/stream`, { method: 'POST',
      headers: { authorization: 'Bearer t', 'content-type': 'application/json', 'x-koy-project-id': pid }, body: JSON.stringify({ text: 'What does this project do?' }) });
    const raw = await r.text();
    const deltas = [...raw.matchAll(/^event: delta\ndata: (.+)$/gm)].map((m) => JSON.parse(m[1]!).text).join('');
    expect(deltas).not.toContain('[['); expect(deltas).toContain('_Read `src/math.js`…_'); expect(deltas).toContain('src/math.js exports add');
    const done = JSON.parse(/^event: done\ndata: (.+)$/m.exec(raw)![1]!);
    expect(done.session.messages.at(-1).text).toContain('_Looked at: read `src/math.js`');
  });

  it('"run the tests" runs this project\'s test command in the project folder — no task needed', async () => {
    await call('POST', `/apps/${SHELL_APP}/connect`, { grantedPerms: ['exec', 'fs'] });
    const s = (await call('POST', '/chat/sessions', {})).json;
    const r = (await call('POST', `/chat/sessions/${s.id}/messages`, { text: 'run the unit tests' })).json;
    const reply = r.session.messages.at(-1).text;
    expect(reply).toContain('Ran `/run npm test`'); expect(reply).toMatch(/`npm test` in \*\*.+\*\* exited \d+/);
    expect(reply).not.toContain('No active task worktree');
    const b = (await call('POST', `/chat/sessions/${s.id}/messages`, { text: 'run node --version' })).json;
    expect(b.session.messages.at(-1).text).toMatch(/`node --version` .* exited 0[\s\S]*v\d+\./);
  });

  it('a project without tool calls answers in one round, unchanged', async () => {
    const s = (await call('POST', '/chat/sessions', {})).json;
    const r = (await call('POST', `/chat/sessions/${s.id}/messages`, { text: 'hi' })).json;
    expect(r.session.messages.at(-1).text).toBe('plain answer');
  });
});
