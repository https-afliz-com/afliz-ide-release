//! Security audit runs: the planner (`audit.rs`) driven by KOY's own sub-agents. Every agent invocation is a normal
//! KOY task — CyberSecurity, read-only, its source-only shell, a token limit of its own — under one Orchestrator task
//! for the run. KOY (the Orchestrator's audit engine) is the parent: the only writer of the run's files.
//!
//! Output: `<KOY data folder>/security-audits/<project>/run-<N>/` — outside the repository, as the skill asks. With
//! `--in-repo` it also goes to `docs/security/run-<N>/`, only when Git ignores that folder. Re-runs read the earlier
//! runs' ledgers and findings from the data folder.

use super::audit::{self, Audit, Budget, Launch, Outcome, Prior, Profile};
use crate::context::Ctx;
use crate::errors::{bad_request, conflict, not_found, ApiResult};
use crate::events::{on_events, EventMeta};
use crate::project::Rt;
use parking_lot::Mutex;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

/// Audit IDs: `SA-<N>`, the tasks' `loopRunId`.
pub const PREFIX: &str = "SA-";
pub fn is_audit_id(id: &str) -> bool {
    id.starts_with(PREFIX)
}

/// KOY Pro's Afliz AI Router allowance, tokens a day per person (the plan's limit as the owner gave it).
pub fn daily_limit(plan: &str) -> Option<u64> {
    match plan {
        "pro" => Some(200_000),
        _ => None,
    }
}

fn base(ctx: &Ctx, rt: &Rt) -> PathBuf {
    use sha2::Digest;
    let key = crate::memory::project_key(&rt.root_str());
    let h = hex::encode(sha2::Sha256::digest(key.as_bytes()));
    ctx.cfg.data_dir.join("security-audits").join(format!("{}-{}", crate::tasks::slugify(rt.name()), &h[..8]))
}
fn run_dir(ctx: &Ctx, rt: &Rt, run: u32) -> PathBuf {
    base(ctx, rt).join(format!("run-{run}"))
}
fn state_file(ctx: &Ctx, rt: &Rt, run: u32) -> PathBuf {
    run_dir(ctx, rt, run).join("audit-state.json")
}
fn run_no(id: &str) -> Option<u32> {
    id.strip_prefix(PREFIX)?.parse().ok()
}
fn load(ctx: &Ctx, rt: &Rt, id: &str) -> Option<Audit> {
    let s = std::fs::read_to_string(state_file(ctx, rt, run_no(id)?)).ok()?;
    serde_json::from_str(&s).ok()
}
fn save(ctx: &Ctx, rt: &Rt, a: &Audit) {
    let p = state_file(ctx, rt, a.run);
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let tmp = p.with_extension("json.tmp");
    if std::fs::write(&tmp, serde_json::to_vec_pretty(a).unwrap_or_default()).is_ok() {
        let _ = std::fs::rename(&tmp, &p);
    }
}
fn all(ctx: &Ctx, rt: &Rt) -> Vec<Audit> {
    let Ok(rd) = std::fs::read_dir(base(ctx, rt)) else { return vec![] };
    let mut out: Vec<Audit> = rd
        .flatten()
        .filter_map(|e| std::fs::read_to_string(e.path().join("audit-state.json")).ok())
        .filter_map(|s| serde_json::from_str::<Audit>(&s).ok())
        .collect();
    out.sort_by_key(|a| a.run);
    out
}

static LOCKS: LazyLock<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>> = LazyLock::new(Default::default);
fn lock_for(rt: &Rt, id: &str) -> Arc<tokio::sync::Mutex<()>> {
    LOCKS.lock().entry(format!("{}:{id}", rt.id)).or_default().clone()
}

// ── the cost, before anything runs ───────────────────────────────────────────────────────────────────────────────

/// Paths the audit is limited to: repository-relative, inside the project, existing.
pub fn scope(rt: &Rt, paths: &[String]) -> ApiResult<Vec<String>> {
    let mut out = vec![];
    for p in paths {
        let p = p.trim().trim_start_matches("./").trim_start_matches('@').trim_end_matches('/');
        if p.is_empty() || p == "." {
            continue;
        }
        if !super::findings::is_safe_relative_source_path(p) || !rt.root().join(p).exists() {
            return Err(bad_request("BAD_SCOPE", format!("{p} isn't a folder or file in this project")));
        }
        if !out.iter().any(|x: &String| x == p) {
            out.push(p.to_string());
        }
    }
    Ok(out)
}

