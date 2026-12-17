//! Multi-step agent runs (/troubleshoot, /improve): every agent step is a normal KOY task — routed, sandboxed in a
//! worktree, approved by you — and each step gets the earlier steps' results as context. Human checkpoints pause the run.
//!
//! A run is kept in the project's store; the engine works on a copy and writes it back. One engine pass per run at a
//! time (a per-run lock); a cancel from outside is never overwritten by a pass still going.

use crate::context::Ctx;
use crate::errors::{bad_request, conflict, not_found, ApiResult};
use crate::events::{on_events, EventMeta};
use crate::project::Rt;
use crate::types::*;
use crate::util::{now_iso, take};
use parking_lot::Mutex;
use serde_json::json;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Agent,
    Human,
    Notify,
    Collect,
    Report,
}
struct StepDef {
    id: String,
    label: String,
    kind: Kind,
    agent: Option<String>,
}
fn sd(id: &str, label: &str, kind: Kind, agent: Option<&str>) -> StepDef {
    StepDef { id: id.into(), label: label.into(), kind, agent: agent.map(str::to_string) }
}
type Opts = BTreeMap<String, String>;

pub const LOOPS: &[&str] = &["troubleshoot", "improve"];

/// KOY's plan for each loop.
fn plan_steps(loop_key: &str, o: &Opts) -> Option<Vec<StepDef>> {
    let has = |k: &str| o.get(k).is_some_and(|v| !v.is_empty());
    match loop_key {
        // /troubleshoot <issue>: collect (issue + CI logs) → locate → diagnose & fix → verify (fix rounds) → report.
        // /troubleshoot (no issue): scan this project → the same steps → report in chat.
        "troubleshoot" => {
            let collect = if has("incident") {
                "Incident from the Monitor"
            } else if has("issue") {
                "Collect (issue, CI logs)"
            } else if has("security") {
                "Security scan (npm audit, Dependabot)"
            } else {
                "Scan the project (checks, risks)"
            };
            let mut v = vec![sd("collect", collect, Kind::Collect, None)];
            // An incident is the Incident Manager's (AIOps): triage first, the post-mortem once it is fixed.
            if has("incident") {
                v.push(sd("triage", "Triage (AIOps › Incident Manager)", Kind::Agent, Some("incident")));
            }
            v.push(sd("locate", "Locate (Explore)", Kind::Agent, Some("explore")));
            v.push(sd("repair", "Diagnose & fix (Troubleshooter)", Kind::Agent, Some("troubleshoot")));
            v.push(sd("verify", "Check (Quality)", Kind::Agent, Some("quality")));
            if has("incident") {
                v.push(sd("postmortem", "Post-mortem (AIOps › Incident Manager)", Kind::Agent, Some("incident")));
            }
            v.push(sd("report", if has("issue") { "Report on the issue" } else { "Report in chat" }, Kind::Report, None));
            Some(v)
        }
        // /improve: Analytics and the GitHub Agent collect → Explore's sub-agents (Analytics → Researcher → Product
        // Owner → Business Analyst) → Explore decides → the Troubleshooter fixes the LOW-risk items → Quality checks →
        // the GitHub Agent reports.
        "improve" => Some(vec![
            sd("usage", "Collect usage (Analytics)", Kind::Collect, None),
            sd("signals", "Collect issues & vulnerabilities (GitHub Agent)", Kind::Collect, None),
            sd("analyze", "Analyze usage (Explore › Analytics)", Kind::Agent, Some("analytics")),
            sd("research", "Research (Explore › Researcher)", Kind::Agent, Some("research")),
            sd("prioritise", "Rank the backlog (Explore › Product Owner)", Kind::Agent, Some("po")),
            sd("specify", "Specify features (Explore › Business Analyst)", Kind::Agent, Some("ba")),
            sd("decide", "Review the sub-agents' results and decide (Explore)", Kind::Agent, Some("explore")),
            sd("repair", "Fix the low-risk items (Troubleshooter)", Kind::Agent, Some("troubleshoot")),
            sd("verify", "Check (Quality)", Kind::Agent, Some("quality")),
            sd("report", "Report (AIOps › GitHub Agent)", Kind::Report, None),
        ]),
        _ => None,
    }
}
/// The agents a loop brings into the roster.
pub fn plan_agents(loop_key: &str) -> Vec<String> {
    match loop_key {
        "troubleshoot" => vec!["explore", "troubleshoot", "quality"],
        "improve" => vec!["analytics", "research", "po", "ba", "github", "troubleshoot", "quality"],
        _ => vec![],
    }
    .into_iter()
    .map(str::to_string)
    .collect()
}

/// Step briefs that differ in one loop.
fn loop_step_brief(loop_key: &str, base: &str, opts: &Opts) -> Option<String> {
    if loop_key == "troubleshoot" && opts.contains_key("security") {
        return match base {
            "repair" => Some("Bring every package in the scan to its patched version, in the lockfile: what package-lock.json pins is what counts, not the range in package.json. Follow the brief's steps for a vulnerable dependency, then run the tests and npm audit. KOY runs npm audit itself before it accepts your finish. If npm audit no longer reports them, change nothing and start your summary with \"WAIVE: <reason>\".".into()),
            "verify" => Some("Check the fix: run npm audit and the tests you are allowed to run, and review the change for regressions. A package from the scan that npm audit still reports is a failure. Start your finish summary with \"VERDICT: PASS\" or \"VERDICT: FAIL\" and list failures.".into()),
            _ => None,
        };
    }
    if loop_key != "improve" {
        return None;
    }
    Some(match base {
        "analyze" => "Analyze the USAGE signals in the context and report what to improve, with the numbers. Do not change anything.".into(),
        "research" => "Find opportunities and outdated or vulnerable dependencies for this project — on the web when you have web_search and read_page, else from its own files. Do not change anything.".into(),
        "prioritise" => "Update docs/BACKLOG.md (ranked, scored, LOW/HIGH risk), then end with the \"FEATURES TO SPECIFY:\" and \"LOW-RISK FIXES:\" lists. Change nothing else.".into(),
        "specify" => "Specify the Product Owner's \"FEATURES TO SPECIFY\" as PRD user stories in docs/PRD.md, with a mockup each in docs/mockups/. Change no code.".into(),
        "decide" => [
            "You lead four sub-agents — Analytics, the Researcher, the Product Owner and the Business Analyst — and their results are in the context.",
            "Review them as their lead: check each claim against its evidence and the code (read_file), drop what has none, resolve",
            "conflicts between them, and confirm or correct the Product Owner's ranking and LOW/HIGH risk calls. Edit docs/PRD.md only",
            "to fix something the Business Analyst got wrong. Finish with: \"DECISION:\" (what to do next and why, in a few lines),",
            "\"FEATURES FOR APPROVAL:\" (ID, title — or none), then \"LOW-RISK FIXES:\" — the final list the Troubleshooter will fix",
            "(ID, what, files), or \"LOW-RISK FIXES: none\". You decide; anything you leave out is not fixed.",
        ]
        .join(" "),
        "repair" => "Fix ONLY the items under \"LOW-RISK FIXES\" in Explore's decision — the smallest change for each, nothing else — then run the project's checks. If none can be fixed safely, change nothing and start your summary with \"WAIVE: <reason>\".".into(),
        _ => return None,
    })
}

/// One of the Product Owner's lists ("LOW-RISK FIXES:", "FEATURES TO SPECIFY:"): empty when it says none (or gave none).
pub fn po_list(summary: Option<&str>, heading: &str) -> Vec<String> {
    let re = fancy_regex::Regex::new(&format!(r"(?i){}:[ \t]*([\s\S]*?)(?:\n\s*\n|\n- finding:|\n[A-Z][A-Z -]+:|$)", regex::escape(heading))).unwrap();
    let s = summary.unwrap_or("");
    let Ok(Some(m)) = re.captures(s) else { return vec![] };
    let body = m.get(1).map(|x| x.as_str()).unwrap_or("");
    if crate::re!(r"(?i)^\s*(none|n/a|-)?\s*$|^\s*(none|n/a)\b").is_match(body) {
        return vec![];
    }
    body.split('\n').map(|l| crate::re!(r"^\s*[-*\d.)]+\s*").replace(l, "").trim().to_string()).filter(|l| !l.is_empty()).collect()
}
pub fn low_risk_fixes(summary: Option<&str>) -> Vec<String> {
    po_list(summary, "LOW-RISK FIXES")
}

