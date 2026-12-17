# Testing KOY IDE 2

Every change is proven end to end, on **macOS, Windows and Linux**. There are no GitHub Actions: the checks run as the
`koy.yaml` pipeline `ci` on our own machines, and a release is built — and tested — on each OS's own machine before its
installers reach the draft release.

| Suite | What it runs | Command |
| ----- | ------------ | ------- |
| Typecheck + unit/integration | Rust unit tests, the API suite on the `koy-gateway` binary (`tests/api`), CLI, SDK, shared | `npm run typecheck && npm test` |
| **Desktop e2e** | the app's UI and its Rust gateway on the sandbox, with the desktop bridge (`e2e/*.spec.ts`) | `npm run test:e2e` |
| **Browser e2e** | the React app in Chromium, Firefox and WebKit against the sandbox gateway (`e2e/browser/`) | `npm run test:e2e:browser` |
| Real model / real mail (opt-in) | the same app with a real model or the OS mail app | `npm run test:e2e:real`, `npm run test:e2e:mail` |
| Packaged smoke | an installer's app (Tauri), production mode | `node scripts/smoke.mjs` |
| Agent team (opt-in) | one feature through the whole agent team, with a real model, on an installed app | `KOY_TEAM_APP=… npx playwright test -c e2e/playwright.config.ts team.spec.ts` |

## The sandbox: what e2e tests may touch

Every e2e test runs on the **sandbox** (`KOY_ENV=sandbox`): the deterministic stub model, a sandbox mailbox and a
throwaway data folder (`KOY_DATA_DIR`, a new temp folder per test) with a fresh copy of the stub Git workspace
(`scripts/fixture.mjs`). A sandbox run:

- **never touches the system keychain**: secrets go to an encrypted file in the throwaway data folder, so a run never
  prompts for or writes to the macOS Keychain, the Linux Secret Service or the Windows Credential Manager;
- never calls a real model or provider, never sends mail, and is never announced to the `afliz` CLI;
- opens folders without the native picker (`KOY_OPEN`, or the test answering the bridge's `pickFolder`).

## Desktop e2e — locally

```bash
npm run test:e2e            # builds, then: npx playwright test -c e2e/playwright.config.ts
npx playwright test -c e2e/playwright.config.ts app.spec.ts -g "API keys"   # one test, after a build
npx playwright show-report  # the HTML report (playwright-report/), with traces of failed tests
```

Playwright can't drive the system web view the Tauri shell uses (WKWebView, WebView2, WebKitGTK), so these tests run the
same app — the built UI and the Rust gateway — in headless Chromium, with `window.koy` provided as the shell provides it
(`e2e/koy.ts`). The packaged smoke test launches the real app.

- **macOS**: nothing else needed. Terminals are real pseudo-terminals (`/usr/bin/script`).
- **Linux**: headless Chromium needs no display. Building the workspace needs Tauri's libraries:
  `sudo apt-get install -y libwebkit2gtk-4.1-dev libappindicator3-dev librsvg2-dev patchelf libssl-dev`.
  Terminals use util-linux `script` for the pseudo-terminal.
- **Windows**: PowerShell (Windows PowerShell 5.1 is enough) and Git for Windows on `PATH`. Terminals are PowerShell
  without a pseudo-terminal: the app echoes what you type, except after an `(input hidden…)` prompt such as
  `afliz secret set` (the Node CLI and the one built into the app both take the first line there) — the "API keys are
  entered in the terminal" test checks the key never shows up.

Tests that depend on the OS ask it: Cmd vs Ctrl shortcuts, Terminal vs PowerShell in Connections → App connectors.

## Browser e2e — the cross-engine check

The UI in every engine: the production bundle served by Vite (`vite preview`, port 5173) talking to the Rust gateway on
the sandbox (`scripts/web-e2e-gateway.mjs`: `target/debug/koy-gateway`, port 4317, token `dev-token`, data in
`<tmp>/koy-web-e2e`). Playwright starts
both. Each test opens a fresh copy of the stub workspace the way the web app does (File → Open folder… asks for the
path), then drives the Explorer and editor, chat, Tasks → Source Control, Manage Agents and Settings — in **Chromium,
Firefox and WebKit**. Uncaught page errors fail the test.

```bash
npx playwright install chromium firefox webkit   # once (add --with-deps on Linux)
npm run test:e2e:browser                          # builds, then: npx playwright test -c e2e/browser/playwright.config.ts
npx playwright test -c e2e/browser/playwright.config.ts --project=webkit
```

Ports 4317 and 5173 must be free (stop `npm run dev` / `npm run sandbox` first). These are the engines behind the system
web views the Tauri app renders in: WebKit (macOS, Linux) and WebView2 (Chromium, Windows).

## CI: the `ci` pipeline (koy.yaml)

`npm run afliz -- pipeline ci` (or `/pipeline ci` in chat) runs, headless, on the computer you start it on:

| Step | Command |
| ---- | ------- |
| typecheck | `npm run typecheck` |
| tests | `npm test` (cargo test --workspace, the API suite on the gateway binary) |
| e2e | `npx playwright install chromium && npm run test:e2e` (desktop UI + Rust gateway, sandbox) |
| e2e-browser | `npx playwright install chromium firefox webkit && npm run test:e2e:browser` |

Run it on macOS, Windows and Linux (it replaces `.github/workflows/ci.yml` and `e2e.yml`, removed with every other
GitHub Actions workflow). On Linux, Tauri needs `libwebkit2gtk-4.1-dev libappindicator3-dev librsvg2-dev patchelf
libssl-dev build-essential`. A failing test is retried once when `CI` is set; the HTML report and traces are in
`playwright-report/` and `test-results/` (`npx playwright show-trace trace.zip`).

## The release gate: every platform built and tested on its own machine

The release pipeline (`koy.yaml` → `pipelines.release`, `scripts/release-flow.mjs`) no longer waits for a GitHub E2E run
(its old `ci` step and `KOY_CI_TOKEN` are gone). Instead every platform's installers are built on that platform's machine
after its tests and system tests passed there (`release` on the Mac, `release-platform` on Windows and Linux, all from
the same commit `release/vX.Y.Z`), and each uploads to the same draft release. `publish` refuses until the draft has
every platform's update feed entry (`KOY_RELEASE_PLATFORMS`, default `darwin-aarch64,windows-x86_64,linux-x86_64`).
`tests/api/test/release-gate.test.ts` checks that gate.
