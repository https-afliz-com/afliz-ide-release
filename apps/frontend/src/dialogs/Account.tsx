import { useEffect, useRef, useState } from 'react';
import { IconCheck, IconCopy, IconCube, IconFolders, IconKey, IconLock, IconSitemap, IconTrash } from '@tabler/icons-react';
import type { AccountStatus } from '@koy/shared';
import { api, bridge, openSignInWindow } from '../api/client';
import { useFetch } from '../api/hooks';
import { useUi } from '../state';
import { Badge, Dialog, ago } from '../components/ui';
import { currentLocale, rich, tk, tNow, useT } from '../i18n';

type ProFeature = 'subagents' | 'access-tokens' | 'multi-folder' | 'robotics';
export interface Plans { plans: { id: string; name: string; amount: number; currency: string; interval: string; trialDays: number | null }[]; billing: 'on' | 'coming-soon'; trialDays: number | null; upgradeUrl: string; manageUrl: string }
const day = (iso: string | null) => (iso ? new Date(iso).toLocaleDateString() : '');
/** The launch offer while paid plans aren't on sale: one line, everywhere it's mentioned. English — show it with t(TRIAL_OFFER). */
export const TRIAL_OFFER = tk('Sign in and every feature is free for your first month — paid plans are coming soon.');
const money = (a: number, c: string) => new Intl.NumberFormat(undefined, { style: 'currency', currency: c.toUpperCase(), maximumFractionDigits: a % 100 ? 2 : 0 }).format(a / 100);
/**
 * KOY Pro in Vietnam: 249.000₫ per user per month, flat (owner, 2026-11-07). Paddle charges it through a VN country
 * override on the monthly price, but /plans only returns the USD amount — so a Vietnamese UI shows this constant
 * instead. A known approximation: Paddle bills by the buyer's country, not the app's language. No VND yearly price
 * is decided, so the yearly line is hidden in Vietnamese.
 */
const PRO_PRICE_VND = 249000;
const vnd = (n: number) => `${String(n).replace(/\B(?=(\d{3})+(?!\d))/g, '.')}₫`;
const vndUi = () => currentLocale() === 'vi';
/** A translated sentence with {name} slots filled by elements (bold names, links). */
/** What Pro gives — shown with the feature the user just reached for first. */
const BENEFITS: { key: ProFeature; Icon: typeof IconSitemap; title: string; text: string }[] = [
  { key: 'subagents', Icon: IconSitemap, title: tk('Your full agent team'), text: tk('Specialists under each lead: Product Owner, Business Analyst and UI/UX under Explore; Frontend, Backend and Database under Implement; Monitor, GitHub and CyberSecurity under AIOps. /improve and the Monitor run on them.') },
  { key: 'multi-folder', Icon: IconFolders, title: tk('Tasks across your projects'), text: tk('Add more project folders to Tasks and run agents in all of them at once — each in its own worktree.') },
  { key: 'robotics', Icon: IconCube, title: tk('Robotics'), text: tk('Build robots in 3D from parts, try them as virtual robots in a 3D world, and save them to robot.yaml.') },
  { key: 'access-tokens', Icon: IconKey, title: tk('Access tokens'), text: tk('Named tokens for the afliz CLI, the SDK, CI and your own tools — revoke any time.') },
];
const HEADLINE: Record<ProFeature, string> = { subagents: tk('Unlock the full agent team'), 'multi-folder': tk('Work across all your projects'), 'access-tokens': tk('Use KOY from anywhere'), robotics: tk('Build robots with KOY') };

/** The account, refreshed when it changes (sign-in, licence). */
export function useAccount() { return useFetch<AccountStatus>('/account'); }

/** When a billing page (checkout, payment method, invoices, cancel) was last opened in the browser. */
let billingOpenedAt = 0;
/** Paddle's pages open in the browser; KOY rechecks the plan when you come back (and every 20 s for 10 minutes). */
function openBillingPage(url: string, toast: (m: string, k: 'info') => void) {
  billingOpenedAt = Date.now(); openSignInWindow(url);
  toast(tNow('Opened in your browser — KOY updates your plan when you come back'), 'info');
}
/**
 * Mounted once (the top bar): tells you when a browser sign-in lands, when the plan changes after paying or cancelling,
 * and when either fails — and rechecks the plan after a billing page was opened.
 */
