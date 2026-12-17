//! Usage analytics, with the user's consent (Settings → Privacy): which control was clicked (its label, never typed
//! text, file names, chat or code) and which view was opened — kept on this device for the Analytics agent, and sent to
//! Google Analytics 4. Released builds send them through KOY's usage service (the licence Worker's POST /usage), which
//! forwards them to the GA property linked to Firebase project koyide-6137b and keeps the API secret off this device.
//! A device set up with its own measurement ID and API secret sends to that property directly instead.

use crate::context::Ctx;
use crate::util::{now_iso, rand_hex};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClickEvent {
    pub ts: String,
    pub name: String,
    pub target: String,
    pub view: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Insight {
    pub id: String,
    pub text: String,
    pub at: String,
    pub source: String,
}

const MAX_EVENTS: usize = 20_000;
const GA_SECRET: &str = "analytics:ga-api-secret";
fn ga_url() -> String {
    std::env::var("KOY_GA_URL").unwrap_or_else(|_| "https://www.google-analytics.com/mp/collect".into())
}
/// KOY's usage service: KOY_USAGE_URL, else the production licence service's /usage — released builds only, so
/// development and test runs never send usage anywhere unless told to.
fn relay_url(ctx: &Ctx) -> Option<String> {
    std::env::var("KOY_USAGE_URL").ok().filter(|u| !u.trim().is_empty()).or_else(|| crate::account::live(ctx).then(|| format!("{}/usage", crate::account::license_api(ctx))))
}
/// Where usage goes: this device's own GA4 property, or KOY's usage service.
enum Sink {
    Device { id: String, secret: String },
    Relay(String),
}
/// Names and labels GA accepts: [a-z0-9_], ≤ 40 characters.
fn ga_name(s: &str) -> String {
    let n = crate::re!(r"[^a-z0-9_]+").replace_all(&s.to_lowercase(), "_").into_owned();
    let n = n.trim_matches('_');
    let n = crate::util::take(n, 40).to_string();
    if n.is_empty() { "event".into() } else { n }
}

pub struct Analytics {
    dir: PathBuf,
    queue: Mutex<Vec<ClickEvent>>,
    flushing: Mutex<bool>,
}

impl Analytics {
    pub fn new(data_dir: &Path) -> Self {
        let dir = data_dir.join("analytics");
        let _ = std::fs::create_dir_all(&dir);
        Self { dir, queue: Mutex::new(vec![]), flushing: Mutex::new(false) }
    }
    fn file(&self) -> PathBuf {
        self.dir.join("events.ndjson")
    }
    fn insights_file(&self) -> PathBuf {
        self.dir.join("insights.json")
    }
    /// A random id for this install (GA's client_id) — not tied to you or this computer.
    fn client_id(&self) -> String {
        let f = self.dir.join("client-id");
        if !f.exists() {
            let r: u32 = rand::Rng::gen_range(&mut rand::thread_rng(), 1_000_000_000..2_000_000_000);
            let _ = std::fs::write(&f, format!("{r}.{}", crate::util::now_ms() / 1000));
        }
        std::fs::read_to_string(&f).unwrap_or_default().trim().to_string()
    }
    pub fn list(&self, limit: usize) -> Vec<ClickEvent> {
        let Ok(s) = std::fs::read_to_string(self.file()) else { return vec![] };
        let lines: Vec<&str> = s.split('\n').filter(|l| !l.is_empty()).collect();
        let start = lines.len().saturating_sub(limit);
        lines[start..].iter().filter_map(|l| serde_json::from_str(l).ok()).collect()
    }
    pub fn count(&self) -> usize {
        std::fs::read_to_string(self.file()).map(|s| s.split('\n').filter(|l| !l.is_empty()).count()).unwrap_or(0)
    }
    pub fn clear(&self) -> Value {
        let n = self.count();
        let _ = std::fs::remove_file(self.file());
        json!({ "deleted": n })
    }
    fn trim(&self) {
        let all = self.list(MAX_EVENTS + 1000);
        if all.len() > MAX_EVENTS {
            let keep: Vec<String> = all[all.len() - MAX_EVENTS..].iter().map(|e| serde_json::to_string(e).unwrap()).collect();
            let _ = std::fs::write(self.file(), keep.join("\n") + "\n");
        }
    }
    /// What the events say: the most used controls and views, by day — what the Analytics agent reads.
    pub fn summary(&self, events: &[ClickEvent]) -> Value {
        let top = |key: fn(&ClickEvent) -> &str, n: usize| {
            let mut counts: Vec<(String, usize)> = vec![];
            for e in events {
                match counts.iter_mut().find(|(k, _)| k == key(e)) {
                    Some(c) => c.1 += 1,
                    None => counts.push((key(e).to_string(), 1)),
                }
            }
            counts.sort_by(|a, b| b.1.cmp(&a.1));
            counts.into_iter().take(n).map(|(key, count)| json!({ "key": key, "count": count })).collect::<Vec<_>>()
        };
        let mut days: Vec<&str> = events.iter().map(|e| crate::util::take(&e.ts, 10)).collect();
        days.sort();
        days.dedup();
        json!({ "events": events.len(), "days": days.len(), "from": events.first().map(|e| e.ts.clone()), "to": events.last().map(|e| e.ts.clone()),
            "views": top(|e| &e.view, 12), "targets": top(|e| &e.target, 25) })
    }
    /// The Analytics agent pulls the events: their summary, and the raw events are deleted (they've been read).
    pub fn drain(&self) -> (Value, usize) {
        let events = self.list(MAX_EVENTS);
        let s = self.summary(&events);
        self.clear();
        (s, events.len())
    }
    pub fn insights(&self) -> Vec<Insight> {
        std::fs::read_to_string(self.insights_file()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }
    fn save_insights(&self, list: &[Insight]) {
        let start = list.len().saturating_sub(200);
        let _ = std::fs::write(self.insights_file(), serde_json::to_string_pretty(&list[start..]).unwrap());
    }
    pub fn add_insight(&self, text: &str, source: &str) -> Insight {
        let i = Insight { id: format!("in-{}", rand_hex(4)), text: crate::util::take(crate::redact::redact_secrets(text).trim(), 2000).to_string(), at: now_iso(), source: source.into() };
        let mut list = self.insights();
        list.push(i.clone());
        self.save_insights(&list);
        i
    }
    pub fn update_insight(&self, id: &str, text: &str) -> Option<Insight> {
        let mut list = self.insights();
        let i = list.iter_mut().find(|x| x.id == id)?;
        i.text = crate::util::take(crate::redact::redact_secrets(text).trim(), 2000).to_string();
        i.at = now_iso();
        let out = i.clone();
        self.save_insights(&list);
        Some(out)
    }
    pub fn delete_insight(&self, id: &str) -> bool {
        let list = self.insights();
        let next: Vec<Insight> = list.iter().filter(|x| x.id != id).cloned().collect();
        self.save_insights(&next);
        next.len() < list.len()
    }
}

pub fn enabled(ctx: &Ctx) -> bool {
    ctx.global.read(|g| g.settings.telemetry_consent == Some(true))
}
fn device_ga(ctx: &Ctx) -> bool {
    ctx.global.read(|g| g.settings.ga_measurement_id()).is_some() && ctx.secrets.has(GA_SECRET)
}
fn ga_ready(ctx: &Ctx) -> bool {
    enabled(ctx) && (device_ga(ctx) || relay_url(ctx).is_some())
}
fn sink(ctx: &Ctx) -> Option<Sink> {
    if !enabled(ctx) {
        return None;
    }
    if device_ga(ctx) {
        let id = ctx.global.read(|g| g.settings.ga_measurement_id()).unwrap_or_default();
        return Some(Sink::Device { id, secret: ctx.secrets.get(GA_SECRET).unwrap_or_default() });
    }
    relay_url(ctx).map(Sink::Relay)
}
pub fn set_ga_secret(ctx: &Ctx, secret: Option<&str>) {
    match secret {
        Some(s) => {
            let _ = ctx.secrets.set(GA_SECRET, s.trim());
        }
        None => ctx.secrets.delete(GA_SECRET),
    }
}
pub fn ga_status(ctx: &Ctx) -> Value {
    json!({ "measurementId": ctx.global.read(|g| g.settings.ga_measurement_id()), "secretSet": ctx.secrets.has(GA_SECRET), "ready": ga_ready(ctx),
        "via": if !enabled(ctx) { Value::Null } else if device_ga(ctx) { json!("device") } else if relay_url(ctx).is_some() { json!("koy") } else { Value::Null } })
}

#[derive(Debug, Deserialize)]
pub struct RawEvent {
    pub name: Option<String>,
    pub target: String,
    pub view: Option<String>,
    pub ts: Option<String>,
}

/// Record events from the app (only with consent). Labels are cleaned: short, no secrets, no long text. `keep` also
/// keeps them on this device for the Analytics agent (Afliz's own computers).
pub fn add(ctx: &Ctx, raw: Vec<RawEvent>, keep: bool) -> Value {
    if !enabled(ctx) {
        return json!({ "accepted": 0 });
    }
    let events: Vec<ClickEvent> = raw
        .into_iter()
        .take(200)
        .map(|e| ClickEvent {
            ts: e.ts.as_deref().and_then(crate::util::parse_ms).map(crate::util::iso_ms).unwrap_or_else(now_iso),
            name: ga_name(e.name.as_deref().unwrap_or("ui_click")),
            target: crate::util::take(crate::util::squash_ws(&crate::redact::redact_secrets(&e.target)).trim(), 60).to_string(),
            view: ga_name(e.view.as_deref().unwrap_or("app")),
        })
        .filter(|e| !e.target.is_empty())
        .collect();
    if events.is_empty() {
        return json!({ "accepted": 0 });
    }
    let a = &ctx.analytics;
    if keep {
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(a.file()) {
            let lines: Vec<String> = events.iter().map(|e| serde_json::to_string(e).unwrap()).collect();
            let _ = f.write_all((lines.join("\n") + "\n").as_bytes());
        }
        a.trim();
    }
    let n = events.len();
    if ga_ready(ctx) {
        let len = {
            let mut q = a.queue.lock();
            q.extend(events);
            q.len()
        };
        flush_soon(ctx, len);
    }
    json!({ "accepted": n })
}

fn flush_soon(ctx: &Ctx, queued: usize) {
    {
        let mut f = ctx.analytics.flushing.lock();
        if *f {
            return;
        }
        *f = true;
    }
    let ctx2 = ctx.clone();
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(if queued >= 25 { 0 } else { 15_000 })).await;
        *ctx2.analytics.flushing.lock() = false;
        let _ = flush(&ctx2).await;
    });
}

