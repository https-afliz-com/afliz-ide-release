// The desk (crates/koy-gateway/src/desk.rs): Afliz's own development desk, at the top of Tasks — the KOY products
// board's items awaiting approval, the pull requests Opus reviewed, Auto-approve, and the apps connected to it (KOY
// Agents mails and asks on Telegram; every decision lands here). Only with the Afliz business signature on this
// computer: nothing shows anywhere else. Not translated: it is never shown to customers.
import { useState } from 'react';
import { IconChevronDown, IconChevronRight, IconExternalLink, IconGitMerge, IconPlugConnected } from '@tabler/icons-react';
import { api } from '../api/client';
import { useFetch } from '../api/hooks';
import { useUi } from '../state';
import { Badge, ago } from '../components/ui';

type DeskEvent = { id: string; kind: string; repo: string; number: number; title: string; url: string; by: string; at: number; item?: string };
type DeskItem = { id: string; kind: string | null; repo: string; number: number; title: string; url: string; report: string | null; autoOk: boolean; waitsBecause: string | null };
type DeskPr = { repo: string; number: number; title: string; sha: string; url: string; additions: number; deletions: number; changedFiles: number; mergeable: boolean | null; review: string | null };
type DeskView = { available: boolean; autoApprove?: boolean; github?: boolean; board?: string; items?: DeskItem[]; prs?: DeskPr[]; events?: DeskEvent[]; error?: string | null };
type Pair = { id: string; name: string; code: string };
type Client = { id: string; name: string; createdAt: string; lastUsed: string | null };

const OPEN_KEY = 'koy.desk.open';
const short = (repo: string) => repo.split('/')[1] ?? repo;
const WORD: Record<string, string> = { 'auto-approved': 'Auto-approved', approved: 'Approved', declined: 'Declined', undone: 'Back to Awaiting approval', merged: 'Merged', 'pr-declined': 'Closed' };
const BY: Record<string, string> = { auto: 'by Auto-approve', mail: 'by mail', telegram: 'on Telegram', app: 'here' };

/** An app (KOY Agents) asking to connect: shown anywhere in KOY IDE 2 until you answer. */
export function DeskPairPrompt() {
  const ui = useUi();
  const pairs = useFetch<Pair[]>('/desk/pairs');
  const p = pairs.data?.[0];
  if (!p) return null;
  const answer = async (allow: boolean) => { await ui.guard(() => api.post(`/desk/pairs/${p.id}/answer`, { allow })); pairs.reload(); };
  return (
    <div className="update-banner" role="alertdialog" aria-label={`${p.name} wants to connect`} style={{ bottom: 140 }}>
      <div style={{ display: 'flex', gap: 6, alignItems: 'center', marginBottom: 6 }}><IconPlugConnected size={14} /><b>Connect {p.name}?</b></div>
      <div style={{ marginBottom: 8 }}><b>{p.name}</b> wants to connect to KOY IDE 2's desk (code <b className="mono">{p.code}</b>). It could see the items waiting for approval, approve or decline them, and merge reviewed pull requests into develop when you tap Merge. Check the code matches the one it shows.</div>
      <div style={{ display: 'flex', gap: 6, justifyContent: 'flex-end' }}>
        <button className="btn sm" onClick={() => void answer(false)}>Deny</button>
        <button className="btn sm primary" onClick={() => void answer(true)}>Allow</button>
      </div>
    </div>
  );
}

