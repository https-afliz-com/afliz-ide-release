//! KOY AI Router (Settings › Connections › Model keys). KOY picks the best-fit model before every call and rotates
//! between everything this account can use: the user's own keyed cloud providers, Claude Code, local models, and
//! Afliz AI Router (the office LLM Afliz provides: the cloud router and the portal's shared models, `shared-*`
//! providers) when the account has it.
//!
//! Before each call: estimate the tokens (characters / 3 + the output limit). A model is eligible when the estimate is
//! at most 80 % of its context window, it isn't paused, and at least 15 % of each of its limits (requests and tokens per
//! minute and per day, from `data/model-limits.json`, and the remaining limits the provider last returned in its
//! headers) would be left after the call. Among eligible models the best `routing::score` for the task wins; models
//! within 5 % of it share the work (the one with the most limit left). A conversation stays on its model while that
//! model is still within that 5 % and under its limits, so it switches before a limit is hit, not after an error.
//! A 429 / 5xx / timeout / overloaded reply pauses that model (for the provider's `retry-after`, else 60 s) and the
//! call moves to the next model at once. On a switch the next model gets a handoff: the system prompt, a running
//! summary, the latest turns word for word and the work in progress.

use crate::context::Ctx;
use crate::events::EventMeta;
use crate::llm::{ChatTurn, Completion, CompletionInput};
use crate::models::{CallError, LlmResult};
use crate::routing::TaskTraits;
use crate::types::*;
use crate::util::now_ms;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::LazyLock;
use tokio_util::sync::CancellationToken;

pub const ROUTER: &str = "router";
pub const MANUAL: &str = "manual";
pub const LABEL: &str = "KOY AI Router";
/// The source inside it that Afliz provides (cloud router, portal-shared models).
pub const AFLIZ: &str = "Afliz AI Router";
/// Share of each limit that must be left after a call.
pub const KEEP_LEFT: f64 = 0.15;
/// Share of a context window a call may fill.
pub const CONTEXT_SHARE: f64 = 0.8;
/// Models scoring within this share of the best one split the work.
pub const SPREAD: f64 = 0.05;
/// The running summary starts once the history reaches this share of the smallest context window in the pool.
pub const SUMMARY_AT: f64 = 0.6;
/// Pause after a 429 / 5xx / timeout when the provider doesn't say how long.
pub const PAUSE_MS: i64 = 60_000;
/// Time a model gets to start answering.
pub const FIRST_ANSWER_MS: u64 = 60_000;
/// Output budget assumed when a call doesn't set one.
pub const DEFAULT_OUTPUT: u64 = 2048;
/// Turns sent word for word in a handoff.
pub const KEEP_TURNS: usize = 6;
const DAY_MS: i64 = 86_400_000;
/// Days roll over at midnight in Vietnam (GMT+7, Asia/Ho_Chi_Minh, no daylight saving), like Afliz AI Router's own day.
const TZ_MS: i64 = 7 * 3_600_000;
/// Days since the epoch in Vietnam time.
pub fn vn_day(now: i64) -> i64 {
    (now + TZ_MS).div_euclid(DAY_MS)
}

/// The mode is on unless the user chose "Choose models myself" (default for new and existing users).
pub fn on(ctx: &Ctx) -> bool {
    ctx.global.read(|g| g.settings.model_mode.as_deref() != Some(MANUAL))
}

// ───────────────────────────── limits ─────────────────────────────

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct Limits {
    pub context_window: u64,
    pub rpm: Option<u64>,
    pub tpm: Option<u64>,
    pub rpd: Option<u64>,
    pub tpd: Option<u64>,
    /// Fields checked against the provider's published limits; the rest are cautious guesses.
    pub verified: Vec<String>,
    pub note: String,
}

#[derive(Deserialize)]
struct Row {
    provider: String,
    model: String,
    #[serde(flatten)]
    limits: Limits,
}

static LIMITS: LazyLock<Vec<(String, regex::Regex, Limits)>> = LazyLock::new(|| {
    let v: Value = serde_json::from_str(include_str!("../data/model-limits.json")).expect("model-limits.json");
    let rows: Vec<Row> = serde_json::from_value(v["rows"].clone()).expect("model-limits.json rows");
    rows.into_iter().map(|r| (r.provider, regex::Regex::new(&format!("(?i){}", r.model)).expect("model pattern"), r.limits)).collect()
});

/// The limits KOY plans with for one model of one provider type (first matching row of `data/model-limits.json`).
pub fn limits_for(kind_type: &str, remote: &str) -> Limits {
    LIMITS
        .iter()
        .find(|(p, re, _)| (p == kind_type || p == "*") && re.is_match(remote))
        .map(|(_, _, l)| l.clone())
        .unwrap_or(Limits { context_window: 32_768, rpm: Some(30), ..Default::default() })
}

// ───────────────────────── provider headers ─────────────────────────

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct HeaderWindow {
    pub limit: f64,
    pub remaining: f64,
    /// When the provider says this window resets (ms since the epoch).
    pub reset_at: i64,
}

/// What a provider said about its limits on its last reply.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct RateHeaders {
    pub requests: Option<HeaderWindow>,
    pub tokens: Option<HeaderWindow>,
    pub retry_after_ms: Option<i64>,
    pub seen_at: i64,
}

/// "6s", "1m30.5s", "250ms", "2h" → ms; also a plain number of seconds, or an RFC 3339 / HTTP date (→ ms from `now`).
pub fn parse_wait(v: &str, now: i64) -> Option<i64> {
    let v = v.trim();
    if let Ok(n) = v.parse::<f64>() {
        return Some((n * 1000.0).round() as i64);
    }
    if let Ok(t) = chrono::DateTime::parse_from_rfc3339(v) {
        return Some((t.timestamp_millis() - now).max(0));
    }
    if let Ok(t) = chrono::DateTime::parse_from_rfc2822(v) {
        return Some((t.timestamp_millis() - now).max(0));
    }
    let re = crate::re!(r"(\d+(?:\.\d+)?)(ms|h|m|s)");
    let mut total = 0.0;
    let mut any = false;
    for c in re.captures_iter(v) {
        let n: f64 = c[1].parse().ok()?;
        total += n * match &c[2] {
            "ms" => 1.0,
            "s" => 1000.0,
            "m" => 60_000.0,
            _ => 3_600_000.0,
        };
        any = true;
    }
    any.then_some(total.round() as i64)
}

/// Read `x-ratelimit-*` (OpenAI, Groq, most OpenAI-compatible servers), `anthropic-ratelimit-*` and `retry-after`.
/// For tokens the tightest window counts (Anthropic reports input and output tokens separately).
pub fn parse_rate_headers<'a>(headers: impl IntoIterator<Item = (&'a str, &'a str)>, now: i64) -> Option<RateHeaders> {
    let h: BTreeMap<String, String> = headers.into_iter().map(|(k, v)| (k.to_ascii_lowercase(), v.to_string())).collect();
    let num = |k: &str| h.get(k).and_then(|v| v.trim().parse::<f64>().ok());
    let window = |limit: &str, remaining: &str, reset: &str| -> Option<HeaderWindow> {
        let remaining = num(remaining)?;
        let limit = num(limit).filter(|l| *l > 0.0).unwrap_or(remaining.max(1.0));
        let wait = h.get(reset).and_then(|v| parse_wait(v, now)).unwrap_or(60_000);
        Some(HeaderWindow { limit, remaining, reset_at: now + wait })
    };
    let tightest = |ws: Vec<Option<HeaderWindow>>| ws.into_iter().flatten().min_by(|a, b| (a.remaining / a.limit).partial_cmp(&(b.remaining / b.limit)).unwrap_or(std::cmp::Ordering::Equal));
    let requests = tightest(vec![
        window("x-ratelimit-limit-requests", "x-ratelimit-remaining-requests", "x-ratelimit-reset-requests"),
        window("anthropic-ratelimit-requests-limit", "anthropic-ratelimit-requests-remaining", "anthropic-ratelimit-requests-reset"),
    ]);
    let tokens = tightest(vec![
        window("x-ratelimit-limit-tokens", "x-ratelimit-remaining-tokens", "x-ratelimit-reset-tokens"),
        window("anthropic-ratelimit-tokens-limit", "anthropic-ratelimit-tokens-remaining", "anthropic-ratelimit-tokens-reset"),
        window("anthropic-ratelimit-input-tokens-limit", "anthropic-ratelimit-input-tokens-remaining", "anthropic-ratelimit-input-tokens-reset"),
        window("anthropic-ratelimit-output-tokens-limit", "anthropic-ratelimit-output-tokens-remaining", "anthropic-ratelimit-output-tokens-reset"),
    ]);
    let retry_after_ms = h.get("retry-after-ms").and_then(|v| v.trim().parse::<f64>().ok()).map(|n| n.round() as i64).or_else(|| h.get("retry-after").and_then(|v| parse_wait(v, now)));
    (requests.is_some() || tokens.is_some() || retry_after_ms.is_some()).then_some(RateHeaders { requests, tokens, retry_after_ms, seen_at: now })
}

// ───────────────────────────── usage ─────────────────────────────