/// What each step asks of its agent (the harness template supplies the how).
fn step_brief(base: &str) -> &'static str {
    match base {
        "requirements" => "Turn the brief into a structured requirements document: goal, acceptance criteria, out of scope, and OPEN QUESTIONS (write \"Open questions: none\" if there are none).",
        "tasks" => "Turn the requirements into a prioritised task list (T-1, T-2, …) with file hints, acceptance tests and effort, plus a short rollout note.",
        "explore" => "Research the codebase for this task: relevant files with line numbers, utilities to reuse, existing patterns. Do not change anything.",
        "plan" => "Design the implementation plan from the exploration results: numbered steps with file:line, constraints, edge cases. Do not write code. Mark anything unknown as TBD.",
        "implement" => "Implement the plan. Change only what the plan needs, then run the checks you are allowed to run.",
        "triage" => "TRIAGE the incident in the context: severity, impact, evidence, likely cause — write docs/incidents/<incident id>.md (Status: investigating). Do not change code.",
        "postmortem" => "Write the POST-MORTEM: update docs/incidents/<incident id>.md from the results in the context (root cause, fix, verification, what changes so it does not happen again). Do not change code.",
        "verify" => "Check the fix: run the tests and checks you are allowed to run, add a test for the problem when there is none, review the change for regressions. Start your finish summary with \"VERDICT: PASS\" or \"VERDICT: FAIL\" and list failures.",
        "review" => "Review the current changes on this branch for correctness, simplification and security. Put each issue in \"findings\" (prefix blocking ones with \"blocker:\").",
        "review-2" => "Second review pass: check that the earlier findings were fixed and nothing new broke. Put remaining issues in \"findings\".",
        "fix" => "Fix exactly the review findings in the context — nothing beyond them.",
        "observe" => "Observe the scope: collect the current state, errors and anything unusual. Do not change anything.",
        "analyze" => "Analyze the observations: is action needed? If yes, describe the minimal fix. Do not write code.",
        "act" => "Apply the minimal fix from the analysis.",
        "locate" => "Find the code involved in the reported problem (from the issue and logs in the context): files with line numbers, the failing test or command, related config. Do not change anything.",
        "diagnose" => "Find the root cause from the issue or scan, the logs and the located code — reproduce the failing check first. Describe the minimal fix as numbered steps with file:line. Do not write code. If the cause is outside the code (CI setup, secrets, flaky infrastructure), say so.",
        "repair" => "Diagnose the root cause from the issue or scan, the logs and the located code (reproduce the failing check first), then fix it with the smallest change and run the check again. If it can't or needn't be fixed in code, change nothing and start your summary with \"WAIVE: <reason>\".",
        _ => "",
    }
}

const ACTIVE_RUN: &[&str] = &["running", "awaiting-input"];
fn active(r: &LoopRun) -> bool {
    ACTIVE_RUN.contains(&r.status.as_str())
}
pub fn base_id(id: &str) -> String {
    crate::re!(r"@\d+$").replace(id, "").into_owned()
}
fn first_line(s: &str) -> &str {
    s.split('\n').next().unwrap_or("")
}

static LOCKS: LazyLock<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>> = LazyLock::new(Default::default);
fn lock_for(rt: &Rt, run_id: &str) -> Arc<tokio::sync::Mutex<()>> {
    LOCKS.lock().entry(format!("{}:{run_id}", rt.id)).or_default().clone()
}

pub fn init(ctx: &Ctx, rt: &Rt) {
    // Runs of loops that no longer exist (the AFLIZ loops were removed) are closed instead of waiting forever.
    rt.store.write(|d| {
        for r in d.loop_runs.iter_mut().flatten() {
            if active(r) && !LOOPS.contains(&r.loop_key.as_str()) {
                r.status = "cancelled".into();
                r.message = "This loop was removed from KOY IDE 2".into();
            }
        }
    });
    let (c2, w) = (ctx.clone(), Arc::downgrade(rt));
    on_events(ctx.bus.subscribe(), move |e| {
        let Some(rt) = w.upgrade() else { return };
        if e.project_id.as_deref() != Some(&rt.id) {
            return;
        }
        let ctx = c2.clone();
        match e.kind.as_str() {
            "task.statusChanged" => {
                let (id, to) = (e.str("taskId").unwrap_or("").to_string(), e.str("to").unwrap_or("").to_string());
                tokio::spawn(async move { on_task(&ctx, &rt, &id, &to).await });
            }
            "task.retried" => {
                let (id, retry, attempt) = (e.str("taskId").unwrap_or("").to_string(), e.str("retryId").unwrap_or("").to_string(), e.payload["attempt"].as_i64().unwrap_or(0));
                tokio::spawn(async move { on_retry(&ctx, &rt, &id, &retry, attempt).await });
            }
            _ => {}
        }
    });
    // Scheduled loops (koy.yaml → loops → <name> → schedule), checked every minute while the project is open.
    if ctx.cfg.env != crate::config::KoyEnv::Sandbox || std::env::var("KOY_PIPELINE_SCHEDULER").as_deref() == Ok("1") {
        let (ctx, w, stop) = (ctx.clone(), Arc::downgrade(rt), rt.stop.clone());
        tokio::spawn(async move {
            loop {
                tokio::select! { _ = tokio::time::sleep(Duration::from_secs(60)) => {}, _ = stop.cancelled() => return }
                let Some(rt) = w.upgrade() else { return };
                tick(&ctx, &rt, chrono::Local::now()).await;
                crate::github_report::tick(&ctx, &rt, chrono::Local::now()).await;
            }
        });
    }
}

pub struct Schedule {
    pub loop_key: String,
    pub schedule: String,
    pub options: Opts,
}
/// The project's scheduled loops: koy.yaml `loops: { improve: { schedule: '0 8 * * 1-5', options: { auto-merge: on } } }`.
pub fn schedules(rt: &Rt) -> Vec<Schedule> {
    let Some(doc) = crate::koy_yaml::read(&rt.root()) else { return vec![] };
    let Some(m) = doc.get("loops").and_then(|l| l.as_mapping()) else { return vec![] };
    let s = |v: &serde_yaml::Value| match v {
        serde_yaml::Value::String(s) => s.clone(),
        serde_yaml::Value::Number(n) => n.to_string(),
        serde_yaml::Value::Bool(b) => b.to_string(),
        _ => String::new(),
    };
    m.iter()
        .filter_map(|(k, v)| {
            let k = k.as_str()?;
            let schedule = v.get("schedule")?.as_str()?;
            LOOPS.contains(&k).then(|| Schedule {
                loop_key: k.into(),
                schedule: schedule.into(),
                options: v.get("options").and_then(|o| o.as_mapping()).map(|o| o.iter().map(|(a, b)| (s(a), s(b))).collect()).unwrap_or_default(),
            })
        })
        .collect()
}
pub async fn tick(ctx: &Ctx, rt: &Rt, now: chrono::DateTime<chrono::Local>) -> Vec<String> {
    let mut started = vec![];
    for s in schedules(rt) {
        let at = rt.store.read(|d| d.loop_scheduled_at.as_ref().and_then(|m| m.get(&s.loop_key).cloned()));
        let Some(at) = at else {
            // Counts from the first time KOY sees it.
            rt.store.write(|d| {
                d.loop_scheduled_at.get_or_insert_with(Default::default).insert(s.loop_key.clone(), crate::util::iso_ms(now.timestamp_millis()));
            });
            continue;
        };
        let Some(since) = chrono::DateTime::parse_from_rfc3339(&at).ok().map(|d| d.with_timezone(&chrono::Local)) else { continue };
        let Ok(Some(due)) = crate::cron::due_since(&s.schedule, since, now) else { continue };
        rt.store.write(|d| {
            d.loop_scheduled_at.get_or_insert_with(Default::default).insert(s.loop_key.clone(), crate::util::iso_ms(due.timestamp_millis()));
        });
        if rt.store.read(|d| d.loop_runs().iter().any(|r| r.loop_key == s.loop_key && active(r))) {
            continue;
        }
        match start(ctx, rt, &s.loop_key, "", s.options, None, &EventMeta::default().actor("schedule")).await {
            Ok(r) => started.push(r.id),
            Err(e) => crate::settings::notify(ctx, "warning", &format!("Scheduled /{} couldn't start: {}", s.loop_key, e.message), rt.name()),
        }
    }
    started
}

pub fn list(rt: &Rt) -> Vec<LoopRun> {
    rt.store.read(|d| d.loop_runs().iter().rev().cloned().collect())
}
pub fn get(rt: &Rt, id: &str) -> ApiResult<LoopRun> {
    rt.store.read(|d| d.loop_runs().iter().find(|x| x.id == id).cloned()).ok_or_else(|| not_found("Loop run", id))
}

