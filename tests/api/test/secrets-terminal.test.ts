import { describe, it, expect, beforeAll, afterAll } from 'vitest';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawn } from 'node:child_process';
import { startServer, BIN, type RunningServer } from '../gateway';

let srv: RunningServer;
const api = async (m: string, u: string, b: unknown, client?: string) => {
  const r = await fetch(`${srv.url}/api/v1${u}`, { method: m, headers: { authorization: 'Bearer t', 'content-type': 'application/json', ...(client ? { 'x-koy-client': client } : {}) }, body: JSON.stringify(b) });
  return { status: r.status, json: await r.json().catch(() => null) as any };
};
beforeAll(async () => { srv = await startServer({ dataDir: fs.mkdtempSync(path.join(os.tmpdir(), 'koy-secrets-')), port: 0, token: 't', stubLlm: true }); });
afterAll(async () => { await srv.close(); });

describe('secrets only through the terminal', () => {
  it("the app's screens can't send a secret; they get the terminal command instead", async () => {
    const r = await api('POST', '/providers', { type: 'deepseek', apiKey: 'sk-from-the-app-0000', dataTransferAllowed: true }, 'app');
    expect(r.status).toBe(403);
    expect(r.json.error).toMatchObject({ code: 'SECRET_VIA_TERMINAL', details: { command: 'afliz secret set provider:deepseek' } });
    expect((await api('PUT', '/jira/client-secret', { clientSecret: 'from-the-app-123' }, 'app')).json.error.code).toBe('SECRET_VIA_TERMINAL');
    expect((await api('PUT', '/github/oauth-app', { clientSecret: 'from-the-app-123' }, 'app')).json.error.code).toBe('SECRET_VIA_TERMINAL');
    // …and /secrets itself only answers the CLI.
    expect((await api('PUT', '/secrets/github:oauth-secret', { value: 'x' }, 'app')).json.error.code).toBe('SECRET_VIA_TERMINAL');
  });

  it('afliz secret set (the CLI) stores it and runs what the slot needs', async () => {
    expect((await api('POST', '/providers', { type: 'deepseek', dataTransferAllowed: true }, 'app')).status).toBe(201);
    const r = await api('PUT', '/secrets/provider:deepseek', { value: 'sk-typed-in-the-terminal-1234' }, 'cli');
    expect(r.status).toBe(200); expect(r.json.message).toMatch(/key saved in the keychain/);
    expect(srv.ctx.secrets.get('provider:deepseek')).toBe('sk-typed-in-the-terminal-1234');
    expect((await api('PUT', '/secrets/github:oauth-secret', { value: 'gh-secret-from-terminal' }, 'cli')).json.ok).toBe(true);
    expect((await api('PUT', '/secrets/nope:thing', { value: 'x' }, 'cli')).json.error.code).toBe('UNKNOWN_SECRET');
  });

  // Windows' PowerShell terminal has no pseudo-terminal: afliz reads a pipe that stays open. It must prompt, take the
  // first line and finish — not wait for the end of input that never comes. Both the Node CLI and the one built into the
  // app (koy-gateway afliz …, what KOY's terminals run).
  const cli = path.resolve(__dirname, '../../../packages/cli/dist/afliz.cjs');
  const runs: [string, string, string[], boolean][] = [
    ['the Node CLI', process.execPath, [cli], fs.existsSync(cli)],
    ['the afliz built into the app', BIN, ['afliz'], fs.existsSync(BIN)],
  ];
  for (const [name, exe, pre, ok] of runs) {
    it.skipIf(!ok)(`${name}: afliz secret set works without a pseudo-terminal (stdin a pipe left open)`, async () => {
      const p = spawn(exe, [...pre, 'secret', 'set', 'provider:deepseek'], { env: { ...process.env, KOY_URL: srv.url, KOY_TOKEN: 't', KOY_TERMINAL: '1' }, stdio: ['pipe', 'pipe', 'pipe'] });
      let out = ''; p.stdout.on('data', (d) => (out += d)); p.stderr.on('data', (d) => (out += d));
      await expect.poll(() => out, { timeout: 10_000 }).toMatch(/input hidden/);
      p.stdin.write('sk-typed-without-a-pty-5678\r\n'); // stdin is not closed
      const code = await new Promise<number | null>((ok) => p.on('exit', ok));
      expect(code, out).toBe(0); expect(out).toMatch(/key saved/); expect(out).not.toContain('sk-typed-without-a-pty');
      expect(srv.ctx.secrets.get('provider:deepseek')).toBe('sk-typed-without-a-pty-5678');
    }, 20_000);
  }

  it("KOY's terminals have afliz on PATH, connected to this gateway", () => {
    const env = (srv.ctx.terminals as any).env() as Record<string, string>;
    expect(env.KOY_URL).toBe(srv.url); expect(env.KOY_TOKEN).toBe('t');
    const bin = env.PATH.split(path.delimiter)[0]!;
    expect(fs.readFileSync(path.join(bin, process.platform === 'win32' ? 'afliz.cmd' : 'afliz'), 'utf8')).toMatch(/koy-gateway(\.exe)?"? afliz|afliz\.cjs/);
  });
});