/// One model's use: a sliding 60-second window, today's counts, a pause, and what the provider last said.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct ModelUsage {
    /// (ms, tokens) per call in the last minute.
    pub minute: Vec<(i64, u64)>,
    /// Days since the epoch (Vietnam time, see `vn_day`) the day counts are for.
    pub day: i64,
    pub day_requests: u64,
    pub day_tokens: u64,
    pub paused_until: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pause_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub headers: Option<RateHeaders>,
}
impl ModelUsage {
    pub fn prune(&mut self, now: i64) {
        self.minute.retain(|(t, _)| now - t < 60_000);
        if self.day != vn_day(now) {
            self.day = vn_day(now);
            self.day_requests = 0;
            self.day_tokens = 0;
        }
    }
    pub fn add(&mut self, now: i64, tokens: u64) {
        self.prune(now);
        self.minute.push((now, tokens));
        self.day_requests += 1;
        self.day_tokens += tokens;
    }
    pub fn paused(&self, now: i64) -> Option<i64> {
        (self.paused_until > now).then_some(self.paused_until - now)
    }
}

/// Share of the tightest limit left after a call of `requests` requests and `tokens` tokens (1 = untouched), and which
/// limit that is. `requests = 0, tokens = 0` gives what is left now.
pub fn left(l: &Limits, u: &ModelUsage, now: i64, requests: f64, tokens: f64) -> (f64, &'static str) {
    let mut u = u.clone();
    u.prune(now);
    let min_req = u.minute.len() as f64;
    let min_tok = u.minute.iter().map(|x| x.1 as f64).sum::<f64>();
    let mut worst = (1.0f64, "");
    let mut check = |limit: Option<f64>, used: f64, need: f64, name: &'static str| {
        if let Some(lim) = limit.filter(|l| *l > 0.0) {
            let f = (lim - used - need) / lim;
            if f < worst.0 {
                worst = (f, name);
            }
        }
    };
    check(l.rpm.map(|x| x as f64), min_req, requests, "requests per minute");
    check(l.tpm.map(|x| x as f64), min_tok, tokens, "tokens per minute");
    check(l.rpd.map(|x| x as f64), u.day_requests as f64, requests, "requests per day");
    check(l.tpd.map(|x| x as f64), u.day_tokens as f64, tokens, "tokens per day");
    if let Some(h) = &u.headers {
        if let Some(w) = h.requests.as_ref().filter(|w| w.reset_at > now) {
            check(Some(w.limit), w.limit - w.remaining, requests, "requests (provider)");
        }
        if let Some(w) = h.tokens.as_ref().filter(|w| w.reset_at > now) {
            check(Some(w.limit), w.limit - w.remaining, tokens, "tokens (provider)");
        }
    }
    worst
}

fn with_usage(ctx: &Ctx, model_id: &str, f: impl FnOnce(&mut ModelUsage)) {
    ctx.global.write(|g| f(g.router_usage.get_or_insert_with(Default::default).entry(model_id.to_string()).or_default()));
}

/// Pause a model for `ms` (no calls are planned on it until then).
pub fn pause(ctx: &Ctx, model_id: &str, ms: i64, reason: &str) {
    let until = now_ms() + ms.max(1000);
    with_usage(ctx, model_id, |u| {
        u.paused_until = u.paused_until.max(until);
        u.pause_reason = Some(crate::util::take(reason, 200).to_string());
    });
}

/// A failure that should pause the model and move on: rate limits, server errors, timeouts, overload.
pub fn pausable(msg: &str) -> bool {
    crate::re!(r"(?i)unreachable|timeout|timed out|did not start answering|ECONNRESET|socket hang up|overloaded|rate limit|too many requests|\b(429|500|502|503|504|529)\b").is_match(msg)
}

/// How long to pause after a failure: what the provider asked for, else 60 s.
pub fn pause_for(h: Option<&RateHeaders>, now: i64) -> i64 {
    if let Some(ms) = h.and_then(|h| h.retry_after_ms).filter(|ms| *ms > 0) {
        return ms;
    }
    // Out of requests or tokens: until that window resets.
    if let Some(w) = h.and_then(|h| [h.requests.as_ref(), h.tokens.as_ref()].into_iter().flatten().find(|w| w.remaining <= 0.0 && w.reset_at > now).cloned()) {
        return w.reset_at - now;
    }
    PAUSE_MS
}

// ───────────────────────────── the pool ─────────────────────────────

/// Who is asking: the task's routing profile and traits, and whether only local models may run it (`local_only`; privacy
/// mode has the same effect on every scope: `pool`).
#[derive(Debug, Clone, Default)]
pub struct Scope {
    pub profile: String,
    pub task: TaskTraits,
    pub trust: Option<WorkspaceTrust>,
    pub local_only: bool,
    /// Only these model ids (None: any). The agent runner uses it to keep local models to the slot it holds.
    pub allow: Option<HashSet<String>>,
    /// The agent's own model (its profile's pick, or the one it is pinned to): first whenever it has room.
    pub prefer: Option<String>,
}
impl Scope {
    pub fn general() -> Self {
        Scope { profile: "auto".into(), ..Default::default() }
    }
}

#[derive(Debug, Clone)]
pub struct Entry {
    pub model: Model,
    pub provider_name: String,
    pub kind_type: String,
    pub score: f64,
    pub cost: f64,
    pub limits: Limits,
    pub usage: ModelUsage,
}

/// The limits-table key for a provider: Afliz AI Router's sources have their own rows.
fn limits_key(p: &ProviderRec) -> String {
    if p.id == "shared-afliz-ai-router" {
        "afliz-router".into()
    } else if p.id.starts_with(crate::models::SHARED_PREFIX) {
        "afliz-shared".into()
    } else {
        p.kind_type.clone()
    }
}

/// Every usable model for this scope, best first (reuses `models::blocker` and the profile's `routing::score`).
pub fn pool(ctx: &Ctx, scope: &Scope) -> Vec<Entry> {
    let ranked = crate::models::router_ranking(ctx, &scope.profile, scope.trust.as_ref(), &scope.task);
    let g = ctx.global.read(|g| g.clone());
    let mut keep: Vec<Model> = ranked.iter().map(|(m, _, _)| m.clone()).collect();
    crate::test_hooks::filter_candidates(&mut keep);
    // Local models only: the scope asks for it, or privacy mode is on (privacy.rs) — then `models::blocker` has
    // already dropped every cloud model, and this keeps it so for any caller.
    let local_only = scope.local_only || g.settings.privacy_mode == Some(true);
    ranked
        .into_iter()
        .filter(|(m, _, _)| keep.iter().any(|k| k.id == m.id))
        .filter_map(|(m, score, t)| {
            let p = g.providers.iter().find(|p| p.id == m.provider_id)?;
            if scope.profile == "private-local" && m.kind != "local" {
                return None;
            }
            if local_only && !crate::privacy::stays_local(p) {
                return None;
            }
            if scope.allow.as_ref().is_some_and(|a| !a.contains(&m.id)) {
                return None;
            }
            let usage = g.router_usage.as_ref().and_then(|u| u.get(&m.id).cloned()).unwrap_or_default();
            Some(Entry { limits: limits_for(&limits_key(p), m.remote()), provider_name: p.name.clone(), kind_type: p.kind_type.clone(), score, cost: (t.cost_in + t.cost_out * 3.0) / 4.0, model: m, usage })
        })
        .collect()
}

/// The smallest context window in the pool (the running summary starts at 60 % of it).
pub fn smallest_window(entries: &[Entry]) -> u64 {
    entries.iter().map(|e| e.limits.context_window).filter(|w| *w > 0).min().unwrap_or(16_384)
}

/// Tokens a call needs: characters / 3 for what is sent, plus its output limit.
pub fn estimate(input: &CompletionInput) -> u64 {
    let chars = input.system.as_deref().map(|s| s.chars().count()).unwrap_or(0) + input.messages.iter().map(|m| m.content.chars().count()).sum::<usize>();
    (chars as u64).div_ceil(3) + input.max_tokens.map(u64::from).unwrap_or(DEFAULT_OUTPUT)
}
pub fn history_tokens(turns: &[ChatTurn]) -> u64 {
    (turns.iter().map(|m| m.content.chars().count()).sum::<usize>() as u64).div_ceil(3)
}

/// One candidate as `pick` sees it.
#[derive(Debug, Clone)]
pub struct Cand {
    pub id: String,
    pub score: f64,
    pub limits: Limits,
    pub usage: ModelUsage,
}

