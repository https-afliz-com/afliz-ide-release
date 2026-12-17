// Connections › Model keys › Model choice (crates/koy-gateway/src/router.rs): "KOY AI Router" picks and rotates every
// model this account can use before every call (own keys, Claude Code, local models, and Afliz AI Router, the office LLM,
// when the account has it); "Choose models myself" keeps routing profiles and pinned models. Shows the model
// the next chat reply will use. Product names stay
// as they are in every language.
import { useEffect, useState } from 'react';
import { IconClock, IconPlugConnectedX } from '@tabler/icons-react';
import type { AflizRoute, AgentRoute } from '@koy/shared';
import { api } from '../api/client';
import { useFetch } from '../api/hooks';
import { useT } from '../i18n';
import { useUi } from '../state';
import { Hint } from './Tooltip';
import { Badge } from './ui';

interface PoolModel { modelId: string; name: string; provider: string; kind: string; left: number; tightest: string | null; pausedFor: number | null; pauseReason: string | null; limits: { verified?: string[] } }
const clock = (ms: number) => new Date(ms).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
const ROUTER = 'KOY AI Router';
interface Pick { via?: string; modelId: string | null; name: string | null; reason?: string | null; route?: AgentRoute }
export interface AppRouterStatus { mode: 'router' | 'manual'; label: string; models: PoolModel[]; next: Pick | null; chat: Pick | null }

export function ModelModePicker() {
  const ui = useUi(); const t = useT();
  const mode = ui.settings?.modelMode ?? 'router';
  return <>
    <label className="field" htmlFor="model-mode">{t('Model choice')}<Hint text={t('KOY picks the best of your models for each task — your own keys, models on this computer and Afliz AI Router when your account has it — and switches before one reaches its limits.')} /></label>
    <select id="model-mode" value={mode} onChange={(e) => void ui.patchSettings({ modelMode: e.target.value as 'router' | 'manual' })}>
      <option value="router">KOY AI Router — {t('picks and rotates your models')}</option>
      <option value="manual">{t('Choose models myself')} — {t('routing profiles, as before')}</option>
    </select>
  </>;
}

/** The model the next chat reply will use; refreshes every 15 s while shown. */
export function AppRouterPool({ onStatus }: { onStatus?: (s: AppRouterStatus) => void }) {
  const ui = useUi(); const t = useT(); const [n, setN] = useState(0);
  const q = useFetch<AppRouterStatus>(`/routing/app-router?n=${n}`, [n, ui.settings?.modelMode]);
  useEffect(() => { const h = setInterval(() => setN((x) => x + 1), 15_000); return () => clearInterval(h); }, []);
  useEffect(() => { if (q.data) onStatus?.(q.data); }, [q.data, onStatus]);
  const s = q.data;
  // only the next pick: the models in rotation aren't listed (the router picks; there is nothing to do with a list)
  if (!s || s.mode !== 'router' || !(s.chat?.route || s.chat?.name)) return null;
  return (
    <div className="profile-detail">
      {s.chat?.route ? <div><RouteLine route={s.chat.route} wrap /></div> : s.chat?.name ? <div>{t('Next reply: {model}', { model: s.chat.name })}</div> : null}
    </div>
  );
}

/**
 * What Afliz AI Router (auto) chose for a reply or an agent's step (its X-Afliz-Route header): "Afliz AI Router · normal ·
 * Afliz Fast · ~8 s". Afliz's model names only; the thinking level goes in the tooltip (`routeTip`).
 */
export function routeLabel(t: ReturnType<typeof useT>, r: AflizRoute) {
  const task = ({ simple: t('simple'), normal: t('normal'), complex: t('complex') } as Record<string, string>)[r.task] ?? r.task;
  return r.seconds ? t('Afliz AI Router · {task} · {model} · ~{seconds} s', { task, model: r.model, seconds: r.seconds }) : t('Afliz AI Router · {task} · {model}', { task, model: r.model });
}
export function routeTip(t: ReturnType<typeof useT>, r: AflizRoute) {
  const level = ({ none: t('None'), low: t('Low'), medium: t('Medium'), high: t('High') } as Record<string, string>)[r.thinking];
  return level ? t('Thinking: {level}', { level }) : undefined;
}

