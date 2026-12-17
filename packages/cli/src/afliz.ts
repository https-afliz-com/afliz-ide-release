/**
 * afliz — KOY IDE 2 without the window. Runs the same gateway, Orchestrator and agents as the desktop app, either
 * in this process (headless; default) or against a running gateway (--url / KOY_URL + KOY_TOKEN).
 *
 *   afliz serve                          headless gateway for other tools (prints its URL and token)
 *   afliz new "<what to build>"          start a new project and hand it to the Orchestrator
 *   afliz chat "<message>"               talk to the Orchestrator in this project
 *   afliz task "<goal>" [--agent a]      one agent task (numbered requirements become a plan)
 *   afliz tasks | show <id> | approve <id>
 *   afliz troubleshoot [<issue>|security] · afliz improve · afliz perf [what] · afliz status
 *   afliz pipelines · afliz pipeline <name> [--only s] [--from s] [--yes] · afliz smoke
 */
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { KoyClient, KoyError, mcpWaiting, type Task } from '@koy/sdk';
import { startHeadless } from '@koy/sdk/headless';

declare const AFLIZ_VERSION: string; declare const AFLIZ_EDITION: string;
const VERSION = typeof AFLIZ_VERSION === 'string' ? AFLIZ_VERSION : 'dev';
/** The release edition has no sandbox (no stub model, no demo data); the development build in this repository does. */
const PRODUCTION = typeof AFLIZ_EDITION === 'string' && AFLIZ_EDITION === 'production';

const HELP = `afliz ${VERSION} — KOY IDE 2 from the command line

Usage: afliz <command> [arguments] [options]

Commands
  serve                       Run a headless KOY gateway (for the SDK, CI or a remote app)
  new "<description>"         Start a new project for it and send it to the Orchestrator
  chat "<message>"            Send a message (or a /command) to the Orchestrator
  task "<goal>"               Create an agent task (numbered requirements 1. 2. 3. become a plan)
  tasks                       List tasks (--status active|review|done|failed|drafted|archived|trash, --agent, --q;
                              --everywhere: every recent project's tasks, no project needed)
  archive|trash|restore <id>  Archive a finished task, move it to the Trash, or bring it back
  empty-trash                 Delete every task in the Trash for good
  show <task-id>              A task's status, result and evidence
  approve <task-id>           Apply & commit its staged change, then approve it
  troubleshoot [<issue>|security]  Scan this project / fix a GitHub issue / handle vulnerabilities
  improve                     KOY improves itself: backlog, proposals with mockups, low-risk fixes (--auto-merge off)
  scan                        Scan the whole project: checks, security and performance (--no-security, --no-perf)
  report                      The team report: each agent's strengths, weaknesses and suggested skills
  skill <agent> "<text>"      Give an agent a skill in this project
  monitor [on|off|check|fix <id>|dismiss <id>]  AIOps › Monitor (--health-url <url>, --log-file <path>)
  account [sign-in|sign-out|refresh|plans|license <file>]  Your KOY account and plan
  tokens [create <name>|revoke <id>]            Access tokens (KOY Pro) for the CLI, the SDK and CI
  secret set <slot>                            Enter a secret (API key, token) — hidden, kept in the system keychain.
                                               Slots: provider:<id>, github:token, github:oauth-secret, jira:client-secret,
                                               app:<app>:<field>, pipeline:<project>:<name>. KOY never asks for one in the app.
  perf [what to measure]      Quality measures this project's performance
  pipelines                   The project's pipelines (koy.yaml → pipelines)
  secret <NAME>               Set a pipeline secret (e.g. RELEASES_TOKEN): typed without echo, stored encrypted
  pipeline <name>             Run one: each step is a task; stops at the first failure (--only <step>, --from <step>)
  smoke                       The project's "smoke" pipeline (KOY IDE 2: smoke-test a packaged build — only from here)
  status                      Gateway, project, tasks and what the agents learned
  desk [approve|decline|undo <item>|merge|decline-pr <repo#n>|auto-approve on|off|pairs|allow|deny <id>|apps]
                              Afliz only: the KOY products board's approvals and reviewed pull requests (merges stay manual)

Options
  --project <dir>   Project folder (default: the current folder)
  --dir <dir>       Where "new" creates the project folder (default ~/KOY Projects)
  --agent <key>     Agent for "task" (explore, implement, troubleshoot, quality, aiops)
  --do "<label>"    After "chat"/"new": run the reply's action, e.g. --do "Run plan"
  --wait            Wait until the work is finished
  --approve         With --wait: apply & commit changes as they are ready (you review the diff in the output)
  --trust           Grant Workspace Trust to a folder KOY hasn't seen (agents may only work in trusted folders)
  --yes             Approve a pipeline's commands (asked once per project, and again when koy.yaml changes them)
  --no-watch        Don't wait for AIOps' GitHub watches after a pipeline
  --json            Machine-readable output
  --url <url> / --token <t>   Use a running gateway (or KOY_URL / KOY_TOKEN); otherwise afliz runs one itself
  --data <dir>      Headless data folder (default ~/.koy/headless; or KOY_DATA_DIR)
  --headless        Don't use a running KOY IDE 2 app (by default afliz works through it, so everything shows in the app)
${PRODUCTION ? '' : '  --sandbox         Stub model and demo data — development builds only, for trying afliz and for tests\n'}  --port <n> --host <h>       For "serve" (default 127.0.0.1:4317)
`;

