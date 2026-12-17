// Connections › Afliz AI Router (crates/koy-gateway/src/account.rs): the plan's allowance, drawn apart from the providers someone
// connects themselves, with the switch to use it or not. Shows nothing while the router is off. The name stays as it is in
// every language, like a product's, and no AI service behind it is ever named.
// Afliz AI Router is for signed-in accounts only (owner, 2026-11-07): signed out, both ask to sign in and the user's own
// models carry on as they are.
// RouterNotice (in the chat): "Sign in to use Afliz AI Router" while signed out with no model of one's own, the one-time
// "now available on your plan" notice, and the router's own words when the allowance is used up, with the ways forward.
// LimitNotice (in the chat, for a prompt the router refused): the allowance used up, when it comes back and "Try again at
// reset"; RouterWarning: the early note at 80 % and 90 % of today's allowance. The clock: useAllowanceClock.
import { useEffect, useState } from 'react';
import type { RouterRefusal } from '@koy/shared';
import { IconX } from '@tabler/icons-react';
import { api } from '../api/client';
import { useFetch } from '../api/hooks';
import { useT } from '../i18n';
import { useUi } from '../state';
import { Badge } from './ui';
import { dismissWarn, isWarnDismissed, parseWarnDismissed, resetAt, retriesAtReset, untilText, warnStep, type WarnDismissed } from './routerLimit';

const CONTACT_SALES = 'https://afliz.com/contact';

interface RouterStatus {
  available: boolean; plan?: string; noPlan?: boolean;
  /** not signed in: Afliz AI Router needs an account */
  signedOut?: boolean;
  /** the user has a model of their own (a key, Claude Code, a model on this computer) */
  ownModels?: boolean;
  runs?: boolean; daily?: boolean; percent: number | null; resets?: string;
  /** Afliz AI Router is this install's AI (the choice, or the default while it has no model of its own) */
  use?: boolean;
  /** the choice made in Connections; null: an install from before the router was the default that hasn't chosen */
  choice?: 'on' | 'off' | null;
  /** no plan allowance, but this organization's own lease serves the account (its allowance, its working hours) */
  org?: string;
  /** the portal offers it on this account's plan */
  offered?: boolean;
  /** show the one-time "now available on your plan" notice */
  notice?: boolean;
  /** the router refused for the limit: its own words, when KOY asks it again (ms), its code and which allowance */
  limit?: { message: string; until: number; code?: string | null; kind?: RouterRefusal['kind'] };
}

export const useRouterStatus = () => useFetch<RouterStatus>('/router/status');
type Fetched = ReturnType<typeof useRouterStatus>;
/** Not signed in and no model of one's own: the chat asks to sign in for Afliz AI Router, or to add a key. */
export const signInOffer = (s: RouterStatus | null | undefined) => !!s?.available && !!s.signedOut && !s.ownModels;

function useRouterActions(onDone: () => void) {
  const ui = useUi();
  const choose = (use: boolean) => void ui.guard(() => api.post<RouterStatus>('/router/choice', { use })).then(onDone);
  const signIn = () => void ui.guard(() => api.post<{ url: string }>('/account/sign-in')).then((r) => { if (r) window.open(r.url, '_blank', 'noopener'); });
  const upgrade = () => ui.setDialog({ kind: 'upgrade' });
  const ownProvider = () => { ui.setConnTab('models'); ui.go('connections'); ui.setDialog({ kind: 'add-provider' }); };
  return { choose, signIn, upgrade, ownProvider };
}

