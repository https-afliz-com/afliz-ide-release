import { describe, it, expect, afterAll } from 'vitest';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { execSync } from 'node:child_process';
import { startServer, type RunningServer } from '../gateway';

let srv: RunningServer;
afterAll(async () => { await srv?.close(); });

describe("Quality's read_logs", () => {
  it('pulls the errors and warnings from the project logs (secrets hidden), skips dependencies, and can filter', async () => {
    const repo = fs.mkdtempSync(path.join(os.tmpdir(), 'koy-logs-'));
    execSync('git init -q -b main && git config user.email t@t && git config user.name t && git commit -q --allow-empty -m init', { cwd: repo });
    fs.mkdirSync(path.join(repo, 'logs')); fs.mkdirSync(path.join(repo, 'node_modules', 'x'), { recursive: true });
    fs.writeFileSync(path.join(repo, 'logs', 'app.log'), [
      'INFO server started on :3000', 'ERROR TypeError: Cannot read properties of undefined (reading "id")', '    at handler (src/api.js:42:17)',
      'WARN deprecated option "legacy" used', 'INFO ok', 'ERROR db connect failed password=hunter2-secret-value',
    ].join('\n'));
    fs.writeFileSync(path.join(repo, 'node_modules', 'x', 'noise.log'), 'ERROR from a dependency');
    srv = await startServer({ dataDir: fs.mkdtempSync(path.join(os.tmpdir(), 'koy-logs-data-')), port: 0, token: 't', stubLlm: true });
    const pid = ((await (await fetch(`${srv.url}/api/v1/projects/open`, { method: 'POST', headers: { authorization: 'Bearer t', 'content-type': 'application/json' }, body: JSON.stringify({ path: repo }) })).json()) as { project: { id: string } }).project.id;
    const all = await srv.ctx.logs(pid);
    expect(all).toContain('LOG logs/app.log');
    expect(all).toContain('TypeError: Cannot read properties of undefined');
    expect(all).toContain('at handler (src/api.js:42:17)'); // the line after: where it happened
    expect(all).toContain('deprecated option');
    expect(all).not.toContain('server started'); expect(all).not.toContain('from a dependency');
    expect(all).not.toContain('hunter2-secret-value');
    expect(await srv.ctx.logs(pid, 'deprecated')).not.toContain('TypeError');
  });
});
