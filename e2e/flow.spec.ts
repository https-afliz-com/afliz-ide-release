/**
 * The whole agent flow, end to end in the desktop app (sandbox: stub model): you ask the Orchestrator for a change,
 * it plans Explore → Implement → Quality, one click runs the plan, each agent hands its results to the next, Explore's
 * requirements document is applied at once, you review and apply Implement's change and then Quality's test cases.
 */
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { test, expect, rail } from './fixtures';

test('Orchestrator → Explore → Implement → (your review) → Quality: the whole flow', async ({ page, workspace }) => {
  const git = (...a: string[]) => execFileSync('git', a, { cwd: workspace, encoding: 'utf8' });
  const box = page.getByLabel('Chat message');
  const agentMsg = (text: string | RegExp) => page.locator('.msg.agent:not(.streaming)', { hasText: text });

  // 1. The Orchestrator reads the request, writes the plan and proposes it.
  await box.fill('Add a multiply(a, b) function to src/math.js with tests');
  await box.press('Enter');
  const plan = page.locator('.suggest button', { hasText: 'Run plan (3 steps: Explore → Implement → Quality)' });
  await expect(plan).toBeVisible({ timeout: 30_000 });
  await expect(page.locator('.suggest button', { hasText: 'Assign to Explore' })).toBeVisible();

  // 2. One click runs the chain; Explore starts first and records the requirements (applied at once).
  await plan.click();
  await expect(agentMsg(/Plan started — 3 steps/)).toBeVisible();
  await expect(agentMsg(/t-\d+ · Explore —/)).toBeVisible();
  await expect(agentMsg(/✓ t-\d+ is done \(Explore\)/)).toBeVisible({ timeout: 30_000 });
  await expect.poll(() => fs.existsSync(path.join(workspace, 'docs', 'PRD.md'))).toBe(true);

  // 3. Implement wrote the change, ran the tests and staged it: you review and apply it.
  const ready = agentMsg(/is ready for review/).last();
  await expect(ready).toBeVisible({ timeout: 30_000 });
  await expect(ready.locator('.code-block')).toContainText('src/math.js');
  await ready.locator('.suggest button', { hasText: 'Apply & commit' }).click();
  await expect(agentMsg(/Applied and committed/)).toBeVisible();
  expect(git('log', '-1', '--format=%s')).toMatch(/Add a multiply\(a, b\) function to src\/math\.js with tests \(KOY t-\d+\)/);
  // The TRD's change log follows the change, in the same commit.
  expect(git('show', '--name-only', '--format=', 'HEAD')).toContain('docs/TRD.md');

  // 4. Quality writes test cases for the requirements (with its verdict); you apply them too.
  const tests = agentMsg(/is ready for review/).nth(1);
  await expect(tests).toBeVisible({ timeout: 30_000 });
  await tests.locator('.suggest button', { hasText: 'Apply & commit' }).click();
  await expect(agentMsg(/Applied and committed/)).toHaveCount(2);

  // 5. Manage Agents shows the hand-offs: Explore → Implement → Quality.
  await rail(page, 'Manage Agents');
  const map = page.locator('.agent-map');
  await expect(map.locator('path[marker-end]')).toHaveCount(2);
  for (const pair of ['explore → implement', 'implement → quality'])
    await expect(map.locator('g title', { hasText: new RegExp(`^${pair}:`) })).toHaveCount(1);

  // 6. Tasks: the three steps and the Orchestrator's planning run are all done.
  await rail(page, 'Tasks');
  await expect(page.locator('.task-filter .pill', { hasText: 'Done' })).toContainText('4');
});
