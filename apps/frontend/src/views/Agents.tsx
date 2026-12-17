import { useState, useSyncExternalStore } from 'react';
import { IconAlertTriangle, IconChevronDown, IconChevronRight, IconPlus, IconX } from '@tabler/icons-react';
import { PROFILE_CHOICE_OF, PROFILE_CHOICES, type Agent, type AgentLibrary, type HarnessAgent, type LoopRun, type RoutingProfileKey, type TaskListItem } from '@koy/shared';
import { api } from '../api/client';
import { useFetch } from '../api/hooks';
import { useUi } from '../state';
import { Badge } from '../components/ui';
import { AgentMap } from '../components/AgentMap';
import { AgentIcon } from '../components/AgentIcon';
import { RouteLine } from '../components/AppRouter';
import { AgentSummary, useLoopActions } from './AgentSummary';
import { useAccount } from '../dialogs/Account';
import { useT, type T } from '../i18n';
import { rich } from '../i18n/rich';

/** The three routing choices people see; older profiles show as the closest one. */
const choiceLabel = (k: RoutingProfileKey) => PROFILE_CHOICES.find((c) => c.key === PROFILE_CHOICE_OF[k])!.label;
const STEP_ICON: Record<LoopRun['steps'][number]['status'], string> = { pending: '○', running: '◐', waiting: '⏸', done: '●', failed: '✖', skipped: '–' };
const RUN_KIND: Record<LoopRun['status'], 'accent' | 'warning' | 'success' | 'danger' | undefined> = { running: 'accent', 'awaiting-input': 'warning', done: 'success', failed: 'danger', cancelled: undefined };

/** The library agent shown in the main area (picked in the side panel). */
let picked: string | null = null; const listeners = new Set<() => void>();
const pick = (k: string | null) => { picked = k; listeners.forEach((f) => f()); };
const usePicked = () => useSyncExternalStore((f) => { listeners.add(f); return () => listeners.delete(f); }, () => picked);

function Access({ readOnly, tools }: { readOnly: boolean; tools: string[] }) {
  const t = useT();
  return <Badge kind={readOnly ? undefined : 'accent'}>{readOnly ? (tools.includes('shell:allowlisted') ? t('read + run') : t('read-only')) : t('writes code')}</Badge>;
}

/** The project's roster, or — with no folder open — the defaults new projects start from. */
const agentsBase = (project: boolean) => (project ? '/agents' : '/agents/defaults');

