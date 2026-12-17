/**
 * KOY IDE 2 SDK — talk to a KOY gateway from code: the desktop app's own gateway, a headless one (`afliz serve`, or
 * `startHeadless()` from ./headless), or a server you deployed. Everything goes through the same API the app uses, so
 * Workspace Trust, the tool gateway, approvals and the agents' checks all apply.
 *
 *   const koy = new KoyClient({ url: 'http://127.0.0.1:4317', token });
 *   await koy.openProject('/path/to/project', { trust: true });
 *   const { reply, actions } = await koy.chat('Add a multiply(a, b) function to src/math.js with tests');
 *   const ids = await koy.runAction(actions, 'Run plan');
 *   await koy.waitForTasks(ids, { approve: true });
 */
import { API_PREFIX, type AccountStatus, type AgentReport, type ChangeSet, type ChatSession, type Incident, type LoopRun, type MonitorConfig, type MonitorStatus, type Pipeline, type PipelineRun, type Task, type TaskListItem, type TerminalInfo } from '@koy/shared';

export type { ChangeSet, ChatSession, LoopRun, Pipeline, PipelineRun, Task, TaskListItem };
export interface KoyClientOptions { url: string; token: string; projectId?: string; fetch?: typeof fetch }
export interface ChatAction { command: string; label: string }
export interface ChatResult { reply: string; actions: ChatAction[]; session: ChatSession; taskIds: string[] }
export interface TaskFilter { status?: string; agent?: string; q?: string }
export interface WaitOptions {
  /** Approve (apply & commit) changes waiting for review. Changes whose tests failed are only approved with `approveFailing`. */
  approve?: boolean; approveFailing?: boolean;
  timeoutMs?: number; pollMs?: number;
  /** Called whenever a task changes status. */
  onStatus?(t: Task): void;
}

export class KoyError extends Error { constructor(message: string, public status: number, public code?: string) { super(message); } }

/** Statuses a task doesn't leave on its own. */
export const FINAL: Task['status'][] = ['done', 'failed', 'cancelled'];

/** MCP calls the agent proposed still wait for a decision. */
export const mcpWaiting = (t: Task) => !!t.mcpCalls?.some((c) => c.state === 'pending' || c.state === 'running');

export class KoyClient {
  projectId: string | null;
  /** "cli" when the afliz CLI is calling (sent as x-koy-client). */
  client: string | null = null;
  private f: typeof fetch;
  constructor(private o: KoyClientOptions) { this.projectId = o.projectId ?? null; this.f = o.fetch ?? fetch; }

  /** Any API call (path relative to /api/v1). Errors become KoyError with the gateway's code and message. */
  async request<T = any>(method: string, path: string, body?: unknown): Promise<T> {
    const r = await this.f(`${this.o.url.replace(/\/+$/, '')}${API_PREFIX}${path}`, { method,
      headers: { authorization: `Bearer ${this.o.token}`, 'content-type': 'application/json', ...(this.projectId ? { 'x-koy-project-id': this.projectId } : {}), ...(this.client ? { 'x-koy-client': this.client } : {}) },
      body: body === undefined ? undefined : JSON.stringify(body) });
    const text = await r.text(); let json: any = null; try { json = text ? JSON.parse(text) : null; } catch { json = text; }
    if (!r.ok) throw new KoyError(json?.error?.message ?? `${method} ${path} → HTTP ${r.status}`, r.status, json?.error?.code);
    return json as T;
  }

  health() { return this.request<{ status: string; version: string; env: string }>('GET', '/health'); }

  // ── projects ──────────────────────────────────────────────────────────────────────────────────────────────
  /** Open a folder as the project for later calls. A folder KOY hasn't seen needs Workspace Trust: pass `trust: true` to grant the defaults. */
  async openProject(path: string, o: { trust?: boolean } = {}) {
    const r = await this.request<{ project: { id: string; path: string; name: string }; trustRequired: boolean }>('POST', '/projects/open', { path, isNew: true });
    this.projectId = r.project.id;
    await this.trust(r.trustRequired, r.project.path, o.trust);
    return r.project;
  }
  /** Start a new project for a description (folder + Git + README) and open it. */
  async createProject(description: string, o: { parentDir?: string; name?: string; trust?: boolean } = {}) {
    const r = await this.request<{ project: { id: string; path: string; name: string }; trustRequired: boolean; warning: string | null }>('POST', '/projects/create', { description, parentDir: o.parentDir, name: o.name });
    this.projectId = r.project.id;
    await this.trust(r.trustRequired, r.project.path, o.trust);
    /** `warning`: set when Git couldn't be set up (the project exists anyway). */
    return { ...r.project, warning: r.warning ?? null };
  }
  private async trust(required: boolean, path: string, grant?: boolean) {
    if (!required) return;
    if (!grant) throw new KoyError(`Workspace Trust needed: agents may only work in ${path} after you trust it (pass trust: true / --trust)`, 409, 'TRUST_REQUIRED');
    await this.request('POST', '/trust/accept', { mode: 'trust-defaults' });
  }

