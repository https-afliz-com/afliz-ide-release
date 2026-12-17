import { useState } from 'react';
import { IconChevronDown, IconChevronRight, IconPencil, IconPlayerPlay, IconPlus, IconTrash, IconX } from '@tabler/icons-react';
import type { Agent, AgentReport, HarnessLoop, LoopRun, Pipeline, PipelineRun, SecurityAudit, SecurityAuditEstimate, TaskListItem } from '@koy/shared';
import { api } from '../api/client';
import { useFetch } from '../api/hooks';
import { useUi } from '../state';
import { useSetInTerminal } from '../components/SecretViaTerminal';
import { Badge, StatusBadge, ago } from '../components/ui';
import { Hint } from '../components/Tooltip';
import { AgentIcon } from '../components/AgentIcon';
import { showTasksFor } from './Tasks';
import { MonitorSection } from './MonitorSection';
import { tk, useT, type T } from '../i18n';

const mins = (t: T, ms: number | null) => (ms === null ? '—' : ms < 60_000 ? t('{n}s', { n: Math.round(ms / 1000) }) : t('{n} min', { n: (ms / 60_000).toFixed(1) }));
const OPEN_KEY = 'koy.agent-card.open';
const loadOpen = () => { try { return localStorage.getItem(OPEN_KEY) !== '0'; } catch { return true; } };