export function RouterCard() {
  const t = useT();
  const fetched = useRouterStatus();
  const a = useRouterActions(fetched.reload);
  const s = fetched.data;
  if (!s?.available) return null;
  const date = s.resets ? new Date(s.resets).toLocaleDateString() : '';
  const n = s.percent ?? 0;
  const full = !!s.limit || (s.percent !== null && n >= 100);
  const out = !!s.signedOut;
  // an organization's lease: it is what serves the person, whatever the plan switch says, and it has no switch here
  const org = !out && !s.noPlan && !!s.org;
  const off = !out && !s.noPlan && !org && s.use === false;
  return (
    <div className="card" style={{ padding: 10, marginBottom: 8 }}>
      <div style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
        <strong style={{ flex: 1 }}>Afliz AI Router</strong>
        {out ? <button className="btn sm primary" onClick={a.signIn}>{t('Sign in')}</button>
          : s.noPlan ? <Badge kind="warning">{t('Inactive')}</Badge>
          : org ? <Badge kind="success">{t('Active')}</Badge>
          : off ? <><Badge>{t('Off')}</Badge><button className="btn sm primary" onClick={() => a.choose(true)}>{t('Use Afliz AI Router')}</button></>
          : <><Badge kind={full ? 'warning' : 'success'}>{full ? t('Limit reached') : t('Active')}</Badge><button className="btn sm" onClick={() => a.choose(false)}>{t('Turn off')}</button></>}
      </div>
      <div className="small sec" style={{ marginTop: 4 }}>
        {out ? t('Sign in to use Afliz AI Router. Your own AI providers keep working without an account.')
          : s.noPlan ? <>{t('Not turned on for your account.')} <a href={CONTACT_SALES} target="_blank" rel="noreferrer" style={{ color: 'var(--accent)', whiteSpace: 'nowrap' }}>{t('Contact sales')}</a></>
          : org ? t('From {org}, within its allowance and working hours. Nothing to set up.', { org: s.org! })
          : off ? t('Off: only your own AI providers and your organization’s models are used.')
          : t('Included with your plan. Nothing to set up.')}
      </div>
      {s.limit && !off && !out && <LimitText s={s} />}
      {s.percent !== null && !s.noPlan && !out && !off && <>
        <div style={{ height: 6, borderRadius: 3, background: 'var(--border)', overflow: 'hidden', margin: '8px 0 4px' }}>
          <div style={{ height: '100%', width: `${Math.min(n, 100)}%`, background: 'var(--accent)' }} />
        </div>
        <div className="small sec">
          {full ? t('You’ve reached your limit. It’s back on {date}. Connect your own AI provider to carry on.', { date })
            : s.daily ? t('{n}% of today’s allowance used · resets {date}', { n, date })
            : t('{n}% of this month’s allowance used · resets {date}', { n, date })}
        </div>
      </>}
      {full && !off && !out && <LimitActions s={s} a={a} />}
    </div>
  );
}

/** The router's own words about the limit, and when it's back. */
function LimitText({ s }: { s: RouterStatus }) {
  const t = useT();
  if (!s.limit) return null;
  return <div className="small" style={{ marginTop: 6 }}>{s.limit.message} {t('Afliz AI Router is back on {date}.', { date: new Date(s.limit.until).toLocaleString([], { dateStyle: 'medium', timeStyle: 'short' }) })}</div>;
}

/** The ways forward at the limit: a bigger plan, or the user's own provider. Never a silent switch. */
export function LimitActions({ s, a }: { s: RouterStatus; a: ReturnType<typeof useRouterActions> }) {
  const t = useT();
  return <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap', marginTop: 6 }}>
    {(s.plan === 'free' || s.plan === 'trial') && <button className="btn sm primary" onClick={a.upgrade}>{t('Upgrade to Pro')}</button>}
    <button className="btn sm" onClick={a.ownProvider}>{t('Use your own AI provider')}</button>
  </div>;
}

/** Above the chat's input: what Afliz AI Router needs from you right now, if anything. `limitShown`: the chat already
 *  shows the limit with the prompt it refused (LimitNotice). */
