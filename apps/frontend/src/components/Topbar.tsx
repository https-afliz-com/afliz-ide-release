import { useEffect, useRef, useState } from 'react';
import { IconBell, IconSearch, IconSettings, IconTerminal2 } from '@tabler/icons-react';
import type { AccountStatus, Notification, SearchResult } from '@koy/shared';
import { api, bridge, platform } from '../api/client';
import { useFetch } from '../api/hooks';
import { useUi } from '../state';
import { Logo, ago } from './ui';
import { TRIAL_OFFER, useAccountWatch, type Plans } from '../dialogs/Account';
import { tk, useT } from '../i18n';

const GROUPS: Record<string, string> = { file: tk('Files'), branch: tk('Branches'), task: tk('Tasks'), destination: tk('Go to'), command: tk('Commands') };

function CommandBar() {
  const ui = useUi(); const t = useT(); const [q, setQ] = useState(''); const [open, setOpen] = useState(false); const [hl, setHl] = useState(0);
  const input = useRef<HTMLInputElement>(null);
  const res = useFetch<SearchResult[]>(ui.project && open ? `/search?q=${encodeURIComponent(q)}` : null);
  useEffect(() => { const k = (e: KeyboardEvent) => { if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'k') { e.preventDefault(); input.current?.focus(); setOpen(true); } }; window.addEventListener('keydown', k); return () => window.removeEventListener('keydown', k); }, []);
  const items = res.data ?? [];
  const run = (r: SearchResult) => {
    setOpen(false); setQ(''); input.current?.blur();
    switch (r.type) {
      case 'file': ui.openFile(r.ref); break;
      case 'task': ui.go('tasks', r.ref); break;
      case 'branch': ui.go('scm'); ui.setDialog({ kind: 'branch-switch', target: r.ref }); break;
      case 'destination': ui.go(r.ref as never); break;
      case 'command': if (r.ref === 'new-task') ui.setDialog({ kind: 'composer' }); else if (r.ref === 'settings') ui.setDialog({ kind: 'settings' }); else if (r.ref === 'open-folder') void ui.pickAndOpen(); break;
    }
  };
  let last = '';
  return (
    <div className="cmdbar" style={{ position: 'relative', flex: '1 1 520px', maxWidth: 520, minWidth: 140, margin: '0 auto' }}>
      <IconSearch size={14} style={{ position: 'absolute', insetInlineStart: 10, top: 9, color: 'var(--text-muted)' }} />
      <input ref={input} type="search" role="combobox" aria-expanded={open} aria-label={t('Command bar')} placeholder={t('Search files, branches, tasks…  ({key})', { key: `${platform === 'darwin' ? '⌘' : 'Ctrl+'}K` })} style={{ paddingInlineStart: 30 }}
        value={q} onChange={(e) => { setQ(e.target.value); setHl(0); }} onFocus={() => setOpen(true)} onBlur={() => setTimeout(() => setOpen(false), 150)}
        onKeyDown={(e) => { if (e.key === 'ArrowDown') { e.preventDefault(); setHl((h) => Math.min(items.length - 1, h + 1)); } else if (e.key === 'ArrowUp') { e.preventDefault(); setHl((h) => Math.max(0, h - 1)); } else if (e.key === 'Enter' && items[hl]) run(items[hl]!); else if (e.key === 'Escape') { setOpen(false); input.current?.blur(); } }} />
      {open && (
        <div className="dropdown" data-tauri-drag-region="false" role="listbox">
          {!ui.project && <div className="dd-item">{t('Open a folder to search.')}</div>}
          {items.map((r, i) => { const g = r.type !== last ? (last = r.type, <div className="dd-group">{GROUPS[r.type] ? t(GROUPS[r.type]!) : r.type}</div>) : null; return <div key={r.type + r.ref + i}>{g}<div className={`dd-item ${i === hl ? 'hl' : ''}`} role="option" aria-selected={i === hl} onMouseDown={() => run(r)}><span style={{ flex: 1 }}>{r.label}</span><span className="small muted">{r.detail}</span></div></div>; })}
          {ui.project && !items.length && <div className="dd-item">{t('No results.')}</div>}
        </div>
      )}
    </div>
  );
}

