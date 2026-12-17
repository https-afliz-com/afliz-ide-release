import { test as base, expect, type Page } from '@playwright/test';
import { launch, type KoyApp } from './koy';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
// @ts-expect-error — plain ESM helper shared with scripts/sandbox.mjs
import { createWorkspace } from '../scripts/fixture.mjs';

/** Each test gets a fresh sandbox: its own data dir and a new copy of the stub Git workspace. */
export const test = base.extend<{ app: KoyApp; page: Page; workspace: string }>({
  workspace: async ({}, use) => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'koy-e2e-'));
    await use(createWorkspace(path.join(dir, 'workspace')));
    fs.rmSync(dir, { recursive: true, force: true });
  },
  app: async ({ workspace }, use) => {
    const app = await launch({ env: { KOY_ENV: 'sandbox', KOY_DATA_DIR: path.join(path.dirname(workspace), 'data'), KOY_OPEN: workspace } });
    await use(app);
    await app.close(); // force-kills the gateway if it doesn't stop within 10 s
  },
  page: async ({ app }, use) => {
    const page = await app.firstWindow();
    await page.waitForLoadState('domcontentloaded');
    // A brand-new folder asks for Workspace Trust; the first-run usage prompt comes after it, then the device check.
    await page.getByRole('button', { name: 'Trust & continue' }).click();
    await page.getByRole('button', { name: 'Skip tour' }).click(); // the welcome tour → its usage-sharing choice
    await page.getByRole('button', { name: 'No thanks' }).click();
    await page.locator('.dialog', { hasText: 'Set up KOY IDE 2 for this computer' }).getByRole('button', { name: 'Skip for now' }).click();
    await expect(page.locator('.dialog')).toHaveCount(0);
    await use(page);
  },
});
export { expect };

/** A rail destination; Connections are in Settings → Connections now. */
export const rail = async (page: Page, name: 'Explorer' | 'Source Control' | 'Manage Agents' | 'Tasks' | 'Connections') => {
  if (name !== 'Connections') return page.locator(`.rail-btn[aria-label="${name}"]`).click();
  await page.getByRole('button', { name: 'Settings' }).first().click();
  await page.locator('.settings-nav-item', { hasText: 'Connections' }).click();
};