export function AgentsPanel() {
  const ui = useUi(); const t = useT();
  // No folder open: the defaults every project starts from (and uses where it hasn't chosen its own profile).
  const base = agentsBase(!!ui.project);
  const agents = useFetch<Agent[]>(base);
  const lib = useFetch<AgentLibrary>(`${base}/library`);
  const blocked = agents.data?.filter((a) => a.state === 'blocked') ?? [];
  const toggle = (key: string, enabled: boolean) => void ui.guard(async () => { await api.put(`${base}/library/${key}/enabled`, { enabled }); lib.reload(); agents.reload(); });
  // Which roster cards are expanded (remembered per viewer); collapsed cards show the agent, its state and its model.
  const [open, setOpenState] = useState<string[]>(() => { try { return JSON.parse(localStorage.getItem(ROSTER_KEY) ?? '[]'); } catch { return []; } });
  const setOpen = (next: string[]) => { setOpenState(next); try { localStorage.setItem(ROSTER_KEY, JSON.stringify(next)); } catch { /* storage off */ } };
  const flip = (k: string) => setOpen(open.includes(k) ? open.filter((x) => x !== k) : [...open, k]);
  const allOpen = !!agents.data?.length && agents.data.every((a) => open.includes(a.key));
  const acctNow = useAccount().data;
  const subAllowed = (k: string) => !acctNow?.allowance || acctNow.allowance.subagents === 'all' || acctNow.allowance.subagents.includes(k);
  return (
    <>
      <div className="panel-title">{t('Manage Agents')}</div>
      {!ui.project && <div className="small muted" style={{ marginBottom: 8 }}>{t('No folder open — these are the defaults. New projects start with this roster, and every project uses these routing profiles unless it picks its own.')}</div>}
      {!!blocked.length && <div className="strip"><IconAlertTriangle size={14} /> {blocked.length > 1 ? t('{n} agents need attention', { n: blocked.length }) : t('{n} agent needs attention', { n: blocked.length })}</div>}

      <div className="panel-sub" style={{ display: 'flex', alignItems: 'center' }}>
        <span style={{ flex: 1 }}>{t('Roster')}</span>
        <button className="link-btn small" onClick={() => setOpen(allOpen ? [] : (agents.data ?? []).map((a) => a.key))}>{allOpen ? t('Collapse all') : t('Expand all')}</button>
      </div>
      {agents.data?.filter((a) => !a.parent).map((a) => {
        const subs = agents.data!.filter((s) => s.parent === a.key);
        const isOpen = open.includes(a.key);
        return (
          <div key={a.key} className="card roster-card">
            <RosterHead a={a} open={isOpen} onToggle={() => flip(a.key)} onRemove={a.source === 'harness' ? () => toggle(a.key, false) : undefined} hasSubs={!!subs.length} />
            {isOpen && <Routing a={a} base={base} onSaved={agents.reload} />}
            {!!a.requires.length && isOpen && <div className="small" style={{ color: 'var(--warning)' }}>{t('Expects {tools} — not available to KOY agents.', { tools: a.requires.join(', ') })}</div>}
            {/* Sub-agents always show under their lead (collapsed to one line each until you open them). */}
            {!!subs.length && <div className="roster-subs">
              {subs.map((x) => (
                <div key={x.key}>
                  <RosterHead a={x} open={open.includes(x.key)} onToggle={() => flip(x.key)} onRemove={() => toggle(x.key, false)} />
                  {open.includes(x.key) && <Routing a={x} base={base} onSaved={agents.reload} />}
                </div>))}
            </div>}
          </div>
        );
      })}

      {lib.data && <>
        <div className="panel-sub">{t('More agents')}</div>
        {lib.data.agents.filter((a) => !a.enabled).map((a) => (
          <div key={a.key} className={`row click ${picked === a.key ? 'sel' : ''}`} style={{ gap: 6, alignItems: 'flex-start', height: 'auto', padding: '6px 4px' }} onClick={() => { pick(a.key); ui.go('agents'); }}>
            <span style={{ lineHeight: '18px' }}><AgentIcon k={a.key} /></span>
            <div style={{ flex: 1, minWidth: 0 }}>
              <div style={{ whiteSpace: 'normal', lineHeight: '18px' }}>{a.name}{a.parent && <span className="small muted"> · {t('sub-agent of {name}', { name: lib.data!.agents.find((p) => p.key === a.parent)?.name ?? a.parent })}</span>}{!!a.requires.length && <span title={t('Expects {tools}', { tools: a.requires.join(', ') })} style={{ color: 'var(--warning)' }}> ⚠</span>}</div>
              <div style={{ marginTop: 3 }}><Access readOnly={a.readOnly} tools={a.tools} /></div>
            </div>
            {a.parent && !subAllowed(a.key)
              ? <button className="btn sm" aria-label={t('Unlock {name}', { name: a.name })} onClick={(e) => { e.stopPropagation(); ui.setDialog({ kind: 'upgrade', feature: 'subagents' }); }}><span className="lock-badge">Pro</span> {t('Unlock')}</button>
              : <button className="btn sm" aria-label={t('Add {name}', { name: a.name })} onClick={(e) => { e.stopPropagation(); toggle(a.key, true); }}><IconPlus size={12} /> {t('Add')}</button>}
          </div>
        ))}
        {!lib.data.agents.some((a) => !a.enabled) && <div className="small muted">{t('Every library agent is in the roster.')}</div>}

        <div className="small muted" style={{ marginTop: 8 }}>
          {lib.data.license}
        </div>
      </>}
    </>
  );
}

