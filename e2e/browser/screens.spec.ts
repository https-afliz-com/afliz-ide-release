/**
 * The main screens in a plain browser (Chromium, Firefox, WebKit) on the sandbox gateway: Explorer + editor, chat,
 * Tasks, Source Control, Manage Agents and Settings. Same stub data and flows as the Electron suite, no Electron.
 */
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { test, expect, rail } from './fixtures';

test('Explorer: create a file, edit it in the editor, save — it is on disk', async ({ app: page, workspace }) => {
  await page.locator('.panel-title [aria-label="New file"]').click();
  await page.keyboard.type('notes/todo.md');
  await page.keyboard.press('Enter');
  await expect(page.locator('.etab', { hasText: 'todo.md' })).toBeVisible();
  await page.locator('.monaco-editor .view-lines').click();
  await page.keyboard.type('- works in every engine');
  // Ctrl+S on Windows/Linux, Cmd+S on macOS — what the app maps for this browser.
  // Monaco may still be applying the typed text when the first press lands: press again until the save happens.
  await expect(async () => {
    await page.keyboard.press(process.platform === 'darwin' ? 'Meta+s' : 'Control+s');
    await expect(page.locator('.toast', { hasText: 'Saved' })).toBeVisible({ timeout: 2_000 });
  }).toPass({ timeout: 15_000 });
  await expect.poll(() => fs.readFileSync(path.join(workspace, 'notes/todo.md'), 'utf8')).toContain('works in every engine');
  // An existing file opens with its content.
  await page.locator('.row', { hasText: /^src/ }).first().click();
  await page.locator('.row', { hasText: 'math.js' }).first().click();
  await expect(page.locator('.monaco-editor .view-lines')).toContainText('return a + b');
});

test('chat: a command runs and the reply streams in; a new session keeps the old one', async ({ app: page }) => {
  const box = page.getByLabel('Chat message');
  await box.fill('/git status'); await box.press('Enter');
  await expect(page.locator('.msg.agent:not(.streaming)').last()).toContainText('On main');
  await box.fill('hello there'); await box.press('Enter');
  await expect(page.locator('.msg.agent:not(.streaming)').last()).toContainText('stub reply');
  await page.getByRole('button', { name: 'New session' }).click();
  await expect(page.locator('.stab')).toHaveCount(2);
  await expect(page.getByText('What are we building?')).toBeVisible();
});

test('Tasks → Source Control: a task runs on the stub model, you approve and commit it', async ({ app: page, workspace }) => {
  await rail(page, 'Tasks');
  await page.getByRole('button', { name: 'New task' }).click();
  await page.locator('#g').fill('Document the math module');
  await page.locator('#ac').fill('A notes file exists');
  await page.getByRole('button', { name: 'Launch task' }).click();
  await expect(page.locator('.badge', { hasText: 'awaiting-approval' }).first()).toBeVisible({ timeout: 30_000 });
  await rail(page, 'Source Control');
  await page.getByRole('button', { name: /Approve & commit/ }).click();
  await expect(page.getByText('Approved & committed')).toBeVisible();
  await rail(page, 'Tasks');
  await expect(page.locator('.badge', { hasText: /^done$/ }).first()).toBeVisible();
  expect(execFileSync('git', ['log', '--oneline', '-1'], { cwd: workspace, encoding: 'utf8' })).toMatch(/Document the math module \(KOY t-\d+\)/);
});

test('Manage Agents shows the team; Settings opens its groups and Connections', async ({ app: page }) => {
  await rail(page, 'Manage Agents');
  for (const name of ['Orchestrator', 'Explore', 'Implement', 'Quality']) await expect(page.locator('.card strong', { hasText: new RegExp(`^${name}$`) }).first()).toBeVisible();
  await expect(page.locator('.agent-map')).toBeVisible();
  await page.getByRole('button', { name: 'Settings' }).first().click();
  const settings = page.locator('.dialog');
  await expect(settings).toContainText('KOY IDE 2');
  await page.locator('.settings-nav-item', { hasText: 'Connections' }).click();
  await expect(page.locator('.settings-connections .panel-sub', { hasText: 'Local LLM' })).toBeVisible();
  await page.locator('.settings-nav-item', { hasText: 'Billing' }).click();
  await expect(settings).toContainText('Payments are handled by Paddle');
});

test('Explorer: an image opens in the viewer (not as text), and a binary file shows a note', async ({ app: page, workspace }) => {
  // A 48×48 checkered PNG with transparency, and a binary file that isn't an image.
  fs.writeFileSync(path.join(workspace, 'logo.png'), Buffer.from('iVBORw0KGgoAAAANSUhEUgAAADAAAAAwCAYAAABXAvmHAAAAUUlEQVR42u3YsQkAMAgEwJ/E/UfJVskMEqw8wVa4/86cqtvZNGf6fgAAAAAAAAAAPgAaAwAAAAAAANgMkCgAAAAAAACAv5DGAAAAAAAAAFYCHo5cDgjUeA6fAAAAAElFTkSuQmCC', 'base64'));
  fs.writeFileSync(path.join(workspace, 'data.bin'), Buffer.from([0, 1, 2, 255, 0, 7]));
  await expect(page.locator('.row', { hasText: 'logo.png' }).first()).toBeVisible({ timeout: 15_000 });
  await page.locator('.row', { hasText: 'logo.png' }).first().click();
  const img = page.locator('.img-view img');
  await expect(img).toBeVisible();
  await expect.poll(() => img.evaluate((i: HTMLImageElement) => i.naturalWidth)).toBe(48);
  await expect(page.getByText('48 × 48')).toBeVisible();
  await expect(page.locator('.monaco-editor')).toHaveCount(0);
  await page.getByRole('button', { name: 'Actual size' }).click();
  await expect(page.locator('.img-view')).not.toHaveClass(/\bfit\b/);
  await page.locator('.row', { hasText: 'data.bin' }).first().click();
  await expect(page.getByText(/is a binary file/)).toBeVisible();
  // Nothing was written over the image.
  expect(fs.readFileSync(path.join(workspace, 'logo.png')).subarray(1, 4).toString()).toBe('PNG');
});
