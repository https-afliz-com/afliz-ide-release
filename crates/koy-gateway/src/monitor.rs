//! AIOps › Monitor: watches, while the project is open in KOY —
//!  - KOY itself: agent tasks, loops and pipeline steps that fail;
//!  - the project's running app: a health URL (polled) and a log file (new error lines);
//!  - CI: AIOps' GitHub watches after a push that end with failed workflows.
//! Each problem becomes an incident (the same problem again raises its count instead of a new one). With auto-fix on,
//! the Monitor hands a new incident to the Troubleshooter (/troubleshoot with the incident as its issue); a low-risk fix
//! is committed by itself (autoMerge), anything else waits for you. Once the fix's change set is committed and Quality's
//! re-check passes, the incident is resolved — a committed fix never gets another fix task for the same evidence (a retry
//! of work that failed before the fix only raises the count). If the re-check doesn't pass, the Monitor watches it. Only
//! a new failure after the fix reopens it and tries again (at most `maxFixesPerDay`). Configured in koy.yaml → monitor.
//! A CI run GitHub never started is no incident: no code ran, so there's nothing to fix. A health incident stays watched
//! until the health check passes again, because a committed fix doesn't mean the running app has it.

use crate::context::Ctx;
use crate::errors::{bad_request, not_found, ApiResult};
use crate::events::{on_events, EventMeta};
use crate::project::Rt;
use crate::redact::redact_secrets;
use crate::types::Incident;
use crate::util::{now_iso, now_ms, parse_ms, take};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::{Read, Seek, SeekFrom};
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AppWatch {
    pub health_url: Option<String>,
    pub log_file: Option<String>,
    pub every_seconds: f64,
}
impl Default for AppWatch {
    fn default() -> Self {
        Self { health_url: None, log_file: None, every_seconds: 60.0 }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MonitorConfig {
    pub enabled: bool,
    pub koy: bool,
    pub ci: bool,
    pub auto_fix: bool,
    /// A low-risk fix is committed by itself (false: every fix waits for you).
    pub auto_merge: bool,
    pub max_fixes_per_day: f64,
    pub app: AppWatch,
}
impl Default for MonitorConfig {
    fn default() -> Self {
        Self { enabled: false, koy: true, ci: true, auto_fix: true, auto_merge: true, max_fixes_per_day: 3.0, app: AppWatch::default() }
    }
}

#[derive(Default)]
pub struct MonitorState {
    timer: Mutex<Option<CancellationToken>>,
    log_offset: Mutex<i64>,
    health_down: Mutex<bool>,
}

const HOLD_MS: i64 = 24 * 3_600_000;
/// The same problem, whatever the ids, numbers and timestamps in it.
fn signature(source: &str, text: &str) -> String {
    let t = text.to_lowercase();
    let t = crate::re!(r"\b[tl]-\d+\b").replace_all(&t, "");
    let t = crate::re!(r"0x[0-9a-f]+|\d+").replace_all(&t, "N");
    let t = crate::util::squash_ws(&t);
    let s = format!("{source}:{}", take(t.trim(), 200));
    crate::util::sha1_hex(s.as_bytes())[..12].to_string()
}

pub fn init(ctx: &Ctx, rt: &Rt) {
    *rt.monitor.log_offset.lock() = -1;
    // One event at a time, in the order they happened: "the fix finished" and "the run was cancelled" must not overtake
    // each other.
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<(String, Value)>();
    let id = rt.id.clone();
    on_events(ctx.bus.subscribe(), move |e| {
        if e.project_id.as_deref() == Some(id.as_str()) {
            let _ = tx.send((e.kind.clone(), e.payload.clone()));
        }
    });
    let (c2, r2) = (ctx.clone(), Arc::downgrade(rt));
    let stop = rt.stop.clone();
    tokio::spawn(async move {
        loop {
            let next = tokio::select! { n = rx.recv() => n, _ = stop.cancelled() => return };
            let Some((kind, payload)) = next else { return };
            let Some(rt) = r2.upgrade() else { return };
            on_event(&c2, &rt, &kind, &payload).await;
        }
    });
    schedule(ctx, rt);
    reconcile(ctx, rt);
    let (c3, r3) = (ctx.clone(), Arc::downgrade(rt));
    let stop = rt.stop.clone();
    tokio::spawn(async move {
        loop {
            tokio::select! { _ = tokio::time::sleep(Duration::from_secs(3600)) => {}, _ = stop.cancelled() => return }
            let Some(rt) = r3.upgrade() else { return };
            reconcile(&c3, &rt);
            sweep(&c3, &rt, now_ms());
        }
    });
}

// ── configuration (koy.yaml → monitor) ──────────────────────────────────────────────────────────────────────────
pub fn config(rt: &Rt) -> MonitorConfig {
    let m = crate::koy_yaml::read(&rt.root()).and_then(|d| d.get("monitor").cloned());
    let mut c: MonitorConfig = m.and_then(|m| serde_yaml::from_value(m).ok()).unwrap_or_default();
    c.max_fixes_per_day = c.max_fixes_per_day.clamp(0.0, 20.0);
    c
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct ConfigPatch {
    pub enabled: Option<bool>,
    pub koy: Option<bool>,
    pub ci: Option<bool>,
    pub auto_fix: Option<bool>,
    pub auto_merge: Option<bool>,
    pub max_fixes_per_day: Option<f64>,
    pub app: Option<AppPatch>,
}
#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct AppPatch {
    #[serde(deserialize_with = "crate::types::double_option::deserialize")]
    pub health_url: Option<Option<String>>,
    #[serde(deserialize_with = "crate::types::double_option::deserialize")]
    pub log_file: Option<Option<String>>,
    pub every_seconds: Option<f64>,
}

pub fn set_config(ctx: &Ctx, rt: &Rt, p: ConfigPatch) -> ApiResult<MonitorConfig> {
    if p.enabled == Some(true) {
        crate::account::require(ctx, "subagents")?; // the Monitor is AIOps' sub-agent: KOY Pro
    }
    let mut next = config(rt);
    let was = next.enabled;
    if let Some(v) = p.enabled {
        next.enabled = v;
    }
    if let Some(v) = p.koy {
        next.koy = v;
    }
    if let Some(v) = p.ci {
        next.ci = v;
    }
    if let Some(v) = p.auto_fix {
        next.auto_fix = v;
    }
    if let Some(v) = p.auto_merge {
        next.auto_merge = v;
    }
    if let Some(v) = p.max_fixes_per_day {
        next.max_fixes_per_day = v.clamp(0.0, 20.0);
    }
    if let Some(a) = p.app {
        if let Some(v) = a.health_url {
            next.app.health_url = v.filter(|s| !s.is_empty());
        }
        if let Some(v) = a.log_file {
            next.app.log_file = v.filter(|s| !s.is_empty());
        }
        if let Some(v) = a.every_seconds {
            next.app.every_seconds = v;
        }
    }
    if next.app.health_url.as_ref().is_some_and(|u| !crate::re!(r"^https?://").is_match(u)) {
        return Err(bad_request("BAD_HEALTH_URL", "The health URL starts with http:// or https://"));
    }
    if next.app.log_file.as_ref().is_some_and(|f| std::path::Path::new(f).is_absolute() || f.starts_with('/') || f.split(['/', '\\']).any(|x| x == "..")) {
        return Err(bad_request("BAD_LOG_FILE", "The log file is a path inside the project, e.g. logs/app.log"));
    }
    let every = if next.app.every_seconds > 0.0 { next.app.every_seconds } else { 60.0 };
    next.app.every_seconds = every.round().clamp(15.0, 3600.0);
    let mut app = serde_yaml::Mapping::new();
    if let Some(u) = &next.app.health_url {
        app.insert("healthUrl".into(), u.clone().into());
    }
    if let Some(f) = &next.app.log_file {
        app.insert("logFile".into(), f.clone().into());
    }
    app.insert("everySeconds".into(), (next.app.every_seconds as i64).into());
    let mut m = serde_yaml::Mapping::new();
    m.insert("enabled".into(), next.enabled.into());
    m.insert("koy".into(), next.koy.into());
    m.insert("ci".into(), next.ci.into());
    m.insert("app".into(), serde_yaml::Value::Mapping(app));
    m.insert("autoFix".into(), next.auto_fix.into());
    m.insert("autoMerge".into(), next.auto_merge.into());
    m.insert("maxFixesPerDay".into(), (next.max_fixes_per_day as i64).into());
    crate::koy_yaml::edit(&rt.root(), &["monitor"], Some(&serde_yaml::Value::Mapping(m)))?;
    *rt.monitor.log_offset.lock() = -1;
    schedule(ctx, rt);
    // With the Monitor on, the Monitor and the Incident Manager are on the team (Manage Agents, the Orchestrator's roster).
    if was != next.enabled {
        ctx.bus.emit("agents.rosterChanged", json!({ "key": "monitor", "enabled": next.enabled }), &EventMeta::default().project(&rt.id));
    }
    Ok(next)
}

pub fn status(ctx: &Ctx, rt: &Rt) -> Value {
    reconcile(ctx, rt);
    let incidents: Vec<Incident> = rt.store.read(|d| d.incidents.iter().flatten().rev().take(50).cloned().collect());
    json!({ "config": config(rt), "incidents": incidents })
}

// ── watching ────────────────────────────────────────────────────────────────────────────────────────────────────
fn schedule(ctx: &Ctx, rt: &Rt) {
    if let Some(t) = rt.monitor.timer.lock().take() {
        t.cancel();
    }
    let c = config(rt);
    if !c.enabled || (c.app.health_url.is_none() && c.app.log_file.is_none()) {
        return;
    }
    let token = rt.stop.child_token();
    *rt.monitor.timer.lock() = Some(token.clone());
    let every = Duration::from_secs(c.app.every_seconds.max(15.0) as u64);
    let (ctx, w) = (ctx.clone(), Arc::downgrade(rt));
    tokio::spawn(async move {
        loop {
            tokio::select! { _ = tokio::time::sleep(every) => {}, _ = token.cancelled() => return }
            let Some(rt) = w.upgrade() else { return };
            check(&ctx, &rt).await;
        }
    });
}
pub fn stop(rt: &Rt) {
    if let Some(t) = rt.monitor.timer.lock().take() {
        t.cancel();
    }
}

/// KOY itself and CI: failed tasks (a loop the Monitor started is the Troubleshooter's to report, not a new incident; an
/// Orchestrator advising on a failed task is not the project's problem either). The incident cycle — the fix committed,
/// Quality's re-check, the loop's end — is followed whatever the settings are now.
async fn on_event(ctx: &Ctx, rt: &Rt, kind: &str, payload: &Value) {
    if kind == "changeset.reviewed" {
        return on_reviewed(ctx, rt, payload);
    }
    if kind == "loop.finished" {
        return on_loop_finished(ctx, rt, payload["runId"].as_str().unwrap_or(""), payload["status"].as_str().unwrap_or(""));
    }
    if kind == "task.statusChanged" {
        on_loop_task(ctx, rt, payload["taskId"].as_str().unwrap_or(""), payload["to"].as_str().unwrap_or(""));
    }
    let c = config(rt);
    if !c.enabled {
        return;
    }
    if kind != "task.statusChanged" || payload["to"] != "failed" {
        return;
    }
    let Some(t) = rt.store.read(|d| d.task(payload["taskId"].as_str().unwrap_or("")).cloned()) else { return };
    if t.role == "monitor" || t.advisor_for.is_some() || from_monitor(rt, t.loop_run_id.as_deref()) {
        return;
    }
    let ci = t.role == "aiops" && crate::re!(r"(?i)^Watch GitHub").is_match(&t.goal);
    if if ci { !c.ci } else { !c.koy } {
        return;
    }
    if let Some(summary) = t.result.as_ref().map(|r| r.summary.as_str()).filter(|s| ci && s.starts_with(crate::aiops::DIDNT_RUN)) {
        let first = summary.lines().next().unwrap_or(summary);
        return crate::settings::notify(ctx, "warning", &format!("Monitor: {}", take(&redact_secrets(first), 400)), rt.name());
    }
    let failed = failed_text(&t);
    let findings = t.result.as_ref().map(|r| crate::runner::without_guard_talk(&r.findings.join("; "))).filter(|s| !s.is_empty()).unwrap_or_else(|| failed.clone());
    let why = take(&redact_secrets(&findings), 600).to_string();
    let title = if ci {
        format!("CI failed: {}", crate::re!(r"(?i)^Watch GitHub( for)?\s*").replace(&t.goal, ""))
    } else {
        format!("{} task failed: {}", t.role, take(&failed, 120))
    };
    let summary = t.result.as_ref().map(|r| crate::runner::without_guard_talk(&r.summary)).filter(|s| !s.is_empty()).map(|s| format!("\n\n{}", take(&redact_secrets(&s), 1500))).unwrap_or_default();
    let detail = format!("{}.\n{why}{summary}", if ci { "GitHub workflows failed after a push".to_string() } else { format!("Task {} ({}) failed", t.id, t.role) });
    let key = if ci { why.clone() } else { format!("{} {failed}", t.role) };
    // When the failed work started: a retry of a task from before the fix is the same evidence, not a new failure.
    let since = if ci { None } else { Some(started(rt, &t)) };
    raise(ctx, rt, if ci { "ci" } else { "koy" }, &title, &detail, &key, since.as_deref()).await;
}
/// Why a task failed, without the runner's loop-guard talk.
fn failed_text(t: &crate::types::Task) -> String {
    let s = crate::runner::without_guard_talk(&t.next_action);
    if s.is_empty() { "it stopped".into() } else { s }
}
/// When a task's work started: the first attempt of its retry chain.
fn started(rt: &Rt, t: &crate::types::Task) -> String {
    rt.store.read(|d| {
        let root = crate::retry::chain_root(t, &d.tasks);
        d.task(&root).map(|x| x.created_at.clone()).unwrap_or_else(|| t.created_at.clone())
    })
}
/// A failed task whose incident already has a committed fix, and that started before it: the fix covers it, so it is not
/// open work for the agents (read_logs leaves it out).
pub fn covered_by_fix(rt: &Rt, t: &crate::types::Task) -> bool {
    if t.status != "failed" {
        return false;
    }
    let sig = signature("koy", &format!("{} {}", t.role, failed_text(t)));
    let fixed_at = rt.store.read(|d| d.incidents.iter().flatten().find(|x| x.signature == sig && x.fix_commit.is_some()).and_then(|x| x.fixed_at.clone()));
    let (Some(f), Some(s)) = (fixed_at.as_deref().and_then(parse_ms), parse_ms(&started(rt, t))) else { return false };
    s < f
}
fn from_monitor(rt: &Rt, loop_run_id: Option<&str>) -> bool {
    let Some(id) = loop_run_id else { return false };
    rt.store.read(|d| d.loop_runs.iter().flatten().any(|r| r.id == id && r.options.contains_key("incident")))
}

/// The running app: its health URL, and new error lines in its log file. Runs on the schedule, or now (Check now).
pub async fn check(ctx: &Ctx, rt: &Rt) -> Value {
    let c = config(rt);
    let mut health = "off";
    let mut log_errors = 0;
    if !c.enabled {
        return json!({ "health": health, "logErrors": log_errors });
    }
    if let Some(url) = &c.app.health_url {
        let problem = match crate::llm::HTTP.get(url).timeout(Duration::from_secs(10)).send().await {
            Ok(r) if r.status().is_success() => None,
            Ok(r) => Some(format!("HTTP {}", r.status().as_u16())),
            Err(e) => Some(e.to_string()),
        };
        health = if problem.is_some() { "down" } else { "up" };
        let was_down = *rt.monitor.health_down.lock();
        if let Some(p) = &problem {
            if !was_down {
                let key = format!("health {}", crate::re!(r"\d+").replace_all(p, "N"));
                raise(ctx, rt, "app", &format!("The app's health check fails: {p}"), &format!("GET {url} → {p}. The app is down or unhealthy."), &key, None).await;
            }
        }
        *rt.monitor.health_down.lock() = problem.is_some();
        if was_down && problem.is_none() {
            let waiting: Vec<Incident> = rt.store.read(|d| d.incidents.iter().flatten().filter(|i| is_health(i) && i.status == "watching" && i.fix_commit.is_some()).cloned().collect());
            for i in waiting {
                resolve(ctx, rt, &i, "its health check passes again");
            }
        }
    }
    if let Some(log) = &c.app.log_file {
        let file = rt.root().join(log);
        if let Ok(meta) = std::fs::metadata(&file) {
            let size = meta.len() as i64;
            let off = *rt.monitor.log_offset.lock();
            if off < 0 || size < off {
                *rt.monitor.log_offset.lock() = size; // start at the end (and after rotation)
            } else if size > off {
                let len = (size - off).min(256 * 1024);
                let mut buf = vec![0u8; len as usize];
                if let Ok(mut f) = std::fs::File::open(&file) {
                    let _ = f.seek(SeekFrom::Start((size - len) as u64)).and_then(|_| f.read_exact(&mut buf));
                }
                *rt.monitor.log_offset.lock() = size;
                let text = String::from_utf8_lossy(&buf);
                let lines: Vec<String> = text
                    .split('\n')
                    .filter(|l| crate::re!(r"(?i)\b(error|exception|fatal|unhandled|traceback|panic|segfault|ECONNREFUSED|EADDRINUSE)\b").is_match(l))
                    .map(|l| take(&redact_secrets(l.trim()), 300).to_string())
                    .collect();
                log_errors = lines.len();
                let mut seen = std::collections::HashSet::new();
                let detail = format!("New error lines in {log}:\n{}", lines.iter().take(20).cloned().collect::<Vec<_>>().join("\n"));
                for l in &lines {
                    if !seen.insert(signature("app", l)) {
                        continue;
                    }
                    raise(ctx, rt, "app", &format!("Error in {log}: {}", take(l, 100)), &detail, l, None).await;
                }
            }
        }
    }
    json!({ "health": health, "logErrors": log_errors })
}

// ── incidents → the Troubleshooter → watching ─────────────────────────────────────────────────────────────────────
async fn raise(ctx: &Ctx, rt: &Rt, source: &str, title: &str, detail: &str, key: &str, since: Option<&str>) {
    let sig = signature(source, key);
    let pname = rt.name().to_string();
    enum R {
        Quiet,
        Again(Incident, bool),
        New(Incident),
    }
    let r = rt.store.write(|d| {
        let list = d.incidents.get_or_insert_with(Vec::new);
        if let Some(i) = list.iter_mut().find(|x| x.signature == sig && x.status != "dismissed") {
            i.count += 1;
            i.last_seen = now_iso();
            i.detail = detail.to_string();
            // Work that started before the fix (a retry of the task that failed) failing the same way is the same
            // evidence: counted, never a new fix for an incident whose fix is in.
            if let (Some(f), Some(s)) = (i.fixed_at.as_deref().and_then(parse_ms), since.and_then(parse_ms)) {
                if s < f {
                    return R::Quiet;
                }
            }
            if i.status == "resolved" || i.status == "watching" {
                // The fix didn't hold (or it came back): open again and try once more.
                let held = i.fixed_at.as_deref().and_then(parse_ms).is_some_and(|f| now_ms() - f > HOLD_MS);
                i.status = "open".into();
                i.fix_commit = None;
                return R::Again(i.clone(), held);
            }
            return R::Quiet;
        }
        d.seq += 1;
        let i = Incident {
            id: format!("I-{}", d.seq),
            source: source.into(),
            title: take(title, 200).into(),
            detail: take(detail, 4000).into(),
            signature: sig.clone(),
            first_seen: now_iso(),
            last_seen: now_iso(),
            count: 1,
            status: "open".into(),
            loop_run_id: None,
            fixed_at: None,
            attempts: 0,
            fix_commit: None,
        };
        let list = d.incidents.get_or_insert_with(Vec::new);
        list.push(i.clone());
        if list.len() > 200 {
            let n = list.len() - 200;
            list.drain(..n);
        }
        R::New(i)
    });
    let i = match r {
        R::Quiet => return,
        R::Again(i, held) => {
            crate::settings::notify(ctx, "warning", &format!("Monitor: \"{}\" {} ({}×)", i.title, if held { "is back" } else { "happened again after the fix" }, i.count), &pname);
            i
        }
        R::New(i) => {
            crate::settings::notify(ctx, "warning", &format!("Monitor: {}", i.title), &pname);
            i
        }
    };
    crate::tasks::record_run(ctx, rt, crate::tasks::RunRecord {
        role: "monitor".into(),
        goal: format!("Incident {}: {}", i.id, i.title),
        ok: true,
        summary: i.detail.clone(),
        findings: vec![format!("{} · seen {}×", i.source, i.count)],
        events: vec![("monitor.incident".into(), format!("{} ({}): {}", i.id, i.source, i.title), None)],
        model_id: None,
        loop_run_id: None,
        started_at: None,
        parent_id: None,
        running: false,
    }, &EventMeta::default());
    if config(rt).auto_fix {
        let _ = fix(ctx, rt, &i.id).await;
    }
}

fn fixes_today(rt: &Rt) -> usize {
    let since = now_ms() - 86_400_000;
    rt.store.read(|d| d.loop_runs.iter().flatten().filter(|r| r.options.contains_key("incident") && parse_ms(&r.created_at).is_some_and(|t| t > since)).count())
}
/// Hand the incident to the Troubleshooter.
pub fn fix<'a>(ctx: &'a Ctx, rt: &'a Rt, id: &'a str) -> std::pin::Pin<Box<dyn std::future::Future<Output = ApiResult<Incident>> + Send + 'a>> {
    Box::pin(async move {
        reconcile(ctx, rt);
        let i = incident(rt, id).ok_or_else(|| not_found("Incident", id))?;
        // Its fix is committed (being re-checked, watched or resolved): nothing more to fix unless it fails again after it.
        if i.fix_commit.is_some() && i.status != "open" {
            return Ok(i);
        }
        let active = rt.store.read(|d| d.loop_runs.iter().flatten().any(|r| r.options.contains_key("incident") && ["running", "awaiting-input"].contains(&r.status.as_str())));
        if active {
            return Ok(i); // one at a time; the next check picks it up again if it persists
        }
        if fixes_today(rt) as f64 >= config(rt).max_fixes_per_day {
            crate::settings::notify(ctx, "info", &format!("Monitor: daily auto-fix limit reached — \"{}\" waits for you (Manage Agents → AIOps → Monitor)", i.title), rt.name());
            return Ok(i);
        }
        let mut opts = std::collections::BTreeMap::new();
        opts.insert("incident".to_string(), i.id.clone());
        if !config(rt).auto_merge {
            opts.insert("auto-merge".to_string(), "off".to_string());
        }
        let run = crate::loops::start(ctx, rt, "troubleshoot", &format!("Incident {}: {}", i.id, i.title), opts, None, &EventMeta::default().actor("monitor")).await?;
        Ok(rt
            .store
            .write(|d| {
                let x = d.incidents.get_or_insert_with(Vec::new).iter_mut().find(|x| x.id == id)?;
                x.status = "fixing".into();
                x.loop_run_id = Some(run.id.clone());
                x.attempts += 1;
                Some(x.clone())
            })
            .unwrap_or(i))
    })
}
pub fn dismiss(rt: &Rt, id: &str) -> ApiResult<Incident> {
    rt.store
        .write(|d| {
            let x = d.incidents.get_or_insert_with(Vec::new).iter_mut().find(|x| x.id == id)?;
            x.status = "dismissed".into();
            Some(x.clone())
        })
        .ok_or_else(|| not_found("Incident", id))
}
pub fn incident(rt: &Rt, id: &str) -> Option<Incident> {
    rt.store.read(|d| d.incidents.iter().flatten().find(|x| x.id == id).cloned())
}

