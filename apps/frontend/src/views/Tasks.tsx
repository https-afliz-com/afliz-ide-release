import { createContext, useContext, useEffect, useState, type ReactNode } from 'react';
import { IconArchive, IconFolderPlus, IconPlus, IconSearch, IconTrash, IconX } from '@tabler/icons-react';
import type { Agent, ChangeSet, EvidenceBundle, SecurityRecord, SecuritySeverity, McpCall, Task, TaskEvent, TaskListItem } from '@koy/shared';
import { api, inProject } from '../api/client';
import { folderName, useWorkspaceFolders, type Folder } from './folders';
import { useFetch } from '../api/hooks';
import { useUi } from '../state';
import { Badge, Dialog, Diff, StatusBadge, ago } from '../components/ui';
import { tk, useT } from '../i18n';
import { routeLabel, routeTip } from '../components/AppRouter';
import { useAllowanceClock, useRouterStatus } from '../components/RouterCard';
import { retriesAtReset, untilText } from '../components/routerLimit';
import { DeskSection } from './Desk';

/** Status groups (same as the API's `status` filter). */
const GROUPS: { key: string; label: string; statuses: Task['status'][] }[] = [
  { key: '', label: tk('All'), statuses: [] },
  { key: 'active', label: tk('Active'), statuses: ['queued', 'running', 'paused', 'recovery-required'] },
  { key: 'review', label: tk('Review'), statuses: ['awaiting-approval'] },
  { key: 'done', label: tk('Done'), statuses: ['done'] },
  { key: 'failed', label: tk('Failed'), statuses: ['failed', 'cancelled'] },
  { key: 'drafted', label: tk('Drafts'), statuses: ['drafted'] },
  // Finished tasks leave the list on their own (Settings → Tasks): archived, then moved to the Trash.
  { key: 'archived', label: tk('Archived'), statuses: [] },
  { key: 'trash', label: tk('Trash'), statuses: [] },
];
const SHELVES = ['archived', 'trash'];
/** The project folder of the task on screen (null = this window's project). */
const Scope = createContext<string | null>(null);
const useP = () => { const pid = useContext(Scope); return (u: string) => inProject(pid, u); };
/** Show one agent's tasks (Manage Agents → an agent → "See its tasks"). */
export function showTasksFor(agent: string) {
  try { localStorage.setItem(FILTER_KEY, JSON.stringify({ group: '', agent })); } catch { /* storage off */ }
  window.dispatchEvent(new CustomEvent('koy:tasks-filter', { detail: { group: '', agent } }));
}
/** The last filter used, per viewer (a convenience; the tasks themselves are saved by the gateway). */
const FILTER_KEY = 'koy.tasks.filter';
const loadFilter = (): { group: string; agent: string } => { try { return { group: '', agent: '', ...JSON.parse(localStorage.getItem(FILTER_KEY) ?? '{}') }; } catch { return { group: '', agent: '' }; } };

