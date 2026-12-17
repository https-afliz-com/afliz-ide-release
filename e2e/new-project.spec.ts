/**
 * Chat with no folder open: describe a new project → KOY creates its folder (Git + README), opens it, and the
 * Orchestrator gets the request — numbered requirements become a plan.
 */
import { test, expect } from '@playwright/test';
import { launch } from './koy';
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

test('start a new project from chat, with no folder open', async () => {
  const box = fs.mkdtempSync(path.join(os.tmpdir(), 'koy-e2e-new-'));
  const projects = path.join(box, 'projects');
  const app = await launch({ env: { KOY_ENV: 'sandbox', KOY_DATA_DIR: path.join(box, 'data') } });
  try {
    const page = await app.firstWindow(); await page.waitForLoadState('domcontentloaded');
    // First run: usage prompt and device check (no folder, so no Workspace Trust yet).
    await page.getByRole('button', { name: 'Skip tour' }).click(); // the welcome tour → its usage-sharing choice
    await page.getByRole('button', { name: 'No thanks' }).click();
    await page.locator('.dialog', { hasText: 'Set up KOY IDE 2 for this computer' }).getByRole('button', { name: 'Skip for now' }).click();
    await page.evaluate(async (dir) => { const k = (window as any).koy; await fetch(`${k.gatewayUrl}/api/v1/settings`, { method: 'PATCH', headers: { authorization: `Bearer ${k.token}`, 'content-type': 'application/json' }, body: JSON.stringify({ projectsDir: dir }) }); }, projects);
    await page.reload(); await page.waitForLoadState('domcontentloaded');

    // Manage Agents works with no folder open: the default roster.
    await page.locator('.rail-btn[aria-label="Manage Agents"]').click();
    await expect(page.getByText(/No folder open — these are the defaults/)).toBeVisible();
    for (const name of ['Orchestrator', 'Explore', 'Implement', 'Troubleshooter', 'Quality', 'AIOps']) await expect(page.locator('.card strong', { hasText: new RegExp(`^${name}$`) }).first()).toBeVisible();
    await page.locator('.rail-btn[aria-label="Explorer"]').click();

    await expect(page.getByText('What do you want to build?')).toBeVisible();
    await page.getByLabel('Describe a new project').fill('Build a counter library: 1. create a Counter class in src/counter.js 2. add tests for the Counter');
    await page.getByRole('button', { name: 'Start new project' }).click();
    await page.getByRole('button', { name: 'Trust & continue' }).click();

    // The folder exists, with Git, a README holding the request, and a first commit.
    const dir = path.join(projects, 'counter-library');
    await expect.poll(() => fs.existsSync(path.join(dir, 'README.md'))).toBe(true);
    expect(fs.readFileSync(path.join(dir, 'README.md'), 'utf8')).toContain('1. create a Counter class in src/counter.js');
    expect(execFileSync('git', ['log', '--oneline'], { cwd: dir, encoding: 'utf8' })).toMatch(/Start Counter Library/);

    // The request went to the new project's chat; its numbered requirements are offered as a plan.
    await expect(page.locator('.msg.user', { hasText: 'Build a counter library' })).toBeVisible();
    await expect(page.locator('.suggest button', { hasText: /Run plan \(2 / })).toBeVisible({ timeout: 30_000 });
    await expect(page.getByText('counter-library', { exact: true }).first()).toBeVisible();
  } finally {
    await app.close().catch(() => {});
    fs.rmSync(box, { recursive: true, force: true });
  }
});