/// Start a loop: its agents are added to the roster (so you can see and tune them) and step 1 starts.
pub async fn start(ctx: &Ctx, rt: &Rt, loop_key: &str, goal: &str, options: Opts, session_id: Option<String>, meta: &EventMeta) -> ApiResult<LoopRun> {
    let Some(steps) = plan_steps(loop_key, &options) else {
        return Err(bad_request("UNKNOWN_LOOP", format!("Unknown loop \"{loop_key}\" — one of {}", LOOPS.join(", "))));
    };
    let g = if !goal.is_empty() {
        goal.to_string()
    } else if let Some(t) = options.get("task").or(options.get("scope")).filter(|s| !s.is_empty()) {
        t.clone()
    } else if let Some(i) = options.get("issue").filter(|s| !s.is_empty()) {
        format!("issue #{i}")
    } else if loop_key == "troubleshoot" {
        "Scan this project for problems".into()
    } else if loop_key == "improve" {
        "Find what to improve next, fix the low-risk items, propose the rest".into()
    } else {
        String::new()
    };
    let g = g.trim().to_string();
    let agents = plan_agents(loop_key);
    // /improve is the sub-agents' work (Explore's and AIOps' teams): KOY Pro.
    if agents.iter().any(|a| ["po", "ba", "github", "analytics", "research"].contains(&a.as_str())) {
        crate::account::require(ctx, "subagents")?;
    }
    if !agents.is_empty() {
        crate::trust::require_agent_access(ctx, rt)?;
    }
    // Afliz-only agents (the Researcher, Analytics) join only on a computer with the Afliz signature; their steps are skipped otherwise.
    let mut needed = agents.clone();
    for a in steps.iter().filter_map(|s| s.agent.clone()) {
        if !needed.contains(&a) {
            needed.push(a);
        }
    }
    for a in &needed {
        if crate::agents::find(ctx, Some(rt), a).is_none() {
            let _ = crate::agents::set_enabled(ctx, Some(rt), a, true); // not on this computer: skipped
        }
    }
    let mut opts = options.clone();
    if meta.client.as_deref() == Some("cli") {
        opts.insert("via".into(), "cli".into());
    }
    let mut run = rt.store.write(|d| {
        d.seq += 1;
        let run = LoopRun {
            id: format!("L-{}", d.seq),
            loop_key: loop_key.into(),
            command: format!("/{loop_key}"),
            goal: if g.is_empty() { format!("/{loop_key}") } else { g.clone() },
            options: opts,
            status: "running".into(),
            message: "Starting".into(),
            session_id,
            created_at: now_iso(),
            updated_at: now_iso(),
            steps: steps.iter().map(|s| LoopStepRun { id: s.id.clone(), label: s.label.clone(), agent: s.agent.clone(), status: "pending".into(), task_id: None, summary: None, round: 1 }).collect(),
        };
        d.loop_runs.get_or_insert_with(Vec::new).push(run.clone());
        run
    });
    ctx.bus.emit("loop.started", json!({ "runId": run.id, "loop": loop_key }), &meta.project(&rt.id));
    let chain = run.steps.iter().map(|s| s.label.clone()).collect::<Vec<_>>().join(" → ");
    say(ctx, rt, &run, &format!("▶ **{}** started — {chain}", run.command), vec![]);
    let lock = lock_for(rt, &run.id);
    let _g = lock.lock().await;
    advance(ctx, rt, &mut run).await;
    Ok(run)
}

/// Continue past a human checkpoint (optionally with your answer / note, passed to the next steps).
pub async fn continue_run(ctx: &Ctx, rt: &Rt, id: &str, note: &str) -> ApiResult<LoopRun> {
    let lock = lock_for(rt, id);
    let _g = lock.lock().await;
    let mut run = get(rt, id)?;
    if run.status != "awaiting-input" {
        return Err(conflict("LOOP_NOT_WAITING", format!("{} is {}, not waiting for you", run.id, run.status)));
    }
    if let Some(step) = run.steps.iter_mut().find(|s| s.status == "waiting" && s.task_id.is_none()) {
        step.status = "done".into();
        step.summary = Some(if note.is_empty() { "Approved".into() } else { format!("You: {note}") });
    } else if !note.is_empty() {
        let n = run.steps.len();
        run.steps.push(LoopStepRun { id: format!("note-{n}"), label: "Your answer".into(), agent: None, status: "done".into(), task_id: None, summary: Some(note.into()), round: 1 });
    }
    run.status = "running".into();
    advance(ctx, rt, &mut run).await;
    Ok(run)
}
pub async fn cancel(ctx: &Ctx, rt: &Rt, id: &str) -> ApiResult<LoopRun> {
    let mut run = get(rt, id)?;
    if !active(&run) {
        return Ok(run);
    }
    // Marked at once (an engine pass that is still going sees it and stops), then finished under the lock.
    rt.store.write(|d| {
        if let Some(r) = d.loop_runs.iter_mut().flatten().find(|r| r.id == id) {
            r.status = "cancelled".into();
        }
    });
    if let Some(tid) = run.steps.iter().find(|s| ["running", "waiting"].contains(&s.status.as_str())).and_then(|s| s.task_id.clone()) {
        let _ = crate::tasks::cancel(ctx, rt, &tid, &EventMeta::default()); // already finished: fine
    }
    // Not under the run's lock: a pass that is busy (a scan, a collect) sees the cancel when it continues.
    run = get(rt, id)?;
    finish(ctx, rt, &mut run, "cancelled", "Cancelled");
    Ok(run)
}

// ── engine ─────────────────────────────────────────────────────────────────────────────────────────────────────────
fn def_of(run: &LoopRun, s: &LoopStepRun) -> StepDef {
    let b = base_id(&s.id);
    plan_steps(&run.loop_key, &run.options)
        .and_then(|v| v.into_iter().find(|d| d.id == b))
        .unwrap_or_else(|| StepDef { id: s.id.clone(), label: s.label.clone(), kind: if s.agent.is_some() { Kind::Agent } else { Kind::Human }, agent: s.agent.clone() })
}
/// Write the run back. A cancel made meanwhile wins: the run then stops here.
fn put(rt: &Rt, run: &mut LoopRun) {
    run.updated_at = now_iso();
    let stored = rt.store.write(|d| {
        let list = d.loop_runs.get_or_insert_with(Vec::new);
        match list.iter_mut().find(|r| r.id == run.id) {
            Some(r) => {
                if r.status == "cancelled" && run.status != "cancelled" && active(run) {
                    return Some(r.status.clone());
                }
                *r = run.clone();
                None
            }
            None => {
                list.push(run.clone());
                None
            }
        }
    });
    if let Some(s) = stored {
        run.status = s;
    }
}
fn cancelled_outside(rt: &Rt, run: &LoopRun) -> bool {
    active(run) && rt.store.read(|d| d.loop_runs().iter().any(|r| r.id == run.id && r.status == "cancelled"))
}
fn save(ctx: &Ctx, rt: &Rt, run: &mut LoopRun, message: Option<&str>) {
    if let Some(m) = message {
        run.message = m.to_string();
    }
    put(rt, run);
    ctx.bus.emit("loop.updated", json!({ "runId": run.id, "status": run.status, "message": run.message }), &EventMeta::default().project(&rt.id));
}
fn finish(ctx: &Ctx, rt: &Rt, run: &mut LoopRun, status: &str, message: &str) {
    // Cancelled meanwhile (from outside, while this pass was busy): that cancel already finished the run.
    if status != "cancelled" && cancelled_outside(rt, run) {
        run.status = "cancelled".into();
        return;
    }
    run.status = status.into();
    let leads: Vec<(String, String)> = run.options.iter().filter_map(|(k, v)| k.strip_prefix("task:").map(|l| (l.to_string(), v.clone()))).collect();
    for (lead, id) in leads {
        let decision = (lead == "explore").then(|| run.steps.iter().find(|s| s.id == "decide").and_then(|s| s.summary.clone())).flatten();
        let kids: Vec<String> = rt.store.read(|d| d.tasks.iter().filter(|t| t.parent_id.as_deref() == Some(&id)).map(|t| format!("- {} {}: {}", t.id, t.role, t.status)).collect());
        let mut summary = vec![decision.unwrap_or_else(|| format!("{} {status}: {message}", run.command)), String::new(), "Sub-agents' tasks:".into()];
        summary.extend(kids);
        let open = rt.store.read(|d| d.task(&id).is_some_and(|t| !crate::tasks::is_terminal(&t.status)));
        if open {
            crate::tasks::finish_run(ctx, rt, &id, crate::tasks::RunFinish { ok: status == "done", summary: summary.join("\n"), ..Default::default() }, &EventMeta::default());
        }
    }
    for s in run.steps.iter_mut() {
        if ["pending", "running", "waiting"].contains(&s.status.as_str()) {
            s.status = if status == "done" { "skipped".into() } else { "failed".into() };
        }
    }
    run.message = message.into();
    run.updated_at = now_iso();
    // Finishing always lands (it's how a cancel completes too).
    let copy = run.clone();
    rt.store.write(|d| {
        if let Some(r) = d.loop_runs.iter_mut().flatten().find(|r| r.id == copy.id) {
            *r = copy.clone();
        }
    });
    let m = EventMeta::default().project(&rt.id);
    ctx.bus.emit("loop.updated", json!({ "runId": run.id, "status": run.status, "message": run.message }), &m);
    ctx.bus.emit("loop.finished", json!({ "runId": run.id, "status": status }), &m);
    crate::settings::notify(ctx, if status == "done" { "info" } else { "warning" }, &format!("{} {} {status} — {message}", if status == "done" { "✓" } else { "⚠" }, run.command), rt.name());
    if run.loop_key == "improve" && status == "failed" {
        if let Some(c) = run.options.get("autoMerged") {
            let short = take(c, 7);
            crate::settings::notify(ctx, "warning", &format!("{} committed a low-risk fix ({short}) that didn't pass Quality — revert it with `git revert {short}` if needed", run.command), rt.name());
        }
    }
    // A troubleshoot that couldn't fix the issue still leaves its findings on the issue.
    if run.loop_key == "troubleshoot" && status == "failed" {
        if let (Some(repo), Some(n)) = (run.options.get("repo").cloned(), run.options.get("issue").and_then(|i| i.parse::<i64>().ok())) {
            let mut lines = vec![format!("### KOY IDE 2 troubleshooting ({}) — not fixed", run.id), String::new()];
            lines.extend(run.steps.iter().filter(|s| s.id != "collect").filter_map(|s| {
                let sum = s.summary.as_ref()?;
                Some(format!("- **{}**{}: {} — {}", s.label, if s.round > 1 { format!(" (round {})", s.round) } else { String::new() }, s.status, take(first_line(sum), 300)))
            }));
            lines.extend([String::new(), format!("Stopped: {message}")]);
            let ctx = ctx.clone();
            tokio::spawn(async move {
                let _ = crate::issues::comment(&ctx, &repo, n, &lines.join("\n")).await;
            });
        }
    }
    let icon = match status {
        "done" => "✓",
        "cancelled" => "■",
        _ => "✖",
    };
    say(ctx, rt, run, &format!("{icon} **{}** {status}: {message}", run.command), vec![]);
}
/// A scan or collect step is the Troubleshooter's work too: recorded as a finished task with its result.
fn record(ctx: &Ctx, rt: &Rt, run: &LoopRun, goal: &str, ok: bool, report: &str, findings: Vec<String>, role: &str, parent_id: Option<String>) -> Option<String> {
    Some(
        crate::tasks::record_run(ctx, rt, crate::tasks::RunRecord {
            role: role.into(),
            parent_id,
            goal: format!("{goal} — {}", run.command),
            ok,
            summary: report.into(),
            findings,
            loop_run_id: Some(run.id.clone()),
            events: vec![("loop.step".into(), format!("{}: {goal}", run.id), None)],
            model_id: None,
            started_at: None,
            running: false,
        }, &EventMeta::default())
        .id,
    )
}
fn say(ctx: &Ctx, rt: &Rt, run: &LoopRun, text: &str, actions: Vec<ChatAction>) {
    if let Some(s) = &run.session_id {
        crate::chat::post_update(ctx, rt, s, text, actions);
    }
}
fn act(command: String, label: &str) -> ChatAction {
    ChatAction { command, label: label.into() }
}
fn analytics_allowed(ctx: &Ctx, run: &LoopRun) -> bool {
    ctx.signature.has("analytics") && run.options.get("via").map(String::as_str) == Some("cli")
}

