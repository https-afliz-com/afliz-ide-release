// Where the browser-mode e2e run keeps its sandbox (shared by scripts/web-e2e-gateway.mjs and e2e/browser).
import os from 'node:os';
import path from 'node:path';

export const WEB_E2E_DIR = path.join(os.tmpdir(), 'koy-web-e2e');