  // ── chat (the Orchestrator) ───────────────────────────────────────────────────────────────────────────────
  /** Send a message (plain text for the Orchestrator, or a /command). Returns the reply, its one-click actions and any tasks it created. */
  async chat(text: string, sessionId?: string): Promise<ChatResult> {
    const sid = sessionId ?? (await this.request<ChatSession[]>('GET', '/chat/sessions'))[0]!.id;
    const r = await this.request<{ session: ChatSession }>('POST', `/chat/sessions/${sid}/messages`, { text });
    const last = r.session.messages.at(-1)!;
    return { reply: last.text, actions: last.actions ?? [], session: r.session, taskIds: taskIdsIn(last.text) };
  }
  /** Run one of a reply's actions (e.g. "Run plan", "Assign to Implement") — it is sent like a click. Returns the tasks it created. */
  async runAction(actions: ChatAction[], label: string, sessionId?: string): Promise<string[]> {
    const a = actions.find((x) => x.label.toLowerCase().startsWith(label.toLowerCase()));
    if (!a) throw new KoyError(`No action "${label}" — the reply offered: ${actions.map((x) => x.label).join(' · ') || 'none'}`, 404, 'NO_ACTION');
    return (await this.chat(a.command, sessionId)).taskIds;
  }

  // ── tasks ─────────────────────────────────────────────────────────────────────────────────────────────────
  tasks(f: TaskFilter = {}) { return this.request<TaskListItem[]>('GET', `/tasks?${new URLSearchParams({ view: 'compact', ...f } as Record<string, string>)}`); }
  task(id: string) { return this.request<Task>('GET', `/tasks/${id}`); }
  cancel(id: string) { return this.request<Task>('POST', `/tasks/${id}/cancel`); }
  /** Apply and commit a task's staged changes, then approve the task (as Source Control → Approve & commit would). */
  async approve(id: string, o: { approveFailing?: boolean } = {}) {
    for (const cs of (await this.request<ChangeSet[]>('GET', `/changesets?taskId=${id}`)).filter((c) => ['pending', 'partially-reviewed', 'policy-blocked'].includes(c.status))) {
      if (cs.testWarning && !o.approveFailing) throw new KoyError(`${id}: ${cs.testWarning}`, 409, 'TESTS_NOT_PASSING');
      for (const f of cs.files) await this.request('POST', `/changesets/${cs.id}/review-file`, { path: f.path });
      await this.request('POST', `/changesets/${cs.id}/approve`, { stepUp: !!o.approveFailing || cs.status === 'policy-blocked' });
    }
    const t = await this.task(id);
    // Approving code never runs an MCP call the agent proposed: those are decided one by one (runMcpCall, declineMcpCall).
    return t.status === 'awaiting-approval' && !mcpWaiting(t) ? this.request<Task>('POST', `/tasks/${id}/approve`) : t;
  }
  /** Send an MCP call the agent proposed (`task.mcpCalls`), exactly as shown there. It is sent once; its result lands on the task. */
  runMcpCall(id: string, callId: string) { return this.request<Task>('POST', `/tasks/${id}/mcp-calls/${callId}/run`); }
  declineMcpCall(id: string, callId: string) { return this.request<Task>('POST', `/tasks/${id}/mcp-calls/${callId}/decline`); }
  /**
   * Wait until these tasks — and the steps queued after them, and their retries — are finished. With `approve`,
   * changes waiting for review are applied as they arrive. Resolves with the final tasks.
   */
  async waitForTasks(ids: string[], o: WaitOptions = {}): Promise<Task[]> {
    const end = Date.now() + (o.timeoutMs ?? 30 * 60_000); const seen = new Map<string, string>();
    let watch = [...ids];
    for (;;) {
      const all = await this.request<Task[]>('GET', '/tasks');
      // Follow retries (t-5 → t-6) and the plan steps that wait on these tasks.
      for (let grew = true; grew;) { grew = false; for (const t of all) if (!watch.includes(t.id) && (watch.includes(t.retryOf ?? '') || t.dependsOn.some((d) => watch.includes(d)))) { watch.push(t.id); grew = true; } }
      const mine = all.filter((t) => watch.includes(t.id));
      for (const t of mine) if (seen.get(t.id) !== t.status) { seen.set(t.id, t.status); o.onStatus?.(t); }
      if (o.approve) for (const t of mine.filter((x) => x.status === 'awaiting-approval')) await this.approve(t.id, o);
      const open = mine.filter((t) => !FINAL.includes(t.status) && !(t.status === 'failed'));
      const blocked = mine.filter((t) => t.status === 'queued' && /^Blocked/.test(t.nextAction));
      const waiting = mine.filter((t) => t.status === 'awaiting-approval' && (!o.approve || mcpWaiting(t)));
      // Done when nothing can move without you: finished, blocked by a failed step, or waiting for your review.
      if (open.length === blocked.length + waiting.length && !mine.some((t) => t.status === 'failed' && t.retryNote?.startsWith('retrying') && !t.retriedBy)) return mine;
      if (Date.now() > end) throw new KoyError(`Timed out waiting for ${open.map((t) => `${t.id} (${t.status})`).join(', ')}`, 408, 'TIMEOUT');
      await new Promise((r) => setTimeout(r, o.pollMs ?? 500));
    }
  }

