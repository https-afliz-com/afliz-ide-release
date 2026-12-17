import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { test, expect, rail } from './fixtures';

const mod = process.platform === 'darwin' ? 'Meta' : 'Control';

test('runs in the sandbox, never on real data', async ({ page }) => {
  await expect(page.getByText('SANDBOX · stub data')).toBeVisible();
});

test('Explorer: new file / folder, edit + save, rename and delete — all in-app (the desktop web view has no window.prompt)', async ({ page, workspace }) => {
  // The editor bundle is loaded on demand, not at startup.
  expect(await page.evaluate(() => !!document.querySelector('.monaco-editor'))).toBe(false);
  await page.locator('.panel-title [aria-label="New file"]').click();
  await page.keyboard.type('notes/todo.md');
  await page.keyboard.press('Enter');
  await expect(page.locator('.etab', { hasText: 'todo.md' })).toBeVisible();

  await page.locator('.monaco-editor .view-lines').click();
  await page.keyboard.type('- ship the sandbox');
  await page.keyboard.press(`${mod}+s`);
  // Toasts sit in the bottom-left corner.
  const toast = page.locator('.toast', { hasText: 'Saved' });
  await expect(toast).toBeVisible();
  const box = (await toast.boundingBox())!; const vw = page.viewportSize()?.width ?? await page.evaluate(() => window.innerWidth);
  expect(box.x).toBeLessThan(vw / 3);
  await expect.poll(() => fs.readFileSync(path.join(workspace, 'notes/todo.md'), 'utf8')).toContain('ship the sandbox');

  // Rename pre-selects just the name: typing replaces "todo" and keeps folder + extension.
  await page.locator('.row', { hasText: 'todo.md' }).hover();
  await page.getByRole('button', { name: 'Rename todo.md' }).click();
  await page.keyboard.type('done');
  await page.keyboard.press('Enter');
  await expect(page.locator('.etab', { hasText: 'done.md' })).toBeVisible();
  expect(fs.existsSync(path.join(workspace, 'notes/done.md'))).toBe(true);

  await page.locator('.row', { hasText: /^notes/ }).first().hover();
  await page.getByRole('button', { name: 'Delete notes' }).click();
  await page.locator('.dialog').getByRole('button', { name: 'Delete' }).click();
  await expect(page.locator('.etab')).toHaveCount(0);
  expect(fs.existsSync(path.join(workspace, 'notes'))).toBe(false);
});

test('agent task end-to-end: compose → real runner (stub model) → review → commit → done', async ({ page, workspace }) => {
  await rail(page, 'Tasks');
  await page.getByRole('button', { name: 'New task' }).click();
  // Typing must stay in the fields (the dialog used to steal focus after the first key).
  await page.locator('#g').click();
  await page.keyboard.type('Document the math module');
  await page.locator('#ac').click();
  await page.keyboard.type('A notes file exists');
  await expect(page.locator('#g')).toHaveValue('Document the math module');
  await expect(page.locator('#ac')).toHaveValue('A notes file exists');
  await page.getByRole('button', { name: 'Launch task' }).click();

  await expect(page.locator('.badge', { hasText: 'awaiting-approval' }).first()).toBeVisible();
  await page.getByRole('tab', { name: 'Activity' }).click().catch(() => page.getByText('Activity').click());
  await expect(page.getByText(/Agent loop started/)).toBeVisible();

  await rail(page, 'Source Control');
  await page.getByRole('button', { name: /Approve & commit/ }).click();
  await expect(page.getByText('Approved & committed')).toBeVisible();

  // Committing the change was the review the task waited for: it's done, with no second "Approve" on the task.
  await rail(page, 'Tasks');
  await expect(page.locator('.badge', { hasText: /^done$/ }).first()).toBeVisible();
  await expect(page.getByRole('button', { name: 'Approve', exact: true })).toHaveCount(0);

  const log = execFileSync('git', ['log', '--oneline', '-1'], { cwd: workspace, encoding: 'utf8' });
  expect(log).toMatch(/Document the math module \(KOY t-\d+\)/);
  const out = fs.readdirSync(path.join(workspace, 'src/agent-output'));
  expect(out.length).toBe(1);
});

test('Apps list only shows the shell integration for this OS', async ({ page }) => {
  await rail(page, 'Connections');
  await page.locator('.settings-connections').getByRole('button', { name: 'App connectors', exact: true }).click();
  const own = process.platform === 'win32' ? 'PowerShell' : 'Terminal'; const other = process.platform === 'win32' ? 'Terminal' : 'PowerShell';
  await expect(page.locator('.row', { hasText: own })).toBeVisible();
  await expect(page.locator('.row', { hasText: other })).toHaveCount(0);
});

test('Model keys includes the Local LLM section', async ({ page }) => {
  await rail(page, 'Connections');
  await expect(page.locator('.settings-connections .panel-sub', { hasText: 'Local LLM' })).toBeVisible();
  await page.getByRole('button', { name: 'Manage models' }).click();
  await expect(page.getByRole('heading', { name: /Local models · Ollama/ })).toBeVisible();
});