function Notifications() {
  const ui = useUi(); const t = useT(); const [open, setOpen] = useState(false);
  const n = useFetch<Notification[]>('/notifications'); const unread = n.data?.filter((x) => !x.read).length ?? 0;
  return (
    <div style={{ position: 'relative' }}>
      <button className="icon-btn" aria-label={unread ? t('Notifications ({n} unread)', { n: unread }) : t('Notifications')} onClick={() => setOpen((o) => !o)} style={{ position: 'relative' }}><IconBell size={17} />{!!unread && <span className="badge-dot">{unread}</span>}</button>
      {open && <div className="dropdown" data-tauri-drag-region="false" style={{ insetInlineStart: 'auto', insetInlineEnd: 0, width: 340 }}>
        <div style={{ display: 'flex', padding: '4px 8px' }}><strong style={{ flex: 1, fontSize: 12 }}>{t('Notifications')}</strong><button className="btn sm" onClick={async () => { await ui.guard(() => api.post('/notifications/read-all')); n.reload(); }}>{t('Mark all read')}</button></div>
        {n.data?.map((x) => <div key={x.id} className="dd-item" style={{ opacity: x.read ? 0.6 : 1, alignItems: 'flex-start' }}><span style={{ flex: 1, whiteSpace: 'normal' }}>{x.text}<div className="small muted">{x.project} · {ago(x.at)}</div></span></div>)}
        {n.data && !n.data.length && <div className="dd-item">{t('Nothing yet.')}</div>}</div>}
    </div>
  );
}

const MENUS: Record<string, [string, string][]> = {
  [tk('File')]: [[tk('Open folder…'), 'open-folder'], [tk('Close folder'), 'close-folder'], [tk('Settings'), 'settings']],
  [tk('View')]: [[tk('Explorer'), 'rail:explorer'], [tk('Source Control'), 'rail:scm'], [tk('Manage Agents'), 'rail:agents'], [tk('Tasks'), 'rail:tasks'], [tk('Connections'), 'rail:connections'], [tk('Focus mode'), 'focus']],
  [tk('Task')]: [[tk('New task…'), 'new-task']],
  [tk('Help')]: [[tk('Welcome tour'), 'welcome'], [tk("What's new"), 'whats-new'], [tk('Check for updates…'), 'check-updates'], [tk('Send feedback…'), 'feedback']],
};

/** Shared by the in-window menu row (Windows/Linux) and the native menu forwarded by the desktop shell (macOS). */
export function useMenuCommands() {
  const ui = useUi(); const t = useT();
  return (cmd: string) => {
    if (cmd === 'open-folder') void ui.pickAndOpen(); else if (cmd === 'close-folder') void ui.closeProject();
    else if (cmd === 'settings') ui.setDialog({ kind: 'settings' }); else if (cmd === 'new-task') ui.setDialog({ kind: 'composer' });
    else if (cmd === 'whats-new') ui.setDialog({ kind: 'updates' });
    else if (cmd === 'welcome') ui.setDialog({ kind: 'welcome' });
    else if (cmd === 'feedback') ui.setDialog({ kind: 'feedback' });
    else if (cmd === 'check-updates') {
      if (!bridge?.updates) ui.toast(t('Updates are managed by the desktop app.'));
      else void bridge.updates.check().then((s) => {
        ui.toast(s.status === 'up-to-date' ? t('KOY IDE 2 (v{version}) is up to date.', { version: s.current }) : s.status === 'disabled' ? s.reason ?? t('Automatic updates are off.')
          : s.status === 'error' ? t('Update check failed: {error}', { error: String(s.error) }) : s.status === 'ready' ? t('KOY IDE 2 (v{version}) is ready — restart to install.', { version: String(s.next?.version) }) : t('Checking for updates…'),
          s.status === 'error' ? 'error' : 'info');
      });
    }
    else if (cmd === 'focus') ui.setFocus(!ui.focus);
    else if (cmd.startsWith('rail:')) ui.go(cmd.slice(5) as never);
  };
}

export function Topbar() {
  const ui = useUi(); const t = useT(); const run = useMenuCommands(); const [menu, setMenu] = useState<string | null>(null);
  // macOS (TitleBarStyle::Overlay) and Windows (no decorations) have no system title bar, so the top bar is what moves
  // the window: Tauri's drag region, where buttons, inputs and options stay clickable and a double click maximizes.
  const winButtons = platform === 'win32' && !!bridge?.win;
  const frameless = platform === 'darwin' || winButtons;
  return (
    <>
      <div className={`topbar ${platform === 'darwin' ? 'mac' : ''} ${winButtons ? 'win' : ''}`} data-tauri-drag-region={frameless ? 'deep' : undefined}>
        <span className="brand"><Logo />KOY IDE 2</span>
        {/* File · View · Task · Help: macOS has them in its own menu bar; elsewhere they sit in this row */}
        {platform !== 'darwin' && !ui.focus && (
          <div className="menubar" onMouseLeave={() => setMenu(null)}>
            {Object.entries(MENUS).map(([k, items]) => (
              <div key={k} style={{ position: 'relative' }}>
                <button className={menu === k ? 'open' : ''} onClick={() => setMenu(menu === k ? null : k)}>{t(k)}</button>
                {menu === k && <div className="dropdown" data-tauri-drag-region="false" style={{ insetInlineEnd: 'auto', width: 190 }}>{items.map(([l, c]) => <div key={c} className="dd-item" onClick={() => { setMenu(null); run(c); }}>{t(l)}</div>)}</div>}
              </div>
            ))}
          </div>
        )}
        <span className="small muted topbar-folder">{ui.project?.name ?? t('No folder open')}</span>
        {ui.focus ? <>
          <CommandBar />
          <button className="btn sm focus-exit" aria-label={t('Exit focus mode')} data-tip={t('Back to everything ({key})', { key: platform === 'darwin' ? '⌘⇧F' : 'Ctrl+Shift+F' })} onClick={() => ui.setFocus(false)}>{t('Exit focus')}</button>
        </> : <>
        <CommandBar />
        <AccountButton />
        <button className={`icon-btn ${ui.termOpen ? 'active' : ''}`} aria-label={t('Terminals')} data-tip={platform === 'win32' ? 'PowerShell' : t('Terminal')} onClick={() => ui.setTermOpen(!ui.termOpen)}><IconTerminal2 size={17} /></button>
        <Notifications />
        <button className="icon-btn" aria-label={t('Settings')} onClick={() => ui.setDialog({ kind: 'settings' })}><IconSettings size={17} /></button>
        </>}
        {winButtons && <WindowButtons />}
      </div>
    </>
  );
}