export function TasksPanel() {
  const ui = useUi(); const t = useT(); const [q, setQ] = useState('');
  const [filter, setFilterState] = useState(loadFilter);
  useEffect(() => {
    const on = (e: Event) => setFilterState((e as CustomEvent<{ group: string; agent: string }>).detail);
    window.addEventListener('koy:tasks-filter', on); return () => window.removeEventListener('koy:tasks-filter', on);
  }, []);
  const setFilter = (f: Partial<typeof filter>) => setFilterState((old) => { const next = { ...old, ...f }; try { localStorage.setItem(FILTER_KEY, JSON.stringify(next)); } catch { /* storage off */ } return next; });
  const params = new URLSearchParams({ view: 'compact', ...(q ? { q } : {}), ...(filter.group ? { status: filter.group } : {}), ...(filter.agent ? { agent: filter.agent } : {}) }).toString();
  // Compact list items (id, goal, status …): the full tasks are fetched only for the one you open.
  const tasks = useFetch<TaskListItem[]>(ui.project ? `/tasks?${params}` : null);
  const all = useFetch<TaskListItem[]>(ui.project ? '/tasks?view=compact' : null);
  const shelved = useFetch<TaskListItem[]>(ui.project ? '/tasks?view=compact&status=archived' : null);
  const trashed = useFetch<TaskListItem[]>(ui.project ? '/tasks?view=compact&status=trash' : null);
  const agents = useFetch<Agent[]>(ui.project ? '/agents' : null);
  const ws = useWorkspaceFolders();
  if (!ui.project) return <TasksEverywhere />;
  const everything = all.data ?? [];
  const count = (g: typeof GROUPS[number]) => (g.key === 'archived' ? shelved.data ?? [] : g.key === 'trash' ? trashed.data ?? [] : everything)
    .filter((t) => (SHELVES.includes(g.key) || !g.statuses.length || g.statuses.includes(t.status)) && (!filter.agent || t.role === filter.agent)).length;
  const emptyTrash = async () => {
    if (!(await ui.confirm({ title: t('Empty the Trash?'), message: t("Delete {n} task(s) for good, with their notes files and worktrees? This can't be undone.", { n: trashed.data?.length ?? 0 }), danger: true, confirmLabel: t('Delete for good') })).ok) return;
    const r = await ui.guard(() => api.del<{ deleted: number }>('/tasks/trash'));
    if (r) { ui.toast(t('Deleted {n} task(s)', { n: r.deleted }), 'ok'); tasks.reload(); trashed.reload(); }
  };
  const list = [...(tasks.data ?? [])].reverse(); // newest first
  // A lead agent's task (Explore's, AIOps' in /improve) with its sub-agents' tasks under it, in the order they ran.
  const ids = new Set(list.map((t) => t.id));
  const shown = list.filter((t) => !t.parentId || !ids.has(t.parentId)).flatMap((t) => [t, ...list.filter((c) => c.parentId === t.id).reverse()]);
  const filtered = !!(q || filter.group || filter.agent);
  return (
    <>
      <div className="panel-title"><span style={{ flex: 1 }}>{t('Tasks')}</span><button className="btn sm primary" onClick={() => ui.setDialog({ kind: 'composer' })}><IconPlus size={12} /> {t('New task')}</button></div>
      <DeskSection />
      <div style={{ position: 'relative', marginBottom: 8 }}><IconSearch size={13} style={{ position: 'absolute', insetInlineStart: 8, top: 9, color: 'var(--text-muted)' }} />
        <input type="search" placeholder={t('Search tasks')} aria-label={t('Search tasks')} style={{ paddingInlineStart: 26 }} value={q} onChange={(e) => setQ(e.target.value)} /></div>
      <div className="task-filter" role="group" aria-label={t('Filter by status')}>
        {GROUPS.map((g) => (
          <button key={g.key} className={`pill ${filter.group === g.key ? 'active' : ''}`} aria-pressed={filter.group === g.key} onClick={() => setFilter({ group: g.key })}>
            {t(g.label)} <span className="pill-count">{count(g)}</span>
          </button>
        ))}
      </div>
      <select aria-label={t('Filter by agent')} value={filter.agent} onChange={(e) => setFilter({ agent: e.target.value })} style={{ marginBottom: 8 }}>
        <option value="">{t('All agents')}</option>
        {agents.data?.filter((a) => a.key !== 'orchestrator').map((a) => <option key={a.key} value={a.key}>{a.name}</option>)}
      </select>
      <div className="folder-chips" role="group" aria-label={t('Project folders')}>
        <span className="chip active" data-tip={ui.project.path}>{ui.project.name}</span>
        {ws.folders.map((f) => (
          <span key={f.path} className={`chip ${f.locked ? 'locked' : ''}`} data-tip={f.locked ? `${f.path} — KOY Pro` : f.path}
            onClick={f.locked ? () => ui.setDialog({ kind: 'upgrade', feature: 'multi-folder' }) : undefined}>
            {f.locked && <span className="lock-badge">Pro</span>} {f.name}
            <button className="icon-btn" aria-label={t('Remove {name} from Tasks', { name: f.name })} onClick={(e) => { e.stopPropagation(); ws.remove(f.path); }}><IconX size={11} /></button>
          </span>))}
        <button className="chip" onClick={() => void ws.add()} data-tip={t('Run tasks in another project folder too (KOY Pro)')}><IconFolderPlus size={13} /> {t('Add folder')}</button>
      </div>
      <div className="small muted" style={{ marginBottom: 4 }}>{filtered ? t('{n} of {total} tasks', { n: shown.length, total: everything.length }) : everything.length === 1 ? t('{n} task · saved on this device', { n: everything.length }) : t('{n} tasks · saved on this device', { n: everything.length })}
        {filtered && <> · <button className="link-btn" onClick={() => { setQ(''); setFilter({ group: '', agent: '' }); }}>{t('Clear filter')}</button></>}</div>
      {shown.map((x) => (
        <div key={x.id} className={`row click ${ui.taskId === x.id ? 'sel' : ''}`} onClick={() => ui.setTaskId(x.id)} style={x.parentId && ids.has(x.parentId) ? { paddingInlineStart: 18, borderInlineStart: '2px solid var(--border-strong)', marginInlineStart: 6 } : undefined}>
          <span className="small muted mono" style={{ flex: 'none' }}>{x.id}</span>
          <span className="label" title={x.goal}>{x.goal}</span>
          <span className="small muted" style={{ flex: 'none' }} data-tip={t('Created {created} · updated {updated}', { created: new Date(x.createdAt).toLocaleString(), updated: new Date(x.updatedAt).toLocaleString() })}>{ago(x.updatedAt)}</span>
          <StatusBadge status={x.status} />
        </div>
      ))}
      {ws.folders.filter((f) => f.id && !f.locked).map((f) => <FolderTasks key={f.path} folder={f} params={params} />)}
      {filter.group === 'trash' && !!shown.length && <button className="btn sm danger" style={{ marginTop: 8 }} onClick={() => void emptyTrash()}><IconTrash size={12} /> {t('Empty Trash')}</button>}
      {tasks.data && !shown.length && <div className="empty">{filter.group === 'archived' ? t('Nothing archived. Finished tasks are archived by themselves after the days set in Settings → Tasks.') : filter.group === 'trash' ? t('The Trash is empty.') : filtered ? t('No tasks match this filter.') : t('No tasks yet.')}</div>}
    </>
  );
}