pub fn estimate(ctx: &Ctx, rt: &Rt, profile: Profile, paths: &[String]) -> ApiResult<Value> {
    let scope = scope(rt, paths)?;
    let e = audit::estimate(&rt.root(), profile, &scope);
    let plan = crate::account::status(ctx)["plan"].as_str().unwrap_or("free").to_string();
    let limit = daily_limit(&plan);
    let mut v = serde_json::to_value(&e).unwrap();
    v["plan"] = json!(plan);
    v["dailyLimit"] = json!(limit);
    v["days"] = json!(limit.map(|l| (e.tokens as f64 / l as f64 * 10.0).round() / 10.0));
    v["routerOn"] = json!(crate::router::on(ctx));
    v["text"] = json!(estimate_text(&e, limit));
    Ok(v)
}
/// The cost in one paragraph (chat, the confirmation).
pub fn estimate_text(e: &audit::Estimate, limit: Option<u64>) -> String {
    let scope = if e.scope_paths.is_empty() { "the whole repository".to_string() } else { e.scope_paths.join(", ") };
    let parts = format!(
        "{} reconnaissance, {} hunter{} in {} wave{}, {} critic{}, {} verifier run{}",
        e.recon,
        e.hunters,
        if e.hunters == 1 { "" } else { "s" },
        e.waves,
        if e.waves == 1 { "" } else { "s" },
        e.critics,
        if e.critics == 1 { "" } else { "s" },
        e.verifiers,
        if e.verifiers == 1 { "" } else { "s" }
    );
    let share = match limit {
        Some(l) => format!(" That is about {:.1} day{} of KOY Pro's Afliz AI Router allowance ({} tokens a day per person) when it runs on Afliz AI Router.", e.tokens as f64 / l as f64, if e.tokens as f64 / l as f64 == 1.0 { "" } else { "s" }, group(l)),
        None => " Your plan's daily Afliz AI Router allowance isn't known on this computer.".into(),
    };
    format!(
        "{} security audit of {scope} ({} source file{}, {} attack-class companion{} for its stack): up to {} agent invocations ({parts}) and about {} tokens at most — each agent has its own token limit, and the run stops there, marked incomplete, rather than going over.{share} It reads the code and runs none of it.",
        if e.profile == Profile::Quick { "Quick" } else { "Standard" },
        e.files,
        if e.files == 1 { "" } else { "s" },
        e.companions.len(),
        if e.companions.len() == 1 { "" } else { "s" },
        e.agents,
        group(e.tokens)
    )
}
fn group(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

// ── start, list, cancel ──────────────────────────────────────────────────────────────────────────────────────────

pub struct StartRequest {
    pub profile: Profile,
    pub paths: Vec<String>,
    pub in_repo: bool,
    pub budget_agents: Option<u32>,
    pub session_id: Option<String>,
}

fn summary(ctx: &Ctx, rt: &Rt, a: &Audit) -> Value {
    let dir = run_dir(ctx, rt, a.run);
    json!({
        "id": a.id, "run": a.run, "profile": a.profile.name(), "scopePaths": a.scope_paths, "status": a.status, "phase": a.phase, "incompleteReason": a.incomplete_reason,
        "budget": { "agents": a.budget.agents, "tokens": a.budget.tokens }, "spent": { "agents": a.spent.agents, "tokens": a.spent.tokens }, "usedTokens": a.used_tokens,
        "tally": audit::tally(a), "outputDir": dir.to_string_lossy(), "inRepoDir": a.notes.iter().find_map(|n| n.strip_prefix("in-repo: ").map(str::to_string)),
        "agents": a.agents.iter().map(|x| json!({ "id": x.id, "role": x.role, "state": x.state, "taskId": x.task_id })).collect::<Vec<_>>(),
        "units": a.ledger.len(), "findings": a.findings().len(), "counts": counts(a),
    })
}
/// Confirmed findings by severity, and the leads that need validation.
fn counts(a: &Audit) -> Value {
    let f = a.findings();
    let by = |sev: &str| f.iter().filter(|r| r["verdict"] == "confirmed" && super::severity(r) == sev).count();
    json!({
        "critical": by("critical"), "high": by("high"), "medium": by("medium"), "low": by("low"), "informational": by("informational"),
        "needsValidation": f.iter().filter(|r| r["verdict"] == "needs_validation").count(), "unvalidated": a.candidates.iter().filter(|c| c.state == "unvalidated" || c.state == "removed").count(),
    })
}
pub fn list(ctx: &Ctx, rt: &Rt) -> Vec<Value> {
    all(ctx, rt).iter().rev().map(|a| summary(ctx, rt, a)).collect()
}
pub fn get(ctx: &Ctx, rt: &Rt, id: &str) -> ApiResult<Value> {
    let a = load(ctx, rt, id).ok_or_else(|| not_found("Security audit", id))?;
    let mut v = summary(ctx, rt, &a);
    let report = std::fs::read_to_string(run_dir(ctx, rt, a.run).join("REPORT.md")).ok();
    v["report"] = json!(report);
    Ok(v)
}

pub async fn start(ctx: &Ctx, rt: &Rt, req: StartRequest, meta: &EventMeta) -> ApiResult<Value> {
    crate::trust::require_agent_access(ctx, rt)?;
    if crate::agents::find(ctx, Some(rt), super::REVIEWER).is_none() {
        crate::agents::set_enabled(ctx, Some(rt), super::REVIEWER, true)?; // a sub-agent: KOY Pro
    }
    if let Some(a) = all(ctx, rt).into_iter().find(|a| a.status == "in_progress") {
        return Err(conflict("AUDIT_RUNNING", format!("{} is still running — let it finish or cancel it first", a.id)));
    }
    let scope = scope(rt, &req.paths)?;
    let root = rt.root();
    let runs = all(ctx, rt);
    let run = runs.iter().map(|a| a.run).max().unwrap_or(0) + 1;
    let in_repo = if req.in_repo {
        let rel = format!("docs/security/run-{run}");
        let ignored = crate::git::run("git", &["check-ignore", "-q", "--", &format!("{rel}/REPORT.md")], &root, 30_000, &[]).await.code == 0;
        if !ignored {
            return Err(bad_request("NOT_IGNORED", format!("{rel}/ isn't ignored by Git — add docs/security/ to .gitignore first, or leave --in-repo out and the report goes to KOY's data folder, outside the repository")));
        }
        Some(rel)
    } else {
        None
    };
    let est = audit::estimate(&root, req.profile, &scope);
    let budget = match req.budget_agents {
        Some(n) => Budget { agents: n, tokens: (est.tokens as f64 * n as f64 / est.agents.max(1) as f64).round() as u64 },
        None => Budget { agents: est.agents, tokens: est.tokens },
    };
    let head = crate::git::head(rt).await.unwrap_or_else(|| "no commit".into());
    let dirty = crate::git::run("git", &["status", "--porcelain"], &root, 30_000, &[]).await.stdout.lines().any(|l| !l.contains(".koy/"));
    // The repository's GitHub name when it has one, else its folder: a stable identifier for its runs.
    let repo = crate::git::status(ctx, rt).await.ok().and_then(|s| s.github_repo).unwrap_or_else(|| rt.name().to_string());
    let id = format!("{PREFIX}{run}");
    let mut a = Audit::new(&id, run, req.profile, scope.clone(), &repo, &head, dirty, budget);
    if let Some(rel) = &in_repo {
        a.notes.push(format!("in-repo: {rel}"));
    }
    if let Some(s) = &req.session_id {
        a.notes.push(format!("session: {s}"));
    }
    // Every earlier run of this repository: its ledger, findings and the digests of what they cited.
    a.prior = runs
        .iter()
        .filter(|p| p.status == "complete" || p.status == "incomplete")
        .map(|p| Prior { id: p.id.clone(), ledger: p.ledger.clone(), findings: p.findings(), digests: p.digests.clone(), profile: p.profile.name().into() })
        .collect();
    let lead = crate::tasks::start_run(ctx, rt, crate::tasks::RunStart {
        role: "orchestrator".into(),
        goal: format!("Security audit {id} ({}) — {}", req.profile.name(), if scope.is_empty() { "the whole repository".to_string() } else { scope.join(", ") }),
        parent_id: None,
        events: vec![("audit.started".into(), format!("{id}: {} — CyberSecurity agents report here", estimate_text(&est, None)))],
    }, meta);
    a.notes.push(format!("lead: {}", lead.id));
    let lock = lock_for(rt, &id);
    let _g = lock.lock().await;
    save(ctx, rt, &a);
    say(ctx, rt, &a, &format!("▶ **Security audit {id}** started ({} profile, budget {} agent invocations, {} tokens). Its agents' tasks are under **{}** in Tasks.", req.profile.name(), a.budget.agents, group(a.budget.tokens), lead.id));
    advance(ctx, rt, &mut a, meta).await;
    Ok(summary(ctx, rt, &a))
}

pub async fn cancel(ctx: &Ctx, rt: &Rt, id: &str) -> ApiResult<Value> {
    let lock = lock_for(rt, id);
    let _g = lock.lock().await;
    let mut a = load(ctx, rt, id).ok_or_else(|| not_found("Security audit", id))?;
    if a.status != "in_progress" {
        return Ok(summary(ctx, rt, &a));
    }
    for t in a.agents.iter().filter(|x| x.state == "launched").filter_map(|x| x.task_id.clone()) {
        let _ = crate::tasks::cancel(ctx, rt, &t, &EventMeta::default());
    }
    for x in a.agents.iter_mut().filter(|x| x.state == "launched") {
        x.state = "failed".into();
        x.note = Some("cancelled".into());
    }
    a.status = "incomplete".into();
    a.incomplete_reason = Some("cancelled".into());
    a.phase = audit::Phase::Report;
    let _ = a.next(&rt.root());
    finish(ctx, rt, &mut a).await;
    Ok(summary(ctx, rt, &a))
}

fn note(a: &Audit, key: &str) -> Option<String> {
    a.notes.iter().find_map(|n| n.strip_prefix(&format!("{key}: ")).map(str::to_string))
}
fn say(ctx: &Ctx, rt: &Rt, a: &Audit, text: &str) {
    if let Some(s) = note(a, "session") {
        crate::chat::post_update(ctx, rt, &s, text, vec![]);
    }
}

// ── the engine ───────────────────────────────────────────────────────────────────────────────────────────────────

/// Launch what the planner asks for, until it waits on agents or is done.
async fn advance(ctx: &Ctx, rt: &Rt, a: &mut Audit, meta: &EventMeta) {
    let root = rt.root();
    loop {
        let launches = a.next(&root);
        save(ctx, rt, a);
        if launches.is_empty() {
            break;
        }
        let mut failed = vec![];
        for l in launches {
            match create(ctx, rt, a, &l, meta).await {
                Ok(task) => {
                    if let Some(x) = a.agent_mut(&l.agent_id) {
                        x.task_id = Some(task);
                    }
                }
                Err(why) => failed.push((l.agent_id.clone(), why)),
            }
        }
        save(ctx, rt, a);
        if failed.is_empty() {
            break;
        }
        for (agent, why) in failed {
            a.deliver(&agent, Outcome::Failed(format!("its task couldn't start: {why}")), &root);
        }
    }
    if a.phase == audit::Phase::Done {
        finish(ctx, rt, a).await;
    }
}

async fn create(ctx: &Ctx, rt: &Rt, a: &Audit, l: &Launch, meta: &EventMeta) -> Result<String, String> {
    let agent = crate::agents::find(ctx, Some(rt), super::REVIEWER).ok_or("CyberSecurity isn't in the roster")?;
    let req = crate::tasks::CreateTask {
        goal: crate::util::take(&l.goal, 1000).to_string(),
        role: Some(agent.key.clone()),
        parent_id: note(a, "lead"),
        profile: Some(crate::agents::profile_of(ctx, Some(rt), &agent)),
        acceptance_criteria: Some(format!("{} for security audit {}: finish with the \"result\" your instructions describe.", l.role.label(), a.id)),
        loop_run_id: Some(a.id.clone()),
        scope_paths: Some(vec!["**".into()]),
        access: Some(crate::tasks::AccessPatch { filesystem: Some("read".into()), ..Default::default() }),
        budget: Some(crate::tasks::BudgetPatch { token_limit: Some(l.token_cap as f64), cost_limit: None, time_limit: None }),
        approval_policy: Some("on-risk".into()),
        draft: false,
        ..Default::default()
    };
    crate::tasks::create(ctx, rt, req, meta).await.map(|t| t.id).map_err(|e| e.message)
}

/// The audit a task works for, and the agent it is.
fn audit_of(ctx: &Ctx, rt: &Rt, t: &crate::types::Task) -> Option<(Audit, String)> {
    let id = t.loop_run_id.as_deref().filter(|i| is_audit_id(i))?;
    let a = load(ctx, rt, id)?;
    let agent = a.agents.iter().find(|x| x.task_id.as_deref() == Some(&t.id))?.id.clone();
    Some((a, agent))
}

/// The runner's brief for an audit task: the phase's method, contract and this agent's own inputs.
pub fn brief_for(ctx: &Ctx, rt: &Rt, t: &crate::types::Task) -> Option<String> {
    let (a, agent) = audit_of(ctx, rt, t)?;
    a.agents.iter().find(|x| x.id == agent).map(|x| x.brief.clone())
}
pub fn is_audit_task(t: &crate::types::Task) -> bool {
    t.loop_run_id.as_deref().is_some_and(is_audit_id)
}

/// At the agent's finish: its result against the phase's contract. Ok: KOY keeps it for when the task completes.
pub async fn finish_gate(ctx: &Ctx, rt: &Rt, t: &crate::types::Task, result: Option<&Value>, root: &Path) -> Result<(), Vec<String>> {
    let Some(id) = t.loop_run_id.clone() else { return Ok(()) };
    let lock = lock_for(rt, &id);
    let _g = lock.lock().await;
    let Some((mut a, agent)) = audit_of(ctx, rt, t) else { return Ok(()) };
    let Some(v) = result else { return Err(vec!["result: missing — finish {\"summary\": \"…\", \"result\": {…}} with the object your instructions describe".into()]) };
    let errs = audit::check(&a, &agent, v, root);
    if !errs.is_empty() {
        return Err(errs);
    }
    if let Some(x) = a.agent_mut(&agent) {
        x.pending = Some(v.clone());
    }
    save(ctx, rt, &a);
    Ok(())
}

pub fn init(ctx: &Ctx, rt: &Rt) {
    let (c2, w) = (ctx.clone(), Arc::downgrade(rt));
    on_events(ctx.bus.subscribe(), move |e| {
        let Some(rt) = w.upgrade() else { return };
        if e.project_id.as_deref() != Some(&rt.id) || e.kind != "task.statusChanged" {
            return;
        }
        let (ctx, id, to) = (c2.clone(), e.str("taskId").unwrap_or("").to_string(), e.str("to").unwrap_or("").to_string());
        tokio::spawn(async move { on_task(&ctx, &rt, &id, &to).await });
    });
    // After a restart: catch up with the audits' tasks that finished meanwhile.
    let (ctx, rt) = (ctx.clone(), rt.clone());
    tokio::spawn(async move {
        for a in all(&ctx, &rt).into_iter().filter(|a| a.status == "in_progress") {
            for t in a.agents.iter().filter(|x| x.state == "launched").filter_map(|x| x.task_id.clone()) {
                if let Some(st) = rt.store.read(|d| d.task(&t).map(|x| x.status.clone())) {
                    on_task(&ctx, &rt, &t, &st).await;
                }
            }
        }
    });
}

async fn on_task(ctx: &Ctx, rt: &Rt, task_id: &str, to: &str) {
    if !["done", "failed", "cancelled", "paused", "awaiting-approval", "recovery-required"].contains(&to) {
        return;
    }
    let Some(t) = rt.store.read(|d| d.task(task_id).cloned()) else { return };
    let Some(id) = t.loop_run_id.clone().filter(|i| is_audit_id(i)) else { return };
    let lock = lock_for(rt, &id);
    let _g = lock.lock().await;
    let Some((mut a, agent)) = audit_of(ctx, rt, &t) else { return };
    if a.status != "in_progress" || a.agents.iter().find(|x| x.id == agent).is_none_or(|x| x.state != "launched") {
        return;
    }
    // Its token limit reached (paused), or waiting on something an audit agent never needs: it stops here.
    if ["paused", "awaiting-approval", "recovery-required"].contains(&to) {
        let _ = crate::tasks::cancel(ctx, rt, task_id, &EventMeta::default());
    }
    let used = t.budget.tokens_used as u64;
    a.used_tokens += used;
    let pending = a.agents.iter().find(|x| x.id == agent).and_then(|x| x.pending.clone());
    if let Some(x) = a.agent_mut(&agent) {
        x.tokens = used;
    }
    let outcome = match (to, pending) {
        ("done", Some(v)) => Outcome::Result(v),
        ("done", None) => Outcome::Failed("it finished without a result that held".into()),
        ("paused", _) => Outcome::Failed(format!("its token limit ({}) was reached", t.budget.token_limit as u64)),
        (_, _) => Outcome::Failed(crate::util::take(&t.next_action, 200).to_string()),
    };
    let label = a.agents.iter().find(|x| x.id == agent).map(|x| x.role.label()).unwrap_or("Agent");
    let ok = matches!(outcome, Outcome::Result(_));
    a.deliver(&agent, outcome, &rt.root());
    save(ctx, rt, &a);
    if !ok {
        say(ctx, rt, &a, &format!("⚠ {}: {label} {agent} ({task_id}) returned no usable result — {}", a.id, crate::util::take(&t.next_action, 160)));
    }
    let meta = EventMeta::default();
    advance(ctx, rt, &mut a, &meta).await;
}

/// Write the run's files (validated), close the lead task, and say how it went.
async fn finish(ctx: &Ctx, rt: &Rt, a: &mut Audit) {
    let root = rt.root();
    a.digests = a.cited_files().into_iter().filter_map(|f| audit::digest(&root, &f).map(|d| (f, d))).collect();
    let dir = run_dir(ctx, rt, a.run);
    let metadata = json!({
        "run_id": a.id, "repo": a.repo, "target": rt.root_str(), "source_ref": a.source_ref, "dirty": a.dirty, "profile": a.profile.name(), "scope_paths": a.scope_paths,
        "budget": { "agents": a.budget.agents, "tokens": a.budget.tokens }, "spent": { "agents": a.spent.agents, "tokens_reserved": a.spent.tokens, "tokens_used": a.used_tokens },
        "execution_policy": "source-only: KOY has no OS-enforced sandbox, so no target-controlled code runs",
        "companions": a.companions.iter().map(|(k, why)| json!({ "file": format!("{k}.md"), "why": why })).collect::<Vec<_>>(),
        "prior_runs": a.prior.iter().map(|p| p.id.clone()).collect::<Vec<_>>(),
        "shared_file_owner": "KOY IDE 2 (the Orchestrator's audit engine)",
    });
    let files = audit::outputs(a, metadata);
    let _ = std::fs::create_dir_all(&dir);
    for (name, body) in &files {
        let _ = std::fs::write(dir.join(name), body);
    }
    if let Some(rel) = note(a, "in-repo") {
        let d = root.join(&rel);
        if std::fs::create_dir_all(&d).is_ok() {
            for (name, body) in &files {
                let _ = std::fs::write(d.join(name), body);
            }
        }
    }
    save(ctx, rt, a);
    let tally = audit::tally(a);
    let where_ = note(a, "in-repo").unwrap_or_else(|| dir.to_string_lossy().into_owned());
    if let Some(lead) = note(a, "lead") {
        crate::tasks::finish_run(ctx, rt, &lead, crate::tasks::RunFinish {
            ok: a.status == "complete",
            summary: format!("{tally}\nRun {}: {}{}. Report: {where_}/REPORT.md", a.id, a.status, a.incomplete_reason.as_ref().map(|r| format!(" ({r})")).unwrap_or_default()),
            findings: Some(super::handoff(&a.findings())),
            ..Default::default()
        }, &EventMeta::default());
    }
    crate::settings::notify(ctx, if a.status == "complete" { "info" } else { "warning" }, &format!("Security audit {} {} — {tally}", a.id, a.status), rt.name());
    say(ctx, rt, a, &format!("{} **Security audit {}** {}{} — {tally}\nReport: `{where_}/REPORT.md` (also FINDINGS-DETAIL.md, NEEDS-VALIDATION.md, findings.json, coverage-ledger.json).", if a.status == "complete" { "✓" } else { "⚠" }, a.id, a.status, a.incomplete_reason.as_ref().map(|r| format!(" ({r})")).unwrap_or_default()));
    ctx.bus.emit("audit.finished", json!({ "auditId": a.id, "status": a.status }), &EventMeta::default().project(&rt.id));
}
