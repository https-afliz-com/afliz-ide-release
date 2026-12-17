/**
 * `startServer()` for the API tests: the Rust gateway binary (`koy-gateway --ready-json`, a sandbox-capable build) with
 * its test hooks on (KOY_TEST_HOOKS=1, `/api/v1/__test/…`). `srv.ctx` gives the tests what they used to reach inside
 * the TypeScript gateway — secrets, stored state, services called directly, fake models — through those hooks.
 *
 * Reads the tests make synchronously (`srv.ctx.secrets.get(…)`, `rt.store.data…`) are synchronous HTTP calls (curl).
 * A fake model (`srv.ctx.models.run = async (id, input, meta) => …`) is served to the gateway over a local hook URL;
 * the original it wraps (`srv.ctx.models.run.bind(…)`) calls the gateway's own implementation.
 */
import { execFileSync, spawn, type ChildProcess } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';

/** What a model is sent, and what it answers (llm::CompletionInput, Completion; models::LlmResult). */
export interface CompletionInput { system?: string | null; messages: { role: string; content: string }[]; json?: boolean; maxTokens?: number | null }
export interface Completion { text: string; inputTokens?: number; outputTokens?: number }
export interface LlmResult { text: string; modelId: string; stub?: boolean; tried?: string[] }
export interface Models {
  run(id: string, input: CompletionInput, meta?: unknown): Promise<Completion>;
  complete(id: string, input: CompletionInput, meta?: unknown): Promise<LlmResult>;
  completeAuto(input: CompletionInput, meta?: unknown): Promise<LlmResult>;
  autoCandidates(): any[];
}
export interface GatewayCtx {
  cfg: { dataDir: string; token: string };
  secrets: { get(k: string): string | null; set(k: string, v: string): void; delete(k: string): void };
  global: { readonly data: any };
  models: Models;
  projects: { get(id: string): any; all(): any[] };
  bus: { emit(type: string, payload: unknown, meta?: { projectId?: string }): void };
  issues: { closeVerified(): Promise<string[]> };
  aiops: { watch(rt: { id: string }, w: { sha: string; label: string }): Promise<any> };
  analytics: { drain(): any; flush(): Promise<unknown> };
  github: { freshToken(): Promise<string | null> };
  terminals: { env(): Record<string, string> };
  settings: { patch(p: unknown): Promise<any> };
  logs(projectId: string, filter?: string): Promise<string>;
  llm: { completeWith(providerId: string, remoteId: string, input: CompletionInput): Promise<Completion> };
}
export interface RunningServer { url: string; token: string; port: number; close: () => Promise<void>; ctx: GatewayCtx }
const ROOT = path.resolve(__dirname, '..', '..');
/** The community edition (afliz-ide-release, docs/PUBLIC-EDITION.md): no KOY ID, licence or plan, every feature
 *  unlocked. This repository has crates/koy-gateway/src/community/; the published copy has those modules in place. */
export const COMMUNITY = !fs.existsSync(path.join(ROOT, 'crates', 'koy-gateway', 'src', 'community'));
export const BIN = process.env.KOY_GATEWAY_BIN ?? path.join(ROOT, 'target', 'debug', process.platform === 'win32' ? 'koy-gateway.exe' : 'koy-gateway');

/** One API call, synchronously (the tests read some state without awaiting). */
function syncCall(url: string, token: string, method: string, p: string, body?: unknown, project?: string): any {
  const args = ['-s', '-X', method, `${url}/api/v1${p}`, '-H', `authorization: Bearer ${token}`, '-H', 'content-type: application/json'];
  if (project) args.push('-H', `x-koy-project-id: ${project}`);
  if (body !== undefined) args.push('--data-binary', '@-');
  const out = execFileSync('curl', args, { input: body === undefined ? undefined : JSON.stringify(body), encoding: 'utf8', maxBuffer: 64 * 1024 * 1024 });
  const j = out ? JSON.parse(out) : null;
  if (j?.error) throw new Error(`${method} ${p}: ${j.error.code} ${j.error.message}`);
  return j;
}