/** Starting KOY's loops from an agent's card (/troubleshoot on the Troubleshooter, /improve on Explore). */
export function useLoopActions() {
  const ui = useUi(); const t = useT();
  return {
    run: async (l: Pick<HarnessLoop, 'key'>) => {
      const needs = l.key === 'troubleshoot' ? t('GitHub issue number') : l.key === 'improve' ? null : t('What should it work on?');
      const goal = needs ? await ui.ask({ title: `/${l.key}`, message: needs, placeholder: l.key === 'troubleshoot' ? '12' : '' }) : '';
      if (needs && !goal) return;
      const r = await ui.guard(() => api.post<LoopRun>('/loops', { loop: l.key, goal: goal ?? '', options: l.key === 'troubleshoot' ? { issue: String(goal ?? '').replace(/^#/, '') } : {} }));
      if (r) ui.toast(t('{id} started — {command}', { id: r.id, command: r.command }), 'ok');
    },
    scan: async (security = false) => {
      const r = await ui.guard(() => api.post<LoopRun>('/loops', { loop: 'troubleshoot', goal: '', options: security ? { security: '1' } : {} }));
      if (r) ui.toast(security ? t('{id} started — checking for vulnerabilities', { id: r.id }) : t('{id} started — scanning this project', { id: r.id }), 'ok');
    },
    continue: async (r: LoopRun) => {
      const note = await ui.ask({ title: t('Continue {id}', { id: r.id }), message: t('Notes or answers for the next steps (optional)'), confirmLabel: t('Continue') });
      if (note === null) return;
      await ui.guard(() => api.post(`/loops/${r.id}/continue`, { note }));
    },
    cancel: (r: LoopRun) => void ui.guard(() => api.post(`/loops/${r.id}/cancel`)),
  };
}

/**
 * The card for the agent you clicked on the map: what it does, how it has been doing (from the Orchestrator's team
 * report), its recent tasks and sub-agents, and what you can do with it — its loops, pipelines, monitoring, skills.
 * Collapses to its header; "See its tasks" opens Tasks filtered to it.
 */
export function AgentSummary({ a, agents, onPick, onClose }: { a: Agent; agents: Agent[]; onPick(k: string): void; onClose(): void }) {
  const ui = useUi(); const t = useT();
  const [open, setOpenState] = useState(loadOpen);
  const setOpen = (v: boolean) => { setOpenState(v); try { localStorage.setItem(OPEN_KEY, v ? '1' : '0'); } catch { /* storage off */ } };
  const report = useFetch<AgentReport[]>(ui.project ? '/agents/report' : null);
  const tasks = useFetch<TaskListItem[]>(ui.project ? `/tasks?view=compact&agent=${encodeURIComponent(a.key)}` : null);
  const r = report.data?.find((x) => x.key === a.key);
  const subs = agents.filter((x) => x.parent === a.key);
  const lead = a.parent ? agents.find((x) => x.key === a.parent) : undefined;
  const recent = [...(tasks.data ?? [])].reverse().slice(0, 5);
  const loops = useLoopActions();
  const see = () => { showTasksFor(a.key); ui.go('tasks'); };
  return (
    <div className="card agent-card">
      <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
        <button className="icon-btn" aria-label={open ? t('Collapse') : t('Expand')} aria-expanded={open} onClick={() => setOpen(!open)}>{open ? <IconChevronDown size={16} /> : <IconChevronRight size={16} />}</button>
        <AgentIcon k={a.key} size={20} /><h2 className="h1" style={{ margin: 0 }}>{a.name}</h2>
        <Badge kind={a.state === 'working' ? 'accent' : a.state === 'blocked' ? 'danger' : undefined}>{a.state}</Badge>
        {lead && <span className="small muted">{t('reports to')} <button className="link-btn" onClick={() => onPick(lead.key)}>{lead.name}</button></span>}
        <span style={{ flex: 1 }} />
        {ui.project && <button className="btn sm" onClick={see}>{t('See its tasks')}</button>}
        <button className="icon-btn" aria-label={t('Close')} onClick={onClose}><IconX size={16} /></button>
      </div>
      {open && <>
        <p className="sec small" style={{ lineHeight: 1.6, margin: '8px 0' }}>{a.role}</p>
        {ui.project && r && <div className="stat-row">
          <div><b>{r.tasks}</b><span>{t('tasks')}</span></div>
          <div><b>{r.successRate === null ? '—' : `${Math.round(r.successRate * 100)}%`}</b><span>{t('done')}</span></div>
          <div><b>{r.failed}</b><span>{t('failed')}</span></div>
          <div><b>{r.declined}</b><span>{t('declined')}</span></div>
          <div><b>{mins(t, r.p50Ms)}</b><span>{t('usually takes')}</span></div>
          <div><b>{r.skills}</b><span>{t('skills')}</span></div>
        </div>}
        {r && (!!r.strengths.length || !!r.weaknesses.length) && <div className="sw">
          {r.strengths.map((s) => <div key={s} className="small"><Badge kind="success">{t('strength')}</Badge> {s}</div>)}
          {r.weaknesses.map((w) => <div key={w} className="small"><Badge kind="warning">{t('weakness')}</Badge> {w}</div>)}
        </div>}
        {ui.project && a.key !== 'orchestrator' && <Skills a={a} suggested={r?.suggestedSkills ?? []} onAdded={report.reload} />}
        {!!subs.length && <>
          <div className="panel-sub">{t('Sub-agents — report to {name}', { name: a.name })}</div>
          <div style={{ display: 'flex', flexWrap: 'wrap', gap: 6 }}>
            {subs.map((s) => <button key={s.key} className="chip" onClick={() => onPick(s.key)} data-tip={s.role}><AgentIcon k={s.key} size={13} /> {s.name} <Badge kind={s.state === 'working' ? 'accent' : s.state === 'blocked' ? 'danger' : undefined}>{s.state}</Badge></button>)}
          </div>
        </>}
        {a.key === 'orchestrator' && ui.project && <TeamReport reports={report.data ?? []} agents={agents} onPick={onPick} />}
        {a.key === 'troubleshoot' && ui.project && <div className="loop-actions" style={{ marginTop: 10 }}>
          <span className="panel-sub" style={{ margin: 0, flex: 1 }}>{t('Loop: {command}', { command: '/troubleshoot' })}<Hint text={t('Scan → locate → diagnose & fix → check → report. On a GitHub issue it comments and closes it once CI passes; on vulnerabilities it upgrades or waives.')} /></span>
          <button className="btn sm primary" onClick={() => void loops.scan()}><IconPlayerPlay size={12} /> {t('Scan project')}</button>
          <button className="btn sm" onClick={() => void loops.run({ key: 'troubleshoot' })}><IconPlayerPlay size={12} /> {t('Issue…')}</button>
          <button className="btn sm" onClick={() => void loops.scan(true)}><IconPlayerPlay size={12} /> {t('Vulnerabilities')}</button>
        </div>}
        {a.key === 'explore' && ui.project && <div className="loop-actions" style={{ marginTop: 10 }}>
          <span className="panel-sub" style={{ margin: 0, flex: 1 }}>{t('Loop: {command}', { command: '/improve' })}<Hint text={t('Analytics, the Researcher, the Product Owner and the Business Analyst report to Explore, which decides what to propose and which low-risk fixes to make.')} /></span>
          <button className="btn sm primary" onClick={() => void loops.run({ key: 'improve' })}><IconPlayerPlay size={12} /> {t('Improve')}</button>
        </div>}
        {a.key === 'cybersecurity' && ui.project && <AuditSection />}
        {a.key === 'aiops' && ui.project && <><PipelinesEditor /><MonitorSection /></>}
        {a.key === 'monitor' && ui.project && <MonitorSection />}
        {ui.project && <>
          <div className="panel-sub">{t('Recent tasks')}</div>
          {recent.length ? recent.map((x) => (
            <div key={x.id} className="row click" onClick={() => ui.go('tasks', x.id)}>
              <span className="small muted mono" style={{ flex: 'none' }}>{x.id}</span><span className="label" title={x.goal}>{x.goal}</span>
              <span className="small muted" style={{ flex: 'none' }}>{ago(x.updatedAt)}</span><StatusBadge status={x.status} />
            </div>)) : <div className="small muted">{t('No tasks yet.')}</div>}
        </>}
      </>}
    </div>
  );
}

/**
 * CyberSecurity's security audit: the cost first (agent runs, tokens, and how much of the plan's daily Afliz AI Router
 * allowance that is), started only once you confirm; then each run's status, what it found and where its report is.
 */
function AuditSection() {
  const ui = useUi(); const t = useT();
  const runs = useFetch<SecurityAudit[]>('/security/audits');
  const n = (x: number) => x.toLocaleString();
  const start = async (profile: 'quick' | 'standard') => {
    const e = await ui.guard(() => api.get<SecurityAuditEstimate>(`/security/audits/estimate?profile=${profile}`));
    if (!e) return;
    const lines = [
      t('{agents} agent runs at most: {recon} reconnaissance, {hunters} hunters, {critics} critics, {verifiers} verifiers.', { agents: e.agents, recon: e.recon, hunters: e.hunters, critics: e.critics, verifiers: e.verifiers }),
      t('About {tokens} tokens at most. Each agent has its own token limit; the audit stops there, marked incomplete, rather than going over.', { tokens: n(e.tokens) }),
      e.dailyLimit && e.days !== null ? t("On Afliz AI Router that is about {days} days of KOY Pro's allowance ({limit} tokens a day per person).", { days: e.days, limit: n(e.dailyLimit) }) : t("Your plan's daily Afliz AI Router allowance isn't known on this computer."),
      t("It reads the code and runs none of it. The report goes to KOY's data folder, outside the repository."),
    ];
    const ok = await ui.confirm({ title: profile === 'quick' ? t('Quick security audit') : t('Standard security audit'), message: lines.join('\n\n'), confirmLabel: t('Start the audit') });
    if (!ok.ok) return;
    const r = await ui.guard(() => api.post<SecurityAudit>('/security/audits', { profile, confirm: true }));
    if (r) { ui.toast(t('{id} started — security audit', { id: r.id }), 'ok'); runs.reload(); }
  };
  const found = (r: SecurityAudit) => {
    const c = r.counts; const confirmed = c.critical + c.high + c.medium + c.low + c.informational;
    return t('{confirmed} confirmed ({critical} critical, {high} high) · {nv} need validation', { confirmed, critical: c.critical, high: c.high, nv: c.needsValidation });
  };
  return (<>
    <div className="loop-actions" style={{ marginTop: 10 }}>
      <span className="panel-sub" style={{ margin: 0, flex: 1 }}>{t('Security audit')}<Hint text={t('Map the project, hunt each trust boundary in parallel, have a fresh agent try to refute every candidate, then report. Read-only. It shows the cost first.')} /></span>
      <button className="btn sm primary" onClick={() => void start('quick')}><IconPlayerPlay size={12} /> {t('Quick audit')}</button>
      <button className="btn sm" onClick={() => void start('standard')}><IconPlayerPlay size={12} /> {t('Standard audit')}</button>
    </div>
    {(runs.data ?? []).slice(0, 5).map((r) => (
      <div key={r.id} className="row" style={{ height: 'auto', padding: '4px 0', gap: 8, flexWrap: 'wrap' }}>
        <span className="small mono" style={{ flex: 'none' }}>{r.id}</span>
        <Badge kind={r.status === 'complete' ? 'success' : r.status === 'in_progress' ? 'accent' : 'warning'}>{r.status === 'in_progress' ? t('running') : r.status === 'complete' ? t('complete') : t('incomplete')}</Badge>
        <span className="small" style={{ flex: 1 }}>{r.status === 'in_progress' ? t('{spent} of {budget} agent runs', { spent: r.spent.agents, budget: r.budget.agents }) : found(r)}</span>
        {r.status === 'in_progress' && <button className="btn sm" onClick={() => void ui.guard(() => api.post(`/security/audits/${r.id}/cancel`)).then(() => runs.reload())}>{t('Cancel')}</button>}
        {r.status !== 'in_progress' && <span className="small muted mono" title={r.outputDir} style={{ flexBasis: '100%', overflow: 'hidden', textOverflow: 'ellipsis' }}>{r.inRepoDir ?? r.outputDir}/REPORT.md</span>}
      </div>))}
  </>);
}

/** Skills: the report's suggestions (one click) or your own words; kept in the agent's encrypted memory for this project. */
function Skills({ a, suggested, onAdded }: { a: Agent; suggested: string[]; onAdded(): void }) {
  const ui = useUi(); const t = useT(); const [text, setText] = useState('');
  const add = async (skill: string) => {
    const r = await ui.guard(() => api.post<{ skills: number }>(`/agents/${a.key}/skills`, { text: skill }));
    if (r) { ui.toast(r.skills === 1 ? t('{name} has {n} skill now', { name: a.name, n: r.skills }) : t('{name} has {n} skills now', { name: a.name, n: r.skills }), 'ok'); setText(''); onAdded(); }
  };
  return (<>
    {!!suggested.length && <>
      <div className="panel-sub">{t('Suggested skills')}<Hint text={t("From its weaknesses in the team report. A skill is kept in the agent's encrypted memory for this project; its next tasks start from it.")} /></div>
      {suggested.map((s) => <div key={s} className="row" style={{ height: 'auto', padding: '4px 0', gap: 8 }}><span className="small" style={{ flex: 1, whiteSpace: 'normal' }}>{s}</span><button className="btn sm" onClick={() => void add(s)}><IconPlus size={12} /> {t('Add')}</button></div>)}
    </>}
    <div style={{ display: 'flex', gap: 6, marginTop: 8 }}>
      <input type="text" placeholder={t('Teach {name} a skill — e.g. "Run npm run lint before finishing"', { name: a.name })} aria-label={t('New skill for {name}', { name: a.name })} value={text} onChange={(e) => setText(e.target.value)} onKeyDown={(e) => { if (e.key === 'Enter' && text.trim().length >= 8) void add(text.trim()); }} />
      <button className="btn sm" style={{ whiteSpace: 'nowrap' }} disabled={text.trim().length < 8} onClick={() => void add(text.trim())}>{t('Add skill')}</button>
    </div>
  </>);
}

/** The Orchestrator's view of the team: every agent's outcomes, strengths and weaknesses at a glance. */
function TeamReport({ reports, agents, onPick }: { reports: AgentReport[]; agents: Agent[]; onPick(k: string): void }) {
  const t = useT();
  const used = reports.filter((r) => r.tasks && r.key !== 'orchestrator');
  return (<>
    <div className="panel-sub">{t('Team report')}<Hint text={t('How each agent has done in this project. Click one for its strengths, weaknesses and suggested skills. In chat: /report.')} /></div>
    {!used.length ? <div className="small muted">{t('No agent has worked in this project yet.')}</div> : (
      <table className="report">
        <thead><tr><th>{t('Agent')}</th><th>{t('Tasks')}</th><th>{t('Done')}</th><th>{t('Usually')}</th><th>{t('Skills')}</th><th>{t('Notes')}</th></tr></thead>
        <tbody>{used.map((r) => { const ag = agents.find((x) => x.key === r.key); return (
          <tr key={r.key} className="click" onClick={() => onPick(r.key)}>
            <td><AgentIcon k={r.key} size={13} /> {ag?.name ?? r.key}</td><td>{r.tasks}</td>
            <td>{r.successRate === null ? '—' : `${Math.round(r.successRate * 100)}%`}</td><td>{mins(t, r.p50Ms)}</td><td>{r.skills}</td>
            <td className="small">{r.weaknesses[0] ? <span style={{ color: 'var(--warning)' }}>{r.weaknesses[0]}</span> : r.strengths[0] ?? ''}</td>
          </tr>); })}</tbody>
      </table>)}
  </>);
}

/** Schedules people pick most; anything else is a cron expression. */
const SCHEDULES: { label: string; cron: string | null }[] = [
  { label: tk('Off — only when you run it'), cron: null },
  { label: tk('Twice a month (1st and 15th, 09:00)'), cron: '0 9 1,15 * *' },
  { label: tk('Every Monday, 09:00'), cron: '0 9 * * 1' },
  { label: tk('Every day, 09:00'), cron: '0 9 * * *' },
];
const STEP_AGENTS = ['aiops', 'quality', 'implement', 'troubleshoot', 'explore'];
interface Draft { name: string; description: string; steps: { name: string; run: string; agent: string }[]; isNew: boolean }

/**
 * AIOps → Pipelines: this project's own jobs, kept in its koy.yaml — create, edit, delete, run, schedule, set the
 * secrets their steps need. Every project has its own; KOY suggests a start from the project's scripts.
 */
function PipelinesEditor() {
  const ui = useUi(); const t = useT();
  const list = useFetch<Pipeline[]>('/pipelines'); const runs = useFetch<PipelineRun[]>('/pipeline-runs');
  const sugg = useFetch<{ name: string; description: string; steps: { name: string; run: string; agent: string }[] }[]>('/pipelines/suggestions');
  const setInTerminal = useSetInTerminal();
  const [draft, setDraft] = useState<Draft | null>(null);
  const last = (name: string) => runs.data?.find((r) => r.pipeline === name);
  const reload = () => { list.reload(); sugg.reload(); };
  const schedule = async (p: Pipeline, value: string) => {
    let cron: string | null = value === '__off' ? null : value;
    if (value === '__custom') {
      const v = await ui.ask({ title: t('Schedule "{name}"', { name: p.name }), message: t("A cron schedule, this computer's local time: minute hour day-of-month month day-of-week (e.g. {example})", { example: '"0 9 1,15 * *"' }), value: p.schedule ?? '0 9 1,15 * *', confirmLabel: t('Save') });
      if (v === null) return; cron = v.trim() || null;
    }
    if (cron && !p.approved && !(await ui.confirm({ title: t('Schedule "{name}"?', { name: p.name }), message: `${t('It will run these commands by itself:')}\n${p.steps.map((x) => `• ${x.run}`).join('\n')}`, confirmLabel: t('Schedule') })).ok) return;
    if (await ui.guard(() => api.put(`/pipelines/${encodeURIComponent(p.name)}/schedule`, { cron }))) { list.reload(); ui.toast(cron ? t('"{name}" is scheduled', { name: p.name }) : t('"{name}" runs only when you run it', { name: p.name }), 'ok'); }
  };
  const run = async (p: Pipeline) => {
    if (!p.approved && !(await ui.confirm({ title: t('Run "{name}"?', { name: p.name }), message: `${t('It runs these commands in {path}:', { path: ui.project?.path ?? '' })}\n${p.steps.map((x) => `• ${x.run}`).join('\n')}`, confirmLabel: t('Approve & run') })).ok) return;
    if (await ui.guard(() => api.post(`/pipelines/${encodeURIComponent(p.name)}/run`, { approve: true }))) { ui.toast(t('Started "{name}" — each step is a task', { name: p.name }), 'ok'); runs.reload(); }
  };
  const save = async () => {
    if (!draft) return;
    if (await ui.guard(() => api.put(`/pipelines/${encodeURIComponent(draft.name.trim())}`, { description: draft.description, steps: draft.steps.filter((s) => s.run.trim()) }))) {
      ui.toast(t('"{name}" saved in koy.yaml — approve it on its first run', { name: draft.name }), 'ok'); setDraft(null); reload();
    }
  };
  const del = async (p: Pipeline) => {
    if (!(await ui.confirm({ title: t('Delete "{name}"?', { name: p.name }), message: t("It is removed from this project's koy.yaml."), danger: true, confirmLabel: t('Delete') })).ok) return;
    if (await ui.guard(() => api.del(`/pipelines/${encodeURIComponent(p.name)}`))) reload();
  };
  const edit = (p: Pipeline) => setDraft({ name: p.name, description: p.description, steps: p.steps.map((s) => ({ name: s.name, run: s.run, agent: s.agent })), isNew: false });
  return (<>
    <div className="panel-sub" style={{ display: 'flex', alignItems: 'center' }}>
      <span style={{ flex: 1 }}>{t('Pipelines — this project')}<Hint text={t("This project's own jobs (checks, release, deploy), kept in its koy.yaml. Each step is a task, and KOY learns from every run. Scheduled pipelines run by themselves while the project is open in KOY.")} /></span>
      {!draft && <button className="btn sm" onClick={() => setDraft({ name: '', description: '', steps: [{ name: '', run: '', agent: 'aiops' }], isNew: true })}><IconPlus size={12} /> {t('New pipeline')}</button>}
    </div>
    {draft && <div className="card" style={{ padding: 10, margin: '6px 0' }}>
      <div className="set-grid">
        <div><label className="field" htmlFor="pl-name">{t('Name')}</label><input id="pl-name" type="text" value={draft.name} disabled={!draft.isNew} placeholder="checks" onChange={(e) => setDraft({ ...draft, name: e.target.value })} /></div>
        <div><label className="field" htmlFor="pl-desc">{t('Description')}</label><input id="pl-desc" type="text" value={draft.description} placeholder={t('What it does')} onChange={(e) => setDraft({ ...draft, description: e.target.value })} /></div>
      </div>
      <div className="panel-sub">{t('Steps — run in order, in the project folder; stops at the first failure')}</div>
      {draft.steps.map((s, i) => (
        <div key={i} style={{ display: 'flex', gap: 6, marginTop: 4 }}>
          <input type="text" aria-label={t('Step {n} name', { n: i + 1 })} placeholder={t('Name')} style={{ width: '28%' }} value={s.name} onChange={(e) => setDraft({ ...draft, steps: draft.steps.map((x, j) => (j === i ? { ...x, name: e.target.value } : x)) })} />
          <input type="text" aria-label={t('Step {n} command', { n: i + 1 })} placeholder={t('Command, e.g. {example}', { example: 'npm test' })} className="mono" style={{ flex: 1 }} value={s.run} onChange={(e) => setDraft({ ...draft, steps: draft.steps.map((x, j) => (j === i ? { ...x, run: e.target.value } : x)) })} />
          <select aria-label={t('Step {n} agent', { n: i + 1 })} style={{ width: 'auto' }} value={s.agent} onChange={(e) => setDraft({ ...draft, steps: draft.steps.map((x, j) => (j === i ? { ...x, agent: e.target.value } : x)) })}>{STEP_AGENTS.map((k) => <option key={k} value={k}>{k}</option>)}</select>
          <button className="icon-btn" aria-label={t('Remove step {n}', { n: i + 1 })} disabled={draft.steps.length === 1} onClick={() => setDraft({ ...draft, steps: draft.steps.filter((_, j) => j !== i) })}><IconX size={14} /></button>
        </div>))}
      <div style={{ display: 'flex', gap: 6, marginTop: 8 }}>
        <button className="btn sm" onClick={() => setDraft({ ...draft, steps: [...draft.steps, { name: '', run: '', agent: 'aiops' }] })}><IconPlus size={12} /> {t('Step')}</button>
        <span style={{ flex: 1 }} />
        <button className="btn sm" onClick={() => setDraft(null)}>{t('Cancel')}</button>
        <button className="btn sm primary" disabled={!draft.name.trim() || !draft.steps.some((s) => s.run.trim())} onClick={() => void save()}>{t('Save to koy.yaml')}</button>
      </div>
    </div>}
    {!draft && !!sugg.data?.length && sugg.data.map((s) => (
      <div key={s.name} className="strip" style={{ margin: '6px 0' }}>
        <span style={{ flex: 1 }}>{t('Suggested from this project:')} <b className="mono">{s.name}</b> — {s.steps.map((x) => x.run).join(' → ')}</span>
        <button className="btn sm" onClick={() => setDraft({ name: s.name, description: s.description, steps: s.steps, isNew: true })}>{t('Use…')}</button>
      </div>))}
    {!list.data?.length && !draft && !sugg.data?.length && <div className="small muted">{t('No pipelines in this project yet — create one, e.g. your checks or a deploy.')}</div>}
    {list.data?.map((p) => { const r = last(p.name); return (
      <div key={p.name} className="card" style={{ margin: '6px 0', padding: 8 }}>
        <div style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
          <strong className="small mono">{p.name}</strong>{p.description && <Hint text={p.description} />}
          <span className="small muted" style={{ flex: 1, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>{p.steps.map((x) => x.name).join(' → ')}</span>
          {r && <Badge kind={r.status === 'done' ? 'success' : r.status === 'running' ? 'accent' : r.status === 'failed' ? 'danger' : undefined}>{r.status}</Badge>}
          <button className="btn sm" aria-label={t('Run {name}', { name: p.name })} disabled={r?.status === 'running'} onClick={() => void run(p)}><IconPlayerPlay size={12} /> {t('Run')}</button>
          <button className="icon-btn" aria-label={t('Edit {name}', { name: p.name })} onClick={() => edit(p)}><IconPencil size={14} /></button>
          <button className="icon-btn" aria-label={t('Delete {name}', { name: p.name })} onClick={() => void del(p)}><IconTrash size={14} /></button>
        </div>
        <select aria-label={t('Schedule for {name}', { name: p.name })} style={{ marginTop: 6 }} value={p.schedule ? (SCHEDULES.find((x) => x.cron === p.schedule) ? p.schedule : '__custom') : '__off'} onChange={(e) => void schedule(p, e.target.value)}>
          {SCHEDULES.map((x) => <option key={x.label} value={x.cron ?? '__off'}>{t(x.label)}</option>)}
          <option value="__custom">{p.schedule && !SCHEDULES.some((x) => x.cron === p.schedule) ? t('Custom: {schedule}', { schedule: p.scheduleText ?? '' }) : t('Custom…')}</option>
        </select>
        <div className="small muted" style={{ marginTop: 3, whiteSpace: 'normal' }}>
          {p.nextRun ? t('Next: {date}', { date: new Date(p.nextRun).toLocaleString() }) : t('Not scheduled')}{r ? ` · ${t('last: {status}', { status: r.status })}${r.message ? ` — ${r.message}` : ''}` : ''}
        </div>
        {p.secrets.map((x) => (
          <div key={x.name} style={{ display: 'flex', gap: 6, alignItems: 'center', marginTop: 6 }}>
            <span className="small mono" style={{ flex: 'none' }}>{x.name}</span>
            <code className="small mono muted" style={{ flex: 1, minWidth: 0, overflow: 'hidden', textOverflow: 'ellipsis' }}>afliz secret set pipeline:{ui.project?.id}:{x.name}</code>
            <button className="btn sm" disabled={!ui.project} onClick={() => setInTerminal(`pipeline:${ui.project!.id}:${x.name}`, false)}>{x.set ? t('Change in terminal') : t('Set in terminal')}</button>
            {x.set ? <Badge kind="success">{t('set')}</Badge> : <Badge kind="warning">{t('missing')}</Badge>}
          </div>))}
      </div>); })}
  </>);
}
