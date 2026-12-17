import { useState } from 'react';
import { api } from '../api/client';
import { useUi } from '../state';
import { Hint } from './Tooltip';
import { Dialog, Switch } from './ui';
import { currentLocale, useT } from '../i18n';

/** Settings → GitHub issues. */
export function IntegrationsSection() {
  const ui = useUi(); const t = useT(); const s = ui.settings;
  if (!s) return null;
  return (
    <>
      <div className="panel-sub">{t('Troubleshooting issues')}</div>
      <label className="field" htmlFor="isr">{t('Repository for troubleshooting issues (when the project has no GitHub remote)')}</label>
      <input id="isr" type="text" placeholder="https-afliz-com/afliz-ide" defaultValue={s.issuesRepo ?? ''} onBlur={(e) => { const v = e.target.value.trim() || null; if (v !== (s.issuesRepo ?? null)) void ui.patchSettings({ issuesRepo: v }); }} />
      <div style={{ display: 'flex', gap: 8, alignItems: 'center', marginTop: 6 }}>
        <Switch on={s.issueWatch !== false} label={t('Offer troubleshooting')} onChange={(v) => void ui.patchSettings({ issueWatch: v })} />
        <span className="small sec">{t('Offer to fix new issues')}<Hint text={t('Tell me about new koy-troubleshoot issues (from CI and feedback) and offer to troubleshoot them.')} /></span>
      </div>
    </>
  );
}

/** Help → Send feedback… */
export function FeedbackDialog() {
  const ui = useUi(); const t = useT(); const [text, setText] = useState(''); const [busy, setBusy] = useState(false);
  const send = async () => {
    setBusy(true); const r = await ui.guard(() => api.post<{ delivered: 'koy' | 'project'; ref?: string; thanked: boolean }>('/feedback', { text, locale: currentLocale() })); setBusy(false);
    if (!r) return; // not signed in with KOY ID, or the service couldn't be reached: the message says so
    // the community edition keeps it with the project (nothing is sent anywhere)
    ui.toast(r.delivered === 'project' ? t('Kept in .koy/feedback.md in this project. To tell the maintainers, open an issue on GitHub.') : t('Thank you! Your feedback reached the KOY team (reference {ref}).', { ref: r.ref ?? '' }), 'ok');
    ui.setDialog(null);
  };
  return (
    <Dialog title={t('Send feedback')} onClose={() => ui.setDialog(null)}
      footer={<><button className="btn" onClick={() => ui.setDialog(null)}>{t('Cancel')}</button><button className="btn primary" disabled={busy || text.trim().length < 3} onClick={() => void send()}>{t('Send')}</button></>}>
      <label className="field" htmlFor="fbt">{t("What works, what doesn't, what you'd like")}</label>
      <textarea id="fbt" autoFocus rows={6} style={{ width: '100%' }} value={text} onChange={(e) => setText(e.target.value)} maxLength={4000} />
      <div className="small muted">{t('Goes to the KOY team with the KOY IDE version and your OS — never code, prompts or keys, and never shown publicly.')} {t('Sign in with KOY ID to send it; the team reads every message and sends you a thank-you email.')}</div>
    </Dialog>
  );
}
