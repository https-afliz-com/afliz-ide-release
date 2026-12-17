import { defineConfig, devices } from '@playwright/test';

/**
 * Browser mode: the React app (the production bundle, served by Vite) against the sandbox gateway — in Chromium,
 * Firefox and WebKit. No Electron: this is the cross-engine check of the UI that carries over to any other shell
 * (a Tauri build renders it in WebKit on macOS and Linux and in WebView2 — Chromium — on Windows).
 * Needs `npm run build` first. Run: npx playwright test -c e2e/browser/playwright.config.ts
 */
export default defineConfig({
  testDir: '.',
  timeout: 60_000,
  expect: { timeout: 15_000 },
  workers: 1, // one gateway, one sandbox
  retries: process.env.CI ? 1 : 0,
  reporter: [['list'], ['html', { open: 'never', outputFolder: '../../playwright-report-browser' }]],
  outputDir: '../../test-results-browser',
  use: { baseURL: 'http://localhost:5173', viewport: { width: 1440, height: 900 }, trace: 'retain-on-failure', screenshot: 'only-on-failure' },
  projects: [
    { name: 'chromium', use: { ...devices['Desktop Chrome'], viewport: { width: 1440, height: 900 } } },
    { name: 'firefox', use: { ...devices['Desktop Firefox'], viewport: { width: 1440, height: 900 } } },
    { name: 'webkit', use: { ...devices['Desktop Safari'], viewport: { width: 1440, height: 900 } } },
  ],
  webServer: [
    // Port 4317 and the dev token are what the web build talks to (apps/frontend/src/api/client.ts).
    { command: 'node scripts/web-e2e-gateway.mjs', cwd: '../..', url: 'http://127.0.0.1:4317/api/v1/health', reuseExistingServer: false, timeout: 60_000 },
    { command: 'npx -w @koy/frontend vite preview --port 5173 --strictPort', cwd: '../..', url: 'http://localhost:5173', reuseExistingServer: false, timeout: 60_000 },
  ],
});
