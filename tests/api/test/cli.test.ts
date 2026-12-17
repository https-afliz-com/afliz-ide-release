/**
 * afliz CLI + SDK, end to end on stub data (sandbox): the built CLI runs headless — its own gateway in-process — and as
 * a server the SDK connects to.
 */
import { describe, it, expect, beforeAll } from 'vitest';
import { execFileSync, spawn, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { KoyClient } from '../../../packages/sdk/src/index';
// @ts-expect-error — plain ESM helper shared with scripts/sandbox.mjs
import { createWorkspace } from '../../../scripts/fixture.mjs';

const ROOT = path.resolve(__dirname, '../../..');
const CLI = path.join(ROOT, 'packages/cli/dist/afliz.cjs');
const box = fs.mkdtempSync(path.join(os.tmpdir(), 'koy-cli-'));
const data = path.join(box, 'data');
const afliz = (args: string[], cwd = box) => {
  // Like a CI runner: no Git identity anywhere, and Git may not guess one.
  const env = { ...process.env, GIT_CONFIG_GLOBAL: '/dev/null', GIT_CONFIG_NOSYSTEM: '1', GIT_CONFIG_COUNT: '1', GIT_CONFIG_KEY_0: 'user.useConfigOnly', GIT_CONFIG_VALUE_0: 'true' };
  const r = spawnSync(process.execPath, [CLI, ...args, '--sandbox', '--data', data], { cwd, encoding: 'utf8', timeout: 120_000, env });
  return { code: r.status, out: r.stdout, err: r.stderr, json: () => JSON.parse(r.stdout) };
};

beforeAll(() => {
  const shell = process.platform === 'win32'; // npm is npm.cmd there
  execFileSync('npm', ['run', 'build', '-w', '@koy/cli'], { cwd: ROOT, stdio: 'ignore', shell });
  execFileSync('npm', ['run', 'build', '-w', '@koy/cli', '--', '--release'], { cwd: ROOT, stdio: 'ignore', shell }); // fails if sandbox code is left in
}, 180_000);

describe('afliz release build: production only', () => {
  it('has no sandbox — no stub model, no demo data, no --sandbox', () => {
    const REL = path.join(ROOT, 'packages/cli/dist/afliz-release.cjs');
    const text = fs.readFileSync(REL, 'utf8');
    for (const marker of ['sandbox stub model', 'Ana Reviewer', '[stub reply from']) expect(text).not.toContain(marker);
    const r = spawnSync(process.execPath, [REL, 'status', '--sandbox'], { encoding: 'utf8' });
    expect(r.status).toBe(2); expect(r.stderr).toMatch(/--sandbox is not available in the release build/);
    expect(spawnSync(process.execPath, [REL, 'help'], { encoding: 'utf8' }).stdout).not.toContain('--sandbox');
    expect(spawnSync(process.execPath, [REL, '--version'], { encoding: 'utf8' }).stdout.trim()).toMatch(/^\d+\.\d+\.\d+$/);
  });
});

describe('afliz (headless, stub data)', () => {
  it('prints its version and help', () => {
    expect(afliz(['--version']).out.trim()).toMatch(/^\d+\.\d+\.\d+/);
    expect(afliz(['help']).out).toContain('afliz chat "<message>"'.replace('afliz ', '')); // listed under Commands
  });

  it('secret <NAME>: a pipeline secret for this project, read from stdin and never printed', () => {
    const dir = fs.mkdtempSync(path.join(box, 'secret-'));
    const run = (args: string[]) => spawnSync(process.execPath, [CLI, ...args, '--sandbox', '--data', data], { cwd: dir, encoding: 'utf8', timeout: 120_000, input: 'ghp_piped0123456789abcdefghij\n' });
    const r = run(['secret', 'FEEDBACK_GITHUB_TOKEN', '--trust']);
    expect(r.status, r.stderr).toBe(0);
    expect(r.stdout).toContain('FEEDBACK_GITHUB_TOKEN saved');
    expect(r.stdout + r.stderr).not.toContain('ghp_piped');
    // lower case is a keychain slot, not a pipeline secret
    expect(run(['secret', 'feedback']).stderr).toMatch(/Usage: afliz secret set <slot>/);
  });

  it('new: starts a project from a description, the Orchestrator plans it, and the plan runs to the end', () => {
    const r = afliz(['new', 'Build a counter library: 1. update the README 2. create a Counter class in src/counter.js', '--dir', path.join(box, 'projects'), '--trust', '--do', 'Run plan', '--wait', '--approve', '--json']);
    expect(r.code).toBe(0);
    const j = r.json();
    expect(j.project.path).toBe(path.join(box, 'projects', 'counter-library'));
    expect(j.tasks.map((t: any) => [t.goal, t.status])).toEqual([
      ['Build a counter library — create a Counter class in src/counter.js', 'done'], // ordered: the code first …
      ['Build a counter library — update the README', 'done'],                          // … the README after it
    ]);
    expect(execFileSync('git', ['log', '--format=%s'], { cwd: j.project.path, encoding: 'utf8' })).toMatch(/Counter class.*\(KOY t-\d+\)/);
    // No Git identity on the machine: the new project got its own, so the agents' commits went through.
    expect(execFileSync('git', ['log', '-1', '--format=%an <%ae>'], { cwd: j.project.path, encoding: 'utf8', env: { ...process.env, GIT_CONFIG_GLOBAL: '/dev/null' } }).trim()).toBe('KOY IDE 2 <koy@localhost>');
  });

  it('task / tasks / show / troubleshoot / perf / status on an existing project', () => {
    const ws = createWorkspace(path.join(box, 'ws'));
    expect(afliz(['status'], ws).out).toMatch(/project: Workspace Trust needed/); // agents never work in an untrusted folder
    const t = afliz(['task', 'add a multiply(a, b) function to src/math.js', '--agent', 'implement', '--wait', '--approve', '--trust', '--json'], ws);
    expect(t.code).toBe(0);
    expect(t.json()).toEqual([expect.objectContaining({ role: 'implement', status: 'done' })]);
    const id = t.json()[0].id;
    expect(afliz(['tasks', '--status', 'done', '--json'], ws).json().map((x: any) => x.id)).toEqual([id]);
    expect(afliz(['show', id], ws).out).toMatch(/tests: passed \(npm test\)/);
    const scan = afliz(['troubleshoot', '--wait', '--json'], ws).json();
    expect(scan).toMatchObject({ status: 'done', message: expect.stringMatching(/^No problems found — npm test ✓/) });
    const perf = afliz(['perf', '--wait', '--approve', '--json'], ws);
    expect(perf.json()).toEqual([expect.objectContaining({ role: 'quality', status: 'done' })]); // performance is Quality's job
    // Every agent run is a task: implement, the troubleshooting scan, and Quality.
    expect(afliz(['status', '--json'], ws).json()).toMatchObject({ headless: true, gateway: { env: 'sandbox' }, tasks: { total: 3, done: 3 } });
  }, 120_000);

  it('pipeline / smoke: koy.yaml pipelines run from the CLI, each step a task; approval with --yes', () => {
    const ws = createWorkspace(path.join(box, 'ws-pipe'));
    fs.writeFileSync(path.join(ws, 'koy.yaml'), "pipelines:\n  smoke:\n    steps:\n      - { id: pack, name: Package, run: 'echo packaged', agent: aiops }\n      - { id: smoke, name: Smoke test, run: 'echo smoke ok', agent: quality }\n");
    execFileSync('git', ['add', '-A'], { cwd: ws }); execFileSync('git', ['-c', 'user.email=t@t', '-c', 'user.name=t', 'commit', '-qm', 'pipelines'], { cwd: ws });
    expect(afliz(['pipelines', '--trust'], ws).out).toMatch(/smoke \(not approved yet: run it with --yes\)[\s\S]*1\. pack {7}Package — echo packaged/);
    const refused = afliz(['smoke'], ws);
    expect(refused.code).toBe(3); expect(refused.err).toMatch(/Approve the "smoke" pipeline first[\s\S]*echo smoke ok[\s\S]*--yes/);
    const ran = afliz(['smoke', '--yes'], ws);
    expect(ran.code).toBe(0);
    expect(ran.out).toMatch(/✓ Package \(t-\d+\)[\s\S]*✓ Smoke test \(t-\d+\)[\s\S]*✓ smoke done: All 2 steps passed/);
    expect(afliz(['pipeline', 'smoke', '--only', 'smoke', '--json'], ws).json()).toMatchObject({ status: 'done', steps: [{ status: 'skipped' }, { status: 'done' }] });
  }, 120_000);

  it('serve: a headless gateway the SDK talks to', async () => {
    const port = 45000 + Math.floor(Math.random() * 1000);
    const p = spawn(process.execPath, [CLI, 'serve', '--sandbox', '--data', path.join(box, 'serve-data'), '--port', String(port), '--token', 'cli-test-token-0123', '--json'], { stdio: ['ignore', 'pipe', 'pipe'] });
    try {
      let outText = ''; p.stdout.on('data', (d) => (outText += d));
      for (let i = 0; i < 100 && !outText.includes('"url"'); i++) await new Promise((r) => setTimeout(r, 100));
      expect(JSON.parse(outText)).toEqual({ url: `http://127.0.0.1:${port}`, token: 'cli-test-token-0123' });
      const koy = new KoyClient({ url: `http://127.0.0.1:${port}`, token: 'cli-test-token-0123' });
      expect((await koy.health()).env).toBe('sandbox');
      const ws = createWorkspace(path.join(box, 'ws-sdk'));
      await expect(koy.openProject(ws)).rejects.toThrow(/Workspace Trust needed/);
      await koy.openProject(ws, { trust: true });
      const r = await koy.chat('Add a multiply(a, b) function to src/math.js with tests');
      const ids = await koy.runAction(r.actions, 'Run plan');
      const done = await koy.waitForTasks(ids, { approve: true });
      expect(done.map((t) => [t.role, t.status])).toEqual([['explore', 'done'], ['implement', 'done'], ['quality', 'done']]);
      // Explore wrote the PRD (applied at once); the approved change created the TRD and added to its change log.
      expect(fs.readFileSync(path.join(ws, 'docs', 'PRD.md'), 'utf8')).toMatch(/## Overview and goals[\s\S]*## User stories and acceptance criteria[\s\S]*## Business requirements/);
      const trd = fs.readFileSync(path.join(ws, 'docs', 'TRD.md'), 'utf8');
      expect(trd).toMatch(/## Architecture[\s\S]*## Security requirements[\s\S]*## Change log/);
      expect(trd).toMatch(/· t-\d+ \(Implement\): /);
      await expect(new KoyClient({ url: `http://127.0.0.1:${port}`, token: 'wrong' }).memory()).rejects.toThrow(/token/i);
    } finally { p.kill('SIGTERM'); }
  }, 120_000);
});