/// The parent agent's task for this run (Explore's, AIOps'): its sub-agents' tasks are its children, and it finishes
/// with the run — Explore's with its decision.
fn parent_task(ctx: &Ctx, rt: &Rt, run: &mut LoopRun, parent: &str) -> Option<String> {
    let k = format!("task:{parent}");
    if let Some(id) = run.options.get(&k) {
        return Some(id.clone());
    }
    let name = crate::agents::find(ctx, Some(rt), parent).map(|a| a.name).unwrap_or_else(|| parent.to_string());
    let subs: Vec<String> = crate::agents::roster(ctx, Some(rt)).into_iter().filter(|a| a.parent.as_deref() == Some(parent)).map(|a| a.name).collect();
    let t = crate::tasks::start_run(ctx, rt, crate::tasks::RunStart {
        role: parent.into(),
        goal: format!("{}: {name} — {}", run.command, if subs.is_empty() { "its sub-agents report here".to_string() } else { format!("{} report here", subs.join(", ")) }),
        parent_id: None,
        events: vec![("loop.step".into(), format!("{}: {name} leads {}", run.id, if subs.is_empty() { "its sub-agents".to_string() } else { subs.join(", ") }))],
    }, &EventMeta::default());
    run.options.insert(k, t.id.clone());
    Some(t.id)
}

/// The Troubleshooter's task in a `/troubleshoot security` run: npm audit decides when it is done.
pub fn security_fix(rt: &Rt, t: &Task) -> bool {
    t.role == "troubleshoot" && t.loop_run_id.as_ref().is_some_and(|id| rt.store.read(|d| d.loop_runs().iter().any(|r| &r.id == id && r.options.contains_key("security"))))
}
/// A step that may only look runs read-only: its agent's own brief may say otherwise (Explore keeps the PRD and TRD),
/// and what it writes would otherwise become a change to approve.
fn read_only_step(brief: &str) -> bool {
    brief.contains("Do not change anything")
}
/// Results so far, for the next agent.
fn context(run: &LoopRun) -> String {
    let opts: Vec<String> = run.options.iter().filter(|(k, _)| !["task", "scope"].contains(&k.as_str()) && !k.starts_with("task:")).map(|(k, v)| format!("--{k} {v}")).collect();
    let mut parts = vec![format!("Loop: {}{}", run.command, if opts.is_empty() { String::new() } else { format!(" {}", opts.join(" ")) }), format!("Goal: {}", run.goal)];
    parts.extend(run.steps.iter().filter(|s| s.status == "done").filter_map(|s| Some(format!("## {}{}\n{}", s.label, if s.round > 1 { format!(" (round {})", s.round) } else { String::new() }, s.summary.as_ref()?))));
    crate::util::tail(&parts.join("\n\n"), 12_000).to_string()
}
fn scope(rt: &Rt) -> Vec<String> {
    vec![if rt.root().join("src").exists() { "src/**".into() } else { "**".into() }]
}
fn step_summary(run: &LoopRun, id: &str) -> Option<String> {
    run.steps.iter().find(|s| s.id == id).and_then(|s| s.summary.clone())
}
fn set_step(run: &mut LoopRun, i: usize, status: &str, summary: Option<String>) {
    run.steps[i].status = status.into();
    if summary.is_some() {
        run.steps[i].summary = summary;
    }
}