type Sel = string | number | { id: string };
const isObj = (v: unknown): v is Record<string, any> => !!v && typeof v === 'object';
function at(root: any, p: Sel[]) {
  let cur = root;
  for (const k of p) {
    if (!isObj(cur)) return undefined;
    cur = isObj(k) ? (cur as any[]).find((x) => x?.id === k.id) : cur[k as any];
  }
  return cur;
}
/** Live view of stored JSON: every read fetches it, every assignment writes it back (by path). */
function live(read: () => any, write: (p: Sel[], v: unknown) => void, p: Sel[] = []): any {
  const here = () => at(read(), p);
  const child = (v: any, k: Sel) => (isObj(v) ? live(read, write, [...p, k]) : v);
  return new Proxy({}, {
    get(_t, prop) {
      const cur = here();
      if (prop === Symbol.toPrimitive || prop === 'toJSON') return () => cur;
      if (typeof prop === 'symbol') return (cur as any)?.[prop];
      if (Array.isArray(cur)) {
        if (prop === 'length') return cur.length;
        if (/^\d+$/.test(prop)) { const el = cur[Number(prop)]; return child(el, el?.id ? { id: el.id } : Number(prop)); }
        const els = cur.map((el, i) => child(el, el?.id ? { id: el.id } : i));
        const f = (els as any)[prop]; return typeof f === 'function' ? f.bind(els) : f;
      }
      const v = cur?.[prop];
      return child(v, prop);
    },
    set(_t, prop, v) { write([...p, String(prop)], v); return true; },
    has(_t, prop) { return isObj(here()) && prop in here(); },
    ownKeys() { const c = here(); return isObj(c) ? Reflect.ownKeys(c) : []; },
    getOwnPropertyDescriptor(_t, prop) { const c = here(); return isObj(c) && prop in c ? { enumerable: true, configurable: true, value: (c as any)[prop] } : undefined; },
  });
}

