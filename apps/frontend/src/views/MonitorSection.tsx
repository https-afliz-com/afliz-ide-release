import { useState } from 'react';
import { IconRefresh } from '@tabler/icons-react';
import type { MonitorConfig, MonitorStatus } from '@koy/shared';
import { api } from '../api/client';
import { useFetch } from '../api/hooks';
import { useUi } from '../state';
import { Badge, Switch, ago } from '../components/ui';
import { Hint } from '../components/Tooltip';
import { useT } from '../i18n';

const KIND = { open: 'danger', fixing: 'accent', watching: 'warning', resolved: 'success', dismissed: undefined } as const;

/**
 * AIOps › Monitor: what it watches in this project (saved in its koy.yaml) and what it found. A new incident goes to the
 * Troubleshooter when auto-fix is on; a fix that holds for a day resolves it, one that doesn't reopens it.
 */
export function MonitorSection() {
  const ui = useUi(); const t = useT();
  const st = useFetch<MonitorStatus>(ui.project ? '/monitor' : null);
  const [url, setUrl] = useState<string | null>(null); const [log, setLog] = useState<string | null>(null);
  if (!st.data) return null;
  const c = st.data.config;
  const save = async (patch: Partial<MonitorConfig>) => { if (await ui.guard(() => api.put('/monitor', patch))) st.reload(); };
  const check = async () => {
    const r = await ui.guard(() => api.post<{ health: string; logErrors: number }>('/monitor/check'));
    if (r) { ui.toast(`${t('App health: {health}', { health: r.health })}${r.logErrors ? ` · ${t('{n} new error line(s)', { n: r.logErrors })}` : ''}`, r.health === 'down' ? 'error' : 'ok'); st.reload(); }
  };
  const act = async (id: string, what: 'fix' | 'dismiss') => { if (await ui.guard(() => api.post(`/monitor/incidents/${id}/${what}`))) st.reload(); };
  return (<>
    <div className="panel-sub" style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
      <span style={{ flex: 1 }}>{t('Monitor — this project')}<Hint text={t("Watches KOY itself (failed tasks, loops, pipeline steps), the project's running app (health URL, log file) and CI after pushes. Problems go to the Troubleshooter when auto-fix is on; it then checks the fix holds for a day.")} /></span>
      <Switch on={c.enabled} label={t('Monitor on')} onChange={(v) => void save({ enabled: v })} />
    </div>
    {c.enabled && <div className="card" style={{ padding: 10, margin: '6px 0' }}>
      <div className="set-grid">
        <div className="row"><span className="label">{t('KOY itself')}</span><Switch on={c.koy} label={t('Watch KOY')} onChange={(v) => void save({ koy: v })} /></div>
        <div className="row"><span className="label">{t('CI after pushes')}</span><Switch on={c.ci} label={t('Watch CI')} onChange={(v) => void save({ ci: v })} /></div>
        <div className="row"><span className="label">{t('Fix by itself')}<Hint text={t('New incidents go to the Troubleshooter. A low-risk fix is committed by itself (Quality checks it); anything else waits for your approval.')} /></span><Switch on={c.autoFix} label={t('Auto-fix')} onChange={(v) => void save({ autoFix: v })} /></div>
        <div className="row"><span className="label">{t('Commit low-risk fixes')}<Hint text={t('A small, low-risk fix is committed by itself and Quality checks it next. Off: every fix waits for your approval in Source Control.')} /></span><Switch on={c.autoMerge !== false} label={t('Commit low-risk fixes')} onChange={(v) => void save({ autoMerge: v })} /></div>
        <div><label className="field" htmlFor="mon-max">{t('Fixes per day, at most')}</label>
          <select id="mon-max" value={c.maxFixesPerDay} onChange={(e) => void save({ maxFixesPerDay: +e.target.value })}>{[0, 1, 3, 5, 10].map((n) => <option key={n} value={n}>{n}</option>)}</select></div>
      </div>
      <div className="set-grid" style={{ marginTop: 6 }}>
        <div><label className="field" htmlFor="mon-url">{t('App health URL')}</label>
          <input id="mon-url" type="text" placeholder="http://localhost:3000/health" value={url ?? c.app.healthUrl ?? ''} onChange={(e) => setUrl(e.target.value)} onBlur={() => { if (url !== null && url !== (c.app.healthUrl ?? '')) void save({ app: { ...c.app, healthUrl: url.trim() || null } }); setUrl(null); }} /></div>
        <div><label className="field" htmlFor="mon-log">{t('App log file (in the project)')}</label>
          <input id="mon-log" type="text" placeholder="logs/app.log" value={log ?? c.app.logFile ?? ''} onChange={(e) => setLog(e.target.value)} onBlur={() => { if (log !== null && log !== (c.app.logFile ?? '')) void save({ app: { ...c.app, logFile: log.trim() || null } }); setLog(null); }} /></div>
      </div>
      <div style={{ display: 'flex', gap: 6, alignItems: 'center', marginTop: 8 }}>
        <span className="small muted" style={{ flex: 1 }}>{c.app.healthUrl || c.app.logFile ? t('Checks the app every {n}s while this project is open.', { n: c.app.everySeconds }) : t('Add a health URL or a log file to watch the running app.')}</span>
        {(c.app.healthUrl || c.app.logFile) && <button className="btn sm" onClick={() => void check()}><IconRefresh size={12} /> {t('Check now')}</button>}
      </div>
    </div>}
    {!!st.data.incidents.length && <>
      <div className="panel-sub">{t('Incidents')}</div>
      {st.data.incidents.slice(0, 8).map((i) => (
        <div key={i.id} className="row" style={{ height: 'auto', padding: '5px 0', gap: 8, alignItems: 'flex-start' }}>
          <Badge kind={KIND[i.status]}>{i.status}</Badge>
          <div style={{ flex: 1, minWidth: 0 }}>
            <div className="small" style={{ whiteSpace: 'normal' }} data-tip={i.detail}>{i.title}</div>
            <div className="small muted">{i.source} · {i.count}× · {t('last {when}', { when: ago(i.lastSeen) })}{i.loopRunId ? ` · ${i.loopRunId}` : ''}{i.fixCommit ? ` · ${t('fixed in {commit}', { commit: i.fixCommit.slice(0, 7) })}` : ''}</div>
          </div>
          {(i.status === 'open' || (i.status === 'watching' && !i.fixCommit)) && <button className="btn sm" onClick={() => void act(i.id, 'fix')}>{t('Fix')}</button>}
          {i.status !== 'dismissed' && i.status !== 'resolved' && <button className="btn sm" onClick={() => void act(i.id, 'dismiss')}>{t('Dismiss')}</button>}
        </div>))}
    </>}
  </>);
}
