import { useState } from 'react';
import { IconGitPullRequest, IconGitBranch, IconLock, IconCheck, IconX, IconCloudUpload, IconCloudDownload, IconRefresh, IconBrandGithub } from '@tabler/icons-react';
import type { Branch, ChangeSet, GitHubAuth, GitStatus } from '@koy/shared';
import { useSyncExternalStore } from 'react';
import { gitDecor } from '../components/gitDecor';

/** The working-tree file shown in the main area (picked in the panel). */
let pickedFile: string | null = null; const fileListeners = new Set<() => void>();
const pickFile = (p: string | null) => { pickedFile = p; fileListeners.forEach((f) => f()); };
const usePickedFile = () => useSyncExternalStore((f) => { fileListeners.add(f); return () => fileListeners.delete(f); }, () => pickedFile);
import { api } from '../api/client';
import { useFetch } from '../api/hooks';
import { useUi } from '../state';
import { Badge, Diff } from '../components/ui';
import { useT } from '../i18n';

export function ScmPanel() {
  const ui = useUi(); const t = useT();
  const st = useFetch<GitStatus>(ui.project ? '/git/status' : null);
  const br = useFetch<Branch[]>(ui.project ? '/git/branches' : null);
  const [menu, setMenu] = useState(false); const [msg, setMsg] = useState('');
  if (!ui.project) return <><div className="panel-title">{t('Source Control')}</div><div className="empty">{t('Open a folder to use Source Control.')}</div></>;
  const s = st.data;
  if (s && !s.isRepo) return <><div className="panel-title">{t('Source Control')}</div><div className="empty">{t("This folder isn't a Git repository.")}</div>
    <button className="btn block" onClick={() => ui.setDialog({ kind: 'github-repos' })}><IconBrandGithub size={14} /> {t('Clone a GitHub repository…')}</button></>;
  const mk = async () => { const name = await ui.ask({ title: t('New branch'), message: t('Create a branch from {branch} and switch to it', { branch: s?.branch ?? t('the current branch') }), placeholder: 'feature/my-change', confirmLabel: t('Create') }); if (name) await ui.guard(() => api.post('/git/branches', { name })); };
  const del = async (b: Branch) => { if ((await ui.confirm({ message: t('Delete branch {name}?', { name: b.name }), danger: true, confirmLabel: t('Delete') })).ok) await ui.guard(() => api.del(`/git/branches/${encodeURIComponent(b.name)}`)); };
  const ren = async (b: Branch) => { const n = await ui.ask({ title: t('Rename branch'), message: t('New name for {name}', { name: b.name }), value: b.name, confirmLabel: t('Rename') }); if (n && n !== b.name) await ui.guard(() => api.patch(`/git/branches/${encodeURIComponent(b.name)}`, { newName: n })); };
  return (
    <>
      <div className="panel-title">{t('Source Control')}</div>
      <div style={{ position: 'relative' }}>
        <button className="btn block" style={{ display: 'flex', gap: 6, alignItems: 'center' }} onClick={() => setMenu((m) => !m)} aria-haspopup="listbox" aria-expanded={menu}>
          <IconGitBranch size={14} /><span style={{ flex: 1, textAlign: 'start' }}>{s?.branch ?? '…'}</span>{s?.dirty && <Badge kind="warning">{t('dirty')}</Badge>}
        </button>
        {menu && (
          <div className="dropdown" role="listbox">
            {br.data?.map((b) => (
              <div key={b.name} className={`dd-item ${b.current ? 'hl' : ''}`} onClick={() => { setMenu(false); if (!b.current) ui.setDialog({ kind: 'branch-switch', target: b.name }); }}>
                <IconGitBranch size={13} /><span style={{ flex: 1 }}>{b.name}</span>
                {b.protected && <IconLock size={12} aria-label={t('protected')} />}{b.remote && <Badge>{t('remote')}</Badge>}{b.taskId && <Badge kind="accent">{t('task')}</Badge>}
                {!b.current && !b.protected && !b.remote && <span className="acts" style={{ display: 'flex' }} onClick={(e) => e.stopPropagation()}>
                  <button className="btn sm" onClick={() => void ren(b)}>{t('Rename')}</button><button className="btn sm danger" onClick={() => void del(b)}>{t('Delete')}</button></span>}
              </div>
            ))}
            <div className="dd-item" onClick={() => { setMenu(false); void mk(); }}>+ {t('New branch…')}</div>
          </div>
        )}
      </div>
      <GitHubAccount repo={s?.githubRepo ?? null} />
      {!s?.githubRepo && <button className="btn block" style={{ marginTop: 6 }} onClick={() => ui.setDialog({ kind: 'github-repos' })}><IconBrandGithub size={14} /> {t('Connect a GitHub repository…')}</button>}
      {s?.upstream && <div className="small muted" style={{ marginTop: 4 }}>{t('Tracking')} <span className="mono">{s.upstream}</span>{s.ahead || s.behind ? ` · ↑${s.ahead} ↓${s.behind}` : ` · ${t('up to date')}`}</div>}
      <div className="panel-sub">{t('Changes ({n})', { n: s?.files.length ?? 0 })}</div>
      {s?.files.map((f) => { const g = gitDecor(f.status); return (
        <div key={f.path} className={`row click ${g.cls} ${pickedFile === f.path ? 'sel' : ''}`} title={`${f.path} — ${t(g.title)}`} onClick={() => { pickFile(f.path); ui.go('scm'); }}>
          <span className="label mono small">{f.path.split('/').pop()}<span className="muted" style={{ marginInlineStart: 6 }}>{f.path.includes('/') ? f.path.slice(0, f.path.lastIndexOf('/')) : ''}</span></span>
          <span className="small" style={{ color: 'var(--git-added)' }}>+{f.additions}</span><span className="small" style={{ color: 'var(--git-deleted)' }}>-{f.deletions}</span>
          <span className="git-letter" aria-label={t(g.title)}>{g.letter}</span>
        </div>); })}
      {s && !s.files.length && <div className="muted small">{t('Working tree clean.')}</div>}
      {!!s?.files.length && <>
        <label className="field" htmlFor="cm">{t('Commit message')}</label><input id="cm" type="text" value={msg} onChange={(e) => setMsg(e.target.value)} />
        <button className="btn primary block" style={{ marginTop: 8 }} disabled={!msg.trim()} onClick={async () => { if (await ui.guard(() => api.post('/git/commit', { message: msg }))) { setMsg(''); ui.toast(t('Committed'), 'ok'); } }}>{t('Commit')}</button></>}
      <RemoteActions needsGitHub={!!s?.githubRepo && !s.githubConnected && !s.remoteAuth} ahead={s?.ahead ?? 0} behind={s?.behind ?? 0} />
    </>
  );
}