  // ── troubleshooting, performance, memory ──────────────────────────────────────────────────────────────────
  /** Scan this project (no argument), fix a GitHub issue (a number), or handle known vulnerabilities ('security'). */
  async troubleshoot(target?: number | 'security'): Promise<LoopRun> {
    const options: Record<string, string> = target === 'security' ? { security: '1' } : typeof target === 'number' ? { issue: String(target) } : {};
    return this.request<LoopRun>('POST', '/loops', { loop: 'troubleshoot', goal: '', options });
  }
  /** KOY improving itself: signals → backlog and proposals (Product Owner) → low-risk fixes → check → report. */
  async improve(options: { autoMerge?: boolean; github?: boolean } = {}): Promise<LoopRun> {
    const o: Record<string, string> = {};
    if (options.autoMerge === false) o['auto-merge'] = 'off';
    if (options.github === false) o.github = 'off';
    return this.request<LoopRun>('POST', '/loops', { loop: 'improve', goal: '', options: o });
  }
  loop(id: string) { return this.request<LoopRun>('GET', `/loops/${id}`); }
  /** Wait for a loop run to finish (approving its changes with `approve`). */
  // ── pipelines (koy.yaml) ──────────────────────────────────────────────────────────────────────────────────
  /** The project's pipelines and whether their steps are approved. */
  pipelines() { return this.request<Pipeline[]>('GET', '/pipelines'); }
  /** Run a pipeline (each step a task). `approve` approves its commands (needed once, and after koy.yaml changes them). */
  runPipeline(name: string, o: { approve?: boolean; only?: string; from?: string } = {}) { return this.request<PipelineRun>('POST', `/pipelines/${encodeURIComponent(name)}/run`, o); }
  pipelineRun(id: string) { return this.request<PipelineRun>('GET', `/pipeline-runs/${id}`); }
  /** Wait for a pipeline run to finish; `onStep` sees every step change. */
  async waitForPipeline(id: string, o: { timeoutMs?: number; pollMs?: number; onStep?: (s: PipelineRun['steps'][number], run: PipelineRun) => void } = {}): Promise<PipelineRun> {
    const end = Date.now() + (o.timeoutMs ?? 6 * 3600_000); const seen = new Map<string, string>();
    for (;;) {
      const run = await this.pipelineRun(id);
      for (const s of run.steps) if (seen.get(s.id) !== s.status) { seen.set(s.id, s.status); o.onStep?.(s, run); }
      if (run.status !== 'running') return run;
      if (Date.now() > end) throw new KoyError(`Timed out waiting for ${id}`, 408, 'TIMEOUT');
      await new Promise((r) => setTimeout(r, o.pollMs ?? 1000));
    }
  }

  async waitForLoop(id: string, o: WaitOptions = {}): Promise<LoopRun> {
    const end = Date.now() + (o.timeoutMs ?? 30 * 60_000);
    for (;;) {
      const run = await this.loop(id);
      if (!['running', 'awaiting-input'].includes(run.status)) return run;
      if (o.approve) for (const s of run.steps.filter((x) => x.taskId && ['waiting', 'running'].includes(x.status))) {
        const t = await this.task(s.taskId!); if (t.status === 'awaiting-approval') await this.approve(t.id, o);
      }
      if (run.status === 'awaiting-input' && !o.approve) return run;
      if (Date.now() > end) throw new KoyError(`Timed out waiting for ${id}`, 408, 'TIMEOUT');
      await new Promise((r) => setTimeout(r, o.pollMs ?? 500));
    }
  }
  /** How much the agents have learned (counts only). */
  memory() { return this.request<{ enabled: boolean; preferences: number; projectFacts: number; skills: number; lessons: number }>('GET', '/memory'); }
  settings(patch?: Record<string, unknown>) { return patch ? this.request('PATCH', '/settings', patch) : this.request('GET', '/settings'); }

