import { describe, it, expect, afterAll } from 'vitest';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { startServer, type RunningServer } from '../gateway';
import { fakeOllamaModels } from './helpers';

const servers: RunningServer[] = [];
afterAll(async () => { for (const s of servers) await s.close(); });
const boot = async (o: Record<string, unknown>) => { const s = await startServer({ port: 0, token: 't', ollamaBin: null, ...o }); servers.push(s); return s; };
const get = async (s: RunningServer, u: string) => (await fetch(`${s.url}/api/v1${u}`, { headers: { authorization: 'Bearer t' } })).json() as Promise<any>;

describe('real data outside the sandbox', () => {
  it('a fresh install has no demo data: only installed local models, no example policies or key-less cloud providers', async () => {
    const s = await boot({ env: 'development', dataDir: fs.mkdtempSync(path.join(os.tmpdir(), 'koy-real-')), ollamaModelsDir: fakeOllamaModels(['qwen2.5-coder:7b', 'llama3.2:3b']) });
    expect((await get(s, '/providers')).map((p: any) => p.id)).toEqual(['ollama']);
    const models = await get(s, '/models');
    expect(models.map((m: any) => [m.id, m.name, m.active])).toEqual([['llama3.2:3b', 'Llama3.2 3B', true], ['qwen2.5-coder:7b', 'Qwen2.5-Coder 7B', true]]);
    expect(models.flatMap((m: any) => m.policies)).toEqual([]);
    // Routing evaluates what's really there: private-local picks the stronger coder model and says why.
    const r = await get(s, '/routing/profiles/private-local/resolve?goal=add%20input%20validation&role=coder');
    expect(r.modelId).toBe('qwen2.5-coder:7b'); expect(r.reason).toContain('best local model');
    expect((await get(s, '/routing/profiles/balanced/resolve')).modelId).toBeTruthy();
  });

  it('existing data loses the demo seed once; models follow what Ollama has installed', async () => {
    const dataDir = fs.mkdtempSync(path.join(os.tmpdir(), 'koy-real-mig-'));
    // Data written by an earlier build: demo providers/models/policies, plus a model that is no longer installed.
    const demo = await boot({ env: 'sandbox', dataDir, stubLlm: false });
    await demo.close(); servers.pop();
    const models = fakeOllamaModels(['qwen2.5-coder:1.5b']);
    const s = await boot({ env: 'production', dataDir, ollamaModelsDir: models });
    expect((await get(s, '/providers')).map((p: any) => p.id)).toEqual(['ollama']);
    const ms = await get(s, '/models');
    expect(ms.map((m: any) => m.id)).toEqual(['qwen2.5-coder:1.5b']);
    expect(ms[0].policies).toEqual([]);
    // A pull done outside KOY shows up on the next status check.
    const tag = path.join(models, 'manifests/registry.ollama.ai/library/qwen2.5-coder/7b');
    fs.writeFileSync(tag, JSON.stringify({ layers: [{ size: 4 }] }));
    await get(s, '/ollama');
    expect((await get(s, '/models')).map((m: any) => m.id)).toContain('qwen2.5-coder:7b');
  });
});
