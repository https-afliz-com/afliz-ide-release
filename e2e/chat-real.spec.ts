/**
 * REAL chat end to end: development mode, the real light local model chosen by Auto, a real agent task, and every
 * chat command typed into the desktop app. Opt-in (model output varies): npm run test:e2e:real
 */
import { expect, test, type Page } from '@playwright/test';
import { launch } from './koy';
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
// @ts-expect-error — plain ESM helper shared with scripts/sandbox.mjs
import { createWorkspace } from '../scripts/fixture.mjs';

test.skip(!process.env.KOY_E2E_REAL, 'real e2e is opt-in: npm run test:e2e:real');
test.setTimeout(25 * 60_000);

async function say(page: Page, text: string, timeout = 5 * 60_000): Promise<string> {
  // The reply to THIS message: the first finished agent message after our own (tasks may post updates meanwhile).
  const reply = () => page.evaluate((t) => {
    const msgs = [...document.querySelectorAll('.chat-body .msg')];
    // Mentions render as file chips (no @), and whitespace may wrap: compare normalized text.
    const norm = (x: string) => x.replace(/@/g, '').replace(/\s+/g, ' ').trim();
    let i = -1; msgs.forEach((m, k) => { if (m.classList.contains('user') && norm((m as HTMLElement).innerText) === norm(t)) i = k; });
    const update = (m: Element) => /^(?:[✓✕⏸]\s*)?t-\d+ (?:is ready for review|is done|finished|failed|paused|recovery-required)/.test((m as HTMLElement).innerText.trim());
    const next = i >= 0 ? msgs.slice(i + 1).find((m) => m.classList.contains('agent') && !m.classList.contains('streaming') && !update(m)) : undefined;
    return next ? (next as HTMLElement).innerText.replace(/\s+/g, ' ').trim() : null;
  }, text.trim());
  await page.getByLabel('Chat message').fill(text);
  await page.getByLabel('Chat message').press('Enter');
  await expect.poll(reply, { timeout }).not.toBeNull();
  const r = (await reply())!;
  console.log(`\n» ${text}\n« ${r.slice(0, 400)}`);
  return r;
}

test('real light model via Auto + every chat command', async () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'koy-chat-real-'));
  const workspace = createWorkspace(path.join(dir, 'workspace'));
  const app = await launch({
    env: { KOY_ENV: 'development', KOY_DATA_DIR: path.join(dir, 'data'), KOY_OPEN: workspace, KOY_STUB_LLM: '', KOY_MAIL_DRIVER: 'file' } });
  const page = await app.firstWindow();
  const dialog = page.locator('.dialog');
  try {
    await page.getByRole('button', { name: 'Trust & continue' }).click();
    await page.getByRole('button', { name: 'Skip tour' }).click(); // the welcome tour → its usage-sharing choice
    await page.getByRole('button', { name: 'No thanks' }).click();

    // Auto → the lightest usable model on this machine answers for real.
    await expect(page.getByRole('button', { name: 'Routing: profiles' })).toBeVisible();
    const hello = await say(page, 'In one short sentence: what does a git worktree let you do?');
    expect(hello).not.toMatch(/stub reply|failed|no API key/i);
    const label = await page.locator('.msg.agent .msg-model').last().innerText();
    console.log(`Answered by: ${label}`);
    expect(label).toMatch(/Qwen2\.5-Coder 1\.5B/);

    // A real agent task created from chat (Private / local), so /run has a worktree.
    // Create a small function from chat with the real model, review the diff in chat, apply it, see it in the project.
    const made = await say(page, '/task add an exported function multiply(a, b) that returns a * b to @src/math.js, keep add() unchanged');
    expect(made).toMatch(/Created t-\d+/);
    const replies = page.locator('.msg.agent:not(.streaming)');
    await expect(replies.last()).toContainText(/is ready for review|failed/, { timeout: 15 * 60_000 });
    console.log(`\nReview message: ${(await replies.last().innerText()).slice(0, 700)}`);
    await replies.last().getByRole('button', { name: 'Apply & commit' }).click();
    await expect(replies.last()).toContainText(/Applied and committed [0-9a-f]{7}/);
    await expect(page.locator('.etab', { hasText: 'math.js' })).toBeVisible();
    await expect(page.locator('.monaco-editor .view-lines')).toContainText('multiply');
    const check = execFileSync('node', ['--input-type=module', '-e', "import { add, multiply } from './src/math.js'; console.log(JSON.stringify({ add: add(2, 3), multiply: multiply(3, 4) }));"], { cwd: workspace, encoding: 'utf8' });
    console.log('Function check:', check.trim());
    expect(JSON.parse(check)).toEqual({ add: 5, multiply: 12 });

    // Plain language + /task auto-create with the real model extracting the spec.
    expect(await say(page, "what's the git status?")).toMatch(/^Ran \/git status/);
    const created = await say(page, '/task write a test for greet() in test/greet.test.js so that it checks the greeting text');
    expect(created).toMatch(/Created t-\d+/);
    console.log(`Auto-created: ${created.slice(0, 300)}`);
    await say(page, '/task compose Add a farewell(name) function next to greet() in src/greet.js');
    await page.locator('#sp').fill('src/**'); // one-page form
    await page.locator('#pf').selectOption('private-local');
    await page.getByRole('button', { name: 'Launch task' }).click();
    await expect(page.locator('.main-scroll .badge').first()).toHaveText(/awaiting-approval|failed|done/, { timeout: 15 * 60_000 });
    expect(await say(page, '/task list')).toMatch(/t-\d+ · (awaiting-approval|done)/);

    expect(await say(page, '/git status')).toContain('On main');
    expect(await say(page, '/git branch')).toContain('main');
    expect(await say(page, '/git create feat/real-chat')).toContain('Created and switched');
    expect(await say(page, '/git checkout main')).toContain('Switched to main');

    expect(await say(page, '/run ls')).toContain('Connect');
    await dialog.getByRole('button', { name: 'Connect' }).click();
    await expect(page.getByText(/connected as/)).toBeVisible();
    expect(await say(page, '/run ls')).toMatch(/exited 0/);
    expect(await say(page, '/run rm -rf /')).toContain('Denied');

    expect(await say(page, '/plugin list')).toMatch(/Terminal/);
    expect(await say(page, '/plugin create jira-sync')).toContain('jira-sync');
    expect(await say(page, '/llmprovider status')).toMatch(/^• Ollama — no-key-needed · local$/);
    // Real data: no demo cloud providers exist until you add one.
    expect(await say(page, '/policy status')).toContain('No cloud providers connected');
    expect(await say(page, '/policy block openai')).toContain('No provider matches');
    expect(await say(page, '/feedback real chat e2e')).toContain('feedback');
    expect(await say(page, '/mail status')).toContain('not connected');
    console.log('\n' + execFileSync('git', ['branch'], { cwd: workspace, encoding: 'utf8' }));
  } finally {
    await app.close();
    fs.rmSync(dir, { recursive: true, force: true });
  }
});