/// Choose among candidates for a call that needs `est` tokens. Returns the index picked (if any), why it was picked,
/// and why each other candidate was not eligible.
pub fn pick(cands: &[Cand], est: u64, now: i64, tried: &HashSet<String>, sticky: Option<&str>) -> (Option<usize>, String, Vec<(usize, String)>) {
    pick_with(cands, est, now, tried, sticky, None, true)
}
/// `pick`; `limits = false` ignores the limits table (stub models in the sandbox and tests have none). Pauses, the
/// context window and what a provider said in its headers still count.
/// `prefer` is an agent's own model: kept first whenever it is eligible (at least 15 % left), so an agent changes
/// model only for a reason.
pub fn pick_with(cands: &[Cand], est: u64, now: i64, tried: &HashSet<String>, sticky: Option<&str>, prefer: Option<&str>, limits: bool) -> (Option<usize>, String, Vec<(usize, String)>) {
    let mut skipped = vec![];
    let mut ok: Vec<(usize, f64)> = vec![]; // (index, share of limits left now)
    for (i, c) in cands.iter().enumerate() {
        if tried.contains(&c.id) {
            continue;
        }
        if let Some(ms) = c.usage.paused(now) {
            skipped.push((i, format!("paused {} s{}", (ms as f64 / 1000.0).ceil() as i64, c.usage.pause_reason.as_deref().map(|r| format!(" ({})", crate::util::take(r, 80))).unwrap_or_default())));
            continue;
        }
        let room = (c.limits.context_window as f64 * CONTEXT_SHARE).floor() as u64;
        if c.limits.context_window > 0 && est > room {
            skipped.push((i, format!("needs ~{est} tokens; 80% of its context window is {room}")));
            continue;
        }
        let table = if limits { c.limits.clone() } else { Limits { context_window: c.limits.context_window, ..Default::default() } };
        let (after, which) = left(&table, &c.usage, now, 1.0, est as f64);
        if after < KEEP_LEFT {
            skipped.push((i, format!("only {}% of its {which} limit would be left", (after.max(0.0) * 100.0).round())));
            continue;
        }
        ok.push((i, left(&table, &c.usage, now, 0.0, 0.0).0));
    }
    if let Some(p) = prefer {
        if let Some((i, _)) = ok.iter().find(|(i, _)| cands[*i].id == p) {
            return (Some(*i), "its own model, with room left".into(), skipped);
        }
    }
    let Some(top) = ok.iter().map(|(i, _)| cands[*i].score).reduce(f64::max) else { return (None, String::new(), skipped) };
    let floor = top - SPREAD * top.abs().max(0.01);
    let band: Vec<(usize, f64)> = ok.iter().copied().filter(|(i, _)| cands[*i].score >= floor).collect();
    if let Some(s) = sticky {
        if let Some((i, _)) = band.iter().find(|(i, _)| cands[*i].id == s) {
            return (Some(*i), "still the best fit and under its limits".into(), skipped);
        }
    }
    let (best, share) = band
        .iter()
        .copied()
        .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal).then(cands[a.0].score.partial_cmp(&cands[b.0].score).unwrap_or(std::cmp::Ordering::Equal)).then(b.0.cmp(&a.0)))
        .expect("band has the top model");
    let why = if band.len() > 1 {
        format!("within 5% of the best fit, with the most limit left ({}%)", (share * 100.0).round())
    } else {
        format!("best fit for the task (score {:.2})", cands[best].score)
    };
    (Some(best), why, skipped)
}

pub struct Choice {
    pub entry: Entry,
    pub why: String,
    pub skipped: Vec<(Entry, String)>,
}

/// Choose the model for the next call in this scope.
pub fn choose(ctx: &Ctx, scope: &Scope, est: u64, tried: &HashSet<String>, sticky: Option<&str>) -> (Option<Choice>, Vec<(Entry, String)>) {
    choose_among(ctx, scope, pool(ctx, scope), est, tried, sticky)
}
/// `choose` for a call with images attached in chat: models that see images first, then the ones that may, then the
/// rest (which get the text alone; the chat says so).
fn choose_for(ctx: &Ctx, scope: &Scope, input: &CompletionInput, est: u64, tried: &HashSet<String>, sticky: Option<&str>) -> (Option<Choice>, Vec<(Entry, String)>) {
    let all = pool(ctx, scope);
    if crate::llm::has_images(input) {
        let sees: Vec<Option<bool>> = all.iter().map(|e| crate::models::sees_images(ctx, &e.model.id)).collect();
        for ok in [&[Some(true)][..], &[Some(true), None][..]] {
            let tier: Vec<Entry> = all.iter().zip(&sees).filter(|(_, s)| ok.contains(s)).map(|(e, _)| e.clone()).collect();
            if tier.is_empty() || tier.len() == all.len() {
                continue;
            }
            let (c, skipped) = choose_among(ctx, scope, tier, est, tried, sticky);
            if c.is_some() {
                return (c, skipped);
            }
        }
    }
    choose_among(ctx, scope, all, est, tried, sticky)
}
fn choose_among(ctx: &Ctx, scope: &Scope, entries: Vec<Entry>, est: u64, tried: &HashSet<String>, sticky: Option<&str>) -> (Option<Choice>, Vec<(Entry, String)>) {
    let cands: Vec<Cand> = entries.iter().map(|e| Cand { id: e.model.id.clone(), score: e.score, limits: e.limits.clone(), usage: e.usage.clone() }).collect();
    let (i, why, skipped) = pick_with(&cands, est, now_ms(), tried, sticky, scope.prefer.as_deref(), !ctx.cfg.stub_llm);
    let skipped: Vec<(Entry, String)> = skipped.into_iter().map(|(j, w)| (entries[j].clone(), w)).collect();
    (i.map(|i| Choice { entry: entries[i].clone(), why, skipped: skipped.clone() }), skipped)
}

/// The router runs a call only when it has at least one usable model for it (otherwise today's behaviour applies).
pub fn applies(ctx: &Ctx, scope: &Scope) -> bool {
    on(ctx) && !pool(ctx, scope).is_empty()
}

/// In router mode, what an agent or a routing preview really gets: marked as KOY AI Router's, and where the profile
/// alone finds no model (a missing key, say) but the pool can run it, KOY AI Router's pick with no warning. Unchanged in
/// manual mode or when the pool is empty (then the warning is real).
pub fn resolution(ctx: &Ctx, scope: &Scope, base: ProfileResolution) -> ProfileResolution {
    if !on(ctx) {
        return base;
    }
    let entries = pool(ctx, scope);
    if entries.is_empty() {
        return base;
    }
    if base.model_id.is_some() && base.warning.is_none() {
        return ProfileResolution { via: Some(ROUTER.into()), ..base };
    }
    let (c, _) = choose(ctx, scope, DEFAULT_OUTPUT, &HashSet::new(), None);
    let (id, name, provider, why) = match &c {
        Some(c) => (c.entry.model.id.clone(), c.entry.model.name.clone(), c.entry.provider_name.clone(), c.why.clone()),
        // Everything is paused or near a limit right now: it still runs (it waits), on the best model.
        None => (entries[0].model.id.clone(), entries[0].model.name.clone(), entries[0].provider_name.clone(), "every model is paused or near its limit right now; KOY waits for one".into()),
    };
    ProfileResolution {
        model_id: Some(id),
        model_name: Some(name.clone()),
        provider_name: Some(provider),
        warning: None,
        reason: Some(match &c {
            Some(c) => format!("{LABEL}: {}. It switches models before one reaches its limits.", hint(ctx, scope, &c.entry, &c.why, None)),
            None => format!("{LABEL}: {name} — {why}. It switches models before one reaches its limits."),
        }),
        via: Some(ROUTER.into()),
        ..base
    }
}

/// What an agent's (or the chat's) next run will use, for the status line: green `active`, amber `switched` /
/// `resting` (a passing problem the router already works around), grey `noModel` / `orgOnly` / `claudeCode`
/// (disconnected: the user must act). Never "key missing" for a model that is only at its limit or resting.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum AgentRoute {
    #[serde(rename_all = "camelCase")]
    Active {
        model_id: String,
        label: String,
        /// Why the router picks it, in one line (`hint`).
        #[serde(skip_serializing_if = "Option::is_none")]
        why: Option<String>,
    },
    /// "Choose models myself": the model the profile picks.
    #[serde(rename_all = "camelCase")]
    Manual { model_id: String, label: String },
    /// Its own model is resting or near its limit, so another one takes over.
    #[serde(rename_all = "camelCase")]
    Switched { from: String, to: String, why: String, until: Option<i64> },
    /// Every model it could use is resting or near its limit; `until` = the first one back. `model` is set in manual mode.
    #[serde(rename_all = "camelCase")]
    Resting { until: Option<i64>, model: Option<String> },
    /// Nothing can run it: add an AI key.
    NoModel,
    /// It runs only on an organization's model (a pinned or policy-limited agent) that isn't available: sign in.
    OrgOnly,
    /// Its only way to run is Claude Code, which isn't ready.
    #[serde(rename_all = "camelCase")]
    ClaudeCode { message: String },
}

/// About what an ordinary run needs, for the status line (a real call checks its own size).
const CARD_NEED: u64 = 12_000;