fn run_of(rt: &Rt, i: &Incident) -> Option<crate::types::LoopRun> {
    i.loop_run_id.as_deref().and_then(|id| crate::loops::get(rt, id).ok())
}
fn fixing(rt: &Rt, loop_run_id: Option<&str>) -> Option<Incident> {
    let id = loop_run_id?;
    rt.store.read(|d| d.incidents.iter().flatten().find(|x| x.loop_run_id.as_deref() == Some(id) && x.status == "fixing").cloned())
}
fn update(rt: &Rt, id: &str, f: impl FnOnce(&mut Incident)) {
    rt.store.write(|d| {
        if let Some(x) = d.incidents.get_or_insert_with(Vec::new).iter_mut().find(|x| x.id == id) {
            f(x);
        }
    });
}
fn fix_committed(rt: &Rt, id: &str, commit: &str) {
    let c = commit.to_string();
    update(rt, id, |x| {
        x.fix_commit = Some(c);
        x.fixed_at = Some(now_iso());
    });
}

/// The Troubleshooter's fix for an incident was committed (its change set approved — by you, or as a low-risk fix).
fn on_reviewed(ctx: &Ctx, rt: &Rt, p: &Value) {
    let (Some(cs_id), Some(commit)) = (p["changesetId"].as_str(), p["commit"].as_str()) else { return };
    if p["decision"] != "approved" {
        return;
    }
    let Some(t) = rt.store.read(|d| d.changesets.iter().find(|c| c.id == cs_id).and_then(|c| d.task(&c.task_id).cloned())) else { return };
    let Some(i) = fixing(rt, t.loop_run_id.as_deref()) else { return };
    let step = run_of(rt, &i).and_then(|r| r.steps.iter().find(|s| s.task_id.as_deref() == Some(t.id.as_str())).map(|s| crate::loops::base_id(&s.id)));
    // The triage report or Quality's tests aren't the fix.
    let is_fix = match &step {
        Some(b) => b == "repair",
        None => ["troubleshoot", "fix"].contains(&t.role.as_str()),
    };
    if !is_fix {
        return;
    }
    fix_committed(rt, &i.id, commit);
    crate::settings::notify(ctx, "info", &format!("Monitor: the fix for \"{}\" is committed ({}) — Quality re-checks it", i.title, take(commit, 7)), rt.name());
}

