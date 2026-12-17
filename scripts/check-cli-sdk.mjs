// node scripts/check-cli-sdk.mjs — the release's CLI and SDK, tested as a customer would use them (what the release
// workflow's "CLI + SDK" job did, now a step of the release pipeline on this computer). Run it after
// `node scripts/release-flow.mjs package` (or `npm run build -w @koy/cli -- --release && npm run build -w @koy/sdk &&
// cargo build --release -p koy-gateway --no-default-features`):
//   1. the release CLI: --version, --sandbox is refused, `afliz serve` starts a production gateway;
//   2. the SDK package: installed from its .tgz into an empty project, a whole Orchestrator plan through KoyClient (ESM)
//      against a sandbox gateway, a call from CommonJS, and startHeadless() with the production gateway.
import { execFileSync, spawn, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import { currentVersion, root } from './changelog.mjs';

const v = currentVersion();
const exe = process.platform === 'win32' ? '.exe' : '';
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'koy-cli-sdk-'));
const TOKEN = 'ci-token-0123456789';
const log = (m) => console.log(`check-cli-sdk: ${m}`);
class Failed extends Error {}
const fail = (m) => { throw new Failed(m); };
const node = (args, o = {}) => spawnSync(process.execPath, args, { cwd: root, encoding: 'utf8', ...o });
const releaseCli = path.join(root, 'packages/cli/dist/afliz-release.cjs');
const releaseGateway = path.join(root, 'target/release', `koy-gateway${exe}`);
const tgz = path.join(root, `packages/sdk/dist/koy-sdk-${v}.tgz`);

/** A gateway through the CLI's `serve`; resolves once /health answers. */
async function serve(cli, port, env, extra = []) {
  const p = spawn(process.execPath, [cli, 'serve', ...extra, '--port', String(port), '--token', TOKEN, '--data', path.join(tmp, `gw-${port}`)], { cwd: root, env: { ...process.env, ...env }, stdio: 'inherit' });
  for (let i = 0; i < 60; i++) {
    const h = await fetch(`http://127.0.0.1:${port}/api/v1/health`).then((r) => r.json()).catch(() => null);
    if (h) return { p, health: h };
    await new Promise((r) => setTimeout(r, 500));
  }
  p.kill(); fail(`the gateway on port ${port} didn't start`);
}

try {
  for (const f of [releaseCli, releaseGateway, tgz]) if (!fs.existsSync(f)) fail(`${path.relative(root, f)} is missing — run the package step first`);
  // 1. The release CLI.
  const ver = node([releaseCli, '--version']);
  if (ver.status !== 0 || /development build/i.test(ver.stdout)) fail(`afliz-release --version: ${ver.stdout}${ver.stderr}`);
  if (node([releaseCli, 'status', '--sandbox']).status === 0) fail('the release CLI accepted --sandbox');
  const prod = await serve(releaseCli, 4390, { KOY_GATEWAY_BIN: releaseGateway });
  prod.p.kill('SIGTERM');
  if (prod.health.env !== 'production') fail(`the release CLI's gateway runs as ${prod.health.env}, not production`);
  log(`release CLI ok (${ver.stdout.trim()})`);

  // 2. The SDK package against a sandbox gateway (development CLI + gateway: the stub model).
  execFileSync('npm', ['run', 'build', '-w', '@koy/cli'], { cwd: root, stdio: 'inherit', shell: process.platform === 'win32' });
  execFileSync('cargo', ['build', '-p', 'koy-gateway'], { cwd: root, stdio: 'inherit' });
  const dev = await serve(path.join(root, 'packages/cli/dist/afliz.cjs'), 4391, { KOY_GATEWAY_BIN: path.join(root, 'target/debug', `koy-gateway${exe}`) }, ['--sandbox']);
  try {
    const consumer = path.join(tmp, 'consumer'); fs.mkdirSync(consumer);
    execFileSync('npm', ['init', '-y'], { cwd: consumer, stdio: 'ignore', shell: process.platform === 'win32' });
    execFileSync('npm', ['install', '--no-audit', '--no-fund', tgz], { cwd: consumer, stdio: 'inherit', shell: process.platform === 'win32' });
    const ws = path.join(tmp, 'ws');
    (await import(pathToFileURL(path.join(root, 'scripts/fixture.mjs')).href)).createWorkspace(ws);
    const run = (args, env = {}) => { const r = node(args, { cwd: consumer, env: { ...process.env, ...env } }); process.stdout.write(r.stdout); if (r.status !== 0) fail(`${args.join(' ').slice(0, 80)}…\n${r.stderr}`); };
    run(['--input-type=module', '-e', `import { KoyClient } from '@koy/sdk'; const k = new KoyClient({ url: 'http://127.0.0.1:4391', token: '${TOKEN}' }); await k.openProject(${JSON.stringify(ws)}, { trust: true }); const r = await k.chat('Add a multiply(a, b) function to src/math.js with tests'); const d = await k.waitForTasks(await k.runAction(r.actions, 'Run plan'), { approve: true }); if (d.some((t) => t.status !== 'done')) { console.error(d); process.exit(1); } console.log('ESM ok', d.length);`]);
    run(['-e', `const { KoyClient } = require('@koy/sdk'); new KoyClient({ url: 'http://127.0.0.1:4391', token: '${TOKEN}' }).health().then((h) => console.log('CJS ok', h.version))`]);
    run(['--input-type=module', '-e', `import { startHeadless } from '@koy/sdk/headless'; const h = await startHeadless({ dataDir: ${JSON.stringify(path.join(tmp, 'hl'))} }); console.log('headless', (await h.client.health()).env); await h.close(); process.exit(0);`], { KOY_GATEWAY_BIN: releaseGateway });
  } finally { dev.p.kill(); }
  log(`SDK ok (koy-sdk-${v}.tgz)`);
} catch (e) {
  console.error(`check-cli-sdk: ✖ ${e instanceof Failed ? e.message : e.stack ?? e}`); process.exitCode = 1;
} finally { fs.rmSync(tmp, { recursive: true, force: true }); }
