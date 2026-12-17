import { useEffect, useLayoutEffect, useRef, useState, type ReactNode } from 'react';
import { IconCreditCard, IconPlugConnected, IconArchive, IconBell, IconBrain, IconBrandGithub, IconChevronDown, IconCpu, IconInfoCircle, IconMail, IconPalette, IconServer2, IconShieldLock } from '@tabler/icons-react';
import { PROFILE_CHOICE_OF, PROFILE_CHOICES, type SystemLoad, type DeviceReport, type Model, type OllamaStatus, type ProfileResolution, type Branch, type Agent, type CreateTaskRequest, type RoutingProfileKey, type WorkspaceTrust } from '@koy/shared';
import { inProject, api, ApiError } from '../api/client';
import { useFetch } from '../api/hooks';
import { useUi } from '../state';
import { SecretViaTerminal } from '../components/SecretViaTerminal';
import { RouterPill } from '../components/AppRouter';
import { Dialog, Switch } from '../components/ui';
import { UpdatesSection } from '../components/Updates';
import { IntegrationsSection } from '../components/Integrations';
import { Hint } from '../components/Tooltip';
import { MemorySection } from '../components/Memory';
import { ConnectionsMain, ConnectionsPanel } from '../views/Connections';
import { McpServersSection, type McpServer } from '../components/McpServers';
import { BillingSettings } from './Account';
import { LanguagePicker } from '../components/LanguagePicker';
import { PrivacyModeSetting } from '../components/Privacy';
import { CostSettings } from '../components/CostMeter';
import { FreeComputeLink } from '../components/FreeCompute';
import { LOCALES, automaticLocale, tk, useLanguageSetting, useT, type Locale } from '../i18n';

export function ConfirmDialog() {
  const { confirmState: c } = useUi(); const t = useT(); const [reason, setReason] = useState(''); const [checked, setChecked] = useState(false);
  const field = useRef<HTMLInputElement>(null); const selectedFor = useRef<unknown>(null);
  // Reset for a new prompt during render (not in an effect), so the field shows its starting value in the first commit.
  const [shownFor, setShownFor] = useState<typeof c | undefined>(undefined);
  if (shownFor !== c) { setShownFor(c); setReason(c?.opts.input?.value ?? ''); setChecked(false); }
  // Once per prompt: focus and pre-select (for a rename, just the file name — not the folder or extension). A layout
  // effect, so it happens before the browser handles the next keystroke — Chromium runs input ahead of React's
  // passive effects, and keys typed right after the dialog opened were lost.
  useLayoutEffect(() => {
    const el = field.current;
    if (!el || !c || selectedFor.current === c || el.value !== (c.opts.input?.value ?? '')) return;
    selectedFor.current = c;
    el.focus(); const s = c.opts.input?.select; if (s) el.setSelectionRange(s[0], s[1]); else el.select();
  });
  if (!c) return null; const o = c.opts;
  const needsText = !!o.reason || !!o.input;
  const ok = () => { if (!needsText || reason.trim()) c.resolve({ ok: true, reason: reason.trim(), ...(o.checkbox ? { checked } : {}) }); };
  return (
    <Dialog title={o.title ?? t('Please confirm')} onClose={() => c.resolve({ ok: false })} footer={<>
      <button className="btn" onClick={() => c.resolve({ ok: false })}>{t('Cancel')}</button>
      <button className={`btn ${o.danger ? 'danger' : 'primary'}`} disabled={needsText && !reason.trim()} onClick={ok}>{o.confirmLabel ?? t('Confirm')}</button></>}>
      <div style={{ whiteSpace: 'pre-wrap', lineHeight: 1.6 }}>{o.message}</div>
      {needsText && <input ref={field} type="text" aria-label={o.input ? o.message : t('Reason')} placeholder={o.input?.placeholder ?? (o.reason ? t('One-line reason') : '')} style={{ marginTop: 10 }}
        value={reason} onChange={(e) => setReason(e.target.value)} onKeyDown={(e) => { if (e.key === 'Enter') { e.preventDefault(); ok(); } }} />}
      {o.checkbox && <label style={{ display: 'flex', gap: 8, alignItems: 'center', marginTop: 10, cursor: 'pointer' }}><input type="checkbox" checked={checked} onChange={(e) => setChecked(e.target.checked)} /> {o.checkbox}</label>}
    </Dialog>
  );
}

