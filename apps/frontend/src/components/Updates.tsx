import { Fragment, useEffect, useState, type ReactNode } from 'react';
import type { AppInfo, UpdateState } from '@koy/shared';
import { bridge } from '../api/client';
import { useUi } from '../state';
import { Dialog } from './ui';
import { rich, tk, useT } from '../i18n';

/** Live software-update state from the desktop shell (null in the browser UI). */
function useUpdates() {
  const [s, setS] = useState<UpdateState | null>(null);
  useEffect(() => {
    if (!bridge?.updates) return;
    void bridge.updates.state().then(setS);
    return bridge.updates.onChange(setS);
  }, []);
  return s;
}

export function useAppInfo() {
  const [info, setInfo] = useState<AppInfo | null>(null);
  useEffect(() => { void bridge?.appInfo?.().then(setInfo); }, []);
  return info;
}

/** A translated sentence with {name} slots filled by elements. */
const mb = (n: number | null | undefined) => n == null ? '?' : n >= 1e9 ? `${(n / 1e9).toFixed(1)} GB` : `${Math.ceil(n / 1e6)} MB`;

/** Bottom-right card while an update downloads, once it is ready (Restart now / Later), or when it can't be stored. */
export function UpdateBanner() {
  const s = useUpdates(); const ui = useUi(); const t = useT(); const [hidden, setHidden] = useState<string | null>(null);
  if (!s || !s.next || hidden === s.status + s.next.version) return null;
  const v = s.next.version; const later = () => setHidden(s.status + v);
  let body: ReactNode; let actions: ReactNode;
  if (s.status === 'downloading') body = <>{t('Downloading KOY IDE 2 (v{version})… {n}%', { version: v, n: s.progress ?? 0 })}<div className="progress"><i style={{ width: `${s.progress ?? 0}%` }} /></div></>;
  else if (s.status === 'ready') {
    body = <>{t('KOY IDE 2 (v{version}) is ready. Restart to finish updating — or it installs the next time you quit.', { version: v })}</>;
    actions = <><button className="btn sm" onClick={later}>{t('Later')}</button><button className="btn sm" onClick={() => ui.setDialog({ kind: 'updates' })}>{t("What's new")}</button><button className="btn sm primary" onClick={() => void bridge?.updates?.install()}>{t('Restart now')}</button></>;
  } else if (s.status === 'no-space') {
    body = <>{rich(t('KOY IDE 2 (v{version}) needs about {needed} free in {path} ({free} free). Free up space, then check again.', { version: v, needed: mb(s.storage.needed), free: mb(s.storage.free) }), { path: <span className="mono">{s.storage.cacheDir}</span> })}</>;
    actions = <><button className="btn sm" onClick={later}>{t('Later')}</button><button className="btn sm primary" onClick={() => void bridge?.updates?.check()}>{t('Check again')}</button></>;
  } else return null;
  return (
    <div className="update-banner" role="status">
      <div>{body}</div>
      {actions && <div style={{ display: 'flex', gap: 6, justifyContent: 'flex-end', marginTop: 8 }}>{actions}</div>}
    </div>
  );
}

const STATUS: Record<UpdateState['status'], string> = {
  disabled: tk('Automatic updates are off'), idle: tk('Not checked yet'), checking: tk('Checking for updates…'), 'up-to-date': tk('KOY IDE 2 is up to date'),
  available: tk('Update available'), downloading: tk('Downloading update…'), ready: tk('Update ready — restart to install'), 'no-space': tk('Not enough free space for the update'), error: tk('Update failed'),
};