/** "via KOY AI Router · <model>" under a reply the router chose the model for. */
export function viaLabel(t: ReturnType<typeof useT>, via: string | undefined, model: string | undefined) {
  return via === 'router' ? t('via KOY AI Router · {model}', { model: model ?? '' }) : model;
}

/** The "KOY AI Router" pill where an agent or preview runs in router mode (instead of a missing-key warning). */
export function RouterPill({ model }: { model?: string | null }) {
  const t = useT();
  return <span data-tip={model ? t('KOY AI Router picks the model: now {model}', { model }) : undefined}><Badge kind="accent">KOY AI Router</Badge></span>;
}

/**
 * What an agent's (or the chat's) next run will use, in three looks that can't be mixed up (crates/koy-gateway/src/router.rs
 * `AgentRoute`, matching KOY Agents' RouteLine):
 *   ok    green           it runs: "KOY AI Router" (the model it picked on hover)
 *   warn  amber + clock   a passing problem the router already works around (resting, near a limit); nothing to do
 *   off   grey, dashed    disconnected: nothing can run it until you act (add a key, sign in); with a link
 * Never "key missing" for a model that is only at its limit or resting.
 */
export function RouteLine({ route, wrap }: { route: AgentRoute; wrap?: boolean }) {
  const ui = useUi(); const t = useT();
  const connections = { label: t('Connections'), open: () => { ui.setConnTab('models'); ui.go('connections'); } };
  const signIn = { label: t('Sign in'), open: () => void ui.guard(() => api.post<{ url: string }>('/account/sign-in')).then((r) => { if (r) window.open(r.url, '_blank', 'noopener'); }) };
  let kind: 'ok' | 'warn' | 'off'; let text: string; let tip: string | undefined; let fix: { label: string; open: () => void } | undefined;
  switch (route.state) {
    // just the router's name; the model it picked shows on hover
    // why it picks that model, in one line (the gateway's router::hint), else just which one
    case 'active': kind = 'ok'; text = ROUTER; tip = route.why ?? t('KOY AI Router picks the model: now {model}', { model: route.label }); break;
    case 'manual': kind = 'ok'; text = route.label; break;
    case 'switched': kind = 'warn'; text = route.why === 'resting' && route.until
      ? t('{model} is resting until {time} — {router} uses {other}', { model: route.from, time: clock(route.until), router: ROUTER, other: route.to })
      : t('{model} is near its limit — {router} uses {other}', { model: route.from, router: ROUTER, other: route.to }); break;
    case 'resting': kind = 'warn'; text = route.model
      ? (route.until ? t('{model} is resting until {time}', { model: route.model, time: clock(route.until) }) : route.model)
      : (route.until ? t('All your models are busy until {time}', { time: clock(route.until) }) : t('All your models are near their limits')); break;
    case 'orgOnly': kind = 'off'; text = t('Not connected: it runs only on your organization’s model — sign in'); fix = signIn; break;
    case 'claudeCode': kind = 'off'; text = route.message ? t("Claude Code isn't ready: {message}.", { message: route.message.replace(/\.$/, '') }) : t("Claude Code isn't ready."); fix = connections; break;
    default: kind = 'off'; text = t('Not connected: add an AI key'); fix = connections;
  }
  return (
    <span className={`route-line ${kind}${wrap ? ' wrap' : ''}`} role="status" title={tip ?? text}>
      {kind === 'warn' && <IconClock size={11} />}{kind === 'off' && <IconPlugConnectedX size={11} />}
      <span>{text}</span>
      {wrap && route.state === 'active' && route.why && <span className="route-why" data-testid="route-why">{route.why}</span>}
      {fix && <button className="link-btn" onClick={(e) => { e.stopPropagation(); fix!.open(); }}>{fix.label}</button>}
    </span>
  );
}