  // ── tasks: archive and Trash; every project ──────────────────────────────────────────────────────────────
  /** Archived tasks, or those in the Trash. */
  shelved(which: 'archived' | 'trash', f: Omit<TaskFilter, 'status'> = {}) { return this.tasks({ ...f, status: which }); }
  archive(id: string) { return this.request<Task>('POST', `/tasks/${id}/archive`); }
  trash(id: string) { return this.request<Task>('POST', `/tasks/${id}/trash`); }
  restore(id: string) { return this.request<Task>('POST', `/tasks/${id}/restore`); }
  /** Delete every task in the Trash for good. */
  emptyTrash() { return this.request<{ deleted: number }>('DELETE', '/tasks/trash'); }
  /** Archive old finished tasks and move old archived ones to the Trash now (Settings → Tasks). */
  housekeeping() { return this.request<{ archived: number; trashed: number }>('POST', '/tasks/housekeeping'); }
  /** Every open and recent project's tasks (no project needed). */
  tasksEverywhere() { return this.request<{ project: { path: string; name: string; id: string | null }; tasks: TaskListItem[] }[]>('GET', '/tasks/everywhere'); }

  // ── agents: the team report and skills ───────────────────────────────────────────────────────────────────
  /** Each agent's outcomes, speed, failure reasons, strengths, weaknesses and suggested skills. */
  report() { return this.request<AgentReport[]>('GET', '/agents/report'); }
  /** Give an agent a skill in this project. */
  addSkill(agent: string, text: string) { return this.request<{ ok: boolean; skills: number }>('POST', `/agents/${agent}/skills`, { text }); }

  // ── pipelines: create, edit, delete ──────────────────────────────────────────────────────────────────────
  savePipeline(name: string, p: { description?: string; steps: { name?: string; run: string; agent?: string; timeout?: number; secrets?: string[] }[] }) { return this.request<Pipeline>('PUT', `/pipelines/${encodeURIComponent(name)}`, p); }
  deletePipeline(name: string) { return this.request<{ ok: true }>('DELETE', `/pipelines/${encodeURIComponent(name)}`); }
  pipelineSuggestions() { return this.request<{ name: string; description: string; steps: { name: string; run: string; agent: string }[] }[]>('GET', '/pipelines/suggestions'); }
  schedulePipeline(name: string, cron: string | null) { return this.request<Pipeline>('PUT', `/pipelines/${encodeURIComponent(name)}/schedule`, { cron }); }

  // ── AIOps › Monitor and its incidents ────────────────────────────────────────────────────────────────────
  monitor() { return this.request<MonitorStatus>('GET', '/monitor'); }
  setMonitor(c: Partial<MonitorConfig>) { return this.request<MonitorConfig>('PUT', '/monitor', c); }
  checkApp() { return this.request<{ health: 'up' | 'down' | 'off'; logErrors: number }>('POST', '/monitor/check'); }
  fixIncident(id: string) { return this.request<Incident>('POST', `/monitor/incidents/${id}/fix`); }
  dismissIncident(id: string) { return this.request<Incident>('POST', `/monitor/incidents/${id}/dismiss`); }

  // ── your account, plan and access tokens ─────────────────────────────────────────────────────────────────
  account() { return this.request<AccountStatus>('GET', '/account'); }
  /** Start signing in with KOY ID: open the returned URL (KOY ID's sign-in page) in a browser on this computer. */
  signIn() { return this.request<{ url: string }>('POST', '/account/sign-in'); }
  signOut() { return this.request<AccountStatus>('POST', '/account/sign-out'); }
  /** Install a licence given by hand (Afliz-signed). */
  installLicense(license: string) { return this.request<AccountStatus>('POST', '/account/license', { license }); }
  refreshPlan() { return this.request<AccountStatus>('POST', '/account/refresh'); }
  plans() { return this.request<{ plans: { id: string; name: string; amount: number; currency: string; interval: string; trialDays: number | null }[]; upgradeUrl: string; manageUrl: string }>('GET', '/account/plans'); }
  accessTokens() { return this.request<{ id: string; name: string; createdAt: string; lastUsed: string | null }[]>('GET', '/account/tokens'); }
  /** A new access token (KOY Pro) — returned once. */
  /** Set a secret (an API key, a token) in the system keychain — the gateway takes these only from the afliz CLI. */
  setSecret(slot: string, value: string) { return this.request<{ ok: boolean; message: string }>('PUT', `/secrets/${encodeURIComponent(slot)}`, { value }); }
  createAccessToken(name: string) { return this.request<{ id: string; name: string; token: string; createdAt: string }>('POST', '/account/tokens', { name }); }
  revokeAccessToken(id: string) { return this.request<{ ok: true }>('DELETE', `/account/tokens/${id}`); }

