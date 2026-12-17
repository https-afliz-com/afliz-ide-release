/**
 * Helpers for the tests that drive an INSTALLED KOY IDE 2 that is already running (modes.spec.ts, team.spec.ts): its
 * gateway API as the CLI calls it, fresh fixture projects, and approving what the agents staged.
 */
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
// @ts-expect-error — plain ESM helper shared with scripts/sandbox.mjs
import { createWorkspace } from '../scripts/fixture.mjs';

export { createWorkspace };
export type Gateway = { url: string; token: string };
export type Res = { status: number; json: any };
export type Project = { dir: string; pid: string };

/** Where the test projects go (a folder of their own in your home folder). */
export const WORK = path.join(os.homedir(), 'KOY IDE 2 tests');
export const OUT = path.resolve(__dirname, '..', '.smoke', 'modes');

export function gatewayOf(file: string): Gateway & { pid: number } {
  const g = JSON.parse(fs.readFileSync(file, 'utf8'));
  return { url: g.url, token: g.token, pid: g.pid };
}

export async function call(g: Gateway, method: string, url: string, body?: unknown, project?: string): Promise<Res> {
  const r = await fetch(`${g.url}/api/v1${url}`, { method, headers: { authorization: `Bearer ${g.token}`, 'content-type': 'application/json', 'x-koy-client': 'cli', ...(project ? { 'x-koy-project-id': project } : {}) }, body: body === undefined ? undefined : JSON.stringify(body) });
  const text = await r.text(); let json: any = null; try { json = text ? JSON.parse(text) : null; } catch { json = text; }
  return { status: r.status, json };
}

/** A fresh copy of the fixture project, opened (as another folder of this window when `workspace`) and trusted. */
export async function openProject(g: Gateway, name: string, workspace = false): Promise<Project> {
  const dir = createWorkspace(path.join(WORK, name));
  const o = await call(g, 'POST', '/projects/open', { path: dir, isNew: true, ...(workspace ? { workspace: true } : {}) });
  if (o.status !== 200) throw new Error(`open ${name}: ${JSON.stringify(o.json)}`);
  const pid = o.json.project.id as string;
  if (o.json.trustRequired) await call(g, 'POST', '/trust/accept', { mode: 'trust-defaults' }, pid);
  return { dir, pid };
}

/** Approve and commit what a task staged, as Source Control → Approve & commit does; then wait for KOY's commit. */
export async function approveStaged(g: Gateway, p: Project, taskId: string): Promise<{ approved: string[]; errors: string[] }> {
  const approved: string[] = []; const errors: string[] = [];
  for (const cs of ((await call(g, 'GET', `/changesets?taskId=${taskId}`, undefined, p.pid)).json as any[]).filter((c) => ['pending', 'partially-reviewed', 'policy-blocked'].includes(c.status))) {
    for (const f of cs.files) await call(g, 'POST', `/changesets/${cs.id}/review-file`, { path: f.path }, p.pid);
    const a = await call(g, 'POST', `/changesets/${cs.id}/approve`, { stepUp: true }, p.pid);
    if (a.status === 200) approved.push(...cs.files.map((f: any) => f.path)); else errors.push(`${cs.id}: ${a.json?.error?.message ?? a.status}`);
  }
  return { approved, errors };
}

/** Plain `node` for checking a project: not Playwright's module loader, no colours. */
export function nodeEnv() { const { NODE_OPTIONS: _o, FORCE_COLOR: _c, ...env } = process.env; return env; }
export function run(cmd: string, args: string[], cwd: string): { ok: boolean; out: string } {
  try { return { ok: true, out: execFileSync(cmd, args, { cwd, encoding: 'utf8', stdio: 'pipe', timeout: 120_000, env: nodeEnv() }) }; } catch (e: any) { return { ok: false, out: `${e.stdout ?? ''}${e.stderr ?? ''}` }; }
}