export function useAccountWatch(a: AccountStatus | null) {
  const ui = useUi(); const t = useT(); const prev = useRef<AccountStatus | null>(null);
  useEffect(() => {
    const p = prev.current; prev.current = a;
    if (!a || !p) return;
    if (!p.signedIn && a.signedIn) { void bridge?.focusWindow?.(); ui.toast(t('Signed in as {name}', { name: a.user?.email ?? a.user?.name ?? t('you') }), 'ok'); }
    else if (p.signedIn && a.signedIn && p.plan !== a.plan) ui.toast(a.plan === 'free' ? t('Your plan is now Free. Sub-agents other than the Business Analyst and the GitHub Agent, access tokens, more project folders and Robotics stop until KOY Pro is back. Nothing was deleted.') : t('KOY {plan} is on', { plan: 'Pro' }), 'ok');
    if (a.lastError && a.lastError !== p.lastError) ui.toast(a.lastError, 'error');
  }, [a]); // eslint-disable-line react-hooks/exhaustive-deps
  useEffect(() => {
    const recheck = () => { if (Date.now() - billingOpenedAt < 10 * 60_000) void api.post('/account/refresh').catch(() => {}); };
    const timer = window.setInterval(recheck, 20_000);
    window.addEventListener('focus', recheck);
    return () => { window.clearInterval(timer); window.removeEventListener('focus', recheck); };
  }, []);
}

/**
 * Upgrade to KOY Pro — opened from the feature the user tried (a locked sub-agent, "Add folder", access tokens) or the
 * account button. Signs in first if needed, opens the plans page, then keeps checking until Pro is on this computer.
 */
