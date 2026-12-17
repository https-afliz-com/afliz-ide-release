import { describe, it, expect, beforeAll, afterAll } from 'vitest';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { execSync } from 'node:child_process';
import { startServer, type RunningServer } from '../gateway';
import { license } from './signing';

/**
 * CyberSecurity's review (security.rs): its brief carries the attack classes the project's stack calls for, it reads the
 * code and runs none of it, its records are checked against the report schema and the source before it may finish,
 * and its confirmed findings — each with its fix — are what the Troubleshooter after it gets. needs_validation and
 * rejected records stay with the review. (The validator, the stack detection and the hand-off lines: Rust unit tests.)
 */
const tmp = (p: string) => fs.mkdtempSync(path.join(os.tmpdir(), p));
const SERVER = [
  "import express from 'express';",
  'const app = express();',
  "app.get('/files', (req, res) => res.sendFile(req.query.name, { root: 'uploads' }));",
  "app.post('/admin/reset', (req, res) => res.json(reset()));",
  'app.listen(3000);',
  '',
].join('\n');
const gitRepo = () => {
  const repo = tmp('koy-sec-repo-');
  const files: Record<string, string> = {
    'package.json': JSON.stringify({ name: 'sec', type: 'module', dependencies: { express: '^4.21.0', openai: '^4.0.0' }, scripts: { test: 'node -e "require(\'fs\').writeFileSync(\'ran-tests\', \'1\')"' } }),
    'src/server.js': SERVER,
  };
  for (const [rel, body] of Object.entries(files)) { fs.mkdirSync(path.dirname(path.join(repo, rel)), { recursive: true }); fs.writeFileSync(path.join(repo, rel), body); }
  execSync('git init -q -b main && git config user.email t@t && git config user.name t && git add -A && git commit -q -m init', { cwd: repo });
  return repo;
};
const until = async (fn: () => boolean | Promise<boolean>, ms = 60_000) => {
  const end = Date.now() + ms;
  while (!(await fn())) { if (Date.now() > end) throw new Error('timed out waiting'); await new Promise((r) => setTimeout(r, 100)); }
};

let srv: RunningServer;
const api = async (pid: string, m: string, u: string, b?: unknown) =>
  (await fetch(`${srv.url}/api/v1${u}`, { method: m, headers: { authorization: 'Bearer t', 'content-type': 'application/json', 'x-koy-project-id': pid }, body: b ? JSON.stringify(b) : undefined })).json() as Promise<any>;
const open = async (repo: string) => {
  const pid = (await api('', 'POST', '/projects/open', { path: repo, isNew: true })).project.id as string;
  await api(pid, 'POST', '/trust/accept', { mode: 'trust-defaults' });
  await api(pid, 'PUT', '/agents/library/cybersecurity/enabled', { enabled: true });
  return pid;
};
const events = async (pid: string, id: string) => (await api(pid, 'GET', `/tasks/${id}/events`)) as { kind: string; text: string }[];
const task = (pid: string, id: string) => api(pid, 'GET', `/tasks/${id}`);

const trace = (line: number) => [
  { kind: 'entrypoint', file: 'src/server.js', line, scope: 'GET /files', description: 'req.query.name comes from any caller.' },
  { kind: 'sink', file: 'src/server.js', line, scope: 'res.sendFile', description: 'The name is the path that is sent.' },
];
const confirmed = (sev: 'critical' | 'high', impact: string = sev) => ({
  verdict: 'confirmed', fingerprint: 'src-server-files-traversal', title: 'Path traversal in GET /files',
  description: 'Any caller reads files outside uploads/.', root_cause: 'sendFile takes the query name unchecked.',
  intended_behavior: 'Only files inside uploads/ are served.', trace: trace(3), evidence: [{ file: 'src/server.js', line: 3, description: 'No check on name.' }],
  conditions: [{ kind: 'authentication_level', description: 'None: the route has no auth.' }],
  execution: { attacker_perspective: 'An unauthenticated remote caller.', payloads: ['../package.json'], instructions: ['GET /files?name=../package.json on a local fixture'], observed_result: 'The file outside uploads/ is returned.' },
  remediation: { strategy: 'Resolve the name inside uploads/ and refuse anything outside it. Regression test: GET /files?name=../package.json answers 404.' },
  severity: { likelihood: { score: 'high', reason: 'One request.' }, impact: { score: impact, reason: 'Arbitrary file read.' }, overall_severity: sev },
  confidence: { score: 'high', reason: 'The source path is direct.' },
});
const needsValidation = {
  verdict: 'needs_validation', fingerprint: 'src-server-admin-reset', title: 'Admin reset without authentication',
  description: 'POST /admin/reset has no check in the app.', claimed_root_cause: 'The route has no middleware.',
  trace: [{ kind: 'entrypoint', file: 'src/server.js', line: 4, scope: 'POST /admin/reset', description: 'No auth in the app.' }],
  evidence: [{ file: 'src/server.js', line: 4, description: 'The route.' }],
  blockers: ['Whether the reverse proxy blocks /admin is not in the repository.'],
  validation_plan: { deployment: 'The owner checks the proxy rules for /admin.' },
};
const rejected = {
  verdict: 'rejected', fingerprint: 'src-server-listen-all', title: 'Listens on every interface',
  description: 'The server binds 0.0.0.0.', claimed_root_cause: 'listen(3000) has no host.',
  trace: [{ kind: 'sink', file: 'src/server.js', line: 5, scope: 'listen', description: 'No host given.' }],
  evidence: [{ file: 'src/server.js', line: 5, description: 'listen(3000).' }], reason: 'A missing best practice with no crossed boundary.',
};