/// Quality's re-check of a committed fix passed (its verdict is in, even while its own tests wait for you): resolved.
fn on_loop_task(ctx: &Ctx, rt: &Rt, task_id: &str, to: &str) {
    if to != "awaiting-approval" && to != "done" {
        return;
    }
    let Some(t) = rt.store.read(|d| d.task(task_id).cloned()) else { return };
    let Some(i) = fixing(rt, t.loop_run_id.as_deref()) else { return };
    let Some(commit) = i.fix_commit.clone() else { return };
    let is_verify = run_of(rt, &i).and_then(|r| r.steps.iter().find(|s| s.task_id.as_deref() == Some(task_id)).map(|s| crate::loops::base_id(&s.id) == "verify")).unwrap_or(false);
    if !is_verify {
        return;
    }
    let verdict = t.result.map(|r| r.summary).unwrap_or_default();
    if crate::re!(r"(?i)VERDICT:\s*PASS").is_match(&verdict) && !crate::re!(r"(?i)VERDICT:\s*FAIL").is_match(&verdict) {
        resolve(ctx, rt, &i, &format!("fix {} committed and Quality's re-check passed", take(&commit, 7)));
    }
}
fn is_health(i: &Incident) -> bool {
    i.source == "app" && i.title.starts_with("The app's health check fails")
}
/// The app is failing its health check, as far as the Monitor last saw.
fn app_down(rt: &Rt) -> bool {
    if !*rt.monitor.health_down.lock() {
        return false;
    }
    let c = config(rt);
    c.enabled && c.app.health_url.is_some()
}
fn resolve(ctx: &Ctx, rt: &Rt, i: &Incident, why: &str) {
    if is_health(i) && app_down(rt) {
        update(rt, &i.id, |x| {
            x.status = "watching".into();
            x.fixed_at.get_or_insert_with(now_iso);
        });
        return crate::settings::notify(ctx, "warning", &format!("Monitor: the fix for \"{}\" is committed, but the app still fails its health check, so it isn't live yet", i.title), rt.name());
    }
    update(rt, &i.id, |x| {
        x.status = "resolved".into();
        x.fixed_at.get_or_insert_with(now_iso);
    });
    crate::settings::notify(ctx, "info", &format!("Monitor: resolved \"{}\" — {why}", i.title), rt.name());
}