export function UpgradeDialog({ feature }: { feature?: ProFeature }) {
  const ui = useUi(); const t = useT(); const acct = useAccount(); const plans = useFetch<Plans>('/account/plans');
  const [waiting, setWaiting] = useState<'signin' | 'payment' | null>(null);
  const tries = useRef(0);
  const a = acct.data;
  const unlocked = !!a && (feature ? a.features.includes(feature) : a.features.length > 0);
  // After the browser hands back the sign-in, continue to the plans page.
  useEffect(() => { if (waiting === 'signin' && a?.signedIn && plans.data) { setWaiting('payment'); openBillingPage(plans.data.upgradeUrl, ui.toast); } }, [waiting, a?.signedIn, plans.data]);
  // While paying: check the plan every 15 s (Paddle → licence takes a moment).
  useEffect(() => {
    if (waiting !== 'payment') return;
    const timer = window.setInterval(() => { if (++tries.current > 60) return window.clearInterval(timer); void api.post('/account/refresh').then(() => acct.reload()).catch(() => {}); }, 15_000);
    return () => window.clearInterval(timer);
  }, [waiting]);
  useEffect(() => { if (unlocked && waiting) { ui.toast(t('KOY Pro is on — enjoy your full team'), 'ok'); ui.setDialog(null); } }, [unlocked, waiting]);
  const go = async () => {
    if (!a?.signedIn) { const r = await ui.guard(() => api.post<{ url: string }>('/account/sign-in')); if (r) { setWaiting('signin'); openSignInWindow(r.url); } return; }
    if (plans.data) { setWaiting('payment'); openBillingPage(plans.data.upgradeUrl, ui.toast); }
  };
  const order = feature ? [...BENEFITS.filter((b) => b.key === feature), ...BENEFITS.filter((b) => b.key !== feature)] : BENEFITS;
  // Paid plans aren't on sale yet: signing in gives the first month of everything free.
  if (plans.data?.billing === 'coming-soon') {
    const signIn = async () => { const r = await ui.guard(() => api.post<{ url: string }>('/account/sign-in')); if (r) { setWaiting('signin'); openSignInWindow(r.url); } };
    return (
      <Dialog title="KOY Pro" onClose={() => ui.setDialog(null)} footer={<>
        <button className="btn" onClick={() => ui.setDialog(null)}>{t('Close')}</button><span style={{ flex: 1 }} />
        {!a?.signedIn && <button className="btn primary" disabled={waiting === 'signin'} onClick={() => void signIn()}>{waiting === 'signin' ? t('Waiting for sign-in…') : t('Sign in — first month free')}</button>}</>}>
        <div className="upgrade">
          <h2 className="h1" style={{ marginTop: 0 }}>{a?.signedIn ? t('Paid plans are coming soon') : t('Your first month is free')}</h2>
          <div className="strip" style={{ marginBottom: 10 }}>{a?.signedIn
            ? (a.plan === 'trial' ? t("Your free month runs until {date}. KOY Pro goes on sale soon — we'll let you know.", { date: day(a.licenseExpires) }) : t("Your free month has ended. KOY Pro goes on sale soon — we'll let you know."))
            : t(TRIAL_OFFER)}</div>
          {order.map(({ key, Icon, title, text }) => (
            <div key={key} className={`benefit ${key === feature ? 'focus' : ''}`}><Icon size={20} className="benefit-icon" /><div><b>{t(title)}</b><div className="small sec">{t(text)}</div></div></div>))}
        </div>
      </Dialog>);
  }
  const monthly = plans.data?.plans.find((p) => p.interval === 'month'); const yearly = plans.data?.plans.find((p) => p.interval === 'year');
  const trial = plans.data?.plans.find((p) => p.trialDays)?.trialDays;
  return (
    <Dialog title="KOY Pro" onClose={() => ui.setDialog(null)} footer={<>
      <button className="btn" onClick={() => ui.setDialog(null)}>{t('Not now')}</button>
      <span style={{ flex: 1 }} />
      {waiting === 'payment' && <button className="btn" onClick={() => void ui.guard(() => api.post('/account/refresh')).then(() => acct.reload())}>{t("I've paid — check now")}</button>}
      <button className="btn primary" disabled={!!waiting && waiting !== 'payment'} onClick={() => void go()}>
        {waiting === 'signin' ? t('Waiting for sign-in…') : !a?.signedIn ? (trial ? t('Sign in & start {n}-day free trial', { n: trial }) : t('Sign in & upgrade')) : trial ? t('Start {n}-day free trial', { n: trial }) : t('Upgrade to Pro')}
      </button></>}>
      <div className="upgrade">
        <h2 className="h1" style={{ marginTop: 0 }}>{feature ? t(HEADLINE[feature]) : t('Get more from KOY')}</h2>
        {order.map(({ key, Icon, title, text }) => (
          <div key={key} className={`benefit ${key === feature ? 'focus' : ''}`}>
            <Icon size={20} className="benefit-icon" />
            <div><b>{t(title)}</b>{a?.features.includes(key) && <Badge kind="success">{t('yours')}</Badge>}<div className="small sec">{t(text)}</div></div>
          </div>))}
        <div className="price-row">
          {monthly ? <><span className="price">{vndUi() ? vnd(PRO_PRICE_VND) : money(monthly.amount, monthly.currency)}</span><span className="small muted"> {t('/ month')}</span>
            {yearly && !vndUi() && <span className="small sec"> · {t('or {price} / year (save {pct}%)', { price: money(yearly.amount, yearly.currency), pct: Math.round((1 - yearly.amount / (monthly.amount * 12)) * 100) })}</span>}</>
            : <span className="small muted">{t('Plans and prices open in your browser.')}</span>}
        </div>
        {!a?.signedIn && <div className="strip" style={{ marginBottom: 8 }}>{rich(t('Free with an account: the {analyst} and the {github}, and {folder} in Tasks — just sign in.'), { analyst: <b>Business Analyst</b>, github: <b>GitHub Agent</b>, folder: <b>{t('one extra project folder')}</b> })}</div>}
        <div className="small muted">{trial ? `${t('{n} days free, then billed by Paddle.', { n: trial })} ` : ''}{t('Cancel any time from Account → Manage billing. Your projects, chats and agents stay as they are on any plan.')}</div>
        {waiting === 'payment' && <div className="strip" style={{ marginTop: 10 }}>{t('Finish in your browser — KOY unlocks Pro by itself once the payment goes through.')}</div>}
      </div>
    </Dialog>
  );
}