export function TrustDialog() {
  const ui = useUi(); const t = useT(); const [w, setW] = useState<WorkspaceTrust | null>(null); const [ack, setAck] = useState(false); const [err, setErr] = useState('');
  useEffect(() => { api.post<WorkspaceTrust>('/trust/assess').then(setW).catch((e) => setErr(e.message)); }, []);
  const accept = async (mode: 'trust-defaults' | 'configure-limits' | 'no-agent-access') => {
    const r = await ui.guard(() => api.post('/trust/accept', { mode, acknowledgeElevatedRisk: ack })); if (r) ui.setNeedsTrust(false);
  };
  const high = w?.riskLevel === 'high';
  return (
    <Dialog title={t('Workspace Trust')} onClose={() => void accept('no-agent-access')} wide footer={w && <>
      <button className="btn" onClick={() => void accept('no-agent-access')}>{t('Open without agent access')}</button>
      <button className="btn" disabled={high && !ack} onClick={() => void accept('configure-limits')}>{t('Trust with limits')}</button>
      <button className="btn primary" disabled={high && !ack} onClick={() => void accept('trust-defaults')}>{t('Trust & continue')}</button></>}>
      {err && <div className="strip danger">{err}</div>}{!w && !err && <div className="muted">{t('Scanning workspace…')}</div>}
      {w && <>
        <p className="sec">{t('Agents can read and edit files in this folder. Review what KOY found before deciding.')}</p>
        <div className="kv"><div><div className="k">{t('Risk level')}</div><div className="v">{w.riskLevel}</div></div><div><div className="k">{t('Sandbox')}</div><div className="v">{w.sandboxMode}{w.sandboxAvailable ? '' : ` (${t('container unavailable')})`}</div></div>
          <div><div className="k">{t('Network')}</div><div className="v">{t('Not enforced yet')}</div></div><div><div className="k">{t('Allowed paths')}</div><div className="v mono">{w.allowedPaths.join(', ')}</div></div></div>
        {!!w.secretFindings.length && <div className="strip danger"><div><b>{t('Secret-like files found')}</b> {t('(excluded from agent context):')}{w.secretFindings.map((f) => <div key={f.path} className="mono small">{f.path} — {f.kind}</div>)}</div></div>}
        {high && <label style={{ display: 'flex', gap: 8, alignItems: 'center', marginTop: 8 }}><input type="checkbox" checked={ack} onChange={(e) => setAck(e.target.checked)} /> {t('I understand this workspace is high risk and want to grant agent access anyway.')}</label>}
      </>}
    </Dialog>
  );
}

/**
 * New task — one page: the goal and agent first, then where it runs, access, model and controls side by side.
 * `projectId`: a task in another project folder (Tasks across folders). With no folder open, pick one of your recent
 * projects: it opens for the task (as it would to run it).
 */
