import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

/** The shell integration KOY offers on this OS (Connections → App connectors): PowerShell on Windows, else Terminal. */
export const SHELL_APP = process.platform === 'win32' ? 'powershell' : 'terminal';

/** A fake Ollama models folder with manifests for the given tags (what KOY reads to know what's installed). */
export function fakeOllamaModels(tags: string[]): string {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'koy-ollama-models-'));
  for (const t of tags) {
    const [name, tag] = t.split(':');
    const p = path.join(dir, 'manifests', 'registry.ollama.ai', 'library', name!);
    fs.mkdirSync(p, { recursive: true });
    fs.writeFileSync(path.join(p, tag!), JSON.stringify({ schemaVersion: 2, layers: [{ size: 1_000_000 }] }));
  }
  return dir;
}