/// Start the next pending step, skipping the ones this run doesn't need.
async fn advance(ctx: &Ctx, rt: &Rt, run: &mut LoopRun) {
    loop {
        if cancelled_outside(rt, run) {
            run.status = "cancelled".into();
        }
        if run.status != "running" {
            return;
        }
        let Some(i) = run.steps.iter().position(|s| s.status == "pending") else {
            let o = outcome(rt, run);
            return finish(ctx, rt, run, "done", &o);
        };
        let d = def_of(run, &run.steps[i]);
        let sid = run.steps[i].id.clone();
        // review: skip the fix (and pass 2) when the first review found nothing.
        if (sid == "fix" || sid == "review-2") && !has_findings(rt, run, "review") {
            set_step(run, i, "skipped", Some("No findings".into()));
            continue;
        }
        if sid == "review-2" && run.steps.iter().find(|s| s.id == "fix").map(|s| s.status.as_str()) != Some("done") {
            set_step(run, i, "skipped", None);
            continue;
        }
        if run.loop_key == "improve" {
            let po = step_summary(run, "prioritise");
            let decision = step_summary(run, "decide");
            // Analytics is Afliz's, from the CLI only; the Researcher needs the Afliz signature too.
            if (sid == "usage" || sid == "analyze") && !analytics_allowed(ctx, run) {
                let why = if ctx.signature.has("analytics") { "Analytics runs only from the afliz CLI (afliz improve)" } else { "Analytics is for Afliz's own development (Afliz signature)" };
                set_step(run, i, "skipped", Some(why.into()));
                continue;
            }
            if sid == "research" && !ctx.signature.has("research") {
                set_step(run, i, "skipped", Some("The Researcher is for Afliz's own development (Afliz signature)".into()));
                continue;
            }
            // No usage to analyze (sharing off, or nothing yet): Analytics sits this one out.
            if sid == "analyze" && run.options.get("usage").map(String::as_str) == Some("0") {
                set_step(run, i, "skipped", Some("No usage signals (Settings → Privacy)".into()));
                continue;
            }
            // No new features to specify: the Business Analyst sits this one out.
            if sid == "specify" && po_list(po.as_deref(), "FEATURES TO SPECIFY").is_empty() {
                set_step(run, i, "skipped", Some("No new features to specify".into()));
                continue;
            }
            // Nothing low-risk to fix: no fix and no check.
            if sid == "repair" && low_risk_fixes(decision.as_deref()).is_empty() {
                set_step(run, i, "skipped", Some("Explore chose no low-risk fixes".into()));
                for s in run.steps.iter_mut().filter(|s| s.status == "pending" && s.id.starts_with("verify")) {
                    s.status = "skipped".into();
                    s.summary = Some("Nothing fixed".into());
                }
                continue;
            }
        }
        if d.kind == Kind::Collect && run.loop_key == "improve" && sid == "usage" {
            let u = crate::signals::collect_usage(ctx, rt);
            run.options.insert("usage".into(), u.count.to_string());
            set_step(run, i, "done", Some(u.report.clone()));
            let parent = parent_task(ctx, rt, run, "explore");
            run.steps[i].task_id = record(ctx, rt, run, "Collect usage", true, &u.report, vec![], "analytics", parent);
            say(ctx, rt, run, &if u.consent { format!("Usage: {} tasks in the last 30 days", u.count) } else { "Usage: not collected — sharing is off (Settings → Privacy)".into() }, vec![]);
            save(ctx, rt, run, None);
            continue;
        }
        if d.kind == Kind::Collect && run.loop_key == "improve" {
            say(ctx, rt, run, "Collecting GitHub issues, pull requests, vulnerabilities and scanning alerts…", vec![]);
            let g = crate::signals::collect_github(ctx, rt).await;
            run.options.insert("issues".into(), g.issues.to_string());
            run.options.insert("pulls".into(), g.pulls.to_string());
            run.options.insert("vulnerabilities".into(), g.vulnerabilities.to_string());
            run.options.insert("scanning".into(), g.scanning.to_string());
            set_step(run, i, "done", Some(g.report.clone()));
            let parent = parent_task(ctx, rt, run, "aiops");
            run.steps[i].task_id = record(ctx, rt, run, "Collect GitHub issues and vulnerabilities", true, &g.report, vec![], "github", parent);
            say(ctx, rt, run, &format!("{} open issues · {} open pull requests · {} vulnerabilities · {} scanning alerts", g.issues, g.pulls, g.vulnerabilities, g.scanning), vec![]);
            save(ctx, rt, run, None);
            continue;
        }
        if d.kind == Kind::Report && run.loop_key == "improve" {
            report_improve(ctx, rt, run, i).await;
            continue;
        }
        if d.kind == Kind::Human {
            set_step(run, i, "waiting", None);
            run.status = "awaiting-input".into();
            let label = run.steps[i].label.clone();
            save(ctx, rt, run, Some(&format!("Waiting for you: {label}")));
            say(ctx, rt, run, &format!("**{}** — {label}. Read the results above, then continue (optionally with notes).", run.command), vec![act(format!("/loop continue {}", run.id), "Continue"), act(format!("/loop cancel {}", run.id), "Cancel loop")]);
            return;
        }
        if d.kind == Kind::Notify {
            let done: Vec<String> = run.steps.iter().filter(|s| s.status == "done").map(|s| s.label.clone()).collect();
            crate::settings::notify(ctx, "info", &format!("{}: {} done — {}", run.command, done.join(", "), run.goal), rt.name());
            set_step(run, i, "done", Some("Sent to KOY notifications (and Mail if connected in Settings)".into()));
            save(ctx, rt, run, None);
            continue;
        }
        if d.kind == Kind::Collect && run.options.contains_key("incident") {
            // AIOps › Monitor handed over an incident: it is the issue the Troubleshooter works from.
            let iid = run.options["incident"].clone();
            let inc = crate::monitor::incident(rt, &iid);
            let text = match &inc {
                Some(inc) => format!(
                    "INCIDENT {} ({}, seen {}× since {})\n{}\n\n{}{}",
                    inc.id,
                    inc.source,
                    inc.count,
                    inc.first_seen,
                    inc.title,
                    inc.detail,
                    if inc.attempts > 1 { format!("\n\nAn earlier fix didn't hold — this is attempt {}.", inc.attempts) } else { String::new() }
                ),
                None => format!("Incident {iid}"),
            };
            set_step(run, i, "done", Some(text.clone()));
            run.steps[i].task_id = record(ctx, rt, run, &format!("Incident {iid} from the Monitor"), true, &text, vec![], "monitor", None);
            run.goal = take(&format!("Fix: {}", inc.map(|x| x.title).unwrap_or(iid)), 600).to_string();
            save(ctx, rt, run, None);
            continue;
        }
        if d.kind == Kind::Collect && run.options.contains_key("security") {
            // Security: fixable vulnerabilities go to the agents; low / unfixable ones are waived (Dependabot alerts dismissed).
            say(ctx, rt, run, "Checking the project for known vulnerabilities (npm audit, Dependabot)…", vec![]);
            let repo = crate::scan::signed_in_repo(ctx, rt).await;
            let sec = crate::scan::scan_vulnerabilities(ctx, rt, crate::scan::dependabot(ctx, repo.clone())).await;
            let mut waived = vec![];
            if let Some(repo) = &repo {
                for v in sec.waive.iter().filter(|x| x.alert.is_some()) {
                    let n = v.alert.unwrap();
                    let why = if v.fixed_in.is_some() { format!("Waived by KOY IDE 2 ({}): low severity.", run.id) } else { format!("Waived by KOY IDE 2 ({}): no patched version available yet.", run.id) };
                    if crate::issues::dismiss_alert(ctx, repo, n, "tolerable_risk", &why).await.is_ok() {
                        waived.push(format!("{} #{n}", v.pkg)); // no permission: stays open, listed in the report
                    }
                }
            }
            // Couldn't check: never "no known vulnerabilities".
            if let (Some(e), true) = (&sec.audit_error, sec.fix.is_empty()) {
                set_step(run, i, "failed", Some(sec.report.clone()));
                run.steps[i].task_id = record(ctx, rt, run, "Security scan (npm audit, Dependabot)", false, &sec.report, vec![], "troubleshoot", None);
                return finish(ctx, rt, run, "failed", &format!("npm audit couldn't run: {e}"));
            }
            set_step(run, i, "done", Some(sec.report.clone()));
            let findings = sec.fix.iter().chain(sec.waive.iter()).map(|v| format!("{} ({}){}", v.pkg, v.severity, v.fixed_in.as_ref().map(|f| format!(" → {f}")).unwrap_or_default())).collect();
            run.steps[i].task_id = record(ctx, rt, run, "Security scan (npm audit, Dependabot)", true, &sec.report, findings, "troubleshoot", None);
            if !waived.is_empty() {
                say(ctx, rt, run, &format!("Waived {} Dependabot alert{}: {}", waived.len(), crate::util::plural(waived.len()), waived.join(", ")), vec![]);
            }
            if sec.fix.is_empty() {
                save(ctx, rt, run, None);
                let msg = if sec.waive.is_empty() { "No known vulnerabilities".to_string() } else { format!("Nothing to fix — {} waived", sec.waive.len()) };
                return finish(ctx, rt, run, "done", &msg);
            }
            run.goal = take(&format!("Upgrade vulnerable dependencies: {}", sec.fix.iter().map(|v| v.target()).collect::<Vec<_>>().join(", ")), 600).to_string();
            say(ctx, rt, run, &format!("{} to fix:\n{}", sec.fix.len(), sec.fix.iter().map(|v| format!("- {} ({})", v.target(), v.severity)).collect::<Vec<_>>().join("\n")), vec![]);
            save(ctx, rt, run, None);
            continue;
        }
        if d.kind == Kind::Collect && !run.options.contains_key("issue") {
            // No issue: scan the project; nothing wrong → done, otherwise the agents take it from the findings.
            say(ctx, rt, run, "Scanning the project — its checks (tests, lint, typecheck, build) and risks…", vec![]);
            let scan = crate::scan::scan_project(ctx, rt).await;
            set_step(run, i, "done", Some(scan.report.clone()));
            run.steps[i].task_id = record(ctx, rt, run, "Scan the project (tests, lint, typecheck, build, risks)", true, &scan.report, scan.problems.clone(), "troubleshoot", None);
            if scan.problems.is_empty() {
                save(ctx, rt, run, None);
                let checks = scan.checks.iter().map(|c| format!("{} ✓", c.command)).collect::<Vec<_>>().join(", ");
                return finish(ctx, rt, run, "done", &format!("No problems found — {}", if checks.is_empty() { "no checks to run".into() } else { checks }));
            }
            run.goal = take(&format!("Fix: {}", scan.problems.join("; ")), 600).to_string();
            say(ctx, rt, run, &format!("Found {} problem{}:\n{}", scan.problems.len(), crate::util::plural(scan.problems.len()), scan.problems.iter().map(|p| format!("- {p}")).collect::<Vec<_>>().join("\n")), vec![]);
            save(ctx, rt, run, None);
            continue;
        }
        if d.kind == Kind::Collect {
            let src = run.options.get("issue").cloned().unwrap_or_else(|| run.goal.clone());
            let n: i64 = crate::re!(r"\d+").find(src.trim_start_matches('#')).and_then(|m| m.as_str().parse().ok()).unwrap_or(0);
            let repo = match run.options.get("repo") {
                Some(r) => r.clone(),
                None => crate::issues::repo_for(ctx, Some(rt)).await,
            };
            match crate::issues::details(ctx, &repo, n).await {
                Ok(issue) => {
                    run.options.insert("issue".into(), n.to_string());
                    run.options.insert("repo".into(), repo.clone());
                    run.goal = format!("{repo}#{n}: {}", issue.title);
                    set_step(run, i, "done", Some(issue.text.clone()));
                    run.steps[i].task_id = record(ctx, rt, run, &format!("Collect {repo}#{n} and its CI logs"), true, &issue.text, vec![], "troubleshoot", None);
                    say(ctx, rt, run, &format!("Collected **{repo}#{n}** — {}", issue.title), vec![]);
                    save(ctx, rt, run, None);
                    continue;
                }
                Err(e) => {
                    set_step(run, i, "failed", None);
                    run.steps[i].task_id = record(ctx, rt, run, "Collect the issue and its CI logs", false, &e.message, vec![], "troubleshoot", None);
                    return finish(ctx, rt, run, "failed", &format!("Couldn't read the issue: {}", e.message));
                }
            }
        }
        let report_lines = |run: &LoopRun, w: usize, task_word: &str| -> Vec<String> {
            run.steps
                .iter()
                .filter(|s| s.id != "collect" && s.id != "report")
                .map(|s| {
                    format!(
                        "- **{}**{}: {}{}{}",
                        s.label,
                        if s.round > 1 { format!(" (round {})", s.round) } else { String::new() },
                        s.status,
                        s.task_id.as_ref().map(|t| format!(" · {task_word}{t}")).unwrap_or_default(),
                        s.summary.as_ref().map(|x| format!(" — {}", take(first_line(x), w))).unwrap_or_default()
                    )
                })
                .collect()
        };
        if d.kind == Kind::Report && !run.options.contains_key("issue") {
            let mut lines = vec![format!("**Troubleshooting report** ({})", run.id)];
            lines.extend(report_lines(run, 240, ""));
            let result = run.options.get("waived").map(|w| format!("waived — {w}")).unwrap_or_else(|| outcome(rt, run));
            lines.extend([String::new(), format!("Result: {result}")]);
            say(ctx, rt, run, &lines.join("\n"), vec![]);
            set_step(run, i, "done", Some("Reported in chat".into()));
            save(ctx, rt, run, None);
            continue;
        }
        if d.kind == Kind::Report {
            let summary = outcome(rt, run);
            let mut body = vec![format!("### KOY IDE 2 troubleshooting ({})", run.id), String::new()];
            body.extend(report_lines(run, 300, "task "));
            body.extend([String::new(), format!("Result: {summary}"), String::new(), "_The fix was reviewed and approved in KOY IDE 2 before it was committed._".into()]);
            let body = body.join("\n");
            let repo = run.options.get("repo").cloned().unwrap_or_default();
            let n: i64 = run.options.get("issue").and_then(|i| i.parse().ok()).unwrap_or(0);
            let r = if let Some(w) = run.options.get("waived").cloned() {
                crate::issues::close(ctx, &repo, n, "not_planned", &format!("{body}\n\n**Waived:** {w}")).await.map(|_| format!("Waived and closed {repo}#{n}"))
            } else {
                let text = match run.options.get("fixCommit") {
                    Some(c) => format!("{body}\n\nFix: {} — KOY closes this issue once CI passes on it (or when a PR with it merges).", take(c, 7)),
                    None => body,
                };
                crate::issues::comment(ctx, &repo, n, &text).await.map(|_| format!("Commented on {repo}#{n}"))
            };
            let s = r.unwrap_or_else(|e| format!("Couldn't comment on the issue: {}", e.message));
            set_step(run, i, "done", Some(s));
            save(ctx, rt, run, None);
            continue;
        }
        let agent = d.agent.clone().unwrap_or_default();
        start_agent(ctx, rt, run, i, &agent).await;
        return;
    }
}

