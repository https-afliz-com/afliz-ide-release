/**
 * REAL end-to-end: the desktop app, a real local model (Ollama, Private / local profile), no stubs.
 * Opt-in — model output varies run to run, so it is not part of the release gate:
 *   npm run test:e2e:real          (needs ~/.koy/runtime/ollama + qwen2.5-coder:7b pulled)
 * Development mode with a throwaway data dir and a fresh copy of the fixture project; your ~/.koy is never touched.
 */
import { expect, test } from '@playwright/test';
import { launch } from './koy';
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
// @ts-expect-error — plain ESM helper shared with scripts/sandbox.mjs
import { createWorkspace } from '../scripts/fixture.mjs';

test.skip(!process.env.KOY_E2E_REAL, 'real-model e2e is opt-in: npm run test:e2e:real');
test.setTimeout(20 * 60_000);

const root = path.resolve(__dirname, '..');
const GOAL = 'In src/math.js add an exported function multiply(a, b) that returns a * b, keeping add() unchanged. ' +
  'In test/math.test.js add a test for multiply next to the existing add test. Then run npm test.';

test('real model: feature + test via the agent, reviewed, committed and verified independently', async () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'koy-real-'));
  const workspace = createWorkspace(path.join(dir, 'workspace'));
  const app = await launch({
    env: { KOY_ENV: 'development', KOY_DATA_DIR: path.join(dir, 'data'), KOY_OPEN: workspace, KOY_STUB_LLM: '' },
  });
  // Surface the gateway's own logs and every toast the UI shows.
  app.process().stdout?.on('data', (d) => process.stdout.write(`[main] ${d}`));
  app.process().stderr?.on('data', (d) => process.stdout.write(`[main!] ${d}`));
  const page = await app.firstWindow();
  await page.exposeFunction('__toast', (t: string) => console.log(`[toast] ${t}`));
  await page.evaluate(() => new MutationObserver((ms) => ms.forEach((m) => m.addedNodes.forEach((n) => { const el = n as HTMLElement; if (el.classList?.contains('toast')) (window as any).__toast(el.innerText); }))).observe(document, { childList: true, subtree: true }));
  try {
    await page.getByRole('button', { name: 'Trust & continue' }).click();
    await page.getByRole('button', { name: 'Skip tour' }).click(); // the welcome tour → its usage-sharing choice
    await page.getByRole('button', { name: 'No thanks' }).click();
    await expect(page.getByText('SANDBOX · stub data')).toHaveCount(0); // real mode, not the sandbox

    // Compose the task through the real UI.
    await page.locator('.rail-btn[aria-label="Tasks"]').click();
    await page.getByRole('button', { name: 'New task' }).click();
    await page.locator('#g').fill(GOAL);
    await page.locator('#ac').fill('multiply(3, 4) === 12, add() unchanged, npm test passes');
    await page.locator('#sp').fill('src/**, test/**');
    await page.getByRole('button', { name: /More options/ }).click();
    await page.locator('#sh').fill('npm test');
    await page.locator('#pf').selectOption('private-local');
    await page.locator('#ap').selectOption('every-change');
    await page.getByText('Confirm elevated access').click();
    await page.getByRole('button', { name: 'Launch task' }).click();

    // The real agent works; give a local 7B model time.
    const header = page.locator('.main-scroll .badge').first();
    await expect(header).toHaveText(/awaiting-approval|failed|paused|done/, { timeout: 15 * 60_000 });
    const status = await header.textContent();
    console.log(`\nTask finished the agent phase with status: ${status}`);
    await page.getByText('Activity', { exact: true }).click().catch(() => {});
    console.log((await page.locator('.main-scroll').innerText()).split('\n').filter((l) => l.trim()).slice(0, 80).join('\n'));
    expect(status).toBe('awaiting-approval');

    // Human review: approve & commit the change set, then approve the task (evidence gate: npm test must have passed).
    await page.locator('.rail-btn[aria-label="Source Control"]').click();
    const diff = await page.locator('.diff').allInnerTexts();
    console.log('\n--- staged change ---\n' + diff.join('\n'));
    await page.getByRole('button', { name: /Approve & commit/ }).click();
    await expect(page.getByText('Approved & committed')).toBeVisible();
    await page.locator('.rail-btn[aria-label="Tasks"]').click();
    await page.getByRole('button', { name: 'Approve', exact: true }).click();
    await expect(header).toHaveText(/^(done|failed)$/);
    console.log(`Task final status: ${await header.textContent()} — ${await page.locator('.strip').first().innerText().catch(() => '')}`);
    await expect(header).toHaveText('done');

    // Independent verification on the user's branch — outside KOY entirely.
    console.log('\n' + execFileSync('git', ['log', '--oneline', '-2'], { cwd: workspace, encoding: 'utf8' }));
    execFileSync('node', ['--test'], { cwd: workspace, stdio: 'inherit' });
    const check = execFileSync('node', ['--input-type=module', '-e',
      "import { add, multiply } from './src/math.js'; console.log(JSON.stringify({ add: add(2, 3), multiply: multiply(3, 4) }));"], { cwd: workspace, encoding: 'utf8' });
    expect(JSON.parse(check)).toEqual({ add: 5, multiply: 12 });
    expect(fs.readFileSync(path.join(workspace, 'test/math.test.js'), 'utf8')).toMatch(/multiply/);
  } finally {
    await app.close();
    fs.rmSync(dir, { recursive: true, force: true });
  }
});