const ROSTER_KEY = 'koy.roster.open';
/** The routing details (Auto's reason, the model, any warning): one hover away instead of a paragraph. */
const routingTip = (a: Agent, t: T) => [a.profile === 'auto' && a.resolution.autoReason ? t('Auto → {profile}: {reason}', { profile: t(choiceLabel(a.resolution.resolved)), reason: a.resolution.autoReason }) : '',
  a.resolution.providerName ? t('Model: {model} ({provider})', { model: a.resolution.modelName ?? '—', provider: a.resolution.providerName }) : t('Model: {model}', { model: a.resolution.modelName ?? '—' }),
  a.resolution.warning ? `⚠ ${a.resolution.warning}` : ''].filter(Boolean).join('\n');

function RosterHead({ a, open, onToggle, onRemove, hasSubs }: { a: Agent; open: boolean; onToggle(): void; onRemove?(): void; hasSubs?: boolean }) {
  const t = useT();
  return (
    <>
    <div className="roster-head">
      <button className="icon-btn" aria-label={open ? t('Collapse {name}', { name: a.name }) : t('Expand {name}', { name: a.name })} aria-expanded={open} onClick={onToggle}>{open ? <IconChevronDown size={14} /> : <IconChevronRight size={14} />}</button>
      <AgentIcon k={a.key} /><strong className="roster-name" onClick={() => { pick(a.key); }} data-tip={a.role}>{a.name}</strong>
      {a.route ? <span className="roster-model" /> : <>
      {!open && <span className="small muted roster-model" data-tip={routingTip(a, t)}>{a.resolution.modelName ?? '—'}</span>}
      {a.resolution.warning && <IconAlertTriangle size={13} style={{ color: 'var(--warning)', flexShrink: 0 }} data-tip={a.resolution.warning} />}</>}
      <Badge kind={a.state === 'working' ? 'accent' : a.state === 'blocked' ? 'danger' : undefined}>{a.state}</Badge>
      {onRemove && <button className="icon-btn" aria-label={t('Remove {name} from the roster', { name: a.name })} data-tip={hasSubs ? t('Remove from the roster, with its sub-agents') : t('Remove from the roster')} onClick={onRemove}><IconX size={13} /></button>}
    </div>
    {a.route && <div className="roster-route" data-tip={routingTip(a, t)}><RouteLine route={a.route} wrap /></div>}
    </>
  );
}
function Routing({ a, base, onSaved }: { a: Agent; base: string; onSaved(): void }) {
  const ui = useUi(); const t = useT();
  return (
    <div className="roster-routing" data-tip={routingTip(a, t)}>
      <select id={`p-${a.key}`} aria-label={t('Routing profile for {name}', { name: a.name })} value={PROFILE_CHOICE_OF[a.profile]} onChange={(e) => void ui.guard(() => api.put(`${base}/${a.key}/profile`, { profile: e.target.value }).then(onSaved))}>
        {PROFILE_CHOICES.map((c) => <option key={c.key} value={c.key}>{t(c.label)} — {t(c.hint)}</option>)}
      </select>
    </div>
  );
}

function LibraryAgent({ a, onToggle }: { a: HarnessAgent; onToggle(): void }) {
  const t = useT(); const label = PROFILE_CHOICES.find((c) => c.key === PROFILE_CHOICE_OF[a.profile])?.label;
  return (
    <div className="card">
      <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
        <AgentIcon k={a.key} size={20} /><h2 className="h1" style={{ margin: 0, flex: 1 }}>{a.name}</h2>
        <Access readOnly={a.readOnly} tools={a.tools} />
        <button className={`btn ${a.enabled ? '' : 'primary'}`} onClick={onToggle}>{a.enabled ? t('Remove from roster') : t('Add to roster')}</button>
        <button className="icon-btn" aria-label={t('Close')} onClick={() => pick(null)}><IconX size={16} /></button>
      </div>
      <p className="sec" style={{ lineHeight: 1.6 }}>{a.description}</p>
      <div className="small muted">{t('Tools: {tools} · default routing: {profile}', { tools: a.tools.join(', '), profile: label ? t(label) : '' })}</div>
      {!!a.requires.length && <div className="strip" style={{ marginTop: 10 }}><IconAlertTriangle size={14} /> {t("Its instructions expect {tools}. KOY agents don't get those tools: this agent writes down those steps in its summary instead.", { tools: a.requires.join(', ') })}</div>}
      {!!a.whenToUse.length && <><div className="panel-sub">{t('When to use')}</div><ul className="small" style={{ margin: 0, paddingInlineStart: 18, lineHeight: 1.7 }}>{a.whenToUse.map((w) => <li key={w}>{w}</li>)}</ul></>}
    </div>
  );
}

