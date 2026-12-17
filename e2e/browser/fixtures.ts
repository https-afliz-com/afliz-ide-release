import { test as base, expect, type Page } from '@playwright/test';
import fs from 'node:fs';
import path from 'node:path';
// @ts-expect-error — plain ESM helpers shared with scripts/
import { createWorkspace } from '../../scripts/fixture.mjs';
// @ts-expect-error — plain ESM helper
import { WEB_E2E_DIR } from '../../scripts/web-e2e-paths.mjs';

let n = 0;
/** Click a first-run dialog's button if that dialog is up (only the very first page load of a run shows them). */
async function dismiss(page: Page, name: string) {
  const b = page.getByRole('button', { name, exact: true });
  if (await b.isVisible().catch(() => false)) await b.click();
}

/**
 * Each test: a fresh browser context (the engine under test) and a new copy of the stub Git workspace, opened the way
 * the web app opens folders — File → Open folder… asks for the path in the app.
 */
export const test = base.extend<{ workspace: string; app: Page }>({
  workspace: async ({}, use, info) => {
    const dir = path.join(WEB_E2E_DIR, `ws-${info.project.name}-${process.pid}-${++n}`);
    await use(createWorkspace(dir));
    // The gateway stays up between tests. On Windows the folder can stay locked for a moment after a short test (EPERM),
    // and rmSync's own maxRetries doesn't retry that.
    for (let tries = 0; ; tries++) {
      try { fs.rmSync(dir, { recursive: true, force: true }); break; }
      catch (e) { if (tries === 50) throw e; await new Promise((r) => setTimeout(r, 100)); }
    }
  },
  app: async ({ page, workspace }, use) => {
    const errors: string[] = [];
    page.on('pageerror', (e) => errors.push(e.message));
    await page.goto('/');
    await expect(page.locator('.brand')).toHaveText('KOY IDE 2');
    // First run on this gateway: the welcome tour → its usage choice → the device check (a fresh data folder each run).
    for (let i = 0; i < 3; i++) {
      await page.waitForTimeout(300);
      await dismiss(page, 'Skip tour'); await dismiss(page, 'No thanks');
      const device = page.locator('.dialog', { hasText: 'Set up KOY IDE 2 for this computer' });
      if (await device.isVisible().catch(() => false)) await device.getByRole('button', { name: 'Skip for now' }).click();
    }
    await expect(page.locator('.dialog')).toHaveCount(0);
    await page.locator('.rail-btn[aria-label="Explorer"]').click();
    await page.getByRole('button', { name: 'Open folder…' }).first().click();
    const ask = page.locator('.dialog', { hasText: 'Open folder' });
    await ask.locator('input').fill(workspace);
    await ask.locator('input').press('Enter');
    await page.getByRole('button', { name: 'Trust & continue' }).click();
    await expect(page.locator('.dialog')).toHaveCount(0);
    await expect(page.locator('.row', { hasText: 'README.md' }).first()).toBeVisible();
    await use(page);
    expect(errors, 'uncaught errors in the page').toEqual([]);
  },
});
export { expect };

export const rail = async (page: Page, name: 'Explorer' | 'Source Control' | 'Manage Agents' | 'Tasks') => page.locator(`.rail-btn[aria-label="${name}"]`).click();
