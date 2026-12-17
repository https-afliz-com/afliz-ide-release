/**
 * Every chat command, end to end through the chat box of the desktop app (sandbox: stub model + sandbox mailbox).
 * Commands invoke the same services as the UI, so confirmations, Workspace Trust, the tool gateway and app
 * permissions all apply — this walks each of them as a user would.
 */
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import type { Page } from '@playwright/test';
import { test, expect, rail } from './fixtures';

/** Send one chat line and return the reply it produced. */
async function say(page: Page, text: string, timeout = 30_000): Promise<string> {
  // The reply to THIS message: the first finished agent message after our own (tasks may post updates meanwhile).
  const reply = () => page.evaluate((t) => {
    const msgs = [...document.querySelectorAll('.chat-body .msg')];
    // Mentions render as file chips (no @), and whitespace may wrap: compare normalized text.
    const norm = (x: string) => x.replace(/@/g, '').replace(/\s+/g, ' ').trim();
    let i = -1; msgs.forEach((m, k) => { if (m.classList.contains('user') && norm((m as HTMLElement).innerText) === norm(t)) i = k; });
    // Skip task updates KOY posts on its own while we wait ("t-3 is ready for review", "✓ t-3 is done" …).
    const update = (m: Element) => /^(?:[✓✕⏸]\s*)?t-\d+ (?:is ready for review|is done|finished|failed|paused|recovery-required)/.test((m as HTMLElement).innerText.trim());
    const next = i >= 0 ? msgs.slice(i + 1).find((m) => m.classList.contains('agent') && !m.classList.contains('streaming') && !update(m)) : undefined;
    return next ? (next as HTMLElement).innerText.replace(/\s+/g, ' ').trim() : null;
  }, text.trim());
  await page.getByLabel('Chat message').fill(text);
  await page.getByLabel('Chat message').press('Enter');
  await expect.poll(reply, { timeout }).not.toBeNull();
  const r = (await reply())!;
  return r;
}
const dialog = (page: Page) => page.locator('.dialog');

test('create a small function from chat: / menu, @ file picker, review in chat, apply, see the change in the editor', async ({ page, workspace }) => {
  test.setTimeout(120_000);
  const box = page.getByLabel('Chat message');
  // "/" opens the command menu (like Copilot Chat); keyboard picks /task.
  await box.click(); await box.press('/');
  await expect(page.locator('.suggest-menu')).toBeVisible();
  await expect(page.locator('.suggest-item', { hasText: '/git' })).toBeVisible();
  await box.pressSequentially('ta');
  await expect(page.locator('.suggest-item')).toHaveCount(1);
  await box.press('Tab');
  await expect(box).toHaveValue('/task ');
  // "@" opens the file picker; Tab inserts the mention.
  await box.pressSequentially('add a multiply(a, b) function to @math');
  await expect(page.locator('.suggest-item', { hasText: 'src/math.js' })).toBeVisible();
  await box.press('Tab');
  await expect(box).toHaveValue('/task add a multiply(a, b) function to @src/math.js ');
  await box.press('Enter');

  const replies = page.locator('.msg.agent:not(.streaming)');
  await expect(replies.last()).toContainText(/Created t-\d+/);
  await expect(replies.last()).toContainText('Scope: src/math.js');
  // The task reports back into this chat with its diff and one-click actions.
  await expect(replies.last()).toContainText(/t-\d+ is ready for review/, { timeout: 30_000 });
  await expect(replies.last().locator('.code-block')).toContainText('+// KOY stub change: add a multiply(a, b) function to src/math.js');
  await replies.last().getByRole('button', { name: 'Apply & commit' }).click();
  await expect(replies.last()).toContainText(/Applied and committed [0-9a-f]{7}/);
  // The change is in the project: committed, and open in the editor.
  await expect(page.locator('.etab', { hasText: 'math.js' })).toBeVisible();
  await expect(page.locator('.monaco-editor .view-lines')).toContainText('KOY stub change');
  expect(execFileSync('git', ['log', '-1', '--pretty=%s'], { cwd: workspace, encoding: 'utf8' })).toMatch(/add a multiply\(a, b\) function to src\/math\.js \(KOY t-\d+\)/);
  // Mentions render as file chips that open the file.
  await page.locator('.msg.user .file-chip', { hasText: 'src/math.js' }).first().click();
  await expect(page.locator('.etab.active', { hasText: 'math.js' })).toBeVisible();
  // Old habit: "@task …" now nudges to the slash form.
  expect(await say(page, '@task list')).toContain('Commands start with / now');
  await page.locator('.msg.agent').last().getByRole('button', { name: /Run \/task list/ }).click();
  await expect(replies.last()).toContainText('add a multiply(a, b) function');
});