/**
 * Tasks with no folder open: every recent project's tasks, newest first. A project that's open in KOY shows its tasks
 * live; the others are read from this device (opening one of their tasks opens that project in this window).
 */
function TasksEverywhere() {
  const ui = useUi(); const t = useT();
  const all = useFetch<{ project: { path: string; name: string; id: string | null }; tasks: TaskListItem[] }[]>('/tasks/everywhere');
  const [q, setQ] = useState('');
  const n = q.trim().toLowerCase();
  const open = async (p: { path: string; id: string | null }, id: string) => {
    if (p.id) return ui.setTaskId(`${p.id}::${id}`);
    await ui.openProject(p.path, false); ui.go('tasks', id);
  };
  const total = all.data?.reduce((x, g) => x + g.tasks.length, 0) ?? 0;
  return (<>
    <div className="panel-title"><span style={{ flex: 1 }}>{t('Tasks')}</span><button className="btn sm primary" onClick={() => ui.setDialog({ kind: 'composer' })}><IconPlus size={12} /> {t('New task')}</button></div>
    <DeskSection />
    <div style={{ position: 'relative', marginBottom: 8 }}><IconSearch size={13} style={{ position: 'absolute', insetInlineStart: 8, top: 9, color: 'var(--text-muted)' }} />
      <input type="search" placeholder={t('Search tasks in all projects')} aria-label={t('Search tasks')} style={{ paddingInlineStart: 26 }} value={q} onChange={(e) => setQ(e.target.value)} /></div>
    <div className="small muted" style={{ marginBottom: 4 }}>{t('{tasks} in {projects}', { tasks: total === 1 ? t('{n} task', { n: total }) : t('{n} tasks', { n: total }), projects: all.data?.length === 1 ? t('{n} recent project', { n: 1 }) : t('{n} recent projects', { n: all.data?.length ?? 0 }) })}</div>
    {all.data?.map((g) => { const ts = g.tasks.filter((t) => !n || t.goal.toLowerCase().includes(n) || t.id.includes(n)); return (
      <div key={g.project.path}>
        <div className="panel-sub" style={{ display: 'flex', alignItems: 'center' }}><span style={{ flex: 1 }} data-tip={g.project.path}>{g.project.name}</span>
          <button className="link-btn small" onClick={() => void ui.openProject(g.project.path, false)}>{t('Open')}</button></div>
        {ts.slice(0, 15).map((t) => (
          <div key={t.id} className={`row click ${ui.taskId === `${g.project.id}::${t.id}` ? 'sel' : ''}`} onClick={() => void open(g.project, t.id)}>
            <span className="small muted mono" style={{ flex: 'none' }}>{t.id}</span><span className="label" title={t.goal}>{t.goal}</span>
            <span className="small muted" style={{ flex: 'none' }}>{ago(t.updatedAt)}</span><StatusBadge status={t.status} />
          </div>))}
        {!ts.length && <div className="small muted">{n ? t('No match.') : t('No tasks.')}</div>}
      </div>); })}
    {all.data && !all.data.length && <div className="empty">{t('No recent projects yet. Open a folder, or start a task with “New task”.')}</div>}
  </>);
}

/** Another project folder's tasks (Tasks across folders): refreshed every few seconds; new tasks go there from its "+". */
function FolderTasks({ folder, params }: { folder: Folder; params: string }) {
  const ui = useUi(); const t = useT();
  const tasks = useFetch<TaskListItem[]>(inProject(folder.id, `/tasks?${params}`));
  useEffect(() => { const i = window.setInterval(() => tasks.reload(), 5000); return () => window.clearInterval(i); }, [folder.id]);
  const list = [...(tasks.data ?? [])].reverse();
  return (<>
    <div className="panel-sub" style={{ display: 'flex', alignItems: 'center' }}>
      <span style={{ flex: 1 }} data-tip={folder.path}>{folder.name}</span>
      <button className="icon-btn" aria-label={t('New task in {name}', { name: folder.name })} onClick={() => ui.setDialog({ kind: 'composer', projectId: folder.id! })}><IconPlus size={13} /></button>
    </div>
    {list.map((t) => (
      <div key={t.id} className={`row click ${ui.taskId === `${folder.id}::${t.id}` ? 'sel' : ''}`} onClick={() => ui.setTaskId(`${folder.id}::${t.id}`)}>
        <span className="small muted mono" style={{ flex: 'none' }}>{t.id}</span><span className="label" title={t.goal}>{t.goal}</span>
        <span className="small muted" style={{ flex: 'none' }}>{ago(t.updatedAt)}</span><StatusBadge status={t.status} />
      </div>))}
    {tasks.data && !list.length && <div className="small muted">{t('No tasks here yet.')}</div>}
  </>);
}

const TABS = [tk('Overview'), tk('Activity'), tk('Changes'), tk('Evidence'), tk('Recovery')] as const;

