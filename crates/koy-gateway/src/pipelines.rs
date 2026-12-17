//! Pipelines: the project's own multi-step jobs (release, deploy, nightly checks…) defined in koy.yaml and run by KOY —
//! from chat (`/pipeline <name>`), the CLI (`afliz pipeline <name>`) or the API. Each run is a task, and each step is a
//! task under it with its output. Steps run in order in the project folder and stop at the first failure.
//!
//! Because the steps are your own commands, a pipeline runs only after you approve its exact steps once in this
//! project — and again whenever koy.yaml changes them. A step that works becomes a skill of its agent, a failure a lesson.

use crate::context::Ctx;
use crate::errors::{bad_request, conflict, not_found, ApiResult};
use crate::events::EventMeta;
use crate::project::Rt;
use crate::redact::{redact_secrets, register_secret};
use crate::types::{PipelineRun, PipelineRunStep};
use crate::util::{now_iso, take};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::AsyncReadExt;
use tokio_util::sync::CancellationToken;

/// A step that exits with this code ends the run successfully with nothing more to do (e.g. "nothing to release").
pub const EXIT_NOTHING_TO_DO: i32 = 78;
fn secret_id(name: &str) -> String {
    format!("pipeline:{name}")
}
fn secret_name_ok(n: &str) -> bool {
    crate::re!(r"^[A-Z][A-Z0-9_]{1,63}$").is_match(n)
}
fn fmt(s: i64) -> String {
    if s >= 60 { format!("{}m {}s", s / 60, s % 60) } else { format!("{s}s") }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Step {
    pub id: String,
    pub name: String,
    pub run: String,
    pub agent: String,
    pub timeout_min: f64,
    pub secrets: Vec<String>,
}
#[derive(Debug, Clone, Serialize)]
pub struct SecretState {
    pub name: String,
    pub set: bool,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Pipeline {
    pub name: String,
    pub description: String,
    pub steps: Vec<Step>,
    pub approved: bool,
    pub schedule: Option<String>,
    pub schedule_text: Option<String>,
    pub next_run: Option<String>,
    pub last_scheduled: Option<String>,
    pub secrets: Vec<SecretState>,
}

fn scheduler_on(ctx: &Ctx) -> bool {
    ctx.cfg.env != crate::config::KoyEnv::Sandbox || std::env::var("KOY_PIPELINE_SCHEDULER").as_deref() == Ok("1")
}

pub fn init(ctx: &Ctx, rt: &Rt) {
    // Runs that were going when KOY stopped can't continue: say so.
    rt.store.write(|d| {
        let mut ended: Vec<(Option<String>, String)> = vec![];
        for r in d.pipeline_runs.iter_mut().flatten() {
            if r.status != "running" {
                continue;
            }
            let step = r.steps.iter().position(|x| x.status == "running");
            r.status = "failed".into();
            r.finished_at = Some(now_iso());
            let msg = format!("KOY stopped while this run was going — run it again{}", step.map(|i| format!(" with --from {}", r.steps[i].id)).unwrap_or_default());
            r.message = Some(msg.clone());
            if let Some(i) = step {
                ended.push((r.steps[i].task_id.clone(), msg.clone()));
                r.steps[i].status = "failed".into();
            }
            ended.push((r.task_id.clone(), msg));
            for x in r.steps.iter_mut() {
                if x.status == "pending" {
                    x.status = "skipped".into();
                }
            }
        }
        // Its tasks end too (they would otherwise stay "running" in Tasks).
        for (id, msg) in ended {
            if let Some(t) = id.and_then(|id| d.tasks.iter_mut().find(|t| t.id == id)) {
                if !["done", "failed", "cancelled"].contains(&t.status.as_str()) {
                    t.status = "failed".into();
                    t.next_action = msg.clone();
                    t.result = Some(crate::types::TaskResult { summary: msg, findings: vec![] });
                }
            }
        }
    });
    // Scheduled runs: checked every minute while the project is open; a run missed while KOY was closed runs once on start.
    if scheduler_on(ctx) {
        let (ctx, w, stop) = (ctx.clone(), Arc::downgrade(rt), rt.stop.clone());
        tokio::spawn(async move {
            let mut wait = Duration::from_secs(5);
            loop {
                tokio::select! { _ = tokio::time::sleep(wait) => {}, _ = stop.cancelled() => return }
                wait = Duration::from_secs(60);
                let Some(rt) = w.upgrade() else { return };
                tick(&ctx, &rt);
            }
        });
    }
}

fn hash(steps: &[Step]) -> String {
    let num = |t: f64| if t.fract() == 0.0 { json!(t as i64) } else { json!(t) };
    let v: Vec<Value> = steps.iter().map(|s| json!([s.id, s.run, num(s.timeout_min)])).collect();
    crate::util::sha256_hex(serde_json::to_string(&v).unwrap().as_bytes())[..16].to_string()
}
fn y_str(v: &serde_yaml::Value) -> Option<String> {
    match v {
        serde_yaml::Value::String(s) => Some(s.clone()),
        serde_yaml::Value::Number(n) => Some(n.to_string()),
        serde_yaml::Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

/// The pipelines in koy.yaml (empty when there are none).
pub fn list(ctx: &Ctx, rt: &Rt) -> Vec<Pipeline> {
    let Some(doc) = crate::koy_yaml::read(&rt.root()) else { return vec![] };
    let Some(ps) = doc.get("pipelines").and_then(|p| p.as_mapping()) else { return vec![] };
    let (approved, sched, at) = rt.store.read(|d| (d.approved_pipelines.clone().unwrap_or_default(), d.pipeline_schedules.clone().unwrap_or_default(), d.pipeline_scheduled_at.clone().unwrap_or_default()));
    let mut out = vec![];
    for (k, p) in ps {
        let Some(name) = y_str(k) else { continue };
        let steps: Vec<Step> = p
            .get("steps")
            .and_then(|s| s.as_sequence())
            .map(|seq| {
                seq.iter()
                    .filter(|s| s.get("run").and_then(y_str).is_some())
                    .enumerate()
                    .map(|(i, s)| {
                        let run = s.get("run").and_then(y_str).unwrap_or_default();
                        let id = s.get("id").and_then(y_str).unwrap_or_else(|| format!("step-{}", i + 1));
                        let timeout = s.get("timeout").and_then(|t| t.as_f64().or_else(|| y_str(t)?.parse().ok())).filter(|t| *t != 0.0 && t.is_finite()).unwrap_or(30.0);
                        Step {
                            name: take(&s.get("name").and_then(y_str).unwrap_or_else(|| s.get("id").and_then(y_str).unwrap_or_else(|| run.clone())), 120).to_string(),
                            id,
                            agent: s.get("agent").and_then(y_str).unwrap_or_else(|| "aiops".into()),
                            timeout_min: timeout.clamp(1.0, 240.0),
                            secrets: s.get("secrets").and_then(|x| x.as_sequence()).map(|a| a.iter().filter_map(y_str).filter(|x| secret_name_ok(x)).collect()).unwrap_or_default(),
                            run,
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();
        if steps.is_empty() {
            continue;
        }
        let schedule = match sched.get(&name) {
            Some(s) => s.clone(),
            None => p.get("schedule").and_then(|s| s.as_str()).map(str::to_string),
        };
        let (mut next, mut text) = (None, None);
        if let Some(s) = &schedule {
            match crate::cron::next_run(s, chrono::Local::now()) {
                Ok(n) => {
                    next = n.map(|d| crate::util::iso_ms(d.timestamp_millis()));
                    text = Some(crate::cron::describe_cron(s));
                }
                Err(_) => text = Some(format!("invalid schedule \"{s}\"")),
            }
        }
        let mut names: Vec<String> = vec![];
        for s in steps.iter().flat_map(|x| x.secrets.iter()) {
            if !names.contains(s) {
                names.push(s.clone());
            }
        }
        out.push(Pipeline {
            description: p.get("description").and_then(y_str).unwrap_or_default(),
            approved: approved.get(&name) == Some(&hash(&steps)),
            steps,
            schedule,
            schedule_text: text,
            next_run: next,
            last_scheduled: at.get(&name).cloned(),
            secrets: names.into_iter().map(|n| SecretState { set: ctx.secrets.get(&secret_id(&n)).is_some(), name: n }).collect(),
            name,
        });
    }
    out
}
pub fn get(ctx: &Ctx, rt: &Rt, name: &str) -> ApiResult<Pipeline> {
    list(ctx, rt).into_iter().find(|p| p.name == name).ok_or_else(|| not_found("Pipeline", &format!("{name} (add it under \"pipelines:\" in koy.yaml)")))
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct StepInput {
    pub id: Option<String>,
    pub name: Option<String>,
    pub run: String,
    pub agent: Option<String>,
    pub timeout: Option<f64>,
    pub secrets: Option<Vec<String>>,
}
#[derive(Deserialize, Default)]
#[serde(default)]
pub struct PipelineInput {
    pub description: Option<String>,
    pub steps: Vec<StepInput>,
}

/// Create or replace a pipeline (written to koy.yaml, comments and other keys kept). Changed steps need approval again.
pub fn save(ctx: &Ctx, rt: &Rt, name: &str, p: PipelineInput) -> ApiResult<Pipeline> {
    if !crate::re!(r"(?i)^[a-z0-9][a-z0-9_-]{0,39}$").is_match(name) {
        return Err(bad_request("BAD_PIPELINE_NAME", "A pipeline name is letters, numbers, - and _ (up to 40)"));
    }
    let steps: Vec<&StepInput> = p.steps.iter().filter(|s| !s.run.trim().is_empty()).collect();
    if steps.is_empty() {
        return Err(bad_request("PIPELINE_NEEDS_STEPS", "A pipeline needs at least one step with a command"));
    }
    let mut ids: Vec<String> = vec![];
    let mut clean: Vec<serde_yaml::Value> = vec![];
    for (i, s) in steps.iter().enumerate() {
        let base = s.id.as_deref().map(str::trim).filter(|x| !x.is_empty()).or(s.name.as_deref().map(str::trim).filter(|x| !x.is_empty())).map(str::to_string).unwrap_or_else(|| format!("step-{}", i + 1));
        let slug = crate::re!(r"[^a-z0-9]+").replace_all(&base.to_lowercase(), "-").into_owned();
        let slug = slug.trim_matches('-');
        let mut id = take(slug, 30).to_string();
        if id.is_empty() {
            id = format!("step-{}", i + 1);
        }
        while ids.contains(&id) {
            id = format!("{id}-{}", i + 1);
        }
        ids.push(id.clone());
        let secrets: Vec<String> = s.secrets.iter().flatten().map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect();
        if let Some(bad) = secrets.iter().find(|x| !secret_name_ok(x)) {
            return Err(bad_request("BAD_SECRET_NAME", format!("\"{bad}\" isn't a secret name (UPPER_CASE, e.g. NPM_TOKEN)")));
        }
        let mut m = serde_yaml::Mapping::new();
        m.insert("id".into(), id.into());
        let nm = s.name.as_deref().map(str::trim).filter(|x| !x.is_empty()).unwrap_or(s.run.trim());
        m.insert("name".into(), take(nm, 120).into());
        m.insert("run".into(), s.run.trim().into());
        m.insert("agent".into(), s.agent.as_deref().map(str::trim).filter(|x| !x.is_empty()).unwrap_or("aiops").into());
        if let Some(t) = s.timeout.filter(|t| *t != 0.0) {
            m.insert("timeout".into(), (t.round().clamp(1.0, 240.0) as i64).into());
        }
        if !secrets.is_empty() {
            m.insert("secrets".into(), serde_yaml::Value::Sequence(secrets.into_iter().map(Into::into).collect()));
        }
        clean.push(serde_yaml::Value::Mapping(m));
    }
    let old_schedule = crate::koy_yaml::read(&rt.root()).and_then(|d| d.get("pipelines")?.get(name)?.get("schedule").cloned());
    let mut m = serde_yaml::Mapping::new();
    m.insert("description".into(), p.description.as_deref().unwrap_or("").trim().into());
    if let Some(s) = old_schedule.filter(|s| !s.is_null()) {
        m.insert("schedule".into(), s);
    }
    m.insert("steps".into(), serde_yaml::Value::Sequence(clean));
    crate::koy_yaml::edit(&rt.root(), &["pipelines", name], Some(&serde_yaml::Value::Mapping(m)))?;
    get(ctx, rt, name)
}
pub fn remove(ctx: &Ctx, rt: &Rt, name: &str) -> ApiResult<Value> {
    get(ctx, rt, name)?;
    crate::koy_yaml::edit(&rt.root(), &["pipelines", name], None)?;
    rt.store.write(|d| {
        if let Some(m) = d.pipeline_schedules.as_mut() {
            m.remove(name);
        }
        if let Some(m) = d.pipeline_scheduled_at.as_mut() {
            m.remove(name);
        }
        if let Some(m) = d.approved_pipelines.as_mut() {
            m.remove(name);
        }
    });
    Ok(crate::types::ok())
}

/// Ready-made pipelines from the project's own scripts (package.json, Makefile) — a start the user edits.
pub fn suggest(ctx: &Ctx, rt: &Rt) -> Vec<Value> {
    let mut out: Vec<Value> = vec![];
    let scripts = crate::tools::package_scripts(&rt.root());
    let has = |k: &str| scripts.iter().any(|s| s == k);
    let npm = |k: &str| if k == "test" { "npm test".to_string() } else { format!("npm run {k}") };
    let checks: Vec<&str> = ["lint", "typecheck", "test", "build"].into_iter().filter(|k| has(k)).collect();
    if !checks.is_empty() {
        out.push(json!({ "name": "checks", "description": "The project's checks, in order: stops at the first failure",
            "steps": checks.iter().map(|k| json!({ "name": crate::util::capitalize(k), "run": npm(k), "agent": if *k == "build" { "aiops" } else { "quality" } })).collect::<Vec<_>>() }));
    }
    if let Some(deploy) = ["deploy", "release", "publish"].into_iter().find(|k| has(k)) {
        let mut steps: Vec<Value> = checks.iter().filter(|k| **k != "build").map(|k| json!({ "name": k, "run": npm(k), "agent": "quality" })).collect();
        if has("build") {
            steps.push(json!({ "name": "Build", "run": npm("build"), "agent": "aiops" }));
        }
        steps.push(json!({ "name": crate::util::capitalize(deploy), "run": npm(deploy), "agent": "aiops" }));
        out.push(json!({ "name": deploy, "description": format!("Checks, then `{}`", npm(deploy)), "steps": steps }));
    }
    if out.is_empty() && rt.root().join("Makefile").exists() {
        out.push(json!({ "name": "checks", "description": "make test", "steps": [{ "name": "Tests", "run": "make test", "agent": "quality" }] }));
    }
    let existing: Vec<String> = list(ctx, rt).into_iter().map(|p| p.name).collect();
    out.into_iter().filter(|s| !existing.contains(&crate::util::js_str(&s["name"]))).collect()
}

/// Set or clear a pipeline's schedule in the app (overrides koy.yaml). Scheduling a pipeline approves its commands.
pub fn set_schedule(ctx: &Ctx, rt: &Rt, name: &str, cron: Option<&str>) -> ApiResult<Pipeline> {
    let p = get(ctx, rt, name)?;
    let cron = cron.map(str::trim).filter(|c| !c.is_empty());
    if let Some(c) = cron {
        crate::cron::parse_cron(c).map_err(|e| bad_request("BAD_SCHEDULE", e))?;
    }
    rt.store.write(|d| {
        d.pipeline_schedules.get_or_insert_with(Default::default).insert(name.into(), cron.map(str::to_string));
        // From now on: a slot that passed before scheduling doesn't count as missed.
        d.pipeline_scheduled_at.get_or_insert_with(Default::default).insert(name.into(), now_iso());
        if cron.is_some() {
            d.approved_pipelines.get_or_insert_with(Default::default).insert(name.into(), hash(&p.steps));
        }
    });
    get(ctx, rt, name)
}
/// A secret pipeline steps get as an environment variable: typed once, stored encrypted, never returned.
pub fn set_secret(ctx: &Ctx, name: &str, value: Option<&str>) -> ApiResult<()> {
    if !secret_name_ok(name) {
        return Err(bad_request("BAD_SECRET_NAME", "Secret names are UPPER_CASE (e.g. RELEASES_TOKEN)"));
    }
    match value.map(str::trim).filter(|v| !v.is_empty()) {
        Some(v) => {
            ctx.secrets.set(&secret_id(name), v).map_err(|e| crate::errors::internal(e.to_string()))?;
            register_secret(v);
        }
        None => ctx.secrets.delete(&secret_id(name)),
    }
    Ok(())
}

/// Every minute: start each scheduled pipeline whose time has come (or came while KOY was closed — once).
pub fn tick(ctx: &Ctx, rt: &Rt) {
    for p in list(ctx, rt) {
        let Some(schedule) = &p.schedule else { continue };
        let last = rt.store.read(|d| d.pipeline_scheduled_at.as_ref().and_then(|m| m.get(&p.name).cloned()));
        let Some(last) = last else {
            rt.store.write(|d| {
                d.pipeline_scheduled_at.get_or_insert_with(Default::default).insert(p.name.clone(), now_iso());
            });
            continue; // counts from the first time KOY sees the schedule
        };
        let Some(since) = chrono::DateTime::parse_from_rfc3339(&last).ok().map(|d| d.with_timezone(&chrono::Local)) else { continue };
        let Ok(Some(due)) = crate::cron::due_since(schedule, since, chrono::Local::now()) else { continue };
        rt.store.write(|d| {
            d.pipeline_scheduled_at.get_or_insert_with(Default::default).insert(p.name.clone(), crate::util::iso_ms(due.timestamp_millis()));
        });
        if !p.approved {
            crate::settings::notify(ctx, "warning", &format!("The \"{}\" pipeline is scheduled but its commands changed — approve it (Manage Agents → Pipelines)", p.name), rt.name());
            continue;
        }
        if rt.store.read(|d| d.pipeline_runs.iter().flatten().any(|r| r.pipeline == p.name && r.status == "running")) {
            continue;
        }
        match start(ctx, rt, &p.name, false, None, None, None, &EventMeta::default().actor("schedule")) {
            Ok(run) => {
                if let Some(t) = &run.task_id {
                    crate::tasks::log_event(rt, t, "pipeline.scheduled", &format!("Scheduled run ({}) for {}", p.schedule_text.clone().unwrap_or_default(), due.format("%Y-%m-%d %H:%M")), "schedule");
                }
                crate::settings::notify(ctx, "info", &format!("Started the scheduled \"{}\" pipeline ({})", p.name, run.id), rt.name());
            }
            Err(e) => crate::settings::notify(ctx, "warning", &format!("The scheduled \"{}\" pipeline couldn't start: {}", p.name, e.message), rt.name()),
        }
    }
}

pub fn history(rt: &Rt) -> Vec<PipelineRun> {
    rt.store.read(|d| d.pipeline_runs.iter().flatten().rev().take(50).cloned().collect())
}
pub fn run_(rt: &Rt, id: &str) -> ApiResult<PipelineRun> {
    rt.store.read(|d| d.pipeline_runs.iter().flatten().find(|x| x.id == id).cloned()).ok_or_else(|| not_found("Pipeline run", id))
}

/// Start a run (in the background). `approve` records your approval of these steps; without it a pipeline you haven't
/// approved is refused (409 PIPELINE_APPROVAL_REQUIRED, listing the commands). `only` / `from` pick the steps.
#[allow(clippy::too_many_arguments)]
pub fn start(ctx: &Ctx, rt: &Rt, name: &str, approve: bool, only: Option<String>, from: Option<String>, session_id: Option<String>, meta: &EventMeta) -> ApiResult<PipelineRun> {
    crate::trust::require_agent_access(ctx, rt)?;
    let p = get(ctx, rt, name)?;
    if !p.approved {
        if !approve {
            return Err(conflict(
                "PIPELINE_APPROVAL_REQUIRED",
                format!("Approve the \"{name}\" pipeline first — it runs these commands in {}:\n{}", rt.root_str(), p.steps.iter().enumerate().map(|(i, s)| format!("{}. {}: {}", i + 1, s.name, s.run)).collect::<Vec<_>>().join("\n")),
            )
            .details(json!({ "steps": p.steps })));
        }
        rt.store.write(|d| {
            d.approved_pipelines.get_or_insert_with(Default::default).insert(name.into(), hash(&p.steps));
        });
    }
    if rt.store.read(|d| d.pipeline_runs.iter().flatten().any(|r| r.pipeline == name && r.status == "running")) {
        return Err(conflict("PIPELINE_RUNNING", format!("\"{name}\" is already running")));
    }
    let pick = |id: &Option<String>| -> ApiResult<i64> {
        let Some(id) = id.as_deref().filter(|s| !s.is_empty()) else { return Ok(-1) };
        p.steps.iter().position(|s| s.id == id).map(|i| i as i64).ok_or_else(|| bad_request("UNKNOWN_STEP", format!("\"{name}\" has no step \"{id}\" — steps: {}", p.steps.iter().map(|s| s.id.clone()).collect::<Vec<_>>().join(", "))))
    };
    let o = pick(&only)?;
    let f = pick(&from)?.max(0);
    let steps: Vec<PipelineRunStep> = p
        .steps
        .iter()
        .enumerate()
        .map(|(i, s)| PipelineRunStep {
            id: s.id.clone(),
            name: s.name.clone(),
            status: if (o >= 0 && i as i64 == o) || (o < 0 && i as i64 >= f) { "pending".into() } else { "skipped".into() },
            task_id: None,
            seconds: None,
            tail: None,
        })
        .collect();
    let chain = steps.iter().filter(|s| s.status == "pending").map(|s| s.name.clone()).collect::<Vec<_>>().join(" → ");
    let suffix = only.as_ref().map(|o| format!(" — {o}")).or_else(|| from.as_ref().map(|f| format!(" from {f}"))).unwrap_or_default();
    let parent = crate::tasks::start_run(ctx, rt, crate::tasks::RunStart { role: "aiops".into(), goal: format!("Pipeline {name}{suffix}"), parent_id: None, events: vec![("pipeline.start".into(), chain.clone())] }, meta);
    let run = rt.store.write(|d| {
        d.seq += 1;
        let run = PipelineRun { id: format!("P-{}", d.seq), pipeline: name.into(), status: "running".into(), started_at: now_iso(), finished_at: None, task_id: Some(parent.id.clone()), steps, message: None };
        let runs = d.pipeline_runs.get_or_insert_with(Vec::new);
        runs.push(run.clone());
        if runs.len() > 100 {
            let n = runs.len() - 100;
            runs.drain(..n);
        }
        run
    });
    say(ctx, rt, session_id.as_deref(), &format!("▶ **{name}** ({}) — {chain}", run.id));
    let token = rt.stop.child_token();
    rt.pipeline_procs.lock().insert(run.id.clone(), token.clone());
    let (ctx2, rt2, meta2, id) = (ctx.clone(), rt.clone(), meta.clone(), run.id.clone());
    tokio::spawn(async move {
        execute(&ctx2, &rt2, &id, &p, session_id, &meta2, token).await;
        rt2.pipeline_procs.lock().remove(&id);
    });
    Ok(run)
}

pub fn cancel(rt: &Rt, id: &str) -> ApiResult<PipelineRun> {
    let r = run_(rt, id)?;
    if r.status != "running" {
        return Ok(r);
    }
    let r = with_run(rt, id, |r| {
        r.status = "cancelled".into();
        r.message = Some("Cancelled".into());
        r.finished_at = Some(now_iso());
    })
    .unwrap();
    if let Some(t) = rt.pipeline_procs.lock().get(id) {
        t.cancel();
    }
    Ok(r)
}

fn with_run<R>(rt: &Rt, id: &str, f: impl FnOnce(&mut PipelineRun) -> R) -> Option<PipelineRun> {
    rt.store.write(|d| {
        let r = d.pipeline_runs.iter_mut().flatten().find(|x| x.id == id)?;
        f(r);
        Some(r.clone())
    })
}
fn say(ctx: &Ctx, rt: &Rt, session_id: Option<&str>, text: &str) {
    if let Some(s) = session_id {
        crate::chat::post_update(ctx, rt, s, text, vec![]);
    }
}

async fn execute(ctx: &Ctx, rt: &Rt, run_id: &str, p: &Pipeline, session_id: Option<String>, meta: &EventMeta, token: CancellationToken) {
    let key = crate::memory::project_key(&rt.root_str());
    let pm = meta.project(&rt.id);
    let status = |rt: &Rt| run_(rt, run_id).map(|r| r.status).unwrap_or_default();
    let ids: Vec<String> = run_(rt, run_id).map(|r| r.steps.iter().filter(|s| s.status == "pending").map(|s| s.id.clone()).collect()).unwrap_or_default();
    let parent_id = run_(rt, run_id).ok().and_then(|r| r.task_id);
    for sid in ids {
        if status(rt) != "running" {
            break;
        }
        let Some(def) = p.steps.iter().find(|s| s.id == sid) else { continue };
        let t = crate::tasks::start_run(ctx, rt, crate::tasks::RunStart { role: def.agent.clone(), goal: format!("{} › {}", p.name, def.name), parent_id: parent_id.clone(), events: vec![("pipeline.step".into(), format!("$ {}", def.run))] }, meta);
        with_run(rt, run_id, |r| {
            if let Some(st) = r.steps.iter_mut().find(|s| s.id == sid) {
                st.status = "running".into();
                st.task_id = Some(t.id.clone());
            }
        });
        ctx.bus.emit("pipeline.step", json!({ "runId": run_id, "pipeline": p.name, "step": sid, "status": "running", "taskId": t.id }), &pm);
        let started = Instant::now();
        let (code, tail) = exec(ctx, rt, run_id, def, &t.id, &token).await;
        let seconds = started.elapsed().as_secs_f64().round() as i64;
        let running = status(rt) == "running";
        // Exit 78: done, and nothing more to do (the remaining steps are skipped, the run counts as passed).
        let nothing = code == EXIT_NOTHING_TO_DO && running;
        let ok = (code == 0 || nothing) && running;
        let st_status = if ok { "done" } else { "failed" };
        with_run(rt, run_id, |r| {
            if let Some(st) = r.steps.iter_mut().find(|s| s.id == sid) {
                st.seconds = Some(seconds);
                st.tail = Some(crate::util::tail(&tail, 1500).to_string());
                st.status = st_status.into();
            }
        });
        let last_lines = |n: usize| {
            let ls: Vec<&str> = tail.split('\n').filter(|l| !l.is_empty()).collect();
            ls[ls.len().saturating_sub(n)..].join(" · ")
        };
        crate::tasks::finish_run(ctx, rt, &t.id, crate::tasks::RunFinish {
            ok,
            summary: format!("{} {} ({}, exit {code})\n\n{}", if ok { "✓" } else { "✖" }, def.name, fmt(seconds), crate::util::tail(&tail, 3000)),
            commands: Some(vec![def.run.clone()]),
            findings: Some(if ok { vec![] } else { vec![take(&last_lines(3), 300).to_string()] }),
            events: vec![],
        }, meta);
        ctx.bus.emit("pipeline.step", json!({ "runId": run_id, "pipeline": p.name, "step": sid, "status": st_status, "taskId": t.id, "seconds": seconds }), &pm);
        // What KOY learns: a step that works is a skill of its agent; a failure is a lesson with the error.
        if ok {
            crate::memory::learn_skill(ctx, &key, &def.agent, &format!("Pipeline \"{}\" › {}: `{}` works (about {})", p.name, def.name, def.run, fmt(seconds)));
        } else if running {
            crate::memory::learn_lesson(ctx, &key, &def.agent, &format!("Pipeline \"{}\" › {} (`{}`) failed: {}", p.name, def.name, def.run, take(&last_lines(2), 220)));
        }
        // A step that pushed something asks AIOps to watch it on GitHub: a "::koy-watch <sha> <label>" line in its output.
        if ok {
            for m in crate::re!(r"(?m)^::koy-watch ([0-9a-f]{7,40}) (.+)$").captures_iter(&tail) {
                let (sha, label) = (m[1].to_string(), m[2].trim().to_string());
                let o = crate::aiops::WatchOpts { r#ref: None, sha: Some(sha), label: Some(label.clone()), timeout_min: None, session_id: session_id.clone(), parent_id: parent_id.clone() };
                if let Err(e) = crate::aiops::watch(ctx, rt, o, meta).await {
                    crate::tasks::log_event(rt, &t.id, "aiops.error", &format!("AIOps couldn't watch {label}: {}", e.message), "aiops");
                }
            }
        }
        say(ctx, rt, session_id.as_deref(), &format!("{} **{}** — {}{}", if ok { "✓" } else { "✖" }, def.name, fmt(seconds), if ok { String::new() } else { format!(", exit {code}\n```\n{}\n```", crate::util::tail(&tail, 1200)) }));
        if nothing {
            let msg = tail.split('\n').map(str::trim).filter(|l| !l.is_empty()).last().map(|l| crate::re!(r"^[\w-]+: ").replace(l, "").into_owned()).unwrap_or_else(|| "Nothing to do".into());
            with_run(rt, run_id, |r| {
                r.status = "done".into();
                r.message = Some(msg);
                for x in r.steps.iter_mut().filter(|x| x.status == "pending") {
                    x.status = "skipped".into();
                }
            });
            break;
        }
        if !ok {
            with_run(rt, run_id, |r| {
                if r.status == "running" {
                    r.status = "failed".into();
                    r.message = Some(format!("{} failed (exit {code}) — fix it, then run again with --from {}", def.name, def.id));
                }
                for x in r.steps.iter_mut().filter(|x| x.status == "pending") {
                    x.status = "skipped".into();
                }
            });
            break;
        }
    }
    let run = with_run(rt, run_id, |r| {
        if r.status == "running" {
            r.status = "done".into();
            let n = r.steps.iter().filter(|s| s.status == "done").count();
            r.message = Some(format!("All {n} step{} passed", crate::util::plural(n)));
        }
        r.finished_at = Some(now_iso());
    });
    let Some(run) = run else { return };
    let message = run.message.clone().unwrap_or_default();
    if let Some(tid) = &run.task_id {
        crate::tasks::finish_run(ctx, rt, tid, crate::tasks::RunFinish {
            ok: run.status == "done",
            summary: format!("{}: {message}\n{}", p.name, run.steps.iter().map(|s| format!("- {}: {}{}", s.name, s.status, s.seconds.map(|x| format!(" ({})", fmt(x))).unwrap_or_default())).collect::<Vec<_>>().join("\n")),
            commands: Some(p.steps.iter().filter(|s| run.steps.iter().any(|x| x.id == s.id && x.status == "done")).map(|s| s.run.clone()).collect()),
            findings: None,
            events: vec![],
        }, meta);
    }
    ctx.bus.emit("pipeline.finished", json!({ "runId": run.id, "pipeline": p.name, "status": run.status }), &pm);
    say(ctx, rt, session_id.as_deref(), &format!("{} **{}** {}: {message}", if run.status == "done" { "✓" } else { "✖" }, p.name, run.status));
}

/// One step: the command in the project folder, output streamed into the step's task (secrets scrubbed).
async fn exec(ctx: &Ctx, rt: &Rt, run_id: &str, s: &Step, task_id: &str, token: &CancellationToken) -> (i32, String) {
    let (bin, args, env) = crate::tools::pipeline_spawn_args(crate::config::platform(), &s.run);
    // The step's secrets, as environment variables (redacted from everything it prints).
    let mut secrets = vec![];
    for n in &s.secrets {
        match ctx.secrets.get(&secret_id(n)) {
            Some(v) => {
                register_secret(&v);
                secrets.push((n.clone(), v));
            }
            None => return (1, format!("The secret {n} isn't set — add it in Manage Agents → Pipelines (it is stored encrypted and never shown again).")),
        }
    }
    let mut c = tokio::process::Command::new(&bin);
    c.args(&args).current_dir(rt.root()).env_clear().stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    for (k, v) in env.iter().chain(secrets.iter()) {
        c.env(k, v);
    }
    c.env("KOY_PIPELINE", format!("{run_id}:{}", s.id));
    #[cfg(unix)]
    c.process_group(0);
    let mut child = match c.spawn() {
        Ok(ch) => ch,
        Err(e) => return (127, e.to_string()),
    };
    let pid = child.id();
    let (mut so, mut se) = (child.stdout.take().unwrap(), child.stderr.take().unwrap());
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
    let tx2 = tx.clone();
    tokio::spawn(async move {
        let mut b = [0u8; 8192];
        while let Ok(n) = so.read(&mut b).await {
            if n == 0 || tx.send(b[..n].to_vec()).is_err() {
                break;
            }
        }
    });
    tokio::spawn(async move {
        let mut b = [0u8; 8192];
        while let Ok(n) = se.read(&mut b).await {
            if n == 0 || tx2.send(b[..n].to_vec()).is_err() {
                break;
            }
        }
    });
    let mut out = String::new();
    let mut pending = String::new();
    let mut last = Instant::now() - Duration::from_secs(2);
    // Every line reaches the step's activity log (blank lines dropped, in chunks; nothing skipped), at most every second.
    let flush = |pending: &mut String, last: &mut Instant, force: bool| {
        if pending.trim().is_empty() || (!force && last.elapsed() < Duration::from_secs(1)) {
            return;
        }
        let cut = if force { pending.len() } else { pending.rfind('\n').map(|i| i + 1).unwrap_or(0) };
        if cut == 0 {
            return;
        }
        let chunk: String = pending.drain(..cut).collect();
        *last = Instant::now();
        let lines: Vec<String> = redact_secrets(&chunk).split('\n').map(|l| l.trim_end().to_string()).filter(|l| !l.trim().is_empty()).collect();
        for c in lines.chunks(40) {
            crate::tasks::log_event(rt, task_id, "pipeline.output", take(&c.join("\n"), 6000), &s.agent);
        }
    };
    let limit = tokio::time::sleep(Duration::from_secs_f64(s.timeout_min * 60.0));
    tokio::pin!(limit);
    let mut stopped: Option<&str> = None;
    let kill = |sig: i32| {
        #[cfg(unix)]
        if let Some(p) = pid {
            unsafe {
                libc::kill(-(p as i32), sig);
            }
        }
        #[cfg(not(unix))]
        let _ = sig;
    };
    loop {
        tokio::select! {
            d = rx.recv() => match d {
                Some(d) => {
                    let t = String::from_utf8_lossy(&d).into_owned();
                    out.push_str(&t);
                    if out.len() > 40_000 {
                        out = crate::util::tail(&out, 20_000).to_string();
                    }
                    pending.push_str(&t);
                    flush(&mut pending, &mut last, false);
                }
                None => break,
            },
            _ = &mut limit, if stopped.is_none() => { stopped = Some("timeout"); kill(15); #[cfg(not(unix))] { let _ = child.start_kill(); } }
            _ = token.cancelled(), if stopped.is_none() => { stopped = Some("SIGTERM"); kill(15); #[cfg(not(unix))] { let _ = child.start_kill(); } }
        }
    }
    let st = child.wait().await.ok();
    flush(&mut pending, &mut last, true);
    let code = st.and_then(|s| s.code()).unwrap_or(if stopped.is_some() { 124 } else { 1 });
    let code = if stopped.is_some() && code == 0 { 124 } else { code };
    let note = match stopped {
        Some("SIGTERM") => "\n(stopped: SIGTERM)".to_string(),
        Some(_) => format!("\n(stopped: SIGTERM — the {} minute limit)", s.timeout_min),
        None => String::new(),
    };
    (code, redact_secrets(&format!("{}{note}", crate::util::tail(&out, 20_000))))
}
