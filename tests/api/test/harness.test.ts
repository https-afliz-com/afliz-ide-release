import { describe, it, expect, beforeAll, afterAll } from 'vitest';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { execSync } from 'node:child_process';
import { startServer, type RunningServer } from '../gateway';
import { SHELL_APP } from './helpers';
/** What the gateway sends a model (llm::CompletionInput). */
type CompletionInput = { system?: string | null; messages: { role: string; content: string }[]; json?: boolean; maxTokens?: number | null };
const HARNESS = JSON.parse(fs.readFileSync(path.resolve(__dirname, '../../../crates/koy-gateway/data/harness.json'), 'utf8')) as { version: string };

let srv: RunningServer; let pid = ''; let repo = '';
const seen: CompletionInput[] = [];
async function api(method: string, url: string, body?: unknown) {
  const r = await fetch(`${srv.url}/api/v1${url}`, { method, headers: { authorization: 'Bearer t', 'content-type': 'application/json', 'x-koy-project-id': pid }, body: body ? JSON.stringify(body) : undefined });
  const text = await r.text(); return { status: r.status, json: text ? JSON.parse(text) : null };
}
const say = async (sid: string, text: string) => (await api('POST', `/chat/sessions/${sid}/messages`, { text })).json;

beforeAll(async () => {
  repo = fs.mkdtempSync(path.join(os.tmpdir(), 'koy-harness-repo-'));
  execSync('git init -q -b main && git config user.email t@t && git config user.name t', { cwd: repo });
  fs.mkdirSync(path.join(repo, 'src')); fs.writeFileSync(path.join(repo, 'src/a.ts'), 'export const a = 1;\n'); fs.writeFileSync(path.join(repo, '.gitignore'), '.koy\n');
  fs.writeFileSync(path.join(repo, 'package.json'), JSON.stringify({ name: 'h', scripts: { test: 'node -e "console.log(42)"', lint: 'node -e 1' } }));
  execSync('git add -A && git commit -q -m init', { cwd: repo });
  srv = await startServer({ dataDir: fs.mkdtempSync(path.join(os.tmpdir(), 'koy-harness-')), port: 0, token: 't', stubLlm: true });
  // Record what the agent runner sends to the model; make the stub's verify step pass or fail on demand.
  const run = srv.ctx.models.run.bind(srv.ctx.models);
  srv.ctx.models.run = async (id, input, meta) => {
    seen.push(input);
    const r = await run(id, input, meta);
    const brief = input.messages[0]?.content ?? '';
    if (/\[afliz build · Verify/.test(brief) && /"tool":"finish"/.test(r.text)) {
      const fail = (globalThis as any).__verifyFails > 0; if (fail) (globalThis as any).__verifyFails--;
      return { ...r, text: JSON.stringify({ thought: 'Done.', tool: 'finish', args: { summary: fail ? 'VERDICT: FAIL — a() returns 1, expected 2' : 'VERDICT: PASS — all checks green' } }) };
    }
    if (/\[afliz pm · Requirements/.test(brief) && /"tool":"finish"/.test(r.text))
      return { ...r, text: JSON.stringify({ thought: 'Done.', tool: 'finish', args: { summary: 'Goal: greet users. Open questions: which language?' } }) };
    return r;
  };
  pid = (await api('POST', '/projects/open', { path: repo, isNew: true })).json.project.id;
  await api('POST', '/trust/accept', { mode: 'trust-defaults' });
  await api('POST', `/apps/${SHELL_APP}/connect`, { grantedPerms: ['exec', 'fs'] });
});
afterAll(async () => { await srv.close(); });

describe('one agent per job (AI Harness)', () => {
  it('merges the harness teams: no duplicate jobs, AFLIZ templates preferred, identical copies dropped', async () => {
    const lib = (await api('GET', '/agents/library')).json;
    // Plan → the Orchestrator; Requirements, Task breakdown → Explore; Fix findings → Troubleshooter; Verify, Review,
    // Performance → Quality; Pull requests and Configure → AIOps; Notify is gone.
    // Configure is part of AIOps; the sub-agents join on demand. Analytics and the Researcher are Afliz's own (Afliz
    // signature): not in the library on this computer.
    expect(lib.agents.map((a: any) => [a.key, a.parent ?? null])).toEqual([['explore', null], ['implement', null], ['troubleshoot', null], ['quality', null], ['aiops', null],
      ['po', 'explore'], ['ba', 'explore'], ['uiux', 'explore'],
      ['frontend', 'implement'], ['backend', 'implement'], ['database', 'implement'], ['github', 'aiops'], ['monitor', 'aiops'], ['incident', 'aiops'], ['cybersecurity', 'aiops']]);
    expect(lib.agents.filter((a: any) => a.enabled).map((a: any) => a.key)).toEqual(['explore', 'implement', 'troubleshoot', 'quality', 'aiops']);
    expect(new Set(lib.agents.map((a: any) => a.name)).size).toBe(lib.agents.length);
    for (const k of ['plan', 'verify', 'review', 'fix', 'pr', 'requirements', 'tasks', 'notify', 'perf', 'configure']) expect(lib.agents.some((a: any) => a.key === k)).toBe(false);
    expect(lib.agents.some((a: any) => /pr-review-cycle/.test(a.source))).toBe(false); // an orchestrator → the review loop
    expect(lib.loops.map((l: any) => l.key)).toEqual(['troubleshoot', 'improve']); // the AFLIZ loops are gone
    expect(new Set(lib.skills.map((s: any) => s.key)).size).toBe(lib.skills.length);
    expect(lib.version).toBe(HARNESS.version);
  });

  it('the roster is the core jobs; old keys (coder, security, h1-explore) resolve to them', async () => {
    const roster = (await api('GET', '/agents')).json;
    expect(roster.map((a: any) => [a.key, a.readOnly])).toEqual([['orchestrator', true], ['explore', false], ['implement', false], ['troubleshoot', false], ['quality', false], ['aiops', true]]);
    // Explore writes only the requirements document; Quality only tests and their stub data.
    expect(roster.find((a: any) => a.key === 'explore').writeScope).toEqual(['docs/PRD.md', 'docs/TRD.md', 'docs/REQUIREMENTS.md']);
    expect(roster.find((a: any) => a.key === 'quality').writeScope).toContain('test/stub-data/**');
    const t = (await api('POST', '/tasks', { goal: 'Old role still works', role: 'coder', draft: true })).json;
    expect(t.role).toBe('implement');
    const sec = (await api('POST', '/tasks', { goal: 'Review the auth code', role: 'security', draft: true })).json;
    expect(sec).toMatchObject({ role: 'quality', scope: { paths: expect.arrayContaining(['test/system/**', 'test/integration/**']) } }); // system and integration tests; unit tests are Implement's
    for (const [old, now] of [['plan', 'explore'], ['verify', 'quality'], ['review', 'quality'], ['perf', 'quality'], ['fix', 'troubleshoot'], ['pr', 'aiops'], ['configure', 'aiops'], ['requirements', 'explore'], ['tasks', 'explore']]) {
      expect((await api('POST', '/tasks', { goal: `Old ${old} task`, role: old, draft: true })).json.role).toBe(now);
    }
    // Notify is gone: enabling it doesn't bring it back.
    await api('PUT', '/agents/library/h2-notification-agent/enabled', { enabled: true });
    expect((await api('GET', '/agents')).json.map((a: any) => a.key)).not.toContain('notify');
  });
});

describe('the Orchestrator leads the agents', () => {
  it('corrects who does what in a plan the model got wrong', async () => {
    // DeepSeek's plan for a feature plus a reported bug: the fix to Implement, the unit tests to Quality, Quality first.
    const orig = { auto: srv.ctx.models.completeAuto.bind(srv.ctx.models), one: srv.ctx.models.complete.bind(srv.ctx.models) };
    let reply = '';
    const hit = (input: any) => typeof input === 'object' && /stats module/.test(String(input?.messages?.at(-1)?.content));
    srv.ctx.models.completeAuto = async (input, meta) => (hit(input) ? { modelId: 'm', stub: true, text: reply, tried: ['m'] } : orig.auto(input, meta));
    srv.ctx.models.complete = async (id, input: any, meta) => (hit(input) ? { modelId: 'm', stub: true, text: reply, tried: ['m'] } : orig.one(id, input, meta));
    try {
      const s = (await api('POST', '/chat/sessions', {})).json;
      reply = 'Plan:\n[[assign quality write unit tests for src/stats.js]]\n[[assign implement build the stats module in src/stats.js with mean and median]]\n[[assign implement fix greet so an empty name returns "Hello, there!"]]';
      const r = await say(s.id, 'Add a stats module: src/stats.js exports mean(xs) and median(xs).\nAlso, a user reported: greet(\'\') returns "Hello, !" — it should return "Hello, there!".');
      const actions = r.session.messages.at(-1).actions;
      expect(actions[0].label).toBe('Run plan (3 steps: Implement → Implement → Troubleshooter)');
      expect(actions[0].command).toMatch(/^\/task plan --from \S+ implement: write unit tests for src\/stats\.js \|\| implement: build the stats module .* \|\| troubleshoot: fix greet so an empty name/);
      expect(actions.find((a: any) => /^\/task --agent .*fix greet/.test(a.command)).label).toMatch(/^Assign to Troubleshooter: fix greet/);
      // A bug report no step covers gets a Troubleshooter step; Quality goes after the code, AIOps last.
      reply = 'Plan:\n[[assign aiops open a pull request]]\n[[assign quality write system tests for the stats CLI]]\n[[assign implement build the stats module in src/stats.js]]';
      const q = await say(s.id, 'Add a stats module: src/stats.js exports mean(xs).\nAlso, a user reported: greet(\'\') returns "Hello, !" — it should return "Hello, there!".');
      const plan = q.session.messages.at(-1).actions[0];
      expect(plan.label).toMatch(/^Run plan \(4 steps: Implement → Quality → Troubleshooter → AIOps\)$/);
      expect(plan.command).toContain(`troubleshoot: Fix the reported bug: a user reported: greet('') returns "Hello, !"`);
    } finally { srv.ctx.models.completeAuto = orig.auto; srv.ctx.models.complete = orig.one; }
  });
  it('comes first, cannot be removed or given tasks, and hands work out with "Assign to …" buttons', async () => {
    const roster = (await api('GET', '/agents')).json;
    expect(roster[0]).toMatchObject({ key: 'orchestrator', name: 'Orchestrator', source: 'core' });
    expect((await api('PUT', '/agents/library/orchestrator/enabled', { enabled: false })).status).toBe(400);
    expect((await api('POST', '/tasks', { goal: 'Do everything', role: 'orchestrator', draft: true })).json.error.code).toBe('ORCHESTRATOR_NOT_A_TASK');
    // The chat model answers as the Orchestrator and assigns the work. (With a cloud model usable, Auto chats plan on
    // the Performance profile, so both entry points are faked.)
    const orig = { auto: srv.ctx.models.completeAuto.bind(srv.ctx.models), one: srv.ctx.models.complete.bind(srv.ctx.models) };
    let reply = '';
    const fake = (input: any) => {
      expect(input.system).toContain('You are the Orchestrator'); expect(input.system).toContain('- implement: Implement');
      return { modelId: 'm', stub: true, text: reply, tried: ['m'] };
    };
    srv.ctx.models.completeAuto = async (input, meta) => (/please (add|build)/i.test(String(input.messages.at(-1)?.content)) ? fake(input) : orig.auto(input, meta));
    srv.ctx.models.complete = async (id, input: any, meta) => (typeof input === 'object' && /please (add|build)/i.test(String(input.messages.at(-1)?.content)) ? fake(input) : orig.one(id, input, meta));
    try {
      const s = (await api('POST', '/chat/sessions', {})).json;
      reply = 'Implement will add it.\n[[assign implement add a farewell(name) function to src/a.ts]]';
      const r = await say(s.id, 'please add a farewell function');
      const asked = r.session.messages.at(-2);
      expect(r.session.messages.at(-1).actions).toEqual([{ command: `/task --agent implement --from ${asked.id} add a farewell(name) function to src/a.ts`, label: expect.stringMatching(/^Assign to Implement: add a farewell/) }]);
      // Clicking it creates the task for that agent, with the user's whole message as its spec.
      const t = await say(s.id, r.session.messages.at(-1).actions[0].command);
      expect(t.session.messages.at(-1).text).toContain('**Role:** implement');
      const task = (await api('GET', '/tasks')).json.at(-1);
      expect(task.context).toContain('please add a farewell function');
      expect(task.scope.paths).toEqual(expect.arrayContaining(['src/a.ts', 'test/**']));

      // Several steps → one "Run plan" button that chains them.
      reply = 'Plan:\n[[assign implement build src/greet.ts with greet(name)]]\n[[assign quality run the tests for src/greet.ts]]';
      const p = await say(s.id, 'please build a greeter in src/greet.ts that returns "Hello, <name>!" with tests');
      const plan = p.session.messages.at(-1).actions[0];
      expect(plan.label).toBe('Run plan (2 steps: Implement → Quality)');
      const ran = await say(s.id, plan.command);
      expect(ran.session.messages.at(-1).text).toMatch(/Plan started — 2 steps/);
      const [a, b] = (await api('GET', '/tasks')).json.slice(-2);
      expect(a.role).toBe('implement'); expect(b.role).toBe('quality');
      expect(b.context).toContain("THE ORCHESTRATOR'S PLAN"); // every step gets the plan
      expect(b.dependsOn).toEqual([a.id]);
      expect(b.context).toContain('returns "Hello, <name>!"');
      expect(Number(b.id.slice(2))).toBe(Number(a.id.slice(2)) + 1); // task numbers have no gaps
    } finally { srv.ctx.models.completeAuto = orig.auto; srv.ctx.models.complete = orig.one; }
    // Requirements skill: a vague request makes the Orchestrator ask first; quick answers are buttons.
    let told = '';
    srv.ctx.models.completeAuto = async (input, meta) => { told = String(input.system ?? ''); return /make an app/.test(String(input.messages.at(-1)?.content)) ? { modelId: 'm', stub: true, text: 'Happy to.\n[[ask What should the app do? | A todo list | A notes app]]\n[[ask Should it have tests? | Yes, with tests]]', tried: ['m'] } : orig.auto(input, meta); };
    srv.ctx.models.complete = async (id, input: any, meta) => { if (typeof input === 'object') told = String(input.system ?? ''); return /make an app/.test(String(input?.messages?.at(-1)?.content)) ? { modelId: 'm', stub: true, text: 'Happy to.\n[[ask What should the app do? | A todo list | A notes app]]\n[[ask Should it have tests? | Yes, with tests]]', tried: ['m'] } : orig.one(id, input, meta); };
    try {
      const q = await say((await api('POST', '/chat/sessions', {})).json.id, 'make an app');
      expect(told).toContain('REQUIREMENTS SKILL'); expect(told).toMatch(/NOTE: the user's last request is missing/);
      const reply = q.session.messages.at(-1);
      expect(reply.text).toMatch(/Before I hand this out:\*\*\n1\. What should the app do\?\n2\. Should it have tests\?/);
      expect(reply.actions.map((a: any) => a.label)).toEqual(['A todo list', 'A notes app', 'Yes, with tests']);
      expect(reply.text).not.toContain('[[ask');
    } finally { srv.ctx.models.completeAuto = orig.auto; srv.ctx.models.complete = orig.one; }
    // A task from chat carries the refined spec first, then the user's words.
    const made = await say((await api('POST', '/chat/sessions', {})).json.id, '/task Build a greeter: src/hello.ts exports hello(name) that returns "Hi, <name>!"; add test/hello.test.ts covering it');
    expect(made.session.messages.at(-1).text).toMatch(/Role:\*\* implement[\s\S]*Spec:\*\* refined for the agent — 2 deliverables, 1 function/);
    const spec = (await api('GET', '/tasks')).json.at(-1).context as string;
    expect(spec.startsWith('REFINED SPEC')).toBe(true); expect(spec).toContain('- hello(name)'); expect(spec).toContain('- src/hello.ts — exports hello(name)');
    // Numbered requirements → one small task each, in order, each told which one it owns.
    const split = await say((await api('POST', '/chat/sessions', {})).json.id, '/task In src/a.ts: 1. add a double(n) function 2. add a half(n) function 3. add tests for both');
    expect(split.session.messages.at(-1).text).toMatch(/Plan started — 3 steps/);
    const [r1, r2, r3] = (await api('GET', '/tasks')).json.slice(-3);
    expect([r1.goal, r2.goal, r3.goal]).toEqual(['In src/a.ts — add a double(n) function', 'In src/a.ts — add a half(n) function', 'In src/a.ts — add tests for both']);
    expect(r2.dependsOn).toEqual([r1.id]); expect(r3.dependsOn).toEqual([r2.id]);
    expect(r2.context).toMatch(/^REQUIREMENT 2 OF 3 — do only this one/); expect(r2.context).toContain('THE FULL REQUEST (for context):');
    for (const x of [r1, r2, r3]) await api('POST', `/tasks/${x.id}/cancel`);
    // …in the best order: here the README comes last and the class the others use first.
    const ordered = await say((await api('POST', '/chat/sessions', {})).json.id, '/task 1. update the README 2. add tests for the Counter 3. create a Counter class in src/counter.ts');
    expect(ordered.session.messages.at(-1).text).toMatch(/^Ordered for the best result — 3 → 2 → 1/);
    const o3 = (await api('GET', '/tasks')).json.slice(-3);
    expect(o3.map((x: any) => x.goal)).toEqual(['create a Counter class in src/counter.ts', 'add tests for the Counter', 'update the README']);
    for (const x of o3) await api('POST', `/tasks/${x.id}/cancel`);
    const t = await say((await api('POST', '/chat/sessions', {})).json.id, '/task --agent verify check that a() returns 1');
    expect(t.session.messages.at(-1).text).toContain('**Role:** quality'); // Verify is part of Quality
  });
});

describe('routing profiles: Auto · Performance · Reliable', () => {
  it('Performance picks the strongest model, Reliable the cheapest (local first)', async () => {
    const perf = (await api('GET', '/routing/profiles/performance/resolve')).json;
    const rel = (await api('GET', '/routing/profiles/reliable/resolve')).json;
    expect(perf).toMatchObject({ requested: 'performance', resolved: 'performance' });
    expect(rel).toMatchObject({ requested: 'reliable', resolved: 'reliable' });
    const best = (r: any) => r.candidates.find((c: any) => c.eligible);
    if (best(rel)) expect(best(rel).note).toMatch(/free local model|lowest-cost capable model/);
    if (best(perf)) expect(best(perf).note).toContain('best results');
    expect((await api('PUT', '/agents/plan/profile', { profile: 'performance' })).json.profile).toBe('performance');
  });
});

describe('/run in the project folder', () => {
  it('safe commands run at once; others ask first; the deny-list never runs', async () => {
    const s = (await api('POST', '/chat/sessions', {})).json;
    const ok = (await say(s.id, '/run npm test')).session.messages.at(-1).text;
    expect(ok).toMatch(/✓ `npm test` in \*\*.+\*\* exited 0/); expect(ok).toContain('42');
    const ask = await say(s.id, '/run node -e "require(\'fs\').writeFileSync(\'x.txt\',\'1\')"');
    expect(ask.session.messages.at(-1).text).toContain("isn't on the safe list");
    const confirm = ask.effects.find((e: any) => e.type === 'confirm');
    expect(confirm).toMatchObject({ method: 'POST', url: `/chat/sessions/${s.id}/run` });
    expect(fs.existsSync(path.join(repo, 'x.txt'))).toBe(false);
    const done = (await api('POST', confirm.url, confirm.body)).json;
    expect(done.session.messages.at(-1).text).toContain('exited 0'); expect(fs.existsSync(path.join(repo, 'x.txt'))).toBe(true);
    expect((await say(s.id, '/run rm -rf src')).session.messages.at(-1).text).toContain('Denied: destructive command');
    expect((await api('POST', `/chat/sessions/${s.id}/run`, { command: 'curl https://example.com' })).status).toBe(403);
    expect(fs.existsSync(path.join(repo, 'src/a.ts'))).toBe(true);
    // "Always allow this exact command": confirmed once, it runs without asking next time; /run forget undoes it.
    const cmd = 'node -e "console.log(7*6)"';
    const ask2 = (await say(s.id, `/run ${cmd}`)).effects.find((e: any) => e.type === 'confirm');
    expect(ask2.remember).toEqual({ label: expect.stringMatching(/Always allow/), field: 'always' });
    await api('POST', ask2.url, { ...ask2.body, always: true });
    expect((await say(s.id, `/run ${cmd}`)).session.messages.at(-1).text).toMatch(/exited 0[\s\S]*42/);
    expect((await say(s.id, '/run allowed')).session.messages.at(-1).text).toContain(cmd);
    await say(s.id, `/run forget ${cmd}`);
    expect((await say(s.id, `/run ${cmd}`)).session.messages.at(-1).text).toContain("isn't on the safe list");
  });
});

describe('approvals, GitHub checks and agent profiles', () => {
  it('approving a change whose tests failed needs an explicit confirmation', async () => {
    const rt = srv.ctx.projects.get(pid);
    const t = (await api('POST', '/tasks', { goal: 'Change a.ts', role: 'implement', draft: true })).json;
    const task = rt.store.data.tasks.find((x: any) => x.id === t.id)!;
    task.evidence.requiredEvidence = ['tests']; task.evidence.tests = 'failed (npm test, exit 1)';
    const cs = rt.changesets.create(t.id, [{ path: 'src/a.ts', patch: '--- a/src/a.ts\n+++ b/src/a.ts\n@@ -1 +1 @@\n-x\n+y\n' }], null);
    expect(cs.testWarning).toMatch(/^Tests failed \(npm test, exit 1\)/);
    const r = await api('POST', `/changesets/${cs.id}/approve`, { stepUp: false });
    expect(r.status).toBe(409); expect(r.json.error.code).toBe('TESTS_NOT_PASSING');
    rt.changesets.reject(cs.id, 'test only', 'user');
  });
  it('a big build on local models only gets a one-time tip to add a cloud key', async () => {
    const orig = srv.ctx.models.autoCandidates.bind(srv.ctx.models);
    srv.ctx.models.autoCandidates = () => orig().filter((m) => m.kind === 'local');
    // "Choose models myself": KOY AI Router (the default) runs the work on any usable model and shows no such tip.
    await api('PATCH', '/settings', { modelMode: 'manual' });
    try {
      const s = (await api('POST', '/chat/sessions', {})).json;
      const ask = '/task Build a todo app: src/store.js with a TodoStore class, src/cli.js with add, list and done commands, src/format.js for output, and test/store.test.js covering every method';
      const r = await say(s.id, ask);
      expect(r.session.messages.at(-1).text).toMatch(/Tip — this looks like a multi-part build/);
      expect(r.session.messages.at(-1).actions).toEqual(expect.arrayContaining([{ command: '/llmprovider add anthropic', label: 'Add a cloud API key (Anthropic)' }]));
      expect((await say(s.id, ask)).session.messages.at(-1).text).not.toMatch(/Tip —/); // once per conversation
      await api('PATCH', '/settings', { modelMode: 'router' });
      const s2 = (await api('POST', '/chat/sessions', {})).json;
      expect((await say(s2.id, ask)).session.messages.at(-1).text).not.toMatch(/Tip —/);
    } finally { srv.ctx.models.autoCandidates = orig; await api('PATCH', '/settings', { modelMode: 'router' }); }
  });
  it('/troubleshoot asks for GitHub sign-in before starting', async () => {
    const s = (await api('POST', '/chat/sessions', {})).json;
    const r = await say(s.id, '/troubleshoot 3');
    expect(r.session.messages.at(-1).text).toMatch(/sign in to GitHub first/);
    expect((await api('GET', '/loops')).json.filter((x: any) => x.command === '/troubleshoot 3')).toHaveLength(0);
  });
  it("tasks use the agent's routing profile unless one is given", async () => {
    await api('PUT', '/agents/plan/profile', { profile: 'reliable' });
    const t = (await api('POST', '/tasks', { goal: 'Plan the greeting module', role: 'plan', draft: true })).json;
    expect(t.profile).toBe('reliable');
    const u = (await api('POST', '/tasks', { goal: 'Plan the greeting module', role: 'plan', profile: 'performance', draft: true })).json;
    expect(u.profile).toBe('performance');
  });
});