function GitHubAccount({ repo }: { repo: string | null }) {
  const ui = useUi(); const t = useT(); const auth = useFetch<GitHubAuth>('/github/auth'); const a = auth.data;
  if (!a) return null;
  if (a.state !== 'signed-in') return (
    <div className="card" style={{ padding: 10, marginTop: 8 }}>
      <div className="small sec">{repo ? <>{t('This repo is on GitHub')} (<span className="mono">{repo}</span>). {t('Sign in to fetch, pull and push.')}</> : t('Sign in to GitHub to fetch, pull and push.')}</div>
      <button className="btn primary block" style={{ marginTop: 8 }} onClick={() => ui.setDialog({ kind: 'github-signin' })}><IconBrandGithub size={14} /> {t('Sign in with GitHub')}</button>
    </div>);
  return (
    <div className="row" style={{ marginTop: 6 }} title={a.scopes.length ? t('Scopes: {scopes}', { scopes: a.scopes.join(', ') }) : t('Fine-grained token')}>
      <img className="avatar" src={a.user!.avatarUrl} alt="" /><span className="label small">@{a.user!.login}{repo && <span className="muted"> · {repo}</span>}</span>
      <button className="btn sm" onClick={async () => { if ((await ui.confirm({ message: t('Sign out of GitHub? KOY forgets the token.'), confirmLabel: t('Sign out') })).ok) await ui.guard(() => api.del('/github/auth')); }}>{t('Sign out')}</button>
    </div>);
}