export function ComposerDialog({ goal, requestId, projectId: fixedProject }: { goal?: string; requestId?: string | null; projectId?: string }) {
  const ui = useUi(); const t = useT();
  const recent = useFetch<{ path: string; name: string }[]>(ui.project || fixedProject ? null : '/projects/recent');
  const [folder, setFolder] = useState<{ path: string; id: string } | null>(null);
  const projectId = fixedProject ?? folder?.id;
  const ready = !!(ui.project || projectId);
  const agents = useFetch<Agent[]>(ready ? inProject(projectId, '/agents') : null); const branches = useFetch<Branch[]>(ready ? inProject(projectId, '/git/branches') : null); const models = useFetch<Model[]>('/models');
  const [busy, setBusy] = useState(false); const [err, setErr] = useState('');
  const [more, setMore] = useState(false);
  const [f, setF] = useState({ goal: goal ?? '', role: 'implement', criteria: '', scope: 'src/**', baseBranch: '', fs: 'read-write' as 'none' | 'read' | 'read-write', shell: '', network: 'denied' as 'denied' | 'allowlist',
    profile: 'balanced' as RoutingProfileKey, model: '', approval: 'on-risk' as 'every-change' | 'on-risk' | 'final-only', tokens: '', cost: '', time: '', elevated: false });
  const set = <K extends keyof typeof f>(k: K, v: (typeof f)[K]) => setF((x) => ({ ...x, [k]: v }));
  const isElevated = f.network === 'allowlist' || f.shell.trim().length > 0;
  const pickFolder = async (path: string) => {
    if (!path) return setFolder(null);
    const r = await ui.guard(() => api.post<{ project: { id: string }; trustRequired: boolean }>('/projects/open', { path }));
    if (!r) return;
    if (r.trustRequired) { if (!(await ui.confirm({ title: t('Trust this folder?'), message: t('Agents will read {path}, run its checks and make changes you review.', { path }), confirmLabel: t('Trust') })).ok) return; await ui.guard(() => api.post(inProject(r.project.id, '/trust/accept'), { mode: 'trust-defaults' })); }
    setFolder({ path, id: r.project.id });
  };
  const body = (draft: boolean, confirmElevatedAccess: boolean): CreateTaskRequest => ({
    goal: f.goal, role: f.role, profile: f.profile, modelId: f.model || undefined, acceptanceCriteria: f.criteria || undefined, scopePaths: f.scope.split(',').map((s) => s.trim()).filter(Boolean),
    baseBranch: f.baseBranch || undefined, access: { filesystem: f.fs, shell: f.shell.split(',').map((s) => s.trim()).filter(Boolean), network: f.network },
    approvalPolicy: f.approval, budget: { ...(f.tokens ? { tokenLimit: +f.tokens } : {}), ...(f.cost ? { costLimit: +f.cost } : {}), ...(f.time ? { timeLimit: +f.time } : {}) },
    draft, confirmElevatedAccess, requestId: requestId ?? undefined,
  });
  const submit = async (draft: boolean) => {
    setBusy(true); setErr('');
    try { const task = await api.post<{ id: string }>(inProject(projectId, '/tasks'), body(draft, f.elevated)); ui.setDialog(null); ui.go('tasks', projectId ? `${projectId}::${task.id}` : task.id); ui.toast(draft ? t('Draft saved') : t('Task queued'), 'ok'); }
    catch (e) { setErr(e instanceof ApiError ? (e.code === 'WORKSPACE_NOT_TRUSTED' ? t('{error} Re-open the folder to grant trust.', { error: e.message }) : e.message) : String(e)); if (e instanceof ApiError && e.code === 'ELEVATED_ACCESS_CONFIRMATION_REQUIRED') setMore(true); }
    finally { setBusy(false); }
  };
  const valid = ready && f.goal.trim().length >= 3 && (!isElevated || f.elevated);
  const label = (k: RoutingProfileKey) => t(PROFILE_CHOICES.find((c) => c.key === PROFILE_CHOICE_OF[k])!.label);
  return (
    <Dialog title={t('New task')} wide onClose={() => ui.setDialog(null)} footer={<>
      <span className="small muted" style={{ flex: 1 }}>{ready ? `${t('Runs in an isolated worktree on its own agent/… branch')} · ${label(f.profile)}${f.model ? ` · ${models.data?.find((m) => m.id === f.model)?.name ?? f.model}` : ''} · ${f.approval === 'on-risk' ? t('approve on risk') : f.approval === 'every-change' ? t('approve every change') : t('final review only')}` : t('Pick a project folder first')}</span>
      <button className="btn" disabled={busy || !valid} onClick={() => void submit(true)}>{t('Save as draft')}</button>
      <button className="btn primary" disabled={busy || !valid} onClick={() => void submit(false)}>{t('Launch task')}</button></>}>
      {err && <div className="strip danger">{err}</div>}
      <div className="composer">
        {!ui.project && !fixedProject && <div className="composer-row"><label className="field" htmlFor="pf-folder">{t('Project folder')}</label>
          <select id="pf-folder" value={folder?.path ?? ''} onChange={(e) => void pickFolder(e.target.value)}><option value="">{t('Choose a recent project…')}</option>{recent.data?.map((r) => <option key={r.path} value={r.path}>{r.name} — {r.path}</option>)}</select></div>}
        <label className="field" htmlFor="g">{t('Goal')}</label>
        <textarea id="g" rows={3} autoFocus value={f.goal} placeholder={t('What should the agent do? e.g. Add a /health endpoint with a test')} onChange={(e) => set('goal', e.target.value)} />
        <div className="composer-grid">
          <div><label className="field" htmlFor="role">{t('Agent')}</label><select id="role" value={f.role} onChange={(e) => set('role', e.target.value)}>{(agents.data ?? [{ key: 'implement', name: 'Implement' } as Agent]).filter((a) => a.key !== 'orchestrator').map((a) => <option key={a.key} value={a.key}>{a.parent ? `  ${a.name} (${agents.data?.find((x) => x.key === a.parent)?.name ?? a.parent})` : a.name}</option>)}</select></div>
          <div><label className="field" htmlFor="pf">{t('Routing profile')}</label><select id="pf" value={PROFILE_CHOICE_OF[f.profile]} onChange={(e) => set('profile', e.target.value as RoutingProfileKey)}>{PROFILE_CHOICES.map((c) => <option key={c.key} value={c.key}>{t(c.label)} — {t(c.hint)}</option>)}</select></div>
          <div><label className="field" htmlFor="sp">{t('Paths it may touch')}</label><input id="sp" type="text" value={f.scope} onChange={(e) => set('scope', e.target.value)} placeholder="src/**, test/**" /></div>
          <div><label className="field" htmlFor="ap">{t('Approval')}</label><select id="ap" value={f.approval} onChange={(e) => set('approval', e.target.value as never)}><option value="every-change">{t('Approve every change')}</option><option value="on-risk">{t('Approve on risk')}</option><option value="final-only">{t('Final review only')}</option></select></div>
        </div>
        <label className="field" htmlFor="ac">{t('Acceptance criteria (optional)')}</label><textarea id="ac" rows={2} value={f.criteria} placeholder={t("How you'll know it's done")} onChange={(e) => set('criteria', e.target.value)} />
        <button className="link-btn small" style={{ marginTop: 10 }} aria-expanded={more} onClick={() => setMore(!more)}>{more ? t('Fewer options') : t('More options — branch, model, access, limits')}</button>
        {more && <div className="composer-grid" style={{ marginTop: 6 }}>
          <div><label className="field" htmlFor="bb">{t('Base branch')}</label><select id="bb" value={f.baseBranch} onChange={(e) => set('baseBranch', e.target.value)}><option value="">{t('Current branch')}</option>{branches.data?.filter((b) => !b.remote).map((b) => <option key={b.name}>{b.name}</option>)}</select></div>
          <div><label className="field" htmlFor="pm">{t('Model')}</label><select id="pm" value={f.model} onChange={(e) => set('model', e.target.value)}><option value="">{t('Let the profile choose (recommended)')}</option>{models.data?.filter((m) => m.active).map((m) => <option key={m.id} value={m.id}>{m.name}{m.kind === 'local' ? ` · ${t('local')}` : ''}</option>)}</select></div>
          <div><label className="field" htmlFor="fs">{t('Filesystem')}</label><select id="fs" value={f.fs} onChange={(e) => set('fs', e.target.value as never)}><option value="none">{t('None')}</option><option value="read">{t('Read-only')}</option><option value="read-write">{t('Read & write')}</option></select></div>
          <div><label className="field" htmlFor="nw">{t('Network')} · {t('Not enforced yet')}</label><select id="nw" value={f.network} onChange={(e) => set('network', e.target.value as never)}><option value="denied">{t('Denied')}</option><option value="allowlist">{t('Allow-list only')}</option></select></div>
          <div style={{ gridColumn: '1 / -1' }}><label className="field" htmlFor="sh">{t('Extra shell commands (comma-separated, beyond the defaults)')}</label><input id="sh" type="text" placeholder={t('e.g. {example}', { example: 'npm run build' })} value={f.shell} onChange={(e) => set('shell', e.target.value)} /></div>
          <div><label className="field" htmlFor="tk">{t('Token limit')}</label><input id="tk" type="text" inputMode="numeric" value={f.tokens} onChange={(e) => set('tokens', e.target.value)} /></div>
          <div><label className="field" htmlFor="cs">{t('Cost limit ($)')}</label><input id="cs" type="text" inputMode="decimal" value={f.cost} onChange={(e) => set('cost', e.target.value)} /></div>
          <div><label className="field" htmlFor="tm">{t('Time (min)')}</label><input id="tm" type="text" inputMode="numeric" value={f.time} onChange={(e) => set('time', e.target.value)} /></div>
          {ready && !f.model && <div style={{ gridColumn: '1 / -1' }}><RoutePreview profile={f.profile} goal={f.goal} role={f.role} scope={f.scope} /></div>}
        </div>}
        {isElevated && <label className="strip" style={{ display: 'flex', gap: 8, cursor: 'pointer', marginTop: 8 }}><input type="checkbox" checked={f.elevated} onChange={(e) => set('elevated', e.target.checked)} /> {t('Confirm elevated access: this task gets extra shell commands and/or network access.')}</label>}
      </div>
    </Dialog>
  );
}

