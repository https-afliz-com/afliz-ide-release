/**
 * The Monitor's incident cycle, end to end in the desktop app (sandbox: stub model). A task fails → the Monitor opens an
 * incident and hands it to the Troubleshooter → the Incident Manager triages it → you approve the fix in Source Control →
 * Quality's re-check passes and the incident is resolved → the run goes on to the post-mortem and the report, and the
 * failed work's retries never start a second fix.
 */
import crypto from 'node:crypto';
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import type { Page } from '@playwright/test';
import { test as base, expect, rail } from './fixtures';

// KOY Pro on this computer (the Monitor and the Incident Manager are sub-agents): an Afliz developer signature from a test
// key that the sandbox trusts (KOY_TEST_PUBLIC_KEY).
const key = crypto.generateKeyPairSync('ed25519');
const signature = () => {
  const now = Math.floor(Date.now() / 1000);
  const body = Buffer.from(JSON.stringify({ v: 1, kind: 'afliz-business', sub: 'e2e', iat: now, exp: now + 86_400, scopes: ['developer'] })).toString('base64url');
  return `${body}.${crypto.sign(null, Buffer.from(body), key.privateKey).toString('base64url')}`;
};
const saved: Record<string, string | undefined> = {};
base.beforeAll(() => {
  const env = { KOY_TEST_PUBLIC_KEY: key.publicKey.export({ type: 'spki', format: 'pem' }).toString(), AFLIZ_SIGNATURE: signature() };
  for (const [k, v] of Object.entries(env)) { saved[k] = process.env[k]; process.env[k] = v; } // the app is launched with process.env
});
base.afterAll(() => { for (const [k, v] of Object.entries(saved)) { if (v === undefined) delete process.env[k]; else process.env[k] = v; } });

/** The project turns the Monitor on in its koy.yaml (committed), with every fix waiting for your approval. */
const test = base.extend<{ workspace: string }>({
  workspace: async ({ workspace }, use) => {
    fs.writeFileSync(path.join(workspace, 'koy.yaml'), 'monitor:\n  enabled: true\n  koy: true\n  autoFix: true\n  autoMerge: false\n');
    execFileSync('git', ['add', 'koy.yaml'], { cwd: workspace }); execFileSync('git', ['commit', '-q', '-m', 'Monitor on'], { cwd: workspace });
    await use(workspace);
  },
});

/** The app's own API (for this window's project), for checks the UI shows only in part. */
const api = (page: Page, workspace: string) => {
  let pid = '';
  return async (url: string) => {
    const g = await page.evaluate(() => (window as unknown as { koy: { gatewayUrl: string; token: string } }).koy);
    const req = (u: string, init: RequestInit = {}) => fetch(`${g.gatewayUrl}/api/v1${u}`, { ...init, headers: { authorization: `Bearer ${g.token}`, 'content-type': 'application/json', ...(pid ? { 'x-koy-project-id': pid } : {}) } }).then((r) => r.json() as Promise<any>);
    pid ||= (await req('/projects/open', { method: 'POST', body: JSON.stringify({ path: workspace }) })).project.id; // already open: just its id
    return req(url);
  };
};
// The stub model stops answering a goal with this in it (STUB_BROKEN in apps/backend/src/services/stub.ts).
const BROKEN = '[stub: model breaks]';

test('a task fails → the Monitor opens an incident → you approve the fix → the incident closes and the run goes on', async ({ page, workspace }) => {
  const git = (...a: string[]) => execFileSync('git', a, { cwd: workspace, encoding: 'utf8' });
  const call = (_: Page, url: string) => get(url); const get = api(page, workspace);
  // With the Monitor on, the Monitor and the Incident Manager are on AIOps' team from the start.
  await rail(page, 'Manage Agents');
  await expect(page.locator('.roster-subs', { hasText: 'Monitor' })).toBeVisible();
  await expect(page.locator('.roster-subs', { hasText: 'Incident Manager' })).toBeVisible();

  // 1. A task fails: its model stops answering (KOY retries it, after the Orchestrator looks into why).
  const box = page.getByLabel('Chat message');
  await box.fill(`/task --agent implement Add a CSV export ${BROKEN}`);
  await box.press('Enter');

  // 2. The Monitor opens an incident and hands it to the Troubleshooter.
  await page.locator('.roster-name', { hasText: /^Monitor$/ }).click();
  const incident = page.locator('.row:not(.click)', { hasText: 'implement task failed: The model did not return valid actions' }); // (not the Monitor's task rows)
  await expect(incident.locator('.badge', { hasText: 'fixing' })).toBeVisible({ timeout: 60_000 });
  const id = (await call(page, '/monitor')).incidents[0].id as string;

  // 3. The Incident Manager's triage and Explore's findings go in by themselves; the fix waits for you in Source Control.
  await expect.poll(async () => (await call(page, '/loops'))[0]?.steps.find((s: any) => s.id === 'repair')?.status, { timeout: 90_000 }).toBe('waiting');
  await expect.poll(() => git('ls-files', 'docs/incidents').trim()).not.toBe('');
  expect((await call(page, '/monitor')).incidents[0]).toMatchObject({ id, status: 'fixing', fixCommit: null });
  await rail(page, 'Source Control');
  await page.getByRole('button', { name: /Approve & commit/ }).click();
  await expect(page.getByText('Approved & committed')).toBeVisible();
  const fix = git('log', '-1', '--format=%H').trim();

  // 4. Quality re-checks the committed fix; it passes, so the incident is resolved (Quality's tests wait for you).
  await rail(page, 'Manage Agents');
  await page.locator('.roster-name', { hasText: /^Monitor$/ }).click();
  await expect(incident.locator('.badge', { hasText: 'resolved' })).toBeVisible({ timeout: 90_000 });
  await expect(incident).toContainText(`fixed in ${fix.slice(0, 7)}`);
  await expect(incident.getByRole('button', { name: 'Fix' })).toHaveCount(0); // nothing left to fix

  // 5. The run goes on: you approve Quality's tests, the Incident Manager writes the post-mortem, the report is made.
  await rail(page, 'Source Control');
  await page.getByRole('button', { name: /Approve & commit/ }).click();
  await expect.poll(async () => (await call(page, '/loops'))[0]?.status, { timeout: 90_000 }).toBe('done');
  const [run, ...others] = await call(page, '/loops');
  expect(run.steps.map((s: any) => [s.id, s.status])).toEqual([
    ['collect', 'done'], ['triage', 'done'], ['locate', 'done'], ['repair', 'done'], ['verify', 'done'], ['postmortem', 'done'], ['report', 'done']]);
  // One fix only: the failed task's retries (work from before the fix) were counted, not fixed again.
  expect(others).toHaveLength(0);
  expect((await call(page, '/monitor')).incidents[0]).toMatchObject({ id, status: 'resolved', fixCommit: fix });
});