function RemoteActions({ needsGitHub, ahead, behind }: { needsGitHub: boolean; ahead: number; behind: number }) {
  const ui = useUi(); const t = useT(); const [busy, setBusy] = useState<string | null>(null);
  const run = async (what: 'fetch' | 'pull' | 'sync', done: string) => {
    setBusy(what); const r = await ui.guard(() => api.post(`/git/${what}`)); setBusy(null);
    if (r) ui.toast(done, 'ok');
  };
  const pr = async () => {
    const base = await ui.ask({ title: t('Open a pull request'), message: t('Merge this branch into (leave empty for the default branch):'), placeholder: 'main', confirmLabel: t('Push & open PR') });
    if (base === null) return;
    setBusy('pr'); const r = await ui.guard(() => api.post<{ opened: string; url: string; number?: number }>('/git/pull-request', base.trim() ? { base: base.trim() } : {})); setBusy(null);
    if (!r) return;
    window.open(r.url, '_blank', 'noopener');
    ui.toast(r.opened === 'browser' ? t('Pushed — finish the pull request on GitHub') : r.opened === 'existing' ? t('Pull request #{number} is already open', { number: r.number ?? '' }) : t('Pull request #{number} opened', { number: r.number ?? '' }), 'ok');
  };
  const title = needsGitHub ? t('Sign in with GitHub, or set up Git credentials on this computer (SSH key or credential helper)') : '';
  return (
    <div className="btn-row">
      <span className="tip-wrap" data-tip={title || t('Fetch — see what changed on GitHub')}><button className="btn sm icon-only" disabled={needsGitHub || !!busy} aria-label={t('Fetch')} onClick={() => void run('fetch', t('Fetched'))}><IconRefresh size={13} />{busy === 'fetch' && ' …'}</button></span>
      <span className="tip-wrap" data-tip={title || (!behind ? t('Pull (fast-forward)') : behind === 1 ? t('Pull {n} commit (fast-forward)', { n: behind }) : t('Pull {n} commits (fast-forward)', { n: behind }))}><button className="btn sm icon-only" disabled={needsGitHub || !!busy} aria-label={t('Pull')} onClick={() => void run('pull', t('Pulled'))}><IconCloudDownload size={13} />{busy === 'pull' ? ' …' : behind ? ` ${behind}` : ''}</button></span>
      <span className="tip-wrap" data-tip={title || (!ahead ? t('Push to GitHub') : ahead === 1 ? t('Push {n} commit to GitHub', { n: ahead }) : t('Push {n} commits to GitHub', { n: ahead }))}><button className="btn sm icon-only" disabled={needsGitHub || !!busy} aria-label={t('Push')} onClick={() => void run('sync', t('Pushed'))}><IconCloudUpload size={13} />{busy === 'sync' ? ' …' : ahead ? ` ${ahead}` : ''}</button></span>
      <span className="tip-wrap" data-tip={title || t('Push this branch and open a pull request')}><button className="btn sm icon-only" disabled={needsGitHub || !!busy} aria-label={t('Open a pull request')} onClick={() => void pr()}><IconGitPullRequest size={13} />{busy === 'pr' && ' …'}</button></span>
    </div>);
}

/** Pending review loop: change sets from tasks with editable patch, approve & commit, reject with reason. */
/** A working-tree file's changes against HEAD (picked in the Source Control panel). */
function WorkingDiff({ path }: { path: string }) {
  const ui = useUi(); const t = useT(); const d = useFetch<{ path: string; patch: string; binary: boolean; untracked: boolean }>(`/git/diff?path=${encodeURIComponent(path)}`);
  const st = useFetch<GitStatus>('/git/status'); const f = st.data?.files.find((x) => x.path === path); const g = f ? gitDecor(f.status) : null;
  return (
    <div className="card">
      <div style={{ display: 'flex', alignItems: 'center', gap: 8, marginBottom: 8 }}>
        {g && <span className={`git-letter ${g.cls}`} style={{ margin: 0 }}>{g.letter}</span>}
        <strong className="mono" style={{ flex: 1 }}>{path}</strong>
        {g && <span className={`small ${g.cls}`}>{t(g.title)}</span>}
        {f && <span className="small"><span style={{ color: 'var(--git-added)' }}>+{f.additions}</span> <span style={{ color: 'var(--git-deleted)' }}>-{f.deletions}</span></span>}
        {g?.letter !== 'D' && <button className="btn sm" onClick={() => { ui.openFile(path); ui.go('explorer'); }}>{t('Open file')}</button>}
        <button className="icon-btn" aria-label={t('Close diff')} onClick={() => pickFile(null)}><IconX size={14} /></button>
      </div>
      {d.error ? <div className="small" style={{ color: 'var(--danger)' }}>{d.error.message}</div>
        : !d.data ? <div className="small muted">{t('Loading…')}</div>
        : d.data.binary ? <div className="small muted">{t('Binary file — no text diff.')}</div>
        : d.data.patch ? <Diff patch={d.data.patch} /> : <div className="small muted">{t('No changes against the last commit.')}</div>}
    </div>
  );
}