/** Settings → About: version, update status, and where updates are stored on this OS. */
export function UpdatesSection() {
  const s = useUpdates(); const ui = useUi(); const t = useT(); const info = useAppInfo();
  if (!bridge?.updates) return <div className="small muted">{t('KOY IDE 2 (browser UI) · updates are managed by the desktop app')}</div>;
  if (!s) return null;
  const st = s.storage;
  return (
    <>
      <div className="small">KOY IDE 2 (v{s.current}){info?.updatedFrom ? ` ${t('(updated from {version})', { version: info.updatedFrom })}` : ''} · {t(STATUS[s.status])}{s.status === 'downloading' ? ` ${s.progress ?? 0}%` : ''}{s.next && s.status !== 'up-to-date' ? ` · ${s.next.version}` : ''}{s.sameBuild ? ` — ${t('{version} is the same build, nothing to install', { version: s.sameBuild })}` : ''}</div>
      {s.reason && <div className="small muted">{s.reason}</div>}
      {s.error && <div className="small" style={{ color: 'var(--danger)' }}>{s.error}</div>}
      {s.lastCheck && <div className="small muted">{t('Last checked {date}', { date: new Date(s.lastCheck).toLocaleString() })}</div>}
      <div className="small muted">{t('Checks for new releases at launch and every 4 hours.')}</div>
      <div style={{ display: 'flex', gap: 6, marginTop: 8, flexWrap: 'wrap' }}>
        {s.status === 'ready'
          ? <button className="btn sm primary" onClick={() => void bridge?.updates?.install()}>{t('Restart and update')}</button>
          : <button className="btn sm" disabled={s.status === 'disabled' || s.status === 'checking' || s.status === 'downloading'} onClick={() => void bridge?.updates?.check()}>{t('Check for updates')}</button>}
        <button className="btn sm" onClick={() => ui.setDialog({ kind: 'updates' })}>{t("What's new")}</button>
        {(s.status === 'error' || s.status === 'disabled') && s.downloadUrl && <button className="btn sm" onClick={() => void bridge?.updates?.openDownloadPage()}>{t('Download page')}</button>}
      </div>
      <div className="panel-sub">{t('Update storage')}</div>
      <div className="small">{t('Downloads:')} <span className="mono">{st.cacheDir}</span> · {t('{size} free', { size: mb(st.free) })}{st.needed ? ` · ${t('needs {size}', { size: mb(st.needed) })}` : ''}</div>
      <div className="small">{t('Installed in:')} <span className="mono">{st.installDir}</span></div>
      <div className="small">{t('Recommended:')} <span className="mono">{st.recommendedDir}</span></div>
      <div className="small" style={{ color: st.inRecommendedDir ? 'var(--text-muted)' : 'var(--warning)' }}>{st.advice}</div>
      {!st.inRecommendedDir && bridge.platform === 'darwin' && s.status !== 'disabled' &&
        <button className="btn sm" style={{ marginTop: 6 }} onClick={() => void bridge?.updates?.moveToApplications()}>{t('Move to Applications')}</button>}
    </>
  );
}

/** Minimal Markdown for the changelog and the guides: headings, bullets, **bold**, `code`, [links](url) — links open in
 *  the browser with `links` (https only), else they show as text. */
function inline(t: string, links = false): ReactNode[] {
  return t.split(/(\*\*[^*]+\*\*|`[^`]+`|\[[^\]]+\]\([^)]+\))/g).map((p, i) => {
    const link = /^\[([^\]]+)\]\((https:\/\/[^)\s]+)\)$/.exec(p);
    return p.startsWith('**') ? <strong key={i}>{p.slice(2, -2)}</strong>
      : p.startsWith('`') ? <code key={i} className="mono">{p.slice(1, -1)}</code>
      : links && link ? <a key={i} href={link[2]} target="_blank" rel="noreferrer">{link[1]}</a>
      : p.startsWith('[') ? <Fragment key={i}>{p.replace(/^\[([^\]]+)\].*$/, '$1')}</Fragment>
      : <Fragment key={i}>{p}</Fragment>;
  });
}
export function Markdown({ text, links = false }: { text: string; links?: boolean }) {
  const out: ReactNode[] = []; let list: string[] = []; let code: string[] | null = null;
  const flush = () => { if (list.length) out.push(<ul key={out.length} style={{ margin: '4px 0 8px', paddingInlineStart: 18 }}>{list.map((l, i) => <li key={i} className="small" style={{ lineHeight: 1.6 }}>{inline(l, links)}</li>)}</ul>); list = []; };
  for (const raw of text.split('\n')) {
    const line = raw.trimEnd();
    // ``` fenced code: as it is
    if (line.startsWith('```')) { flush(); if (code) { out.push(<pre key={out.length} className="mono small" style={{ margin: '4px 0 8px', whiteSpace: 'pre-wrap' }}>{code.join('\n')}</pre>); code = null; } else code = []; continue; }
    if (code) { code.push(raw); continue; }
    if (/^\s*- /.test(line)) { list.push(line.replace(/^\s*- /, '')); continue; }
    if (/^\s{2,}\S/.test(line) && list.length) { list[list.length - 1] += ' ' + line.trim(); continue; }
    flush();
    if (/^\[[^\]]+\]:/.test(line) || /^# /.test(line) || !line) continue;
    if (line.startsWith('## ')) out.push(<h3 key={out.length} style={{ margin: '16px 0 4px', fontSize: 14 }}>{inline(line.slice(3).replace(/\[([^\]]+)\]/, '$1'), links)}</h3>);
    else if (line.startsWith('### ')) out.push(<div key={out.length} className="panel-sub">{line.slice(4)}</div>);
    else out.push(<p key={out.length} className="small muted" style={{ margin: '4px 0' }}>{inline(line, links)}</p>);
  }
  flush();
  return <>{out}</>;
}