/// The route for one scope. `base` is the profile's resolution (its model is the agent's own).
pub fn agent_route(ctx: &Ctx, scope: &Scope, base: &ProfileResolution) -> AgentRoute {
    let now = now_ms();
    let g = ctx.global.read(|g| g.clone());
    let name = |id: &str| g.models.iter().find(|m| m.id == id).map(|m| m.name.clone()).unwrap_or_else(|| id.to_string());
    let disconnected = || {
        let org = base.candidates.iter().flatten().any(|c| c.note.contains("policy doesn't allow"))
            || base.model_id.as_deref().or(scope.task.model_id.as_deref()).is_some_and(|m| g.models.iter().any(|x| x.id == m && x.provider_id.starts_with(crate::models::SHARED_PREFIX)));
        if org {
            return AgentRoute::OrgOnly;
        }
        let cc = g.providers.iter().find(|p| p.kind_type == crate::claude_code::PROVIDER);
        let others = g.models.iter().any(|m| m.active && g.providers.iter().any(|p| p.id == m.provider_id && p.kind_type != crate::claude_code::PROVIDER));
        if let (Some(_), false) = (cc, others) {
            if !ctx.cfg.stub_llm && !crate::claude_code::usable() {
                return AgentRoute::ClaudeCode { message: crate::claude_code::cached().map(|s| s.message).unwrap_or_default() };
            }
        }
        AgentRoute::NoModel
    };
    if !on(ctx) {
        let Some(m) = base.model_id.clone() else { return disconnected() };
        let u = g.router_usage.as_ref().and_then(|u| u.get(&m).cloned()).unwrap_or_default();
        if u.paused(now).is_some() {
            return AgentRoute::Resting { until: Some(u.paused_until), model: Some(name(&m)) };
        }
        return AgentRoute::Manual { label: name(&m), model_id: m };
    }
    let entries = pool(ctx, scope);
    if entries.is_empty() {
        return disconnected();
    }
    let mine = scope.prefer.clone().or_else(|| base.model_id.clone());
    let sc = Scope { prefer: mine.clone(), ..scope.clone() };
    let (c, _) = choose(ctx, &sc, CARD_NEED, &HashSet::new(), None);
    let Some(c) = c else {
        let until = entries.iter().filter_map(|e| e.usage.paused(now).map(|_| e.usage.paused_until)).min();
        return AgentRoute::Resting { until, model: None };
    };
    let to = c.entry.model.id.clone();
    if let Some(m) = mine.filter(|m| *m != to) {
        if let Some(e) = entries.iter().find(|e| e.model.id == m) {
            let until = e.usage.paused(now).map(|_| e.usage.paused_until);
            return AgentRoute::Switched { from: e.model.name.clone(), to: c.entry.model.name.clone(), why: if until.is_some() { "resting".into() } else { "limit".into() }, until };
        }
    }
    AgentRoute::Active { label: c.entry.model.name.clone(), model_id: to, why: Some(hint(ctx, scope, &c.entry, &c.why, None)) }
}

// ───────────────────────────── hints ─────────────────────────────

/// Why the router picked a model, in one line for the user, e.g. "Picked qwen2.5-coder:7b: simple task, local model
/// ready, privacy mode on". `why` is `pick`'s reason; `after` the model it moved on from, when the first one failed.
pub fn hint(ctx: &Ctx, scope: &Scope, e: &Entry, why: &str, after: Option<&str>) -> String {
    let mut parts: Vec<String> = vec![];
    if scope.task.goal.as_deref().is_some_and(|g| !g.trim().is_empty()) {
        parts.push(format!("{} task", crate::routing::complexity(&scope.task)));
    }
    if let Some(from) = after {
        parts.push(format!("{from} didn't answer"));
    }
    if why.starts_with("its own model") {
        parts.push(match &scope.task.role_name {
            Some(r) => format!("the {r}'s own model"),
            None => "the agent's own model".into(),
        });
    } else if why.starts_with("still the best fit") {
        parts.push("kept from earlier in this chat".into());
    } else if why.starts_with("within 5%") {
        parts.push("as good a fit as the best, with more of its limit left".into());
    } else if why.starts_with("best fit") {
        parts.push("best fit of your models".into());
    }
    let local = crate::privacy::stays_local(&ctx.global.read(|g| g.providers.iter().find(|p| p.id == e.model.provider_id).cloned()).unwrap_or_default());
    if local {
        parts.push("local model ready".into());
    } else if e.model.provider_id.starts_with(crate::models::SHARED_PREFIX) {
        parts.push(format!("on {}", e.provider_name));
    } else {
        parts.push(format!("cloud model ({})", e.provider_name));
    }
    if crate::privacy::on(ctx) {
        parts.push("privacy mode on".into());
    } else if scope.profile == "private-local" {
        parts.push("Private / local profile".into());
    }
    format!("Picked {}: {}", e.model.name, parts.join(", "))
}

// ───────────────────────────── calls ─────────────────────────────

/// What to send: the full conversation, and the compact handoff the next model gets on a switch (or when the full
/// conversation fits no model).
#[derive(Debug, Clone, Default)]
pub struct Request {
    pub full: CompletionInput,
    pub handoff: Option<CompletionInput>,
    /// The model the conversation is on: kept while it is still eligible and within 5 % of the best.
    pub current: Option<String>,
    /// How long a call may wait for a model to free up when all are resting or near a limit (0: the default, 65 s;
    /// chat replies use 20 s).
    pub max_wait_ms: u64,
}

#[derive(Debug, Clone, Default)]
pub struct Routed {
    pub model_id: String,
    pub completion: Completion,
    /// One entry per switch: { from, to, reason }.
    pub switches: Vec<Value>,
    /// Afliz AI Router (auto) answered: the model it chose and why (`X-Afliz-Route`), when it said.
    pub route: Option<crate::afliz_auto::Route>,
    /// Why KOY AI Router picked the model that answered, in one line for the user (`hint`).
    pub hint: String,
}

fn record(ctx: &Ctx, model_id: &str, tokens: u64, h: Option<RateHeaders>) {
    let now = now_ms();
    with_usage(ctx, model_id, |u| {
        u.add(now, tokens);
        if h.is_some() {
            u.headers = h;
        }
    });
}

fn names(ctx: &Ctx, id: &str) -> String {
    ctx.global.read(|g| g.models.iter().find(|m| m.id == id).map(|m| m.name.clone())).unwrap_or_else(|| id.to_string())
}

fn none_left(ctx: &Ctx, skipped: &[(Entry, String)]) -> CallError {
    if skipped.is_empty() {
        return CallError::Http(crate::models::no_active_model(ctx));
    }
    CallError::Provider(format!("{LABEL}: no model can take this call now — {}", skipped.iter().take(5).map(|(e, w)| format!("{}: {w}", e.model.name)).collect::<Vec<_>>().join("; ")))
}

enum Out<'a> {
    /// Not streamed; `chat` offers the call to the test hook for chat replies first.
    Run { chat: bool },
    Stream { on_delta: &'a mut (dyn FnMut(&str) + Send), cancel: &'a CancellationToken },
}

