/**
 * Smoke test of a PACKAGED build (the installer's app — production: no sandbox, no stub model). Run it with
 * `node scripts/smoke.mjs` after packaging; it is skipped in the normal e2e run. It uses fresh smoke data
 * (scripts/smoke-data.mjs) and never a model, a key or the network: it checks that the app starts, its gateway is
 * healthy, and every main screen opens and works — and fails on any error in the window's console.
 */
import { test, expect, type Page } from '@playwright/test';
import { launch, type KoyApp } from './koy';
// @ts-expect-error — plain ESM helper
import { createSmokeData, SMOKE_DIR } from '../scripts/smoke-data.mjs';
import fs from 'node:fs';
import path from 'node:path';

const exe = process.env.KOY_SMOKE_APP;
test.skip(!exe, 'set KOY_SMOKE_APP to a packaged KOY IDE 2 executable (node scripts/smoke.mjs does)');

let app: KoyApp; let page: Page; let smoke: { root: string; workspace: string; data: string };
const errors: string[] = [];

test.beforeAll(async () => {
  // Fresh smoke data in .smoke/ (git-ignored; kept after the run so you can look at what the app did).
  smoke = createSmokeData(SMOKE_DIR);
  app = await launch({ executablePath: exe!, env: { KOY_DATA_DIR: smoke.data, KOY_OPEN: smoke.workspace } });
  page = await app.firstWindow();
  page.on('console', (m) => { if (m.type() === 'error' && !/favicon|DevTools/.test(m.text())) errors.push(`console: ${m.text()}`); });
  page.on('pageerror', (e) => errors.push(`page: ${e.message}`));
  await page.waitForLoadState('domcontentloaded');
});
test.afterAll(async () => {
  const pid = app?.process()?.pid;
  await Promise.race([app?.close().catch(() => {}), new Promise((r) => setTimeout(r, 15_000))]);
  if (pid) { try { process.kill(pid, 'SIGKILL'); } catch { /* gone */ } }
});

const gateway = (url: string, init: { method?: string; body?: unknown; project?: string } = {}) => page.evaluate(async ({ url, init }) => {
  const k = (window as any).koy;
  const r = await fetch(`${k.gatewayUrl}/api/v1${url}`, { method: init.method ?? 'GET', headers: { authorization: `Bearer ${k.token}`, 'content-type': 'application/json', ...(init.project ? { 'x-koy-project-id': init.project } : {}) }, body: init.body ? JSON.stringify(init.body) : undefined });
  return { status: r.status, json: await r.json().catch(() => null) };
}, { url, init });

/** Each check: timed, a screenshot of the screen it left, a progress line for the CLI — and its result in the report. */
const results: { check: string; ok: boolean; ms: number; shot: string | null; error?: string }[] = [];
async function check(name: string, fn: () => Promise<void>) {
  const t0 = Date.now(); const shot = path.join(smoke.root, 'shots', `${String(results.length + 1).padStart(2, '0')}-${name.toLowerCase().replace(/[^a-z0-9]+/g, '-')}.png`);
  try {
    await fn();
    await page.screenshot({ path: shot }).catch(() => {});
    results.push({ check: name, ok: true, ms: Date.now() - t0, shot });
    console.log(`  ✓ ${name} (${((Date.now() - t0) / 1000).toFixed(1)}s)`);
  } catch (e) {
    await page.screenshot({ path: shot }).catch(() => {});
    results.push({ check: name, ok: false, ms: Date.now() - t0, shot, error: (e as Error).message.split('\n')[0] });
    console.log(`  ✖ ${name} — ${(e as Error).message.split('\n')[0]} (screenshot: ${shot})`);
    throw e;
  }
}
/** The smoke report: every check (the last one covers console errors while the app runs), timings, screenshots. Errors
 *  the window logs while it is shut down afterwards (its gateway goes first) are listed but don't fail the run. */
const writeReport = () => fs.writeFileSync(path.join(smoke.root, 'report.json'), JSON.stringify({ app: exe, version: process.env.KOY_SMOKE_VERSION ?? null, at: new Date().toISOString(),
  ok: results.length === CHECKS && results.every((r) => r.ok), checks: results, consoleErrors: errors }, null, 2));
const CHECKS = 10;
test.afterEach(writeReport);