export async function startServer(o: Record<string, any> = {}): Promise<RunningServer> {
  if (!fs.existsSync(BIN)) throw new Error(`${BIN} is missing — run \`cargo build -p koy-gateway\` first`);
  // Fake models: the gateway offers each model call here first.
  const fakes: Record<string, ((...a: any[]) => any) | undefined> = {};
  const hook = http.createServer((q, r) => {
    let b = ''; q.on('data', (c) => (b += c)); q.on('end', async () => {
      const call = JSON.parse(b); const f = fakes[call.fn];
      r.setHeader('content-type', 'application/json');
      if (!f) return r.end(JSON.stringify({ passthrough: true }));
      try {
        const res = await (call.fn === 'completeAuto' ? f(call.input, {}) : f(call.id, call.input, {}));
        r.end(JSON.stringify(res ?? { passthrough: true }));
      } catch (e) { r.end(JSON.stringify({ error: (e as Error).message })); }
    });
  });
  await new Promise<void>((ok) => hook.listen(0, '127.0.0.1', ok));

  const env: Record<string, string> = { ...(process.env as Record<string, string>), KOY_TEST_HOOKS: '1', KOY_TEST_MODEL_HOOK: `http://127.0.0.1:${(hook.address() as any).port}` };
  // The gateway's Git sees only the test repositories' own config — never this computer's (a global credential helper
  // such as `gh auth git-credential` would make "no Git credentials" tests depend on whose Mac runs them).
  if (!process.env.KOY_TEST_KEEP_GIT_CONFIG) {
    const emptyGitConfig = path.join(os.tmpdir(), 'koy-tests-empty.gitconfig');
    fs.writeFileSync(emptyGitConfig, '');
    Object.assign(env, { GIT_CONFIG_GLOBAL: emptyGitConfig, GIT_CONFIG_NOSYSTEM: '1' });
  }
  // Nor this computer's Claude Code: a signed-in `claude` on the PATH would answer the chat instead of the tests' fake
  // models (and add its models to routing). Tests about Claude Code set KOY_CLAUDE_CLI to their fake CLI themselves.
  if (!process.env.KOY_CLAUDE_CLI) env.KOY_CLAUDE_CLI = path.join(os.tmpdir(), 'koy-tests-no-claude-cli');
  // Nor this computer's local model servers: an Ollama (or LM Studio) answering on its default port would add its models
  // to routing and count as the user's own models. Tests that need one start a fake and set the provider's endpoint.
  // Port 9 (discard) is closed on test machines, so the gateway sees "not running", as on a computer without Ollama.
  if (!process.env.KOY_OLLAMA_ENDPOINT) env.KOY_OLLAMA_ENDPOINT = 'http://127.0.0.1:9';
  if (!process.env.KOY_LMSTUDIO_ENDPOINT) env.KOY_LMSTUDIO_ENDPOINT = 'http://127.0.0.1:9/v1';
  // The same for models already downloaded here (~/.ollama/models): tests that want some pass `ollamaModelsDir`.
  if (o.ollamaModelsDir === undefined) env.OLLAMA_MODELS = fs.mkdtempSync(path.join(os.tmpdir(), 'koy-tests-no-ollama-models-'));
  const set =(k: string, v: unknown) => { if (v !== undefined) env[k] = v === null ? '' : String(v); };
  set('KOY_DATA_DIR', o.dataDir); set('KOY_PORT', o.port ?? 0); set('KOY_HOST', o.host); set('KOY_TOKEN', o.token); set('KOY_ENV', o.env);
  if (o.runAgents !== undefined) set('KOY_RUN_AGENTS', o.runAgents ? '1' : '0');
  if (o.stubLlm !== undefined) set('KOY_STUB_LLM', o.stubLlm ? '1' : '0');
  set('KOY_MAIL_DRIVER', o.mailDriver); set('OLLAMA_MODELS', o.ollamaModelsDir); set('KOY_MEMORY_BYTES', o.memoryBytes); set('KOY_VERSION', o.version);
  if ('ollamaBin' in o) set('KOY_OLLAMA_BIN', o.ollamaBin);
  if ('githubClientId' in o) set('KOY_GITHUB_CLIENT_ID', o.githubClientId);
  if (o.githubEndpoints) { set('KOY_GITHUB_WEB', o.githubEndpoints.web); set('KOY_GITHUB_API', o.githubEndpoints.api); }
  if (o.jiraEndpoints) { set('KOY_JIRA_AUTH', o.jiraEndpoints.auth); set('KOY_JIRA_API', o.jiraEndpoints.api); }
  if (o.jiraCallbackPort !== undefined) set('KOY_JIRA_CALLBACK_PORT', o.jiraCallbackPort);
  const p: ChildProcess = spawn(BIN, ['--ready-json'], { env, stdio: ['pipe', 'pipe', 'inherit'] });
  const ready = await new Promise<{ url: string; port: number; token: string }>((resolve, reject) => {
    let buf = '';
    p.stdout!.on('data', (d) => { buf += d; const nl = buf.indexOf('\n'); if (nl >= 0) { try { resolve(JSON.parse(buf.slice(0, nl))); } catch (e) { reject(e); } } });
    p.on('exit', (code) => reject(new Error(`koy-gateway exited (${code}) before it was ready`)));
  });
  p.stdout!.resume();
  const { url, token } = ready;
  const sync = (method: string, pth: string, body?: unknown, project?: string) => syncCall(url, token, method, pth, body, project);
  const call = async (method: string, pth: string, body?: unknown, project?: string) => {
    const r = await fetch(`${url}/api/v1${pth}`, { method, headers: { authorization: `Bearer ${token}`, 'content-type': 'application/json', ...(project ? { 'x-koy-project-id': project } : {}) }, body: body === undefined ? undefined : JSON.stringify(body) });
    const j = await r.json().catch(() => null) as any;
    if (j?.error) throw new Error(`${method} ${pth}: ${j.error.code} ${j.error.message}`);
    return j;
  };

  // ── models: fakes in, originals out ──
  const original = (fn: 'run' | 'complete' | 'completeAuto') => {
    const f: any = fn === 'completeAuto' ? (input: unknown) => call('POST', `/__test/models/${fn}`, { input }) : (id: string, input: unknown) => call('POST', `/__test/models/${fn}`, { id, input });
    f.bind = () => f; // `srv.ctx.models.run.bind(srv.ctx.models)` is the original itself
    return f;
  };
  const originals = { run: original('run'), complete: original('complete'), completeAuto: original('completeAuto') };
  const autoOriginal: any = () => sync('GET', '/__test/models/autoCandidates'); autoOriginal.bind = () => autoOriginal;
  const models: any = {};
  for (const fn of ['run', 'complete', 'completeAuto'] as const) {
    Object.defineProperty(models, fn, { get: () => fakes[fn] ?? originals[fn], set: (f) => { fakes[fn] = f === originals[fn] ? undefined : f; } });
  }
  let auto = autoOriginal;
  Object.defineProperty(models, 'autoCandidates', { get: () => auto, set: (f) => {
    auto = f;
    if (f === autoOriginal) return void sync('PUT', '/__test/auto-candidates', { ids: null });
    sync('PUT', '/__test/auto-candidates', { ids: (f() as any[]).map((m) => m.id) });
  } });

  // ── an open project, as the tests used it ──
  const project = (id: string): any => {
    const root = sync('GET', `/__test/projects/${id}`).root as string;
    const data = live(() => sync('GET', '/__test/project', undefined, id), (pth, value) => sync('PATCH', '/__test/project', { path: pth, value }, id));
    return {
      id, root,
      store: { get data() { return data; }, save() {}, flush() {} },
      git: new Proxy({}, { set: (_t, k) => { if (k === 'creds') sync('POST', '/__test/git/reset-creds', {}, id); return true; } }),
      tasks: {
        get: (tid: string) => live(() => sync('GET', '/__test/project', undefined, id), (pth, value) => sync('PATCH', '/__test/project', { path: pth, value }, id), ['tasks', { id: tid }]),
        failTask: (tid: string, why: string) => void sync('POST', `/__test/tasks/${tid}/fail`, { why }, id),
        housekeeping: (now?: number) => sync('POST', '/__test/tasks/housekeeping', { now }, id),
        runner: { system: (task: any) => sync('POST', '/__test/runner/system', { task: { id: 't-0', goal: 'x', role: task.role, access: { filesystem: 'read', shell: [], network: 'denied', mcpTools: [], ...task.access } } }, id).system },
      },
      loops: { schedules: () => sync('GET', '/__test/loops/schedules', undefined, id), tick: (d?: Date) => call('POST', '/__test/loops/tick', { now: d?.getTime() }, id) },
      pipelines: { tick: () => void sync('POST', '/__test/pipelines/tick', {}, id) },
      monitor: {
        incident: (iid: string) => (sync('GET', `/__test/monitor/incidents/${iid}`, undefined, id) ? live(() => sync('GET', '/__test/project', undefined, id), (pth, value) => sync('PATCH', '/__test/project', { path: pth, value }, id), ['incidents', { id: iid }]) : undefined),
        sweep: (at?: number) => sync('POST', '/__test/monitor/sweep', { at }, id),
      },
      changesets: {
        create: (taskId: string, files: { path: string; patch: string }[], baseRevision: string | null) => sync('POST', '/__test/changesets', { taskId, files, baseRevision }, id),
        reject: (csId: string, reason: string) => sync('POST', `/changesets/${csId}/reject`, { reason }, id),
      },
    };
  };
  const ctx: GatewayCtx = {
    cfg: { dataDir: o.dataDir ?? '', token },
    secrets: {
      get: (k: string) => sync('GET', `/__test/secrets/${encodeURIComponent(k)}`).value ?? null,
      set: (k: string, v: string) => void sync('PUT', `/__test/secrets/${encodeURIComponent(k)}`, { value: v }),
      delete: (k: string) => void sync('PUT', `/__test/secrets/${encodeURIComponent(k)}`, { value: null }),
    },
    global: { get data() { return live(() => sync('GET', '/__test/global'), (pth, value) => sync('PATCH', '/__test/global', { path: pth, value })); } },
    models,
    projects: {
      get: (id: string) => project(id),
      all: () => (sync('GET', '/__test/projects') as { id: string }[]).map((x) => project(x.id)),
    },
    bus: { emit: (type: string, payload: unknown, meta: { projectId?: string } = {}) => void sync('POST', '/__test/emit', { type, payload, projectId: meta.projectId }) },
    issues: { closeVerified: () => call('POST', '/__test/issues/close-verified', {}) },
    aiops: { watch: (rt: { id: string }, w: { sha: string; label: string }) => call('POST', '/__test/aiops/watch', w, rt.id) },
    analytics: { drain: () => sync('POST', '/__test/analytics/drain', {}), flush: () => call('POST', '/__test/analytics/flush', {}) },
    github: { freshToken: async () => (await call('POST', '/__test/github/fresh-token', {})).token },
    terminals: { env: () => sync('GET', '/__test/terminals/env') },
    settings: { patch: (p: unknown) => call('PATCH', '/settings', p) },
    logs: async (projectId: string, filter?: string) => (await call('POST', '/__test/logs', { filter }, projectId)).text as string,
    llm: { completeWith: (providerId: string, remoteId: string, input: unknown) => call('POST', '/__test/llm/complete', { providerId, remoteId, input }) },
  };
  return {
    ...ready, ctx,
    close: () => new Promise<void>((resolve) => {
      hook.close();
      if (p.exitCode !== null) return resolve();
      p.once('exit', () => resolve()); p.stdin!.end(); setTimeout(() => p.kill('SIGKILL'), 8000).unref();
    }),
  };
}