async fn route(ctx: &Ctx, scope: &Scope, req: &Request, on_model: &mut (dyn FnMut(&str) + Send), mut out: Out<'_>, meta: &EventMeta) -> Result<Routed, CallError> {
    let mut tried: HashSet<String> = HashSet::new();
    let mut switches: Vec<Value> = vec![];
    let mut errors: Vec<String> = vec![];
    let mut current = req.current.clone();
    let mut reason_from_error: Option<String> = None;
    let mut waited = 0u64;
    loop {
        let full_est = estimate(&req.full);
        let (mut choice, mut skipped) = choose_for(ctx, scope, &req.full, full_est, &tried, current.as_deref());
        let mut compact = false;
        if choice.is_none() {
            if let Some(h) = &req.handoff {
                // The whole conversation fits no model: the handoff (summary + latest turns) may.
                let (c, s) = choose_for(ctx, scope, h, estimate(h), &tried, current.as_deref());
                choice = c;
                skipped = s;
                compact = true;
            }
        }
        let Some(choice) = choice else {
            // Every model left is only paused or near a limit: wait for one to free up, if one will within the budget.
            let budget = if req.max_wait_ms > 0 { req.max_wait_ms } else { 65_000 };
            let now = now_ms();
            let soonest = skipped
                .iter()
                .map(|(e, w)| match e.usage.paused(now) {
                    Some(ms) => ms as u64,
                    None if w.contains("context window") || w.contains("per day") => u64::MAX,
                    None => 60_000, // a per-minute window slides within a minute
                })
                .min()
                .unwrap_or(u64::MAX);
            let cancelled = matches!(&out, Out::Stream { cancel, .. } if cancel.is_cancelled());
            if soonest <= budget.saturating_sub(waited) && !cancelled {
                if waited == 0 {
                    ctx.bus.emit("router.waiting", json!({ "reason": skipped.iter().take(3).map(|(e, w)| format!("{}: {w}", e.model.name)).collect::<Vec<_>>().join("; ") }), meta);
                }
                tokio::time::sleep(std::time::Duration::from_millis(2000)).await;
                waited += 2000;
                continue;
            }
            if tried.is_empty() {
                return Err(none_left(ctx, &skipped));
            }
            break;
        };
        let id = choice.entry.model.id.clone();
        let switching = current.as_deref().is_some_and(|c| c != id);
        if switching {
            let from = current.clone().unwrap_or_default();
            let reason = reason_from_error.take().or_else(|| skipped.iter().find(|(e, _)| e.model.id == from).map(|(_, w)| w.clone())).unwrap_or_else(|| choice.why.clone());
            let ev = json!({ "from": from, "fromName": names(ctx, &from), "to": id, "toName": choice.entry.model.name, "reason": reason, "handoff": req.handoff.is_some() });
            ctx.bus.emit("router.switched", ev.clone(), meta);
            switches.push(ev);
        }
        let input = if (switching || compact) && req.handoff.is_some() { req.handoff.as_ref().unwrap() } else { &req.full };
        let est = estimate(input);
        tried.insert(id.clone());
        on_model(&id);
        let local = choice.entry.model.kind == "local";
        // In router mode a model gets 60 s to start answering (a local model still loading gets its usual time).
        let first = std::time::Duration::from_millis(if local { crate::llm::LOCAL_TIMEOUT.as_millis() as u64 } else { FIRST_ANSWER_MS });
        let started = AtomicBool::new(false);
        let timeout = || CallError::Provider(format!("{} did not start answering within {} s (timeout)", choice.entry.model.name, first.as_secs()));
        // Afliz AI Router (auto) chooses its own model: it is told the task's class, profile and privacy instead.
        let auto = crate::afliz_auto::is_auto(&choice.entry.model);
        let ((r, route), h) = match &mut out {
            Out::Run { chat } => {
                let chat = *chat;
                // Not streamed: the answer starts when it arrives, so it also gets time for the output it may write.
                let budget = first + std::time::Duration::from_millis(input.max_tokens.map(u64::from).unwrap_or(DEFAULT_OUTPUT) * 40);
                let hints = auto.then(|| crate::afliz_auto::Hints::of(scope, Some(budget.as_millis() as u64)));
                crate::llm::with_rate_sink(crate::afliz_auto::with_hints(hints, async {
                    let call = async {
                        if chat {
                            if let Some(r) = crate::models::chat_hook(&id, input).await {
                                return r;
                            }
                        }
                        crate::models::run_once(ctx, &id, input, meta).await
                    };
                    match tokio::time::timeout(budget, call).await {
                        Ok(r) => r,
                        Err(_) => Err(timeout()),
                    }
                }))
                .await
            }
            Out::Stream { on_delta, cancel } => {
                let call_cancel = cancel.child_token();
                let mut d = |t: &str| {
                    started.store(true, Relaxed);
                    on_delta(t);
                };
                let fut = crate::models::stream(ctx, &id, input, &mut d, &call_cancel, meta);
                let watchdog = async {
                    tokio::time::sleep(first).await;
                    if started.load(Relaxed) {
                        std::future::pending::<()>().await;
                    }
                };
                let hints = auto.then(|| crate::afliz_auto::Hints::of(scope, None));
                crate::llm::with_rate_sink(crate::afliz_auto::with_hints(hints, async {
                    tokio::select! {
                        r = fut => r,
                        _ = watchdog => { call_cancel.cancel(); Err(timeout()) }
                    }
                }))
                .await
            }
        };
        match r {
            Ok(c) => {
                // Real counts when the provider reports them; else what was sent plus what came back (not the budget).
                let used = if c.input_tokens + c.output_tokens > 0 { c.input_tokens + c.output_tokens } else { est - input.max_tokens.map(u64::from).unwrap_or(DEFAULT_OUTPUT) + (c.text.chars().count() as u64).div_ceil(4) };
                record(ctx, &id, used, h);
                let after = switches.last().and_then(|s| s["fromName"].as_str()).map(str::to_string);
                let hint = hint(ctx, scope, &choice.entry, &choice.why, after.as_deref());
                return Ok(Routed { model_id: id, completion: c, switches, route, hint });
            }
            Err(e) => {
                record(ctx, &id, 0, h.clone());
                let cancelled = matches!(&out, Out::Stream { cancel, .. } if cancel.is_cancelled());
                if cancelled || started.load(Relaxed) {
                    return Err(e);
                }
                if let CallError::Http(x) = &e {
                    if x.code == "NO_ACTIVE_MODEL" || x.code == crate::privacy::CODE {
                        return Err(e);
                    }
                }
                let msg = e.message();
                if pausable(&msg) {
                    // Afliz AI Router's allowance used up: it rests until the allowance comes back, so nothing waits on it
                    let limit = (choice.entry.model.provider_id == crate::account::ROUTER_PROVIDER).then(crate::account::router_limit).flatten();
                    let ms = match limit {
                        Some((_, until)) => (until - now_ms()).max(1000),
                        None => pause_for(h.as_ref(), now_ms()),
                    };
                    pause(ctx, &id, ms, &msg);
                    ctx.bus.emit("router.paused", json!({ "modelId": id, "ms": ms, "reason": crate::util::take(&msg, 200) }), meta);
                }
                ctx.bus.emit("chat.modelRotated", json!({ "from": id, "reason": msg }), meta);
                errors.push(format!("{}: {}", choice.entry.model.name, msg));
                reason_from_error = Some(msg);
                current = Some(id);
            }
        }
    }
    Err(CallError::Provider(format!("Every model failed — {}", errors.join("; "))))
}

/// One routed call, not streamed (the agent runner, Auto callers).
pub async fn complete(ctx: &Ctx, scope: &Scope, req: &Request, meta: &EventMeta) -> Result<Routed, CallError> {
    route(ctx, scope, req, &mut |_| {}, Out::Run { chat: false }, meta).await
}
/// A chat reply, not streamed.
pub async fn complete_chat(ctx: &Ctx, scope: &Scope, req: &Request, meta: &EventMeta) -> Result<Routed, CallError> {
    route(ctx, scope, req, &mut |_| {}, Out::Run { chat: true }, meta).await
}

/// One routed call, streamed: `on_model` hears each model as it is tried.
pub async fn stream(ctx: &Ctx, scope: &Scope, req: &Request, on_delta: &mut (dyn FnMut(&str) + Send), on_model: &mut (dyn FnMut(&str) + Send), cancel: &CancellationToken, meta: &EventMeta) -> Result<Routed, CallError> {
    route(ctx, scope, req, on_model, Out::Stream { on_delta, cancel }, meta).await
}

/// Auto callers (`models::complete_auto`, `stream_auto`) in router mode: same shape as before.
pub async fn complete_auto(ctx: &Ctx, input: &CompletionInput, meta: &EventMeta) -> Result<LlmResult, CallError> {
    let req = Request { full: input.clone(), ..Default::default() };
    match complete(ctx, &Scope::general(), &req, meta).await {
        Ok(r) => Ok(LlmResult { model_id: r.model_id, stub: ctx.cfg.stub_llm, text: r.completion.text, images_dropped: r.completion.images_dropped }),
        Err(CallError::Provider(m)) => Ok(LlmResult { model_id: String::new(), stub: true, text: format!("[{m}]"), images_dropped: false }),
        Err(e) => Err(e),
    }
}

// ───────────────────────────── handoff ─────────────────────────────

/// The work in progress a model hands over: the pending plan, short notes on tool results, the files touched.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct Work {
    pub plan: Vec<String>,
    pub notes: Vec<String>,
    pub files: Vec<String>,
}

/// Drop what only made sense to the previous provider: reasoning blocks, router labels, CLI wrappers.
pub fn strip_provider_specific(text: &str) -> String {
    let t = crate::re!(r"(?s)<(think|thinking|reasoning)>.*?</(think|thinking|reasoning)>").replace_all(text, "");
    let t = crate::re!(r"(?s)</?(instructions|conversation|assistant|user)>").replace_all(&t, "");
    let t = crate::re!(r"(?m)^_?via (KOY|Afliz) AI Router · [^\n]*_?\s*$").replace_all(&t, "");
    let t = crate::re!(r"(?m)^\[Every model failed[^\n]*\]\s*$").replace_all(&t, "");
    crate::re!(r"\n{3,}").replace_all(t.trim(), "\n\n").to_string()
}

/// The compact input the next model gets: the system prompt, the summary of older turns, the work in progress, and the
/// latest `keep` turns word for word (the first turn stays when `pin_first`, e.g. an agent's brief).
pub fn handoff_input(system: Option<&str>, summary: Option<&str>, turns: &[ChatTurn], work: &Work, keep: usize, pin_first: bool, json: bool, max_tokens: Option<u32>) -> CompletionInput {
    let mut sys = system.unwrap_or("").to_string();
    let mut parts = vec!["HANDOFF: another model worked on this before you. Continue from where it stopped; don't start over.".to_string()];
    if let Some(s) = summary.filter(|s| !s.trim().is_empty()) {
        parts.push(format!("SUMMARY OF EARLIER TURNS\n{}", strip_provider_specific(s)));
    }
    let mut wip = vec![];
    if !work.plan.is_empty() {
        wip.push(format!("Pending plan:\n{}", work.plan.iter().map(|p| format!("- {p}")).collect::<Vec<_>>().join("\n")));
    }
    if !work.notes.is_empty() {
        wip.push(format!("Tool results so far:\n{}", work.notes.iter().map(|p| format!("- {}", crate::util::take(p, 200))).collect::<Vec<_>>().join("\n")));
    }
    if !work.files.is_empty() {
        wip.push(format!("Files touched: {}", work.files.join(", ")));
    }
    if !wip.is_empty() {
        parts.push(format!("WORK IN PROGRESS\n{}", wip.join("\n")));
    }
    if !sys.is_empty() {
        sys.push_str("\n\n");
    }
    sys.push_str(&parts.join("\n\n"));
    let mut msgs: Vec<ChatTurn> = vec![];
    let (head, rest) = if pin_first && !turns.is_empty() { (Some(&turns[0]), &turns[1..]) } else { (None, turns) };
    let mut tail: Vec<ChatTurn> = rest[rest.len().saturating_sub(keep)..].iter().map(|t| ChatTurn { role: t.role.clone(), content: strip_provider_specific(&t.content), images: t.images.clone() }).collect();
    if head.is_none() {
        while tail.first().is_some_and(|t| t.role != "user") {
            tail.remove(0);
        }
    }
    if let Some(h) = head {
        msgs.push(ChatTurn { role: h.role.clone(), content: strip_provider_specific(&h.content), images: h.images.clone() });
    }
    msgs.extend(tail);
    if msgs.is_empty() {
        msgs.push(ChatTurn::user("Continue."));
    }
    CompletionInput { system: Some(sys), messages: msgs, json, max_tokens }
}