const cmp = (a: string, b: string) => { const p = (v: string) => v.replace(/-.*$/, '').split('.').map(Number); const [x, y] = [p(a), p(b)]; for (let i = 0; i < 3; i++) if ((x[i] ?? 0) !== (y[i] ?? 0)) return (x[i] ?? 0) - (y[i] ?? 0); return 0; };
/**
 * The notes to show: only what changed in THIS version — or, right after an update, in every version since the one you
 * had (usually just one). Everything older stays behind "Show earlier versions".
 */
function versionNotes(changelog: string, version: string, updatedFrom: string | null): { current: string; older: string } {
  // What changed in the app: "### Internal" entries (release pipeline, CI, tooling) are left out.
  const sections = changelog.split(/^(?=## \[)/m).filter((x) => /^## \[(?!Unreleased\])/.test(x))
    .map((x) => x.replace(/^### Internal\b[\s\S]*?(?=^#{2,3} |(?![\s\S]))/gm, '').replace(/\n{3,}/g, '\n\n'));
  const v = (x: string) => /^## \[([^\]]+)\]/.exec(x)![1]!;
  const cur = sections.filter((x) => cmp(v(x), version) <= 0 && (updatedFrom ? cmp(v(x), updatedFrom) > 0 : cmp(v(x), version) === 0));
  const shown = cur.length ? cur : sections.slice(0, 1);
  return { current: shown.join('\n').trim(), older: sections.filter((x) => !shown.includes(x) && cmp(v(x), version) <= 0).join('\n').trim() };
}

/** Help → What's New: the pending update's notes (if any) and what changed in this version. */
export function WhatsNewDialog() {
  const ui = useUi(); const t = useT(); const info = useAppInfo(); const s = useUpdates(); const [earlier, setEarlier] = useState(false);
  const { current, older } = versionNotes(info?.changelog ?? '', info?.version ?? '', info?.updatedFrom ?? null);
  return (
    <Dialog wide title={info?.updatedFrom ? t('Updated to KOY IDE 2 (v{version})', { version: info.version }) : t("What's New in KOY IDE 2")} onClose={() => ui.setDialog(null)}
      footer={<>{s?.status === 'ready' && <button className="btn primary" onClick={() => void bridge?.updates?.install()}>{t('Restart to update to {version}', { version: s.next?.version ?? '' })}</button>}<button className="btn" onClick={() => ui.setDialog(null)}>{t('Close')}</button></>}>
      {s?.next && s.status !== 'up-to-date' && <><h3 style={{ margin: '0 0 4px', fontSize: 14 }}>{t('{version} — available', { version: s.next.version })}</h3><Markdown text={s.next.notes || t('No release notes.')} /></>}
      {current ? <Markdown text={current} /> : <div className="small muted">{t('The changelog is included in the desktop app.')}</div>}
      {older && (earlier ? <Markdown text={older} /> : <button className="btn sm" style={{ marginTop: 8 }} onClick={() => setEarlier(true)}>{t('Show earlier versions')}</button>)}
    </Dialog>
  );
}
