import { describe, it, expect, beforeAll, afterAll } from 'vitest';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { execSync } from 'node:child_process';
import { COMMUNITY, startServer, type RunningServer } from '../gateway';
import { license } from './signing';

/**
 * The agent loop as multi-folder DeepSeek runs exercised it: incidents close once their fix is committed and re-checked
 * (and never get a second fix for the same evidence), Implement can't finish without the files its goal names, the
 * Monitor and the Incident Manager are on the team whenever monitoring is on, and the runner's repeat-guard talk stays
 * out of everything the user reads. (The files a goal names and the guard-talk filter: Rust unit tests in runner.rs.)
 */
const tmp = (p: string) => fs.mkdtempSync(path.join(os.tmpdir(), p));
const gitRepo = (files: Record<string, string>) => {
  const repo = tmp('koy-loop-repo-');
  for (const [rel, body] of Object.entries(files)) { fs.mkdirSync(path.dirname(path.join(repo, rel)), { recursive: true }); fs.writeFileSync(path.join(repo, rel), body); }
  execSync('git init -q -b main && git config user.email t@t && git config user.name t && git add -A && git commit -q -m init', { cwd: repo });
  return repo;
};
const PKG = JSON.stringify({ name: 'loop', type: 'module', scripts: { test: 'node -e "process.exit(0)"' } });
const until = async (fn: () => boolean | Promise<boolean>, ms = 60_000) => {
  const end = Date.now() + ms;
  while (!(await fn())) { if (Date.now() > end) throw new Error('timed out waiting'); await new Promise((r) => setTimeout(r, 100)); }
};

let srv: RunningServer;
const api = async (pid: string, m: string, u: string, b?: unknown) =>
  (await fetch(`${srv.url}/api/v1${u}`, { method: m, headers: { authorization: 'Bearer t', 'content-type': 'application/json', 'x-koy-project-id': pid }, body: b ? JSON.stringify(b) : undefined })).json() as Promise<any>;
const open = async (repo: string) => {
  const pid = (await api('', 'POST', '/projects/open', { path: repo, isNew: true })).project.id as string;
  await api(pid, 'POST', '/trust/accept', { mode: 'trust-defaults' });
  return { pid, rt: srv.ctx.projects.all().find((r) => r.id === pid)! };
};
const events = async (pid: string, id: string) => (await api(pid, 'GET', `/tasks/${id}/events`)) as { kind: string; text: string }[];
const changesets = async (pid: string, taskId: string) => (await api(pid, 'GET', `/changesets?taskId=${taskId}`)) as any[];
const loop = async (pid: string, id: string) => (await api(pid, 'GET', `/loops/${id}`)) as any;
const failNow = (rt: ReturnType<typeof srv.ctx.projects.all>[number], id: string, why: string) => { rt.tasks.get(id).status = 'running'; rt.tasks.failTask(id, why); };

beforeAll(async () => {
  process.env.MY_DEPLOY_TOKEN = 'must-not-reach-agents';
  srv = await startServer({ dataDir: tmp('koy-loop-data-'), port: 0, token: 't', stubLlm: true });
  srv.ctx.secrets.set('account:license', license()); // KOY Pro: the Monitor and the Incident Manager are sub-agents
});
afterAll(async () => { await srv?.close(); });