export function TasksMain() {
  const ui = useUi(); const t = useT();
  // A task in another project folder is selected as "<projectId>::<taskId>" (Tasks across folders).
  const [scope, taskId] = ui.taskId?.includes('::') ? ui.taskId.split('::') as [string, string] : [null, ui.taskId];
  const P = (u: string) => inProject(scope, u); const [tab, setTab] = useState<typeof TABS[number]>('Overview');
  const fetched = useFetch<Task>((ui.project || scope) && ui.taskId ? P(`/tasks/${taskId}`) : null);
  if (!ui.project && !scope) return <div className="empty" style={{ margin: 'auto' }}>{t('Pick a task on the left — from any of your recent projects.')}</div>;
  const task = fetched.data;
  if (!ui.taskId || !task) return <div className="empty" style={{ margin: 'auto' }}>{t('Select a task, or create one with “New task”.')}</div>;
  const call = (p: string, b?: unknown) => ui.guard(() => api.post<Task>(P(`/tasks/${task.id}/${p}`), b));
  const decline = async () => { const r = await ui.confirm({ title: t('Decline task'), message: t('A one-line reason is required.'), reason: true, danger: true, confirmLabel: t('Decline') }); if (r.ok) await call('decline', { reason: r.reason }); };
  const remove = async () => { if ((await ui.confirm({ message: t('Remove this task and its notes file ({path})?', { path: task.filePath }), danger: true, confirmLabel: t('Remove') })).ok) { await ui.guard(() => api.del(P(`/tasks/${task.id}`))); ui.setTaskId(null); } };
  const mcpOpen = !!task.mcpCalls?.some((c) => c.state === 'pending' || c.state === 'running');
  const budgetPct = (u: number, l: number) => Math.min(100, Math.round((u / (l || 1)) * 100));
  return (
    <Scope.Provider value={scope}><div className="main-scroll">
      <div style={{ display: 'flex', gap: 10, alignItems: 'center', flexWrap: 'wrap' }}><h2 className="h1" style={{ flex: 1 }}>{task.goal}</h2>{scope && <Badge>{folderName(scope)}</Badge>}<StatusBadge status={task.status} /></div>
      <div className="small muted mono">{task.id} · {task.role} · {t('created {date}', { date: new Date(task.createdAt).toLocaleString() })} · {t('updated {when}', { when: ago(task.updatedAt) })}{task.trashedAt ? ` · ${t('in the Trash since {date}', { date: new Date(task.trashedAt).toLocaleDateString() })}` : task.archivedAt ? ` · ${t('archived {date}', { date: new Date(task.archivedAt).toLocaleDateString() })}` : ''} · {task.filePath}{task.parentId && <> · {t('reports to')} <button className="link-btn mono" onClick={() => ui.setTaskId(scope ? `${scope}::${task.parentId}` : task.parentId!)}>{task.parentId}</button></>}</div>
      {task.status === 'awaiting-approval' && <div className="strip"><span style={{ flex: 1 }}>{t('Awaiting your approval: {action}', { action: task.nextAction })}</span>
        <button className="btn sm primary" disabled={mcpOpen} onClick={() => void call('approve')}>{t('Approve')}</button><button className="btn sm danger" onClick={() => void decline()}>{t('Decline…')}</button></div>}
      {!!task.mcpCalls?.length && <McpCalls task={task} onAct={(id, act) => void call(`mcp-calls/${id}/${act}`)} />}
      {task.status === 'paused' && (task.routerLimit ? <RouterPaused task={task} onResume={() => void call('recovery', { action: 'resume' })} />
        : <div className="strip">{t('Paused: {action}', { action: task.nextAction })}</div>)}
      {task.status === 'failed' && <div className="strip danger">{t('Failed: {action}', { action: task.nextAction })}</div>}
      {task.modelSwitches?.map((m, i) => <div key={i} className={m.paid ? 'strip warning' : 'strip'} data-testid="model-switch">{m.paid
        ? t('Switched from {from} to {to}, billed per token on your key: {reason}', { from: m.from, to: m.to, reason: m.reason })
        : t('Switched from {from} to {to}: {reason}', { from: m.from, to: m.to, reason: m.reason })}</div>)}
      <div style={{ display: 'flex', gap: 8, margin: '8px 0', flexWrap: 'wrap' }}>
        {task.status === 'drafted' && <button className="btn primary sm" onClick={() => void call('launch')}>{t('Launch')}</button>}
        {['queued', 'running', 'paused', 'awaiting-approval'].includes(task.status) && <button className="btn sm danger" onClick={() => void call('cancel')}>{t('Cancel')}</button>}
        {['done', 'failed', 'cancelled'].includes(task.status) && !task.archivedAt && <button className="btn sm" onClick={() => void call('archive')}><IconArchive size={12} /> {t('Archive')}</button>}
        {['done', 'failed', 'cancelled'].includes(task.status) && !task.trashedAt && <button className="btn sm" onClick={() => void call('trash')}><IconTrash size={12} /> {t('Move to Trash')}</button>}
        {(task.archivedAt || task.trashedAt) && <button className="btn sm" onClick={() => void call('restore')}>{t('Restore')}</button>}
        <button className="btn sm" onClick={() => void remove()}>{t('Remove')}</button>
      </div>
      <div className="tabs" role="tablist">{TABS.map((x) => <button key={x} role="tab" aria-selected={tab === x} className={`tab ${tab === x ? 'active' : ''}`} onClick={() => setTab(x)}>{t(x)}</button>)}</div>
      {tab === 'Overview' && <Overview task={task} pct={budgetPct} onSaved={fetched.reload} />}
      {tab === 'Activity' && <Activity id={task.id} />}
      {tab === 'Changes' && <Changes id={task.id} />}
      {tab === 'Evidence' && <Evidence id={task.id} />}
      {tab === 'Recovery' && <Recovery task={task} onAct={(a) => void call('recovery', { action: a })} />}
    </div></Scope.Provider>
  );
}

