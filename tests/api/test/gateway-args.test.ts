/**
 * koy-gateway's own options answer and stop — asking for the version must never start a gateway on the data folder.
 */
import { describe, it, expect } from 'vitest';
import { spawnSync } from 'node:child_process';
import { BIN } from '../gateway';

const run = (args: string[]) => spawnSync(BIN, args, { encoding: 'utf8', timeout: 15_000, env: { ...process.env, KOY_ENV: 'sandbox', KOY_PORT: '0' } });

describe('koy-gateway options', () => {
  it('--version prints the version and exits', () => {
    const r = run(['--version']);
    expect(r.error).toBeUndefined();
    expect(r.status).toBe(0);
    expect(r.stdout).toMatch(/^koy-gateway \d+\.\d+\.\d+/);
  });

  it('--help lists the options and exits', () => {
    const r = run(['--help']);
    expect(r.status).toBe(0);
    expect(r.stdout).toContain('--ready-json');
  });

  it('an unknown option is refused instead of serving', () => {
    const r = run(['--bogus']);
    expect(r.status).toBe(2);
    expect(r.stderr).toContain('unknown option --bogus');
  });
});

describe('finding koy-gateway', () => {
  it('knows where the KOY IDE 2 installers put it', async () => {
    const { installedGateways } = await import('../../../packages/sdk/src/headless');
    expect(installedGateways('win32', { LOCALAPPDATA: String.raw`C:\Users\a\AppData\Local` }, String.raw`C:\Users\a`)[0]).toBe(String.raw`C:\Users\a\AppData\Local\KOY IDE 2\koy-gateway.exe`);
    expect(installedGateways('darwin', {}, '/Users/a')).toEqual(['/Applications/KOY IDE 2.app/Contents/MacOS/koy-gateway', '/Users/a/Applications/KOY IDE 2.app/Contents/MacOS/koy-gateway']);
    expect(installedGateways('linux', {}, '/home/a')).toContain('/usr/bin/koy-gateway');
  });
});
