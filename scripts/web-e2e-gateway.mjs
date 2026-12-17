// The gateway for the browser-mode e2e tests (e2e/browser): the Rust gateway (target/debug/koy-gateway, a sandbox-capable
// build) on the sandbox — stub model, throwaway data,
// the file secret store (never the keychain) — with a fresh copy of the stub Git workspace. Playwright starts it
// (e2e/browser/playwright.config.ts → webServer); the React app, served by Vite, talks to it as it does in `npm run dev:web`.
import { spawn } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { createWorkspace } from './fixture.mjs';
import { WEB_E2E_DIR } from './web-e2e-paths.mjs';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
fs.rmSync(WEB_E2E_DIR, { recursive: true, force: true });
fs.mkdirSync(path.join(WEB_E2E_DIR, 'data'), { recursive: true });
createWorkspace(path.join(WEB_E2E_DIR, 'workspace'));

const bin = process.env.KOY_GATEWAY_BIN ?? path.join(root, 'target', 'debug', process.platform === 'win32' ? 'koy-gateway.exe' : 'koy-gateway');
if (!fs.existsSync(bin)) { console.error(`${bin} is missing — run \`cargo build -p koy-gateway\` first`); process.exit(1); }
const gw = spawn(bin, [], {
  cwd: root, stdio: ['pipe', 'inherit', 'inherit'], // the gateway stops when its stdin closes: with this script
  env: { ...process.env, KOY_ENV: 'sandbox', KOY_DATA_DIR: path.join(WEB_E2E_DIR, 'data'), KOY_PORT: '4317', KOY_TOKEN: 'dev-token', KOY_CORS_ORIGINS: 'http://localhost:5173,http://127.0.0.1:5173' },
});
gw.on('exit', (code) => process.exit(code ?? 0));
for (const sig of ['SIGINT', 'SIGTERM']) process.on(sig, () => gw.kill(sig));
