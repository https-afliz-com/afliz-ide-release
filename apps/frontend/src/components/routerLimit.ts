// Afliz AI Router's allowance in the chat (crates/koy-gateway/src/account.rs): which refusal can be tried again at the
// reset, when that reset is, the early warnings at 80 % and 90 % of today's allowance, and "in 5 h 12 min". Pure, so
// scripts/router-limit.test.mjs runs it as it is.

/** Which allowance the router refused for: the member's daily amount, the member's monthly amount, or the organization's. */
export type LimitKind = 'day' | 'month' | 'org';

/** The router's refusal code → its allowance (the gateway's `refusal_kind`): no known code is taken as the daily one. */
export function limitKind(code?: string | null): LimitKind {
  if (code === 'member_quota_exceeded') return 'month';
  if (code === 'quota_exceeded') return 'org';
  return 'day';
}

/** Only the daily amount comes back by itself at the router's midnight: that one gets "Try again at reset". */
export const retriesAtReset = (kind: LimitKind) => kind === 'day';

const HOUR = 3_600_000;
const DAY = 24 * HOUR;
/** The router's day ends at midnight in Vietnam (GMT+7). */
export function nextRouterMidnight(now: number): number {
  const tz = 7 * HOUR;
  return Math.floor((now + tz) / DAY) * DAY + DAY - tz;
}

/**
 * When today's allowance comes back: when the gateway asks the router again after a refusal (`until`, its midnight),
 * else the reset the router's usage gave (`resets`, for a daily plan), else the router's next midnight — whichever is
 * still ahead. A time already past is the moment to check again, so it is never returned.
 */
export function resetAt(s: { resets?: string | null; daily?: boolean | null; until?: number | null }, now: number): number {
  if (s.until && s.until > now) return s.until;
  const r = s.daily !== false && s.resets ? Date.parse(s.resets) : NaN;
  if (Number.isFinite(r) && r > now) return r;
  return nextRouterMidnight(now);
}

/** The early warning near the chat input: at 80 % of today's allowance used, and again at 90 %; none from 100 %. */
export type WarnStep = 80 | 90;
export function warnStep(percent: number | null | undefined): WarnStep | null {
  if (percent === null || percent === undefined || !Number.isFinite(percent) || percent >= 100) return null;
  return percent >= 90 ? 90 : percent >= 80 ? 80 : null;
}

/** Hidden warnings: step → the reset (ms) it was hidden until. Hiding 80 % leaves 90 % to show; the next day shows both. */
export type WarnDismissed = Partial<Record<`${WarnStep}`, number>>;
export const isWarnDismissed = (d: WarnDismissed, step: WarnStep, reset: number) => d[`${step}`] === reset;
export function dismissWarn(d: WarnDismissed, step: WarnStep, reset: number): WarnDismissed {
  return { ...d, [`${step}`]: reset };
}
/** Read what was hidden (a viewer's own convenience in localStorage): anything unreadable is nothing hidden. */
export function parseWarnDismissed(raw: string | null | undefined): WarnDismissed {
  try {
    const v = JSON.parse(raw ?? '{}') as Record<string, unknown>;
    const out: WarnDismissed = {};
    for (const k of ['80', '90'] as const) if (typeof v?.[k] === 'number') out[k] = v[k] as number;
    return out;
  } catch { return {}; }
}

/** "in 5 h 12 min", "in 12 min", "in less than a minute" — `t` is the chat's translate function. Minutes round up. */
export function untilText(ms: number, t: (key: string, vars?: Record<string, string | number>) => string): string {
  if (ms < 60_000) return t('in less than a minute');
  const min = Math.ceil(ms / 60_000);
  const h = Math.floor(min / 60); const m = min % 60;
  if (!h) return t('in {m} min', { m });
  if (!m) return t('in {h} h', { h });
  return t('in {h} h {m} min', { h, m });
}