async fn start_agent(ctx: &Ctx, rt: &Rt, run: &mut LoopRun, i: usize, agent_key: &str) {
    let Some(agent) = crate::agents::find(ctx, Some(rt), agent_key) else {
        return finish(ctx, rt, run, "failed", &format!("Agent \"{agent_key}\" isn't in the roster"));
    };
    let base = base_id(&run.steps[i].id);
    let brief = loop_step_brief(&run.loop_key, &base, &run.options).unwrap_or_else(|| step_brief(&base).to_string());
    let access = read_only_step(&brief).then(|| crate::tasks::AccessPatch { filesystem: Some("read".into()), ..Default::default() });
    // A vulnerable dependency is fixed in package.json and the lockfile, wherever the project's code lives.
    let scope_paths = if run.options.contains_key("security") { vec!["**".to_string()] } else { scope(rt) };
    // A sub-agent's task — and its lead's own decision step — sit under the lead's task for this run.
    let lead = agent.parent.clone().or_else(|| (run.loop_key == "improve" && agent.key == "explore").then(|| "explore".to_string()));
    let parent_id = lead.and_then(|l| parent_task(ctx, rt, run, &l));
    let label = run.steps[i].label.clone();
    let req = crate::tasks::CreateTask {
        goal: take(&format!("[{} · {label}] {}", run.command, run.goal), 1000).to_string(),
        role: Some(agent.key.clone()),
        parent_id,
        profile: Some(crate::agents::profile_of(ctx, Some(rt), &agent)),
        acceptance_criteria: Some(brief),
        context: Some(context(run)),
        loop_run_id: Some(run.id.clone()),
        scope_paths: Some(scope_paths),
        access,
        approval_policy: Some("on-risk".into()),
        depends_on: vec![],
        draft: false,
        ..Default::default()
    };
    let meta = EventMeta { client: run.options.get("via").cloned(), ..Default::default() };
    // The run is written first, so the new task's events find its step.
    match crate::tasks::create(ctx, rt, req, &meta).await {
        Ok(t) => {
            run.steps[i].task_id = Some(t.id.clone());
            run.steps[i].status = "running".into();
            save(ctx, rt, run, Some(&format!("{label} — task {}", t.id)));
            let round = run.steps[i].round;
            say(ctx, rt, run, &format!("→ {label}: task **{}** ({}{})", t.id, agent.name, if round > 1 { format!(", round {round}") } else { String::new() }), vec![]);
        }
        Err(e) => {
            run.steps[i].status = "failed".into();
            finish(ctx, rt, run, "failed", &format!("{label} couldn't start: {}", e.message));
        }
    }
}

fn run_of_task(rt: &Rt, task_id: &str, statuses: &[&str]) -> Option<String> {
    rt.store.read(|d| d.loop_runs().iter().find(|r| active(r) && r.steps.iter().any(|s| s.task_id.as_deref() == Some(task_id) && (statuses.is_empty() || statuses.contains(&s.status.as_str())))).map(|r| r.id.clone()))
}