test('named KOY IDE 2; the device check recommends a setup and applies it', async ({ page }) => {
  expect(await page.title()).toBe('KOY IDE 2');
  await expect(page.locator('.brand')).toHaveText('KOY IDE 2');
  await page.getByRole('button', { name: 'Settings' }).click();
  await page.getByRole('button', { name: 'Check this computer…' }).click();
  const d = page.locator('.dialog', { hasText: 'Set up KOY IDE 2 for this computer' });
  const specs = d.getByLabel('This computer');
  for (const k of ['Processor', 'Memory', 'Graphics', 'Storage']) await expect(specs.getByText(k, { exact: true })).toBeVisible();
  await expect(specs.getByText(/\d+ cores/)).toBeVisible();
  await expect(d.getByText(/^Recommended: /)).toBeVisible();
  // Never download a real model from a test.
  const dl = d.getByRole('checkbox');
  if (await dl.count() && await dl.isEnabled() && await dl.isChecked()) await dl.uncheck();
  await d.locator('#ds-run').selectOption('3');
  await d.getByRole('button', { name: 'Apply', exact: true }).click();
  await expect(page.locator('.toast', { hasText: 'set up for this computer' })).toBeVisible();
  await page.getByRole('button', { name: 'Settings' }).click();
  await expect(page.locator('#mlr')).toHaveValue('3');
});

test('DeepSeek is offered as a model provider', async ({ page }) => {
  await rail(page, 'Connections');
  await page.getByRole('button', { name: 'Add provider' }).click();
  await page.locator('.dialog select').first().selectOption({ label: 'DeepSeek' });
  await expect(page.locator('.dialog')).toContainText('platform.deepseek.com');
});

test('version and changelog: Settings shows the version and update status, Help → What\'s New shows the changelog', async ({ app, page }) => {
  const version = JSON.parse(fs.readFileSync(path.join(__dirname, '..', 'package.json'), 'utf8')).version;
  await page.getByRole('button', { name: 'Settings' }).click();
  const d = page.locator('.dialog');
  await expect(d).toContainText(`KOY IDE 2 (v${version})`);
  await expect(d).toContainText('Updates are checked in installed builds only'); // never checks outside a packaged build
  await expect(d).toContainText('Downloads:');
  await d.getByRole('button', { name: "What's new" }).click();
  await expect(page.locator('.dialog')).toContainText("What's New in KOY IDE 2");
  await expect(page.locator('.dialog h3', { hasText: version }).first()).toBeVisible();
  await page.keyboard.press('Escape');
  // The native/in-window Help menu forwards the same command.
  await app.menu('whats-new');
  await expect(page.locator('.dialog')).toContainText("What's New in KOY IDE 2");
});

test('a new chat opens straight away, and the old one keeps its messages', async ({ page }) => {
  const box = page.getByLabel('Chat message');
  await box.fill('/git status'); await box.press('Enter');
  await expect(page.locator('.msg.agent:not(.streaming)').last()).toContainText('main');
  await expect(page.locator('.stab')).toHaveCount(1);
  await page.getByRole('button', { name: 'New session' }).click();
  await expect(page.locator('.stab')).toHaveCount(2);
  await expect(page.locator('.stab.active')).toContainText('New chat');
  await expect(page.getByText('What are we building?')).toBeVisible(); // the new, empty session is the one shown
  await box.fill('/git branch'); await box.press('Enter');
  await expect(page.locator('.stab.active')).toContainText('/git branch');
  await page.locator('.stab', { hasText: '/git status' }).click();
  await expect(page.locator('.msg.user')).toHaveText(['/git status']);
});

test('Tasks: 20 tasks saved on this device, filtered by status, agent and text', async ({ page, workspace }) => {
  // Create 20 tasks through the gateway the window uses (drafts, so no agent runs).
  const roles = ['implement', 'implement', 'implement', 'implement', 'implement', 'implement', 'implement', 'implement', 'verify', 'verify', 'verify', 'verify', 'review', 'review', 'review', 'explore', 'explore', 'explore', 'plan', 'plan'];
  await page.evaluate(async ({ rs, ws }) => {
    const k = (window as any).koy; const h = { authorization: `Bearer ${k.token}`, 'content-type': 'application/json' };
    const pid = (await (await fetch(`${k.gatewayUrl}/api/v1/projects/open`, { method: 'POST', headers: h, body: JSON.stringify({ path: ws }) })).json()).project.id;
    for (const [i, role] of (rs as string[]).entries()) {
      await fetch(`${k.gatewayUrl}/api/v1/tasks`, { method: 'POST', headers: { ...h, 'x-koy-project-id': pid }, body: JSON.stringify({ goal: `${role === 'implement' ? 'Build' : 'Check'} part ${i + 1}${i % 5 === 0 ? ' of the parser' : ''}`, role, draft: true }) });
    }
  }, { rs: roles, ws: workspace });
  await rail(page, 'Tasks');
  await expect(page.getByText('20 tasks · saved on this device')).toBeVisible();
  await expect(page.locator('.task-filter .pill', { hasText: 'Drafts' })).toContainText('20');
  await page.getByLabel('Filter by agent').selectOption('quality'); // Verify and Review tasks are Quality's now
  await expect(page.getByText('7 of 20 tasks')).toBeVisible();
  await page.getByLabel('Filter by agent').selectOption('');
  await page.getByLabel('Search tasks').fill('parser');
  await expect(page.getByText('4 of 20 tasks')).toBeVisible();
  await page.locator('.task-filter .pill', { hasText: 'Done' }).click();
  await expect(page.getByText('No tasks match this filter.')).toBeVisible();
  await page.getByRole('button', { name: 'Clear filter' }).click();
  await expect(page.getByText('20 tasks · saved on this device')).toBeVisible();
  await expect(page.locator('.row.click', { hasText: 't-20' }).first()).toBeVisible(); // newest first
});