/// A summary without a model (when none is free): the start of each turn.
pub fn plain_summary(previous: Option<&str>, turns: &[ChatTurn]) -> String {
    let mut s: Vec<String> = previous.filter(|p| !p.is_empty()).map(|p| vec![p.to_string()]).unwrap_or_default();
    s.extend(turns.iter().map(|t| format!("{}: {}", t.role, crate::util::take(strip_provider_specific(&t.content).replace('\n', " ").trim(), 240))));
    s.join("\n")
}

/// What the summarizing model is asked: the summary so far and the turns to fold into it.
fn summary_input(previous: Option<&str>, turns: &[ChatTurn]) -> CompletionInput {
    let text = plain_summary(None, turns);
    CompletionInput {
        system: Some("You keep a running summary of a conversation between a user and an AI assistant, for another model that will take over. Keep decisions, requirements, file names, open questions and what is left to do. Plain text, at most 300 words. Reply with the summary only.".into()),
        messages: vec![ChatTurn::user(format!("{}EARLIER TURNS\n{}", previous.filter(|p| !p.is_empty()).map(|p| format!("SUMMARY SO FAR\n{p}\n\n")).unwrap_or_default(), crate::util::take(&text, 24_000)))],
        json: false,
        max_tokens: Some(600),
    }
}

/// The context window KOY plans with for a model, or for Auto (`None`) the smallest among the models Auto may use.
pub fn window_of(ctx: &Ctx, model_id: Option<&str>) -> u64 {
    let g = ctx.global.read(|g| g.clone());
    let of = |m: &Model| g.providers.iter().find(|p| p.id == m.provider_id).map(|p| limits_for(&limits_key(p), m.remote()).context_window).filter(|w| *w > 0);
    match model_id {
        Some(id) => g.models.iter().find(|m| m.id == id).and_then(of).unwrap_or(32_768),
        None => crate::models::auto_candidates(ctx).iter().filter_map(of).min().unwrap_or(16_384),
    }
}

/// "Choose models myself": fold `turns` into the running summary with the model the chat itself uses (`None`: Auto),
/// never another one, since the person chose where this conversation goes. Falls back to a plain summary.
pub async fn summarize_on(ctx: &Ctx, model_id: Option<&str>, previous: Option<&str>, turns: &[ChatTurn], meta: &EventMeta) -> String {
    if turns.is_empty() {
        return previous.unwrap_or("").to_string();
    }
    let input = summary_input(previous, turns);
    if estimate(&input) as f64 <= window_of(ctx, model_id) as f64 * CONTEXT_SHARE {
        let r = match model_id {
            Some(id) => crate::models::complete(ctx, id, &input, meta).await,
            None => crate::models::complete_auto(ctx, &input, meta).await,
        };
        if let Ok(r) = r {
            if !r.text.trim().is_empty() && !r.text.trim_start().starts_with('[') {
                ctx.bus.emit("router.summarized", json!({ "modelId": r.model_id, "turns": turns.len(), "mode": "manual" }), meta);
                return strip_provider_specific(r.text.trim());
            }
        }
    }
    plain_summary(previous, turns)
}

/// Fold `turns` into the running summary, written by the cheapest model in the pool (local first). Falls back to a
/// plain summary when no model can take it.
pub async fn summarize(ctx: &Ctx, scope: &Scope, previous: Option<&str>, turns: &[ChatTurn], meta: &EventMeta) -> String {
    if turns.is_empty() {
        return previous.unwrap_or("").to_string();
    }
    let input = summary_input(previous, turns);
    let est = estimate(&input);
    let now = now_ms();
    let mut entries = pool(ctx, scope);
    // Cheapest first: local models cost nothing.
    entries.sort_by(|a, b| (a.model.kind != "local").cmp(&(b.model.kind != "local")).then(a.cost.partial_cmp(&b.cost).unwrap_or(std::cmp::Ordering::Equal)));
    let cand = entries.into_iter().find(|e| e.usage.paused(now).is_none() && est as f64 <= e.limits.context_window as f64 * CONTEXT_SHARE && left(&e.limits, &e.usage, now, 1.0, est as f64).0 >= KEEP_LEFT);
    if let Some(e) = cand {
        let (r, h) = crate::llm::with_rate_sink(crate::models::run_once(ctx, &e.model.id, &input, meta)).await;
        match r {
            Ok(c) if !c.text.trim().is_empty() && !c.text.trim_start().starts_with('[') => {
                record(ctx, &e.model.id, (c.input_tokens + c.output_tokens).max(est), h);
                ctx.bus.emit("router.summarized", json!({ "modelId": e.model.id, "turns": turns.len() }), meta);
                return strip_provider_specific(c.text.trim());
            }
            Ok(_) => record(ctx, &e.model.id, est, h),
            Err(err) => {
                record(ctx, &e.model.id, 0, h.clone());
                if pausable(&err.message()) {
                    pause(ctx, &e.model.id, pause_for(h.as_ref(), now_ms()), &err.message());
                }
            }
        }
    }
    plain_summary(previous, turns)
}

// ───────────────────────────── status ─────────────────────────────

