/**
 * KOY IDE 2 in each account mode and with each kind of model, on an INSTALLED production app that is already running
 * (its gateway.json): anonymous, local LLM (Ollama), DeepSeek, signed in, and paid (Pro / the free first month) with
 * three project folders working at once. Real models, real account — opt-in:
 *
 *   KOY_MODES_APP="$HOME/Library/Application Support/KOY IDE 2/koy/gateway.json" \
 *     npx playwright test -c e2e/playwright.config.ts modes.spec.ts --grep "<mode>"
 *
 * The app must allow the test UI's origin: start it with KOY_CORS_ORIGINS=http://127.0.0.1:47600. Each run writes its
 * numbers to .smoke/modes/<name>.json; `node scripts/modes-report.mjs` compares them.
 */
import { test, expect, type Page } from '@playwright/test';
import { execFileSync, execSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { launch, type KoyApp } from './koy';
// @ts-expect-error — plain ESM helper shared with scripts/sandbox.mjs
import { createWorkspace } from '../scripts/fixture.mjs';

const GATEWAY = process.env.KOY_MODES_APP;
test.skip(!GATEWAY, 'set KOY_MODES_APP to a running KOY IDE 2 gateway.json');
// Independent: a model that gets the task wrong is reported, and the other modes still run.
test.describe.configure({ mode: 'default' });

const ROOT = path.resolve(__dirname, '..');
const OUT = path.join(ROOT, '.smoke', 'modes');
const WORK = path.join(os.homedir(), 'KOY IDE 2 tests');
const GOAL = 'Add a multiply(a, b) function to src/math.js that returns a * b, and a test for it in test/math.test.js';

let app: KoyApp; let page: Page;
test.beforeAll(async () => {
  app = await launch({ attach: GATEWAY!, uiPort: 47600 });
  page = await app.firstWindow();
  await page.waitForLoadState('domcontentloaded');
  fs.mkdirSync(OUT, { recursive: true }); fs.mkdirSync(WORK, { recursive: true });
});
test.afterAll(async () => { await app?.close(); });

// ── helpers ─────────────────────────────────────────────────────────────────────────────────────────────────────
type Res = { status: number; json: any };
async function api(method: string, url: string, body?: unknown, project?: string, token = app.gateway.token): Promise<Res> {
  const r = await fetch(`${app.gateway.url}/api/v1${url}`, { method, headers: { authorization: `Bearer ${token}`, 'content-type': 'application/json', 'x-koy-client': 'cli', ...(project ? { 'x-koy-project-id': project } : {}) }, body: body === undefined ? undefined : JSON.stringify(body) });
  const text = await r.text(); let json: any = null; try { json = text ? JSON.parse(text) : null; } catch { json = text; }
  return { status: r.status, json };
}
let anonPid: number | null = null;
const appPid = () => anonPid ?? (JSON.parse(fs.readFileSync(GATEWAY!, 'utf8')).pid as number);
/** Resident memory (MB) of a process and of whatever local model server is running. */
function memory() {
  const rss = (pid: number | string) => { try { return Math.round(Number(execFileSync('ps', ['-o', 'rss=', '-p', String(pid)], { encoding: 'utf8' }).trim()) / 1024); } catch { return null; } };
  let model: number | null = null;
  try {
    const pids = execSync("pgrep -f 'ollama (serve|runner)|llama-server' || true", { encoding: 'utf8' }).split('\n').filter(Boolean);
    model = pids.reduce((s, p) => s + (rss(p) ?? 0), 0) || null;
  } catch { /* none */ }
  return { appMb: rss(appPid()), modelMb: model };
}
/** First-run screens of a fresh profile (tour, usage choice, device check), if they are up. */
async function dismissFirstRun() {
  // They open a moment after the page (once settings have loaded), one after another.
  const any = page.getByRole('button', { name: /^(Skip tour|No thanks|Skip for now)$/ });
  for (let i = 0; i < 6; i++) {
    if (!(await any.first().waitFor({ timeout: 3000 }).then(() => true, () => false))) break;
    // The computer-setup dialog re-renders while it checks the machine, so the button is never "stable".
    await any.first().dispatchEvent('click').catch(() => {});
    await page.waitForTimeout(300);
  }
}
async function billingPlan() {
  await dismissFirstRun();
  await page.getByRole('button', { name: 'Settings' }).first().click();
  await page.locator('.settings-nav-item', { hasText: 'Billing' }).click();
  // The column(s) marked "Your plan" (on the free first month: Pro, whatever the base plan).
  await page.locator('.plan-col').first().waitFor();
  const current = (await page.locator('.plan-col', { hasText: 'Your plan' }).locator('b').allInnerTexts()).map((t) => t.trim()).join(' / ');
  await page.getByRole('button', { name: 'Done', exact: true }).click();
  return current;
}
/** A fresh copy of the fixture project, opened and trusted. */
async function project(name: string, workspace = false): Promise<{ dir: string; pid: string }> {
  const dir = createWorkspace(path.join(WORK, name));
  const o = await api('POST', '/projects/open', { path: dir, isNew: true, ...(workspace ? { workspace: true } : {}) });
  if (o.status !== 200) throw new Error(`open ${name}: ${JSON.stringify(o.json)}`);
  const pid = o.json.project.id as string;
  if (o.json.trustRequired) await api('POST', '/trust/accept', { mode: 'trust-defaults' }, pid);
  return { dir, pid };
}
const save = (name: string, data: unknown) => fs.writeFileSync(path.join(OUT, `${name}.json`), JSON.stringify({ name, at: new Date().toISOString(), ...(data as object) }, null, 2));

const END = ['awaiting-approval', 'done', 'failed', 'cancelled', 'paused', 'recovery-required'];
/**
 * The coding task with one model: queued → the agent works → its change is ready (or it fails; KOY's retries are
 * followed) → approved and committed → the project's tests run on their own. Times in seconds.
 */
async function codingTask(label: string, p: { dir: string; pid: string }, modelId: string) {
  const t0 = Date.now(); const peak = { appMb: 0, modelMb: 0 };
  const created = await api('POST', '/tasks', { goal: GOAL, role: 'implement', modelId, scopePaths: ['src/**', 'test/**'], approvalPolicy: 'final-only' }, p.pid);
  if (created.status !== 201) return { label, modelId, ok: false, error: JSON.stringify(created.json?.error ?? created.json) };
  let id = created.json.id as string; let t: any; let startedAt: number | null = null; const chain = [id];
  for (;;) {
    t = (await api('GET', `/tasks/${id}`, undefined, p.pid)).json;
    if (t.status === 'running' && !startedAt) startedAt = Date.now();
    const m = memory(); peak.appMb = Math.max(peak.appMb, m.appMb ?? 0); peak.modelMb = Math.max(peak.modelMb, m.modelMb ?? 0);
    if (t.status === 'failed' && t.retriedBy) { id = t.retriedBy; chain.push(id); continue; }
    if (END.includes(t.status) && !(t.status === 'failed' && /^retrying/.test(t.retryNote ?? ''))) break;
    if (Date.now() - t0 > 25 * 60_000) break;
    await new Promise((r) => setTimeout(r, 2000));
  }
  const ready = Date.now();
  // Apply & commit what it staged (as Source Control → Approve & commit would).
  let committed = false; let testWarning: string | null = null;
  for (const cs of ((await api('GET', `/changesets?taskId=${id}`, undefined, p.pid)).json as any[]).filter((c) => ['pending', 'partially-reviewed', 'policy-blocked'].includes(c.status))) {
    testWarning = cs.testWarning ?? null;
    for (const f of cs.files) await api('POST', `/changesets/${cs.id}/review-file`, { path: f.path }, p.pid);
    const a = await api('POST', `/changesets/${cs.id}/approve`, { stepUp: true }, p.pid);
    committed ||= a.status === 200;
  }
  // Approving applies and commits in the background: wait for KOY's commit before testing the project.
  for (let i = 0; committed && i < 60; i++) {
    if (execFileSync('git', ['log', '-1', '--format=%s'], { cwd: p.dir, encoding: 'utf8' }).includes(`(KOY ${id})`)) break;
    await new Promise((r) => setTimeout(r, 500));
  }
  if ((await api('GET', `/tasks/${id}`, undefined, p.pid)).json.status === 'awaiting-approval') await api('POST', `/tasks/${id}/approve`, {}, p.pid);
  // The project's own tests, run outside KOY.
  let testsPass = false; let multiplyWorks = false; let checkError: string | null = null;
  const { NODE_OPTIONS: _o, FORCE_COLOR: _c, ...env } = process.env; // plain node, not Playwright's loader and colours
  try { execFileSync('node', ['--test'], { cwd: p.dir, stdio: 'pipe', timeout: 60_000, env }); testsPass = true; } catch { /* failing */ }
  try { const out = execFileSync('node', ['--input-type=module', '-e', `import { multiply } from ${JSON.stringify(path.join(p.dir, 'src/math.js'))}; process.stdout.write(String(multiply(6, 7)))`], { encoding: 'utf8', stdio: 'pipe', env }); multiplyWorks = out.trim() === '42'; if (!multiplyWorks) checkError = `printed ${JSON.stringify(out)}`; } catch (e) { checkError = String((e as any).stderr ?? e).split('\n').find((l) => /Error/.test(l)) ?? null; }
  const final = (await api('GET', `/tasks/${id}`, undefined, p.pid)).json;
  return {
    label, modelId, ok: committed && testsPass && multiplyWorks, status: t.status, finalStatus: final.status, attempts: chain.length, tasks: chain,
    queuedSec: startedAt ? (startedAt - t0) / 1000 : null, workSec: (ready - (startedAt ?? t0)) / 1000, totalSec: (Date.now() - t0) / 1000,
    tokens: final.budget?.tokensUsed ?? null, costUsd: final.budget?.costUsed ?? null, testsByAgent: final.evidence?.tests ?? null, testWarning,
    committed, testsPass, multiplyWorks, checkError, filesChanged: final.evidence?.filesChanged ?? [], peakAppMb: peak.appMb, peakModelMb: peak.modelMb || null,
    nextAction: final.nextAction,
  };
}
/** Gateway response times (ms, median of n) for the calls the UI makes most. */
async function latency(pid: string, n = 20) {
  const out: Record<string, number> = {};
  for (const [name, url] of [['health', '/health'], ['settings', '/settings'], ['tasks', '/tasks?view=compact'], ['git status', '/git/status'], ['file tree', '/fs/tree'], ['agents', '/agents']]) {
    const ms: number[] = [];
    for (let i = 0; i < n; i++) { const s = performance.now(); const r = await api('GET', url, undefined, pid); ms.push(performance.now() - s); if (r.status >= 300) throw new Error(`GET ${url}: ${r.status} ${JSON.stringify(r.json)}`); }
    ms.sort((a, b) => a - b); out[name] = Math.round(ms[Math.floor(n / 2)]! * 10) / 10;
  }
  return out;
}

// ── the modes ───────────────────────────────────────────────────────────────────────────────────────────────────
test('anonymous: free plan, sub-agents and extra folders locked', async () => {
  test.setTimeout(180_000);
  // The installed app on a fresh, isolated profile (never signed in) — the real one may already be signed in.
  const exe = process.env.KOY_MODES_EXE ?? '/Applications/KOY IDE 2.app/Contents/MacOS/koy-ide';
  const dataDir = fs.mkdtempSync(path.join(os.tmpdir(), 'koy-anon-'));
  const main = { app, page };
  app = await launch({ executablePath: exe, env: { KOY_DATA_DIR: dataDir, AFLIZ_SIGNATURE: '' }, uiPort: 47601 });
  page = await app.firstWindow();
  anonPid = app.process()!.pid!;
  try {
    await dismissFirstRun();
    await expect(page.locator('.signin-btn')).toHaveText('Sign in');
    expect(await billingPlan()).toBe('Free');
    const acct = (await api('GET', '/account')).json;
    expect(acct).toMatchObject({ signedIn: false, plan: 'free', developer: false });
    expect((await api('PUT', '/agents/defaults/library/ba/enabled', { enabled: true })).json?.error?.code).toBe('PLAN_REQUIRED');
    const p = await project('anonymous');
    expect((await api('POST', '/projects/open', { path: createWorkspace(path.join(WORK, 'anonymous-extra')), workspace: true })).json?.error?.code).toBe('PLAN_REQUIRED');
    save('anonymous', { account: { plan: acct.plan, signedIn: acct.signedIn, allowance: acct.allowance }, latencyMs: await latency(p.pid), memory: memory() });
  } finally {
    await app.close(); anonPid = null; ({ app, page } = main);
    fs.rmSync(dataDir, { recursive: true, force: true });
  }
});

for (const model of ['qwen2.5-coder:1.5b', 'qwen2.5-coder:7b']) {
  test(`local LLM ${model}: the coding task, start to commit`, async () => {
    test.setTimeout(30 * 60_000);
    const started = await api('POST', '/ollama/start');
    expect(started.status, JSON.stringify(started.json)).toBe(200);
    await api('PUT', `/models/${encodeURIComponent(model)}/active`, { active: true, confirm: true });
    const p = await project(`local-${model.replace(/[^\w.]+/g, '-')}`);
    const r = await codingTask(`local ${model}`, p, model);
    save(`local-${model.split(':')[1]}`, { account: (await api('GET', '/account')).json.plan, run: r, latencyMs: await latency(p.pid) });
    expect(r.status, r.nextAction).not.toBe('failed');
  });
}

test('DeepSeek: the coding task, start to commit', async () => {
  test.setTimeout(30 * 60_000);
  const prov = (await api('GET', '/providers')).json.find((x: any) => x.id === 'deepseek');
  test.skip(!prov?.hasKey, 'Add the DeepSeek key first: afliz secret set provider:deepseek');
  await api('PUT', '/models/deepseek-chat/active', { active: true, confirm: true });
  const p = await project('deepseek');
  const r = await codingTask('deepseek', p, 'deepseek-chat');
  save('deepseek', { account: (await api('GET', '/account')).json.plan, run: r, latencyMs: await latency(p.pid) });
  expect(r.status, r.nextAction).not.toBe('failed');
});

test('signed in: the account shows; what the plan unlocks', async () => {
  test.setTimeout(120_000);
  const acct = (await api('GET', '/account')).json;
  test.skip(!acct.signedIn, 'Sign in first (the Sign in button in KOY IDE 2)');
  await page.reload(); await dismissFirstRun();
  await expect(page.getByRole('button', { name: 'Account' })).toBeVisible();
  const plan = await billingPlan();
  // Signed in: the Business Analyst is available whatever the plan.
  const ba = await api('PUT', '/agents/defaults/library/ba/enabled', { enabled: true });
  expect(ba.status, JSON.stringify(ba.json)).toBe(200);
  const p = await project('login');
  save('login', { account: { plan: acct.plan, uiPlan: plan, features: acct.features, allowance: acct.allowance, licenseExpires: acct.licenseExpires }, latencyMs: await latency(p.pid), memory: memory() });
});

test('paid: three project folders, an agent working in each at the same time', async () => {
  test.setTimeout(40 * 60_000);
  const acct = (await api('GET', '/account')).json;
  test.skip(!acct.features?.includes('multi-folder'), `Needs Pro or the free first month (plan: ${acct.plan}, features: ${acct.features})`);
  const prov = (await api('GET', '/providers')).json.find((x: any) => x.id === 'deepseek');
  const model = prov?.hasKey ? 'deepseek-chat' : 'qwen2.5-coder:1.5b';
  // Folder 1 is this window's project; 2 and 3 are added in Tasks → Add folder (Pro: several folders).
  const main = await project('paid-1');
  await page.goto(`${page.url().split('?')[0]}?open=${encodeURIComponent(main.dir)}`); await dismissFirstRun();
  await page.locator('.rail-btn[aria-label="Tasks"]').click();
  const folders = [main];
  for (const n of ['paid-2', 'paid-3']) {
    const dir = createWorkspace(path.join(WORK, n));
    app.pickFolder(dir);
    await page.getByRole('button', { name: 'Add folder' }).click();
    const trust = page.locator('.dialog', { hasText: /trust/i }).getByRole('button', { name: /Trust/ }).first();
    if (await trust.waitFor({ timeout: 3000 }).then(() => true, () => false)) await trust.click();
    await expect(page.locator('.folder-chips .chip', { hasText: n })).toBeVisible();
    const o = await api('POST', '/projects/open', { path: dir, workspace: true });
    folders.push({ dir, pid: o.json.project.id });
  }
  const t0 = Date.now();
  const before = memory();
  const runs = await Promise.all(folders.map((f, i) => codingTask(`paid folder ${i + 1}`, f, model)));
  const wallSec = (Date.now() - t0) / 1000;
  // The UI shows each folder's task.
  await page.reload(); await page.locator('.rail-btn[aria-label="Tasks"]').click();
  await expect(page.getByText(/Add a multiply\(a, b\) function/).first()).toBeVisible();
  save('paid-3-folders', { account: { plan: acct.plan, features: acct.features }, model, wallSec, sumOfTasksSec: runs.reduce((s, r) => s + ((r as any).totalSec ?? 0), 0), runs, memoryBefore: before, latencyUnderLoadMs: await latency(folders[0]!.pid) });
  for (const r of runs) expect((r as any).status, (r as any).nextAction).not.toBe('failed');
});