/** Account: who is signed in, the plan, billing, and access tokens (Pro). */
export function AccountDialog() {
  const ui = useUi(); const t = useT(); const acct = useAccount(); const plans = useFetch<Plans>('/account/plans');
  const a = acct.data; const pro = !!a?.features.includes('access-tokens');
  const tokens = useFetch<{ id: string; name: string; createdAt: string; lastUsed: string | null }[]>('/account/tokens');
  const [name, setName] = useState(''); const [fresh, setFresh] = useState<{ name: string; token: string } | null>(null);
  const signIn = async () => { const r = await ui.guard(() => api.post<{ url: string }>('/account/sign-in')); if (r) { openSignInWindow(r.url); ui.toast(t('Finish signing in in your browser'), 'info'); } };
  const create = async () => { const r = await ui.guard(() => api.post<{ name: string; token: string }>('/account/tokens', { name: name.trim() })); if (r) { setFresh(r); setName(''); tokens.reload(); } };
  const revoke = async (id: string) => { if ((await ui.confirm({ message: t('Revoke this token? Anything using it stops working.'), danger: true, confirmLabel: t('Revoke') })).ok && await ui.guard(() => api.del(`/account/tokens/${id}`))) tokens.reload(); };
  if (!a) return null;
  return (
    <Dialog title={t('Account')} onClose={() => ui.setDialog(null)} footer={<><span style={{ flex: 1 }} /><button className="btn primary" onClick={() => ui.setDialog(null)}>{t('Done')}</button></>}>
      <div style={{ display: 'flex', alignItems: 'center', gap: 10 }}>
        <span className="avatar">{(a.user?.name ?? a.user?.email ?? '?').slice(0, 1).toUpperCase()}</span>
        <div style={{ flex: 1 }}><b>{a.signedIn ? a.user?.name ?? a.user?.email : t('Not signed in')}</b><div className="small muted">{a.user?.email ?? t('Sign in to use KOY Pro on this computer')}</div></div>
        <Badge kind={a.plan === 'free' ? undefined : 'accent'}>{a.plan === 'free' ? t('Free') : a.plan === 'trial' ? t('Free trial · until {date}', { date: day(a.licenseExpires) }) : 'KOY Pro'}</Badge>{a.developer && <Badge>{t('Afliz developer')}</Badge>}
      </div>
      {a.org && <div className="small muted" style={{ marginTop: 6 }}>{rich(t('Seat from {org}'), { org: <b>{a.org.name}</b> })}{a.org.role ? ` · ${a.org.role}` : ''}{a.org.partner ? ` · ${t('billed by {partner}', { partner: a.org.partner })}` : ''}</div>}
      {a.notice?.text && <div className="strip" style={{ marginTop: 10 }}>{a.notice.text}</div>}
      <div style={{ display: 'flex', gap: 6, margin: '12px 0' }}>
        {!a.signedIn && <button className="btn primary" disabled={a.signingIn} onClick={() => void signIn()}>{a.signingIn ? t('Waiting for your browser…') : t('Sign in')}</button>}
        {!a.signedIn && a.signingIn && <button className="btn" onClick={() => void signIn()}>{t('Open the sign-in page again')}</button>}
        {a.plan === 'free' && plans.data?.billing !== 'coming-soon' && <button className="btn primary" onClick={() => ui.setDialog({ kind: 'upgrade' })}>{t('Upgrade to Pro')}</button>}
        {a.signedIn && a.plan !== 'free' && a.plan !== 'trial' && plans.data && <button className="btn" onClick={() => openBillingPage(plans.data!.manageUrl, ui.toast)}>{t('Manage billing')}</button>}
        {a.signedIn && <button className="btn" onClick={() => void ui.guard(() => api.post<{ url: string }>('/account/portal-link')).then((r) => { if (r) openBillingPage(r.url, ui.toast); })}>{t('Open your account')}</button>}
        {a.signedIn && <button className="btn" onClick={() => void ui.guard(() => api.post('/account/refresh')).then(() => acct.reload())}>{t('Refresh plan')}</button>}
        <span style={{ flex: 1 }} />
        {a.signedIn && <button className="btn" onClick={() => void ui.guard(() => api.post('/account/sign-out')).then(() => acct.reload())}>{t('Sign out')}</button>}
      </div>
      {a.lastError && <div className="strip danger">{a.lastError}</div>}
      <div className="panel-sub">{t('Your plan')}</div>
      {BENEFITS.map(({ key, Icon, title }) => (
        <div key={key} className="row" style={{ gap: 8 }}><Icon size={15} /><span className="label">{t(title)}</span>
          {a.features.includes(key) ? <IconCheck size={15} style={{ color: 'var(--success)' }} /> : <button className="btn sm" onClick={() => ui.setDialog({ kind: 'upgrade', feature: key })}><IconLock size={12} /> Pro</button>}</div>))}
      {a.licenseExpires && <div className="small muted" style={{ marginTop: 4 }}>{t('Licence renews by itself · valid until {date}', { date: new Date(a.licenseExpires).toLocaleDateString() })}{a.checkedAt ? ` · ${t('checked {ago}', { ago: ago(a.checkedAt) })}` : ''}</div>}
      <div className="panel-sub">{t('Access tokens')}</div>
      {!pro ? <div className="strip"><span style={{ flex: 1 }}>{t('Use KOY from the CLI, the SDK and CI with your own named tokens.')}</span><button className="btn sm primary" onClick={() => ui.setDialog({ kind: 'upgrade', feature: 'access-tokens' })}>{t('Unlock')}</button></div> : <>
        {fresh && <div className="strip" style={{ flexWrap: 'wrap' }}><span style={{ flex: 1 }}>{rich(t("Copy {name} now — it isn't shown again:"), { name: <b>{fresh.name}</b> })}</span>
          <code className="mono small" style={{ wordBreak: 'break-all' }}>{fresh.token}</code>
          <button className="icon-btn" aria-label={t('Copy token')} onClick={() => void navigator.clipboard.writeText(fresh.token).then(() => ui.toast(t('Copied'), 'ok'))}><IconCopy size={14} /></button></div>}
        {tokens.data?.map((tok) => <div key={tok.id} className="row" style={{ gap: 8 }}><IconKey size={14} /><span className="label">{tok.name}</span><span className="small muted">{t('created {ago}', { ago: ago(tok.createdAt) })} · {tok.lastUsed ? t('used {ago}', { ago: ago(tok.lastUsed) }) : t('never used')}</span>
          <button className="icon-btn" aria-label={t('Revoke {name}', { name: tok.name })} onClick={() => void revoke(tok.id)}><IconTrash size={14} /></button></div>)}
        <div style={{ display: 'flex', gap: 6, marginTop: 6 }}>
          <input type="text" placeholder={t('Token name, e.g. ci or laptop')} aria-label={t('New token name')} value={name} onChange={(e) => setName(e.target.value)} onKeyDown={(e) => { if (e.key === 'Enter' && name.trim()) void create(); }} />
          <button className="btn sm" disabled={!name.trim()} onClick={() => void create()}>{t('Create token')}</button>
        </div>
      </>}
    </Dialog>
  );
}

