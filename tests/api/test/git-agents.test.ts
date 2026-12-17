import { describe, it, expect, beforeAll, afterAll } from 'vitest';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { execSync } from 'node:child_process';
import { startServer, type RunningServer } from '../gateway';

// Only this repository's config counts (macOS ships a system-wide osxkeychain helper).
process.env.GIT_CONFIG_NOSYSTEM = '1';
const tmp = (p: string) => fs.mkdtempSync(path.join(os.tmpdir(), p));
let srv: RunningServer; let pid = ''; let repo = ''; let remote = '';
const api = async (m: string, u: string, b?: unknown, project = true) => {
  const r = await fetch(`${srv.url}/api/v1${u}`, { method: m, headers: { authorization: 'Bearer t', 'content-type': 'application/json', ...(project && pid ? { 'x-koy-project-id': pid } : {}) }, body: b ? JSON.stringify(b) : undefined });
  return { status: r.status, json: await r.json() as any };
};
const say = async (text: string) => {
  const s = (await api('POST', '/chat/sessions', {})).json.id;
  return (await api('POST', `/chat/sessions/${s}/messages`, { text })).json;
};
const sh = (cmd: string, cwd = repo) => execSync(cmd, { cwd, encoding: 'utf8', env: { ...process.env, GIT_CONFIG_GLOBAL: '/dev/null' } });

beforeAll(async () => {
  remote = tmp('koy-git-remote-'); sh('git init -q --bare -b main', remote);
  repo = tmp('koy-git-repo-');
  fs.writeFileSync(path.join(repo, 'a.txt'), 'one\n');
  sh(`git init -q -b main && git config user.email t@t && git config user.name t && git add -A && git commit -q -m first && git remote add origin ${remote}`);
  srv = await startServer({ dataDir: tmp('koy-git-data-'), port: 0, token: 't', stubLlm: true, runAgents: false });
});
afterAll(async () => { await srv.close(); });

describe('Manage Agents with no folder open', () => {
  it('shows the default roster; its profiles and roster are what projects start from', async () => {
    const roster = (await api('GET', '/agents/defaults', undefined, false)).json;
    expect(roster.map((a: any) => a.key)).toEqual(['orchestrator', 'explore', 'implement', 'troubleshoot', 'quality', 'aiops']);
    expect((await api('GET', '/agents/defaults/library', undefined, false)).json.agents.length).toBeGreaterThan(0);
    expect((await api('PUT', '/agents/defaults/implement/profile', { profile: 'performance' }, false)).json.profile).toBe('performance');
    await api('PUT', '/agents/defaults/library/aiops/enabled', { enabled: false }, false);
    // A project opened afterwards starts from these defaults.
    pid = (await api('POST', '/projects/open', { path: repo, isNew: true })).json.project.id;
    await api('POST', '/trust/accept', { mode: 'trust-defaults' });
    const proj = (await api('GET', '/agents')).json;
    expect(proj.find((a: any) => a.key === 'implement').profile).toBe('performance');
    expect(proj.map((a: any) => a.key)).not.toContain('aiops');
    await api('PUT', '/agents/library/aiops/enabled', { enabled: true });
    await api('PUT', '/agents/defaults/library/aiops/enabled', { enabled: true }, false);
  });
});

describe('/git: the Git command line from chat', () => {
  it('read-only commands run at once; changing ones ask first; credentials never', async () => {
    expect((await say('/git log')).session.messages.at(-1).text).toMatch(/- \w+ first/);
    expect((await say('/git log --oneline -1')).session.messages.at(-1).text).toMatch(/✓ `git log --oneline -1`[\s\S]*first/);
    fs.writeFileSync(path.join(repo, 'a.txt'), 'one\ntwo\n');
    expect((await say('/git diff a.txt')).session.messages.at(-1).text).toContain('+two');
    const merge = await say('/git merge feature');
    expect(merge.session.messages.at(-1).text).toMatch(/changes the repository — confirm/);
    expect(merge.effects[0]).toMatchObject({ type: 'confirm', body: { command: 'git merge feature' } });
    expect((await say('/git reset --hard HEAD')).effects[0].message).toMatch(/discard uncommitted work/);
    expect((await say('/git branch -D main')).effects[0]?.type).toBe('confirm'); // a write, even though `branch` lists
    expect((await say('/git config --get credential.helper')).session.messages.at(-1).text).toMatch(/isn't run from chat/);
    expect((await say('/git push --force')).session.messages.at(-1).text).toMatch(/never force-pushes/);
  });

  it('commit and push without GitHub sign-in: this computer\'s Git does it', async () => {
    expect((await say('/git commit "second line"')).session.messages.at(-1).text).toMatch(/Committed \w{7}/);
    expect((await say('/git push')).session.messages.at(-1).text).toMatch(/Pushed \*\*main\*\* to origin/);
    expect(sh('git log --format=%s -1', remote)).toContain('second line');
    expect((await say('/git status')).session.messages.at(-1).text).toMatch(/On \*\*main\*\* → origin\/main/);
  });

  it('a GitHub remote works with a credential helper or an SSH key, no sign-in needed', async () => {
    sh('git remote set-url origin https://github.com/acme/demo.git');
    srv.ctx.projects.all()[0]!.git['creds'] = null;
    expect((await api('GET', '/git/status')).json).toMatchObject({ githubRepo: 'acme/demo', githubConnected: false, remoteAuth: null });
    expect((await api('POST', '/git/sync')).json.error.message).toMatch(/set up Git on this computer/);
    sh('git config credential.helper store');
    // (credentials are re-checked at most once a minute; a new runtime sees them at once)
    srv.ctx.projects.all()[0]!.git['creds'] = null;
    expect((await api('GET', '/git/status')).json.remoteAuth).toBe('git');
    sh('git config --unset credential.helper && git remote set-url origin git@github.com:acme/demo.git');
    srv.ctx.projects.all()[0]!.git['creds'] = null;
    expect((await api('GET', '/git/status')).json.remoteAuth).toBe('git');
  });

  it('/git pr pushes the branch and opens the pull request (GitHub compare page without a sign-in)', async () => {
    // github.com/acme/demo is this local bare repository, so the push really happens.
    sh(`git remote set-url origin https://github.com/acme/demo.git && git config url.${remote}.insteadOf https://github.com/acme/demo.git`);
    sh('git config credential.helper store');
    srv.ctx.projects.all()[0]!.git['creds'] = null;
    expect((await say('/git pr')).session.messages.at(-1).text).toMatch(/You are on main — create a branch/);
    await say('/git create fix/vulns');
    fs.writeFileSync(path.join(repo, 'b.txt'), 'b\n');
    await say('/git commit "Upgrade vulnerable dependencies"');
    const r = (await api('POST', '/git/pull-request', { base: 'main' })).json;
    expect(r).toMatchObject({ opened: 'browser', base: 'main', head: 'fix/vulns' });
    const u = new URL(r.url);
    expect(u.pathname).toBe('/acme/demo/compare/main...fix%2Fvulns');
    expect(u.searchParams.get('title')).toBe('Upgrade vulnerable dependencies');
    expect(sh('git log --format=%s -1 fix/vulns', remote)).toContain('Upgrade vulnerable dependencies');
  });
});
