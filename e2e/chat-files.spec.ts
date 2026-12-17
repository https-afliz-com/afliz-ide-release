/**
 * Files in chat: dropped on the chat panel, pasted, or picked with the paperclip — they wait as chips above the message
 * box and go with the question as its attachments, never into the project (sandbox: the stub model says what reached it).
 */
import fs from 'node:fs';
import path from 'node:path';
import type { Page } from '@playwright/test';
import { test, expect } from './fixtures';

const SHOTS = process.env.KOY_E2E_SHOTS; // a folder for screenshots of the new UI, when set
const shot = async (page: Page, name: string) => { if (SHOTS) { fs.mkdirSync(SHOTS, { recursive: true }); await page.locator('section.chat').screenshot({ path: path.join(SHOTS, name) }); } };

/** Drag files over the chat (the overlay shows), then drop them, as the OS file manager would. */
async function dropFiles(page: Page, files: { name: string; type: string; text: string }[], before?: () => Promise<void>) {
  const dt = await page.evaluateHandle((fs) => {
    const d = new DataTransfer();
    for (const f of fs) d.items.add(new File([f.text], f.name, { type: f.type }));
    return d;
  }, files);
  const pane = page.locator('.chat-pane');
  await pane.dispatchEvent('dragenter', { dataTransfer: dt });
  await pane.dispatchEvent('dragover', { dataTransfer: dt });
  await expect(page.locator('.chat-drop')).toBeVisible();
  await expect(page.locator('.chat-drop')).toContainText('Drop files here');
  await before?.();
  await pane.dispatchEvent('drop', { dataTransfer: dt });
  await expect(page.locator('.chat-drop')).toHaveCount(0);
}

/** Paste a screenshot (a real PNG, drawn in the page) into the message box. */
async function pasteScreenshot(page: Page) {
  await page.getByLabel('Chat message').evaluate(async (el) => {
    const c = document.createElement('canvas'); c.width = 320; c.height = 200;
    const g = c.getContext('2d')!; g.fillStyle = '#c6543f'; g.fillRect(0, 0, 320, 200); g.fillStyle = '#fff'; g.font = '28px sans-serif'; g.fillText('Error 500', 90, 110);
    const blob = await new Promise<Blob>((ok) => c.toBlob((b) => ok(b!), 'image/png'));
    const d = new DataTransfer(); d.items.add(new File([blob], 'image.png', { type: 'image/png' }));
    el.dispatchEvent(new ClipboardEvent('paste', { clipboardData: d, bubbles: true, cancelable: true }));
  });
}

test('drop, paste and pick files: chips, sent with the question, kept in history, never in the project', async ({ page, workspace }) => {
  test.setTimeout(120_000);
  const box = page.getByLabel('Chat message');
  const composer = page.locator('.chat-input');
  // Drop a log and a PDF on the chat panel.
  await dropFiles(page, [
    { name: 'vite.log', type: 'text/plain', text: 'ERROR boom at src/App.tsx:12\n    at render\n' },
    { name: 'spec.pdf', type: 'application/pdf', text: '%PDF-1.4 fake' },
  ], () => shot(page, '1-drop-overlay.png'));
  await expect(composer.locator('.att-chip', { hasText: 'vite.log' })).toBeVisible();
  await expect(composer.locator('.att-chip', { hasText: 'vite.log' }).locator('b')).toHaveText('LOG');
  await expect(composer.locator('.att-chip', { hasText: 'spec.pdf' })).toHaveAttribute('title', /Attached only: KOY doesn't read PDFs yet/);
  // Paste a screenshot; pick another file with the paperclip.
  await pasteScreenshot(page);
  await expect(composer.locator('.att-chip', { hasText: /pasted-\d{6}\.png/ })).toBeVisible();
  await page.getByTestId('chat-file-picker').setInputFiles({ name: 'notes.md', mimeType: 'text/markdown', buffer: Buffer.from('# Notes\nthe button is red\n') });
  await expect(composer.locator('.att-chip')).toHaveCount(4);
  // Remove one.
  await page.getByRole('button', { name: 'Remove spec.pdf' }).click();
  await expect(composer.locator('.att-chip')).toHaveCount(3);
  await box.fill('Fix the error on this screen');
  await shot(page, '2-chips-in-composer.png');

  // Files can't go with a /command.
  await box.fill('/git status');
  await box.press('Enter');
  await expect(page.locator('.toast', { hasText: 'Files go with a question, not with a /command' })).toBeVisible();
  await expect(composer.locator('.att-chip')).toHaveCount(3);

  await box.fill('Fix the error on this screen');
  await box.press('Enter');
  await expect(composer.locator('.att-chip')).toHaveCount(0);
  const user = page.locator('.msg.user').last();
  await expect(user.locator('.att-chip')).toHaveCount(3);
  await expect(user).toContainText('Fix the error on this screen');
  // The stub model says what reached it: the log's text, the notes, and the screenshot as an image.
  const reply = page.locator('.msg.agent:not(.streaming)').last();
  await expect(reply).toContainText('vite.log (text: ERROR boom at src/App.tsx:12)');
  await expect(reply).toContainText('notes.md (text: # Notes)');
  await expect(reply).toContainText(/pasted-\d{6}\.png \(image\)/);
  await expect(reply).toContainText('images shown: 1');
  await shot(page, '3-sent-with-chips.png');

  // Not copied into the project.
  for (const f of ['vite.log', 'notes.md']) expect(fs.existsSync(path.join(workspace, f))).toBe(false);
  expect(fs.readdirSync(workspace).some((f) => /^pasted-/.test(f))).toBe(false);

  // After a reload the message still shows its files (names only).
  await page.reload();
  await expect(page.locator('.msg.user').last().locator('.att-chip')).toHaveCount(3);
  await expect(page.locator('.msg.user').last().locator('.att-chip', { hasText: 'vite.log' })).toBeVisible();
});

test('limits: 10 files per message, a clear message for the rest', async ({ page }) => {
  const many = Array.from({ length: 12 }, (_, i) => ({ name: `part-${i + 1}.txt`, mimeType: 'text/plain', buffer: Buffer.from(`part ${i + 1}`) }));
  await page.getByTestId('chat-file-picker').setInputFiles(many);
  await expect(page.locator('.chat-input .att-chip')).toHaveCount(10);
  await expect(page.locator('.toast', { hasText: 'Up to 10 files per message — not attached: part-11.txt, part-12.txt' })).toBeVisible();
  await page.getByTestId('chat-file-picker').setInputFiles({ name: 'huge.log', mimeType: 'text/plain', buffer: Buffer.alloc(11 * 1024 * 1024, 'a') });
  await expect(page.locator('.toast', { hasText: 'Files can be up to 10 MB each — not attached: huge.log' })).toBeVisible();
});