/**
 * Settings → Billing & payment: the plan, what it includes, and Paddle's billing page — payment method, invoices,
 * plan changes and cancelling. KOY never sees or stores card details: Paddle (the merchant of record) keeps them.
 */
export function BillingSettings() {
  const ui = useUi(); const t = useT(); const acct = useAccount(); const plans = useFetch<Plans>('/account/plans');
  const a = acct.data;
  if (!a) return null;
  const trial = a.plan === 'trial'; const paid = a.plan !== 'free' && !trial; const soon = plans.data?.billing === 'coming-soon';
  const signIn = async () => { const r = await ui.guard(() => api.post<{ url: string }>('/account/sign-in')); if (r) { openSignInWindow(r.url); ui.toast(t('Finish signing in in your browser'), 'info'); } };
  const tiers: { name: string; who: string; rows: [string, string][] }[] = [
    { name: 'Free', who: t('without an account'), rows: [[t('Core agents'), '✓'], [t('Sub-agents'), '—'], [t('Extra project folders'), '—'], [t('Access tokens'), '—']] },
    { name: 'Free + account', who: t('signed in'), rows: [[t('Core agents'), '✓'], [t('Sub-agents'), 'Business Analyst, GitHub Agent'], [t('Extra project folders'), '1'], [t('Access tokens'), '—']] },
    { name: 'Pro', who: t('subscription'), rows: [[t('Core agents'), '✓'], [t('Sub-agents'), t('all')], [t('Extra project folders'), t('any number')], [t('Access tokens'), '✓']] },
  ];
  const tierName = (n: string) => (n === 'Free' ? t('Free') : n === 'Free + account' ? t('Free + account') : n === 'Free trial' ? t('Free trial') : n);
  const current = trial ? 'Free trial' : paid ? 'Pro' : a.signedIn ? 'Free + account' : 'Free';
  return (<>
    <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
      <Badge kind={paid || trial ? 'accent' : undefined}>{tierName(current)}</Badge>{a.developer && <Badge>{t('Afliz developer')}</Badge>}
      <span className="small muted" style={{ flex: 1 }}>{a.signedIn ? a.user?.email ?? t('Signed in') : t('Not signed in')}{a.licenseExpires ? ` · ${t('licence valid until {date}', { date: new Date(a.licenseExpires).toLocaleDateString() })}` : ''}</span>
      {!a.signedIn && <button className="btn sm" onClick={() => void signIn()}>{a.signingIn ? t('Waiting for your browser… (open again)') : t('Sign in')}</button>}
      {!paid && !soon && <button className="btn sm primary" onClick={() => ui.setDialog({ kind: 'upgrade' })}>{t('Upgrade to Pro')}</button>}
      {a.signedIn && <button className="btn sm" onClick={() => void ui.guard(() => api.post('/account/refresh')).then(() => acct.reload())}>{t('Refresh plan')}</button>}
    </div>
    {trial && <div className="strip" style={{ marginTop: 10 }}>{t('Free trial — every feature is unlocked until {date}.', { date: day(a.licenseExpires) })}{soon ? ` ${t('Paid plans are coming soon.')}` : ''}</div>}
    {soon && !trial && <div className="strip" style={{ marginTop: 10 }}>{a.signedIn ? t("Paid plans are coming soon — we'll let you know when KOY Pro is on sale.") : t(TRIAL_OFFER)}</div>}
    {!soon && <>
    <div className="panel-sub">{t('Payment method and invoices')}</div>
    {paid && plans.data ? <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap' }}>
      <button className="btn sm" onClick={() => openBillingPage(plans.data!.manageUrl, ui.toast)}>{t('Update payment method')}</button>
      <button className="btn sm" onClick={() => openBillingPage(plans.data!.manageUrl, ui.toast)}>{t('Invoices & receipts')}</button>
      <button className="btn sm" onClick={() => openBillingPage(plans.data!.manageUrl, ui.toast)}>{t('Change or cancel plan')}</button>
    </div> : <div className="small muted">{a.signedIn ? t('No subscription yet. Your payment method and invoices appear here once you upgrade.') : t('Sign in, then upgrade — your payment method and invoices appear here.')}</div>}
    {a.developer && <div className="small muted" style={{ marginTop: 4 }}>{t('This computer also has the Afliz developer signature, which unlocks everything here whatever the plan. The plan above is your real account.')}</div>}
    <div className="small muted" style={{ marginTop: 4 }}>{t('Payments are handled by Paddle, the merchant of record: it keeps your card details and invoices (KOY never sees them) and adds the right sales tax or VAT.')}</div>
    </>}
    <div className="panel-sub">{t('Plans')}</div>
    <div className="plan-grid">
      {tiers.map((tier) => (
        <div key={tier.name} className={`plan-col ${tier.name === current ? 'current' : ''}`}>
          <b>{tierName(tier.name)}</b><div className="small muted">{tier.who}{tier.name === 'Pro' && soon ? ` · ${t('coming soon (free for your first month)')}` : ''}{tier.name === 'Pro' && plans.data?.plans[0] ? ` · ${t('from {price} / {interval}', { price: vndUi() && plans.data.plans[0].interval === 'month' ? vnd(PRO_PRICE_VND) : money(plans.data.plans[0].amount, plans.data.plans[0].currency), interval: plans.data.plans[0].interval })}` : ''}</div>
          {tier.rows.map(([k, v]) => <div key={k} className="small plan-row"><span className="muted">{k}</span><span>{v}</span></div>)}
          {(tier.name === current || (trial && tier.name === 'Pro')) && <div className="small" style={{ marginTop: 4, color: 'var(--accent)' }}>{t('Your plan')}</div>}
        </div>))}
    </div>
  </>);
}