const CALL_STATE: Record<McpCall['state'], [string, 'success' | 'danger' | 'warning' | 'accent' | undefined]> = {
  pending: [tk('waiting for you'), 'warning'], running: [tk('running'), 'accent'], done: [tk('done'), 'success'], failed: [tk('failed'), 'danger'],
  unknown: [tk('result unknown'), 'danger'], declined: [tk('declined'), undefined], expired: [tk('not sent'), undefined],
};
/** MCP calls the agent proposed: nothing is sent until the user runs it, with exactly these arguments. */
function McpCalls({ task, onAct }: { task: Task; onAct(id: string, act: 'run' | 'decline'): void }) {
  const t = useT(); const [busy, setBusy] = useState<string | null>(null);
  const act = (id: string, a: 'run' | 'decline') => { setBusy(id); onAct(id, a); setTimeout(() => setBusy(null), 1000); };
  return (
    <div className="card" data-testid="mcp-calls" style={{ marginTop: 8 }}><b>{t('MCP calls the agent proposed')}</b>
      <div className="small sec">{t('They may change something outside this project. Each is sent only if you run it, exactly as shown.')}</div>
      {task.mcpCalls!.map((c) => { const [label, kind] = CALL_STATE[c.state]; return (
        <div key={c.id} data-testid="mcp-call" style={{ marginTop: 8 }}>
          <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}><span style={{ flex: 1 }}><b className="mono">{c.tool}</b> <span className="muted">· {c.serverName}</span></span><Badge kind={kind}>{t(label)}</Badge>
            {c.state === 'pending' && task.status === 'awaiting-approval' && <><button className="btn sm primary" disabled={busy === c.id} onClick={() => act(c.id, 'run')}>{t('Run')}</button><button className="btn sm danger" disabled={busy === c.id} onClick={() => act(c.id, 'decline')}>{t('Decline')}</button></>}</div>
          <pre className="mono small" style={{ whiteSpace: 'pre-wrap', overflowWrap: 'anywhere', maxHeight: 320, overflow: 'auto' }}>{JSON.stringify(c.arguments, null, 2)}</pre>
          {c.result && <pre className="mono small muted" style={{ whiteSpace: 'pre-wrap', overflowWrap: 'anywhere', maxHeight: 200, overflow: 'auto' }}>{c.result}</pre>}
        </div>); })}
    </div>);
}

function Overview({ task, pct, onSaved }: { task: Task; pct(u: number, l: number): number; onSaved(): void }) {
  const P = useP();
  const ui = useUi(); const t = useT(); const [edit, setEdit] = useState<string | null>(null);
  const b = task.budget;
  return (<>
    <div className="kv">
      <div><div className="k">{t('Profile')}</div><div className="v">{task.profile}{task.profile === 'auto' && ` → ${task.resolution.resolved}`}</div></div>
      <div><div className="k">{t('Model')}</div><div className="v" data-tip={task.route ? routeTip(t, task.route) : undefined}>{task.route ? routeLabel(t, task.route) : task.resolution.modelName ?? '—'}</div></div>
      <div><div className="k">{t('Branch')}</div><div className="v mono">{task.worktree?.branch ?? t('no worktree')}</div></div>
      <div><div className="k">{t('Sandbox')}</div><div className="v">{task.worktree?.sandbox ?? '—'}</div></div>
      <div><div className="k">{t('Filesystem')}</div><div className="v">{task.access.filesystem}</div></div>
      <div><div className="k">{t('Network')}</div><div className="v">{t('Not enforced yet')}</div></div>
      <div><div className="k">{t('Shell')}</div><div className="v">{task.access.shell.join(', ') || t('none')}</div></div>
      <div><div className="k">{t('Approval')}</div><div className="v">{task.approvalPolicy}</div></div>
      <div><div className="k">{t('Scope')}</div><div className="v mono">{task.scope.paths.join(', ')}</div></div>
      <div><div className="k">{t('Depends on')}</div><div className="v">{task.dependsOn.join(', ') || '—'}</div></div>
    </div>
    {task.resolution.autoReason && task.profile === 'auto' && <div className="profile-detail">{t('Auto chose {profile}: {reason}', { profile: task.resolution.resolved, reason: task.resolution.autoReason })}</div>}
    {task.acceptanceCriteria && <div className="card"><div className="small muted">{t('Acceptance criteria')}</div>{task.acceptanceCriteria}</div>}
    <div className="card"><div className="small muted">{t('Budget')}</div>
      {([[tk('Tokens'), b.tokensUsed, b.tokenLimit], [tk('Cost ($)'), b.costUsed, b.costLimit], [tk('Minutes'), b.timeUsed, b.timeLimit]] as const).map(([n, u, l]) => (
        <div key={n} style={{ marginTop: 6 }}><div className="small">{t(n)}: {u} / {l}</div><div className={`bar ${pct(u, l) > 80 ? 'hot' : ''}`}><i style={{ width: `${pct(u, l)}%` }} /></div></div>))}</div>
    <div className="card"><div style={{ display: 'flex', alignItems: 'center' }}><span className="small muted" style={{ flex: 1 }}>{t('Notes')} · {task.filePath}</span>
      {edit === null ? <button className="btn sm" onClick={() => setEdit(task.notes)}>{t('Modify')}</button> : <><button className="btn sm primary" onClick={async () => { if (await ui.guard(() => api.put(P(`/tasks/${task.id}/notes`), { notes: edit }))) { setEdit(null); onSaved(); } }}>{t('Save')}</button> <button className="btn sm" onClick={() => setEdit(null)}>{t('Cancel')}</button></>}</div>
      {edit === null ? <pre className="mono small" style={{ whiteSpace: 'pre-wrap' }}>{task.notes || t('(empty)')}</pre> : <textarea className="code" rows={10} value={edit} onChange={(e) => setEdit(e.target.value)} aria-label={t('Task notes')} />}
    </div>
  </>);
}

