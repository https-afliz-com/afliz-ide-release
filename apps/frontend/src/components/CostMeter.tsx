import { useState } from 'react';
import { IconCoin } from '@tabler/icons-react';
import type { CostSummary } from '@koy/shared';
import { useFetch } from '../api/hooks';
import { useUi } from '../state';
import { useT } from '../i18n';

/** US dollars: cents, or more digits for the fractions of a cent small calls cost. */
export const usd = (n: number) => new Intl.NumberFormat(undefined, { style: 'currency', currency: 'USD', minimumFractionDigits: 2, maximumFractionDigits: n > 0 && n < 1 ? 4 : 2 }).format(n);
/** Đồng, whole, marked approximate. */
export const vnd = (n: number) => `≈ ${new Intl.NumberFormat(undefined, { style: 'currency', currency: 'VND', maximumFractionDigits: 0 }).format(n)}`;
const both = (x: { usd: number; vnd: number }) => `${usd(x.usd)} (${vnd(x.vnd)})`;

function useCost() {
  const ui = useUi();
  return useFetch<CostSummary>('/usage/cost', [ui.settings?.usdVndRate]);
}

/** The status bar: what agent tasks' model calls cost this session and this month, in USD and VND. */
export function CostMeter() {
  const ui = useUi(); const t = useT(); const c = useCost().data;
  if (!c) return null;
  return (
    <button className="cost-meter" data-testid="cost-meter" onClick={() => ui.setDialog({ kind: 'settings', section: 'tasks' })}
      data-tip={t('Model costs of agent tasks. VND is approximate: {rate} ₫ per US dollar (Settings → Tasks).', { rate: new Intl.NumberFormat().format(c.usdVndRate) })}>
      <IconCoin size={12} />{t('Session {session} · Month {month}', { session: both(c.session), month: both(c.month) })}
    </button>
  );
}

/** Settings → Tasks: the totals, and the rate VND is worked out with. */
export function CostSettings() {
  const ui = useUi(); const t = useT(); const c = useCost().data; const [rate, setRate] = useState<string | null>(null);
  if (!c) return null;
  const save = (v: string) => {
    const n = Number(v.replace(/[\s,.]/g, ''));
    if (!v.trim()) void ui.patchSettings({ usdVndRate: null });
    else if (Number.isFinite(n) && n >= 1 && n <= 1_000_000) void ui.patchSettings({ usdVndRate: n });
    setRate(null);
  };
  return (
    <div>
      <div className="row"><span className="label">{t('This session')}</span><span className="mono small">{usd(c.session.usd)} · {vnd(c.session.vnd)}</span></div>
      <div className="row"><span className="label">{t('This month')}</span><span className="mono small">{usd(c.month.usd)} · {vnd(c.month.vnd)}</span></div>
      <label className="field" htmlFor="usd-vnd">{t('US dollar to đồng rate (approximate)')}</label>
      <input id="usd-vnd" type="text" inputMode="numeric" style={{ maxWidth: 160 }} placeholder={String(c.defaultUsdVndRate)}
        value={rate ?? (c.rateIsDefault ? '' : String(c.usdVndRate))} onChange={(e) => setRate(e.target.value)} onBlur={(e) => save(e.target.value)} />
      <div className="small muted" style={{ marginTop: 4 }}>{t("Agent tasks' model calls, from each task's budget metering; local models cost nothing. VND is USD × this rate (default {rate} ₫), an approximation — not what your card is charged.", { rate: new Intl.NumberFormat().format(c.defaultUsdVndRate) })}</div>
    </div>
  );
}