export function RouterNotice({ limitShown = false }: { limitShown?: boolean }) {
  const t = useT();
  const fetched = useRouterStatus();
  const [closed, setClosed] = useState<number | null>(null);
  const [signInClosed, setSignInClosed] = useState(false);
  const a = useRouterActions(fetched.reload);
  const s = fetched.data;
  if (!s?.available) return null;
  const box = (body: React.ReactNode, actions: React.ReactNode, onClose?: () => void) => (
    <div className="card router-notice" role="status" style={{ padding: 10, margin: '6px 8px', display: 'flex', gap: 8, alignItems: 'flex-start' }}>
      <div style={{ flex: 1, minWidth: 0 }}>{body}<div style={{ display: 'flex', gap: 6, flexWrap: 'wrap', marginTop: 6 }}>{actions}</div></div>
      {onClose && <button className="icon-btn" aria-label={t('Dismiss')} onClick={onClose}><IconX size={13} /></button>}
    </div>
  );
  // the allowance is used up: the router's words, and the choice is the user's
  if (s.limit && s.use && !s.signedOut && closed !== s.limit.until && !limitShown) {
    return box(<><strong>Afliz AI Router</strong><LimitText s={s} /></>, <LimitActions s={s} a={a} />, () => setClosed(s.limit!.until));
  }
  // an install from before, on its own providers: once, never switched for them
  if (s.notice) {
    const dismiss = () => void api.post('/router/notice-dismissed').then(() => fetched.reload());
    return box(<><strong>{t('Afliz AI Router is now available on your plan')}</strong>
      <div className="small sec" style={{ marginTop: 2 }}>{t('Your own AI providers stay as they are. You can switch any time in Connections.')}</div></>,
      <><button className="btn sm primary" onClick={() => a.choose(true)}>{t('Use Afliz AI Router')}</button><button className="btn sm" onClick={dismiss}>{t('Not now')}</button></>, dismiss);
  }
  // signed out with no model of one's own: sign in for the router, or bring a provider (closing it here chooses nothing)
  if (signInOffer(s) && !signInClosed) {
    const close = () => setSignInClosed(true);
    return box(<><strong>{t('Sign in to use Afliz AI Router')}</strong><div className="small sec" style={{ marginTop: 2 }}>{t('Or connect your own AI provider in Connections.')}</div></>,
      <><button className="btn sm primary" onClick={a.signIn}>{t('Sign in')}</button><button className="btn sm" onClick={a.ownProvider}>{t('Use your own AI provider')}</button></>, close);
  }
  return null;
}

const stamp = (ms: number) => new Date(ms).toLocaleString([], { dateStyle: 'medium', timeStyle: 'short' });

/**
 * The clock for a refusal: when the allowance comes back, and whether the gateway still holds the router's limit. At
 * the reset it asks the gateway again by itself (a timer), and again when the window comes back (focus, or visible
 * after sleep), so "Try again" turns on without a click. `active`: there is a refusal to watch.
 */
export function useAllowanceClock(status: Fetched, active: boolean, until?: number | null) {
  const [now, setNow] = useState(() => Date.now());
  const s = status.data;
  const reset = resetAt({ until, resets: s?.resets, daily: s?.daily }, now);
  // the gateway's word (its limit, while the router is the AI here); not loaded yet: still held (Try again stays off
  // rather than flashing on); the router not offered here: the gateway still rests it until `until`
  const held = !s ? true : s.available ? !!s.limit : !!until && now < until;
  const { reload } = status;
  // the countdown, and a re-check every minute once the reset has passed while the limit still shows
  useEffect(() => {
    if (!active) return;
    const h = setInterval(() => { const n = Date.now(); setNow(n); if (held && until && n >= until) reload(); }, 30_000);
    return () => clearInterval(h);
  }, [active, held, until, reload]);
  // at the reset
  useEffect(() => {
    if (!active) return;
    const h = setTimeout(() => { setNow(Date.now()); reload(); }, Math.min(Math.max(reset - Date.now() + 1500, 0), 2 ** 31 - 1));
    return () => clearTimeout(h);
  }, [active, reset, reload]);
  // back from sleep or another window: timers may have slept too
  useEffect(() => {
    if (!active) return;
    const back = () => { if (document.visibilityState === 'visible') { setNow(Date.now()); reload(); } };
    window.addEventListener('focus', back); document.addEventListener('visibilitychange', back);
    return () => { window.removeEventListener('focus', back); document.removeEventListener('visibilitychange', back); };
  }, [active, reload]);
  return { now, reset, held };
}