/** Live evaluation for the task being composed: which model the profile picks for THIS goal, why, and the runners-up. */
function RoutePreview({ profile, goal, role, scope }: { profile: RoutingProfileKey; goal: string; role: string; scope: string }) {
  const t = useT(); const q = new URLSearchParams({ goal, role, scope }).toString();
  const r = useFetch<ProfileResolution>(`/routing/profiles/${profile}/resolve?${q}`, [q]).data;
  if (!r) return <div className="small muted" style={{ marginTop: 8 }}>{t('Evaluating models…')}</div>;
  return (
    <div className="profile-detail" style={{ marginTop: 10 }}>
      {r.requested === 'auto' && <div>{t('Auto')} → <b>{t(PROFILE_CHOICES.find((c) => c.key === PROFILE_CHOICE_OF[r.resolved])!.label)}</b>{r.autoReason ? `: ${r.autoReason}` : ''}</div>}
      {r.via === 'router' && <div><RouterPill model={r.modelName} /></div>}
      {r.modelName ? <div>{t('Picks')} <b>{r.modelName}</b> {t('for this {complexity} task', { complexity: r.complexity ?? 'normal' })} · {r.profile.latency} · {r.profile.cost}</div> : <div style={{ color: 'var(--warning)' }}>⚠ {r.warning}</div>}
      {r.reason && <div className="small muted">{r.reason}</div>}
      {!!r.candidates?.length && <div style={{ marginTop: 6 }}>{r.candidates.filter((c) => !(r.via === 'router' && !c.eligible && /API key/.test(c.note))).slice(0, 5).map((c) => (
        <div key={c.modelId} className="small" style={{ display: 'flex', gap: 6, opacity: c.eligible ? 1 : 0.55 }}>
          <span style={{ flex: 1 }}>{c.name}</span><span className="muted">{c.eligible ? c.score.toFixed(1) : c.note}</span></div>))}</div>}
    </div>
  );
}

export function BranchSwitchDialog({ target }: { target: string }) {
  const ui = useUi(); const t = useT(); const [dirty, setDirty] = useState<string[] | null>(null); const [err, setErr] = useState(''); const [notice, setNotice] = useState('');
  const run = async (dirtyResolution?: 'stash' | 'discard', confirmDiscard?: boolean) => {
    try { const r = await api.post<{ notice: string | null }>('/git/checkout', { name: target, dirtyResolution, confirmDiscard }); if (r.notice) ui.toast(r.notice, 'info'); ui.setDialog(null); ui.toast(t('Switched to {branch}', { branch: target }), 'ok'); }
    catch (e) { if (e instanceof ApiError && e.code === 'DIRTY_TREE') setDirty(((e.details as { files: { path: string }[] })?.files ?? []).map((x) => x.path)); else if (e instanceof ApiError && e.code === 'CONFIRMATION_REQUIRED') { if ((await ui.confirm({ message: e.message, danger: true, confirmLabel: t('Discard changes') })).ok) await run('discard', true); } else setErr((e as Error).message); }
  };
  useEffect(() => { void run(); /* eslint-disable-next-line react-hooks/exhaustive-deps */ }, []);
  void notice; void setNotice;
  if (dirty === null && !err) return null;
  return (
    <Dialog title={t('Switch to {branch}', { branch: target })} onClose={() => ui.setDialog(null)} footer={<>
      <button className="btn" onClick={() => ui.setDialog(null)}>{t('Cancel')}</button>
      <button className="btn danger" onClick={() => void run('discard')}>{t('Discard changes')}</button>
      <button className="btn primary" onClick={() => void run('stash')}>{t('Stash & switch')}</button></>}>
      {err ? <div className="strip danger">{err}</div> : <><p>{t('You have uncommitted changes. Stash them (kept safely, including untracked files) or discard them before switching.')}</p>{dirty!.map((p) => <div key={p} className="mono small">{p}</div>)}</>}
    </Dialog>
  );
}