function Activity({ id }: { id: string }) {
  const P = useP(); const t = useT();
  const ev = useFetch<TaskEvent[]>(P(`/tasks/${id}/events`));
  return <>{ev.data?.length ? [...ev.data].reverse().map((e) => <div key={e.id} className="row"><span className="badge">{e.kind}</span><span className="label" style={{ whiteSpace: 'normal' }}>{e.text}</span><span className="small muted">{e.actor} · {ago(e.timestamp)}</span></div>) : <div className="empty">{t('No activity yet.')}</div>}</>;
}
const OPEN_CS = ['pending', 'partially-reviewed', 'policy-blocked'];
/** A task's change sets: review each file, edit its content, add a file, then Apply & commit or Reject — like Source Control. */
function Changes({ id }: { id: string }) {
  const P = useP(); const t = useT();
  const cs = useFetch<ChangeSet[]>(P(`/changesets?taskId=${id}`)); const ui = useUi();
  const [edit, setEdit] = useState<{ csId: string | null; path: string; content: string; isNew: boolean } | null>(null);
  const approve = async (c: ChangeSet) => {
    let stepUp = false;
    if (c.status === 'policy-blocked') { const r = await ui.confirm({ title: t('Step-up approval'), message: `${c.blockedReason ?? t('This change touches protected paths.')}\n\n${t('Approve anyway?')}`, danger: true, confirmLabel: t('Approve with step-up') }); if (!r.ok) return; stepUp = true; }
    if (c.testWarning && !stepUp) { const r = await ui.confirm({ title: t('Tests are not passing'), message: `${c.testWarning}\n\n${t('Approve anyway?')}`, danger: true, confirmLabel: t('Approve anyway') }); if (!r.ok) return; stepUp = true; }
    if (await ui.guard(() => api.post(P(`/changesets/${c.id}/approve`), { stepUp }))) { ui.toast(t('Applied & committed'), 'ok'); cs.reload(); }
  };
  const reject = async (c: ChangeSet) => {
    const r = await ui.confirm({ title: t('Reject changes'), message: t('Why are you rejecting this change? (one line)'), reason: true, danger: true, confirmLabel: t('Reject') });
    if (r.ok && await ui.guard(() => api.post(P(`/changesets/${c.id}/reject`), { reason: r.reason }))) cs.reload();
  };
  const openFile = async (c: ChangeSet, path: string) => {
    const r = await ui.guard(() => api.get<{ content: string }>(P(`/changesets/${c.id}/files/content?path=${encodeURIComponent(path)}`)));
    if (r) setEdit({ csId: c.id, path, content: r.content, isNew: false });
  };
  const newFile = async () => {
    const path = await ui.ask({ title: t('New file change'), message: t('Path of the file to create or change (inside the project):'), placeholder: 'src/example.ts' });
    if (!path?.trim()) return;
    let content = ''; try { content = (await api.get<{ content: string }>(P(`/fs/content?path=${encodeURIComponent(path.trim())}`))).content; } catch { /* a new file */ }
    setEdit({ csId: null, path: path.trim(), content, isNew: true });
  };
  const save = async () => {
    if (!edit) return;
    const url = edit.csId ? `/changesets/${edit.csId}/files/content` : `/tasks/${id}/changes`;
    if (await ui.guard(() => api.post(P(url), { path: edit.path, content: edit.content }))) { setEdit(null); cs.reload(); ui.toast(t('{path} staged for review', { path: edit.path }), 'ok'); }
  };
  const list = cs.data ?? [];
  return (<>
    <div style={{ display: 'flex', gap: 8, marginBottom: 10 }}>
      <button className="btn sm" onClick={() => void newFile()}><IconPlus size={13} /> {t('File change')}</button>
      <button className="btn sm" style={{ marginInlineStart: 'auto' }} onClick={() => ui.go('scm')}>{t('Open in Source Control')}</button>
    </div>
    {!list.length && <div className="empty">{t("No changes yet. An agent's changes appear here; you can also add a file change yourself.")}</div>}
    {list.map((c) => { const open = OPEN_CS.includes(c.status); return <div key={c.id} className="card">
      <div style={{ display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap' }}><Badge kind={c.status === 'committed' || c.status === 'approved' ? 'success' : c.status === 'rejected' ? 'danger' : 'warning'}>{c.status}</Badge>
        <span className="small muted">{c.id}{c.commit ? ` · ${c.commit.slice(0, 7)}` : ''}</span>
        {open && <span style={{ marginInlineStart: 'auto', display: 'flex', gap: 6 }}><button className="btn sm primary" onClick={() => void approve(c)}>{t('Apply & commit')}</button><button className="btn sm danger" onClick={() => void reject(c)}>{t('Reject…')}</button></span>}</div>
      {c.blockedReason && open && <div className="strip">{c.blockedReason}</div>}
      {c.testWarning && open && <div className="strip">{c.testWarning}</div>}
      {c.rejectionReason && <div className="strip">{t('Rejected: {reason}', { reason: c.rejectionReason })}</div>}
      {c.files.map((f) => <div key={f.path} style={{ marginTop: 10 }}>
        <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}><span className="small mono">{f.path} +{f.additions}/-{f.deletions}</span>
          {open && <button className="btn sm" style={{ marginInlineStart: 'auto' }} onClick={() => void openFile(c, f.path)}>{t('Edit')}</button>}</div>
        <Diff patch={f.patch} /></div>)}
    </div>; })}
    {edit && <Dialog wide title={`${edit.isNew ? t('File change') : t('Edit')} — ${edit.path}`} onClose={() => setEdit(null)}
      footer={<><button className="btn" onClick={() => setEdit(null)}>{t('Cancel')}</button><button className="btn primary" onClick={() => void save()}>{t('Stage for review')}</button></>}>
      <div className="small muted" style={{ marginBottom: 6 }}>{t('The whole file as it should be after approval. Nothing is written until you Apply & commit.')}</div>
      <textarea className="mono" aria-label={t('Content of {path}', { path: edit.path })} spellCheck={false} value={edit.content} onChange={(e) => setEdit({ ...edit, content: e.target.value })}
        style={{ width: '100%', minHeight: 360, resize: 'vertical', fontSize: 12 }} />
    </Dialog>}
  </>);
}
function Evidence({ id }: { id: string }) {
  const P = useP(); const t = useT();
  const ev = useFetch<EvidenceBundle>(P(`/tasks/${id}/evidence`)); const e = ev.data;
  if (!e) return null;
  return (<>
    <Badge kind={e.completionState === 'complete' ? 'success' : e.completionState === 'blocked' ? 'danger' : 'warning'}>{e.completionState}</Badge>
    <div className="small muted" style={{ margin: '6px 0' }}>{t('Required: {list}', { list: e.requiredEvidence.join(', ') || t('none') })}</div>
    <div className="card"><div className="small muted">{t('Tests')}</div><pre className="mono small">{e.tests || '—'}</pre></div>
    <div className="card"><div className="small muted">{t('Commands')}</div>{e.commands.map((c, i) => <div key={i} className="mono small">$ {c}</div>)}{!e.commands.length && '—'}</div>
    <div className="card"><div className="small muted">{t('Files changed')}</div>{e.filesChanged.map((f) => <div key={f} className="mono small">{f}</div>)}{!e.filesChanged.length && '—'}</div>
    {e.securityRecords?.length ? <SecurityReview records={e.securityRecords} /> : <div className="card"><div className="small muted">{t('Findings')}</div>{e.findings.map((f, i) => <div key={i}>• {f}</div>)}{!e.findings.length && '—'}</div>}
  </>);
}
const SEVERITY: Record<SecuritySeverity, { label: string; kind?: 'danger' | 'warning' | 'accent' }> = {
  critical: { label: tk('Critical'), kind: 'danger' }, high: { label: tk('High'), kind: 'danger' }, medium: { label: tk('Medium'), kind: 'warning' },
  low: { label: tk('Low'), kind: 'accent' }, informational: { label: tk('Informational') },
};
const SEVERITY_ORDER: SecuritySeverity[] = ['critical', 'high', 'medium', 'low', 'informational'];
/** Where a record points: its sink (the trace's last step), else its first evidence. */
const place = (r: SecurityRecord) => { const p = r.trace.at(-1) ?? r.evidence[0]; return p ? `${p.file}:${p.line}` : ''; };
/** CyberSecurity's records: confirmed findings with their severity and fix; what needs validation, apart; rejected ones folded. */
function SecurityReview({ records }: { records: SecurityRecord[] }) {
  const t = useT();
  const sev = (r: SecurityRecord): SecuritySeverity => r.severity?.overall_severity ?? 'informational';
  const confirmed = records.filter((r) => r.verdict === 'confirmed').sort((a, b) => SEVERITY_ORDER.indexOf(sev(a)) - SEVERITY_ORDER.indexOf(sev(b)));
  const unproven = records.filter((r) => r.verdict === 'needs_validation');
  const rejected = records.filter((r) => r.verdict === 'rejected');
  const head = (r: SecurityRecord, badge?: ReactNode) => <div style={{ display: 'flex', gap: 6, alignItems: 'center', flexWrap: 'wrap' }}>{badge}<b>{r.title}</b><span className="small mono muted">{place(r)}</span></div>;
  return (<>
    <div className="card" data-testid="security-confirmed"><div className="small muted">{t('Security review')}</div>
      {confirmed.map((r) => <div key={r.fingerprint} style={{ marginTop: 8 }}>
        {head(r, <Badge kind={SEVERITY[sev(r)].kind}>{t(SEVERITY[sev(r)].label)}</Badge>)}
        <div className="small prose">{r.description}</div>
        {r.remediation && <div className="small prose">{t('Fix: {fix}', { fix: r.remediation.strategy })}</div>}
      </div>)}
      {!confirmed.length && <div className="small">{t('Nothing confirmed')}</div>}
    </div>
    {unproven.length > 0 && <div className="card" data-testid="security-needs-validation"><div className="small muted">{t('Needs validation')}</div>
      {unproven.map((r) => <div key={r.fingerprint} style={{ marginTop: 8 }}>
        {head(r)}
        {r.blockers?.map((b, i) => <div key={i} className="small prose">{t('Missing: {fact}', { fact: b })}</div>)}
        {r.validation_plan?.local && <div className="small muted prose">{t('Check locally: {plan}', { plan: r.validation_plan.local })}</div>}
        {r.validation_plan?.deployment && <div className="small muted prose">{t('Owner check: {plan}', { plan: r.validation_plan.deployment })}</div>}
      </div>)}
    </div>}
    {rejected.length > 0 && <details className="card"><summary className="small muted">{t('Rejected ({n})', { n: rejected.length })}</summary>
      {rejected.map((r) => <div key={r.fingerprint} className="small prose" style={{ marginTop: 6 }}><b>{r.title}</b> — {r.reason}</div>)}
    </details>}
  </>);
}
/** Paused because Afliz AI Router refused its next step: what it did is kept; the daily allowance's "Try again at reset"
 *  resumes it from there once the allowance is back (the clock re-checks by itself). */
function RouterPaused({ task, onResume }: { task: Task; onResume(): void }) {
  const t = useT(); const status = useRouterStatus();
  const r = task.routerLimit!; const daily = retriesAtReset(r.kind);
  const { now, reset, held } = useAllowanceClock(status, daily, r.until);
  const when = daily ? (held ? t('It comes back at {time} ({in}).', { time: new Date(reset).toLocaleString([], { dateStyle: 'medium', timeStyle: 'short' }), in: untilText(reset - now, t) }) : t('The allowance is back.')) : '';
  const what = r.kind === 'day' ? t('Stopped: today’s Afliz AI Router allowance is used up. What the agent did so far is kept.')
    : r.kind === 'month' ? t('Stopped: this month’s Afliz AI Router allowance is used up. What the agent did so far is kept.')
    : t('Stopped: your organization’s Afliz AI Router allowance is used up. What the agent did so far is kept — ask your organization’s admin.');
  return <div className="strip" data-testid="router-paused"><span style={{ flex: 1 }}>{what}{when && ` ${when}`}</span>
    {daily && <button className="btn sm primary" disabled={held} onClick={onResume}>{held ? t('Try again at reset') : t('Try again')}</button>}
    {!daily && <button className="btn sm" onClick={onResume}>{t('Resume')}</button>}</div>;
}
function Recovery({ task, onAct }: { task: Task; onAct(a: 'resume' | 'retry-from-checkpoint' | 'review-changes' | 'discard-worktree'): void }) {
  const t = useT();
  if (!task.recovery) return <div className="empty">{t('Nothing to recover — this task has no recovery record.')}</div>;
  return (<>
    {task.status === 'recovery-required' && <div className="strip danger">{t('KOY restarted while this task was running. Choose how to proceed — nothing resumes automatically.')}</div>}
    <div className="kv full"><div><div className="k">{t('Last checkpoint')}</div><div className="v prose">{task.recovery.lastCheckpoint}</div></div></div>
    <div className="card"><div className="small muted">{t('Completed actions')}</div>{task.recovery.completedActions.map((a, i) => <div key={i} className="prose">✓ {a}</div>)}</div>
    {task.recovery.uncommittedPatch && <Diff patch={task.recovery.uncommittedPatch} />}
    {task.status === 'recovery-required' && <div style={{ display: 'flex', gap: 8, marginTop: 12, flexWrap: 'wrap' }}>
      <button className="btn primary" onClick={() => onAct('resume')}>{t('Resume')}</button><button className="btn" onClick={() => onAct('retry-from-checkpoint')}>{t('Retry from checkpoint')}</button>
      <button className="btn" onClick={() => onAct('review-changes')}>{t('Review changes')}</button><button className="btn danger" onClick={() => onAct('discard-worktree')}>{t('Discard worktree')}</button></div>}
  </>);
}