test('all chat commands work end to end (Auto model, tasks, git, run, plugins, providers, policy, feedback, mail)', async ({ page, workspace }) => {
  test.setTimeout(180_000);
  const git = (...a: string[]) => execFileSync('git', a, { cwd: workspace, encoding: 'utf8' });

  // Free text → KOY AI Router (the default model mode) picks the model (no picker in chat, and no "Routing: profiles"
  // link, which only shows under "Choose models myself") and the reply says which one answered.
  await expect(page.locator('.chat-head .route-line')).toHaveText('KOY AI Router');
  await expect(page.getByRole('button', { name: 'Routing: profiles' })).toHaveCount(0);
  expect(await say(page, 'hello there')).toContain('stub reply');
  await expect(page.locator('.msg.agent .msg-model').last()).toHaveText(/^via KOY AI Router · \S/);

  // The reply streams into a live bubble (thinking dots / cursor) before it is saved.
  await page.getByLabel('Chat message').fill('stream this please');
  await page.getByLabel('Chat message').press('Enter');
  await expect(page.locator('.msg.agent.streaming')).toBeVisible();
  await expect(page.locator('.msg.agent.streaming')).toHaveCount(0);

  // Plain language: read-only commands run; anything that changes state is offered as a one-click suggestion.
  expect(await say(page, "what's the git status?")).toMatch(/^Ran \/git status: On main/);
  expect(await say(page, 'create a task to add a logout button')).toContain('run it?');
  await page.locator('.suggest button', { hasText: 'Create this task' }).click();
  await expect(page.locator('.msg.agent:not(.streaming)').last()).toContainText(/Created t-\d+/);
  await expect(page.locator('.msg.agent:not(.streaming)').last()).toContainText('Goal: add a logout button');
  // /task <description> creates and logs straight away, with what it understood.
  expect(await say(page, '/task document greet() in README.md so that the README shows an example')).toMatch(/Created t-\d+ .*Done when: the README shows an example.*Scope: README\.md/);

  // /task
  expect(await say(page, '/task list')).toMatch(/add a logout button/);
  await say(page, '/task compose Document the math module');
  await expect(dialog(page).getByText('New task')).toBeVisible();
  await expect(page.locator('#g')).toHaveValue('Document the math module');
  await page.getByRole('button', { name: 'Launch task' }).click();
  await expect(page.locator('.badge', { hasText: 'awaiting-approval' }).first()).toBeVisible();
  expect(await say(page, '/task list')).toMatch(/· Document the math module/);

  // /git
  expect(await say(page, '/git status')).toContain('On main');
  expect(await say(page, '/git branch')).toContain('main');
  expect(await say(page, '/git create feat/chat-e2e')).toContain('Created and switched to feat/chat-e2e');
  expect(git('branch', '--show-current').trim()).toBe('feat/chat-e2e');
  expect(await say(page, '/git checkout main')).toContain('Switched to main');
  expect(await say(page, '/git delete main')).toContain('protected');
  await say(page, '/git delete feat/chat-e2e');                        // destructive → confirm dialog
  await dialog(page).getByRole('button', { name: 'Confirm' }).click();
  await expect.poll(() => git('branch', '--list', 'feat/chat-e2e').trim()).toBe('');

  // /run needs the OS shell integration: chat opens its connect dialog.
  expect(await say(page, '/run ls')).toContain('Connect');
  await expect(dialog(page).getByText(process.platform === 'win32' ? 'PowerShell' : 'Terminal').first()).toBeVisible();
  await dialog(page).getByRole('button', { name: 'Connect' }).click();
  await expect(page.getByText(/connected as/)).toBeVisible();
  expect(await say(page, '/run ls')).toMatch(/exited 0[\s\S]*package\.json/);
  expect(await say(page, '/run rm -rf /')).toContain('Denied');
  expect(await say(page, '/run curl http://example.com')).toContain('Denied');

  // /plugin, /llmprovider, /policy, /feedback
  expect(await say(page, '/plugin list')).toMatch(/Terminal|PowerShell|Mail|connected/);
  expect(await say(page, '/plugin create jira-sync')).toContain('"name": "jira-sync"');
  expect(await say(page, '/llmprovider status')).toContain('Ollama');
  await say(page, '/llmprovider add lmstudio');
  await expect(dialog(page).getByText('Add provider')).toBeVisible();
  await page.keyboard.press('Escape');
  expect(await say(page, '/policy status')).toContain('Anthropic');
  expect(await say(page, '/policy block openai')).toContain('Blocked data transfer to OpenAI');
  expect(await say(page, '/feedback chat e2e works')).toContain('feedback');
  expect(fs.readFileSync(path.join(workspace, '.koy/feedback.md'), 'utf8')).toContain('chat e2e works');
  expect(await say(page, '/nope')).toContain('Unknown command');

  // /mail: not connected → chat opens the Mail connect dialog; grant both permissions.
  expect(await say(page, '/mail status')).toContain('not connected');
  expect(await say(page, '/mail inbox')).toContain('Connect Sandbox mailbox');
  await dialog(page).locator('label.row', { hasText: 'Read inbox messages' }).locator('input').check();
  await dialog(page).locator('label.row', { hasText: 'Send email' }).locator('input').check();
  await dialog(page).getByRole('button', { name: 'Connect' }).click();
  await expect(page.getByText(/Sandbox mailbox connected/)).toBeVisible();

  expect(await say(page, '/mail inbox')).toMatch(/1\. ● Review of the math module — Ana Reviewer/);
  expect(await say(page, '/mail read 1')).toContain('Could you add multiply()');
  expect(await say(page, '/mail send ana@example.com | Re: math | Added multiply() — see the task in KOY')).toContain('confirm to send');
  await expect(dialog(page).getByText('Send this email with Sandbox mailbox?')).toBeVisible();
  await dialog(page).getByRole('button', { name: 'Confirm' }).click();
  await expect(page.getByText('Sent with the sandbox mailbox to ana@example.com')).toBeVisible();
  const outbox = JSON.parse(fs.readFileSync(path.join(path.dirname(workspace), 'data/mail/outbox.json'), 'utf8'));
  expect(outbox.at(-1)).toMatchObject({ to: ['ana@example.com'], subject: 'Re: math' });

  // The conversation continues in the same tab.
  expect(await say(page, 'still here?')).toContain('stub reply');
  // The composer task's staged change is waiting in Source Control.
  await rail(page, 'Source Control');
  await expect(page.getByText(/agent-output\/t-\d+\.md/).first()).toBeVisible();

  // "Choose models myself" (Settings → Connections → Model keys): chat follows the routing profiles again,
  // and the reply names its model without the router.
  await rail(page, 'Connections');
  await page.locator('#model-mode').selectOption('manual');
  await page.keyboard.press('Escape');
  await expect(page.getByRole('button', { name: 'Routing: profiles' })).toBeVisible();
  expect(await say(page, 'and with profiles?')).toContain('stub reply');
  await expect(page.locator('.msg.agent .msg-model').last()).not.toBeEmpty();
  await expect(page.locator('.msg.agent .msg-model').last()).not.toContainText('KOY AI Router');
});