/** Settings groups: shown as cards that expand and collapse (remembered per viewer), with a list to jump between them. */
const SETTINGS_GROUPS = [
  { id: 'appearance', title: tk('Appearance'), Icon: IconPalette },
  { id: 'connections', title: tk('Connections'), Icon: IconPlugConnected },
  { id: 'mcp', title: tk('MCP servers'), Icon: IconServer2 },
  { id: 'billing', title: tk('Billing & payment'), Icon: IconCreditCard },
  { id: 'computer', title: tk('This computer'), Icon: IconCpu },
  { id: 'agents', title: tk('Agents & memory'), Icon: IconBrain },
  { id: 'tasks', title: tk('Tasks'), Icon: IconArchive },
  { id: 'notifications', title: tk('Notifications'), Icon: IconBell },
  { id: 'github', title: tk('GitHub & issues'), Icon: IconBrandGithub },
  { id: 'mail', title: tk('Mail'), Icon: IconMail },
  { id: 'privacy', title: tk('Privacy'), Icon: IconShieldLock },
  { id: 'about', title: tk('About & updates'), Icon: IconInfoCircle },
] as const;
type GroupId = typeof SETTINGS_GROUPS[number]['id'];
const OPEN_KEY = 'koy.settings.open';
const DEFAULT_OPEN: GroupId[] = ['appearance', 'computer', 'about'];