/// Send what's queued to GA4 (25 events per request, as GA allows) — directly, or through KOY's usage service.
pub async fn flush(ctx: &Ctx) -> Result<usize, String> {
    let Some(sink) = sink(ctx) else {
        ctx.analytics.queue.lock().clear();
        return Ok(0);
    };
    let mut sent = 0;
    loop {
        let batch: Vec<ClickEvent> = {
            let mut q = ctx.analytics.queue.lock();
            let n = q.len().min(25);
            q.drain(..n).collect()
        };
        if batch.is_empty() {
            break;
        }
        let events: Vec<Value> = batch.iter().map(|e| json!({ "name": e.name, "params": { "target": crate::util::take(&e.target, 100), "view": e.view, "engagement_time_msec": 1 } })).collect();
        let (url, body, who) = match &sink {
            Sink::Device { id, secret } => (
                format!("{}?measurement_id={}&api_secret={}", ga_url(), crate::util::enc(id), crate::util::enc(secret)),
                json!({ "client_id": ctx.analytics.client_id(), "timestamp_micros": crate::util::parse_ms(&batch[0].ts).unwrap_or(0) * 1000, "events": events }),
                "GA4",
            ),
            Sink::Relay(u) => (u.clone(), json!({ "client_id": ctx.analytics.client_id(), "product": "ide", "version": env!("CARGO_PKG_VERSION"), "events": events }), "KOY's usage service"),
        };
        let r = crate::llm::HTTP.post(url).json(&body).timeout(std::time::Duration::from_secs(15)).send().await.map_err(|e| e.to_string())?;
        if !r.status().is_success() {
            return Err(format!("{who} answered {}", r.status().as_u16()));
        }
        sent += batch.len();
    }
    Ok(sent)
}

/// One test event, to check the measurement ID and API secret.
pub async fn test(ctx: &Ctx) -> Value {
    if !ga_ready(ctx) {
        return json!({ "ok": false, "message": if !enabled(ctx) { "Usage sharing is off (Settings → Privacy)" } else { "Set the measurement ID and the API secret first" } });
    }
    ctx.analytics.queue.lock().push(ClickEvent { ts: now_iso(), name: "koy_test".into(), target: "Settings test".into(), view: "settings".into() });
    match flush(ctx).await {
        Ok(_) => json!({ "ok": true, "message": "Sent a koy_test event — it shows in GA4 (and Firebase → Analytics) → Realtime within a minute" }),
        Err(e) => json!({ "ok": false, "message": e }),
    }
}