interface Args { _: string[]; [k: string]: string | boolean | string[] }
function parse(argv: string[]): Args {
  const a: Args = { _: [] };
  for (let i = 0; i < argv.length; i++) {
    const x = argv[i]!;
    if (x.startsWith('--')) { const k = x.slice(2); const v = argv[i + 1]; if (v !== undefined && !v.startsWith('--') && !['wait', 'approve', 'trust', 'json', 'sandbox', 'help', 'version', 'quiet', 'yes', 'no-watch', 'headless', 'everywhere', 'no-security', 'no-perf'].includes(k)) { a[k] = v; i++; } else a[k] = true; }
    else a._.push(x);
  }
  return a;
}
/** A value typed without echo (a TTY), or read from a pipe — never shown. */
function readSecret(prompt: string): Promise<string> {
  return new Promise((resolve) => {
    const input = process.stdin; let v = '';
    if (!input.isTTY) {
      // Piped in, or a terminal without a pseudo-terminal (KOY's PowerShell on Windows): the first line is the secret.
      // In KOY's terminal the app hides what you type after this prompt.
      if (process.env.KOY_TERMINAL) process.stderr.write(prompt);
      let done = false; const finish = () => { if (done) return; done = true; input.pause(); input.removeAllListeners('data'); if (process.env.KOY_TERMINAL) process.stderr.write('\n'); resolve(v.split(/\r?\n/)[0]!.trim()); };
      input.setEncoding('utf8'); input.on('data', (c: string) => { v += c; if (/\r|\n/.test(v)) finish(); }); input.on('end', finish); return;
    }
    process.stderr.write(prompt); input.setRawMode(true); input.resume(); input.setEncoding('utf8');
    const on = (c: string) => {
      for (const ch of c) {
        if (ch === '\r' || ch === '\n') { input.setRawMode(false); input.pause(); input.off('data', on); process.stderr.write('\n'); return resolve(v); }
        if (ch === '\u0003') { input.setRawMode(false); process.stderr.write('\n'); process.exit(130); }
        if (ch === '\u007f') v = v.slice(0, -1); else v += ch;
      }
    };
    input.on('data', on);
  });
}
const str = (v: unknown) => (typeof v === 'string' ? v : undefined);
const out = (json: boolean, data: unknown, text: () => string) => { process.stdout.write(json ? `${JSON.stringify(data, null, 2)}\n` : `${text()}\n`); };
/** Chat Markdown → terminal text (bold and code marks dropped, buttons listed). */
const plain = (s: string) => s.replace(/\*\*([^*]+)\*\*/g, '$1').replace(/`([^`]+)`/g, '$1').replace(/^_([^_].*)_$/gm, '$1');
const line = (t: Pick<Task, 'id' | 'status' | 'role' | 'goal'>) => `${t.id.padEnd(6)} ${t.status.padEnd(18)} ${t.role.padEnd(13)} ${t.goal}`;

/** The KOY IDE 2 app running on this computer, if any: it announces its gateway in its data folder while it runs. */
/** The app profiles that may have a running gateway's gateway.json, like the gateway's own afliz looks: KOY IDE 2
 * (`KOY IDE 2`), side-by-side editions (`KOY IDE …`), builds from before the rename (`KOY`) and development runs. */
function appProfiles(base: string, list: (dir: string) => string[] = (d) => { try { return fs.readdirSync(d); } catch { return []; } }): string[] {
  const editions = list(base).filter((n) => n.startsWith('KOY IDE')).sort((a, b) => (a === 'KOY IDE 2' ? -1 : b === 'KOY IDE 2' ? 1 : a.localeCompare(b)));
  return [...editions, 'KOY', path.join('@koy', 'desktop')];
}

async function runningApp(): Promise<{ url: string; token: string; version: string } | null> {
  const home = os.homedir();
  const base = process.platform === 'darwin' ? path.join(home, 'Library', 'Application Support') : process.platform === 'win32' ? (process.env.APPDATA ?? path.join(home, 'AppData', 'Roaming')) : (process.env.XDG_CONFIG_HOME ?? path.join(home, '.config'));
  for (const dir of appProfiles(base)) {
    try {
      const g = JSON.parse(await import('node:fs').then((fs) => fs.readFileSync(path.join(base, dir, 'koy', 'gateway.json'), 'utf8')));
      try { process.kill(g.pid, 0); } catch { continue; } // the app quit without cleaning up
      const h = await fetch(`${g.url}/api/v1/health`, { signal: AbortSignal.timeout(2000) }).then((r) => r.ok).catch(() => false);
      if (h) return g;
    } catch { /* not running */ }
  }
  return null;
}

async function connect(a: Args): Promise<{ koy: KoyClient; close(): Promise<void>; headless: boolean }> {
  const url = str(a.url) ?? process.env.KOY_URL; const token = str(a.token) ?? process.env.KOY_TOKEN;
  if (url) {
    if (!token) throw new KoyError('--url needs a token: --token <t> or KOY_TOKEN', 2, 'NO_TOKEN');
    return { koy: new KoyClient({ url, token }), close: async () => {}, headless: false };
  }
  // KOY IDE 2 is open: work through it — tasks, pipelines and watches show in the app and use its GitHub sign-in.
  if (!a.headless && !a.sandbox && !a.data && !process.env.KOY_DATA_DIR) {
    const g = await runningApp();
    if (g) { if (!a.json && !a.quiet) process.stderr.write(`afliz: using the running KOY IDE 2 (v${g.version}) — everything shows in the app (--headless runs separately)\n`); return { koy: new KoyClient({ url: g.url, token: g.token }), close: async () => {}, headless: false }; }
  }
  const h = await startHeadless({ sandbox: !!a.sandbox, dataDir: str(a.data) ?? process.env.KOY_DATA_DIR ?? path.join(os.homedir(), '.koy', a.sandbox ? 'headless-sandbox' : 'headless'), version: VERSION });
  return { koy: h.client, close: h.close, headless: true };
}

async function main(argv: string[]): Promise<number> {
  const a = parse(argv); const json = !!a.json; const [cmd, ...rest] = a._;
  if (a.version) { console.log(PRODUCTION ? VERSION : `${VERSION} (development build)`); return 0; }
  if (a.sandbox && PRODUCTION) throw new KoyError('--sandbox is not available in the release build: it has no stub model or demo data. Every answer comes from your models.', 2, 'NO_SANDBOX');
  if (!cmd || a.help || cmd === 'help') { process.stdout.write(HELP); return 0; }

  if (cmd === 'serve') {
    const token = str(a.token) ?? process.env.KOY_TOKEN;
    const h = await startHeadless({ sandbox: !!a.sandbox, port: Number(a.port ?? process.env.KOY_PORT ?? 4317), host: str(a.host) ?? '127.0.0.1', token,
      dataDir: str(a.data) ?? process.env.KOY_DATA_DIR ?? path.join(os.homedir(), '.koy', a.sandbox ? 'headless-sandbox' : 'headless'), version: VERSION });
    out(json, { url: h.url, token: a.quiet ? undefined : h.token }, () => `KOY gateway (headless${a.sandbox ? ', sandbox' : ''}) on ${h.url}\n  API docs : ${h.url}/api/v1/docs\n  Token    : ${a.quiet ? '(hidden — set KOY_TOKEN to choose it)' : h.token}\nStop with Ctrl+C.`);
    await new Promise<void>((res) => { const stop = () => void h.close().then(res); process.once('SIGINT', stop); process.once('SIGTERM', stop); });
    return 0;
  }

  const c = await connect(a);
  c.koy.client = 'cli'; // the gateway answers some things (the Analytics agent) only to the CLI
  try {
    const { koy } = c;
    const project = async () => koy.openProject(path.resolve(str(a.project) ?? process.cwd()), { trust: !!a.trust });
    const progress = (t: Task) => { if (!json) process.stderr.write(`  ${line(t)}${t.status === 'failed' ? `\n         ${t.nextAction}${t.retryNote ? ` — ${t.retryNote}` : ''}` : ''}\n`); };
    const finish = async (ids: string[]) => {
      if (!a.wait || !ids.length) return null;
      const done = await koy.waitForTasks(ids, { approve: !!a.approve, onStatus: progress });
      return done;
    };

    switch (cmd) {
      case 'new': case 'chat': {
        const text = rest.join(' ').trim(); if (!text) throw new KoyError(`Usage: afliz ${cmd} "<${cmd === 'new' ? 'what to build' : 'message'}>"`, 2);
        const p = cmd === 'new' ? await koy.createProject(text, { parentDir: str(a.dir), trust: !!a.trust || !!a.yes }) : await project();
        const r = await koy.chat(text);
        let ids = r.taskIds;
        if (str(a.do)) ids = [...ids, ...(await koy.runAction(r.actions, str(a.do)!))];
        const done = await finish(ids);
        out(json, { project: p, reply: r.reply, actions: r.actions, tasks: done ?? ids }, () => [
          ...(cmd === 'new' ? [`New project: ${p.path}`, ...('warning' in p && p.warning ? [`⚠ ${p.warning}`] : []), ''] : []), plain(r.reply),
          ...(r.actions.length ? ['', 'Actions (afliz chat … --do "<label>"):', ...r.actions.map((x) => `  • ${x.label}`)] : []),
          ...(done ? ['', 'Tasks:', ...done.map((t) => `  ${line(t)}`)] : ids.length ? ['', `Tasks: ${ids.join(', ')}`] : []),
        ].join('\n'));
        return done?.some((t) => t.status === 'failed' && !t.retriedBy) ? 1 : 0;
      }
      case 'task': {
        await project();
        const goal = rest.join(' ').trim(); if (!goal) throw new KoyError('Usage: afliz task "<goal>" [--agent <key>]', 2);
        const r = await koy.chat(`/task ${str(a.agent) ? `--agent ${str(a.agent)} ` : ''}${goal}`);
        if (!r.taskIds.length) throw new KoyError(plain(r.reply), 1, 'NOT_CREATED');
        const done = await finish(r.taskIds);
        out(json, done ?? r.taskIds, () => [plain(r.reply), ...(done ? ['', ...done.map((t) => `${line(t)}${t.result?.summary ? `\n         ${t.result.summary.split('\n')[0]}` : ''}`)] : [])].join('\n'));
        return done?.some((t) => t.status === 'failed' && !t.retriedBy) ? 1 : 0;
      }
      case 'tasks': {
        if (a.everywhere) {
          const all = await koy.tasksEverywhere();
          out(json, all, () => all.map((g) => [`${g.project.name}  (${g.project.path})`, ...(g.tasks.length ? g.tasks.slice(0, 15).map((t) => `  ${line(t)}`) : ['  no tasks'])].join('\n')).join('\n\n') || 'No recent projects.');
          return 0;
        }
        await project();
        const list = await koy.tasks({ ...(str(a.status) ? { status: str(a.status)! } : {}), ...(str(a.agent) ? { agent: str(a.agent)! } : {}), ...(str(a.q) ? { q: str(a.q)! } : {}) });
        out(json, list, () => (list.length ? list.map((t) => line(t)).join('\n') : 'No tasks match.'));
        return 0;
      }
      case 'archive': case 'trash': case 'restore': {
        await project(); const t = await (cmd === 'archive' ? koy.archive(rest[0] ?? '') : cmd === 'trash' ? koy.trash(rest[0] ?? '') : koy.restore(rest[0] ?? ''));
        out(json, t, () => `${line(t)} — ${cmd === 'archive' ? 'archived' : cmd === 'trash' ? 'in the Trash' : 'restored'}`); return 0;
      }
      case 'empty-trash': { await project(); const r = await koy.emptyTrash(); out(json, r, () => `Deleted ${r.deleted} task(s) for good`); return 0; }
      case 'scan': {
        await project();
        process.stderr.write('afliz: scanning — checks, security and performance (this runs the project\'s tests and build)…\n');
        const r = await koy.scan({ security: !a['no-security'], perf: !a['no-perf'] });
        out(json, r, () => plain(r.report) + (r.taskId ? `\n\nSaved as task ${r.taskId}.` : ''));
        return r.ok ? 0 : 1;
      }
      case 'report': {
        await project(); const rs = (await koy.report()).filter((r) => r.tasks);
        out(json, rs, () => rs.length ? rs.map((r) => [`${r.key.padEnd(14)} ${String(r.tasks).padStart(4)} tasks · ${r.successRate === null ? '—' : `${Math.round(r.successRate * 100)}%`} done · ${r.skills} skills`,
          ...r.strengths.map((s) => `  + ${s}`), ...r.weaknesses.map((w) => `  - ${w}`), ...r.suggestedSkills.map((s) => `  > skill: ${s}`)].join('\n')).join('\n') : 'No agent has worked in this project yet.');
        return 0;
      }
      case 'skill': {
        await project(); const [agent, ...words] = rest; const r = await koy.addSkill(agent ?? '', words.join(' '));
        out(json, r, () => `${agent} has ${r.skills} skill(s) now`); return 0;
      }
      case 'monitor': {
        await project(); const [sub, id] = rest;
        if (sub === 'on' || sub === 'off' || a['health-url'] !== undefined || a['log-file'] !== undefined) {
          const cur = (await koy.monitor()).config;
          const c = await koy.setMonitor({ ...(sub ? { enabled: sub === 'on' } : {}), app: { ...cur.app, ...(a['health-url'] !== undefined ? { healthUrl: str(a['health-url']) || null } : {}), ...(a['log-file'] !== undefined ? { logFile: str(a['log-file']) || null } : {}) } });
          out(json, c, () => `Monitor ${c.enabled ? 'on' : 'off'} · KOY ${c.koy ? '✓' : '–'} · CI ${c.ci ? '✓' : '–'} · app ${c.app.healthUrl ?? '—'}${c.app.logFile ? ` + ${c.app.logFile}` : ''} · fix by itself ${c.autoFix ? `(max ${c.maxFixesPerDay}/day)` : 'off'}`); return 0;
        }
        if (sub === 'check') { const r = await koy.checkApp(); out(json, r, () => `App health: ${r.health} · new error lines: ${r.logErrors}`); return r.health === 'down' ? 1 : 0; }
        if (sub === 'fix' || sub === 'dismiss') { const i = sub === 'fix' ? await koy.fixIncident(id ?? '') : await koy.dismissIncident(id ?? ''); out(json, i, () => `${i.id} ${i.status} — ${i.title}`); return 0; }
        const st = await koy.monitor();
        out(json, st, () => [`Monitor ${st.config.enabled ? 'on' : 'off'}`, ...st.incidents.slice(0, 15).map((i) => `  ${i.id.padEnd(7)} ${i.status.padEnd(9)} ${i.source.padEnd(4)} ${i.count}×  ${i.title}`)].join('\n'));
        return 0;
      }
      case 'account': {
        const sub = rest[0];
        if (sub === 'sign-in') { const r = await koy.signIn(); out(json, r, () => `Open this in your browser to sign in with KOY ID:\n${r.url}`); return 0; }
        if (sub === 'sign-out') { const s = await koy.signOut(); out(json, s, () => 'Signed out.'); return 0; }
        if (sub === 'license') {
          // A licence token, or a file with one (node scripts/afliz-signature.mjs license … > koy.license).
          const raw = rest[1] ?? ''; const fs = await import('node:fs');
          const s = await koy.installLicense(fs.existsSync(raw) ? fs.readFileSync(raw, 'utf8') : raw);
          out(json, s, () => `Licence installed: plan ${s.plan} (${s.features.join(', ')}) until ${s.licenseExpires?.slice(0, 10)}`); return 0;
        }
        if (sub === 'plans') { const p = await koy.plans(); out(json, p, () => [...p.plans.map((x) => `${x.name}: ${(x.amount / 100).toFixed(2)} ${x.currency.toUpperCase()} / ${x.interval}${x.trialDays ? ` (${x.trialDays} days free)` : ''}`), `Upgrade: ${p.upgradeUrl}`].join('\n')); return 0; }
        const s = sub === 'refresh' ? await koy.refreshPlan() : await koy.account();
        out(json, s, () => `${s.signedIn ? s.user?.email ?? s.user?.uid : 'Not signed in'} · plan ${s.plan}${s.features.length ? ` (${s.features.join(', ')})` : ''}${s.licenseExpires ? ` · licence until ${s.licenseExpires.slice(0, 10)}` : ''}`);
        return 0;
      }
      case 'secret': {
        const [sub, slot] = rest;
        // `afliz secret <NAME>` (UPPER_CASE, e.g. RELEASES_TOKEN): a pipeline secret of this project — typed here without
        // echo (or piped in), stored encrypted, given only to the pipeline steps that ask for it, never printed.
        if (sub && /^[A-Z][A-Z0-9_]{1,63}$/.test(sub)) {
          await project();
          const value = await readSecret(`${sub} (input hidden; paste and press Enter): `);
          await koy.request('PUT', `/pipeline-secrets/${sub}`, { value });
          process.stdout.write(value.trim() ? `${sub} saved — encrypted, given only to the pipeline steps that ask for it.\n` : `${sub} removed.\n`);
          return 0;
        }
        if ((sub !== 'set' && sub !== 'delete') || !slot) throw new KoyError('Usage: afliz secret set <slot>  (e.g. provider:deepseek, github:token), or afliz secret <NAME> for a pipeline secret (e.g. RELEASES_TOKEN)', 2, 'USAGE');
        const value = sub === 'delete' ? '' : await readSecret(`${slot} (input hidden; paste and press Enter): `);
        if (sub === 'set' && !value) throw new KoyError('Nothing entered — the secret is unchanged', 2, 'EMPTY');
        const r = await koy.setSecret(slot, value);
        out(json, r, () => r.message); return 0;
      }
      case 'tokens': {
        const [sub, arg] = rest;
        if (sub === 'create') { const t = await koy.createAccessToken(arg ?? 'cli'); out(json, t, () => `${t.name}: ${t.token}\n(shown once — use it as KOY_TOKEN)`); return 0; }
        if (sub === 'revoke') { await koy.revokeAccessToken(arg ?? ''); out(json, { ok: true }, () => `Revoked ${arg}`); return 0; }
        const l = await koy.accessTokens(); out(json, l, () => l.map((t) => `${t.id}  ${t.name.padEnd(16)} created ${t.createdAt.slice(0, 10)}${t.lastUsed ? ` · used ${t.lastUsed.slice(0, 10)}` : ''}`).join('\n') || 'No access tokens.');
        return 0;
      }
      case 'desk': {
        const [sub, arg, arg2] = rest;
        const usage = 'Usage: afliz desk [approve|decline|undo <item>] [merge|decline-pr <owner/repo#n> [<sha>]] [auto-approve on|off] [pairs] [allow|deny <id>] [apps]';
        if (!sub) {
          const d = await koy.desk();
          if (!d.available) throw new KoyError('The desk is for Afliz only (it needs the Afliz business signature on this computer).', 1, 'NOT_AVAILABLE');
          out(json, d, () => [`Auto-approve: ${d.autoApprove ? 'on' : 'off'} · merges: always yours`, ...(d.error ? [`! ${d.error}`] : []),
            '', 'Awaiting approval:', ...(d.items!.length ? d.items!.map((i) => `  ${i.id}  ${i.repo.split('/')[1]}#${i.number} ${i.title}${i.autoOk ? '' : `  (waits: ${i.waitsBecause})`}`) : ['  none']),
            '', 'Reviewed, ready to merge:', ...(d.prs!.length ? d.prs!.map((p) => `  ${p.repo}#${p.number} ${p.title} · ${p.sha.slice(0, 7)} · Opus: ${(p.review ?? 'no review yet').split('\n')[0]}`) : ['  none'])].join('\n'));
          return 0;
        }
        if (['approve', 'decline', 'undo'].includes(sub)) { if (!arg) throw new KoyError(usage, 2, 'USAGE'); const r = await koy.deskDecide(arg, sub as 'approve'); out(json, r, () => `${r.event.repo.split('/')[1]}#${r.event.number} → ${r.status}`); return 0; }
        if (sub === 'merge' || sub === 'decline-pr') {
          const m = (arg ?? '').match(/^([\w.-]+\/[\w.-]+)#(\d+)$/); if (!m) throw new KoyError(usage, 2, 'USAGE');
          let sha: string | undefined = arg2;
          if (sub === 'merge' && !sha) sha = (await koy.desk()).prs?.find((p) => p.repo === m[1] && p.number === Number(m[2]))?.sha;
          const r = await koy.deskPr(m[1]!, Number(m[2]!), sub === 'merge' ? 'merge' : 'decline', sha); out(json, r, () => r.message); return 0;
        }
        if (sub === 'auto-approve') { if (arg !== 'on' && arg !== 'off') throw new KoyError(usage, 2, 'USAGE'); const r = await koy.deskAutoApprove(arg === 'on'); out(json, r, () => `Auto-approve is ${r.autoApprove ? 'on: clean, non-security items move to Backlog by themselves' : 'off: every item waits for you'}. Merges stay manual.`); return 0; }
        if (sub === 'pairs') { const l = await koy.deskPairs(); out(json, l, () => l.map((p) => `${p.id}  ${p.name}  code ${p.code}`).join('\n') || 'No app is asking to connect.'); return 0; }
        if (sub === 'allow' || sub === 'deny') { if (!arg) throw new KoyError(usage, 2, 'USAGE'); const r = await koy.deskAnswer(arg, sub === 'allow'); out(json, r, () => sub === 'allow' ? 'Connected.' : 'Denied.'); return 0; }
        if (sub === 'apps') { const l = await koy.deskClients(); out(json, l, () => l.map((c) => `${c.id}  ${c.name} · connected ${c.createdAt.slice(0, 10)}${c.lastUsed ? ` · used ${c.lastUsed.slice(0, 10)}` : ''}`).join('\n') || 'No app is connected.'); return 0; }
        throw new KoyError(usage, 2, 'USAGE');
      }
      case 'show': {
        await project(); const t = await koy.task(rest[0] ?? '');
        out(json, t, () => [line(t), `next: ${t.nextAction}`, `tests: ${t.evidence.tests}`, ...(t.evidence.filesChanged.length ? [`files: ${t.evidence.filesChanged.join(', ')}`] : []),
          ...(t.result?.summary ? ['', t.result.summary] : []), ...(t.result?.findings.length ? t.result.findings.map((f) => `  - ${f}`) : [])].join('\n'));
        return 0;
      }
      case 'approve': {
        await project(); const t = await koy.approve(rest[0] ?? '');
        out(json, t, () => `${line(t)}\n${mcpWaiting(t) ? 'Changes applied. The MCP calls it proposed still wait for you: run or decline each in KOY IDE 2 (Tasks), or with the SDK.' : 'Applied and approved.'}`);
        return 0;
      }
      case 'troubleshoot': {
        await project();
        const target = rest[0] === 'security' ? 'security' as const : rest[0] ? Number(rest[0].replace(/^#/, '')) : undefined;
        const run = await koy.troubleshoot(target);
        const fin = a.wait ? await koy.waitForLoop(run.id, { approve: !!a.approve }) : run;
        out(json, fin, () => [`${fin.id} ${fin.command} — ${fin.status}: ${fin.message}`, ...fin.steps.map((s) => `  ${s.status.padEnd(8)} ${s.label}${s.taskId ? ` · ${s.taskId}` : ''}${s.summary ? ` — ${s.summary.split('\n')[0]!.slice(0, 160)}` : ''}`)].join('\n'));
        return fin.status === 'failed' ? 1 : 0;
      }
      case 'analytics': {
        // Afliz's own development: the Afliz business signature on this computer (the gateway checks it).
        const [sub = 'summary', ...more] = rest;
        if (sub === 'summary') { const s = await koy.request('GET', '/analytics/summary'); out(json, s, () => [`${s.events} click(s) over ${s.days} day(s)${s.enabled ? '' : ' (usage sharing is off)'}`, `views: ${s.views.map((v: any) => `${v.key} ${v.count}`).join(', ') || '—'}`, `controls: ${s.targets.map((t: any) => `"${t.key}" ${t.count}`).join(', ') || '—'}`, `GA4: ${s.ga.ready ? `on (${s.ga.measurementId})` : 'off'}`].join('\n')); return 0; }
        if (sub === 'events') { const e = await koy.request('GET', `/analytics/events?limit=${Number(str(a.limit) ?? 200)}`); out(json, e, () => e.map((x: any) => `${x.ts}  ${x.view.padEnd(14)} ${x.target}`).join('\n') || 'No events'); return 0; }
        if (sub === 'clear') { const r = await koy.request('DELETE', '/analytics/events'); out(json, r, () => `Deleted ${r.deleted} event(s)`); return 0; }
        if (sub === 'insights') { const l = await koy.request('GET', '/analytics/insights'); out(json, l, () => l.map((i: any) => `${i.id}  ${i.at.slice(0, 10)}  [${i.source}] ${i.text.split('\n')[0]}`).join('\n') || 'No insights'); return 0; }
        if (sub === 'insight' && more[0] === 'add') { const i = await koy.request('POST', '/analytics/insights', { text: more.slice(1).join(' ') }); out(json, i, () => `Added ${i.id}`); return 0; }
        if (sub === 'insight' && more[0] === 'edit') { const i = await koy.request('PUT', `/analytics/insights/${more[1]}`, { text: more.slice(2).join(' ') }); out(json, i, () => `Updated ${i.id}`); return 0; }
        if (sub === 'insight' && (more[0] === 'rm' || more[0] === 'delete')) { await koy.request('DELETE', `/analytics/insights/${more[1]}`); out(json, { ok: true }, () => `Deleted ${more[1]}`); return 0; }
        if (sub === 'ga' && more[0] === 'test') { const r = await koy.request('POST', '/analytics/ga/test'); out(json, r, () => r.message); return r.ok ? 0 : 1; }
        if (sub === 'ga') {
          // The API secret is asked for hidden (--secret with no value), never taken from the command line.
          if (str(a.secret)) throw new KoyError('Pass --secret without a value: afliz asks for it (hidden) — secrets never go on the command line', 2, 'SECRET_ON_ARGV');
          const secret = a.secret ? await readSecret('Measurement Protocol API secret (input hidden): ') : undefined;
          const r = await koy.request('PUT', '/analytics/ga', { ...(str(a.id) !== undefined ? { measurementId: str(a.id) || null } : {}), ...(secret ? { apiSecret: secret } : {}) }); out(json, r, () => `GA4: ${r.ready ? `on (${r.measurementId})` : `off — measurement ID ${r.measurementId ?? 'not set'}, API secret ${r.secretSet ? 'set' : 'not set'}`}`); return 0; }
        if (sub === 'run') {
          // The Analytics agent: /improve from the CLI (its Analytics steps run only here).
          await project(); const run = await koy.improve({ autoMerge: str(a['auto-merge']) !== 'off', github: str(a.github) !== 'off' });
          const fin = a.wait ? await koy.waitForLoop(run.id, { approve: !!a.approve }) : run;
          out(json, fin, () => [`${fin.id} ${fin.command} — ${fin.status}: ${fin.message}`, ...fin.steps.map((s) => `  ${s.status.padEnd(8)} ${s.label}`)].join('\n'));
          return fin.status === 'failed' ? 1 : 0;
        }
        throw new KoyError('Usage: afliz analytics summary | events [--limit n] | clear | insights | insight add|edit|rm … | ga [--id G-…] [--secret] | ga test | run [--wait]', 2, 'USAGE');
      }
      case 'improve': {
        await project();
        const run = await koy.improve({ autoMerge: str(a['auto-merge']) !== 'off', github: str(a.github) !== 'off' });
        const fin = a.wait ? await koy.waitForLoop(run.id, { approve: !!a.approve }) : run;
        out(json, fin, () => [`${fin.id} ${fin.command} — ${fin.status}: ${fin.message}`, ...fin.steps.map((s) => `  ${s.status.padEnd(8)} ${s.label}${s.taskId ? ` · ${s.taskId}` : ''}${s.summary ? ` — ${s.summary.split('\n')[0]!.slice(0, 160)}` : ''}`)].join('\n'));
        return fin.status === 'failed' ? 1 : 0;
      }
      case 'perf': {
        await project();
        const r = await koy.chat(`/perf ${rest.join(' ')}`.trim());
        const done = await finish(r.taskIds);
        out(json, done ?? r.taskIds, () => [plain(r.reply), ...(done ? ['', ...done.map((t) => `${line(t)}\n${t.result?.summary ?? ''}`)] : [])].join('\n'));
        return 0;
      }
      case 'status': {
        const h = await koy.health(); const p = await project().catch((e: Error) => ({ error: e.message }));
        const tasks = 'error' in p ? [] : await koy.tasks(); const mem = await koy.memory();
        const count = (s: string[]) => tasks.filter((t) => s.includes(t.status)).length;
        out(json, { gateway: h, headless: c.headless, project: p, tasks: { total: tasks.length, active: count(['queued', 'running', 'paused', 'recovery-required']), review: count(['awaiting-approval']), done: count(['done']), failed: count(['failed', 'cancelled']) }, memory: mem },
          () => [`KOY ${h.version} (${h.env}${c.headless ? ', headless' : ''})`, 'error' in p ? `project: ${p.error}` : `project: ${p.path}`,
            `tasks: ${tasks.length} — ${count(['queued', 'running', 'paused', 'recovery-required'])} active, ${count(['awaiting-approval'])} to review, ${count(['done'])} done, ${count(['failed', 'cancelled'])} failed`,
            `agent memory: ${mem.enabled ? `${mem.preferences} preferences, ${mem.projectFacts} project notes, ${mem.skills} skills, ${mem.lessons} lessons` : 'off'}`].join('\n'));
        return 0;
      }
      case 'pipelines': {
        await project(); const ps = await koy.pipelines();
        out(json, ps, () => ps.length ? ps.map((p) => `${p.name}${p.description ? ` — ${p.description}` : ''}${p.approved ? '' : ' (not approved yet: run it with --yes)'}\n${p.steps.map((s, i) => `  ${i + 1}. ${s.id.padEnd(10)} ${s.name} — ${s.run}`).join('\n')}`).join('\n\n') : 'No pipelines — add them under "pipelines:" in koy.yaml.');
        return 0;
      }
      case 'pipeline': case 'smoke': {
        await project();
        const name = cmd === 'smoke' ? 'smoke' : rest[0];
        if (!name) { process.stderr.write('Usage: afliz pipeline <name> [--only <step>] [--from <step>] [--yes]\n'); return 2; }
        let run;
        try { run = await koy.runPipeline(name, { approve: !!a.yes, only: typeof a.only === 'string' ? a.only : undefined, from: typeof a.from === 'string' ? a.from : undefined }); }
        catch (e) {
          if (e instanceof KoyError && e.code === 'PIPELINE_APPROVAL_REQUIRED') { process.stderr.write(`${e.message}\n\nRun it again with --yes to approve these commands.\n`); return 3; }
          throw e;
        }
        const t0 = Date.now(); const ts = () => `[${String(Math.round((Date.now() - t0) / 1000)).padStart(4)}s]`;
        if (!json) process.stdout.write(`${run.id} ${name} — ${run.steps.filter((s) => s.status !== 'skipped').map((s) => s.name).join(' → ')}\n`);
        // Live: each step's status, and what the running step prints (from its task's activity log), indented under it.
        const shown = new Map<string, number>(); let live: string | null = null;
        let chain = Promise.resolve(); // one follow at a time, in order
        const follow = (id = live) => (chain = chain.then(async () => {
          if (json || !id) return;
          const ev = await koy.request<{ id: string; kind: string; text: string }[]>('GET', `/tasks/${id}/events`).catch(() => []);
          const out = ev.filter((e) => e.kind === 'pipeline.output'); const from = shown.get(id) ?? 0;
          for (const e of out.slice(from)) process.stdout.write(`${e.text.split('\n').map((l) => `         │ ${l}`).join('\n')}\n`);
          shown.set(id, out.length);
        }));
        const timer = setInterval(() => void follow(), 1500);
        const fin = await koy.waitForPipeline(run.id, { onStep: (s) => {
          if (json || s.status === 'pending' || s.status === 'skipped') return;
          // A finished step: print the rest of its output first, then its status line.
          // (Its output was already streamed above; the failure's last lines only when nothing was shown.)
          if (s.status !== 'running' && s.taskId) void follow(s.taskId).then(() => process.stdout.write(`${ts()} ${s.status === 'done' ? '✓' : '✖'} ${s.name} (${s.taskId})${s.status === 'failed' && s.tail && !shown.get(s.taskId!) ? `\n${s.tail.split('\n').slice(-12).join('\n')}` : ''}\n`));
          if (s.status !== 'running') return;
          live = s.taskId;
          void chain.then(() => { process.stdout.write(`${ts()} ▶ ${s.name}${s.taskId ? ` (${s.taskId})` : ''}\n`); });
        } }).finally(() => clearInterval(timer));
        await chain; // the last output and status lines before the summary
        out(json, fin, () => `${fin.status === 'done' ? '✓' : '✖'} ${name} ${fin.status}: ${fin.message}`);
        // AIOps watches the pipeline's pushes (tasks under the run): wait for them, unless --no-watch.
        if (!a['no-watch'] && fin.taskId) {
          const watches = async () => (await koy.tasks()).filter((t) => t.role === 'aiops' && (t as { parentId?: string | null }).parentId === fin.taskId && t.goal.startsWith('Watch GitHub'));
          let ws = await watches();
          if (ws.some((t) => t.status === 'running') && !json) process.stdout.write(`AIOps is watching ${ws.filter((t) => t.status === 'running').map((t) => t.goal.replace(/^Watch GitHub for /, '')).join(', ')} — Ctrl-C to stop waiting (--no-watch skips this)\n`);
          for (let i = 0; i < 720 && ws.some((t) => t.status === 'running'); i++) { await new Promise((r) => setTimeout(r, 10_000)); ws = await watches(); }
          if (!json) for (const t of ws) { const full = await koy.task(t.id); process.stdout.write(`${full.status === 'done' ? '✓' : full.status === 'running' ? '◐' : '✖'} ${t.goal} (${t.id}) — ${(full.result?.summary ?? full.nextAction).split('\n')[0]}\n`); }
        }
        return fin.status === 'done' ? 0 : 1;
      }
      default: process.stderr.write(`Unknown command "${cmd}".\n\n${HELP}`); return 2;
    }
  } finally { await c.close(); }
}

/** Exit once everything written has reached the terminal or pipe (a big --json answer would otherwise be cut off). */
const exit = (code: number) => process.stdout.write('', () => process.stderr.write('', () => process.exit(code)));
main(process.argv.slice(2)).then(exit, (e: Error & { code?: string }) => {
  process.stderr.write(`afliz: ${e.message}\n`);
  exit(e instanceof KoyError && e.status === 2 ? 2 : 1);
});