export function SettingsDialog({ section }: { section?: string }) {
  const ui = useUi(); const s = ui.settings; const t = useT(); const [lang] = useLanguageSetting();
  const [open, setOpenState] = useState<GroupId[]>(() => { try { return JSON.parse(localStorage.getItem(OPEN_KEY) ?? 'null') ?? DEFAULT_OPEN; } catch { return DEFAULT_OPEN; } });
  const [active, setActive] = useState<GroupId>('appearance');
  const body = useRef<HTMLDivElement>(null);
  const mcp = useFetch<McpServer[]>('/mcp');
  // Opened at a section (e.g. Connections from a chat link or "Add key"): expand it and scroll to it.
  useEffect(() => { if (section && SETTINGS_GROUPS.some((g) => g.id === section)) jump(section as GroupId); }, [section]);
  if (!s) return null;
  const setOpen = (next: GroupId[]) => { setOpenState(next); try { localStorage.setItem(OPEN_KEY, JSON.stringify(next)); } catch { /* storage off */ } };
  const toggle = (id: GroupId) => setOpen(open.includes(id) ? open.filter((x) => x !== id) : [...open, id]);
  const jump = (id: GroupId) => {
    if (!open.includes(id)) setOpen([...open, id]);
    setActive(id);
    requestAnimationFrame(() => body.current?.querySelector(`#set-${id}`)?.scrollIntoView({ behavior: 'smooth', block: 'start' }));
  };
  const notif = { approvalNeeded: tk('Approval needed'), changeRejected: tk('Change rejected'), warningRaised: tk('Warnings'), taskFailed: tk('Task failed') } as const;
  const nMcp = mcp.data?.length ?? 0; const nTools = (mcp.data ?? []).filter((x) => x.status === 'ready' && x.agents).reduce((n, x) => n + x.tools.length, 0);
  const language = lang ? LOCALES[lang as Locale].name : t('Automatic — {language}', { language: LOCALES[automaticLocale()].name });
  const on = Object.values(s.notifications).filter(Boolean).length;
  const summary: Record<GroupId, string> = {
    appearance: t('{theme} theme · {size} text · {language}', { theme: s.theme === 'dark' ? t('Dark') : t('Light'), size: t(TEXT_SIZE[s.textScale] ?? s.textScale), language }),
    connections: t('Models, providers, local LLMs and app connectors'),
    mcp: nMcp ? `${nMcp === 1 ? t('{n} server', { n: nMcp }) : t('{n} servers', { n: nMcp })} · ${t('{n} tools for agents', { n: nTools })}` : t('Tools for agents over the Model Context Protocol'),
    billing: t('Plan, payment method and invoices'),
    computer: `${s.maxLocalRunners === 1 ? t('{n} local agent task at once', { n: s.maxLocalRunners }) : t('{n} local agent tasks at once', { n: s.maxLocalRunners })}${s.autoscale === false ? '' : ` · ${t('scales with load')}`}`,
    agents: s.agentMemory === false ? t("Agents don't learn") : t('Agents learn from your work'),
    tasks: s.taskArchiveDays === null ? t('Never archived') : t('Archived after {n} days', { n: s.taskArchiveDays ?? 14 }),
    notifications: t('{on} of {total} on', { on, total: Object.keys(s.notifications).length }),
    github: s.githubClientId ? t('OAuth app set') : t('Sign-in from Source Control'),
    mail: s.mailNotifyTo ? t('Notifications to {email}', { email: s.mailNotifyTo }) : t('Off'),
    privacy: `${s.privacyMode ? `${t('Privacy mode')} · ` : ''}${s.telemetryConsent ? t('Sharing usage events') : t('Nothing shared')}`,
    about: t('Tier: {tier}', { tier: s.tier }),
  };
  const content: Record<GroupId, ReactNode> = {
    appearance: <div className="set-grid">
      <div><label className="field" id="lang-l">{t('Language')}</label><LanguagePicker id="lang" labelledBy="lang-l" /></div>
      <div><label className="field" htmlFor="th">{t('Theme')}</label><select id="th" value={s.theme} onChange={(e) => void ui.patchSettings({ theme: e.target.value as never })}><option value="dark">{t('Dark')}</option><option value="light">{t('Light')}</option></select></div>
      <div><label className="field" htmlFor="ts">{t('Text size')}</label><select id="ts" value={s.textScale} onChange={(e) => void ui.patchSettings({ textScale: e.target.value as never })}><option value="small">{t('Small')}</option><option value="medium">{t('Medium')}</option><option value="large">{t('Large')}</option></select></div>
    </div>,
    computer: <>
      <label className="field" htmlFor="mlr">{t('Agent tasks on local models at the same time')}<Hint text={t('More tasks wait their turn. Cloud tasks always run in parallel. Applies to Ollama the next time KOY IDE 2 starts it.')} /></label>
      <select id="mlr" value={s.maxLocalRunners} onChange={(e) => void ui.patchSettings({ maxLocalRunners: +e.target.value })}>{[1, 2, 3, 4, 6, 8].map((n) => <option key={n} value={n}>{n}</option>)}</select>
      <button className="btn sm" style={{ marginTop: 8 }} onClick={() => ui.setDialog({ kind: 'device-setup' })}>{t('Check this computer…')}</button>
      <div style={{ marginTop: 6 }}><FreeComputeLink /></div>
      <div style={{ marginTop: 14 }}><AutoscaleSetting /></div>
    </>,
    agents: <MemorySection />,
    billing: <BillingSettings />,
    mcp: <McpServersSection />,
    connections: <div className="settings-connections"><div className="sc-list"><ConnectionsPanel /></div><div className="sc-detail"><ConnectionsMain /></div></div>,
    tasks: <div className="set-grid">
      <div><label className="field" htmlFor="tad">{t('Archive finished tasks after')}<Hint text={t('Done, failed and cancelled tasks leave the task list after this many days without changes. Find them under Tasks → Archived; restore any time.')} /></label>
        <select id="tad" value={s.taskArchiveDays === null ? 'never' : String(s.taskArchiveDays ?? 14)} onChange={(e) => void ui.patchSettings({ taskArchiveDays: e.target.value === 'never' ? null : +e.target.value })}>
          {[3, 7, 14, 30, 60, 90].map((n) => <option key={n} value={n}>{t('{n} days', { n })}</option>)}<option value="never">{t('Never')}</option></select></div>
      <div><label className="field" htmlFor="ttd">{t('Move archived tasks to the Trash after')}<Hint text={t('Archived tasks move to Tasks → Trash after this many more days. Nothing is deleted until you empty the Trash.')} /></label>
        <select id="ttd" value={s.taskTrashDays === null ? 'never' : String(s.taskTrashDays ?? 30)} onChange={(e) => void ui.patchSettings({ taskTrashDays: e.target.value === 'never' ? null : +e.target.value })}>
          {[7, 14, 30, 60, 90, 180].map((n) => <option key={n} value={n}>{t('{n} days', { n })}</option>)}<option value="never">{t('Never')}</option></select></div>
      <div style={{ gridColumn: '1 / -1', marginTop: 8 }}><div className="row"><span className="label">{t("Use a paid key when Afliz AI Router can't answer")}</span><Switch on={s.paidFallback === true} label={t("Use a paid key when Afliz AI Router can't answer")} onChange={(v) => void ui.patchSettings({ paidFallback: v })} /></div>
        <div className="small muted" style={{ marginTop: 4 }}>{t("Off: when Afliz AI Router can't answer (its allowance is used up, say), a task pauses until it's back instead of moving to a model key you pay for per token. A task you chose a model for never moves to another one.")}</div></div>
      <div style={{ gridColumn: '1 / -1', marginTop: 8 }}><div className="panel-sub">{t('Cost of model calls')}</div><CostSettings /></div>
    </div>,
    notifications: <div className="set-grid">{(Object.keys(s.notifications) as (keyof typeof s.notifications)[]).map((k) => <div key={k} className="row"><span className="label">{t(notif[k])}</span><Switch on={s.notifications[k]} label={t(notif[k])} onChange={(v) => void ui.patchSettings({ notifications: { ...s.notifications, [k]: v } })} /></div>)}</div>,
    github: <>
      <div className="set-grid">
        <div><label className="field" htmlFor="ghc">{t('OAuth App client ID (for “Sign in with GitHub”)')}<Hint text={t("Push and pull work without signing in when this computer's Git is set up (SSH key or credential helper). Sign in from Source Control for issues, Dependabot and pull requests.")} /></label>
          <input id="ghc" type="text" placeholder="Ov23li…" defaultValue={s.githubClientId ?? ''} onBlur={(e) => { const v = e.target.value.trim() || null; if (v !== s.githubClientId) void ui.patchSettings({ githubClientId: v }); }} /></div>
        <div><SecretViaTerminal slot="github:oauth-secret" label={t('Client secret (one-click sign-in in a KOY window)')} /></div>
      </div>
      <div className="small muted">{t('github.com → Settings → Developer settings → OAuth Apps → New. Callback URL:')} <span className="mono">http://127.0.0.1/oauth/github/callback</span> {t('(any port works). Tick “Enable Device Flow” for sign-in without a secret.')}</div>
      <IntegrationsSection />
    </>,
    mail: <>
      <label className="field" htmlFor="mnt">{t('Email notifications to')}<Hint text={t('Sent through your Mail app — connect Mail with “Send email” in Connections → App connectors. Messages contain the notification text only. Leave blank for off.')} /></label>
      <input id="mnt" type="text" placeholder="you@example.com" defaultValue={s.mailNotifyTo ?? ''} onBlur={(e) => { const v = e.target.value.trim() || null; if (v !== s.mailNotifyTo) void ui.patchSettings({ mailNotifyTo: v }); }} />
    </>,
    privacy: <><PrivacyModeSetting /><div style={{ display: 'flex', gap: 8, alignItems: 'center' }}><Switch on={s.telemetryConsent === true} label={t('Share usage events')} onChange={(v) => void ui.patchSettings({ telemetryConsent: v })} /><span className="small sec">{t('Share usage events — which views open and which buttons are clicked. Never your code, files, prompts or anything you type.')}</span></div></>,
    about: <><UpdatesSection /><div className="small muted" style={{ marginTop: 6 }}>{t('Tier: {tier}', { tier: s.tier })}</div></>,
  };
  const all = open.length === SETTINGS_GROUPS.length;
  return (
    <Dialog title={t('Settings')} size="xl" onClose={() => ui.setDialog(null)} footer={<>
      <button className="btn" onClick={() => setOpen(all ? [] : SETTINGS_GROUPS.map((g) => g.id))}>{all ? t('Collapse all') : t('Expand all')}</button>
      <span style={{ flex: 1 }} /><button className="btn primary" onClick={() => ui.setDialog(null)}>{t('Done')}</button></>}>
      <div className="settings">
        <nav className="settings-nav" aria-label={t('Settings sections')}>
          {SETTINGS_GROUPS.map(({ id, title, Icon }) => (
            <button key={id} className={`settings-nav-item ${active === id ? 'active' : ''}`} onClick={() => jump(id)}><Icon size={15} /><span>{t(title)}</span></button>))}
        </nav>
        <div className="settings-body" ref={body}>
          {SETTINGS_GROUPS.map(({ id, title, Icon }) => {
            const expanded = open.includes(id);
            return (
              <section key={id} id={`set-${id}`} className={`set-group ${expanded ? 'open' : ''}`}>
                <button className="set-head" aria-expanded={expanded} aria-controls={`set-${id}-body`} onClick={() => { toggle(id); setActive(id); }}>
                  <Icon size={17} className="set-icon" /><span className="set-title">{t(title)}</span>
                  <span className="set-summary">{summary[id]}</span><IconChevronDown size={15} className="set-chevron" />
                </button>
                <div id={`set-${id}-body`} className="set-body" hidden={!expanded}>{content[id]}</div>
              </section>);
          })}
        </div>
      </div>
    </Dialog>
  );
}