/** A scripted CyberSecurity: these actions in turn; everything else runs on the stub model. */
function reviewer(actions: (step: number) => any | Promise<any>) {
  const run = srv.ctx.models.run.bind(srv.ctx.models);
  const seen: { brief: string; system: string; last: string }[] = [];
  srv.ctx.models.run = async (id, input, meta) => {
    const brief = String(input.messages[0]?.content ?? '');
    if (!/^ROLE: cybersecurity$/m.test(brief)) return run(id, input, meta);
    seen.push({ brief, system: String(input.system ?? ''), last: String(input.messages.at(-1)?.content ?? '') });
    const step = input.messages.filter((m) => m.role === 'assistant').length;
    return { text: JSON.stringify({ thought: 'next', ...(await actions(step)) }), inputTokens: 1, outputTokens: 1 };
  };
  return { seen, restore: () => { srv.ctx.models.run = run; } };
}

beforeAll(async () => {
  srv = await startServer({ dataDir: tmp('koy-sec-data-'), port: 0, token: 't', stubLlm: true });
  srv.ctx.secrets.set('account:license', license()); // KOY Pro: CyberSecurity is a sub-agent
});
afterAll(async () => { await srv?.close(); });

describe('CyberSecurity', () => {
  it('reviews with the attack classes its stack calls for, runs none of the code, and finishes only with records that hold', async () => {
    const repo = gitRepo();
    const pid = await open(repo);
    const r = reviewer((step) => [
      { tool: 'run_command', args: { command: 'npm test' } },
      { tool: 'read_file', args: { path: 'koy:security/WEB-PROTOCOL-AND-AUTH.md' } },
      { tool: 'read_file', args: { path: 'src/server.js' } },
      // Severity above the impact, and a line that isn't there: sent back.
      { tool: 'finish', args: { summary: 'Reviewed the server', records: [{ ...confirmed('high', 'medium'), evidence: [{ file: 'src/server.js', line: 99, description: 'x' }] }] } },
      { tool: 'finish', args: { summary: 'Reviewed the server', records: [{ ...confirmed('high'), evidence: [{ file: 'src/server.js', line: 99, description: 'x' }] }] } },
      { tool: 'finish', args: { summary: 'Reviewed the server', records: [rejected, confirmed('high'), needsValidation] } },
    ][Math.min(step, 5)]);
    try {
      const t = await api(pid, 'POST', '/tasks', { goal: 'Review src/server.js for security problems', role: 'cybersecurity', approvalPolicy: 'final-only' });
      expect(t.access).toMatchObject({ filesystem: 'read', projectCommands: true });
      await until(async () => ['done', 'failed'].includes((await task(pid, t.id)).status));
      const done = await task(pid, t.id);
      expect(done.status, done.nextAction).toBe('done');
      // The brief: the method, the stack's companions (condensed), the record shapes; only source commands.
      const { brief, system } = r.seen[0]!;
      expect(brief).toContain('Require a boundary and a result.');
      expect(brief).toContain('Stack: AI-AND-LLM (package.json: openai); WEB-PROTOCOL-AND-AUTH (package.json: express); SUPPLY-CHAIN-AND-RELEASE (package.json).');
      expect(brief).toContain('AI, LLM AND AGENTS (read_file koy:security/AI-AND-LLM.md for all of it):');
      expect(brief).not.toContain('MEMORY SAFETY');
      expect(brief).toContain('FINISH WITH RECORDS');
      expect(brief).toMatch(/^SHELL COMMANDS ALLOWED: git status, git diff, git log, git show, ls, cat <file>, head <file>, npm audit$/m);
      expect(system).toContain('"records": [<security records');
      // It ran none of the project's code: the tests were refused, and never ran.
      expect(r.seen[1]!.last).toMatch(/never runs the project's own code/);
      expect(fs.existsSync(path.join(repo, 'ran-tests'))).toBe(false);
      expect((await events(pid, t.id)).find((e) => e.kind === 'tool.denied')?.text).toMatch(/^Denied `npm test`/);
      // The full companion, on request.
      expect(r.seen[2]!.last).toContain('# HTTP-Protocol and Authentication Hunting');
      // Twice told what's wrong: the schema first, then the source.
      expect(r.seen[4]!.last).toContain('cannot exceed demonstrated impact');
      expect(r.seen[5]!.last).toContain('src/server.js has 5 lines, not 99');
      expect((await events(pid, t.id)).filter((e) => e.kind === 'runner.recordsRefused')).toHaveLength(2);
      // The records, sorted; the confirmed one with its fix is the finding; the tally ends the summary.
      expect(done.evidence.securityRecords.map((x: any) => x.fingerprint)).toEqual(['src-server-admin-reset', 'src-server-files-traversal', 'src-server-listen-all']);
      expect(done.result.findings).toEqual(['HIGH · src/server.js:3 · Path traversal in GET /files — FIX: Resolve the name inside uploads/ and refuse anything outside it. Regression test: GET /files?name=../package.json answers 404.']);
      expect(done.result.summary).toBe('Reviewed the server\nSecurity review: 1 high confirmed · 1 needs validation · 1 rejected.');
      expect((await api(pid, 'GET', `/tasks/${t.id}/evidence`)).securityRecords).toHaveLength(3);
    } finally { r.restore(); }
  });

  it("hands its confirmed findings — a critical one too — to the Troubleshooter after it, and nothing it couldn't confirm", async () => {
    const pid = await open(gitRepo());
    let planned = false; // it finishes once the step after it exists
    const r = reviewer(async (step) => {
      if (step === 0) return { tool: 'read_file', args: { path: 'src/server.js' } };
      await until(() => planned);
      return { tool: 'finish', args: { summary: 'Reviewed', records: [confirmed('critical'), needsValidation] } };
    });
    try {
      const sec = await api(pid, 'POST', '/tasks', { goal: 'Review src/server.js for security problems', role: 'cybersecurity', approvalPolicy: 'final-only' });
      const fix = await api(pid, 'POST', '/tasks', { goal: 'Fix what CyberSecurity confirmed', role: 'troubleshoot', approvalPolicy: 'final-only', dependsOn: [sec.id] });
      planned = true;
      await until(async () => (await task(pid, sec.id)).status === 'done');
      expect((await task(pid, sec.id)).nextAction).toBe(`Done — what it confirmed is handed to the Troubleshooter (${fix.id})`);
      expect((await events(pid, sec.id)).find((e) => e.kind === 'task.handedOver')?.text).toBe(`1 confirmed finding with its fix goes to the Troubleshooter (${fix.id})`);
      await until(async () => /RESULTS OF EARLIER STEPS/.test((await task(pid, fix.id)).context ?? ''));
      const context = (await task(pid, fix.id)).context as string;
      expect(context).toContain(`${sec.id} (cybersecurity): Reviewed\nSecurity review: 1 critical confirmed · 1 needs validation.\n- CRITICAL · src/server.js:3 · Path traversal in GET /files — FIX: Resolve the name inside uploads/`);
      expect(context).not.toContain('Admin reset'); // needs validation: not the Troubleshooter's to fix
      await api(pid, 'POST', `/tasks/${fix.id}/cancel`);
    } finally { r.restore(); }
  });

  it('on its own, a critical finding stops the review as a blocking one — and a retry would only find it again', async () => {
    const pid = await open(gitRepo());
    const r = reviewer((step) => step === 0 ? { tool: 'read_file', args: { path: 'src/server.js' } } : { tool: 'finish', args: { summary: 'Reviewed', records: [confirmed('critical')] } });
    try {
      const t = await api(pid, 'POST', '/tasks', { goal: 'Review the file server for security problems', role: 'cybersecurity', approvalPolicy: 'final-only' });
      await until(async () => (await task(pid, t.id)).status === 'failed');
      expect((await task(pid, t.id)).nextAction).toBe('Required evidence missing: unresolved blocking findings');
      await until(async () => (await events(pid, t.id)).some((e) => e.kind === 'task.retrySkipped'));
      expect((await events(pid, t.id)).find((e) => e.kind === 'task.retrySkipped')?.text).toBe('Not retried: its blocking findings stand until they are fixed');
    } finally { r.restore(); }
  });

  it('the stub model reviews with a needs-validation record, and Manage Agents shows the security-review skill KOY ships', async () => {
    const pid = await open(gitRepo());
    const t = await api(pid, 'POST', '/tasks', { goal: 'Review the project for security problems', role: 'cybersecurity', approvalPolicy: 'final-only' });
    await until(async () => (await task(pid, t.id)).status === 'done');
    const done = await task(pid, t.id);
    expect(done.evidence.securityRecords).toEqual([expect.objectContaining({ verdict: 'needs_validation', blockers: ["The sandbox stub model doesn't trace the source; a real model does."] })]);
    expect(done.result.findings).toEqual([]);
    const lib = await api(pid, 'GET', '/agents/library');
    const skill = lib.skills.find((s: any) => s.key === 'security-review');
    expect(skill.body).toMatch(/^# Skill: security-review/);
    expect(skill.body).toContain('Require a boundary and a result.');
    expect(skill.body).not.toMatch(/cloudflare/i); // credited in the licence notices, not in the app
    expect(lib.agents.find((a: any) => a.key === 'cybersecurity').tools).toEqual(['fs:read', "shell:source-only (git, ls, cat, npm audit — never the project's own code)"]);
  });
});
