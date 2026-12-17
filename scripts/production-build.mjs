// Production builds contain no sandbox. The gateway (Rust) leaves it out at compile time (`--no-default-features`:
// no stub model, demo data or demo mailbox); the afliz CLI and the SDK never contained it — they start koy-gateway.
// This check guards the JavaScript bundles that ship (the afliz release file).
import fs from 'node:fs';
import path from 'node:path';

/** Markers that only exist in sandbox code — a production bundle must contain none of them. */
export const SANDBOX_MARKERS = ['sandbox stub model', 'Ana Reviewer', 'sandbox-1@koy.local', '[stub reply from'];
export function assertNoSandbox(file) {
  const text = fs.readFileSync(file, 'utf8');
  const found = SANDBOX_MARKERS.filter((m) => text.includes(m));
  if (found.length) throw new Error(`${path.basename(file)} still contains sandbox code (${found.join(', ')})`);
}