export function TelemetryDialog() {
  const ui = useUi(); const t = useT(); const choose = (v: boolean) => { void ui.patchSettings({ telemetryConsent: v }); ui.setDialog(null); };
  return (
    <Dialog title={t('Help improve KOY?')} onClose={() => choose(false)} footer={<><button className="btn" onClick={() => choose(false)}>{t('No thanks')}</button><button className="btn primary" onClick={() => choose(true)}>{t('Share usage events')}</button></>}>
      <p className="sec" style={{ lineHeight: 1.6 }}>{t("KOY can send usage events — which views open and which buttons are clicked — to Google Analytics, through Afliz's Firebase project. We don't collect your data: your code, file contents, prompts, keys and anything you type are never included. Nothing is sent until you choose, and you can change it any time in Settings → Privacy.")}</p>
    </Dialog>
  );
}

const TIER: Record<DeviceReport['recommendation']['tier'], string> = { cloud: tk('Cloud models'), light: tk('Light local models'), standard: tk('Standard local models'), performance: tk('Large local models') };
const TEXT_SIZE: Record<string, string> = { small: tk('Small'), medium: tk('Medium'), large: tk('Large') };

/** First launch (and Settings → This computer): what this machine can run, and one click to set KOY IDE 2 up for it. */
/** Settings → This computer: agent tasks scale with the computer's load (autoscale), with what it sees right now. */
function AutoscaleSetting() {
  const ui = useUi(); const t = useT(); const [n, setN] = useState(0);
  useEffect(() => { const id = setInterval(() => setN((x) => x + 1), 5000); return () => clearInterval(id); }, []);
  const l = useFetch<SystemLoad>('/system/load', [n]).data;
  return <>
    <Switch on={ui.settings?.autoscale !== false} label={t("Scale agent tasks with this computer's load")} onChange={(v) => void ui.patchSettings({ autoscale: v })} />
    <div className="small muted" style={{ marginTop: 4 }}>{t('When the computer stays busy, fewer agent tasks run: new ones wait in the queue and the newest is paused back to it, then picks up where it left off once there is room.')}</div>
    {l?.enabled && <div className="small" aria-label={t('Load now')} style={{ marginTop: 4 }}>
      {t('Now: {cpu}% CPU · {memory}% memory free · {running} running, room for {limit} of {max}', { cpu: l.cpu ?? '—', memory: l.freeMemory ?? '—', running: l.running, limit: l.limit, max: l.max })}{l.waiting ? ` · ${t('{n} waiting for the computer', { n: l.waiting })}` : ''}
    </div>}
  </>;
}

