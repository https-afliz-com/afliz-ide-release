//! The cost meter (the status bar, Settings → Tasks): what agent tasks' model calls cost this session (since KOY
//! started) and this month, in US dollars and in đồng. The amounts come from the per-task metering
//! (`tasks::record_usage`, the task budgets' `costUsed`): every metered call adds to both totals. Local models cost
//! nothing. Months roll over at midnight in Vietnam (GMT+7), like Afliz AI Router's days.
//!
//! VND is USD times a rate the user can set (`settings.usdVndRate`); it is approximate, and the UI says so.

use crate::context::Ctx;
use crate::util::{now_iso, now_ms};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Đồng per US dollar when the user hasn't set a rate: a round figure near the market rate, labelled approximate.
pub const DEFAULT_USD_VND: f64 = 26_000.0;
/// Months kept in global.json.
const KEEP_MONTHS: usize = 24;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct CostTotal {
    pub usd: f64,
    pub tokens: f64,
    /// Metered model calls.
    pub calls: u64,
}
impl CostTotal {
    fn add(&mut self, tokens: f64, usd: f64) {
        self.usd = ((self.usd + usd) * 1_000_000.0).round() / 1_000_000.0;
        self.tokens += tokens;
        self.calls += 1;
    }
}

/// This run of the gateway: the session total.
pub struct CostState {
    session: Mutex<CostTotal>,
    since: String,
}
impl Default for CostState {
    fn default() -> Self {
        CostState { session: Mutex::new(CostTotal::default()), since: now_iso() }
    }
}

/// "2026-12" for a time in ms since the epoch, in Vietnam time.
pub fn month_of(ms: i64) -> String {
    let tz = chrono::FixedOffset::east_opt(7 * 3600).expect("GMT+7");
    chrono::DateTime::from_timestamp_millis(ms).unwrap_or_default().with_timezone(&tz).format("%Y-%m").to_string()
}

/// One metered model call of an agent task (tokens and dollars, as its budget counted them).
pub fn record(ctx: &Ctx, tokens: f64, usd: f64) {
    if tokens <= 0.0 && usd <= 0.0 {
        return;
    }
    ctx.cost.session.lock().add(tokens, usd);
    let month = month_of(now_ms());
    ctx.global.write(|g| {
        let months = g.cost_months.get_or_insert_with(Default::default);
        months.entry(month).or_default().add(tokens, usd);
        while months.len() > KEEP_MONTHS {
            let first = months.keys().next().cloned().expect("not empty");
            months.remove(&first);
        }
    });
}

/// The rate in use: the user's, or the default.
pub fn rate(ctx: &Ctx) -> (f64, bool) {
    match ctx.global.read(|g| g.settings.usd_vnd_rate).filter(|r| r.is_finite() && *r > 0.0) {
        Some(r) => (r, false),
        None => (DEFAULT_USD_VND, true),
    }
}

/// Whole đồng.
pub fn vnd(usd: f64, rate: f64) -> f64 {
    (usd * rate).round()
}

/// GET /usage/cost.
pub fn summary(ctx: &Ctx) -> Value {
    let (rate, default) = rate(ctx);
    let session = ctx.cost.session.lock().clone();
    let month = month_of(now_ms());
    let this_month = ctx.global.read(|g| g.cost_months.as_ref().and_then(|m| m.get(&month).cloned())).unwrap_or_default();
    let total = |t: &CostTotal| json!({ "usd": t.usd, "vnd": vnd(t.usd, rate), "tokens": t.tokens, "calls": t.calls });
    let mut s = total(&session);
    s["since"] = json!(ctx.cost.since);
    let mut m = total(&this_month);
    m["month"] = json!(month);
    json!({ "session": s, "month": m, "usdVndRate": rate, "rateIsDefault": default, "defaultUsdVndRate": DEFAULT_USD_VND, "approximate": true })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn months_roll_over_in_vietnam_time() {
        // 2026-11-30 17:30 UTC is 2026-12-01 00:30 in Vietnam
        let ms = chrono::DateTime::parse_from_rfc3339("2026-11-30T17:30:00Z").unwrap().timestamp_millis();
        assert_eq!(month_of(ms), "2026-12");
        assert_eq!(month_of(ms - 3_600_000), "2026-11");
    }

    #[test]
    fn totals_add_up() {
        let mut t = CostTotal::default();
        t.add(1000.0, 0.0125);
        t.add(500.0, 0.0001);
        assert_eq!(t, CostTotal { usd: 0.0126, tokens: 1500.0, calls: 2 });
        assert_eq!(vnd(t.usd, 26_000.0), 328.0);
        assert_eq!(vnd(1.5, DEFAULT_USD_VND), 39_000.0);
    }
}
