// KOY sandbox: isolated stub data + the deterministic stub model. Never touches ~/.koy or real providers.
//   node scripts/sandbox.mjs reset   recreate .sandbox/ (data + fixture workspace)
//   node scripts/sandbox.mjs dev     gateway + web UI on the sandbox     (npm run sandbox)
//   node scripts/sandbox.mjs app     the desktop app on the sandbox      (npm run sandbox:app)
import { spawn } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { createWorkspace } from './fixture.mjs';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const box = path.join(root, '.sandbox');
const data = path.join(box, 'data');
const workspace = path.join(box, 'workspace');

function reset() {
  fs.rmSync(box, { recursive: true, force: true });
  fs.mkdirSync(data, { recursive: true });
  createWorkspace(workspace);
  console.log(`Sandbox ready:\n  data      ${data}\n  workspace ${workspace}`);
}
const env = { ...process.env, KOY_ENV: 'sandbox', KOY_DATA_DIR: data };
const run = (cmd, args, extra = {}) => {
  const p = spawn(cmd, args, { cwd: root, stdio: 'inherit', env: { ...env, ...extra }, shell: process.platform === 'win32' });
  p.on('exit', (code) => process.exit(code ?? 0));
};

const cmd = process.argv[2] ?? 'dev';
if (cmd === 'reset') reset();
else {
  if (!fs.existsSync(workspace)) reset();
  console.log(`SANDBOX — stub model, isolated data. Open this folder in KOY:\n  ${workspace}\n`);
  if (cmd === 'dev') run('npm', ['run', 'dev:web']);
  else if (cmd === 'app') run('cargo', ['run', '-p', 'koy-desktop', '--features', 'custom-protocol'], { KOY_OPEN: workspace });
  else { console.error(`Unknown command "${cmd}" (reset | dev | app)`); process.exit(1); }
}