/** Minimize, maximize / restore and close for the Windows app, drawn the Windows way: full bar height, close turns red. */
function WindowButtons() {
  const t = useT(); const w = bridge!.win!; const [max, setMax] = useState(false);
  useEffect(() => { const sync = () => void w.isMaximized().then(setMax); sync(); return w.onResized(sync); }, [w]);
  const svg = (d: React.ReactNode) => <svg width="10" height="10" viewBox="0 0 10 10" fill="none" stroke="currentColor" strokeWidth="1" aria-hidden="true">{d}</svg>;
  return (
    <div className="winbtns">
      <button aria-label={t('Minimize')} onClick={() => void w.minimize()}>{svg(<path d="M0 5.5h10" />)}</button>
      <button aria-label={max ? t('Restore down') : t('Maximize')} onClick={() => void w.toggleMaximize()}>
        {max ? svg(<><path d="M2.5 2.5V.5h7v7h-2" /><rect x=".5" y="2.5" width="7" height="7" /></>) : svg(<rect x=".5" y=".5" width="9" height="9" />)}
      </button>
      <button className="close" aria-label={t('Close')} onClick={() => void w.close()}>{svg(<path d="M.5.5l9 9M9.5.5l-9 9" />)}</button>
    </div>
  );
}

export const COMMUNITY_EDITION = tk('Every feature is unlocked. This community edition runs on your own model keys and local models, with no account.');
/** Sign in, or who you are and your plan; free plans get a gentle "Pro" nudge. */
function AccountButton() {
  const ui = useUi(); const t = useT(); const a = useFetch<AccountStatus>('/account').data; const soon = useFetch<Plans>('/account/plans').data?.billing === 'coming-soon';
  useAccountWatch(a);
  if (!a) return null;
  // The community edition (afliz-ide-release): no account, every feature unlocked
  if (a.edition === 'community') return <span className="plan-tag" data-tip={t(COMMUNITY_EDITION)}>{t('Community edition')}</span>;
  // No account yet (even with the Afliz developer signature, which unlocks features but isn't an account): Sign in.
  if (!a.signedIn) return <button className="signin-btn" data-tip={a.signingIn ? t('Finish signing in in your browser') : soon ? t(TRIAL_OFFER) : t('Free with an account: the Business Analyst, the GitHub Agent and one extra folder')} onClick={() => ui.setDialog({ kind: 'account' })}>{a.signingIn ? t('Signing in…') : t('Sign in')}</button>;
  const label = a.plan === 'free' ? t('Free') : a.plan === 'trial' ? t('Trial') : 'Pro'; // any paid plan, an organization's seat ("enterprise" in the licence) included
  // The avatar opens Account; on the free plan "Go Pro" is its own button next to it.
  return (<>
    <button className="account-btn" aria-label={t('Account')} data-tip={`${a.user?.email ?? t('Signed in')} · ${label}${a.developer ? ` · ${t('Afliz developer')}` : ''}`} onClick={() => ui.setDialog({ kind: 'account' })}>
      <span className="avatar sm">{(a.user?.name ?? a.user?.email ?? 'A').slice(0, 1).toUpperCase()}</span>
      {a.plan !== 'free' && <span className="plan-tag">{label}</span>}
    </button>
    {a.plan === 'free' && !soon && <button className="pro-nudge" data-tip={t('Every sub-agent, any number of folders, access tokens')} onClick={() => ui.setDialog({ kind: 'upgrade' })}>{t('Go Pro')}</button>}
  </>);
}
