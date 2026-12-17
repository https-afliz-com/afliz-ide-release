import { describe, it, expect, beforeAll, afterAll } from 'vitest';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { execSync } from 'node:child_process';
import { COMMUNITY, startServer, type RunningServer } from '../gateway';
import { license } from './signing';

/**
 * The security audit (security/audit.rs, audit_run.rs) end to end on the stub model: the cost first, nothing without
 * confirmation, then the phases as CyberSecurity tasks under one Orchestrator task — recon, a hunter wave, the critic —
 * and the run's files, validated, in KOY's data folder (outside the repository). Phase order, budgets, quick vs standard
 * and the reports with mocked agents: Rust unit tests in audit.rs.
 */
const tmp = (p: string) => fs.mkdtempSync(path.join(os.tmpdir(), p));
const gitRepo = () => {
  const repo = tmp('koy-audit-repo-');
  fs.writeFileSync(path.join(repo, 'package.json'), JSON.stringify({ name: 'shop', type: 'module', dependencies: { express: '^4.21.0' } }));
  fs.mkdirSync(path.join(repo, 'src'));
  fs.writeFileSync(path.join(repo, 'src/server.js'), "import express from 'express';\nconst app = express();\napp.listen(3000);\n");
  execSync('git init -q -b main && git config user.email t@t && git config user.name t && git add -A && git commit -q -m init', { cwd: repo });
  return repo;
};
const until = async (fn: () => boolean | Promise<boolean>, ms = 60_000) => {
  const end = Date.now() + ms;
  while (!(await fn())) { if (Date.now() > end) throw new Error('timed out waiting'); await new Promise((r) => setTimeout(r, 100)); }
};

let srv: RunningServer; let data: string;
const call = async (pid: string, m: string, u: string, b?: unknown) => {
  const r = await fetch(`${srv.url}/api/v1${u}`, { method: m, headers: { authorization: 'Bearer t', 'content-type': 'application/json', 'x-koy-project-id': pid }, body: b ? JSON.stringify(b) : undefined });
  const text = await r.text();
  return { status: r.status, json: text ? JSON.parse(text) : null };
};
const open = async (repo: string) => {
  const pid = (await call('', 'POST', '/projects/open', { path: repo, isNew: true })).json.project.id as string;
  await call(pid, 'POST', '/trust/accept', { mode: 'trust-defaults' });
  return pid;
};

beforeAll(async () => {
  data = tmp('koy-audit-data-');
  srv = await startServer({ dataDir: data, port: 0, token: 't', stubLlm: true });
  srv.ctx.secrets.set('account:license', license()); // KOY Pro: CyberSecurity is a sub-agent
});
afterAll(async () => { await srv?.close(); });