  /** Scan the whole project: checks (tests, lint, typecheck, build), security (npm audit, Dependabot) and performance. */
  scan(o: { security?: boolean; perf?: boolean } = {}) { return this.request<{ ok: boolean; problems: string[]; report: string; taskId: string | null; checks: { command: string; ok: boolean; seconds: number }[] }>('POST', '/scan', o); }

  // ── the desk (Afliz only): the KOY products board and reviewed pull requests ─────────────────────────────
  /** Items awaiting approval (with their validation reports), reviewed pull requests into develop, and what the desk did since `since` (ms). */
  desk(since?: number) { return this.request<DeskView>('GET', `/desk${since ? `?since=${since}` : ''}`); }
  /** Approve (→ Backlog), decline (→ Won't do) or undo (→ Awaiting approval) a board item. */
  deskDecide(item: string, decision: 'approve' | 'decline' | 'undo', by: 'app' | 'mail' | 'telegram' = 'app') { return this.request<{ ok: true; status: string; event: DeskEvent }>('POST', `/desk/items/${encodeURIComponent(item)}/decide`, { decision, by }); }
  /** Merge a reviewed pull request into develop (only the commit `sha`), decline it, or read its details. Merges are never automatic. */
  deskPr(repo: string, number: number, choice: 'merge' | 'decline' | 'details', sha?: string, by: 'app' | 'mail' | 'telegram' = 'app') { return this.request<any>('POST', '/desk/prs/decide', { repo, number, sha, choice, by }); }
  /** Switch Auto-approve on or off (board items only; merges stay manual). */
  deskAutoApprove(on: boolean) { return this.request<{ autoApprove: boolean }>('PUT', '/desk/settings', { autoApprove: on }); }
  /** Run Auto-approve now. */
  deskAutoApproveRun() { return this.request<{ events: DeskEvent[] }>('POST', '/desk/auto-approve/run'); }
  /** Connection requests waiting for you, and the apps connected to the desk. */
  deskPairs() { return this.request<{ id: string; name: string; code: string; at: number }[]>('GET', '/desk/pairs'); }
  deskAnswer(id: string, allow: boolean) { return this.request<{ ok: true; status: string }>('POST', `/desk/pairs/${encodeURIComponent(id)}/answer`, { allow }); }
  deskClients() { return this.request<{ id: string; name: string; createdAt: string; lastUsed: string | null }[]>('GET', '/desk/clients'); }
  deskDisconnect(id: string) { return this.request<{ ok: true }>('DELETE', `/desk/clients/${encodeURIComponent(id)}`); }

  // ── terminals (the app's terminal panel) ─────────────────────────────────────────────────────────────────
  terminals() { return this.request<TerminalInfo[]>('GET', '/terminals'); }
}

/** Something the desk did. */
export interface DeskEvent { id: string; kind: 'auto-approved' | 'approved' | 'declined' | 'undone' | 'merged' | 'pr-declined'; repo: string; number: number; title: string; url: string; by: string; at: number; item?: string }
export interface DeskItem { id: string; status: string | null; kind: string | null; product: string | null; repo: string; number: number; title: string; url: string; report: string | null; autoOk: boolean; waitsBecause: string | null }
export interface DeskPr { repo: string; number: number; title: string; sha: string; url: string; base: string; additions: number; deletions: number; changedFiles: number; mergeable: boolean | null; review: string | null }
export interface DeskView { available: boolean; autoApprove?: boolean; github?: boolean; board?: string; items?: DeskItem[]; prs?: DeskPr[]; events?: DeskEvent[]; error?: string | null; now?: number }

/** Task ids a chat reply created ("Created **t-4**", "1. **t-5** · Implement …"). */
export function taskIdsIn(reply: string): string[] {
  return [...new Set([...reply.matchAll(/(?:Created \*\*|^\d+\. \*\*|^\*\*)(t-\d+)\*\*/gm)].map((m) => m[1]!))];
}