test('with the Afliz developer signature but no account, Sign in and billing are still there', async ({ page }) => {
  await page.getByRole('button', { name: 'Settings' }).first().click();
  await page.locator('.settings-nav-item', { hasText: 'Billing' }).click();
  const billing = page.locator('.dialog');
  await expect(billing).toContainText('Payments are handled by Paddle');
  test.skip(!(await billing.textContent())?.includes('Afliz developer'), 'this computer has no developer signature');
  await expect(billing).toContainText('The plan above is your real account');
  await expect(billing.getByRole('button', { name: 'Upgrade to Pro' })).toBeVisible();
  await expect(billing.getByRole('button', { name: 'Sign in', exact: true })).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(page.locator('.signin-btn')).toHaveText('Sign in');
});

test('API keys are entered in the terminal, never in the app', async ({ page }) => {
  await rail(page, 'Connections');
  await page.locator('.settings-connections').getByRole('button', { name: 'Add provider' }).click();
  await page.locator('.dialog select').first().selectOption({ label: 'DeepSeek' });
  await expect(page.locator('.dialog input[type="password"]')).toHaveCount(0);
  await page.getByRole('button', { name: 'Add & set key in terminal' }).click();
  // KOY's terminal opens with the command running; it asks for the key without showing it.
  const rows = page.locator('.terminals .term-view:visible .xterm-rows');
  await expect(rows).toContainText('afliz secret set provider:deepseek', { timeout: 15_000 });
  await expect(rows).toContainText('input hidden', { timeout: 30_000 });
  await page.locator('.terminals .term-view:visible').click();
  await page.keyboard.type('sk-e2e-test-key-0000000000');
  await page.keyboard.press('Enter');
  await expect(rows).toContainText('key saved in the keychain', { timeout: 30_000 });
  await expect(rows).not.toContainText('sk-e2e-test-key');
});

test('focus mode: monochrome, only the work on screen, quiet — Cmd/Ctrl+Shift+F, the View menu or Exit focus', async ({ app, page }) => {
  const shell = page.locator('.app');
  await expect(page.locator('.rail')).toBeVisible();
  await page.keyboard.press('ControlOrMeta+Shift+F');
  await expect(shell).toHaveClass(/\bfocus\b/);
  expect(await shell.evaluate((el) => getComputedStyle(el).filter)).toBe('grayscale(1)');
  // Only the work: no rail, side panel, status bar, search, account, terminal or notifications.
  for (const sel of ['.rail', 'aside.panel', '.statusbar', '[aria-label="Terminals"]', '[aria-label="Settings"]']) await expect(page.locator(sel), sel).toHaveCount(0);
  await expect(page.locator('section.chat, .chat-collapsed')).toHaveCount(1);
  // Files still open from the search bar (Cmd/Ctrl+K), which focus mode keeps.
  await expect(page.locator('.empty', { hasText: /Open a file with (⌘K|Ctrl\+K)/ })).toBeVisible();
  await page.keyboard.press('ControlOrMeta+k'); await page.keyboard.type('math');
  await page.locator('.dd-item, [role="option"]', { hasText: 'src/math.js' }).first().click();
  await expect(page.locator('.app')).toHaveClass(/\bfocus\b/);
  await expect(page.getByText('return a + b;')).toBeVisible();
  // Quiet: an info toast (Help → Check for updates answers with one) doesn't show; outside focus mode it does.
  await app.menu('check-updates');
  await page.waitForTimeout(500);
  await expect(page.locator('.toast')).toHaveCount(0);
  // Remembered on this device.
  await page.reload();
  await expect(page.locator('.app')).toHaveClass(/\bfocus\b/);
  // Out: the Exit focus button, and back in through the View menu (the desktop shell sends 'focus').
  await page.getByRole('button', { name: 'Exit focus mode' }).click();
  await expect(page.locator('.app')).not.toHaveClass(/\bfocus\b/);
  await expect(page.locator('.rail')).toBeVisible(); await expect(page.locator('.statusbar')).toBeVisible();
  await app.menu('check-updates');
  await expect(page.locator('.toast.info')).toHaveCount(1);
  await app.menu('focus');
  await expect(page.locator('.app')).toHaveClass(/\bfocus\b/);
  await page.keyboard.press('ControlOrMeta+Shift+F');
  await expect(page.locator('.app')).not.toHaveClass(/\bfocus\b/);
});
