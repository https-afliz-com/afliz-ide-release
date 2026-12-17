import { IconLock, IconLockOpen } from '@tabler/icons-react';
import { useUi } from '../state';
import { tk, useT } from '../i18n';
import { Switch } from './ui';

/**
 * What still reaches Afliz while privacy mode is on — checked against the code, not model traffic: KOY ID sign-in
 * (crates/koy-gateway/src/account.rs), the licence service (account.rs `fetch_license`, `plans`), the portal's model list
 * (account.rs `sync_shared_models`, every 45 minutes), Afliz AI Router's usage (account.rs `router_usage`), the update feed (apps/desktop/src-tauri/src/updates.rs), usage events with consent
 * (analytics.rs) and feedback you send (feedback.rs).
 */
const AFLIZ_CALLS = [
  tk('Sign-in with KOY ID (id.afliz.com): when you sign in, and to renew it while you are signed in'),
  tk("Licence check with Afliz's licence service: after sign-in, then once a day (and plan prices when you open the plans)"),
  tk('Your list of models from Afliz (portal.afliz.com, and Afliz AI Router’s own list): every 45 minutes while you are signed in, and with the licence check'),
  tk('How much of your Afliz AI Router allowance is used: when Connections shows it'),
  tk('Update check: the release feed on GitHub (koy-ide-releases), at launch and every 4 hours'),
  tk('Usage events: only while “Share usage events” is on'),
  tk('Feedback: only when you send it'),
];

/** Settings → Privacy: the switch, and the Afliz calls that still happen while it is on. */
export function PrivacyModeSetting() {
  const ui = useUi(); const t = useT(); const on = ui.settings?.privacyMode === true;
  return (
    <div style={{ marginBottom: 12 }}>
      <div className="row"><span className="label"><IconLock size={13} style={{ verticalAlign: -2 }} /> <b>{t('Privacy mode')}</b></span>
        <Switch on={on} label={t('Privacy mode')} onChange={(v) => void ui.patchSettings({ privacyMode: v })} /></div>
      <div className="small muted" style={{ marginTop: 4 }}>{t('Local models only. KOY refuses every call to a cloud model (your keys, Claude Code, Afliz AI Router) before anything is sent.')}</div>
      <div className="small sec" style={{ marginTop: 8 }}>{t('Still sent to Afliz while it is on (never your code, files or prompts):')}</div>
      <ul className="small muted" style={{ margin: '4px 0 0', paddingInlineStart: 18, lineHeight: 1.6 }} data-testid="afliz-calls">{AFLIZ_CALLS.map((c) => <li key={c}>{t(c)}</li>)}</ul>
    </div>
  );
}

/** The status bar's lock: privacy mode at a glance, one click to switch it. */
export function PrivacyPill() {
  const ui = useUi(); const t = useT(); const on = ui.settings?.privacyMode === true;
  return (
    <button className={`privacy-pill${on ? ' on' : ''}`} aria-pressed={on} aria-label={t('Privacy mode')} data-testid="privacy-pill"
      data-tip={on ? t('Privacy mode is on: local models only. Click to turn it off.') : t('Privacy mode is off. Click to use local models only.')}
      onClick={() => void ui.patchSettings({ privacyMode: !on })}>
      {on ? <IconLock size={12} /> : <IconLockOpen size={12} />}{on && <span>{t('Privacy mode')}</span>}
    </button>
  );
}