describe('Implement leaves the files its goal names', () => {
  it('is told before it may finish, fails with a clear note if it still leaves one out, and the retry (after the Orchestrator advised) creates it', async () => {
    const { pid } = await open(gitRepo({ 'package.json': PKG, 'src/index.js': 'export const x = 1;\n' }));
    const run = srv.ctx.models.run.bind(srv.ctx.models); const seen: string[] = []; const briefs: string[] = [];
    srv.ctx.models.run = async (id, input, meta) => {
      const brief = String(input.messages[0]?.content ?? ''); briefs.push(brief);
      if (/TASK_ID: t-1\b/.test(brief)) {
        // The first attempt writes another file and keeps calling finish.
        seen.push(String(input.messages.at(-1)?.content ?? '')); // what the runner said last
        const step = input.messages.filter((m) => m.role === 'assistant').length;
        const a = step === 0 ? { tool: 'list_files', args: {} } : step === 1 ? { tool: 'write_file', args: { path: 'src/other.js', content: 'export const o = 1;\n' } } : { tool: 'finish', args: { summary: 'Added the helper' } };
        return { text: JSON.stringify({ thought: 'next', ...a }), inputTokens: 1, outputTokens: 1 };
      }
      return run(id, input, meta); // the advisor and the retry: the stub model (it writes the files a goal names)
    };
    try {
      const t1 = await api(pid, 'POST', '/tasks', { goal: 'Create src/slug.js exporting slugify(text)', role: 'implement', scopePaths: ['src/**'], approvalPolicy: 'final-only' });
      await until(async () => (await api(pid, 'GET', `/tasks/${t1.id}`)).status === 'failed');
      const failed = await api(pid, 'GET', `/tasks/${t1.id}`);
      expect(failed.nextAction).toMatch(/^Missing files: the goal names src\/slug\.js, but the agent finished without writing it\. The retry must create src\/slug\.js/);
      // Before failing, it was asked (twice) to write it — nothing was staged without it.
      expect(seen.filter((m) => /NOT FINISHED: the goal names src\/slug\.js, but it doesn't exist yet/.test(m)).length).toBe(2);
      expect(await changesets(pid, t1.id)).toHaveLength(0);
      // The Orchestrator advises first (t-2), then the retry (t-3) gets the note and its advice, and writes the file.
      await until(async () => (await api(pid, 'GET', `/tasks/${t1.id}`)).retriedBy === 't-3');
      expect(await api(pid, 'GET', '/tasks/t-2')).toMatchObject({ role: 'orchestrator', advisorFor: t1.id });
      expect(briefs.find((b) => /TASK_ID: t-2\b/.test(b))).toMatch(/Failed: Missing files: the goal names src\/slug\.js/);
      await until(async () => (await api(pid, 'GET', '/tasks/t-3')).status === 'done');
      const retry = briefs.find((b) => /TASK_ID: t-3\b/.test(b))!;
      expect(retry).toMatch(/PREVIOUS ATTEMPT \(t-1, attempt 1\) FAILED: Missing files: the goal names src\/slug\.js/);
      expect(retry).toMatch(/THE ORCHESTRATOR'S ADVICE/);
      expect((await changesets(pid, 't-3')).flatMap((c) => c.files.map((f: any) => f.path))).toContain('src/slug.js');
    } finally { srv.ctx.models.run = run; }
  });

  it('a code-writing task that changed nothing is asked to make the change (or waive it) before it fails as "No changes"', async () => {
    const { pid } = await open(gitRepo({ 'package.json': PKG, 'src/a.js': 'export const a = 1;\n' }));
    srv.ctx.global.data.settings.autoRetry = false;
    const run = srv.ctx.models.run.bind(srv.ctx.models);
    srv.ctx.models.run = async (id, input, meta) => /ROLE: implement/.test(String(input.messages[0]?.content)) ? { text: JSON.stringify({ tool: 'finish', args: { summary: 'Looks fine already' } }), inputTokens: 1, outputTokens: 1 } : run(id, input, meta);
    try {
      const t = await api(pid, 'POST', '/tasks', { goal: 'Tidy the helpers', role: 'implement', scopePaths: ['src/**'], approvalPolicy: 'final-only' });
      await until(async () => (await api(pid, 'GET', `/tasks/${t.id}`)).status === 'failed');
      expect((await api(pid, 'GET', `/tasks/${t.id}`)).nextAction).toMatch(/^No changes: the agent finished without changing any file\. The retry must make the change/);
      expect((await events(pid, t.id)).filter((e) => e.kind === 'runner.filesMissing')).toHaveLength(2);
    } finally { srv.ctx.models.run = run; srv.ctx.global.data.settings.autoRetry = true; }
  });
});

describe('a project that gets its tests during the plan', () => {
  it("still has to pass them: the plan was made before package.json existed", async () => {
    const { pid } = await open(gitRepo({ 'README.md': '# new\n' }));
    srv.ctx.global.data.settings.autoRetry = false;
    const run = srv.ctx.models.run.bind(srv.ctx.models); const briefs: Record<string, string> = {};
    const pkg = (code: number) => JSON.stringify({ name: 'x', scripts: { test: `node -e "process.exit(${code})"` } });
    srv.ctx.models.run = async (_id, input) => {
      const brief = String(input.messages[0]?.content ?? '');
      const id = /TASK_ID: (t-\d+)/.exec(brief)![1]; briefs[id] ??= brief;
      const step = input.messages.filter((m) => m.role === 'assistant').length;
      const a = id === 't-1'
        ? (step === 0 ? { tool: 'write_file', args: { path: 'package.json', content: pkg(0) } } : step === 1 ? { tool: 'run_command', args: { command: 'npm test' } } : { tool: 'finish', args: { summary: `Skeleton ${step}` } })
        // The later step breaks the tests and says it is done.
        : (step === 0 ? { tool: 'read_file', args: { path: 'package.json' } } : step === 1 ? { tool: 'write_file', args: { path: 'package.json', content: pkg(1) } } : { tool: 'finish', args: { summary: `Tests pass now ${step}` } });
      return { text: JSON.stringify({ thought: 'next', ...a }), inputTokens: 1, outputTokens: 1 };
    };
    try {
      const t1 = await api(pid, 'POST', '/tasks', { goal: 'Add the skeleton', role: 'implement', scopePaths: ['package.json'], approvalPolicy: 'final-only' });
      expect(t1.evidence.requiredEvidence).toEqual([]); // nothing to test yet when it was made
      const t2 = await api(pid, 'POST', '/tasks', { goal: 'Change the script', role: 'implement', scopePaths: ['package.json'], approvalPolicy: 'final-only', dependsOn: [t1.id] });
      await until(async () => (await api(pid, 'GET', `/tasks/${t1.id}`)).status === 'done');
      expect((await api(pid, 'GET', `/tasks/${t1.id}`)).evidence.requiredEvidence).toEqual(['tests']); // it wrote them
      await until(async () => (await api(pid, 'GET', `/tasks/${t2.id}`)).status === 'failed');
      expect(briefs[t2.id]).toMatch(/RUN BEFORE FINISHING: npm test/); // the earlier step's package.json counts from its start
      const done = await api(pid, 'GET', `/tasks/${t2.id}`);
      expect(done.evidence.requiredEvidence).toEqual(['tests']);
      expect(done.nextAction).toMatch(/Required evidence missing: tests/);
      expect((await events(pid, t2.id)).filter((e) => e.kind === 'runner.testsRequired').length).toBeGreaterThan(0);
    } finally { srv.ctx.models.run = run; srv.ctx.global.data.settings.autoRetry = true; }
  });
});

describe('when a step fails for good', () => {
  it('the steps waiting on it are cancelled, saying why, all the way down the plan', async () => {
    const { pid } = await open(gitRepo({ 'package.json': PKG, 'src/a.js': 'export const a = 1;\n' }));
    srv.ctx.global.data.settings.autoRetry = false;
    const run = srv.ctx.models.run.bind(srv.ctx.models);
    srv.ctx.models.run = async () => ({ text: JSON.stringify({ tool: 'finish', args: { summary: 'nothing' } }), inputTokens: 1, outputTokens: 1 });
    try {
      const t1 = await api(pid, 'POST', '/tasks', { goal: 'Tidy the helpers', role: 'implement', scopePaths: ['src/**'], approvalPolicy: 'final-only' });
      const t2 = await api(pid, 'POST', '/tasks', { goal: 'Then the docs', role: 'implement', scopePaths: ['src/**'], dependsOn: [t1.id] });
      const t3 = await api(pid, 'POST', '/tasks', { goal: 'Then the tests', role: 'quality', dependsOn: [t2.id] });
      await until(async () => (await api(pid, 'GET', `/tasks/${t3.id}`)).status === 'cancelled');
      expect(await api(pid, 'GET', `/tasks/${t1.id}`)).toMatchObject({ status: 'failed', retryNote: expect.stringMatching(/^not retried/) });
      expect(await api(pid, 'GET', `/tasks/${t2.id}`)).toMatchObject({ status: 'cancelled', nextAction: expect.stringContaining(`${t1.id} failed`) });
      expect((await api(pid, 'GET', `/tasks/${t3.id}`)).nextAction).toContain(`${t2.id} was cancelled`);
    } finally { srv.ctx.models.run = run; srv.ctx.global.data.settings.autoRetry = true; }
  });

  it('cancelling a step ends the steps after it', async () => {
    const { pid } = await open(gitRepo({ 'package.json': PKG, 'src/a.js': 'export const a = 1;\n' }));
    const t1 = await api(pid, 'POST', '/tasks', { goal: 'Never run this one', role: 'implement', scopePaths: ['src/**'], draft: true });
    const t2 = await api(pid, 'POST', '/tasks', { goal: 'After the draft', role: 'implement', scopePaths: ['src/**'], dependsOn: [t1.id] });
    expect((await api(pid, 'GET', `/tasks/${t2.id}`)).status).toBe('queued');
    await api(pid, 'POST', `/tasks/${t1.id}/cancel`);
    await until(async () => (await api(pid, 'GET', `/tasks/${t2.id}`)).status === 'cancelled');
  });
});

describe('the Orchestrator advising on a failed task', () => {
  it('reads what the task left in its worktree, not the project without it', async () => {
    const { pid } = await open(gitRepo({ 'package.json': PKG, 'src/a.js': 'export const a = 1;\n' }));
    const run = srv.ctx.models.run.bind(srv.ctx.models); const results: string[] = []; let advisorSystem = '';
    srv.ctx.models.run = async (id, input, meta) => {
      const brief = String(input.messages[0]?.content ?? '');
      const step = input.messages.filter((m) => m.role === 'assistant').length;
      if (/TASK_ID: t-1\b/.test(brief)) {
        const a = step === 0 ? { tool: 'write_file', args: { path: 'src/only-here.js', content: 'export const left = "in the worktree";\n' } } : { tool: 'finish', args: { summary: 'Done' } };
        return { text: JSON.stringify({ thought: 'next', ...a }), inputTokens: 1, outputTokens: 1 };
      }
      if (/TASK_ID: t-2\b/.test(brief)) {
        advisorSystem = String(input.system ?? '');
        results.push(String(input.messages.at(-1)?.content ?? ''));
        const a = step === 0 ? { tool: 'read_file', args: { path: 'src/only-here.js' } } : step === 1 ? { tool: 'write_file', args: { path: 'src/nope.js', content: 'x' } } : { tool: 'finish', args: { summary: 'ROOT CAUSE: x. TRY INSTEAD: y' } };
        return { text: JSON.stringify({ thought: 'next', ...a }), inputTokens: 1, outputTokens: 1 };
      }
      return run(id, input, meta);
    };
    try {
      const t1 = await api(pid, 'POST', '/tasks', { goal: 'Create src/slug.js exporting slugify(text)', role: 'implement', scopePaths: ['src/**'], approvalPolicy: 'final-only' });
      await until(async () => (await api(pid, 'GET', '/tasks/t-2')).status === 'done');
      expect(results[1]).toContain('in the worktree');
      expect(results[2]).toMatch(/read-only/); // it can look there, not change anything
      expect(advisorSystem).not.toMatch(/run_command/);
      const adviser = await api(pid, 'GET', '/tasks/t-2');
      expect(adviser.worktree ?? null).toBeNull(); // the folder stays the failed task's
      expect((await api(pid, 'GET', `/tasks/${t1.id}`)).worktree.path).toBeTruthy();
    } finally { srv.ctx.models.run = run; }
  });
});

describe('long work', () => {
  const fake = (steps: (brief: string, n: number, input: any) => unknown) => {
    const run = srv.ctx.models.run.bind(srv.ctx.models);
    srv.ctx.models.run = async (id, input, meta) => {
      const brief = String(input.messages[0]?.content ?? '');
      if (!/TASK_ID: t-1\b/.test(brief)) return run(id, input, meta);
      return { text: JSON.stringify({ thought: 'next', ...(steps(brief, input.messages.filter((m) => m.role === 'assistant').length, input) as object) }), inputTokens: 1, outputTokens: 1 };
    };
    return () => { srv.ctx.models.run = run; };
  };
  const task = async (pid: string, b: object) => (await api(pid, 'POST', '/tasks', { approvalPolicy: 'final-only', ...b })).id as string;
  const settled = async (pid: string, id: string, ms = 90_000) => { await until(async () => ['done', 'failed', 'paused'].includes((await api(pid, 'GET', `/tasks/${id}`)).status), ms); return api(pid, 'GET', `/tasks/${id}`); };

  it('a builder has room for more than 24 steps', async () => {
    const { pid } = await open(gitRepo({ 'package.json': PKG, 'src/a.js': 'export const a = 1;\n' }));
    let n = -1; // the runner keeps only recent turns: count the calls
    const done = fake(() => { n++; return n < 30 ? { tool: 'write_file', args: { path: `src/f${n}.js`, content: `export const f${n} = ${n};\n` } } : n === 30 ? { tool: 'run_command', args: { command: 'npm test' } } : { tool: 'finish', args: { summary: `Wrote them ${n}` } }; });
    try {
      const t = await settled(pid, await task(pid, { goal: 'Write the small modules', role: 'implement', scopePaths: ['src/**'] }));
      expect(t.status).toBe('done');
      expect(t.budget.tokenLimit).toBeGreaterThan(300_000);
    } finally { done(); }
  }, 120_000);

  it('Quality is offered the e2e suite, may wire it in package.json scripts, and nothing else there', async () => {
    const { pid } = await open(gitRepo({ 'package.json': JSON.stringify({ name: 'x', scripts: { test: 'node -e "process.exit(0)"', 'test:e2e': 'node -e "process.exit(0)"' }, dependencies: {} }) }));
    let system = ''; const results: string[] = [];
    const done = fake((_b, n, input) => {
      system = String(input.system ?? ''); results.push(String(input.messages.at(-1)?.content ?? ''));
      const base = { name: 'x', scripts: { test: 'node -e "process.exit(0)"', 'test:e2e': 'node -e "process.exit(0)"' }, dependencies: {} as Record<string, string> };
      if (n === 0) return { tool: 'read_file', args: { path: 'package.json' } };
      if (n === 1) return { tool: 'write_file', args: { path: 'package.json', content: JSON.stringify({ ...base, dependencies: { 'left-pad': '1.0.0' } }) } };
      if (n === 2) return { tool: 'write_file', args: { path: 'package.json', content: JSON.stringify({ ...base, scripts: { ...base.scripts, 'test:smoke': 'node -e "process.exit(0)"' } }) } };
      if (n === 3) return { tool: 'write_file', args: { path: 'playwright.config.ts', content: 'export default {};\n' } };
      if (n === 4) return { tool: 'run_command', args: { command: 'npm run test:e2e' } };
      return { tool: 'finish', args: { summary: `VERDICT: PASS ${n}` } };
    });
    try {
      const t = await settled(pid, await task(pid, { goal: 'Run the e2e suite', role: 'quality' }));
      expect(system).toMatch(/run_command .*npm run test:e2e/);
      expect(results[2]).toMatch(/only its scripts/); // the dependency change
      expect(results[3]).toMatch(/^RESULT of write_file:\nWrote package\.json/);
      expect(results[4]).toMatch(/^RESULT of write_file:\nWrote playwright\.config\.ts/);
      expect(t.evidence.commands).toContain('npm run test:e2e');
      expect(t.evidence.tests).toMatch(/^passed/);
    } finally { done(); }
  });

  it("an agent's command doesn't get the tokens in KOY's environment, and nothing claims a container", async () => {
    const { pid } = await open(gitRepo({ 'package.json': JSON.stringify({ name: 'x', scripts: { test: `node -e "console.log(process.env.MY_DEPLOY_TOKEN ? 'LEAKED' : 'clean'); process.exit(process.env.MY_DEPLOY_TOKEN ? 1 : 0)"` } }) }));
    const results: string[] = [];
    const done = fake((_b, n, input) => { results.push(String(input.messages.at(-1)?.content ?? '')); return n === 0 ? { tool: 'run_command', args: { command: 'npm test' } } : n === 1 ? { tool: 'write_file', args: { path: 'src/x.js', content: 'export const x = 1;\\n' } } : { tool: 'finish', args: { summary: `Done ${n}` } }; });
    try {
      const t = await settled(pid, await task(pid, { goal: 'Tidy', role: 'implement', scopePaths: ['src/**'] }));
      expect(results[1]).toContain('clean');
      expect(t.worktree.sandbox).toBe('git worktree');
      expect((await api(pid, 'GET', '/trust')).sandboxMode).toBe('worktree');
    } finally { done(); }
  });

  it('a limit in koy.yaml lets one command run longer; output printed before a time limit is kept', async () => {
    const { pid } = await open(gitRepo({ 'koy.yaml': 'limits:\n  commandMinutes: 1\n', 'package.json': JSON.stringify({ name: 'x', scripts: { test: `node -e "console.log('started the suite'); setTimeout(() => {}, 300000)"` } }) }));
    const results: string[] = [];
    const done = fake((_b, n, input) => { results.push(String(input.messages.at(-1)?.content ?? '')); return n === 0 ? { tool: 'run_command', args: { command: 'npm test' } } : { tool: 'finish', args: { summary: `VERDICT: PASS ${n}`, findings: [] } }; });
    srv.ctx.global.data.settings.autoRetry = false;
    try {
      await task(pid, { goal: 'Run the suite', role: 'quality' });
      await until(() => results.length >= 2, 100_000);
      expect(results[1]).toContain('started the suite');
      expect(results[1]).toMatch(/stopped: 1 minute limit/);
    } finally { done(); srv.ctx.global.data.settings.autoRetry = true; }
  }, 120_000);

  it('a new project gets a lockfile and its packages; only install scripts koy.yaml names run', async () => {
    const native = (name: string) => ({
      [`vendor/${name}/package.json`]: JSON.stringify({ name, version: '1.0.0', scripts: { install: `node -e "require('fs').writeFileSync('built','1')"` } }),
      [`vendor/${name}/index.js`]: 'module.exports = 1;\n',
    });
    const { pid } = await open(gitRepo({ 'koy.yaml': 'dependencies:\n  allowScripts: [native-ok]\n', 'README.md': '# new\n', ...native('native-ok'), ...native('native-no') }));
    const test = `node -e "const f=require('fs');process.exit(f.existsSync('node_modules/native-ok/built')&&!f.existsSync('node_modules/native-no/built')?0:1)"`;
    const done = fake((_b, n) => n === 0
      ? { tool: 'write_file', args: { path: 'package.json', content: JSON.stringify({ name: 'x', scripts: { test }, dependencies: { 'native-ok': 'file:vendor/native-ok', 'native-no': 'file:vendor/native-no' } }) } }
      : n === 1 ? { tool: 'run_command', args: { command: 'npm test' } } : { tool: 'finish', args: { summary: `Set up ${n}` } });
    try {
      const t = await settled(pid, await task(pid, { goal: 'Add the skeleton', role: 'implement', scopePaths: ['package.json'] }));
      expect(t.evidence.tests).toMatch(/^passed/);
      expect((await events(pid, t.id)).map((e) => e.text).join('\n')).toMatch(/Packages installed/);
      expect((await changesets(pid, t.id)).flatMap((c) => c.files.map((f: any) => f.path))).toContain('package-lock.json');
    } finally { done(); }
  }, 120_000);
});

describe('asking in plain words to commit or open a pull request', () => {
  const sayIn = async (pid: string, sid: string, text: string) => (await api(pid, 'POST', `/chat/sessions/${sid}/messages`, { text }));
  const last = (r: any) => r.session.messages.at(-1);
  const sh = (cmd: string, cwd: string) => execSync(cmd, { cwd, encoding: 'utf8', env: { ...process.env, GIT_CONFIG_GLOBAL: '/dev/null' } }).trim();
  /** A project whose t-1 left a change waiting for review, and a local bare repository posing as GitHub. */
  const withPending = async (extra: Record<string, string> = {}) => {
    const repo = gitRepo({ 'package.json': PKG, 'src/a.js': 'export const a = 1;\n', ...extra });
    const remote = tmp('koy-loop-remote-');
    execSync('git init -q --bare -b main', { cwd: remote });
    sh(`git remote add origin https://github.com/acme/demo.git && git config url.${remote}.insteadOf https://github.com/acme/demo.git && git config credential.helper store && git push -q origin main`, repo);
    const { pid } = await open(repo);
    const run = srv.ctx.models.run.bind(srv.ctx.models);
    srv.ctx.models.run = async (_id, input) => {
      const step = input.messages.filter((m) => m.role === 'assistant').length;
      const a = step === 0 ? { tool: 'write_file', args: { path: 'src/new.js', content: 'export const n = 1;\n' } } : step === 1 ? { tool: 'run_command', args: { command: 'npm test' } } : { tool: 'finish', args: { summary: `Added it ${step}` } };
      return { text: JSON.stringify({ thought: 'next', ...a }), inputTokens: 1, outputTokens: 1 };
    };
    try {
      const t = await api(pid, 'POST', '/tasks', { goal: 'Add the new module', role: 'implement', scopePaths: ['src/**'], approvalPolicy: 'final-only' });
      await until(async () => (await api(pid, 'GET', `/tasks/${t.id}`)).status === 'done');
    } finally { srv.ctx.models.run = run; }
    const sid = (await api(pid, 'POST', '/chat/sessions', {})).id as string;
    return { repo, remote, pid, sid };
  };

  it('"commit" shows what it would do, changes nothing until you say OK, and includes the work waiting for review', async () => {
    const { repo, pid, sid } = await withPending();
    fs.writeFileSync(path.join(repo, 'notes.txt'), 'mine\n');
    const before = sh('git rev-parse HEAD', repo);
    const offer = await sayIn(pid, sid, 'commit my changes');
    expect(last(offer).text).toMatch(/t-1/);
    expect(last(offer).text).toMatch(/notes\.txt/);
    expect(last(offer).actions[0].command).toBe('/git ship --commit --no-pr --go');
    expect(sh('git rev-parse HEAD', repo)).toBe(before); // only a preview
    const done = await sayIn(pid, sid, 'OK');
    expect(last(done).text).toMatch(/Applied t-1/);
    expect(sh('git log --format=%s -2', repo)).toMatch(/Add the new module/);
    expect(fs.existsSync(path.join(repo, 'src/new.js'))).toBe(true);
    expect(sh('git status --porcelain', repo)).toBe('');
    expect(sh('git branch --show-current', repo)).toBe('main'); // asked to commit, not to branch
  }, 120_000);

  it('"create a PR" from main makes a branch, applies the waiting work and opens it; your own edits stay out', async () => {
    const { repo, remote, pid, sid } = await withPending();
    fs.writeFileSync(path.join(repo, 'notes.txt'), 'mine\n');
    const offer = await sayIn(pid, sid, 'create a PR to main');
    const text = last(offer).text as string;
    expect(text).toMatch(/You're on \*\*main\*\*/);
    expect(text).toMatch(/koy\/add-the-new-module/);
    expect(text).toMatch(/t-1/);
    expect(text).toMatch(/aren't included: `notes\.txt`/);
    expect(sh('git branch --show-current', repo)).toBe('main');
    const done = await sayIn(pid, sid, 'yes');
    expect(last(done).text).toMatch(/compare\/main\.\.\.koy/);
    const branch = sh('git branch --show-current', repo);
    expect(branch).toMatch(/^koy\/add-the-new-module/);
    expect(sh(`git log --format=%s -1 ${branch}`, remote)).toMatch(/Add the new module/);
    expect(sh('git status --porcelain', repo)).toMatch(/notes\.txt/);
    expect(sh('git log --format=%s -1 main', remote)).not.toMatch(/Add the new module/);
  }, 120_000);

  it('says so instead of offering what can\'t work: no GitHub remote, nothing to commit, a change that needs a closer look', async () => {
    const { pid } = await open(gitRepo({ 'package.json': PKG, 'src/a.js': 'export const a = 1;\n' }));
    const sid = (await api(pid, 'POST', '/chat/sessions', {})).id as string;
    const pr = await sayIn(pid, sid, 'open a pull request');
    expect(last(pr).text).toMatch(/GitHub/);
    expect(last(pr).actions ?? []).toEqual([]);
    const commit = await sayIn(pid, sid, 'commit');
    expect(last(commit).text).toMatch(/Nothing to commit/);
    expect(last(commit).actions ?? []).toEqual([]);

    const { repo, pid: pid2, sid: sid2 } = await withPending();
    const held = (await api(pid2, 'GET', '/changesets?taskId=t-1')) as any[];
    srv.ctx.projects.get(pid2).store.data.changesets.find((c: any) => c.id === held[0].id).status = 'policy-blocked';
    const offer = await sayIn(pid2, sid2, 'commit');
    expect(last(offer).text).toMatch(/t-1/);
    expect(last(offer).text).toMatch(/needs your decision|isn't included/);
    expect(sh('git status --porcelain', repo)).toBe('');
  }, 120_000);

  it('the Orchestrator knows AIOps only writes the text: it offers the real thing', async () => {
    const { pid } = await open(gitRepo({ 'package.json': PKG }));
    const sid = (await api(pid, 'POST', '/chat/sessions', {})).id as string;
    const run = srv.ctx.models.run.bind(srv.ctx.models); let system = '';
    srv.ctx.models.run = async (_id, input) => { system = String(input.system ?? ''); return { text: 'Sure.', inputTokens: 1, outputTokens: 1 }; };
    try {
      await sayIn(pid, sid, 'would you be able to get this ready for a review on GitHub');
      expect(system).toMatch(/\[\[suggest \/git ship/);
      expect(system).toMatch(/aiops[^\n]*writes the text/i);
    } finally { srv.ctx.models.run = run; }
  });
});

describe('the repeat guard', () => {
  it("listing files doesn't reset it, and what the model says about it never reaches the task, its notes or an incident", async () => {
    const repo = gitRepo({ 'package.json': PKG, 'README.md': '# r\n', 'src/a.js': 'export const a = 1;\n' });
    fs.writeFileSync(path.join(repo, 'koy.yaml'), 'monitor:\n  enabled: true\n  autoFix: false\n');
    const { pid } = await open(repo);
    srv.ctx.global.data.settings.autoRetry = false;
    const run = srv.ctx.models.run.bind(srv.ctx.models);
    const TALK = 'Use the unused allowed command ls to reset the repeat guard.';
    srv.ctx.models.run = async (id, input, meta) => {
      if (!/ROLE: implement/.test(String(input.messages[0]?.content))) return run(id, input, meta);
      const step = input.messages.filter((m) => m.role === 'assistant').length;
      const a = step % 2 ? { tool: 'list_files', args: {} } : { tool: 'read_file', args: { path: 'README.md' } };
      return { text: JSON.stringify({ thought: TALK, ...a }), inputTokens: 1, outputTokens: 1 };
    };
    try {
      const t = await api(pid, 'POST', '/tasks', { goal: 'Improve the readme wording', role: 'implement', scopePaths: ['src/**'], approvalPolicy: 'final-only' });
      await until(async () => (await api(pid, 'GET', `/tasks/${t.id}`)).status === 'failed');
      const done = await api(pid, 'GET', `/tasks/${t.id}`);
      const evs = await events(pid, t.id);
      // read, ls, read (1), ls, read (2), ls, read (3): wrapped up — ls between repeats no longer starts the count again.
      expect(evs.some((e) => e.kind === 'runner.loopDetected')).toBe(true);
      expect(evs.filter((e) => e.kind === 'tool.completed' && /^Read README/.test(e.text)).length).toBe(1);
      const incident = (await api(pid, 'GET', '/monitor')).incidents.find((i: any) => i.source === 'koy');
      expect(incident.title).toMatch(/^implement task failed: No changes/);
      const userFacing = JSON.stringify([done.nextAction, done.result, done.notes, done.recovery, evs.map((e) => e.text), incident]);
      expect(userFacing).not.toMatch(/repeat guard|unused allowed command/i);
      expect(done.result.summary).toBe('Stopped after repeated actions');
    } finally { srv.ctx.models.run = run; srv.ctx.global.data.settings.autoRetry = true; }
  });
});

describe('an incident from start to finish', () => {
  it('closes once its fix is committed and re-checked; the run goes on; the same evidence never gets a second fix', async () => {
    const repo = gitRepo({ 'package.json': PKG, 'README.md': '# app\n', 'src/app.js': 'export const app = 1;\n' });
    fs.writeFileSync(path.join(repo, 'koy.yaml'), 'monitor:\n  enabled: true\n  autoFix: false\n  autoMerge: false\n'); // every fix waits for you
    const { pid, rt } = await open(repo);
    srv.ctx.global.data.settings.autoRetry = false;
    try {
      // Work that started before the fix (it fails later, the same way).
      const old = await api(pid, 'POST', '/tasks', { goal: 'Build the export', role: 'implement', draft: true });
      const t = await api(pid, 'POST', '/tasks', { goal: 'Build the import', role: 'implement', draft: true });
      failNow(rt, t.id, 'Model timed out after 30s');
      const inc = (await api(pid, 'GET', '/monitor')).incidents.find((i: any) => i.source === 'koy');
      expect(inc).toMatchObject({ status: 'open', count: 1, fixCommit: null });

      const fixing = await api(pid, 'POST', `/monitor/incidents/${inc.id}/fix`);
      expect((await loop(pid, fixing.loopRunId)).options['auto-merge']).toBe('off');
      const step = async (id: string) => (await loop(pid, fixing.loopRunId)).steps.find((s: any) => s.id === id)!;
      // The Incident Manager's triage report is applied by itself: it doesn't hold up the fix.
      await until(async () => (await step('repair')).status === 'waiting');
      expect((await changesets(pid, (await step('triage')).taskId)).map((c) => c.status)).toEqual(['committed']);
      expect(rt.monitor.incident(inc.id)).toMatchObject({ status: 'fixing', fixCommit: null });

      // You approve the fix: it is committed, and Quality re-checks it.
      const cs = (await changesets(pid, (await step('repair')).taskId))[0]!;
      const { commit } = await api(pid, 'POST', `/changesets/${cs.id}/approve`, {});
      expect(commit).toMatch(/^[0-9a-f]{7,}$/);
      expect(rt.monitor.incident(inc.id)).toMatchObject({ status: 'fixing', fixCommit: commit });
      // Quality's verdict is PASS (its own tests still wait for you): the incident is resolved now.
      await until(async () => (await step('verify')).status === 'waiting');
      expect((await api(pid, 'GET', `/tasks/${(await step('verify')).taskId}`)).result?.summary).toMatch(/VERDICT: PASS/);
      expect(rt.monitor.incident(inc.id)).toMatchObject({ status: 'resolved', fixCommit: commit });
      // The run goes on: Quality's tests are approved, the post-mortem is written, the report made.
      for (const c of await changesets(pid, (await step('verify')).taskId)) await api(pid, 'POST', `/changesets/${c.id}/approve`, {});
      await until(async () => (await loop(pid, fixing.loopRunId)).status === 'done');
      expect((await step('postmortem')).status).toBe('done');
      expect(rt.monitor.incident(inc.id)!.status).toBe('resolved');

      // Agents reading the logs aren't sent to fix it again.
      const logs = await srv.ctx.logs(pid);
      expect(logs).not.toContain(inc.id);
      expect(logs).not.toContain(t.id);

      // The work from before the fix fails the same way: counted, no second fix.
      const runs = rt.store.data.loopRuns!.length;
      failNow(rt, old.id, 'Model timed out after 45s');
      expect(rt.monitor.incident(inc.id)).toMatchObject({ status: 'resolved', count: 2 });
      expect((await api(pid, 'POST', `/monitor/incidents/${inc.id}/fix`)).status).toBe('resolved');
      expect(rt.store.data.loopRuns!.length).toBe(runs);

      // An incident left "fixing" by an earlier version catches up with its finished run.
      Object.assign(rt.monitor.incident(inc.id)!, { status: 'fixing', fixCommit: null });
      expect((await api(pid, 'GET', '/monitor')).incidents.find((i: any) => i.id === inc.id)).toMatchObject({ status: 'resolved', fixCommit: commit });

      // New work failing the same way after the fix: the fix didn't hold — open again.
      const after = await api(pid, 'POST', '/tasks', { goal: 'Build the sync', role: 'implement', draft: true });
      failNow(rt, after.id, 'Model timed out after 60s');
      expect(rt.monitor.incident(inc.id)).toMatchObject({ status: 'open', count: 3, fixCommit: null });
    } finally { srv.ctx.global.data.settings.autoRetry = true; }
  });

  it("a run that stops after the fix was committed leaves it watched, not open for another fix", async () => {
    const repo = gitRepo({ 'package.json': PKG, 'src/app.js': 'export const app = 1;\n' });
    fs.writeFileSync(path.join(repo, 'koy.yaml'), 'monitor:\n  enabled: true\n  autoFix: false\n');
    const { pid, rt } = await open(repo);
    srv.ctx.global.data.settings.autoRetry = false;
    try {
      const t = await api(pid, 'POST', '/tasks', { goal: 'Build the queue', role: 'implement', draft: true });
      failNow(rt, t.id, 'Model timed out after 30s');
      const inc = (await api(pid, 'GET', '/monitor')).incidents[0];
      const fixing = await api(pid, 'POST', `/monitor/incidents/${inc.id}/fix`);
      const step = async (id: string) => (await loop(pid, fixing.loopRunId)).steps.find((s: any) => s.id === id)!;
      // The low-risk fix is committed by itself; then the run is cancelled before Quality's re-check.
      await until(() => !!rt.monitor.incident(inc.id)!.fixCommit);
      await until(async () => !!(await step('verify')).taskId);
      await api(pid, 'POST', `/loops/${fixing.loopRunId}/cancel`);
      await until(() => rt.monitor.incident(inc.id)!.status !== 'fixing'); // the Monitor hears of the cancelled run a moment later
      expect(rt.monitor.incident(inc.id)).toMatchObject({ status: 'watching', fixCommit: expect.any(String) });
      expect((await api(pid, 'POST', `/monitor/incidents/${inc.id}/fix`)).loopRunId).toBe(fixing.loopRunId); // no new fix
    } finally { srv.ctx.global.data.settings.autoRetry = true; }
  });
});

describe("the Orchestrator's team with the Monitor on", () => {
  it('has the Monitor and the Incident Manager in every project whose koy.yaml turns monitoring on', async () => {
    const on = gitRepo({ 'package.json': PKG, 'koy.yaml': 'monitor:\n  enabled: true\n' });
    const off = gitRepo({ 'package.json': PKG, 'koy.yaml': 'pipelines: {}\n' });
    const a = await open(on); const b = await open(off);
    const keys = async (pid: string) => (await api(pid, 'GET', '/agents')).map((x: any) => x.key);
    expect(await keys(a.pid)).toEqual(expect.arrayContaining(['aiops', 'monitor', 'incident']));
    expect(await keys(b.pid)).not.toContain('monitor');
    // The chat's team (what the Orchestrator can hand work to) is the same roster.
    let system = '';
    const orig = { auto: srv.ctx.models.completeAuto.bind(srv.ctx.models), one: srv.ctx.models.complete.bind(srv.ctx.models) };
    srv.ctx.models.completeAuto = async (input, meta) => { system = String(input.system ?? ''); return orig.auto(input, meta); };
    srv.ctx.models.complete = async (id, input: any, meta) => { if (typeof input === 'object') system = String(input.system ?? ''); return orig.one(id, input, meta); };
    try {
      const s = await api(a.pid, 'POST', '/chat/sessions', {});
      await api(a.pid, 'POST', `/chat/sessions/${s.id}/messages`, { text: 'who is on the team?' });
      expect(system).toMatch(/- monitor: Monitor/); expect(system).toMatch(/- incident: Incident Manager/);
    } finally { srv.ctx.models.completeAuto = orig.auto; srv.ctx.models.complete = orig.one; }
    // Turning it on from Manage Agents does the same for the other project.
    await api(b.pid, 'PUT', '/monitor', { enabled: true });
    expect(await keys(b.pid)).toEqual(expect.arrayContaining(['monitor', 'incident']));
    // Without the plan that includes them, they aren't offered (and nothing breaks).
    if (COMMUNITY) return; // every feature, always
    srv.ctx.secrets.set('account:license', '');
    try { expect(await keys(a.pid)).not.toContain('monitor'); } finally { srv.ctx.secrets.set('account:license', license()); }
  });
});