/** The Orchestrator's introduction (under its card): what it does for you and how to work with it. */
function OrchestratorIntro({ a }: { a: Agent }) {
  const t = useT();
  return (
    <div className="card">
      <p className="sec" style={{ lineHeight: 1.6, marginTop: 0 }}>{t('The Orchestrator is the agent you talk to in Chat. It reads your project, answers questions itself, and hands work to the other agents — then reports back. It never changes files on its own.')}</p>
      <div className="panel-sub">{t('What it does for you')}</div>
      <ul className="small" style={{ margin: 0, paddingInlineStart: 18, lineHeight: 1.7 }}>
        <li>{rich(t('<b>Clarifies</b> a vague request first — up to three short questions, with quick-answer buttons.'))}</li>
        <li>{rich(t('<b>Writes a precise spec</b> for every task: the files, functions, behaviour, tests and project rules — so even small models build the right thing.'))}</li>
        <li>{rich(t('<b>Breaks numbered requirements</b> (1, 2, 3 …) into one small task each, run one after another.'))}</li>
        <li>{rich(t('<b>Plans and assigns</b>: it writes the plan itself, then “Assign to …” buttons, or <b>Run plan</b> for several steps (Explore → Implement → Quality → AIOps).'))}</li>
        <li><b>{t('Quick file changes')}</b>: {t('“Change <file>” — the diff comes back in chat to apply or reject.')}</li>
        <li><b>{t('Logs its work')}</b>: {t('replies that read the project or plan show in Tasks, like every agent run.')}</li>
        <li>{rich(t('<b>Remembers</b> your preferences and the project’s conventions (encrypted on this device), and suggests a cloud model for big builds.'))}</li>
      </ul>
      <div className="panel-sub">{t('Try')}</div>
      <ul className="small mono" style={{ margin: 0, paddingInlineStart: 18, lineHeight: 1.7 }}>
        <li>{t('What does this project do?')}</li><li>{t('Add a multiply(a, b) function to src/math.js with tests')}</li><li>/troubleshoot · /perf · /task plan …</li>
      </ul>
      <div className="small muted" style={{ marginTop: 8 }}>{t('Its routing profile (in the roster) picks the chat’s model when Chat is on Auto: {profile} → {model}.', { profile: t(choiceLabel(a.profile)), model: a.resolution.modelName ?? t('no model') })}</div>
      {a.route && <div style={{ marginTop: 6 }}><RouteLine route={a.route} wrap /></div>}
    </div>
  );
}

function LoopRuns() {
  const ui = useUi(); const t = useT(); const runs = useFetch<LoopRun[]>(ui.project ? '/loops' : null); const act = useLoopActions();
  if (!runs.data?.length) return null;
  return (
    <>
      <h2 className="h1">{t('Loop runs')}</h2>
      {runs.data.slice(0, 8).map((r) => (
        <div key={r.id} className="card">
          <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
            <strong className="mono">{r.id}</strong><span className="mono small">{r.command}</span><Badge kind={RUN_KIND[r.status]}>{r.status}</Badge>
            <span className="small muted" style={{ flex: 1 }}>{new Date(r.updatedAt).toLocaleTimeString()}</span>
            {r.status === 'awaiting-input' && <button className="btn sm primary" onClick={() => void act.continue(r)}>{t('Continue')}</button>}
            {['running', 'awaiting-input'].includes(r.status) && <button className="btn sm" onClick={() => act.cancel(r)}>{t('Cancel')}</button>}
          </div>
          <div className="small sec" style={{ margin: '6px 0' }}>{r.goal}</div>
          <div style={{ display: 'flex', flexWrap: 'wrap', gap: 6 }}>
            {r.steps.map((s) => (
              <button key={s.id} className="badge" style={{ cursor: s.taskId ? 'pointer' : 'default', background: 'none' }} title={s.summary ?? s.status} disabled={!s.taskId}
                onClick={() => s.taskId && ui.go('tasks', s.taskId)}>
                {STEP_ICON[s.status]} {s.label}{s.round > 1 ? ` ·${s.round}` : ''}{s.taskId ? ` · ${s.taskId}` : ''}
              </button>
            ))}
          </div>
          <div className="small muted" style={{ marginTop: 6 }}>{r.message}</div>
        </div>
      ))}
    </>
  );
}

