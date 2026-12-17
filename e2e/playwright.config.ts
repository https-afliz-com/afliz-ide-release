import { defineConfig } from '@playwright/test';

/** End-to-end tests drive KOY IDE 2's UI and its Rust gateway (e2e/koy.ts) against the sandbox (stub model, throwaway data). */
export default defineConfig({
  testDir: '.',
  testIgnore: 'browser/**', // the browser-mode suite has its own config (e2e/browser/playwright.config.ts)
  timeout: 90_000,
  expect: { timeout: 15_000 },
  workers: 1,
  retries: process.env.CI ? 1 : 0,
  reporter: [['list'], ['html', { open: 'never', outputFolder: '../playwright-report' }]],
  outputDir: '../test-results',
  use: { trace: 'retain-on-failure', screenshot: 'only-on-failure' },
});
