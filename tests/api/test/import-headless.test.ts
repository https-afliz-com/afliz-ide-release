import { it, expect, afterAll } from 'vitest';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import crypto from 'node:crypto';
import { execSync } from 'node:child_process';
import { startServer, type RunningServer } from '../gateway';

const tmp = (p: string) => fs.mkdtempSync(path.join(os.tmpdir(), p));
let srv: RunningServer | null = null;
afterAll(async () => { await srv?.close(); });

it('tasks run with the KOY CLI (its own data) show in the app, each once, renumbered', async () => {
  const home = tmp('koy-home-'); process.env.HOME = home; process.env.USERPROFILE = home; // os.homedir() → this folder (USERPROFILE on Windows)
  const repo = fs.realpathSync(tmp('koy-imp-repo-'));
  execSync('git init -q -b develop && git config user.email t@t && git config user.name t && git commit -q --allow-empty -m one', { cwd: repo });
  const hd = path.join(home, '.koy', 'headless', 'projects', crypto.createHash('sha256').update(repo).digest('hex').slice(0, 24));
  fs.mkdirSync(hd, { recursive: true });
  const task = (id: string, status: string, goal: string, parentId: string | null = null) => ({ id, goal, role: 'aiops', status, parentId, dependsOn: [], notes: goal, evidence: { taskId: id, tests: 'not run', commands: [], filesChanged: [], findings: [], completionState: 'complete', requiredEvidence: [], reviewer: null }, filePath: `.koy/tasks/${id}.md`, worktree: null });
  fs.writeFileSync(path.join(hd, 'state.json'), JSON.stringify({ tasks: [task('t-1', 'done', 'Pipeline release'), task('t-2', 'done', 'release › Run the tests', 't-1'), task('t-3', 'running', 'still going')],
    events: [{ id: 'ev-1', taskId: 't-2', kind: 'pipeline.output', timestamp: new Date().toISOString(), actor: 'aiops', text: '148 tests passed', payloadRef: null }], changesets: [], sessions: [], requests: [], agentProfiles: {}, seq: 1 }));
  srv = await startServer({ dataDir: tmp('koy-imp-data-'), port: 0, token: 't', stubLlm: true, runAgents: false });
  const api = async (m: string, u: string, b?: unknown, pid?: string) => (await fetch(`${srv!.url}/api/v1${u}`, { method: m, headers: { authorization: 'Bearer t', 'content-type': 'application/json', ...(pid ? { 'x-koy-project-id': pid } : {}) }, body: b ? JSON.stringify(b) : undefined })).json() as Promise<any>;
  const pid = (await api('POST', '/projects/open', { path: repo, isNew: true })).project.id;
  const tasks = await api('GET', '/tasks', undefined, pid);
  expect(tasks.map((t: any) => [t.id, t.goal, t.parentId])).toEqual([['t-1', 'Pipeline release', null], ['t-2', 'release › Run the tests', 't-1']]); // the running one stays there
  const ev = await api('GET', '/tasks/t-2/events', undefined, pid);
  expect(ev.map((e: any) => e.text)).toEqual(['148 tests passed', 'Run with the KOY CLI (t-2 there)']);
});