describe('Security audit', () => {
  it('shows the cost, starts only when confirmed, runs its phases as CyberSecurity tasks and writes validated files outside the repository', async () => {
    const repo = gitRepo();
    const pid = await open(repo);
    // The cost: agent invocations and tokens, against KOY Pro's daily Afliz AI Router allowance.
    const est = (await call(pid, 'GET', '/security/audits/estimate?profile=quick')).json;
    expect(est).toMatchObject({ profile: 'quick', recon: 4, critics: 1, waves: 1, ...(COMMUNITY ? { plan: 'community', dailyLimit: null } : { plan: 'pro', dailyLimit: 200000 }) });
    expect(est.companions).toEqual(['WEB-PROTOCOL-AND-AUTH', 'SUPPLY-CHAIN-AND-RELEASE']);
    expect(est.agents).toBe(est.recon + est.hunters + est.critics + est.verifiers);
    expect(est.text).toMatch(/^Quick security audit of the whole repository \(1 source file, 2 attack-class companions for its stack\): up to \d+ agent invocations/);
    if (!COMMUNITY) expect(est.text).toContain("of KOY Pro's Afliz AI Router allowance (200,000 tokens a day per person)");
    expect((await call(pid, 'GET', '/security/audits/estimate?profile=deep')).status).toBe(400);
    // Nothing runs without confirmation.
    const ask = await call(pid, 'POST', '/security/audits', { profile: 'quick' });
    expect(ask.status).toBe(409);
    expect(ask.json.error).toMatchObject({ code: 'CONFIRMATION_REQUIRED', details: { agents: est.agents, tokens: est.tokens } });
    expect((await call(pid, 'GET', '/security/audits')).json).toEqual([]);
    // In the repository only where Git ignores it.
    expect((await call(pid, 'POST', '/security/audits', { profile: 'quick', inRepo: true, confirm: true })).json.error.code).toBe('NOT_IGNORED');
    expect((await call(pid, 'POST', '/security/audits', { profile: 'quick', paths: ['nope/'], confirm: true })).json.error.code).toBe('BAD_SCOPE');

    const started = await call(pid, 'POST', '/security/audits', { profile: 'quick', confirm: true });
    expect(started.status, JSON.stringify(started.json)).toBe(201);
    const id = started.json.id as string;
    expect(id).toBe('SA-1');
    expect(started.json.budget).toEqual({ agents: est.agents, tokens: est.tokens });
    await until(async () => (await call(pid, 'GET', `/security/audits/${id}`)).json.status !== 'in_progress');
    const a = (await call(pid, 'GET', `/security/audits/${id}`)).json;
    expect(a.status, a.incompleteReason).toBe('complete');
    // recon ×4 (in parallel), one hunter for the one unit, one critic; no candidate, so no verifier.
    expect(a.agents.map((x: any) => x.role)).toEqual(['recon', 'recon', 'recon', 'recon', 'hunter', 'critic']);
    expect(a.spent.agents).toBeLessThanOrEqual(a.budget.agents);
    expect(a.tally).toBe('Security audit: nothing confirmed.');
    // Every agent was a read-only CyberSecurity task with its own token limit, under the Orchestrator's task.
    const tasks = (await call(pid, 'GET', '/tasks')).json as any[];
    const lead = tasks.find((t) => t.role === 'orchestrator' && t.goal.startsWith(`Security audit ${id}`));
    expect(lead.status).toBe('done');
    const mine = tasks.filter((t) => t.loopRunId === id);
    expect(mine).toHaveLength(6);
    for (const t of mine) {
      expect(t).toMatchObject({ role: 'cybersecurity', status: 'done', parentId: lead.id, access: { filesystem: 'read' } });
      expect([20000, 45000]).toContain(t.budget.tokenLimit);
    }
    expect(mine.find((t) => /Hunter hunter-w1-01/.test(t.goal)).budget.tokenLimit).toBe(45000);
    // The run's files: in the data folder, not the repository.
    expect(a.outputDir.startsWith(data)).toBe(true);
    for (const f of ['run-metadata.json', 'architecture.md', 'coverage-ledger.json', 'findings.json', 'REPORT.md', 'FINDINGS-DETAIL.md', 'NEEDS-VALIDATION.md']) expect(fs.existsSync(path.join(a.outputDir, f)), f).toBe(true);
    expect(fs.existsSync(path.join(repo, 'docs/security'))).toBe(false);
    const meta = JSON.parse(fs.readFileSync(path.join(a.outputDir, 'run-metadata.json'), 'utf8'));
    expect(meta).toMatchObject({ run_id: id, profile: 'quick', run_status: 'complete', execution_policy: expect.stringMatching(/^source-only/), prior_runs: [] });
    const ledger = JSON.parse(fs.readFileSync(path.join(a.outputDir, 'coverage-ledger.json'), 'utf8'));
    expect(ledger).toHaveLength(1);
    expect(ledger[0]).toMatchObject({ status: 'covered', agent_id: 'hunter-w1-01', canonical_refs: { subsystem: 'profile/quick/all-in-scope-subsystems' } });
    expect(JSON.parse(fs.readFileSync(path.join(a.outputDir, 'findings.json'), 'utf8'))).toEqual([]);
    expect(a.report).toContain(`# Security audit ${id} — ${path.basename(repo)}`); // no GitHub remote: the folder's name
    expect(a.report).toContain('> This is a partial pass (a quick run).');
    expect(a.report).toContain('KOY has no OS-enforced sandbox, so no target code ran');

    // A re-run reads the earlier run.
    const again = await call(pid, 'POST', '/security/audits', { profile: 'quick', confirm: true });
    await until(async () => (await call(pid, 'GET', `/security/audits/${again.json.id}`)).json.status !== 'in_progress');
    const b = (await call(pid, 'GET', `/security/audits/${again.json.id}`)).json;
    expect(JSON.parse(fs.readFileSync(path.join(b.outputDir, 'run-metadata.json'), 'utf8')).prior_runs).toEqual([id]);
    expect(JSON.parse(fs.readFileSync(path.join(b.outputDir, 'coverage-ledger.json'), 'utf8'))[0].prior_status).toBe('prior_covered_same_source');
    expect((await call(pid, 'GET', '/security/audits')).json.map((x: any) => x.id)).toEqual(['SA-2', 'SA-1']);
  }, 150_000); // two full audits on the stub model (until() waits up to 60 s each): slower than 30 s under a full parallel run

  it('/audit in chat shows the estimate and a confirmation; it never starts by itself', async () => {
    const pid = await open(gitRepo());
    const s = (await call(pid, 'POST', '/chat/sessions', {})).json;
    const r = (await call(pid, 'POST', `/chat/sessions/${s.id}/messages`, { text: '/audit standard src' })).json;
    expect(r.session.messages.at(-1).text).toMatch(/^\*\*Security audit \(standard\)\*\* — Standard security audit of src /);
    expect(r.session.messages.at(-1).text).toContain('Nothing runs until you confirm.');
    const confirm = r.effects.find((e: any) => e.type === 'confirm');
    expect(confirm).toMatchObject({ method: 'POST', url: '/security/audits', body: { profile: 'standard', paths: ['src'], inRepo: false, sessionId: s.id, confirm: true } });
    expect(r.effects).toContainEqual(expect.objectContaining({ type: 'suggest-command', command: '/audit quick src' }));
    expect((await call(pid, 'GET', '/security/audits')).json).toEqual([]);
    expect((await call(pid, 'POST', `/chat/sessions/${s.id}/messages`, { text: '/audit list' })).json.session.messages.at(-1).text).toContain('No security audit yet');
  });
});
