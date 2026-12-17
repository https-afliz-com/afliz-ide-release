/**
 * The afliz CLI works through the open KOY IDE 2 app — found by the gateway.json in the app's profile folder
 * (`<appData>/KOY IDE 2/koy/`), like the gateway's own afliz — instead of starting a separate headless gateway.
 */
import { describe, it, expect, beforeAll, afterAll } from 'vitest';
import { execFileSync, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { startServer, type RunningServer } from '../gateway';

const ROOT = path.resolve(__dirname, '../../..');
const CLI = path.join(ROOT, 'packages/cli/dist/afliz.cjs');
const home = fs.mkdtempSync(path.join(os.tmpdir(), 'koy-app-'));
// where the app's profile lives on each OS, under a throwaway home
const appData = process.platform === 'win32' ? path.join(home, 'AppData', 'Roaming') : process.platform === 'darwin' ? path.join(home, 'Library', 'Application Support') : path.join(home, '.config');
const env = { ...process.env, HOME: home, USERPROFILE: home, APPDATA: appData, XDG_CONFIG_HOME: appData, KOY_DATA_DIR: '' };
let gw: RunningServer;

beforeAll(async () => {
  execFileSync('npm', ['run', 'build', '-w', '@koy/cli'], { cwd: ROOT, stdio: 'ignore', shell: process.platform === 'win32' });
  gw = await startServer();
}, 180_000);
afterAll(async () => { await gw?.close(); });

const status = () => spawnSync(process.execPath, [CLI, 'status'], { cwd: home, encoding: 'utf8', timeout: 60_000, env });

describe('afliz finds the running app', () => {
  it('in the KOY IDE 2 profile folder', () => {
    const dir = path.join(appData, 'KOY IDE 2', 'koy');
    fs.mkdirSync(dir, { recursive: true });
    fs.writeFileSync(path.join(dir, 'gateway.json'), JSON.stringify({ url: gw.url, token: gw.token, version: '2.1.1', pid: process.pid }));
    const r = status();
    expect(r.stderr).toContain('using the running KOY IDE 2 (v2.1.1)');
  });

  it('not when the app that wrote it has quit', () => {
    const dir = path.join(appData, 'KOY IDE 2', 'koy');
    fs.writeFileSync(path.join(dir, 'gateway.json'), JSON.stringify({ url: gw.url, token: gw.token, version: '2.1.1', pid: 2 ** 22 + 7 }));
    expect(status().stderr).not.toContain('using the running KOY IDE 2');
  });
});