async fn on_task(ctx: &Ctx, rt: &Rt, task_id: &str, to: &str) {
    // A task created by the engine may report before its step is written: give the pass that created it a moment.
    let Some(run_id) = run_of_task(rt, task_id, &["running", "waiting"]).or_else(|| {
        rt.store.read(|d| d.task(task_id).and_then(|t| t.loop_run_id.clone())).filter(|id| rt.store.read(|d| d.loop_runs().iter().any(|r| &r.id == id && active(r))))
    }) else {
        return;
    };
    let lock = lock_for(rt, &run_id);
    let _g = lock.lock().await;
    let Ok(mut run) = get(rt, &run_id) else { return };
    if !active(&run) {
        return;
    }
    let Some(i) = run.steps.iter().position(|s| s.task_id.as_deref() == Some(task_id) && ["running", "waiting"].contains(&s.status.as_str())) else { return };
    let Ok(t) = crate::tasks::get(rt, task_id) else { return };
    let label = run.steps[i].label.clone();
    let base = base_id(&run.steps[i].id);
    if to == "running" {
        run.steps[i].status = "running".into();
        return save(ctx, rt, &mut run, None);
    }
    if to == "awaiting-approval" && (run.loop_key == "improve" || run.options.contains_key("incident")) && base == "repair" && run.options.get("auto-merge").map(String::as_str) != Some("off") {
        run.steps[i].status = "waiting".into();
        save(ctx, rt, &mut run, None);
        return auto_merge(ctx, rt, &mut run, i, task_id).await;
    }
    if ["awaiting-approval", "paused", "recovery-required"].contains(&to) {
        run.steps[i].status = "waiting".into();
        return save(ctx, rt, &mut run, Some(&format!("{label} — waiting for you on task {task_id} ({to})")));
    }
    if to == "cancelled" {
        run.steps[i].status = "failed".into();
        return finish(ctx, rt, &mut run, "cancelled", &format!("Task {task_id} ({label}) was cancelled"));
    }
    if to != "done" && to != "failed" {
        return;
    }
    // A failed step that KOY is retrying waits for the retry instead of ending the run.
    if to == "failed" && t.retry_note.as_deref().is_some_and(|n| n.starts_with("retrying")) {
        run.steps[i].status = "waiting".into();
        return save(ctx, rt, &mut run, Some(&format!("{label} — retrying ({})", take(&t.next_action, 120))));
    }
    let result_summary = t.result.as_ref().map(|r| r.summary.clone()).unwrap_or_default();
    let mut parts: Vec<String> = vec![if result_summary.is_empty() { t.next_action.clone() } else { result_summary.clone() }];
    parts.extend(t.result.iter().flat_map(|r| r.findings.iter()).map(|f| format!("- finding: {f}")));
    let summary = parts.into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join("\n");
    run.steps[i].summary = Some(summary.clone());
    // The fix's commit (once approved): the issue closes when CI passes on it.
    if to == "done" && base == "repair" {
        if let Some(c) = crate::changesets::all(rt, Some(task_id)).into_iter().filter_map(|c| c.commit).last() {
            run.options.insert("fixCommit".into(), c);
        }
    }
    // Waived by the Troubleshooter (can't be fixed in code, or not worth it): no fix, the issue / alert is closed as such.
    let waive = (to == "done" && (base == "diagnose" || base == "repair")).then(|| crate::re!(r"(?im)^\s*WAIVE:\s*(.+)$").captures(&result_summary).map(|c| c[1].to_string())).flatten();
    if let Some(w) = waive {
        run.steps[i].status = "done".into();
        for s in run.steps.iter_mut().filter(|s| s.status == "pending" && s.id != "report") {
            s.status = "skipped".into();
            s.summary = Some("Waived".into());
        }
        run.options.insert("waived".into(), take(&w, 300).to_string());
        save(ctx, rt, &mut run, None);
        return advance(ctx, rt, &mut run).await;
    }
    if base == "verify" {
        run.steps[i].status = "done".into();
        let pass = to == "done" && crate::re!(r"(?i)VERDICT:\s*PASS|\bPASS(ED)?\b").is_match(&summary) && !crate::re!(r"(?i)VERDICT:\s*FAIL").is_match(&summary);
        let max = run.options.get("max-fix-rounds").and_then(|v| v.parse::<i64>().ok()).filter(|n| *n > 0).unwrap_or(3).max(1);
        if !pass {
            let round = run.steps[i].round;
            if round >= max {
                return finish(ctx, rt, &mut run, "failed", &format!("Verify still failing after {max} fix round{} — see {task_id}", if max > 1 { "s" } else { "" }));
            }
            // Back to the fixer with the failure details, then verify again.
            let r = round + 1;
            let fixer = run.steps[..i]
                .iter()
                .rev()
                .find(|s| matches!(s.agent.as_deref(), Some("troubleshoot") | Some("implement")))
                .map(|s| (base_id(&s.id), s.label.clone(), s.agent.clone().unwrap_or_else(|| "troubleshoot".into())))
                .unwrap_or_else(|| ("repair".into(), "Diagnose & fix (Troubleshooter)".into(), "troubleshoot".into()));
            run.steps.insert(i + 1, LoopStepRun { id: format!("{}@{r}", fixer.0), label: fixer.1, agent: Some(fixer.2), status: "pending".into(), task_id: None, summary: None, round: r });
            run.steps.insert(i + 2, LoopStepRun { id: format!("verify@{r}"), label: "Check (Quality)".into(), agent: Some("quality".into()), status: "pending".into(), task_id: None, summary: None, round: r });
            say(ctx, rt, &run, &format!("↻ Quality found a problem — fix round {r} of {max}"), vec![]);
        }
    } else if to == "failed" {
        run.steps[i].status = "failed".into();
        return finish(ctx, rt, &mut run, "failed", &format!("{label} failed (task {task_id}): {}", t.next_action));
    } else {
        run.steps[i].status = "done".into();
    }
    // What Analytics learned is kept as insights on this device (Settings → Privacy → Analytics), for the next run too.
    if run.loop_key == "improve" && base == "analyze" && to == "done" && !result_summary.is_empty() {
        let mut text = vec![result_summary.clone()];
        text.extend(t.result.iter().flat_map(|r| r.findings.iter()).map(|f| format!("- {f}")));
        ctx.analytics.add_insight(&text.join("\n"), "analytics-agent");
    }
    // pm: open questions stop the loop until you answer them.
    if base == "requirements" && fancy_regex::Regex::new(r"(?i)open questions?:(?!\s*(none|n/a|-)\b)").unwrap().is_match(&summary).unwrap_or(false) {
        run.status = "awaiting-input".into();
        save(ctx, rt, &mut run, Some("Requirements have open questions — answer them to continue"));
        say(ctx, rt, &run, &format!("**{}** — the requirements have open questions:\n\n{summary}\n\nAnswer with `/loop continue {} <your answers>`.", run.command, run.id), vec![act(format!("/loop cancel {}", run.id), "Cancel loop")]);
        return;
    }
    if base == "plan" && crate::re!(r"(?i)\bTBD\b|\bunknown\b").is_match(&summary) && run.loop_key == "build" {
        run.status = "awaiting-input".into();
        save(ctx, rt, &mut run, Some("The plan has unknowns (TBD) — continue with notes, or cancel"));
        say(ctx, rt, &run, &format!("**{}** — the plan has steps marked TBD/unknown. Continue with `/loop continue {} <notes>`, or cancel.", run.command, run.id), vec![act(format!("/loop continue {}", run.id), "Continue anyway"), act(format!("/loop cancel {}", run.id), "Cancel loop")]);
        return;
    }
    save(ctx, rt, &mut run, None);
    advance(ctx, rt, &mut run).await;
}

/// /improve's low-risk fix: committed without waiting for you when the change is small, outside the protected paths,
/// adds no dependency and its tests passed; Quality checks it next. Anything else waits for your approval.
async fn auto_merge(ctx: &Ctx, rt: &Rt, run: &mut LoopRun, i: usize, task_id: &str) {
    let label = run.steps[i].label.clone();
    let sets: Vec<ChangeSet> = crate::changesets::all(rt, Some(task_id)).into_iter().filter(|c| ["pending", "partially-reviewed"].contains(&c.status.as_str())).collect();
    let files: Vec<ChangeFile> = sets.iter().flat_map(|c| c.files.clone()).collect();
    let risk = crate::signals::low_risk(&files);
    let why = if crate::tasks::get(rt, task_id).is_ok_and(|t| crate::mcp_calls::open(&t) > 0) {
        Some("it proposes MCP calls".to_string())
    } else if sets.is_empty() {
        Some("nothing staged".to_string())
    } else if sets.iter().any(|c| c.test_warning.is_some()) {
        Some("its tests didn't pass".into())
    } else if !risk.ok {
        Some(risk.reason.clone())
    } else {
        None
    };
    if let Some(why) = why {
        save(ctx, rt, run, Some(&format!("{label} — waiting for you on task {task_id}: not low-risk ({why})")));
        return say(ctx, rt, run, &format!("The fix in **{task_id}** isn't low-risk ({why}) — review and approve it in Tasks."), vec![]);
    }
    let mut commit: Option<String> = None;
    let mut err: Option<String> = None;
    for c in &sets {
        match crate::changesets::approve(ctx, rt, &c.id, "KOY (/improve low-risk)", false, &EventMeta::default()).await {
            Ok((_, cm)) => commit = cm.or(commit),
            Err(e) => {
                err = Some(e.message);
                break;
            }
        }
    }
    if let Some(e) = err {
        save(ctx, rt, run, Some(&format!("{label} — waiting for you on task {task_id}")));
        return say(ctx, rt, run, &format!("Couldn't commit the low-risk fix from **{task_id}** ({e}) — review it in Tasks."), vec![]);
    }
    run.options.insert("autoMerged".into(), commit.clone().unwrap_or_else(|| "applied".into()));
    let short = commit.as_deref().map(|c| take(c, 7).to_string());
    save(ctx, rt, run, Some(&format!("{label} — low-risk fix committed{}", short.as_ref().map(|c| format!(" ({c})")).unwrap_or_default())));
    let _ = crate::tasks::approve(ctx, rt, task_id, "KOY (/improve low-risk)", &EventMeta::default());
    if let Some(inc) = run.options.get("incident") {
        crate::settings::notify(ctx, "info", &format!("Monitor: low-risk fix for {inc} committed{} — Quality checks it next", short.as_ref().map(|c| format!(" ({c})")).unwrap_or_default()), rt.name());
    }
    say(ctx, rt, run, &format!("Low-risk fix from **{task_id}** committed{} ({}) — Quality checks it next.", short.as_ref().map(|c| format!(" as {c}")).unwrap_or_default(), risk.reason), vec![]);
}