test('packaged app: starts in production, opens a project, every main screen works, no console errors', async () => {
  test.setTimeout(180_000);
  await check('Starts in production', async () => {
    await expect(page).toHaveTitle(process.env.KOY_SMOKE_TITLE ?? 'KOY IDE 2');
    const health = await gateway('/health');
    expect(health.json).toMatchObject({ status: 'ok', env: 'production' });
    if (process.env.KOY_SMOKE_VERSION) expect(health.json.version).toBe(process.env.KOY_SMOKE_VERSION);
    await expect(page.getByText(/SANDBOX · stub data/)).toHaveCount(0); // the sandbox badge in the status bar
  });
  await check('First run: trust, usage prompt, device check', async () => {
    await page.getByRole('button', { name: 'Trust & continue' }).click();
    await page.getByRole('button', { name: 'Skip tour' }).click(); // the welcome tour → its usage-sharing choice
    await page.getByRole('button', { name: 'No thanks' }).click();
    await page.locator('.dialog', { hasText: 'Set up KOY IDE 2 for this computer' }).getByRole('button', { name: 'Skip for now' }).click();
    await expect(page.locator('.dialog')).toHaveCount(0);
  });
  await check('Explorer shows the project', async () => {
    for (const f of ['README.md', 'package.json', 'src', 'test']) await expect(page.getByText(f, { exact: true }).first()).toBeVisible();
  });
  await check('Chat commands (no model needed)', async () => {
    const box = page.getByLabel('Chat message');
    await box.fill('/git status'); await box.press('Enter');
    await expect(page.locator('.msg.agent', { hasText: /On \*?\*?main/ }).last()).toBeVisible();
    await box.fill('/git branch'); await box.press('Enter');
    await expect(page.locator('.msg.agent', { hasText: 'feature/smoke' }).last()).toBeVisible();
    await box.fill('/help'); await box.press('Enter');
    await expect(page.locator('.msg.agent', { hasText: '/git' }).last()).toBeVisible();
  });
  const rail = (name: string) => page.locator(`.rail-btn[aria-label="${name}"]`).click();
  await check('Source Control', async () => { await rail('Source Control'); await expect(page.getByText('main', { exact: true }).first()).toBeVisible(); });
  await check('Manage Agents', async () => {
    await rail('Manage Agents');
    for (const name of ['Orchestrator', 'Explore', 'Implement', 'Troubleshooter', 'Quality', 'AIOps'])
      await expect(page.locator('.card strong', { hasText: new RegExp(`^${name}$`) }).first()).toBeVisible();
  });
  await check('Tasks', async () => {
    const pid = (await gateway('/projects/open', { method: 'POST', body: { path: smoke.workspace } })).json.project.id;
    const t = await gateway('/tasks', { method: 'POST', project: pid, body: { goal: 'Smoke: add a multiply function to src/math.js', role: 'implement', draft: true } });
    expect(t.status).toBe(201);
    await rail('Tasks');
    await expect(page.getByText('Smoke: add a multiply function').first()).toBeVisible();
  });
  await check('Connections: Jira', async () => {
    // Connections live in Settings → Connections.
    await page.getByRole('button', { name: 'Settings' }).first().click();
    await page.locator('.settings-nav-item', { hasText: 'Connections' }).click();
    const c = page.locator('.settings-connections');
    await c.getByRole('button', { name: 'App connectors' }).click();
    await c.locator('.row', { hasText: 'Jira' }).click();
    await expect(page.getByRole('button', { name: 'Connect Jira' })).toBeVisible();
    await page.keyboard.press('Escape');
  });
  await check('Settings expand and collapse', async () => {
    await page.getByRole('button', { name: 'Settings' }).first().click();
    const d = page.locator('.dialog');
    await expect(d.locator('.set-group')).toHaveCount(12);
    await d.getByRole('button', { name: 'Expand all' }).click();
    await expect(d.locator('.set-group.open')).toHaveCount(12);
    await d.getByRole('button', { name: 'Collapse all' }).click();
    await expect(d.locator('.set-group.open')).toHaveCount(0);
    await page.keyboard.press('Escape');
  });
  await check('No console errors', async () => { expect(errors, errors.join('\n')).toEqual([]); });
});