export function DeviceSetupDialog() {
  const ui = useUi(); const t = useT(); const rep = useFetch<DeviceReport>('/system/device'); const ol = useFetch<OllamaStatus>('/ollama');
  const r = rep.data?.recommendation; const dev = rep.data?.device;
  const [runners, setRunners] = useState<number | null>(null); const [profile, setProfile] = useState<RoutingProfileKey | null>(null);
  const [pull, setPull] = useState<boolean | null>(null); const [busy, setBusy] = useState(false);
  const canPull = !!ol.data && (ol.data.reachable || ol.data.canStart);
  // Ticked by default only when nothing suitable is installed; with a model that fits already there, the bigger one is optional.
  const doPull = !!r?.localModel && !r.localModelInstalled && canPull && (pull ?? r.downloadSuggested);
  const close = async () => { await ui.patchSettings({ deviceCheckDone: true }); ui.setDialog(null); };
  const apply = async () => {
    if (!r) return; setBusy(true);
    await ui.patchSettings({ deviceCheckDone: true, maxLocalRunners: runners ?? r.maxLocalRunners, routingProfile: profile ?? r.routingProfile });
    if (doPull) { const ok = await ui.guard(() => api.post('/ollama/pull', { name: r.localModel })); if (ok) ui.toast(t('Downloading {model} ({size} GB) — progress in Connections → Model keys', { model: r.localModel ?? '', size: r.downloadGb }), 'info'); }
    setBusy(false); ui.setDialog(null); ui.toast(t('KOY IDE 2 is set up for this computer'), 'ok');
  };
  const spec = (k: string, v: string, sub?: string) => <div><div className="k">{k}</div><div className="v">{v}</div>{sub && <div className="small muted">{sub}</div>}</div>;
  return (
    <Dialog title={t('Set up KOY IDE 2 for this computer')} wide onClose={() => void close()} footer={<>
      <button className="btn" onClick={() => void close()}>{t('Skip for now')}</button><span style={{ flex: 1 }} />
      <button className="btn primary" disabled={!r || busy} onClick={() => void apply()}>{busy ? t('Applying…') : doPull ? t('Apply & download {size} GB', { size: r!.downloadGb }) : t('Apply')}</button></>}>
      {!dev ? <div className="muted">{t('Checking CPU, memory, graphics and storage…')}</div> : <>
        <div className="kv device-specs" aria-label={t('This computer')}>
          {spec(t('Processor'), dev.cpu.model, `${t('{n} cores', { n: dev.cpu.cores })} · ${dev.arch}`)}
          {spec(t('Memory'), t('{n} GB RAM', { n: dev.memoryGb }))}
          {spec(t('Graphics'), dev.gpus.map((g) => g.name).join(', ') || t('None detected'), dev.gpus[0] ? (dev.gpus[0].unified ? t('Shares system memory (Metal)') : dev.gpus[0].vramGb ? t('{n} GB video memory', { n: dev.gpus[0].vramGb }) : undefined) : t('Models run on the CPU'))}
          {spec(t('Storage'), dev.storage ? t('{n} GB free', { n: dev.storage.freeGb }) : t('Unknown'), dev.storage ? t('of {n} GB', { n: dev.storage.totalGb }) : undefined)}
        </div>
        {r && <>
          <div className="panel-sub">{t('Recommended: {tier}', { tier: t(TIER[r.tier]) })}</div>
          {r.warnings.map((w) => <div key={w} className="strip">{w}</div>)}
          <ul className="small sec" style={{ margin: '4px 0 8px', paddingInlineStart: 18, lineHeight: 1.6 }}>{r.reasons.map((x) => <li key={x}>{x}</li>)}</ul>
          {r.localModel && <label className="row" style={{ gap: 8, cursor: canPull && !r.localModelInstalled ? 'pointer' : 'default' }}>
            <input type="checkbox" disabled={r.localModelInstalled || !canPull} checked={r.localModelInstalled || doPull} onChange={(e) => setPull(e.target.checked)} />
            <span className="label">{t('Local model')} <span className="mono">{r.localModel}</span> {r.localModelInstalled ? t('— already installed') : !canPull ? t('— install Ollama first (Connections → Model keys → Local models)') : r.installedFits.length ? t('— optional, {size} GB (you already have {models})', { size: r.downloadGb, models: r.installedFits.join(', ') }) : t('— download {size} GB', { size: r.downloadGb })}</span></label>}
          <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 10 }}>
            <div><label className="field" htmlFor="ds-run">{t('Local tasks at the same time')}</label>
              <select id="ds-run" value={runners ?? r.maxLocalRunners} onChange={(e) => setRunners(+e.target.value)}>{[1, 2, 3, 4, 6, 8].map((n) => <option key={n} value={n}>{n}{n === r.maxLocalRunners ? ` (${t('recommended')})` : ''}</option>)}</select></div>
            <div><label className="field" htmlFor="ds-prof">{t('Routing profile')}</label>
              <select id="ds-prof" value={PROFILE_CHOICE_OF[profile ?? r.routingProfile]} onChange={(e) => setProfile(e.target.value as RoutingProfileKey)}>{PROFILE_CHOICES.map((c) => <option key={c.key} value={c.key}>{t(c.label)} — {t(c.hint)}{c.key === PROFILE_CHOICE_OF[r.routingProfile] ? ` (${t('recommended')})` : ''}</option>)}</select></div>
          </div>
          <div className="small muted" style={{ marginTop: 8 }}>{t('Cloud models (DeepSeek, Anthropic, OpenAI, Gemini…) work on any computer — add a key in Connections → Model keys. You can change all of this later in Settings → This computer.')}</div>
          <div style={{ marginTop: 6 }}><FreeComputeLink /></div>
        </>}
      </>}
    </Dialog>
  );
}