export function ScmMain() {
  const ui = useUi(); const t = useT(); const working = usePickedFile();
  const sets = useFetch<ChangeSet[]>(ui.project ? '/changesets' : null);
  const [sel, setSel] = useState<string | null>(null); const [file, setFile] = useState<string | null>(null); const [edit, setEdit] = useState<string | null>(null);
  if (!ui.project) return <div className="empty">{t('Open a folder first.')}</div>;
  const list = sets.data ?? []; const cs = list.find((c) => c.id === sel) ?? list.find((c) => ['pending', 'partially-reviewed', 'policy-blocked'].includes(c.status)) ?? list[0];
  const f = cs?.files.find((x) => x.path === file) ?? cs?.files[0];
  const open = cs && ['pending', 'partially-reviewed', 'policy-blocked'].includes(cs.status);
  const approve = async () => {
    if (!cs) return; let stepUp = false;
    if (cs.status === 'policy-blocked') { const c = await ui.confirm({ title: t('Step-up approval'), message: `${cs.blockedReason ?? t('This change touches protected paths.')}\n\n${t('Approve anyway?')}`, danger: true, confirmLabel: t('Approve with step-up') }); if (!c.ok) return; stepUp = true; }
    if (cs.testWarning && !stepUp) { const c = await ui.confirm({ title: t('Tests are not passing'), message: `${cs.testWarning}\n\n${t('Approve anyway?')}`, danger: true, confirmLabel: t('Approve anyway') }); if (!c.ok) return; stepUp = true; }
    if (await ui.guard(() => api.post(`/changesets/${cs.id}/approve`, { stepUp }))) ui.toast(t('Approved & committed'), 'ok');
  };
  const reject = async () => { if (!cs) return; const r = await ui.confirm({ title: t('Reject changes'), message: t('Why are you rejecting this change set? (one line)'), reason: true, danger: true, confirmLabel: t('Reject') }); if (r.ok) await ui.guard(() => api.post(`/changesets/${cs.id}/reject`, { reason: r.reason })); };
  return (
    <div className="main-scroll">
      {working && <WorkingDiff path={working} />}
      <h2 className="h1">{t('Review changes')}</h2>
      <div className="pill-tabs">{list.map((c) => <button key={c.id} className={`pill ${c.id === cs?.id ? 'active' : ''}`} onClick={() => { setSel(c.id); setFile(null); setEdit(null); }}>{c.taskId} · {c.status}</button>)}</div>
      {!cs && <div className="empty">{t('No change sets yet. Agent task changes arrive here for review.')}</div>}
      {cs && <>
        {cs.blockedReason && <div className="strip danger"><IconLock size={14} /> {cs.blockedReason}</div>}
        {cs.testWarning && <div className="strip danger">⚠ {cs.testWarning}</div>}
        {cs.rejectionReason && <div className="strip">{t('Rejected: {reason}', { reason: cs.rejectionReason })}</div>}
        <div className="pill-tabs">{cs.files.map((x) => <button key={x.path} className={`pill ${x.path === f?.path ? 'active' : ''}`} onClick={() => { setFile(x.path); setEdit(null); }}>{x.reviewed && <IconCheck size={11} />} {x.path} +{x.additions}/-{x.deletions}</button>)}</div>
        {f && (edit === null ? <Diff patch={f.patch} /> : <textarea className="code" rows={18} value={edit} onChange={(e) => setEdit(e.target.value)} aria-label={t('Edit patch')} />)}
        {f && open && <div style={{ display: 'flex', gap: 8, margin: '12px 0' }}>
          {edit === null ? <>
            <button className="btn" onClick={() => setEdit(f.patch)}>{t('Edit patch')}</button>
            <button className="btn" disabled={f.reviewed} onClick={() => void ui.guard(() => api.post(`/changesets/${cs.id}/review-file`, { path: f.path }))}>{t('Mark reviewed')}</button></>
            : <><button className="btn primary" onClick={async () => { if (await ui.guard(() => api.patch(`/changesets/${cs.id}/files`, { path: f.path, patch: edit }))) setEdit(null); }}>{t('Save patch')}</button><button className="btn" onClick={() => setEdit(null)}>{t('Cancel')}</button></>}
        </div>}
        {open && <div style={{ display: 'flex', gap: 8 }}><button className="btn primary" onClick={() => void approve()}><IconCheck size={13} /> {t('Approve & commit')}</button><button className="btn danger" onClick={() => void reject()}><IconX size={13} /> {t('Reject…')}</button></div>}
        {!open && <Badge kind={cs.status === 'committed' ? 'success' : undefined}>{cs.reviewer ? t('{status} by {reviewer}', { status: cs.status, reviewer: cs.reviewer }) : cs.status}</Badge>}
      </>}
    </div>
  );
}