/** The KOY products board, at the top of Tasks (Afliz only). */
export function DeskSection() {
  const ui = useUi();
  const [open, setOpen] = useState(() => { try { return localStorage.getItem(OPEN_KEY) !== '0'; } catch { return true; } });
  const desk = useFetch<DeskView>('/desk');
  const clients = useFetch<Client[]>(desk.data?.available ? '/desk/clients' : null);
  const [busy, setBusy] = useState<string | null>(null);
  const d = desk.data;
  if (!d?.available) return null;
  const toggle = () => setOpen((o) => { try { localStorage.setItem(OPEN_KEY, o ? '0' : '1'); } catch { /* storage off */ } return !o; });
  const run = async (key: string, f: () => Promise<unknown>) => { setBusy(key); try { const r = await ui.guard(f); if (r) desk.reload(); } finally { setBusy(null); } };
  const decide = (it: { id: string }, decision: 'approve' | 'decline' | 'undo') => run(`${it.id}:${decision}`, () => api.post(`/desk/items/${encodeURIComponent(it.id)}/decide`, { decision }));
  const merge = async (p: DeskPr) => {
    if (!(await ui.confirm({ title: `Merge ${short(p.repo)}#${p.number}?`, message: `${p.title}\n+${p.additions} −${p.deletions} in ${p.changedFiles} file(s), into develop, at ${p.sha.slice(0, 7)}.\nOpus: ${(p.review ?? 'no review yet').split('\n')[0]}`, confirmLabel: 'Merge into develop' })).ok) return;
    await run(`${p.repo}#${p.number}`, () => api.post('/desk/prs/decide', { repo: p.repo, number: p.number, sha: p.sha, choice: 'merge' }));
  };
  const declinePr = async (p: DeskPr) => {
    if (!(await ui.confirm({ title: `Close ${short(p.repo)}#${p.number}?`, message: 'It is closed with a comment, not merged.', danger: true, confirmLabel: 'Decline' })).ok) return;
    await run(`${p.repo}#${p.number}`, () => api.post('/desk/prs/decide', { repo: p.repo, number: p.number, choice: 'decline' }));
  };
  const items = d.items ?? []; const prs = d.prs ?? [];
  const recent = [...(d.events ?? [])].sort((a, b) => b.at - a.at).slice(0, 5);
  return (
    <div className="desk" style={{ marginBottom: 10, paddingBottom: 6, borderBottom: '1px solid var(--border-strong)' }}>
      <div className="row click" onClick={toggle} aria-expanded={open}>
        {open ? <IconChevronDown size={13} /> : <IconChevronRight size={13} />}
        <span className="label" title="KOY products board (org project 9)"><b>Board</b></span>
        {!!items.length && <Badge kind="warning">{items.length} to approve</Badge>}
        {!!prs.length && <Badge kind="accent">{prs.length} to merge</Badge>}
      </div>
      {open && <>
        {d.error && <div className="small" style={{ color: 'var(--danger)', margin: '4px 0' }}>{d.error}</div>}
        <label className="small" style={{ display: 'flex', gap: 6, alignItems: 'center', margin: '6px 0' }} data-tip="Items whose validation passed every check, and that aren't security items, move to Backlog by themselves. Everything else waits for you. Merges are always yours.">
          <input type="checkbox" checked={!!d.autoApprove} onChange={(e) => void run('auto', () => api.put('/desk/settings', { autoApprove: e.target.checked }))} />
          Auto-approve clean items <span className="muted">· merges stay manual</span>
        </label>

        <div className="small muted" style={{ marginTop: 6 }}>Awaiting approval</div>
        {items.map((it) => (
          <div key={it.id} style={{ borderBottom: '1px solid var(--border)', padding: '5px 2px' }}>
            <div style={{ display: 'flex', gap: 6, alignItems: 'center' }}>
              <span className="small muted mono" style={{ flex: 'none' }}>{short(it.repo)}#{it.number}</span>
              <span className="label" style={{ flex: 1, minWidth: 0, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }} title={it.title}>{it.title}</span>
              <a href={it.url} target="_blank" rel="noreferrer" aria-label="Open on GitHub"><IconExternalLink size={12} /></a>
            </div>
            <div style={{ display: 'flex', gap: 6, alignItems: 'center', marginTop: 4 }}>
              <span className="small muted" style={{ flex: 1 }}>{it.autoOk ? 'every check passed' : `waits: ${it.waitsBecause}`}</span>
              <button className="btn sm primary" disabled={!!busy} onClick={() => void decide(it, 'approve')}>Approve</button>
              <button className="btn sm" disabled={!!busy} onClick={() => void decide(it, 'decline')}>Decline</button>
            </div>
            {it.report && <details className="small"><summary className="muted">Validation report</summary><pre style={{ whiteSpace: 'pre-wrap', margin: '4px 0' }}>{it.report}</pre></details>}
          </div>
        ))}
        {!items.length && <div className="small muted" style={{ padding: '2px 2px 6px' }}>Nothing waits for your approval.</div>}

        <div className="small muted" style={{ marginTop: 8 }}>Reviewed by Opus, ready to merge</div>
        {prs.map((p) => (
          <div key={`${p.repo}#${p.number}`} style={{ borderBottom: '1px solid var(--border)', padding: '5px 2px' }}>
            <div style={{ display: 'flex', gap: 6, alignItems: 'center' }}>
              <span className="small muted mono" style={{ flex: 'none' }}>{short(p.repo)}#{p.number}</span>
              <span className="label" style={{ flex: 1, minWidth: 0, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }} title={p.title}>{p.title}</span>
              <a href={p.url} target="_blank" rel="noreferrer" aria-label="Open on GitHub"><IconExternalLink size={12} /></a>
            </div>
            <div className="small muted" title={p.review ?? ''}>+{p.additions} −{p.deletions} · Opus: {(p.review ?? 'no review yet').split('\n')[0]}</div>
            <div style={{ display: 'flex', gap: 6, justifyContent: 'flex-end', marginTop: 4 }}>
              <button className="btn sm primary" disabled={!!busy || p.mergeable === false} onClick={() => void merge(p)}><IconGitMerge size={12} /> Merge</button>
              <button className="btn sm" disabled={!!busy} onClick={() => void declinePr(p)}>Decline</button>
            </div>
          </div>
        ))}
        {!prs.length && <div className="small muted" style={{ padding: '2px 2px 6px' }}>No reviewed pull request waits.</div>}

        {!!recent.length && <>
          <div className="small muted" style={{ marginTop: 8 }}>Recently</div>
          {recent.map((e) => (
            <div key={e.id} className="small" style={{ display: 'flex', gap: 6, alignItems: 'center', padding: '2px' }}>
              <span style={{ flex: 1 }}>{WORD[e.kind] ?? e.kind} {short(e.repo)}#{e.number} <span className="muted">{BY[e.by] ?? ''} · {ago(new Date(e.at).toISOString())}</span></span>
              {(e.kind === 'auto-approved' || e.kind === 'approved' || e.kind === 'declined') && e.item && <button className="link-btn" disabled={!!busy} onClick={() => void decide({ id: e.item! }, 'undo')}>Undo</button>}
            </div>
          ))}
        </>}

        <div className="small muted" style={{ marginTop: 8 }}>
          {clients.data?.length ? clients.data.map((c) => (
            <span key={c.id}>Connected: {c.name}{c.lastUsed ? ` · last seen ${ago(c.lastUsed)}` : ''} <button className="link-btn" onClick={() => void (async () => { if (!(await ui.confirm({ title: `Disconnect ${c.name}?`, message: `${c.name} stops getting the desk: no more approval mails or merge questions until it connects again.`, danger: true, confirmLabel: 'Disconnect' })).ok) return; await run(c.id, async () => { const r = await api.del(`/desk/clients/${c.id}`); clients.reload(); return r; }); })()}>Disconnect</button> </span>
          )) : 'No app connected. Connect KOY IDE 2 in KOY Agents › Settings › Apps to get approvals by mail and merges on Telegram.'}
        </div>
      </>}
    </div>
  );
}
