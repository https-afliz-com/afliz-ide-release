/**
 * A headless KOY gateway: the same gateway the desktop app runs, without a window — for servers, CI and scripts. It is
 * the `koy-gateway` program (Rust), started as a child process. `sandbox: true` uses the stub model and demo data (for
 * tests; development builds of koy-gateway only); otherwise it uses your real models and keys, stored (encrypted) in
 * `dataDir`.
 *
 * Where koy-gateway comes from: `bin`, else KOY_GATEWAY_BIN, else next to this script (the CLI release ships it
 * there), else this repository's build (target/release, then target/debug — the other way round for the sandbox, which
 * only development builds have), else the installed KOY IDE 2 app's own copy (not for the sandbox: installed builds
 * have none), else `koy-gateway` on PATH.
 */
import { spawn, type ChildProcess } from 'node:child_process';
import crypto from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { KoyClient } from './index';

export interface HeadlessOptions { dataDir?: string; port?: number; host?: string; token?: string; sandbox?: boolean; version?: string; bin?: string }
export interface Headless { url: string; token: string; client: KoyClient; close(): Promise<void> }

const EXE = process.platform === 'win32' ? 'koy-gateway.exe' : 'koy-gateway';
export function gatewayBinary(bin?: string, sandbox = false): string {
  const here = typeof __dirname === 'string' ? __dirname : process.cwd();
  const candidates = [bin, process.env.KOY_GATEWAY_BIN, path.join(here, EXE)];
  const builds = sandbox ? ['debug', 'release'] : ['release', 'debug'];
  for (let d = here; ; d = path.dirname(d)) {
    candidates.push(...builds.map((b) => path.join(d, 'target', b, EXE)));
    if (path.dirname(d) === d) break;
  }
  if (!sandbox) candidates.push(...installedGateways());
  return candidates.find((p): p is string => !!p && fs.existsSync(p)) ?? 'koy-gateway';
}

/** Where the KOY IDE 2 installers put koy-gateway (beside the app's own program). */
export function installedGateways(platform = process.platform, env: NodeJS.ProcessEnv = process.env, home = os.homedir()): string[] {
  if (platform === 'win32') {
    const roots = [env.LOCALAPPDATA ?? path.join(home, 'AppData', 'Local'), env.ProgramFiles, env['ProgramFiles(x86)']].filter((r): r is string => !!r);
    return roots.map((r) => path.win32.join(r, 'KOY IDE 2', 'koy-gateway.exe'));
  }
  if (platform === 'darwin') return ['/Applications', path.posix.join(home, 'Applications')].map((d) => path.posix.join(d, 'KOY IDE 2.app', 'Contents', 'MacOS', 'koy-gateway'));
  return ['/usr/bin/koy-gateway', '/usr/local/bin/koy-gateway', '/opt/KOY IDE 2/koy-gateway'];
}

export async function startHeadless(o: HeadlessOptions = {}): Promise<Headless> {
  const token = o.token ?? crypto.randomBytes(24).toString('hex');
  const version = o.version ?? process.env.KOY_SDK_VERSION;
  const env: Record<string, string> = {
    ...(process.env as Record<string, string>),
    KOY_ENV: o.sandbox ? 'sandbox' : 'production', KOY_DATA_DIR: o.dataDir ?? path.join(os.homedir(), '.koy', 'headless'),
    KOY_PORT: String(o.port ?? 0), KOY_HOST: o.host ?? '127.0.0.1', KOY_TOKEN: token, ...(version ? { KOY_VERSION: version } : {}),
  };
  const p: ChildProcess = spawn(gatewayBinary(o.bin, o.sandbox), ['--ready-json'], { env, stdio: ['pipe', 'pipe', 'pipe'] });
  let errors = '';
  p.stderr!.on('data', (d) => { errors = (errors + d).slice(-4000); });
  const ready = await new Promise<{ url: string }>((resolve, reject) => {
    let buf = '';
    p.stdout!.on('data', (d) => { buf += d; const nl = buf.indexOf('\n'); if (nl >= 0) { try { resolve(JSON.parse(buf.slice(0, nl))); } catch (e) { reject(e); } } });
    p.on('error', (e) => reject(new Error(`can't start koy-gateway (${(e as Error).message}) — set KOY_GATEWAY_BIN, or build it: cargo build -p koy-gateway`)));
    p.on('exit', (code) => reject(new Error(`koy-gateway stopped (${code}) before it was ready${errors ? `:\n${errors.trim()}` : ''}`)));
  });
  p.stdout!.resume();
  p.stderr!.pipe(process.stderr);
  // The gateway stops when its stdin closes: with this process, whatever ends it.
  return {
    url: ready.url, token, client: new KoyClient({ url: ready.url, token }),
    close: () => new Promise<void>((resolve) => {
      if (p.exitCode !== null) return resolve();
      p.once('exit', () => resolve()); p.stdin!.end();
      setTimeout(() => p.kill('SIGKILL'), 8000).unref();
    }),
  };
}
