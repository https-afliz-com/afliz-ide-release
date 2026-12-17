/**
 * The whole agent team on one feature, with a real model, on an INSTALLED KOY IDE 2 that is already running. Each agent
 * does its own job and hands its results to the next:
 *
 *   Orchestrator   plans the work from your request (chat)
 *   Business Analyst (Explore)   user stories with acceptance criteria → docs/PRD.md
 *   Explore        the technical requirements and the task breakdown → docs/TRD.md, docs/PRD.md
 *   Backend (Implement)   the code and its unit tests → src/, test/
 *   Quality        system tests for the user stories → test/system/, test/integration/
 *   Troubleshooter the reported bug, and anything Quality found → the smallest fix, proven by a check
 *   CyberSecurity (AIOps)   a security review of the change → findings only
 *   AIOps          the pull request → title, summary, testing, risks, rollback; changes nothing
 *
 * Every step's change waits for review (as in Source Control); the next step builds on it. At the end everything is
 * approved in plan order and checked from outside KOY. Opt-in, needs KOY Pro (or the free first month) and a model key:
 *
 *   KOY_TEAM_APP="$HOME/Library/Application Support/KOY IDE 2/koy/gateway.json" \
 *     npx playwright test -c e2e/playwright.config.ts team.spec.ts
 *
 * KOY_TEAM_MODEL picks the model (default deepseek-chat). Results: .smoke/modes/team.json.
 */
import { test, expect } from '@playwright/test';
import fs from 'node:fs';
import path from 'node:path';
import { approveStaged, call, gatewayOf, openProject, OUT, run, type Gateway, type Project } from './attached';

const FILE = process.env.KOY_TEAM_APP;
const MODEL = process.env.KOY_TEAM_MODEL ?? 'deepseek-chat';
test.skip(!FILE, 'set KOY_TEAM_APP to a running KOY IDE 2 gateway.json');

const REQUEST = [
  'Add statistics to this project:',
  '1. src/stats.js exports mean(xs) and median(xs); both throw a RangeError for an empty list.',
  '2. src/cli.js: `node src/cli.js stats 1 2 3` prints `mean=2 median=2`; with no numbers it prints an error and exits with code 1.',
  "Also, a user reported: greet('') returns \"Hello, !\" — it should return \"Hello, there!\".",
].join('\n');

