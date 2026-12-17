/**
 * /troubleshoot security on a real npm project (run L-3, 2026-11-04): real npm, a real lockfile, a local registry with
 * the shape of the case that failed — a transitive package pinned vulnerable by the lockfile while package.json's range
 * looks patched, and `fixAvailable` pointing at a downgrade of another package. Only the model is scripted.
 */
import { describe, it, expect, beforeAll, afterAll } from 'vitest';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import zlib from 'node:zlib';
import { exec, execSync } from 'node:child_process';
import { promisify } from 'node:util';
import { startServer, type RunningServer } from '../gateway';
import { SHELL_APP } from './helpers';

const tmp = (p: string) => fs.mkdtempSync(path.join(os.tmpdir(), p));
const exe = (cmd: string, cwd: string) => execSync(cmd, { cwd, encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'] });
/** npm talks to the registry in this process: it must not block the event loop. */
const npm = async (cmd: string, cwd: string) => { await promisify(exec)(cmd, { cwd }); };

// ── a local registry: parent-lib 1.0.0 pins vuln-lib 1.0.0 (vulnerable; 1.0.1 is patched), parent-lib 0.9.0 uses vuln-lib 0.9.0 ──
let registry: http.Server; let reg = ''; let advisories = true;
const tarballs = new Map<string, Buffer>();
const pack = (name: string, version: string, dependencies: Record<string, string>) => {
  const d = tmp('koy-sec-pack-');
  fs.mkdirSync(path.join(d, 'package'));
  fs.writeFileSync(path.join(d, 'package/package.json'), JSON.stringify({ name, version, main: 'index.js', dependencies }));
  fs.writeFileSync(path.join(d, 'package/index.js'), `module.exports = ${JSON.stringify(version)};\n`);
  exe('tar czf p.tgz package', d);
  tarballs.set(`${name}-${version}.tgz`, fs.readFileSync(path.join(d, 'p.tgz')));
};
const PKGS: Record<string, Record<string, Record<string, string>>> = {
  'vuln-lib': { '0.9.0': {}, '1.0.0': {}, '1.0.1': {} },
  'parent-lib': { '0.9.0': { 'vuln-lib': '0.9.0' }, '1.0.0': { 'vuln-lib': '1.0.0' } },
};
const packument = (name: string) => {
  const versions = PKGS[name]!;
  const latest = Object.keys(versions).at(-1)!;
  return {
    name, 'dist-tags': { latest },
    versions: Object.fromEntries(Object.entries(versions).map(([version, dependencies]) => [version, { name, version, dependencies, dist: { tarball: `${reg}/${name}-${version}.tgz` } }])),
  };
};

let srv: RunningServer;
const api = async (pid: string, m: string, u: string, b?: unknown) => {
  const r = await fetch(`${srv.url}/api/v1${u}`, { method: m, headers: { authorization: 'Bearer t', 'content-type': 'application/json', 'x-koy-project-id': pid }, body: b ? JSON.stringify(b) : undefined });
  return r.json() as Promise<any>;
};

beforeAll(async () => {
  for (const [n, vs] of Object.entries(PKGS)) for (const [v, deps] of Object.entries(vs)) pack(n, v, deps);
  registry = http.createServer((req, res) => {
    const url = req.url!.split('?')[0]!;
    const send = (code: number, body: unknown) => { res.writeHead(code, { 'content-type': 'application/json' }); res.end(JSON.stringify(body)); };
    if (req.method === 'POST' && url.includes('/advisories/bulk')) {
      const chunks: Buffer[] = [];
      req.on('data', (c) => chunks.push(c));
      req.on('end', () => {
        const raw = Buffer.concat(chunks);
        const asked = JSON.parse((req.headers['content-encoding'] === 'gzip' ? zlib.gunzipSync(raw) : raw).toString());
        send(200, advisories && asked['vuln-lib'] ? { 'vuln-lib': [{ id: 1, url: 'https://example.test/advisory/1', title: 'vuln-lib: template bypass', severity: 'critical', cwe: [], cvss: { score: 9, vectorString: null }, vulnerable_versions: '>=1.0.0 <=1.0.0' }] } : {});
      });
      return;
    }
    const tgz = tarballs.get(url.slice(1));
    if (tgz) { res.writeHead(200, { 'content-type': 'application/octet-stream' }); res.end(tgz); return; }
    const name = decodeURIComponent(url.slice(1));
    if (PKGS[name]) return send(200, packument(name));
    send(404, { error: 'not found' });
  });
  await new Promise<void>((r) => registry.listen(0, '127.0.0.1', () => r()));
  reg = `http://127.0.0.1:${(registry.address() as any).port}`;
  srv = await startServer({ dataDir: tmp('koy-sec-data-'), port: 0, token: 't', stubLlm: true });
}, 60_000);
afterAll(async () => { await srv.close(); registry.close(); });

/** A project as L-3 found it: package.json's override reads patched (^1.0.0), the lockfile pins the vulnerable 1.0.0. */
const openProject = async (o: { installed?: boolean } = {}) => {
  const repo = tmp('koy-sec-repo-');
  const pkg: any = { name: 'sec', version: '1.0.0', scripts: { test: 'node test.js' }, dependencies: { 'parent-lib': '1.0.0' } };
  fs.writeFileSync(path.join(repo, '.npmrc'), `registry=${reg}/\n`);
  fs.writeFileSync(path.join(repo, 'package.json'), JSON.stringify(pkg, null, 2) + '\n');
  fs.mkdirSync(path.join(repo, 'src'));
  fs.writeFileSync(path.join(repo, 'src/index.js'), "module.exports = require('parent-lib');\n");
  fs.writeFileSync(path.join(repo, 'test.js'), "require('./src/index.js'); console.log('ok');\n");
  fs.writeFileSync(path.join(repo, '.gitignore'), 'node_modules/\n.koy/\n');
  await npm('npm install --package-lock-only --no-audit --no-fund', repo);
  fs.writeFileSync(path.join(repo, 'package.json'), JSON.stringify({ ...pkg, overrides: { 'vuln-lib': '^1.0.0' } }, null, 2) + '\n');
  if (o.installed) {
    await npm('npm ci --no-audit --no-fund', repo);
    fs.writeFileSync(path.join(repo, 'node_modules/sentinel.txt'), 'the project\'s own packages\n');
  }
  exe('git init -q -b main && git config user.email t@t && git config user.name t && git add -A && git commit -q -m init', repo);
  const pid = (await api('', 'POST', '/projects/open', { path: repo, isNew: true })).project.id as string;
  await api(pid, 'POST', '/trust/accept', { mode: 'trust-defaults' });
  await api(pid, 'POST', `/apps/${SHELL_APP}/connect`, { grantedPerms: ['exec', 'fs'] });
  return { repo, pid };
};

type Turn = { tool: string; args: Record<string, unknown> };
/** A scripted model: per agent, the actions it takes in order (the last one repeats); everything it was told is kept. */
const script = (plan: Record<string, Turn[]>) => {
  const told: { role: string; system: string; brief: string; last: string }[] = [];
  const at: Record<string, number> = {};
  srv.ctx.models.run = async (_id: string, input: any) => {
    const brief = String(input.messages[0]?.content);
    const role = /^ROLE: (\w+)/m.exec(brief)?.[1] ?? '';
    told.push({ role, system: String(input.system), brief, last: String(input.messages.at(-1)?.content) });
    const list = plan[role] ?? [{ tool: 'finish', args: { summary: role === 'quality' ? 'VERDICT: PASS — checked' : 'Done' } }];
    // Each task of a role starts its script again when the conversation restarts.
    if (input.messages.length === 1) at[role] = 0;
    const turn = list[Math.min(at[role] ?? 0, list.length - 1)]!;
    at[role] = (at[role] ?? 0) + 1;
    return { text: JSON.stringify(turn), inputTokens: 1, outputTokens: 1 };
  };
  return told;
};
const run = (command: string) => ({ tool: 'run_command', args: { command } });
const finish = (summary: string) => ({ tool: 'finish', args: { summary } });

const startRun = async (pid: string) => (await api(pid, 'POST', '/loops', { loop: 'troubleshoot', goal: '', options: { security: '1' } })).id as string;
const waitFor = async (pid: string, id: string, ok: (r: any) => boolean, ms = 60_000) => {
  const end = Date.now() + ms;
  for (;;) {
    const r = await api(pid, 'GET', `/loops/${id}`);
    if (ok(r) || r.status !== 'running' || Date.now() > end) return r;
    await new Promise((x) => setTimeout(x, 100));
  }
};
const approveAll = async (pid: string, id: string, ms = 120_000) => {
  const end = Date.now() + ms;
  for (;;) {
    const r = await api(pid, 'GET', `/loops/${id}`);
    if (r.status !== 'running' || Date.now() > end) return r;
    for (const st of r.steps.filter((x: any) => x.status === 'waiting' && x.taskId)) {
      for (const cs of await api(pid, 'GET', `/changesets?taskId=${st.taskId}`)) {
        if (['approved', 'committed', 'rejected'].includes(cs.status)) continue;
        for (const f of cs.files) await api(pid, 'POST', `/changesets/${cs.id}/review-file`, { path: f.path });
        await api(pid, 'POST', `/changesets/${cs.id}/approve`, { stepUp: true });
      }
      if ((await api(pid, 'GET', `/tasks/${st.taskId}`)).status === 'awaiting-approval') await api(pid, 'POST', `/tasks/${st.taskId}/approve`);
    }
    await new Promise((x) => setTimeout(x, 100));
  }
};
const lockedVersion = (dir: string) => JSON.parse(fs.readFileSync(path.join(dir, 'package-lock.json'), 'utf8')).packages['node_modules/vuln-lib'].version;

describe('the scan says what is locked and what really fixes it', () => {
  it('the patched version of the package itself, never a downgrade of the package that brings it in', async () => {
    const { pid } = await openProject();
    script({});
    const id = await startRun(pid);
    const r = await waitFor(pid, id, (x) => x.steps[1]?.taskId);
    expect(r.goal).not.toContain('parent-lib@0.9.0');
    expect(r.goal).toContain('vuln-lib 1.0.0 → 1.0.1');
    const scan = r.steps[0].summary as string;
    expect(scan).toMatch(/SECURITY SCAN — 1 to fix, 0 to waive/); // parent-lib only carries vuln-lib: not a second thing to fix
    expect(scan).toMatch(/vuln-lib \(critical, npm audit\).*locked 1\.0\.0.*→ 1\.0\.1/);
    expect(scan).toMatch(/"overrides" entry/);
    expect(scan).toContain('comes through parent-lib');
    await api(pid, 'POST', `/loops/${id}/cancel`);
  }, 90_000);
});

describe('Locate only looks', () => {
  it('Explore told to change nothing cannot write its documents, and leaves nothing to approve', async () => {
    const { repo, pid } = await openProject();
    const head = exe('git rev-parse HEAD', repo);
    const told = script({ explore: [{ tool: 'write_file', args: { path: 'docs/PRD.md', content: '# PRD\n' } }, { tool: 'write_file', args: { path: 'docs/TRD.md', content: '# TRD\n' } }, finish('Located: package-lock.json')] });
    const id = await startRun(pid);
    const r = await waitFor(pid, id, (x) => x.steps.find((s: any) => s.id === 'repair')?.taskId);
    const locate = r.steps.find((s: any) => s.id === 'locate');
    expect(locate.status).toBe('done');
    const task = await api(pid, 'GET', `/tasks/${locate.taskId}`);
    expect(task.access.filesystem).toBe('read');
    expect(await api(pid, 'GET', `/changesets?taskId=${locate.taskId}`)).toEqual([]);
    expect(fs.existsSync(path.join(repo, 'docs/PRD.md'))).toBe(false);
    expect(exe('git rev-parse HEAD', repo)).toBe(head);
    const first = told.find((x) => x.role === 'explore')!;
    expect(first.brief).toMatch(/FILES YOU MAY WRITE: none/);
    expect(first.brief).toMatch(/READ-ONLY/);
    expect(told.filter((x) => x.role === 'explore').some((x) => /read-only/.test(x.last) && x.last.startsWith('RESULT of write_file'))).toBe(true);
    await api(pid, 'POST', `/loops/${id}/cancel`);
  }, 90_000);
});

describe('the Troubleshooter can install, fix and prove it', () => {
  const fixed = JSON.stringify({ name: 'sec', version: '1.0.0', scripts: { test: 'node test.js' }, dependencies: { 'parent-lib': '1.0.0' }, overrides: { 'vuln-lib': '^1.0.1' } }, null, 2);
  const checked = [{ tool: 'read_file', args: { path: 'package.json' } }, run('npm test'), run('npm audit'), finish('VERDICT: PASS — npm audit reports nothing')];
  const fixScript = [
    run('npm test'), // works at once: KOY installed the locked packages in the task's worktree
    run('npm audit'),
    { tool: 'read_file', args: { path: 'package.json' } },
    { tool: 'write_file', args: { path: 'package.json', content: fixed } },
    run('npm install --package-lock-only'),
    run('npm update vuln-lib --package-lock-only'),
    run('npm ci'),
    run('npm test'),
    run('npm audit'),
    finish('ROOT CAUSE · package-lock.json pinned vuln-lib 1.0.0. FIX · override to ^1.0.1. VERIFY · npm audit reports nothing.'),
  ];

  it('with no installed packages: a real test run, an override in the lockfile, audit as proof, nothing outside the worktree', async () => {
    const { repo, pid } = await openProject();
    expect(lockedVersion(repo)).toBe('1.0.0');
    const told = script({ troubleshoot: [...fixScript, finish('✓ every package fixed — npm audit: clean')], quality: checked });
    const id = await startRun(pid);
    const r = await approveAll(pid, id);
    expect({ status: r.status, message: r.message }).toMatchObject({ status: 'done' });
    const repair = await api(pid, 'GET', `/tasks/${r.steps.find((s: any) => s.id === 'repair').taskId}`);
    expect(repair.evidence.tests).toMatch(/^passed/);
    expect(repair.evidence.commands).toEqual(expect.arrayContaining(['npm ci', 'npm install --package-lock-only', 'npm update vuln-lib --package-lock-only', 'npm audit']));
    const brief = told.find((x) => x.role === 'troubleshoot')!.brief;
    expect(brief).toMatch(/SHELL COMMANDS ALLOWED:.*npm ci.*npm install --package-lock-only.*npm update.*npm audit/);
    expect(brief).toMatch(/locked/i);
    // The first test run passed, the audit in the worktree saw the vulnerable version, the fix went through the lockfile.
    const seen = told.filter((x) => x.role === 'troubleshoot').map((x) => x.last);
    expect(seen[1]).toMatch(/^RESULT of run_command:\nexit 0/);
    expect(seen[2]).toMatch(/^RESULT of run_command:\nexit 1[\s\S]*vuln-lib/);
    // After the change the same checks run again (the loop guard only stops repeats with nothing changed in between), and audit is clean.
    expect(seen.join('\n')).not.toMatch(/You already did exactly that/);
    expect(seen.join('\n')).toMatch(/found 0 vulnerabilities/);
    expect(lockedVersion(repo)).toBe('1.0.1');
    expect(exe('git log -1 --stat --format=%s', repo)).toMatch(/package-lock\.json/);
    expect(fs.existsSync(path.join(repo, 'node_modules'))).toBe(false); // the project itself wasn't touched
  }, 240_000);

  it('with installed packages: tasks share them through a link, and `npm ci` never reaches the project\'s own folder', async () => {
    const { repo, pid } = await openProject({ installed: true });
    script({ troubleshoot: [...fixScript, finish('✓ every package fixed — npm audit: clean')], quality: checked });
    const id = await startRun(pid);
    const r = await approveAll(pid, id);
    expect({ status: r.status, message: r.message }).toMatchObject({ status: 'done' });
    expect(fs.readFileSync(path.join(repo, 'node_modules/sentinel.txt'), 'utf8')).toContain('own packages');
    expect(JSON.parse(fs.readFileSync(path.join(repo, 'node_modules/vuln-lib/package.json'), 'utf8')).version).toBe('1.0.0');
  }, 240_000);

  it('never `npm install <package>` or scripts: only the lockfile decides what gets installed', async () => {
    const { pid } = await openProject();
    const told = script({ troubleshoot: [run('npm install left-pad'), run('npm ci --foreground-scripts'), { tool: 'read_file', args: { path: 'package-lock.json' } }, { tool: 'write_file', args: { path: 'package-lock.json', content: '{}' } }, finish('WAIVE: nothing to do')] });
    const id = await startRun(pid);
    await waitFor(pid, id, (x) => (x.steps.find((s: any) => s.id === 'repair')?.status === 'failed'), 5_000);
    const mine = told.filter((x) => x.role === 'troubleshoot');
    await new Promise((x) => setTimeout(x, 3000));
    expect(mine.map((x) => x.last).join('\n')).toMatch(/Denied: not allowed here/);
    expect(mine.map((x) => x.last).join('\n')).toMatch(/npm writes the lockfile/);
    await api(pid, 'POST', `/loops/${id}/cancel`);
  }, 60_000);
});

describe('npm audit decides, not what a model read in package.json', () => {
  const claim = 'WAIVE: already patched — package.json overrides vuln-lib ^1.0.0, so no vulnerable range is left';

  it('a waive with the lockfile still vulnerable is refused; the same conclusion twice ends the run instead of burning a third attempt', async () => {
    const { pid } = await openProject();
    const told = script({ troubleshoot: [finish(claim)], orchestrator: [finish('ROOT CAUSE — tests. TRY INSTEAD — install')] });
    const id = await startRun(pid);
    const r = await waitFor(pid, id, () => false, 120_000);
    expect(r.status).toBe('failed');
    const seen = told.filter((x) => x.role === 'troubleshoot').map((x) => x.last);
    expect(seen.join('\n')).toMatch(/NOT FINISHED: npm audit[^\n]*vuln-lib 1\.0\.0/);
    expect(r.message).toMatch(/npm audit still reports vuln-lib 1\.0\.0/);
    const tasks = (await api(pid, 'GET', '/tasks?agent=troubleshoot')) as any[];
    const attempts = (tasks as any).tasks ?? tasks;
    const mine = attempts.filter((t: any) => t.role === 'troubleshoot' && /Diagnose/.test(t.goal));
    expect(mine.length).toBe(2); // not three
    expect(mine.map((t: any) => t.retryNote ?? '').join(' ')).toMatch(/same conclusion/);
  }, 180_000);

  it('a waive npm audit agrees with is accepted, without a test run it has nothing to prove with', async () => {
    const { pid } = await openProject();
    script({ troubleshoot: [{ tool: 'list_files', args: {} }, finish('WAIVE: npm audit reports nothing any more')] });
    const id = await startRun(pid);
    const r0 = await waitFor(pid, id, (x) => x.steps.find((s: any) => s.id === 'repair')?.taskId);
    advisories = false; // the advisory was withdrawn after the scan
    try {
      const r = await waitFor(pid, r0.id, () => false, 60_000);
      expect({ status: r.status, waived: r.options.waived }).toMatchObject({ status: 'done', waived: expect.stringContaining('npm audit reports nothing') });
    } finally { advisories = true; }
  }, 90_000);
});