fn on_loop_finished(ctx: &Ctx, rt: &Rt, run_id: &str, status: &str) {
    let Some(i) = fixing(rt, Some(run_id)) else { return };
    let commit = i.fix_commit.clone().or_else(|| run_of(rt, &i).and_then(|r| crate::loops::fix_commit(rt, &r)));
    if let Some(c) = commit.as_deref().filter(|_| i.fix_commit.is_none()) {
        fix_committed(rt, &i.id, c);
    }
    match (status, &commit) {
        ("done", Some(c)) => resolve(ctx, rt, &i, &format!("fix {} committed and checked", take(c, 7))),
        ("done", None) => {
            update(rt, &i.id, |x| {
                x.status = "watching".into();
                x.fixed_at = Some(now_iso());
            });
            crate::settings::notify(ctx, "info", &format!("Monitor: fixed \"{}\" — watching that it holds for a day", i.title), rt.name());
        }
        // The fix is in but the run stopped before its re-check passed: watched (a new failure reopens it), not fixed again.
        (_, Some(c)) => {
            update(rt, &i.id, |x| x.status = "watching".into());
            let how = if status == "cancelled" { "was cancelled" } else { "failed" };
            crate::settings::notify(ctx, "warning", &format!("Monitor: the fix for \"{}\" is committed ({}) but its run {how} before the re-check passed — watching it", i.title, take(c, 7)), rt.name());
        }
        (_, None) => update(rt, &i.id, |x| x.status = "open".into()),
    }
}
/// Incidents still "fixing" whose run already ended or whose fix was already committed (a run from an earlier version,
/// an event missed while KOY was closed) catch up with it.
pub fn reconcile(ctx: &Ctx, rt: &Rt) {
    let fixing: Vec<Incident> = rt.store.read(|d| d.incidents.iter().flatten().filter(|x| x.status == "fixing").cloned().collect());
    for i in fixing {
        let Some(run) = run_of(rt, &i) else {
            let has = i.fix_commit.is_some();
            update(rt, &i.id, |x| x.status = if has { "watching".into() } else { "open".into() });
            continue;
        };
        if let Some(c) = crate::loops::fix_commit(rt, &run).filter(|c| i.fix_commit.as_deref() != Some(c.as_str())) {
            fix_committed(rt, &i.id, &c);
        }
        if !["running", "awaiting-input"].contains(&run.status.as_str()) {
            on_loop_finished(ctx, rt, &run.id, &run.status);
        }
    }
}
/// Watching for a day without the problem coming back: resolved.
pub fn sweep(_ctx: &Ctx, rt: &Rt, at: i64) -> usize {
    let down = app_down(rt);
    let due = |i: &Incident| i.status == "watching" && i.fixed_at.as_deref().and_then(parse_ms).is_some_and(|f| at - f > HOLD_MS) && !(down && is_health(i));
    let n = rt.store.read(|d| d.incidents.iter().flatten().filter(|i| due(i)).count());
    if n > 0 {
        rt.store.write(|d| {
            for i in d.incidents.iter_mut().flatten() {
                if due(i) {
                    i.status = "resolved".into();
                }
            }
        });
    }
    n
}