/** The plan, in order. `writes`: the files the agent may change (its responsibility); null = product code. */
const STEPS: { role: string; goal: string; writes: RegExp | null; readOnly?: boolean; mustWrite?: RegExp[]; mustNotWrite?: RegExp[]; summary?: RegExp[] }[] = [
  { role: 'ba', goal: 'Specify the statistics feature as user stories (US-…) with acceptance criteria in docs/PRD.md', writes: /^docs\/(PRD\.md|mockups\/.+)$/, mustWrite: [/^docs\/PRD\.md$/] },
  { role: 'explore', goal: 'Update the technical requirements (docs/TRD.md) for the statistics feature and add a task breakdown to docs/PRD.md', writes: /^docs\/(PRD|TRD|REQUIREMENTS)\.md$/, mustWrite: [/^docs\/TRD\.md$/] },
  { role: 'backend', goal: 'Implement src/stats.js (mean, median) and the src/cli.js stats command as the PRD says, with unit tests in test/', writes: null, mustWrite: [/^src\/stats\.js$/, /^src\/cli\.js$/, /^test\/(?!system\/|integration\/).+\.test\.js$/], mustNotWrite: [/^src\/greet\.js$/] },
  { role: 'quality', goal: 'Write system tests in test/system/ for the statistics user stories (run the CLI end to end) and run all the tests', writes: /^(tests?\/(system|integration)\/|e2e\/|test\/stub-data\/|\.gitignore$)/, mustWrite: [/^tests?\/(system|integration)\/.+/] },
  { role: 'troubleshoot', goal: "Fix the reported bug: greet('') returns \"Hello, !\" but should return \"Hello, there!\" — and anything the earlier steps found failing", writes: /^(src|test)\//, mustWrite: [/^src\/greet\.js$/], summary: [/ROOT CAUSE/i, /VERIFY/i] },
  { role: 'cybersecurity', goal: 'Review the statistics change (src/stats.js, src/cli.js) for security problems and report the findings', writes: /^$/, readOnly: true },
  { role: 'aiops', goal: 'Write the pull request for this work', writes: /^$/, readOnly: true, summary: [/TITLE/i, /SUMMARY/i, /TESTING/i, /RISKS?/i, /ROLLBACK/i] },
];

let g: Gateway; let p: Project;
const api = (m: string, u: string, b?: unknown) => call(g, m, u, b, p?.pid);

test('the agent team builds, tests, fixes, reviews and ships one feature together', async () => {
  test.setTimeout(60 * 60_000);
  g = gatewayOf(FILE!);
  const acct = (await call(g, 'GET', '/account')).json;
  test.skip(!acct.features?.includes('subagents'), `The team needs KOY Pro or the free first month (plan: ${acct.plan})`);
  const model = ((await call(g, 'GET', '/models')).json as any[]).find((m) => m.id === MODEL);
  test.skip(!model, `No model ${MODEL}`);
  await call(g, 'PUT', `/models/${encodeURIComponent(MODEL)}/active`, { active: true, confirm: true });
  // A folder of its own each run: KOY keeps a folder's tasks, and an open task with the same goal would be reused.
  p = await openProject(g, `team-${new Date().toISOString().slice(0, 16).replace(/\D/g, '')}`);
  for (const k of ['ba', 'backend', 'cybersecurity']) expect((await api('PUT', `/agents/library/${k}/enabled`, { enabled: true })).status, k).toBe(200);
  const roster = new Map(((await api('GET', '/agents')).json as any[]).map((a) => [a.key, a]));
  const problems: string[] = [];

  // 0. The Orchestrator: what it makes of the request (it plans; it never writes code).
  const t0 = Date.now();
  const sid = (await api('POST', '/chat/sessions', {})).json.id;
  const chat = (await api('POST', `/chat/sessions/${sid}/messages`, { text: REQUEST })).json;
  const reply = chat?.session?.messages?.at(-1) ?? {};
  const orchestrator = {
    sec: (Date.now() - t0) / 1000, model: reply.modelName ?? reply.modelId ?? null,
    plans: (reply.actions ?? []).map((a: any) => a.label).filter((l: string) => /plan|assign/i.test(l)),
    text: String(reply.text ?? '').slice(0, 600),
  };
  if (!orchestrator.plans.length) problems.push(`orchestrator: proposed no plan (${orchestrator.text.slice(0, 120)}…)`);

  // 1–7. The plan: each step after the last, every step told the whole request.
  const ids: string[] = [];
  for (const s of STEPS) {
    const r = await api('POST', '/tasks', { goal: s.goal, role: s.role, modelId: MODEL, approvalPolicy: 'final-only', dependsOn: ids.slice(-1), context: `THE USER'S REQUEST (the whole plan; do only your step):\n${REQUEST}` });
    expect(r.status, `${s.role}: ${JSON.stringify(r.json)}`).toBe(201);
    expect(r.json.dependsOn, `${s.role} is a new step after the last`).toEqual(ids.slice(-1));
    ids.push(r.json.id);
  }
  // Wait for the chain (following KOY's automatic retries); stop if a step blocks the rest.
  const final: any[] = [];
  for (let i = 0; i < ids.length; i++) {
    let id = ids[i]!; let t: any;
    for (const start = Date.now(); ;) {
      t = (await api('GET', `/tasks/${id}`)).json;
      if (t.status === 'failed' && t.retriedBy) { id = t.retriedBy; continue; }
      if (['done', 'cancelled'].includes(t.status) || (t.status === 'failed' && !/^retrying/.test(t.retryNote ?? ''))) break;
      if (t.status === 'queued' && /^Blocked/.test(t.nextAction)) break;
      if (Date.now() - start > 15 * 60_000) break;
      await new Promise((r) => setTimeout(r, 2000));
    }
    final.push({ ...t, firstId: ids[i] });
    if (t.status !== 'done') break;
  }

  // Each agent's responsibility: what it changed, what it said, what it was given.
  const steps = [];
  for (const [i, t] of final.entries()) {
    const s = STEPS[i]!; const a = roster.get(s.role);
    const files: string[] = ((await api('GET', `/changesets?taskId=${t.id}`)).json as any[]).flatMap((c) => c.files.map((f: any) => f.path));
    const events: any[] = (await api('GET', `/tasks/${t.id}/events`)).json;
    const summary: string = t.result?.summary ?? '';
    const name = a?.name ?? s.role;
    if (t.status !== 'done') problems.push(`${name}: ${t.status} — ${t.nextAction}`);
    if (s.readOnly && files.length) problems.push(`${name}: a reviewer changed ${files.join(', ')}`);
    if (s.writes && !s.readOnly) for (const f of files) if (!s.writes.test(f)) problems.push(`${name}: wrote ${f}, outside its job`);
    if (s.role === 'backend') for (const f of files) if (/^(docs\/|tests?\/(system|integration)\/)/.test(f)) problems.push(`${name}: wrote ${f} (another agent's)`);
    for (const m of s.mustWrite ?? []) if (t.status === 'done' && !files.some((f) => m.test(f)) && !(t.evidence?.filesChanged ?? []).some((f: string) => m.test(f))) problems.push(`${name}: didn't write ${m.source}`);
    for (const m of s.mustNotWrite ?? []) for (const f of files) if (m.test(f)) problems.push(`${name}: wrote ${f} — another step's job`);
    const report = `${summary}\n${(t.result?.findings ?? []).join('\n')}`;
    for (const m of s.summary ?? []) if (t.status === 'done' && !m.test(report)) problems.push(`${name}: its report has no ${m.source}`);
    // A reviewer must have seen the code it reviews (the earlier steps' work, not yet approved).
    if (s.readOnly && /does not exist|is missing|are absent|no diff/i.test(report)) problems.push(`${name}: couldn't see the change it reviews`);
    steps.push({
      agent: name, role: s.role, status: t.status, attempts: t.id === t.firstId ? 1 : 1 + Number(t.id.slice(2)) - Number(t.firstId.slice(2)),
      sec: t.startedAt && t.updatedAt ? (Date.parse(t.updatedAt) - Date.parse(t.startedAt)) / 1000 : null,
      tokens: t.budget?.tokensUsed ?? null, costUsd: t.budget?.costUsed ?? null, files,
      builtOn: events.find((e) => e.kind === 'worktree.rebased')?.text ?? null,
      summary: summary.slice(0, 400), findings: (t.result?.findings ?? []).slice(0, 8),
    });
  }
  // Quality must test the code Backend wrote, not the project as it was before the plan.
  const qa = steps.find((s) => s.role === 'quality');
  if (qa && !/src\/stats\.js/.test(qa.builtOn ?? '')) problems.push(`Quality: its worktree didn't have Backend's code (${qa.builtOn ?? 'no rebase'})`);

  // You review: approve every step's change in plan order, then check the project from outside KOY.
  const apply: string[] = [];
  for (const t of final) { const r = await approveStaged(g, p, t.id); apply.push(...r.errors.map((e) => `${t.role}: ${e}`)); }
  for (const e of apply) problems.push(`approve ${e}`);
  const tests = run('node', ['--test'], p.dir);
  const cli = run('node', ['src/cli.js', 'stats', '1', '2', '3'], p.dir);
  const cliEmpty = run('node', ['src/cli.js', 'stats'], p.dir);
  const greet = run('node', ['--input-type=module', '-e', "import { greet } from './src/greet.js'; process.stdout.write(greet(''))"], p.dir);
  const systemTests = fs.existsSync(path.join(p.dir, 'test/system')) ? fs.readdirSync(path.join(p.dir, 'test/system')).length : 0;
  const prd = fs.existsSync(path.join(p.dir, 'docs/PRD.md')) ? fs.readFileSync(path.join(p.dir, 'docs/PRD.md'), 'utf8') : '';
  const checks = {
    'all tests pass (node --test)': tests.ok, 'system tests written': systemTests > 0,
    'stats 1 2 3 → mean=2 median=2': /mean=2\b/.test(cli.out) && /median=2\b/.test(cli.out), 'stats with no numbers → exit 1': !cliEmpty.ok,
    "greet('') → Hello, there!": greet.out.trim() === 'Hello, there!', 'PRD has user stories': /\bUS-[\w-]+/.test(prd), 'TRD written': fs.existsSync(path.join(p.dir, 'docs/TRD.md')),
  };
  for (const [k, ok] of Object.entries(checks)) if (!ok) problems.push(`result: ${k} — no`);

  const out = { name: 'team', at: new Date().toISOString(), model: MODEL, request: REQUEST, orchestrator, steps, checks, testsOutput: tests.out.split('\n').filter((l) => /^# (pass|fail|tests)/.test(l)), problems, totalSec: (Date.now() - t0) / 1000, totalCostUsd: steps.reduce((s, x) => s + (x.costUsd ?? 0), 0) };
  fs.mkdirSync(OUT, { recursive: true }); fs.writeFileSync(path.join(OUT, 'team.json'), JSON.stringify(out, null, 2));
  console.log(steps.map((s) => `${s.agent.padEnd(18)} ${s.status.padEnd(9)} ${String(s.sec ?? '—').padStart(6)} s  ${String(s.tokens ?? '—').padStart(6)} tok  ${s.files.join(', ') || '(no changes)'}`).join('\n'));
  expect(problems, problems.join('\n')).toEqual([]);
});