export function AgentsMain() {
  const ui = useUi(); const t = useT(); const sel = usePicked();
  const base = agentsBase(!!ui.project);
  const agents = useFetch<Agent[]>(base);
  const lib = useFetch<AgentLibrary>(`${base}/library`);
  const tasks = useFetch<TaskListItem[]>(ui.project ? '/tasks?view=compact' : null);
  const runs = useFetch<LoopRun[]>(ui.project ? '/loops' : null);
  const [mapOpen, setMapOpen] = useState(true);
  const acct = useAccount().data;
  // Without KOY Pro, the sub-agents show locked under their lead — what the team could be. One switched on while on Pro
  // shows locked too once Pro ends: it can't take tasks (it stays switched on, and works again with KOY Pro).
  const ghosts: Record<string, string[]> = {};
  // Sub-agents the plan doesn't include (signed in: the Business Analyst and the GitHub Agent are free).
  const allowed = (k: string) => !acct?.allowance || acct.allowance.subagents === 'all' || acct.allowance.subagents.includes(k);
  if (acct) for (const s of lib.data?.agents.filter((x) => x.parent && !allowed(x.key)) ?? []) (ghosts[s.parent!] ??= []).push(s.name);
  const inRoster = sel ? agents.data?.find((x) => x.key === sel) : undefined;
  const fromLibrary = sel && !inRoster ? lib.data?.agents.find((x) => x.key === sel) : undefined;
  return (
    <div className="main-scroll">
      {/* The map stays on top: hover an agent for what it does, click it for its card. */}
      <div style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
        <button className="icon-btn" aria-label={mapOpen ? t('Collapse the map') : t('Expand the map')} aria-expanded={mapOpen} onClick={() => setMapOpen(!mapOpen)}>{mapOpen ? <IconChevronDown size={16} /> : <IconChevronRight size={16} />}</button>
        <h2 className="h1" style={{ margin: 0 }}>{t('How the agents work together')}</h2>
      </div>
      {mapOpen && agents.data && <AgentMap agents={acct ? agents.data.filter((x) => !(x.parent && !allowed(x.key))) : agents.data} tasks={tasks.data ?? []} runs={runs.data ?? []}
        onPick={(k) => pick(k)} onTasks={(id) => ui.go('tasks', id)} ghosts={ghosts} onUpgrade={() => ui.setDialog({ kind: 'upgrade', feature: 'subagents' })} />}
      {inRoster && agents.data && <AgentSummary key={inRoster.key} a={inRoster} agents={agents.data} onPick={pick} onClose={() => pick(null)} />}
      {inRoster?.key === 'orchestrator' && <OrchestratorIntro a={inRoster} />}
      {fromLibrary && <LibraryAgent a={fromLibrary} onToggle={() => void ui.guard(async () => { await api.put(`${base}/library/${fromLibrary.key}/enabled`, { enabled: !fromLibrary.enabled }); lib.reload(); agents.reload(); })} />}
      {!sel && <div className="small muted" style={{ margin: '4px 0 10px' }}>{t('Click an agent on the map for its card: what it does, how it is doing, its sub-agents, loops and pipelines.')}</div>}
      {ui.project && <LoopRuns />}
    </div>
  );
}