/**
 * Above the chat's input, for the prompt Afliz AI Router refused: which allowance is used up and when it comes back.
 * The daily one: a countdown and "Try again at reset" (off until the gateway lets the router be asked again); the
 * monthly one: its reset date when the router gave one; the organization's: ask its admin.
 */
export function LimitNotice({ refusal, status, busy, onRetry }: { refusal: RouterRefusal; status: Fetched; busy: boolean; onRetry(): void }) {
  const t = useT();
  const a = useRouterActions(status.reload);
  const s = status.data;
  const daily = retriesAtReset(refusal.kind);
  const { now, reset, held } = useAllowanceClock(status, daily, refusal.until);
  const monthly = refusal.kind === 'month' && s?.daily === false && s.resets && Date.parse(s.resets) > now ? Date.parse(s.resets) : null;
  const title = refusal.kind === 'day' ? (held ? t('Today’s Afliz AI Router allowance is used up') : t('Afliz AI Router’s allowance is back'))
    : refusal.kind === 'month' ? t('This month’s Afliz AI Router allowance is used up')
    : t('Your organization’s Afliz AI Router allowance is used up');
  const when = refusal.kind === 'day'
    ? (held ? t('It comes back at {time} ({in}). Your message is kept: try it again then.', { time: stamp(reset), in: untilText(reset - now, t) }) : t('Your message is kept: send it again now.'))
    : refusal.kind === 'month' ? (monthly ? t('It comes back on {date}. Your message is kept.', { date: new Date(monthly).toLocaleDateString() }) : t('Your message is kept.'))
    : t('Ask your organization’s admin for more. Your message is kept.');
  return (
    <div className="card router-notice limit-notice" role="status" data-testid="limit-notice" style={{ padding: 10, margin: '6px 8px' }}>
      <strong>{title}</strong>
      <div className="small sec" style={{ marginTop: 2 }}>{when}</div>
      {refusal.message && held && <div className="small muted" style={{ marginTop: 4 }}>{refusal.message}</div>}
      <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap', marginTop: 6 }}>
        {daily && <button className="btn sm primary" disabled={held || busy} onClick={onRetry} data-tip={held ? t('Turns on by itself when the allowance is back') : undefined}>
          {held ? t('Try again at reset') : t('Try again')}</button>}
        {held && s && <LimitActions s={s} a={a} />}
      </div>
    </div>
  );
}

const WARN_KEY = 'koy.routerWarn';
const readDismissed = (): WarnDismissed => { try { return parseWarnDismissed(localStorage.getItem(WARN_KEY)); } catch { return {}; } };

/** Near the chat's input: a small note at 80 % and again at 90 % of today's allowance used — what's left and when it
 *  resets. Hidden until the next reset, each step on its own (hiding 80 % still shows 90 %). */
export function RouterWarning({ status }: { status: Fetched }) {
  const t = useT();
  const [dismissed, setDismissed] = useState<WarnDismissed>(readDismissed);
  const s = status.data;
  const now = Date.now();
  const step = s?.available && s.use && !s.signedOut && !s.noPlan && s.daily && !s.limit ? warnStep(s.percent) : null;
  if (!s || !step) return null;
  const reset = resetAt({ resets: s.resets, daily: s.daily }, now);
  if (isWarnDismissed(dismissed, step, reset)) return null;
  const hide = () => { const d = dismissWarn(dismissed, step, reset); setDismissed(d); try { localStorage.setItem(WARN_KEY, JSON.stringify(d)); } catch { /* storage off */ } };
  const n = s.percent ?? step;
  return (
    <div className="router-warning small" role="status" data-testid="router-warning">
      <span style={{ flex: 1 }}>{t('{n}% of today’s Afliz AI Router allowance used, {left}% left. It resets at {time} ({in}).', { n, left: Math.max(0, 100 - n), time: stamp(reset), in: untilText(reset - now, t) })}</span>
      <button className="icon-btn" aria-label={t('Dismiss')} onClick={hide}><IconX size={12} /></button>
    </div>
  );
}