/// /improve's report: in chat and notifications, and on the `koy-improve` issue on GitHub (one issue, updated each run).
async fn report_improve(ctx: &Ctx, rt: &Rt, run: &mut LoopRun, i: usize) {
    let po = step_summary(run, "prioritise").unwrap_or_default();
    let items: Vec<String> = po.split('\n').filter(|l| l.starts_with("- finding:")).map(|l| format!("- {}", l.chars().skip(11).collect::<String>())).take(20).collect();
    let lines: Vec<String> = run
        .steps
        .iter()
        .filter(|s| s.id != "report")
        .map(|s| {
            format!(
                "- **{}**{}: {}{}{}",
                s.label,
                if s.round > 1 { format!(" (round {})", s.round) } else { String::new() },
                s.status,
                s.task_id.as_ref().map(|t| format!(" · {t}")).unwrap_or_default(),
                s.summary.as_ref().filter(|_| !["usage", "signals"].contains(&s.id.as_str())).map(|x| format!(" — {}", take(first_line(x), 200))).unwrap_or_default()
            )
        })
        .collect();
    let fixed = if let Some(m) = run.options.get("autoMerged") {
        format!("Low-risk fix committed: {}", take(m, 7))
    } else if let Some(w) = run.options.get("waived") {
        format!("No low-risk fix: {w}")
    } else {
        "No low-risk fix this run".into()
    };
    let mut body = vec![format!("### KOY IDE 2 self-improvement ({})", run.id), String::new()];
    body.extend(lines);
    body.extend([String::new(), "**Backlog (top)** — full list in docs/BACKLOG.md; features are specified in docs/PRD.md with mockups in docs/mockups/ and wait for your approval:".into()]);
    if items.is_empty() {
        body.push("- (no items)".into());
    } else {
        body.extend(items);
    }
    body.extend([String::new(), fixed]);
    let body = body.join("\n");
    say(ctx, rt, run, &body.replacen("### ", "", 1), vec![]);
    let mut place = "Reported in chat".to_string();
    let repo = if run.options.get("github").map(String::as_str) != Some("off") { crate::scan::signed_in_repo(ctx, rt).await } else { None };
    if let Some(repo) = repo {
        let r: ApiResult<String> = async {
            let open = crate::github::request(ctx, "GET", &format!("/repos/{repo}/issues?state=open&labels=koy-improve&per_page=1"), None, false).await?;
            let first = open.as_array().and_then(|a| a.iter().find(|i| i["pull_request"].is_null()).cloned());
            match first {
                Some(issue) => {
                    let n = issue["number"].as_i64().unwrap_or(0);
                    crate::issues::comment(ctx, &repo, n, &body).await?;
                    Ok(format!("Reported on {repo}#{n}"))
                }
                None => {
                    let (n, _) = crate::issues::create(ctx, &repo, "KOY IDE 2 self-improvement backlog", &body, &["koy-improve"]).await?;
                    Ok(format!("Opened {repo}#{n}"))
                }
            }
        }
        .await;
        place = r.unwrap_or_else(|e| format!("Reported in chat (GitHub: {})", take(&e.message, 120)));
    }
    set_step(run, i, "done", Some(place.clone()));
    let parent = parent_task(ctx, rt, run, "aiops");
    run.steps[i].task_id = record(ctx, rt, run, "Report", true, &format!("{place}\n\n{body}"), vec![], "github", parent);
    save(ctx, rt, run, None);
}

/// The commit of the run's approved fix (the last repair step's change set), whenever it was approved.
pub fn fix_commit(rt: &Rt, run: &LoopRun) -> Option<String> {
    let ids: Vec<String> = run.steps.iter().filter(|s| base_id(&s.id) == "repair").filter_map(|s| s.task_id.clone()).collect();
    ids.iter().flat_map(|id| crate::changesets::all(rt, Some(id))).filter_map(|c| c.commit).last().or_else(|| run.options.get("fixCommit").cloned())
}

/// A step's task was retried: the step follows the new task.
async fn on_retry(ctx: &Ctx, rt: &Rt, task_id: &str, retry_id: &str, attempt: i64) {
    let Some(run_id) = run_of_task(rt, task_id, &[]) else { return };
    let lock = lock_for(rt, &run_id);
    let _g = lock.lock().await;
    let Ok(mut run) = get(rt, &run_id) else { return };
    let Some(i) = run.steps.iter().position(|s| s.task_id.as_deref() == Some(task_id)) else { return };
    run.steps[i].task_id = Some(retry_id.into());
    run.steps[i].status = "running".into();
    let label = run.steps[i].label.clone();
    save(ctx, rt, &mut run, Some(&format!("{label} — retry {retry_id} (attempt {attempt})")));
    say(ctx, rt, &run, &format!("↻ {label}: {task_id} failed — retrying as **{retry_id}** (attempt {attempt})"), vec![]);
}

fn has_findings(rt: &Rt, run: &LoopRun, step_id: &str) -> bool {
    let s = run.steps.iter().find(|x| x.id == step_id);
    let t = s.and_then(|s| s.task_id.as_ref()).and_then(|id| rt.store.read(|d| d.task(id).cloned()));
    t.and_then(|t| t.result).is_some_and(|r| !r.findings.is_empty()) || s.and_then(|s| s.summary.as_ref()).is_some_and(|x| x.contains("- finding:"))
}
fn outcome(rt: &Rt, run: &LoopRun) -> String {
    let mut changed: Vec<String> = vec![];
    for s in &run.steps {
        if let Some(t) = s.task_id.as_ref().and_then(|id| rt.store.read(|d| d.task(id).cloned())) {
            for f in t.evidence.files_changed {
                if !changed.contains(&f) {
                    changed.push(f);
                }
            }
        }
    }
    let last = run.steps.iter().rev().find(|s| s.status == "done" && s.summary.is_some()).and_then(|s| s.summary.as_ref()).map(|s| first_line(s).to_string()).unwrap_or_default();
    format!(
        "{} step(s) done{}{}",
        run.steps.iter().filter(|s| s.status == "done").count(),
        if changed.is_empty() { String::new() } else { format!(", {} file(s) changed", changed.len()) },
        if last.is_empty() { String::new() } else { format!(" — {}", take(&last, 200)) }
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_step_told_to_change_nothing_is_read_only() {
        for base in ["locate", "explore", "observe"] {
            assert!(read_only_step(step_brief(base)), "{base}");
        }
        for base in ["repair", "verify", "implement", "triage"] {
            assert!(!read_only_step(step_brief(base)), "{base}");
        }
        let none = Opts::new();
        assert!(read_only_step(&loop_step_brief("improve", "research", &none).unwrap()));
        assert!(!read_only_step(&loop_step_brief("improve", "decide", &none).unwrap())); // Explore's own decision may fix the PRD
    }
    #[test]
    fn a_security_run_is_told_the_lockfile_and_npm_audit_decide() {
        let sec: Opts = [("security".to_string(), "1".to_string())].into();
        let repair = loop_step_brief("troubleshoot", "repair", &sec).unwrap();
        assert!(repair.contains("package-lock.json") && repair.contains("npm audit") && repair.contains("WAIVE:"));
        assert!(loop_step_brief("troubleshoot", "verify", &sec).unwrap().contains("npm audit"));
        assert!(loop_step_brief("troubleshoot", "repair", &Opts::new()).is_none());
        assert!(loop_step_brief("troubleshoot", "locate", &sec).is_none());
    }
    #[test]
    fn reads_po_lists() {
        assert_eq!(po_list(Some("x\nLOW-RISK FIXES:\n- B-1 fix a\n- B-2 fix b\n\nmore"), "LOW-RISK FIXES"), vec!["B-1 fix a", "B-2 fix b"]);
        assert!(low_risk_fixes(Some("LOW-RISK FIXES: none")).is_empty());
        assert!(low_risk_fixes(None).is_empty());
        assert_eq!(base_id("verify@3"), "verify");
    }
    #[test]
    fn reads_the_product_owners_lists() {
        assert!(low_risk_fixes(Some("Summary\nLOW-RISK FIXES: none")).is_empty());
        assert!(low_risk_fixes(Some("Summary")).is_empty());
        assert_eq!(low_risk_fixes(Some("Summary\nLOW-RISK FIXES:\n- B-2 bump vite to 5.4.9 (package.json)\n- B-5 typo in README\n\nmore")), vec!["B-2 bump vite to 5.4.9 (package.json)", "B-5 typo in README"]);
        let po = "Ranked 9 items.\nFEATURES TO SPECIFY:\n- B-3 Agent run timeline\nLOW-RISK FIXES: none";
        assert_eq!(po_list(Some(po), "FEATURES TO SPECIFY"), vec!["B-3 Agent run timeline"]);
        assert!(low_risk_fixes(Some(po)).is_empty());
        assert!(po_list(Some("FEATURES TO SPECIFY: none\nLOW-RISK FIXES:\n- B-1 x"), "FEATURES TO SPECIFY").is_empty());
    }
}
