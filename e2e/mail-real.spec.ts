/**
 * REAL mail through the OS mail app (Apple Mail on macOS, Outlook on Windows). Opt-in, needs you at the machine:
 *   KOY_E2E_MAIL=1 [KOY_E2E_MAIL_TO=you@example.com] npx playwright test -c e2e/playwright.config.ts mail-real.spec.ts
 * The first run shows macOS's "KOY wants to control Mail" prompt — click OK. A message is sent ONLY when
 * KOY_E2E_MAIL_TO is set, only to that address, and only after the confirm dialog is accepted.
 * Inbox contents are never printed — just counts.
 */
import { expect, test, type Page } from '@playwright/test';
import { launch } from './koy';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
// @ts-expect-error — plain ESM helper shared with scripts/sandbox.mjs
import { createWorkspace } from '../scripts/fixture.mjs';

test.skip(!process.env.KOY_E2E_MAIL, 'real mail e2e is opt-in: KOY_E2E_MAIL=1');
test.setTimeout(10 * 60_000);

async function say(page: Page, text: string, timeout = 3 * 60_000): Promise<string> {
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
  return r;
}

test('real mail app: connect, read inbox, open a message, send after confirmation', async () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'koy-mail-real-'));
  const workspace = createWorkspace(path.join(dir, 'workspace'));
  const app = await launch({
    env: { KOY_ENV: 'development', KOY_DATA_DIR: path.join(dir, 'data'), KOY_OPEN: workspace, KOY_MAIL_DRIVER: 'os' } });
  const page = await app.firstWindow(); const dialog = page.locator('.dialog');
  try {
    await page.getByRole('button', { name: 'Trust & continue' }).click();
    await page.getByRole('button', { name: 'Skip tour' }).click(); // the welcome tour → its usage-sharing choice
    await page.getByRole('button', { name: 'No thanks' }).click();

    expect(await say(page, '/mail inbox')).toContain('Connect');
    await dialog.locator('label.row', { hasText: 'Read inbox messages' }).locator('input').check();
    await dialog.locator('label.row', { hasText: 'Send email' }).locator('input').check();
    await dialog.getByRole('button', { name: 'Connect' }).click();      // ← macOS asks to allow control of Mail
    await expect(page.getByText(/connected as/)).toBeVisible({ timeout: 3 * 60_000 });

    const inbox = await say(page, '/mail inbox 5');
    const count = (inbox.match(/^\d+\.|\s\d+\. /g) ?? []).length;
    console.log(`Inbox listed ${count} message(s)${/empty/.test(inbox) ? ' (inbox empty)' : ''}`);
    if (!/empty/.test(inbox)) {
      const msg = await say(page, '/mail read 1');
      expect(msg).toMatch(/From: .+ To: /);
      console.log(`Opened message 1 (${msg.length} chars)`);
    }

    const to = process.env.KOY_E2E_MAIL_TO;
    if (to) {
      const stamp = new Date().toISOString();
      expect(await say(page, `/mail send ${to} | KOY mail e2e ${stamp} | This is an automated test email sent by KOY through your mail app.`)).toContain('confirm to send');
      await dialog.getByRole('button', { name: 'Confirm' }).click();
      await expect(page.getByText(new RegExp(`Sent with .+ to ${to.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}`))).toBeVisible({ timeout: 2 * 60_000 });
      console.log(`Sent "KOY mail e2e ${stamp}" to ${to}`);
    } else console.log('KOY_E2E_MAIL_TO not set — send step skipped');
  } finally {
    await app.close();
    fs.rmSync(dir, { recursive: true, force: true });
  }
});