/// GET /routing/app-router: the mode, every model in the pool with how much of its limit is left, and the next pick.
pub fn status(ctx: &Ctx, scope: &Scope) -> Value {
    let now = now_ms();
    let entries = pool(ctx, scope);
    let (choice, _) = choose(ctx, scope, DEFAULT_OUTPUT, &HashSet::new(), None);
    let models: Vec<Value> = entries
        .iter()
        .map(|e| {
            let (share, which) = left(&e.limits, &e.usage, now, 0.0, 0.0);
            let mut u = e.usage.clone();
            u.prune(now);
            json!({
                "modelId": e.model.id, "name": e.model.name, "provider": e.provider_name, "kind": e.model.kind,
                "left": (share.clamp(0.0, 1.0) * 100.0).round() / 100.0, "tightest": if which.is_empty() { Value::Null } else { json!(which) },
                "pausedFor": u.paused(now).map(|ms| (ms as f64 / 1000.0).ceil() as i64), "pauseReason": if u.paused(now).is_some() { json!(u.pause_reason) } else { Value::Null },
                "limits": e.limits, "used": { "minuteRequests": u.minute.len(), "minuteTokens": u.minute.iter().map(|x| x.1).sum::<u64>(), "dayRequests": u.day_requests, "dayTokens": u.day_tokens },
                "score": (e.score * 100.0).round() / 100.0,
            })
        })
        .collect();
    json!({
        "mode": if on(ctx) { ROUTER } else { MANUAL },
        "label": LABEL,
        "models": models,
        "next": choice.map(|c| json!({ "modelId": c.entry.model.id, "name": c.entry.model.name, "reason": c.why })),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cand(id: &str, score: f64, l: Limits) -> Cand {
        Cand { id: id.into(), score, limits: l, usage: ModelUsage::default() }
    }
    fn lim(cw: u64, rpm: Option<u64>) -> Limits {
        Limits { context_window: cw, rpm, ..Default::default() }
    }
    const NOW: i64 = 1_800_000_000_000;

    #[test]
    fn limits_table_matches_provider_and_model() {
        let g = limits_for("groq", "openai/gpt-oss-120b");
        assert_eq!((g.rpm, g.tpd), (Some(30), Some(200_000)));
        assert!(g.verified.contains(&"rpm".to_string()) && g.verified.contains(&"tpd".to_string()));
        assert_eq!(limits_for("google", "gemini-3.5-flash-lite").rpm, Some(15));
        assert_eq!(limits_for("google", "gemini-3.8-flash").rpm, Some(10));
        assert_eq!(limits_for("ollama", "qwen2.5-coder:7b").rpm, None);
        assert_eq!(limits_for("something-new", "x").context_window, 32_768);
    }

    #[test]
    fn picks_the_best_eligible_model() {
        let c = vec![cand("big", 9.0, lim(200_000, Some(50))), cand("small", 6.0, lim(8_192, None))];
        let (i, why, _) = pick(&c, 1000, NOW, &HashSet::new(), None);
        assert_eq!(i, Some(0));
        assert!(why.contains("best fit"));
        // Too big for 80% of the small window: only the big model is eligible.
        let c = vec![cand("small", 9.0, lim(8_192, None)), cand("big", 6.0, lim(200_000, None))];
        let (i, _, skipped) = pick(&c, 7_000, NOW, &HashSet::new(), None);
        assert_eq!(i, Some(1));
        assert!(skipped[0].1.contains("80% of its context window is 6553"), "{skipped:?}");
    }

    #[test]
    fn switches_before_a_limit_is_hit() {
        let mut busy = cand("busy", 9.0, lim(200_000, Some(10)));
        for k in 0..8 {
            busy.usage.add(NOW - 1000 * k, 10);
        }
        // 8 of 10 used: one more leaves 10 % < 15 % → not eligible, though nothing has failed yet.
        let c = vec![busy.clone(), cand("spare", 8.0, lim(200_000, Some(10)))];
        let (i, _, skipped) = pick(&c, 100, NOW, &HashSet::new(), Some("busy"));
        assert_eq!(i, Some(1));
        assert!(skipped[0].1.contains("requests per minute"));
        // A minute later the window has slid: the best model is back.
        let (i, _, _) = pick(&c, 100, NOW + 61_000, &HashSet::new(), Some("busy"));
        assert_eq!(i, Some(0));
    }

    #[test]
    fn spreads_work_within_five_percent_and_keeps_a_conversation_on_its_model() {
        let mut a = cand("a", 9.0, lim(200_000, Some(100)));
        for k in 0..30 {
            a.usage.add(NOW - k, 10);
        }
        let b = cand("b", 8.7, lim(200_000, Some(100))); // within 5 % of 9.0, untouched
        let far = cand("far", 7.0, lim(200_000, Some(100)));
        let c = vec![a, b, far];
        let (i, why, _) = pick(&c, 100, NOW, &HashSet::new(), None);
        assert_eq!(c[i.unwrap()].id, "b");
        assert!(why.contains("within 5%"));
        // A conversation already on "a" stays there while it is still eligible and within 5 %.
        assert_eq!(pick(&c, 100, NOW, &HashSet::new(), Some("a")).0, Some(0));
        // ... but never moves to a model outside the band just because it was used before.
        assert_ne!(pick(&c, 100, NOW, &HashSet::new(), Some("far")).0, Some(2));
    }

    #[test]
    fn a_paused_model_is_skipped_until_its_pause_ends() {
        let mut a = cand("a", 9.0, lim(200_000, None));
        a.usage.paused_until = NOW + 30_000;
        a.usage.pause_reason = Some("Groq responded 429: rate limit".into());
        let c = vec![a, cand("b", 5.0, lim(200_000, None))];
        let (i, _, skipped) = pick(&c, 100, NOW, &HashSet::new(), None);
        assert_eq!(i, Some(1));
        assert!(skipped[0].1.starts_with("paused 30 s (Groq responded 429"));
        assert_eq!(pick(&c, 100, NOW + 30_001, &HashSet::new(), None).0, Some(0));
        // Nothing left: no pick.
        assert_eq!(pick(&c, 100, NOW, &HashSet::from(["b".to_string()]), None).0, None);
    }

    #[test]
    fn pause_length_follows_the_provider() {
        let h = parse_rate_headers([("retry-after", "17")], NOW).unwrap();
        assert_eq!(pause_for(Some(&h), NOW), 17_000);
        let h = parse_rate_headers([("x-ratelimit-limit-requests", "30"), ("x-ratelimit-remaining-requests", "0"), ("x-ratelimit-reset-requests", "2m")], NOW).unwrap();
        assert_eq!(pause_for(Some(&h), NOW), 120_000);
        assert_eq!(pause_for(None, NOW), PAUSE_MS);
        assert!(pausable("Groq responded 429: Rate limit reached") && pausable("Google responded 503: overloaded") && pausable("x did not start answering within 60 s (timeout)"));
        assert!(!pausable("OpenAI rejected the API key"));
    }

    #[test]
    fn reads_limit_headers() {
        let h = parse_rate_headers(
            [("X-RateLimit-Limit-Requests", "1000"), ("x-ratelimit-remaining-requests", "998"), ("x-ratelimit-reset-requests", "1m26.4s"), ("x-ratelimit-limit-tokens", "6000"), ("x-ratelimit-remaining-tokens", "5400"), ("x-ratelimit-reset-tokens", "6s")],
            NOW,
        )
        .unwrap();
        assert_eq!(h.requests, Some(HeaderWindow { limit: 1000.0, remaining: 998.0, reset_at: NOW + 86_400 }));
        assert_eq!(h.tokens, Some(HeaderWindow { limit: 6000.0, remaining: 5400.0, reset_at: NOW + 6000 }));
        // Anthropic: RFC 3339 resets; the tightest token window counts.
        let reset = chrono::DateTime::from_timestamp_millis(NOW + 30_000).unwrap().to_rfc3339();
        let h = parse_rate_headers(
            [
                ("anthropic-ratelimit-requests-limit", "50"), ("anthropic-ratelimit-requests-remaining", "49"), ("anthropic-ratelimit-requests-reset", reset.as_str()),
                ("anthropic-ratelimit-input-tokens-limit", "30000"), ("anthropic-ratelimit-input-tokens-remaining", "29000"), ("anthropic-ratelimit-input-tokens-reset", reset.as_str()),
                ("anthropic-ratelimit-output-tokens-limit", "8000"), ("anthropic-ratelimit-output-tokens-remaining", "1000"), ("anthropic-ratelimit-output-tokens-reset", reset.as_str()),
            ],
            NOW,
        )
        .unwrap();
        assert_eq!(h.requests.as_ref().map(|w| (w.remaining, w.reset_at)), Some((49.0, NOW + 30_000)));
        assert_eq!(h.tokens.as_ref().map(|w| w.limit), Some(8000.0));
        assert_eq!(parse_rate_headers([("retry-after-ms", "1500")], NOW).unwrap().retry_after_ms, Some(1500));
        assert_eq!(parse_rate_headers([("content-type", "application/json")], NOW), None);
        // Remaining limits from the provider make a model ineligible before its own table says so.
        let u = ModelUsage { headers: Some(RateHeaders { requests: Some(HeaderWindow { limit: 10.0, remaining: 2.0, reset_at: NOW + 5000 }), ..Default::default() }), ..Default::default() };
        let (after, which) = left(&lim(200_000, Some(1000)), &u, NOW, 1.0, 10.0);
        assert!((after - 0.1).abs() < 1e-9 && which == "requests (provider)");
        // ... until that window resets.
        assert_eq!(left(&lim(200_000, Some(1000)), &u, NOW + 6000, 1.0, 10.0).1, "requests per minute");
    }

    #[test]
    fn day_counts_reset_with_the_day() {
        let mut u = ModelUsage::default();
        u.add(NOW, 150_000);
        let l = Limits { context_window: 131_072, tpd: Some(200_000), ..Default::default() };
        assert!(left(&l, &u, NOW, 1.0, 30_000.0).0 < KEEP_LEFT);
        assert!(left(&l, &u, NOW + DAY_MS, 1.0, 30_000.0).0 > 0.8);
    }

    #[test]
    fn days_roll_over_at_midnight_in_vietnam() {
        // 2026-11-07 16:59:59 UTC is 23:59:59 in Ho Chi Minh City; a second later it is the 8th there (still the 7th in UTC).
        let before = 1_794_070_799_000_i64;
        assert_eq!(vn_day(before) + 1, vn_day(before + 1000));
        assert_eq!(before.div_euclid(DAY_MS), (before + 1000).div_euclid(DAY_MS));
        let mut u = ModelUsage::default();
        u.add(before, 150_000);
        let l = Limits { context_window: 131_072, tpd: Some(200_000), ..Default::default() };
        assert!(left(&l, &u, before, 1.0, 30_000.0).0 < KEEP_LEFT);
        assert!(left(&l, &u, before + 1000, 1.0, 30_000.0).0 > 0.8);
    }

    #[test]
    fn the_handoff_carries_summary_latest_turns_and_work() {
        let turns: Vec<ChatTurn> = (0..10).map(|i| if i % 2 == 0 { ChatTurn::user(format!("question {i}")) } else { ChatTurn::assistant(format!("<think>private chain</think>answer {i}")) }).collect();
        let work = Work { plan: vec!["implement: add the parser".into()], notes: vec!["read src/a.ts: 40 lines".into()], files: vec!["src/a.ts".into()] };
        let h = handoff_input(Some("You are KOY."), Some("The user wants a parser."), &turns, &work, 4, false, false, None);
        let sys = h.system.unwrap();
        assert!(sys.starts_with("You are KOY.") && sys.contains("SUMMARY OF EARLIER TURNS\nThe user wants a parser."));
        assert!(sys.contains("Pending plan:\n- implement: add the parser") && sys.contains("- read src/a.ts: 40 lines") && sys.contains("Files touched: src/a.ts"));
        // The latest turns word for word, starting with a user turn, provider-specific parts gone.
        assert_eq!(h.messages.first().unwrap().content, "question 6");
        assert_eq!(h.messages.len(), 4);
        assert_eq!(h.messages[1].content, "answer 7");
        // An agent's brief stays first.
        let h = handoff_input(None, None, &turns, &Work::default(), 2, true, true, Some(2000));
        assert_eq!((h.messages[0].content.as_str(), h.messages.len(), h.json, h.max_tokens), ("question 0", 3, true, Some(2000)));
        assert_eq!(strip_provider_specific("ok\n_via KOY AI Router · GPT-OSS 120B_\n<instructions>x</instructions>"), "ok\n\nx");
        assert!(plain_summary(Some("before"), &turns[..2]).starts_with("before\nuser: question 0\nassistant: answer 1"));
    }

    #[tokio::test]
    async fn the_pool_includes_afliz_ai_router_and_shared_models_and_drops_the_key_warning() {
        let dir = std::env::temp_dir().join(format!("koy-pool-{}", crate::util::rand_hex(6)));
        let ctx = crate::context::test_ctx(&dir);
        let j = json!({ "models": [
            { "name": "Afliz AI Router", "baseUrl": "https://relay.afliz.com/v1/koy", "apiKey": "router-token", "models": ["koy:default"], "orgId": "", "orgName": "Afliz", "via": "plan" },
            { "orgId": "7", "orgName": "Afliz", "name": "GLM", "baseUrl": "https://glm.afliz.com/v1", "apiKey": "sk-1", "models": ["glm-4.7-flash"] }
        ] });
        crate::models::apply_shared_models(&ctx, &crate::models::read_shared_models(&j));
        let p = pool(&ctx, &Scope::general());
        let afliz = p.iter().find(|e| e.model.provider_id == "shared-afliz-ai-router").expect("Afliz AI Router is in the pool");
        assert_eq!(afliz.limits.rpm, Some(20)); // its own row in the limits table
        assert!(p.iter().any(|e| e.model.provider_id == "shared-7-glm"));
        // Private / local: local models only, never the office LLM.
        assert!(pool(&ctx, &Scope { profile: "private-local".into(), ..Default::default() }).iter().all(|e| e.model.kind == "local"));
        // A resolution with a "missing key" warning becomes KOY AI Router's pick while the pool can run it.
        let base = ProfileResolution { warning: Some("No usable model — no Anthropic API key".into()), ..Default::default() };
        let r = resolution(&ctx, &Scope::general(), base.clone());
        assert_eq!((r.warning, r.via.as_deref()), (None, Some(ROUTER)));
        assert!(r.model_id.is_some() && r.reason.unwrap().starts_with("KOY AI Router: "));
        // Manual mode: unchanged.
        ctx.global.write(|g| g.settings.model_mode = Some(MANUAL.into()));
        assert!(resolution(&ctx, &Scope::general(), base).warning.is_some());
    }

    #[test]
    fn an_agent_keeps_its_own_model_while_it_has_room() {
        let mut own = cand("own", 6.0, lim(200_000, Some(10)));
        let c = vec![cand("best", 9.0, lim(200_000, Some(10))), own.clone()];
        let (i, why, _) = pick_with(&c, 100, NOW, &HashSet::new(), None, Some("own"), true);
        assert_eq!((i, why.as_str()), (Some(1), "its own model, with room left"));
        // Near its limit (under 15 % left after the call): it changes model, for that reason.
        for k in 0..8 {
            own.usage.add(NOW - k, 10);
        }
        let c = vec![cand("best", 9.0, lim(200_000, Some(10))), own];
        assert_eq!(pick_with(&c, 100, NOW, &HashSet::new(), None, Some("own"), true).0, Some(0));
    }

    #[tokio::test]
    async fn the_status_line_says_what_is_really_happening() {
        let dir = std::env::temp_dir().join(format!("koy-route-{}", crate::util::rand_hex(6)));
        let ctx = crate::context::test_ctx(&dir);
        let scope = Scope::general();
        let entries = pool(&ctx, &scope);
        assert!(entries.len() >= 2, "the sandbox has models");
        let (own, other) = (entries[0].model.id.clone(), entries[1].model.clone());
        let base = ProfileResolution { model_id: Some(own.clone()), ..Default::default() };
        let route = |b: &ProfileResolution| agent_route(&ctx, &Scope { prefer: b.model_id.clone(), ..scope.clone() }, b);
        assert!(matches!(route(&base), AgentRoute::Active { model_id, .. } if model_id == own));
        // Its own model rests after a 429: amber, another one takes over, and when it comes back — not "key missing".
        pause(&ctx, &own, 60_000, "429 rate limit");
        match route(&base) {
            AgentRoute::Switched { why, until, .. } => assert!(why == "resting" && until.is_some_and(|u| u > now_ms())),
            r => panic!("{r:?}"),
        }
        // Every model resting: amber "busy until" the first one back.
        for e in &entries {
            pause(&ctx, &e.model.id, if e.model.id == other.id { 30_000 } else { 90_000 }, "503 overloaded");
        }
        match route(&base) {
            AgentRoute::Resting { until: Some(u), model: None } => assert!(u - now_ms() <= 30_000),
            r => panic!("{r:?}"),
        }
        // "Choose models myself": its own model resting.
        ctx.global.write(|g| g.settings.model_mode = Some(MANUAL.into()));
        assert!(matches!(route(&base), AgentRoute::Resting { model: Some(_), .. }));
        ctx.global.write(|g| g.settings.model_mode = None);
        // Nothing to run on: grey, disconnected. Limited by policy to a model it can't reach: sign in.
        ctx.global.write(|g| g.models.iter_mut().for_each(|m| m.active = false));
        assert_eq!(route(&ProfileResolution::default()), AgentRoute::NoModel);
        let policy = ProfileResolution { candidates: Some(vec![Candidate { model_id: "x".into(), name: "x".into(), score: 0.0, note: "policy doesn't allow Implement".into(), eligible: false }]), ..Default::default() };
        assert_eq!(route(&policy), AgentRoute::OrgOnly);
        assert_eq!(serde_json::to_value(AgentRoute::NoModel).unwrap(), json!({ "state": "noModel" }));
    }

    #[tokio::test]
    async fn afliz_ai_router_is_sent_auto_with_the_tasks_hints_and_says_what_it_chose() {
        use axum::http::{HeaderMap, HeaderValue};
        use crate::afliz_auto::{stats_key, Route, MODEL_ID};
        // A stand-in for relay.afliz.com: it answers with the route it chose, "·" in Latin-1 as Node sends it.
        let seen: std::sync::Arc<parking_lot::Mutex<Vec<(HeaderMap, Value)>>> = Default::default();
        let s2 = seen.clone();
        let app = axum::Router::new().route(
            "/v1/koy/chat/completions",
            axum::routing::post(move |h: HeaderMap, axum::Json(b): axum::Json<Value>| {
                let s2 = s2.clone();
                async move {
                    let auto = b["model"] == "auto";
                    s2.lock().push((h, b));
                    let mut out = HeaderMap::new();
                    if auto {
                        out.insert("x-afliz-route", HeaderValue::from_bytes(b"complex \xb7 Afliz Pro \xb7 thinking medium \xb7 ~30 s").unwrap());
                    }
                    (out, axum::Json(json!({ "choices": [{ "message": { "role": "assistant", "content": "done" } }], "usage": { "prompt_tokens": 3, "completion_tokens": 40 } })))
                }
            }),
        );
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/v1/koy", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        let dir = std::env::temp_dir().join(format!("koy-auto-call-{}", crate::util::rand_hex(6)));
        let cfg = crate::config::load(crate::config::Overrides { data_dir: Some(dir.clone()), env: Some(crate::config::KoyEnv::Development), stub_llm: Some(false), port: Some(0), token: Some("t".into()), ollama_models_dir: Some(dir.join("ollama")), ..Default::default() }).unwrap();
        let ctx = crate::context::create(cfg, None).unwrap();
        let j = json!({ "models": [{ "name": "Afliz AI Router", "baseUrl": base, "apiKey": "router-token", "models": ["afliz-fast"], "orgId": "", "orgName": "Afliz" }] });
        crate::models::apply_shared_models(&ctx, &crate::models::read_shared_models(&j));
        let trust = WorkspaceTrust { secret_findings: vec![SecretFinding::default()], ..Default::default() };
        let scope = Scope { profile: "balanced".into(), task: TaskTraits { goal: Some("Refactor the auth module".into()), ..Default::default() }, trust: Some(trust), allow: Some(HashSet::from([MODEL_ID.to_string()])), ..Default::default() };
        let req = Request { full: CompletionInput { messages: vec![ChatTurn::user("Refactor the auth module")], ..Default::default() }, ..Default::default() };
        let r = complete(&ctx, &scope, &req, &EventMeta::default()).await.unwrap();
        assert_eq!((r.model_id.as_str(), r.completion.text.as_str()), (MODEL_ID, "done"));
        assert_eq!(r.route, Some(Route { task: "complex".into(), model: "Afliz Pro".into(), thinking: "medium".into(), seconds: Some(30) }));
        {
            let seen = seen.lock();
            let (h, b) = &seen[0];
            assert_eq!(b["model"], "auto");
            let hv = |k: &str| h.get(k).and_then(|v| v.to_str().ok()).map(str::to_string);
            assert_eq!((hv("x-koy-task"), hv("x-koy-profile"), hv("x-koy-private")), (Some("complex".into()), Some("balanced".into()), Some("1".into())));
            assert!(hv("x-koy-deadline-ms").is_some_and(|ms| ms.parse::<u64>().unwrap() >= FIRST_ANSWER_MS));
        }
        // its time counts for the class it ran as, and for the candidate as a whole
        let stats = ctx.global.read(|g| g.model_stats.clone().unwrap_or_default());
        assert_eq!((stats[MODEL_ID].calls, stats[&stats_key("complex")].calls, stats[&stats_key("complex")].out_tokens), (1.0, 1.0, 40.0));
        // a model the person pinned is sent as that model, without hints, and nothing is reported
        let (c, route) = crate::afliz_auto::with_hints(Some(crate::afliz_auto::Hints::of(&scope, None)), crate::models::run(&ctx, "afliz-fast", &req.full, &EventMeta::default())).await;
        assert_eq!((c.unwrap().text.as_str(), route), ("done", None));
        let seen = seen.lock();
        assert_eq!(seen[1].1["model"], "afliz-fast");
        assert!(seen[1].0.get("x-koy-task").is_none());
    }

    #[test]
    fn estimates_tokens() {
        let i = CompletionInput { system: Some("x".repeat(300)), messages: vec![ChatTurn::user("y".repeat(300))], max_tokens: Some(1000), json: false };
        assert_eq!(estimate(&i), 200 + 1000);
        assert_eq!(estimate(&CompletionInput::default()), DEFAULT_OUTPUT);
    }
}
