//! Tasks (PRD-01, 02, 11, 13, 14, 15, 25): creation with routing and trust checks, the DAG scheduler, the evidence gate,
//! approvals, recovery, budgets, retries (with the Orchestrator's advice), archive and Trash.

use crate::context::Ctx;
use crate::errors::{bad_request, conflict, forbidden, not_found, validation, ApiResult};
use crate::events::EventMeta;
use crate::memory::project_key;
use crate::project::Rt;
use crate::retry::{retry_decision, RetryDecision, MAX_RETRIES};
use crate::routing::TaskTraits;
use crate::types::*;
use crate::util::{now_iso, now_ms, parse_ms, take};
use serde::Deserialize;
use serde_json::{json, Value};
use std::future::Future;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

const DEFAULT_SHELL: &[&str] = &["git status", "git diff", "ls"];
pub const REVIEW_ACTION: &str = "Approve, decline or edit this task, then review the staged change in Source Control";
const TERMINAL: &[&str] = &["done", "failed", "cancelled"];
/// Tasks that may still produce work: a new task with the same goal for the same agent would only duplicate one.
const OPEN: &[&str] = &["queued", "running", "awaiting-approval", "paused", "recovery-required"];
/// Statuses a task can be archived or trashed in.
const FINISHED: &[&str] = &["done", "failed", "cancelled"];

pub fn is_terminal(s: &str) -> bool {
    TERMINAL.contains(&s)
}

pub fn slugify(s: &str) -> String {
    let s = crate::re!(r"[^a-z0-9]+").replace_all(&s.to_lowercase(), "-").into_owned();
    let s = s.trim_matches('-').split('-').take(4).collect::<Vec<_>>().join("-");
    let s = take(&s, 28).to_string();
    if s.is_empty() { "task".into() } else { s }
}

/// PRD-15: a task cannot claim completion with failed or missing required evidence.
pub fn validate_evidence(e: &EvidenceBundle) -> Vec<String> {
    let mut missing = vec![];
    if e.required_evidence.iter().any(|r| r == "tests") && !crate::re!(r"(?i)^passed").is_match(&e.tests) {
        missing.push(format!("tests ({})", if e.tests.is_empty() { "not run" } else { &e.tests }));
    }
    if e.required_evidence.iter().any(|r| r == "build") && !e.commands.iter().any(|c| crate::re!(r"(?i)build").is_match(c)) {
        missing.push("build command".into());
    }
    if e.findings.iter().any(|f| crate::re!(r"(?i)^(blocker|critical)").is_match(f)) {
        missing.push("unresolved blocking findings".into());
    }
    missing
}

/// The files a goal names (test/system/convert.system.test.js …), lower-cased.
pub fn goal_files(goal: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for m in crate::re!(r"(?i)[\w./-]+\.(?:[jt]sx?|mjs|cjs|py|go|rs|rb|java|kt|swift|json|ya?ml|toml|md|css|scss|html|sh|sql)\b").find_iter(goal) {
        let f = m.as_str().to_lowercase();
        let f = f.strip_prefix("./").unwrap_or(&f).to_string();
        if !out.contains(&f) {
            out.push(f);
        }
    }
    out
}
/// A goal reduced to its words: case, punctuation, markdown, @-mentions and filler words don't make two goals different.
pub fn normalise_goal(goal: &str) -> String {
    let g = crate::re!(r#"[`*_~"'“”‘’]"#).replace_all(&goal.to_lowercase(), "").into_owned();
    let g = crate::re!(r"(^|\s)@").replace_all(&g, "$1").into_owned();
    let g = crate::re!(r"[^\w./-]+").replace_all(&g, " ").into_owned();
    g.split_whitespace()
        .map(|w| crate::re!(r"^[./-]+|[./-]+$").replace_all(w, "").into_owned())
        .filter(|w| !w.is_empty() && !["the", "an", "please"].contains(&w.as_str()))
        .collect::<Vec<_>>()
        .join(" ")
}
const STOP: &[&str] = &["a", "to", "for", "of", "in", "on", "and", "with", "that", "this", "it", "its", "is", "be", "by", "from", "as", "at", "so", "also", "then", "some", "using", "which", "should", "must", "file", "files", "new", "all", "into", "our", "my", "your"];
fn same_word(a: &str, b: &str) -> bool {
    let (la, lb) = (a.chars().count(), b.chars().count());
    a == b || (la.min(lb) >= 4 && (a.starts_with(b) || b.starts_with(a)) && la.abs_diff(lb) <= 3)
}
/// Whether two goals ask for the same work: once normalised, every content word of one is in the other.
pub fn same_goal(a: &str, b: &str) -> bool {
    let (na, nb) = (normalise_goal(a), normalise_goal(b));
    if na == nb {
        return true;
    }
    let wa: Vec<&str> = na.split(' ').filter(|w| !STOP.contains(w)).collect();
    let wb: Vec<&str> = nb.split(' ').filter(|w| !STOP.contains(w)).collect();
    !wa.is_empty() && wa.iter().all(|w| wb.iter().any(|x| same_word(w, x))) && wb.iter().all(|w| wa.iter().any(|x| same_word(w, x)))
}

pub fn status_group(g: &str) -> Option<&'static [&'static str]> {
    Some(match g {
        "active" => &["queued", "running", "paused", "recovery-required"],
        "review" => &["awaiting-approval"],
        "done" => &["done"],
        "failed" => &["failed", "cancelled"],
        "drafted" => &["drafted"],
        _ => return None,
    })
}

fn meta_p(rt: &Rt, meta: &EventMeta) -> EventMeta {
    meta.project(&rt.id)
}
fn emit(ctx: &Ctx, rt: &Rt, kind: &str, payload: Value, meta: &EventMeta) {
    ctx.bus.emit(kind, payload, &meta_p(rt, meta));
}

/// Change one task and save (its `updatedAt` moves).
pub fn with_task<R>(rt: &Rt, id: &str, f: impl FnOnce(&mut Task) -> R) -> Option<R> {
    rt.store.write(|d| {
        let t = d.task_mut(id)?;
        let r = f(t);
        t.updated_at = now_iso();
        Some(r)
    })
}

/// Tasks — not archived or in the Trash, unless `status` asks for `archived` or `trash`.
pub fn list(ctx: &Ctx, rt: &Rt, q: Option<&str>, status: Option<&str>, agent: Option<&str>) -> Vec<Task> {
    let n = q.unwrap_or("").trim().to_lowercase();
    let asked: Vec<&str> = status.unwrap_or("").split(',').map(str::trim).filter(|s| !s.is_empty()).collect();
    let shelf = if asked.contains(&"trash") { Some("trash") } else if asked.contains(&"archived") { Some("archived") } else { None };
    let wanted: Vec<String> = asked.iter().filter(|x| **x != "trash" && **x != "archived").flat_map(|x| status_group(x).map(|g| g.iter().map(|s| s.to_string()).collect()).unwrap_or_else(|| vec![x.to_string()])).collect();
    let roles: Option<Vec<String>> = agent.map(|a| match crate::agents::find(ctx, Some(rt), a) {
        Some(e) => std::iter::once(e.key.clone()).chain(e.aliases).collect(),
        None => vec![a.to_string()],
    });
    rt.store.read(|d| {
        d.tasks
            .iter()
            .filter(|t| match shelf {
                Some("trash") => t.trashed_at.is_some(),
                Some(_) => t.archived_at.is_some() && t.trashed_at.is_none(),
                None => t.archived_at.is_none() && t.trashed_at.is_none(),
            })
            .filter(|t| wanted.is_empty() || wanted.contains(&t.status))
            .filter(|t| roles.as_ref().is_none_or(|r| r.contains(&t.role)))
            .filter(|t| n.is_empty() || t.id.to_lowercase() == n || t.goal.to_lowercase().contains(&n) || t.id.to_lowercase().contains(&n))
            .cloned()
            .collect()
    })
}
pub fn get(rt: &Rt, id: &str) -> ApiResult<Task> {
    rt.store.read(|d| d.task(id).cloned()).ok_or_else(|| not_found("Task", id))
}
pub fn find(rt: &Rt, query: &str) -> Option<Task> {
    let n = query.trim().to_lowercase();
    if n.is_empty() {
        return None;
    }
    rt.store.read(|d| d.tasks.iter().find(|t| t.id.to_lowercase() == n).or_else(|| d.tasks.iter().find(|t| t.goal.to_lowercase().contains(&n))).cloned())
}
pub fn events(rt: &Rt, id: &str) -> ApiResult<Vec<TaskEvent>> {
    get(rt, id)?;
    Ok(rt.store.read(|d| d.events.iter().filter(|e| e.task_id == id).cloned().collect()))
}
pub fn summary(rt: &Rt) -> Value {
    rt.store.read(|d| {
        let mut by: serde_json::Map<String, Value> = serde_json::Map::new();
        for t in &d.tasks {
            let n = by.get(&t.status).and_then(Value::as_i64).unwrap_or(0) + 1;
            by.insert(t.status.clone(), json!(n));
        }
        json!({ "total": d.tasks.len(), "needsDecision": d.tasks.iter().filter(|t| NEEDS_DECISION.contains(&t.status.as_str())).count(), "byStatus": by })
    })
}
/// The most recent live task that owns an isolated worktree (target of `/run @t-N`).
pub fn task_for_branch(rt: &Rt, branch: &str) -> Option<(String, bool)> {
    rt.store.read(|d| d.tasks.iter().find(|x| x.worktree.as_ref().is_some_and(|w| w.branch == branch)).map(|t| (t.id.clone(), !is_terminal(&t.status))))
}

pub fn log_event(rt: &Rt, task_id: &str, kind: &str, text: &str, actor: &str) {
    rt.store.write(|d| {
        d.seq += 1;
        let id = format!("ev-{}", d.seq);
        d.events.push(TaskEvent { id, task_id: task_id.into(), kind: kind.into(), timestamp: now_iso(), actor: actor.into(), text: text.into(), payload_ref: None });
    });
}

/// Run `f` after `ms`, replacing an earlier timer with the same key.
pub fn schedule<F>(rt: &Rt, key: &str, ms: u64, f: F)
where
    F: Future<Output = ()> + Send + 'static,
{
    let token = CancellationToken::new();
    if let Some(old) = rt.timers.lock().insert(key.to_string(), token.clone()) {
        old.cancel();
    }
    let (rt2, key2) = (rt.clone(), key.to_string());
    tokio::spawn(async move {
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_millis(ms)) => {
                {
                    let mut t = rt2.timers.lock();
                    if t.get(&key2).is_some_and(|x| x.is_cancelled()) { return; }
                    t.remove(&key2);
                }
                f.await
            }
            _ = token.cancelled() => {}
        }
    });
}
fn clear_timer(rt: &Rt, key: &str) {
    if let Some(t) = rt.timers.lock().remove(key) {
        t.cancel();
    }
}

fn set_status(ctx: &Ctx, rt: &Rt, id: &str, status: &str, next_action: &str, meta: &EventMeta) {
    let Ok(before) = get(rt, id) else { return };
    let from = before.status.clone();
    // A failure is retried unless a retry can't help (decided now, so the chat message and loops already know).
    let mut decision: Option<RetryDecision> = None;
    if status == "failed" && from != "failed" {
        let auto_off = ctx.global.read(|g| g.settings.auto_retry == Some(false));
        decision = Some(if auto_off {
            RetryDecision::Skip("automatic retries are off".into())
        } else {
            let (all, cs) = rt.store.read(|d| {
                let mut t = d.tasks.clone();
                if let Some(x) = t.iter_mut().find(|x| x.id == id) {
                    x.status = status.into();
                    x.next_action = next_action.into();
                }
                (t, d.changesets.clone())
            });
            let me = all.iter().find(|x| x.id == id).cloned().unwrap();
            retry_decision(&me, &all, &cs)
        });
    }
    let t = with_task(rt, id, |t| {
        t.status = status.into();
        t.next_action = next_action.into();
        // A task that is over can't have calls waiting: nobody would see them.
        if is_terminal(status) {
            t.mcp_calls.iter_mut().filter(|c| c.state == "pending").for_each(|c| c.state = "expired".into());
        }
        match &decision {
            Some(RetryDecision::Retry(a)) => t.retry_note = Some(format!("retrying (attempt {a} of {})", MAX_RETRIES + 1)),
            Some(RetryDecision::Skip(r)) => t.retry_note = Some(format!("not retried: {r}")),
            None => {}
        }
        t.clone()
    })
    .unwrap();
    // The agent learns from how it went (skills from what worked, lessons from failures).
    if from != status && (status == "done" || status == "failed") {
        crate::memory::learn_from_task(ctx, &project_key(&rt.root_str()), &t, status, None);
    }
    emit(ctx, rt, "task.statusChanged", json!({ "taskId": id, "from": from, "to": status }), meta);
    let label = if t.goal.chars().count() > 50 { format!("{}…", take(&t.goal, 47)) } else { t.goal.clone() };
    let name = rt.name().to_string();
    match status {
        "awaiting-approval" => crate::settings::notify(ctx, "approval-needed", &format!("⚠ {} needs approval — {label}", t.role), &name),
        "failed" => crate::settings::notify(ctx, "task-failed", &format!("Task failed — {label}"), &name),
        "recovery-required" | "paused" => crate::settings::notify(ctx, "warning", &format!("⟲ {status} — {label}"), &name),
        "done" => crate::settings::notify(ctx, "info", &format!("✓ Task completed — {label}"), &name),
        _ => {}
    }
    if is_terminal(status) {
        tick(ctx, rt);
    }
    report_to_chat(ctx, rt, &t);
    // The Orchestrator's advice is in: the failed task runs again with it (also when advising itself failed).
    if let Some(of) = t.advisor_for.clone().filter(|_| is_terminal(status) && from != status) {
        let advice = if status == "done" {
            t.result
                .as_ref()
                .filter(|r| !r.summary.is_empty())
                .map(|r| format!("{}{}", r.summary, if r.findings.is_empty() { String::new() } else { format!("\n{}", r.findings.iter().map(|f| format!("- {f}")).collect::<Vec<_>>().join("\n")) }))
                .unwrap_or_default()
        } else {
            String::new()
        };
        let (ctx2, rt2, of2) = (ctx.clone(), rt.clone(), of.clone());
        schedule(rt, &format!("retry:{of}"), if ctx.cfg.stub_llm { 10 } else { 500 }, async move {
            if let Err(e) = retry(&ctx2, &rt2, &of2, Some(advice)).await {
                log_event(&rt2, &of2, "task.retrySkipped", &format!("Retry couldn't start: {}", e.message), "system");
            }
        });
    }
    match decision {
        Some(RetryDecision::Retry(_)) => {
            let (ctx2, rt2, id2) = (ctx.clone(), rt.clone(), id.to_string());
            schedule(rt, &format!("retry:{id}"), if ctx.cfg.stub_llm { 50 } else { 2000 }, async move {
                if let Err(e) = retry(&ctx2, &rt2, &id2, None).await {
                    log_event(&rt2, &id2, "task.retrySkipped", &format!("Retry couldn't start: {}", e.message), "system");
                }
            });
        }
        Some(RetryDecision::Skip(reason)) => {
            log_event(rt, id, "task.retrySkipped", &format!("Not retried: {reason}"), "system");
            emit(ctx, rt, "task.retrySkipped", json!({ "taskId": id, "reason": reason }), meta);
        }
        None => {}
    }
}

/// Run a failed task again as a new task (t-6 retries t-5): same goal, agent, scope and plan position, plus why the last
/// attempt failed. Plan steps waiting on the failed task wait on the retry instead; loops follow it too.
fn retry<'a>(ctx: &'a Ctx, rt: &'a Rt, id: &'a str, advice: Option<String>) -> std::pin::Pin<Box<dyn Future<Output = ApiResult<()>> + Send + 'a>> {
    Box::pin(async move {
        let t = get(rt, id)?;
        if t.status != "failed" || t.retried_by.is_some() {
            return Ok(());
        }
        let req_id = rt.store.read(|d| d.requests.iter().find(|r| r.task_id.as_deref() == Some(&t.id)).map(|r| r.id.clone()));
        // First the Orchestrator looks after it: why did it fail, what's the root cause, what should the agent try instead.
        let advise = ctx.global.read(|g| g.settings.orchestrator_advice != Some(false));
        if advice.is_none() && t.role != "orchestrator" && t.advised_by.is_none() && advise {
            let name = crate::agents::find(ctx, Some(rt), &t.role).map(|a| a.name).unwrap_or_else(|| t.role.clone());
            let evs = events(rt, &t.id).unwrap_or_default();
            let log = evs[evs.len().saturating_sub(12)..].iter().map(|e| format!("- {}", e.text)).collect::<Vec<_>>().join("\n");
            let mut ctx_parts = vec![format!("THE FAILED TASK ({}, {name}, attempt {})\nGoal: {}\nFailed: {}", t.id, t.attempt.unwrap_or(1), t.goal, t.next_action)];
            if t.worktree.is_some() {
                ctx_parts.push("The files you can read are that task's own worktree, with what it left there: none of it is in the project yet.".into());
            }
            if !t.notes.is_empty() {
                ctx_parts.push(format!("Its notes:\n{}", crate::util::tail(&t.notes, 3000)));
            }
            if !log.is_empty() {
                ctx_parts.push(format!("Its last steps:\n{log}"));
            }
            if !t.evidence.tests.is_empty() {
                ctx_parts.push(format!("Test output:\n{}", crate::util::tail(&t.evidence.tests, 3000)));
            }
            let a = create(ctx, rt, CreateTask {
                goal: format!("Advise {name} on {}, which failed: find out why and the root cause, then the approach its next attempt should take instead", t.id),
                role: Some("orchestrator".into()),
                profile: Some("auto".into()),
                acceptance_criteria: Some(format!("Finish with: ROOT CAUSE — one or two sentences, with the evidence (file, line, output); TRY INSTEAD — the concrete steps for {name}'s next attempt. Read the files and output involved; search the web for the error if that helps (web_search, read_page). Do not change any file.")),
                context: Some(ctx_parts.join("\n\n")),
                scope_paths: Some(t.scope.paths.clone()),
                approval_policy: Some("final-only".into()),
                parent_id: t.parent_id.clone(),
                loop_run_id: t.loop_run_id.clone(),
                request_id: req_id,
                advisor_for: Some(t.id.clone()),
                reads_worktree: t.worktree.as_ref().map(|w| w.path.clone()),
                ..Default::default()
            }, &EventMeta::default())
            .await?;
            with_task(rt, &t.id, |x| x.advised_by = Some(a.id.clone()));
            log_event(rt, &t.id, "task.advising", &format!("The Orchestrator is looking into why it failed ({}) before it runs again", a.id), "system");
            emit(ctx, rt, "task.advising", json!({ "taskId": t.id, "advisorId": a.id }), &EventMeta::default());
            return Ok(());
        }
        let why = format!(
            "PREVIOUS ATTEMPT ({}, attempt {}) FAILED: {}\nDo not repeat that: fix its cause first, keep what was right, then finish the goal.{}",
            t.id,
            t.attempt.unwrap_or(1),
            t.next_action,
            advice.filter(|a| !a.is_empty()).map(|a| format!("\n\nTHE ORCHESTRATOR'S ADVICE (it looked into why it failed — follow it):\n{}", take(&a, 4000))).unwrap_or_default()
        );
        let context = [t.context.clone(), Some(why), crate::mcp_calls::sent_note(&t)].into_iter().flatten().collect::<Vec<_>>().join("\n\n");
        let deps: Vec<String> = rt.store.read(|d| t.depends_on.iter().filter(|x| d.tasks.iter().any(|y| &y.id == *x)).cloned().collect());
        let n = create(ctx, rt, CreateTask {
            goal: t.goal.clone(),
            role: Some(t.role.clone()),
            profile: Some(t.profile.clone()),
            acceptance_criteria: t.acceptance_criteria.clone(),
            context: Some(crate::util::tail(&context, 20_000).to_string()),
            scope_paths: Some(t.scope.paths.clone()),
            approval_policy: Some(t.approval_policy.clone()),
            depends_on: deps,
            parent_id: t.parent_id.clone(),
            loop_run_id: t.loop_run_id.clone(),
            request_id: req_id,
            retry_of: Some(t.id.clone()),
            // A step that may only look keeps to that on its next attempt.
            access: Some(AccessPatch { project_commands: t.access.project_commands, mcp_tools: Some(t.access.mcp_tools.clone()), filesystem: (t.access.filesystem == "read").then(|| "read".to_string()), ..Default::default() }),
            ..Default::default()
        }, &EventMeta::default())
        .await?;
        let waiting: Vec<String> = rt.store.read(|d| d.tasks.iter().filter(|x| x.depends_on.contains(&t.id) && !is_terminal(&x.status)).map(|x| x.id.clone()).collect());
        for w in waiting {
            with_task(rt, &w, |d| {
                d.depends_on = d.depends_on.iter().map(|x| if x == &t.id { n.id.clone() } else { x.clone() }).collect();
                if d.next_action.starts_with("Blocked") {
                    d.next_action = format!("Waiting on {}", n.id);
                }
            });
        }
        log_event(rt, &t.id, "task.retried", &format!("Retried as {} (attempt {})", n.id, n.attempt.unwrap_or(2)), "system");
        emit(ctx, rt, "task.retried", json!({ "taskId": t.id, "retryId": n.id, "attempt": n.attempt }), &EventMeta::default());
        tick(ctx, rt);
        Ok(())
    })
}

/// A task created from chat reports back into that conversation: ready for review (with the diff), done, or failed.
fn report_to_chat(ctx: &Ctx, rt: &Rt, t: &Task) {
    let Some(req) = rt.store.read(|d| d.requests.iter().find(|r| r.task_id.as_deref() == Some(&t.id)).cloned()) else { return };
    if !["awaiting-approval", "done", "failed", "paused"].contains(&t.status.as_str()) {
        return;
    }
    let act = |c: String, l: String| ChatAction { command: c, label: l };
    let open_it = act(format!("/task edit {}", t.id), format!("Open {}", t.id));
    let agent_name = crate::agents::find(ctx, Some(rt), &t.role).map(|a| a.name).unwrap_or_else(|| t.role.clone());
    let post = |text: String, actions: Vec<ChatAction>| crate::chat::post_update(ctx, rt, &req.session_id, &text, actions);
    if t.status == "awaiting-approval" {
        let files: Vec<ChangeFile> = crate::changesets::all(rt, Some(&t.id)).into_iter().filter(|c| c.is_open()).flat_map(|c| c.files).collect();
        let list = files.iter().map(|f| format!("`{}` (+{} −{})", f.path, f.additions, f.deletions)).collect::<Vec<_>>().join(", ");
        let mut actions = vec![];
        if !files.is_empty() {
            actions.push(act(format!("/task apply {}", t.id), "Apply & commit".into()));
        }
        actions.push(act(format!("/task diff {}", t.id), "Show diff".into()));
        actions.push(open_it);
        let calls = crate::mcp_calls::open(t);
        let mcp = if calls > 0 { format!(" {}: open the task.", crate::mcp_calls::waiting_text(calls)) } else { String::new() };
        post(
            format!("**{}** is ready for review — {}.{mcp}{}", t.id, if list.is_empty() { "no file changes".to_string() } else { list }, if files.is_empty() { String::new() } else { format!("\n{}", crate::chat_commands::diff_block(&files, 6000)) }),
            actions,
        );
    } else if t.status == "done" && t.next_action.starts_with("Superseded") {
        post(format!("↷ **{}** {} — nothing left for it to do.", t.id, crate::re!(r"^Superseded —").replace(&t.next_action, "superseded —")), vec![open_it]);
    } else if t.status == "done" {
        if req.applied_from_chat == Some(true) {
            return;
        }
        let changed = !crate::changesets::all(rt, Some(&t.id)).is_empty();
        let mut summary = rt.store.read(|d| d.events.iter().rev().find(|e| e.task_id == t.id && e.kind == "agent.finished").map(|e| crate::re!(r"^Finished:\s*").replace(&e.text, "").into_owned()));
        // CyberSecurity's result ends with KOY's tally of its records (confirmed by severity, what needs validation).
        if crate::security::reviews(&t.role) {
            summary = t.result.as_ref().map(|r| r.summary.replace('\n', " — ")).filter(|s| !s.is_empty()).or(summary);
        }
        if changed {
            post(format!("✓ **{}** is done ({agent_name}) — {}", t.id, summary.unwrap_or_else(|| t.goal.clone())), vec![]);
        } else if t.access.filesystem == "read" {
            // Read-only agents (AIOps …) report; changing nothing is their job.
            let mut actions = vec![];
            if t.role == "aiops" && crate::re!(r"(?i)\bTITLE\s*:").is_match(t.result.as_ref().map(|r| r.summary.as_str()).unwrap_or("")) {
                actions.push(act("/git pr".into(), "Open pull request".into()));
            }
            actions.push(open_it);
            post(format!("✓ **{}** is done ({agent_name}){}", t.id, summary.map(|s| format!(" — {s}")).unwrap_or_default()), actions);
        } else {
            post(
                format!("**{}** finished **without changing any files**{}. Check its activity, or describe the task again more specifically.", t.id, summary.map(|s| format!(" — the agent said: \"{s}\"")).unwrap_or_default()),
                vec![open_it],
            );
        }
    } else {
        let icon = if t.status == "failed" { if t.retry_note.as_deref().is_some_and(|n| n.starts_with("retrying")) { "↻" } else { "✕" } } else { "⏸" };
        let note = if t.status == "failed" { t.retry_note.clone().map(|n| format!(" — {n}")).unwrap_or_default() } else { String::new() };
        post(format!("{icon} **{}** {}: {}{note}", t.id, t.status, t.next_action), vec![open_it]);
    }
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct AccessPatch {
    pub filesystem: Option<String>,
    pub shell: Option<Vec<String>>,
    pub network: Option<String>,
    pub mcp_tools: Option<Vec<String>>,
    pub project_commands: Option<bool>,
}
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct BudgetPatch {
    pub token_limit: Option<f64>,
    pub cost_limit: Option<f64>,
    pub time_limit: Option<f64>,
}

/// Task Composer launch (PRD-11) — the request, with the defaults the schema gives.
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct CreateTask {
    pub goal: String,
    pub role: Option<String>,
    pub profile: Option<String>,
    pub context: Option<String>,
    pub loop_run_id: Option<String>,
    pub retry_of: Option<String>,
    pub model_id: Option<String>,
    pub acceptance_criteria: Option<String>,
    pub scope_paths: Option<Vec<String>>,
    pub base_branch: Option<String>,
    pub access: Option<AccessPatch>,
    pub approval_policy: Option<String>,
    pub budget: Option<BudgetPatch>,
    #[serde(default)]
    pub depends_on: Vec<String>,
    pub parent_id: Option<String>,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub confirm_elevated_access: bool,
    pub request_id: Option<String>,
    /// Internal: the Orchestrator advising on a failed task (not part of the public request).
    #[serde(skip)]
    pub advisor_for: Option<String>,
    /// Internal: the failed task's worktree, for its adviser to read.
    #[serde(skip)]
    pub reads_worktree: Option<String>,
}
impl CreateTask {
    pub fn validate(&self) -> ApiResult<()> {
        if self.goal.chars().count() < 3 {
            return Err(validation("goal: Too small: expected string to have >=3 characters"));
        }
        if self.context.as_ref().is_some_and(|c| c.chars().count() > 20_000) {
            return Err(validation("context: Too big: expected string to have <=20000 characters"));
        }
        if let Some(p) = &self.profile {
            if !PROFILE_KEYS.contains(&p.as_str()) {
                return Err(validation(format!("profile: Invalid option: expected one of {}", PROFILE_KEYS.join("|"))));
            }
        }
        if let Some(a) = &self.approval_policy {
            if !APPROVAL_POLICIES.contains(&a.as_str()) {
                return Err(validation("approvalPolicy: Invalid option: expected one of \"every-change\"|\"on-risk\"|\"final-only\""));
            }
        }
        if let Some(b) = &self.budget {
            for (k, v) in [("tokenLimit", b.token_limit), ("costLimit", b.cost_limit), ("timeLimit", b.time_limit)] {
                if v.is_some_and(|v| v <= 0.0) {
                    return Err(validation(format!("budget.{k}: Too small: expected number to be >0")));
                }
            }
        }
        if let Some(a) = &self.access {
            if a.filesystem.as_ref().is_some_and(|f| !["none", "read", "read-write"].contains(&f.as_str())) {
                return Err(validation("access.filesystem: Invalid option"));
            }
            if a.network.as_ref().is_some_and(|f| !["denied", "allowlist"].contains(&f.as_str())) {
                return Err(validation("access.network: Invalid option"));
            }
        }
        Ok(())
    }
}

pub fn max_task_number(tasks: &[Task]) -> u64 {
    tasks.iter().filter_map(|x| crate::re!(r"^t-(\d+)$").captures(&x.id).and_then(|c| c[1].parse::<u64>().ok())).max().unwrap_or(0)
}
fn next_task_id(rt: &Rt) -> String {
    rt.store.write(|d| {
        let n = d.task_seq.unwrap_or_else(|| max_task_number(&d.tasks)) + 1;
        d.task_seq = Some(n);
        format!("t-{n}")
    })
}

pub async fn create(ctx: &Ctx, rt: &Rt, req: CreateTask, meta: &EventMeta) -> ApiResult<Task> {
    req.validate()?;
    let role_req = req.role.clone().unwrap_or_else(|| "implement".into());
    let scope_req = req.scope_paths.clone().unwrap_or_else(|| crate::intent::scope_for_goal(&req.goal));
    let approval = req.approval_policy.clone().unwrap_or_else(|| "on-risk".into());
    let advisor_for = req.advisor_for.clone();
    let trust = crate::trust::require_agent_access(ctx, rt)?;
    crate::agents::require_allowed(ctx, &role_req, meta.client.as_deref())?;
    let agent = crate::agents::find(ctx, Some(rt), &role_req).ok_or_else(|| bad_request("UNKNOWN_ROLE", format!("No agent with role \"{role_req}\" in the roster")))?;
    if agent.key == "orchestrator" && advisor_for.is_none() {
        return Err(bad_request("ORCHESTRATOR_NOT_A_TASK", "The Orchestrator works with you in chat and hands tasks to the other agents — pick one of them (Explore, Implement, Troubleshooter, Quality, AIOps)"));
    }
    for dep in &req.depends_on {
        if rt.store.read(|d| d.task(dep).is_none()) {
            return Err(bad_request("UNKNOWN_DEPENDENCY", format!("Dependency {dep} does not exist")));
        }
    }
    // The same work for the same agent is already queued or under way: that task is the answer, not a second one.
    if !req.draft && req.retry_of.is_none() {
        if let Some(dup) = duplicate_of(rt, &agent.key, &req.goal, req.loop_run_id.as_deref()) {
            log_event(rt, &dup.id, "task.duplicateMerged", &format!("Same goal requested again{} — merged into this task instead of queuing a duplicate", req.request_id.as_ref().map(|r| format!(" (chat request {r})")).unwrap_or_default()), "system");
            if let Some(rid) = &req.request_id {
                rt.store.write(|d| {
                    if let Some(e) = d.requests.iter_mut().find(|r| &r.id == rid && r.task_id.is_none()) {
                        e.task_id = Some(dup.id.clone());
                    }
                });
            }
            emit(ctx, rt, "task.updated", json!({ "taskId": dup.id, "duplicateMerged": true }), meta);
            return Ok(dup);
        }
    }
    // The router evaluates every model for THIS task (goal, role, scope, workspace risk) — not a fixed default.
    let profile = req.profile.clone().unwrap_or_else(|| crate::agents::profile_of(ctx, Some(rt), &agent));
    let resolution = crate::models::resolve(ctx, &profile, Some(&trust), &TaskTraits {
        goal: Some(req.goal.clone()),
        role: Some(agent.key.clone()),
        role_name: Some(agent.name.clone()),
        scope_paths: Some(scope_req.clone()),
        model_id: req.model_id.clone(),
    });
    if !req.draft && resolution.model_id.is_none() {
        // Nothing eligible. If "Allowed for" policies ruled models out, say so (403); otherwise it's availability (409).
        let policy_only = resolution.candidates.as_ref().is_some_and(|c| c.iter().any(|c| c.note.contains("policy doesn't allow")));
        let details = serde_json::to_value(&resolution).unwrap();
        if policy_only {
            emit(ctx, rt, "model.policyDenied", json!({ "role": agent.key, "profile": resolution.resolved }), meta);
            return Err(forbidden("POLICY_DENIED", format!("Model policies don't allow {} to use any {} model", agent.name, resolution.profile.label)).details(details));
        }
        return Err(conflict("MODEL_UNAVAILABLE", resolution.warning.clone().unwrap_or_else(|| "No usable model for this profile".into())).details(details));
    }
    // Harness agents whose template says they don't write files run read-only, whatever the composer asked for.
    let read_only = resolution.resolved == "review-only" || agent.read_only;
    let a = req.access.clone().unwrap_or_default();
    let mut access = TaskAccess {
        filesystem: a.filesystem.clone().unwrap_or_else(|| if read_only { "read".into() } else { "read-write".into() }),
        shell: a.shell.clone().unwrap_or_else(|| if read_only { vec![] } else { DEFAULT_SHELL.iter().map(|s| s.to_string()).collect() }),
        network: a.network.clone().unwrap_or_else(|| "denied".into()),
        mcp_tools: a.mcp_tools.clone().unwrap_or_default(),
        project_commands: a.project_commands,
    };
    // The composer's shell field lists commands *beyond* the defaults: extras add to them, never replace them.
    if !read_only {
        let mut sh: Vec<String> = DEFAULT_SHELL.iter().map(|s| s.to_string()).collect();
        for c in a.shell.clone().unwrap_or_default() {
            if !sh.contains(&c) {
                sh.push(c);
            }
        }
        access.shell = sh;
    } else {
        access.filesystem = "read".into();
        access.shell = vec![];
    }
    // Agents that run things may run the project's own safe commands: test, lint, build, typecheck.
    if access.project_commands.is_none() {
        // CyberSecurity's source-only shell runs the reading commands alone (security::source_command, tools::shell).
        access.project_commands = Some(agent.tool_permissions.iter().any(|p| p == "shell:allowlisted" || p.starts_with("shell:source-only")));
    }
    let has_test_script = std::fs::read_to_string(rt.root().join("package.json")).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()).is_some_and(|j| crate::util::truthy(&j["scripts"]["test"]));
    let elevated = access.network != "denied" || access.shell.iter().any(|c| !DEFAULT_SHELL.contains(&c.as_str()));
    if elevated && !req.confirm_elevated_access {
        return Err(conflict("ELEVATED_ACCESS_CONFIRMATION_REQUIRED", "Shell commands beyond the defaults or network access are elevated access and must be confirmed explicitly").details(serde_json::to_value(&access).unwrap()));
    }
    let id = next_task_id(rt);
    let now = now_iso();
    // Two git processes per task: run them side by side (on a busy machine each spawn is most of a create's time).
    let branch = async {
        match &req.base_branch {
            Some(b) => Some(b.clone()),
            None => crate::git::current_branch(rt).await,
        }
    };
    let (branch, base_revision) = tokio::join!(branch, crate::git::head(rt));
    let base = branch.unwrap_or_else(|| "HEAD".into());
    let notes = format!("{}\n{}", req.goal, req.acceptance_criteria.as_ref().map(|a| format!("\nAcceptance: {a}\n")).unwrap_or_default());
    let mut budget = TaskBudget { token_limit: 300_000.0, cost_limit: 10.0, time_limit: 45.0, tokens_used: 0.0, cost_used: 0.0, time_used: 0.0, stop_condition: Some("Pause with partial result when any limit is reached".into()) };
    // Agents that build and test get room for that: a 24-step backend step already used 256,000 tokens in a real run; a
    // project that allows long commands gets the time to finish them.
    if access.filesystem == "read-write" && access.project_commands == Some(true) {
        budget.token_limit = 600_000.0;
        budget.time_limit = budget.time_limit.max(crate::tools::agent_command_minutes(&rt.root()) + 15.0);
    }
    if let Some(b) = &req.budget {
        if let Some(v) = b.token_limit {
            budget.token_limit = v;
        }
        if let Some(v) = b.cost_limit {
            budget.cost_limit = v;
        }
        if let Some(v) = b.time_limit {
            budget.time_limit = v;
        }
    }
    // Code-writing tasks must pass the project's tests before they count as done (Explore only writes the docs).
    let needs_tests = access.shell.iter().any(|c| crate::re!(r"\btest\b").is_match(c)) || (access.filesystem == "read-write" && access.project_commands == Some(true) && has_test_script && agent.key != "explore");
    let prev_attempt = req.retry_of.as_ref().and_then(|r| rt.store.read(|d| d.task(r).and_then(|x| x.attempt)));
    let t = Task {
        id: id.clone(),
        goal: req.goal.clone(),
        role: agent.key.clone(),
        profile: profile.clone(),
        model_id: resolution.model_id.clone(),
        resolution,
        status: if req.draft { "drafted".into() } else { "queued".into() },
        parent_id: req.parent_id.clone(),
        depends_on: req.depends_on.clone(),
        acceptance_criteria: req.acceptance_criteria.clone(),
        scope: TaskScope { paths: agent.write_scope.clone().unwrap_or(scope_req), base_branch: base },
        access,
        approval_policy: approval,
        budget,
        worktree: None,
        file_path: format!(".koy/tasks/{id}.md"),
        notes,
        next_action: if req.draft { "Draft saved — launch it from Tasks when ready".into() } else { "Queued".into() },
        recovery: None,
        evidence: EvidenceBundle {
            task_id: id.clone(),
            tests: "not run".into(),
            commands: vec![],
            files_changed: vec![],
            findings: vec![],
            completion_state: "incomplete".into(),
            required_evidence: if needs_tests { vec!["tests".into()] } else { vec![] },
            reviewer: None,
            security_records: vec![],
        },
        base_revision,
        created_at: now.clone(),
        updated_at: now,
        started_at: None,
        context: req.context.clone(),
        result: None,
        loop_run_id: req.loop_run_id.clone(),
        attempt: Some(if req.retry_of.is_some() { prev_attempt.unwrap_or(1) + 1 } else { 1 }),
        retry_of: req.retry_of.clone(),
        advisor_for: advisor_for.clone(),
        reads_worktree: req.reads_worktree.clone(),
        ..Default::default()
    };
    rt.store.write(|d| {
        d.tasks.push(t.clone());
        if let Some(prev) = req.retry_of.as_ref().and_then(|r| d.task_mut(r)) {
            prev.retried_by = Some(id.clone());
            prev.updated_at = now_iso();
        }
    });
    write_notes_file(rt, &t);
    let created_text = if req.draft {
        "Draft saved from Task Composer".to_string()
    } else if let Some(l) = &req.loop_run_id {
        format!("Task queued by loop {l}")
    } else {
        "Task queued from Task Composer".to_string()
    };
    log_event(rt, &id, "task.created", &created_text, "user");
    emit(ctx, rt, "task.created", json!({ "taskId": id, "status": t.status }), meta);
    // Tasks created at the same time: another task's tick() must not start this one before its worktree exists.
    if !req.draft {
        rt.preparing.lock().insert(id.clone());
        prepare_worktree(rt, &id).await;
        rt.preparing.lock().remove(&id);
    }
    with_task(rt, &id, |_| ());
    if let Some(rid) = &req.request_id {
        log_event(rt, &id, "task.request", &format!("Created from chat request {rid}"), "user");
        rt.store.write(|d| {
            if let Some(e) = d.requests.iter_mut().find(|r| &r.id == rid) {
                e.task_id = Some(id.clone());
            }
        });
    }
    tick(ctx, rt);
    get(rt, &id)
}

pub struct RunStart {
    pub role: String,
    pub goal: String,
    pub parent_id: Option<String>,
    pub events: Vec<(String, String)>,
}
#[derive(Default)]
pub struct RunFinish {
    pub ok: bool,
    pub summary: String,
    pub findings: Option<Vec<String>>,
    pub commands: Option<Vec<String>>,
    pub events: Vec<(String, String)>,
}
pub struct RunRecord {
    pub role: String,
    pub goal: String,
    pub ok: bool,
    pub summary: String,
    pub findings: Vec<String>,
    pub events: Vec<(String, String, Option<String>)>,
    pub model_id: Option<String>,
    pub loop_run_id: Option<String>,
    pub started_at: Option<String>,
    pub parent_id: Option<String>,
    pub running: bool,
}

/// A plan can be made before the project has any tests (a new project has no package.json yet), so what `create` decided
/// isn't final: once the task's own folder has a test script, a code-writing task must pass it like any other.
pub fn require_tests_if_present(rt: &Rt, id: &str, dir: &std::path::Path) {
    with_task(rt, id, |t| {
        if t.access.filesystem == "read-write" && t.access.project_commands == Some(true) && t.role != "explore" && !t.evidence.required_evidence.iter().any(|r| r == "tests") && crate::tools::package_scripts(dir).iter().any(|s| s == "test") {
            t.evidence.required_evidence.push("tests".into());
        }
    });
}

/// A run that is still going (a pipeline step, a watch): shown as running in Tasks until finish_run().
pub fn start_run(ctx: &Ctx, rt: &Rt, r: RunStart, meta: &EventMeta) -> Task {
    record_run(ctx, rt, RunRecord {
        role: r.role,
        goal: r.goal,
        ok: true,
        summary: String::new(),
        findings: vec![],
        events: r.events.into_iter().map(|(k, t)| (k, t, None)).collect(),
        model_id: None,
        loop_run_id: None,
        started_at: None,
        parent_id: r.parent_id,
        running: true,
    }, meta)
}
pub fn finish_run(ctx: &Ctx, rt: &Rt, id: &str, r: RunFinish, meta: &EventMeta) -> Option<Task> {
    let role = rt.store.read(|d| d.task(id).map(|t| t.role.clone()))?;
    for (k, t) in &r.events {
        log_event(rt, id, k, t, &role);
    }
    let (from, t) = with_task(rt, id, |t| {
        let from = t.status.clone();
        t.status = if r.ok { "done".into() } else { "failed".into() };
        t.next_action = if r.ok { "Done".into() } else { "Failed — see the activity log".into() };
        t.result = Some(TaskResult { summary: take(&r.summary, 4000).to_string(), findings: r.findings.clone().unwrap_or_default() });
        if let Some(c) = &r.commands {
            t.evidence.commands = c.clone();
        }
        t.evidence.findings = r.findings.clone().unwrap_or_default();
        t.evidence.completion_state = if r.ok { "complete".into() } else { "incomplete".into() };
        (from, t.clone())
    })?;
    log_event(rt, id, if r.ok { "task.done" } else { "task.failed" }, if r.ok { "Finished" } else { "Failed" }, "system");
    emit(ctx, rt, "task.statusChanged", json!({ "taskId": id, "from": from, "to": t.status }), meta);
    Some(t)
}

/// Work an agent did outside a task — an Orchestrator reply that read files or planned, a scan — recorded as a finished
/// task (done / failed) with its activity log, so every agent run shows in Tasks.
pub fn record_run(ctx: &Ctx, rt: &Rt, r: RunRecord, meta: &EventMeta) -> Task {
    let agent = crate::agents::find(ctx, Some(rt), &r.role);
    let id = next_task_id(rt);
    let now = now_iso();
    let profile = agent.as_ref().map(|a| crate::agents::profile_of(ctx, Some(rt), a)).unwrap_or_else(|| "auto".into());
    let trust = crate::trust::get(ctx, rt);
    let resolution = crate::models::resolve(ctx, &profile, trust.as_ref(), &TaskTraits {
        role: Some(r.role.clone()),
        role_name: Some(agent.as_ref().map(|a| a.name.clone()).unwrap_or_else(|| r.role.clone())),
        model_id: r.model_id.clone(),
        ..Default::default()
    });
    let goal = take(crate::util::squash_ws(&r.goal).trim(), 300).to_string();
    let goal = if goal.is_empty() { "(run)".into() } else { goal };
    let started = r.started_at.clone().unwrap_or_else(|| now.clone());
    let t = Task {
        id: id.clone(),
        goal: goal.clone(),
        role: agent.as_ref().map(|a| a.key.clone()).unwrap_or_else(|| r.role.clone()),
        profile,
        model_id: r.model_id.clone().or_else(|| resolution.model_id.clone()),
        resolution,
        status: if r.running { "running".into() } else if r.ok { "done".into() } else { "failed".into() },
        parent_id: r.parent_id.clone(),
        depends_on: vec![],
        acceptance_criteria: None,
        scope: TaskScope { paths: vec![], base_branch: "HEAD".into() },
        access: TaskAccess { filesystem: "read".into(), shell: vec![], network: "denied".into(), mcp_tools: vec![], project_commands: None },
        approval_policy: "final-only".into(),
        budget: TaskBudget { stop_condition: Some("Recorded run".into()), ..Default::default() },
        worktree: None,
        file_path: format!(".koy/tasks/{id}.md"),
        notes: format!("{goal}\n\n{}\n", r.summary),
        next_action: if r.running { "Running".into() } else if r.ok { "Done".into() } else { "Failed — see the activity log".into() },
        recovery: None,
        evidence: EvidenceBundle { task_id: id.clone(), tests: "not run".into(), findings: r.findings.clone(), completion_state: if r.ok { "complete".into() } else { "incomplete".into() }, ..Default::default() },
        base_revision: None,
        created_at: started.clone(),
        updated_at: now,
        started_at: Some(started),
        context: None,
        result: Some(TaskResult { summary: take(&r.summary, 4000).to_string(), findings: r.findings.clone() }),
        loop_run_id: r.loop_run_id.clone(),
        attempt: Some(1),
        ..Default::default()
    };
    rt.store.write(|d| d.tasks.push(t.clone()));
    write_notes_file(rt, &t);
    let actor_default = agent.as_ref().map(|a| a.key.clone()).unwrap_or_else(|| "system".into());
    for (k, text, actor) in &r.events {
        log_event(rt, &id, k, text, actor.as_deref().unwrap_or(&actor_default));
    }
    if !r.running {
        log_event(rt, &id, if r.ok { "task.done" } else { "task.failed" }, if r.ok { "Finished" } else { "Failed" }, "system");
    }
    emit(ctx, rt, "task.created", json!({ "taskId": id, "status": t.status }), meta);
    t
}

/// An open task of this agent (in this project, same loop run or none) whose goal asks for the same work.
pub fn duplicate_of(rt: &Rt, role: &str, goal: &str, loop_run_id: Option<&str>) -> Option<Task> {
    rt.store.read(|d| {
        d.tasks
            .iter()
            .find(|t| t.role == role && OPEN.contains(&t.status.as_str()) && t.archived_at.is_none() && t.trashed_at.is_none() && t.loop_run_id.as_deref() == loop_run_id && same_goal(&t.goal, goal))
            .cloned()
    })
}

/// `by_task` just committed `files`: tasks whose work that already was are superseded rather than left waiting.
pub async fn supersede_landed(ctx: &Ctx, rt: &Rt, by_task: &str, files: &[String], commit: &str) {
    let by = rt.store.read(|d| d.task(by_task).cloned());
    let landed: Vec<String> = files.iter().map(|f| f.to_lowercase()).collect();
    let candidates: Vec<Task> = rt.store.read(|d| d.tasks.iter().filter(|x| x.id != by_task && crate::mcp_calls::open(x) == 0 && (x.status == "awaiting-approval" || x.status == "queued")).cloned().collect());
    for t in candidates {
        if rt.preparing.lock().contains(&t.id) {
            continue;
        }
        let mut why: Option<String> = None;
        if t.status == "awaiting-approval" {
            let open: Vec<ChangeSet> = crate::changesets::all(rt, Some(&t.id)).into_iter().filter(|c| c.is_open()).collect();
            let mut all = !open.is_empty();
            for c in &open {
                for f in &c.files {
                    if all && !already_has(rt, c.base_revision.as_deref(), &f.path, &f.patch).await {
                        all = false;
                    }
                }
            }
            if all {
                let reason = format!("Superseded — already in the project ({by_task}, {})", take(commit, 7));
                rt.store.write(|d| {
                    for c in d.changesets.iter_mut().filter(|c| c.task_id == t.id && c.is_open()) {
                        c.status = "rejected".into();
                        c.rejection_reason = Some(reason.clone());
                        c.reviewer = Some("KOY".into());
                        c.reviewed_at = Some(now_iso());
                    }
                });
                why = Some(format!("its change is already in the project (committed by {by_task})"));
            }
        } else if let Some(by) = &by {
            if t.role == by.role && !depends_on(rt, &t, by_task) {
                // A later step of the same plan builds on the change rather than repeating it.
                let named = goal_files(&t.goal);
                if !named.is_empty() && named.iter().all(|f| landed.contains(f)) && same_goal(&t.goal, &by.goal) {
                    why = Some(format!("{by_task} already did the same work on {}", named.join(", ")));
                }
            }
        }
        let Some(why) = why else { continue };
        if t.status == "queued" {
            if let Some(w) = &t.worktree {
                crate::git::remove_worktree(rt, &w.path, Some(&w.branch)).await;
            }
            with_task(rt, &t.id, |x| x.worktree = None);
        }
        with_task(rt, &t.id, |x| x.evidence.completion_state = "complete".into());
        log_event(rt, &t.id, "task.superseded", &format!("Superseded: {why} ({})", take(commit, 7)), "system");
        set_status(ctx, rt, &t.id, "done", &format!("Superseded — {why}"), &EventMeta::default());
    }
}
/// `t` waits on `id`, directly or through other tasks.
fn depends_on(rt: &Rt, t: &Task, id: &str) -> bool {
    let all = rt.store.read(|d| d.tasks.clone());
    fn walk(all: &[Task], t: &Task, id: &str, seen: &mut std::collections::HashSet<String>) -> bool {
        if !seen.insert(t.id.clone()) {
            return false;
        }
        t.depends_on.iter().any(|d| d == id || all.iter().find(|y| &y.id == d).is_some_and(|x| walk(all, x, id, seen)))
    }
    walk(&all, t, id, &mut Default::default())
}
/// The project's file already has exactly the content this change gives it.
async fn already_has(rt: &Rt, base_revision: Option<&str>, rel: &str, patch: &str) -> bool {
    use crate::changesets::lf;
    // Compared in LF: the file on disk has CRLF where Git converts line endings (Git for Windows' default).
    let now = std::fs::read_to_string(rt.root().join(rel)).ok().map(|n| lf(&n));
    if crate::re!(r"(?m)^deleted file mode").is_match(patch) {
        return now.is_none();
    }
    let patch = lf(patch);
    let patch = patch.as_str();
    let base: Option<Option<String>> = match base_revision {
        Some(rev) => Some(crate::git::show(rt, rev, rel).await.map(|b| lf(&b))),
        None => crate::diff::patch_base(patch).ok(),
    };
    match (base, now) {
        (Some(b), Some(n)) => crate::diff::apply_patch(b.as_deref(), patch).as_deref() == Some(n.as_str()),
        _ => false,
    }
}

/// PRD-13: implementation tasks never touch the developer's active worktree.
async fn prepare_worktree(rt: &Rt, id: &str) {
    let Ok(t) = get(rt, id) else { return };
    // A reviewer in a plan (CyberSecurity, AIOps) only reads — but it must read the earlier steps' work, which isn't in
    // the project until you approve it: a worktree it can't write to.
    if t.access.filesystem != "read-write" && t.depends_on.is_empty() {
        return;
    }
    let Some(base) = t.base_revision.clone() else {
        log_event(rt, id, "worktree.skipped", "No Git commit to pin — worktree not created. Shell/file tools are disabled until the project has a commit.", "system");
        return;
    };
    if !crate::git::is_repo(rt).await {
        log_event(rt, id, "worktree.skipped", "No Git commit to pin — worktree not created. Shell/file tools are disabled until the project has a commit.", "system");
        return;
    }
    let slug = slugify(&t.goal);
    let branch = format!("agent/{slug}-{}", crate::util::rand_hex(2));
    let rel = format!(".koy/worktrees/{slug}-{id}");
    let dir = rt.root().join(&rel);
    match crate::git::add_worktree(rt, &dir, &branch, &base).await {
        Ok(()) => {
            // A worktree keeps the task's files apart. It isn't a sandbox, and nothing here runs in a container.
            with_task(rt, id, |x| x.worktree = Some(Worktree { path: dir.to_string_lossy().into_owned(), branch: branch.clone(), sandbox: "git worktree".into() }));
            log_event(rt, id, "worktree.created", &format!("Worktree created at pinned base revision {} on {branch}", take(&base, 7)), "system");
        }
        Err(e) => log_event(rt, id, "worktree.failed", &format!("Could not create worktree: {e}"), "system"),
    }
}

/// DAG scheduler (PRD-01): a task starts when every dependency is done.
pub fn tick(ctx: &Ctx, rt: &Rt) {
    let queued: Vec<Task> = rt.store.read(|d| d.tasks.iter().filter(|x| x.status == "queued").cloned().collect());
    for t in queued {
        // Cancelling a plan's later steps below ticks again: this list may be out of date.
        if rt.preparing.lock().contains(&t.id) || rt.store.read(|d| d.task(&t.id).is_none_or(|x| x.status != "queued")) {
            continue;
        }
        let deps: Vec<Option<Task>> = rt.store.read(|d| t.depends_on.iter().map(|id| d.task(id).cloned()).collect());
        if let Some(bad) = deps.iter().enumerate().find(|(_, x)| x.as_ref().is_none_or(|x| x.status == "failed" || x.status == "cancelled")) {
            let (bid, bst) = match bad.1 {
                Some(x) => (x.id.clone(), x.status.clone()),
                None => (t.depends_on[bad.0].clone(), "missing".into()),
            };
            // It will never run: a dependency that was cancelled, or failed with no retry coming. A failure that is being
            // retried keeps its plan waiting (the retry takes its place).
            let ended = bad.1.as_ref().is_some_and(|x| x.status == "cancelled" || x.retry_note.as_deref().is_some_and(|n| n.starts_with("not retried")));
            if ended {
                let why = format!("Cancelled: {bid} {} and this step needs it. Make a new plan to run it", if bst == "cancelled" { "was cancelled" } else { "failed" });
                log_event(rt, &t.id, "task.cancelled", &why, "system");
                set_status(ctx, rt, &t.id, "cancelled", &why, &EventMeta::default());
                continue;
            }
            if !t.next_action.starts_with("Blocked") {
                with_task(rt, &t.id, |x| x.next_action = format!("Blocked: dependency {bid} {bst}"));
            }
            continue;
        }
        if deps.iter().all(|x| x.as_ref().is_some_and(|x| x.status == "done")) {
            // Autoscale: the computer has room for only so many agent tasks at once.
            if let Some(why) = crate::autoscale::wait_reason(ctx) {
                if t.next_action != why && !t.next_action.starts_with("Paused: the computer is busy") {
                    with_task(rt, &t.id, |x| x.next_action = why.clone());
                }
                continue;
            }
            start(ctx, rt, &t.id);
        } else {
            let w = format!("Waiting on {}", deps.iter().flatten().filter(|x| x.status != "done").map(|x| x.id.clone()).collect::<Vec<_>>().join(", "));
            if t.next_action != w {
                with_task(rt, &t.id, |x| x.next_action = w.clone());
            }
        }
    }
}

fn start(ctx: &Ctx, rt: &Rt, id: &str) {
    let Ok(t) = get(rt, id) else { return };
    // A task paused by autoscale goes on in its worktree as it left it (only its first start builds on earlier steps).
    let first = t.started_at.is_none();
    // A plan step builds on the steps before it: their results join its context.
    let earlier: Vec<String> = rt.store.read(|d| {
        t.depends_on
            .iter()
            .filter_map(|x| d.task(x))
            .filter(|x| x.result.as_ref().is_some_and(|r| !r.summary.is_empty()))
            .map(|x| {
                let r = x.result.as_ref().unwrap();
                format!(
                    "{} ({}): {}{}{}",
                    x.id,
                    x.role,
                    r.summary,
                    if r.findings.is_empty() { String::new() } else { format!("\n{}", r.findings.iter().map(|f| format!("- {f}")).collect::<Vec<_>>().join("\n")) },
                    if x.evidence.files_changed.is_empty() { String::new() } else { format!("\nFiles changed: {}", x.evidence.files_changed.join(", ")) }
                )
            })
            .collect()
    });
    with_task(rt, id, |x| {
        x.started_at = Some(now_iso());
        if !earlier.is_empty() && !x.context.as_deref().unwrap_or("").contains("RESULTS OF EARLIER STEPS") {
            let c = format!("{}RESULTS OF EARLIER STEPS\n{}", x.context.as_ref().map(|c| format!("{c}\n\n")).unwrap_or_default(), earlier.join("\n\n"));
            x.context = Some(take(&c, 20_000).to_string());
        }
    });
    set_status(ctx, rt, id, "running", "Agent is working — events stream into Activity", &EventMeta::default());
    log_event(rt, id, "task.started", &format!("{} started on {}", t.role, t.resolution.model_name.clone().unwrap_or_else(|| "model".into())), &t.role);
    if !ctx.cfg.run_agents {
        return;
    }
    if t.depends_on.is_empty() || t.worktree.is_none() || !first {
        return crate::runner::start(ctx, rt, id);
    }
    let (ctx2, rt2, id2) = (ctx.clone(), rt.clone(), id.to_string());
    tokio::spawn(async move {
        build_on_earlier_steps(&rt2, &id2).await;
        if get(&rt2, &id2).is_ok_and(|t| t.status == "running") {
            crate::runner::start(&ctx2, &rt2, &id2);
        }
    });
}

/// The steps that wait for this one, directly or through others — in order.
pub fn later_steps(rt: &Rt, id: &str) -> Vec<String> {
    rt.store.read(|d| {
        let mut out: Vec<String> = vec![];
        let mut frontier = vec![id.to_string()];
        while let Some(cur) = frontier.pop() {
            for x in d.tasks.iter().filter(|x| x.depends_on.contains(&cur) && !is_terminal(&x.status)) {
                if !out.contains(&x.id) {
                    out.push(x.id.clone());
                    frontier.push(x.id.clone());
                }
            }
        }
        out.sort_by_key(|x| x.trim_start_matches("t-").parse::<u64>().unwrap_or(0));
        out
    })
}

/// The Troubleshooter step that waits for this one (a plan's "test → fix"), if any.
pub fn fixer_after(rt: &Rt, id: &str) -> Option<String> {
    rt.store.read(|d| d.tasks.iter().find(|x| x.role == "troubleshoot" && x.depends_on.iter().any(|y| y == id) && !is_terminal(&x.status)).map(|x| x.id.clone()))
}

/// Every task this one waits for, directly or through others — oldest step first.
pub fn earlier_steps(rt: &Rt, t: &Task) -> Vec<String> {
    fn walk(all: &[Task], deps: &[String], out: &mut Vec<String>) {
        for d in deps {
            if out.contains(d) {
                continue;
            }
            if let Some(x) = all.iter().find(|y| &y.id == d) {
                walk(all, &x.depends_on, out);
            }
            if !out.contains(d) {
                out.push(d.clone());
            }
        }
    }
    let mut out = vec![];
    rt.store.read(|d| walk(&d.tasks, &t.depends_on, &mut out));
    out
}

/// A plan step builds on the steps before it. Its worktree was pinned when the plan was made — before those steps wrote
/// anything — so when it starts, it moves to the project as it is now, plus the earlier steps' changes still waiting for
/// your review (oldest first), committed in the worktree as its base. Quality then tests the code Implement wrote, the
/// Troubleshooter fixes what is really there, and each step's own change set stays only what that step did.
async fn build_on_earlier_steps(rt: &Rt, id: &str) {
    let Ok(t) = get(rt, id) else { return };
    let Some(w) = t.worktree.clone() else { return };
    let Some(head) = crate::git::head(rt).await else { return };
    let wp = std::path::PathBuf::from(&w.path);
    let git = |args: Vec<String>| {
        let wp = wp.clone();
        async move { crate::git::run("git", &args.iter().map(String::as_str).collect::<Vec<_>>(), &wp, 60_000, &[]).await }
    };
    if git(vec!["reset".into(), "--hard".into(), "-q".into(), head.clone()]).await.code != 0 {
        return log_event(rt, id, "worktree.rebase-failed", "Couldn't move the worktree to the current project — this step works on the project as it was when the plan was made", "system");
    }
    let open: Vec<ChangeSet> = earlier_steps(rt, &t).iter().flat_map(|s| crate::changesets::all(rt, Some(s))).filter(ChangeSet::is_open).collect();
    let (mut used, mut skipped) = (Vec::<String>::new(), Vec::<String>::new());
    let tmp = rt.root().join(".koy");
    let _ = std::fs::create_dir_all(&tmp);
    for cs in &open {
        for f in &cs.files {
            let p = tmp.join(format!("step-{id}-{}.patch", crate::util::rand_hex(3)));
            if std::fs::write(&p, if f.patch.ends_with('\n') { f.patch.clone() } else { format!("{}\n", f.patch) }).is_err() {
                continue;
            }
            let r = git(vec!["apply".into(), "--3way".into(), "--whitespace=nowarn".into(), p.to_string_lossy().into_owned()]).await;
            let _ = std::fs::remove_file(&p);
            if r.code == 0 { &mut used } else { &mut skipped }.push(format!("{} ({})", f.path, cs.task_id));
        }
    }
    // Quality's stub data is git-ignored, so it is in no change set: its tests need it, so it comes along — the project's
    // first, then each earlier step's (as approving a change copies it into the project).
    let stub = crate::agents::STUB_DATA_DIR;
    let steps = earlier_steps(rt, &t);
    let sources: Vec<std::path::PathBuf> = std::iter::once(rt.root()).chain(rt.store.read(|d| steps.iter().filter_map(|s| d.task(s).and_then(|x| x.worktree.as_ref()).map(|w| std::path::PathBuf::from(&w.path))).collect::<Vec<_>>())).collect();
    for src in sources.iter().map(|s| s.join(stub)).filter(|s| s.is_dir()) {
        if crate::homefs::copy_all(&src, &wp.join(stub)).is_ok() && !used.iter().any(|u| u.starts_with(stub)) {
            used.push(format!("{stub}/ (stub data)"));
        }
    }
    let mut base = head.clone();
    if !used.is_empty() {
        let tasks: Vec<String> = open.iter().map(|c| c.task_id.clone()).fold(vec![], |mut v, x| {
            if !v.contains(&x) {
                v.push(x);
            }
            v
        });
        git(vec!["add".into(), "-A".into()]).await;
        let c = git(vec!["-c".into(), "user.name=KOY".into(), "-c".into(), "user.email=koy@localhost".into(), "commit".into(), "-q".into(), "--no-verify".into(), "-m".into(), format!("KOY: earlier plan steps {} (waiting for review)", tasks.join(", "))]).await;
        if c.code == 0 {
            let r = git(vec!["rev-parse".into(), "HEAD".into()]).await;
            if r.code == 0 {
                base = r.stdout.trim().to_string();
            }
        }
    }
    with_task(rt, id, |x| x.base_revision = Some(base.clone()));
    let mut text = format!("Worktree moved to the current project ({})", take(&head, 7));
    if !used.is_empty() {
        text.push_str(&format!(", with the earlier steps' changes waiting for review: {}", used.join(", ")));
    }
    if !skipped.is_empty() {
        text.push_str(&format!(" — couldn't add {}", skipped.join(", ")));
    }
    log_event(rt, id, "worktree.rebased", &text, "system");
}

/// Called by the runner when the agent finished (or hit its step limit) and its edits are staged.
pub fn agent_finished(ctx: &Ctx, rt: &Rt, id: &str, staged: bool) {
    let Ok(t) = get(rt, id) else { return };
    if t.status != "running" {
        return;
    }
    let calls = crate::mcp_calls::open(&t);
    if calls > 0 {
        // Whatever the approval policy says of code, a call to the outside is the user's decision.
        set_status(ctx, rt, id, "awaiting-approval", &crate::mcp_calls::waiting_text(calls), &EventMeta::default());
    } else if !staged || t.approval_policy == "final-only" {
        complete(ctx, rt, id);
    } else {
        set_status(ctx, rt, id, "awaiting-approval", REVIEW_ACTION, &EventMeta::default());
    }
}
/// Autoscale: a running task goes back to the queue while the computer is busy; it goes on when there is room.
pub fn pause_for_load(ctx: &Ctx, rt: &Rt, id: &str, why: &str) {
    let Ok(t) = get(rt, id) else { return };
    if t.status != "running" {
        return;
    }
    crate::runner::stop(rt, id);
    log_event(rt, id, "task.paused", why, "system");
    set_status(ctx, rt, id, "queued", why, &EventMeta::default());
}
/// Afliz AI Router refused the task's next step because an allowance is used up: the task pauses with what it did so far
/// (its worktree, its activity) instead of failing, and Resume carries on from there — for the daily allowance, the task
/// view offers it at the reset ("Try again at reset").
pub fn pause_for_router(ctx: &Ctx, rt: &Rt, id: &str, r: crate::account::RouterRefusal) {
    let Ok(t) = get(rt, id) else { return };
    if t.status != "running" {
        return;
    }
    let why = router_pause_text(&r, now_ms());
    clear_timer(rt, id);
    log_event(rt, id, "task.paused", &format!("{why} ({})", take(&r.message, 200)), "system");
    with_task(rt, id, |x| x.router_limit = Some(r));
    emit(ctx, rt, "task.paused", json!({ "taskId": id, "reason": "router-limit" }), &EventMeta::default());
    set_status(ctx, rt, id, "paused", &why, &EventMeta::default());
}
/// The task's result while the router's allowance is used up: which one, and when it's back (or KOY asks again).
fn router_pause_text(r: &crate::account::RouterRefusal, now: i64) -> String {
    let when = crate::account::back_at(r.until, now);
    match (r.kind.as_str(), when.is_empty()) {
        (_, true) => router_pause_reason(&r.kind).to_string(),
        ("day", false) => format!("Afliz AI Router: today's allowance is used up, back at {when} — what the agent did so far is kept. Try again at reset"),
        (_, false) => format!("{} (KOY asks the router again at {when})", router_pause_reason(&r.kind)),
    }
}

/// The runner moved a task to another model: the task says so (its model, `modelSwitches`, what it's doing next) and so
/// does its activity log; a key billed per token is named as such.
pub fn note_model_switch(ctx: &Ctx, rt: &Rt, id: &str, to_id: &str, reason: &str, actor: &str) {
    let models = crate::models::list_models(ctx);
    let name = |mid: &str| models.iter().find(|m| m.id == mid).map(|m| m.name.clone()).unwrap_or_else(|| mid.to_string());
    let Ok(t) = get(rt, id) else { return };
    let from = name(t.model_id.as_deref().unwrap_or_default());
    let to = name(to_id);
    let paid = models.iter().find(|m| m.id == to_id).is_some_and(crate::runner::pays_per_token);
    let text = format!("Switched from {from} to {to}{}: {reason}", if paid { " (billed per token on your key)" } else { "" });
    with_task(rt, id, |x| {
        x.model_id = Some(to_id.to_string());
        x.resolution.model_id = Some(to_id.to_string());
        x.resolution.model_name = Some(to.clone());
        x.model_switches.push(ModelSwitch { from: from.clone(), to: to.clone(), reason: take(reason, 300).to_string(), at: now_iso(), paid });
        x.next_action = text.clone();
    });
    log_event(rt, id, "runner.modelSwitched", &text, actor);
    emit(ctx, rt, "task.updated", json!({ "taskId": id, "modelSwitched": { "from": from, "to": to, "paid": paid } }), &EventMeta::default());
}
fn router_pause_reason(kind: &str) -> &'static str {
    match kind {
        "month" => "Afliz AI Router: this month's allowance is used up — what the agent did so far is kept. Resume when it's back",
        "org" => "Afliz AI Router: your organization's allowance is used up — what the agent did so far is kept. Ask your organization's admin, then resume",
        _ => "Afliz AI Router: today's allowance is used up — what the agent did so far is kept. Try again at reset",
    }
}
pub fn fail_task(ctx: &Ctx, rt: &Rt, id: &str, why: &str) {
    let Ok(t) = get(rt, id) else { return };
    if is_terminal(&t.status) {
        return;
    }
    log_event(rt, id, "task.failed", why, "system");
    set_status(ctx, rt, id, "failed", why, &EventMeta::default());
}

pub fn checkpoint(ctx: &Ctx, rt: &Rt, id: &str, text: &str) {
    let hhmm = chrono::Local::now().format("%H:%M").to_string();
    with_task(rt, id, |t| {
        let mut done = t.recovery.as_ref().map(|r| r.completed_actions.clone()).unwrap_or_default();
        done.push(text.into());
        t.recovery = Some(RecoveryInfo { last_checkpoint: format!("{hhmm} — {text}"), completed_actions: done, uncommitted_patch: None });
    });
    log_event(rt, id, "task.checkpointed", &format!("Checkpoint: {text}"), "system");
    emit(ctx, rt, "task.checkpointed", json!({ "taskId": id, "text": text }), &EventMeta::default());
}

/// PRD-15 completion gate.
pub fn complete(ctx: &Ctx, rt: &Rt, id: &str) {
    let Ok(t) = get(rt, id) else { return };
    if t.status != "running" {
        return;
    }
    let files: Vec<String> = crate::changesets::all(rt, Some(id)).into_iter().flat_map(|c| c.files.into_iter().map(|f| f.path)).collect();
    let ev = with_task(rt, id, |t| {
        for f in &files {
            if !t.evidence.files_changed.contains(f) {
                t.evidence.files_changed.push(f.clone());
            }
        }
        t.evidence.clone()
    })
    .unwrap();
    // Quality's failing tests, handed to the Troubleshooter step after it, are the evidence that step needs — not a gap.
    let handed_to = (t.role == "quality").then(|| fixer_after(rt, id)).flatten().filter(|_| crate::re!(r"(?i)VERDICT:\s*FAIL").is_match(&t.result.as_ref().map(|r| r.summary.clone()).unwrap_or_default()));
    // So are CyberSecurity's confirmed findings (critical ones too): the step after it fixes them.
    let security_to = crate::security::reviews(&t.role).then(|| fixer_after(rt, id)).flatten().filter(|_| !ev.findings.is_empty());
    let missing: Vec<String> = validate_evidence(&ev)
        .into_iter()
        .filter(|m| handed_to.is_none() || !m.starts_with("tests"))
        .filter(|m| security_to.is_none() || m != "unresolved blocking findings")
        .collect();
    emit(ctx, rt, "evidence.recorded", json!({ "taskId": id, "filesChanged": files.len() }), &EventMeta::default());
    if !missing.is_empty() {
        with_task(rt, id, |t| t.evidence.completion_state = "blocked".into());
        emit(ctx, rt, "task.completionValidated", json!({ "taskId": id, "ok": false, "missing": missing }), &EventMeta::default());
        log_event(rt, id, "completion.rejected", &format!("Completion refused — missing evidence: {}", missing.join(", ")), "system");
        return set_status(ctx, rt, id, "failed", &format!("Required evidence missing: {}", missing.join(", ")), &EventMeta::default());
    }
    with_task(rt, id, |t| t.evidence.completion_state = "complete".into());
    emit(ctx, rt, "task.completionValidated", json!({ "taskId": id, "ok": true }), &EventMeta::default());
    if let Some(next) = &handed_to {
        log_event(rt, id, "task.handedOver", &format!("VERDICT: FAIL — the failing tests and findings go to the Troubleshooter ({next})"), "system");
        return set_status(ctx, rt, id, "done", &format!("Done — what fails is handed to the Troubleshooter ({next})"), &EventMeta::default());
    }
    if let Some(next) = &security_to {
        let n = ev.findings.len();
        log_event(rt, id, "task.handedOver", &format!("{n} confirmed finding{} with {} fix go{} to the Troubleshooter ({next})", crate::util::plural(n), if n == 1 { "its" } else { "their" }, if n == 1 { "es" } else { "" }), "system");
        return set_status(ctx, rt, id, "done", &format!("Done — what it confirmed is handed to the Troubleshooter ({next})"), &EventMeta::default());
    }
    log_event(rt, id, "task.done", "Completion validated against required evidence", "system");
    set_status(ctx, rt, id, "done", "Complete — no further action", &EventMeta::default());
}

pub fn approve(ctx: &Ctx, rt: &Rt, id: &str, actor: &str, meta: &EventMeta) -> ApiResult<Task> {
    let t = get(rt, id)?;
    if t.status != "awaiting-approval" {
        return Err(conflict("NOT_AWAITING_APPROVAL", format!("Task {id} is {}, not awaiting approval", t.status)));
    }
    let calls = crate::mcp_calls::open(&t);
    if calls > 0 {
        return Err(conflict("MCP_CALLS_WAITING", format!("Task {id}: {}", crate::mcp_calls::waiting_text(calls))));
    }
    log_event(rt, id, "task.approved", "Approved — continuing", actor);
    emit(ctx, rt, "task.approved", json!({ "taskId": id }), &meta.actor(actor));
    set_status(ctx, rt, id, "running", "Resumed after approval — waiting for the next checkpoint", meta);
    // The agent's work is staged; approval closes it out through the evidence gate.
    let (ctx2, rt2, id2) = (ctx.clone(), rt.clone(), id.to_string());
    schedule(rt, id, 0, async move { complete(&ctx2, &rt2, &id2) });
    get(rt, id)
}
pub fn decline(ctx: &Ctx, rt: &Rt, id: &str, reason: &str, actor: &str, meta: &EventMeta) -> ApiResult<Task> {
    let t = get(rt, id)?;
    if t.status != "awaiting-approval" {
        return Err(conflict("NOT_AWAITING_APPROVAL", format!("Task {id} is {}, not awaiting approval", t.status)));
    }
    log_event(rt, id, "task.declined", &format!("Declined: {reason}"), actor);
    crate::memory::learn_from_task(ctx, &project_key(&rt.root_str()), &t, "declined", Some(reason));
    emit(ctx, rt, "task.declined", json!({ "taskId": id, "reason": reason }), &meta.actor(actor));
    set_status(ctx, rt, id, "cancelled", "Declined — no further action without a new task.", meta);
    get(rt, id)
}
pub fn cancel(ctx: &Ctx, rt: &Rt, id: &str, meta: &EventMeta) -> ApiResult<Task> {
    let t = get(rt, id)?;
    if is_terminal(&t.status) {
        return Err(conflict("TASK_FINISHED", format!("Task {id} is already {}", t.status)));
    }
    clear_timer(rt, id);
    crate::runner::stop(rt, id);
    log_event(rt, id, "task.cancelled", "Cancelled by user", "user");
    emit(ctx, rt, "task.cancelled", json!({ "taskId": id }), meta);
    set_status(ctx, rt, id, "cancelled", "Cancelled", meta);
    get(rt, id)
}
pub async fn launch(ctx: &Ctx, rt: &Rt, id: &str) -> ApiResult<Task> {
    let t = get(rt, id)?;
    if t.status != "drafted" {
        return Err(conflict("NOT_A_DRAFT", format!("Task {id} is {}", t.status)));
    }
    crate::trust::require_agent_access(ctx, rt)?;
    // Drafts get their isolated worktree (pinned to the current HEAD) only when they actually launch.
    if let Some(h) = crate::git::head(rt).await {
        with_task(rt, id, |x| x.base_revision = Some(h));
    }
    prepare_worktree(rt, id).await;
    set_status(ctx, rt, id, "queued", "Queued", &EventMeta::default());
    tick(ctx, rt);
    get(rt, id)
}

/// PRD-14: nothing non-idempotent is re-run automatically; every path here is an explicit user action.
pub async fn recover(ctx: &Ctx, rt: &Rt, id: &str, action: &str, meta: &EventMeta) -> ApiResult<Task> {
    let t = get(rt, id)?;
    if !["recovery-required", "paused", "failed"].contains(&t.status.as_str()) {
        return Err(conflict("NOT_RECOVERABLE", format!("Task {id} is {}", t.status)));
    }
    match action {
        "review-changes" => return Ok(t),
        "discard-worktree" => {
            if let Some(w) = &t.worktree {
                crate::git::remove_worktree(rt, &w.path, Some(&w.branch)).await;
            }
            with_task(rt, id, |x| {
                x.worktree = None;
                x.recovery = None;
            });
            log_event(rt, id, "worktree.discarded", "Task worktree discarded by user", "user");
            set_status(ctx, rt, id, "cancelled", "Worktree discarded", meta);
            return get(rt, id);
        }
        "resume" | "retry-from-checkpoint" => {}
        _ => return Err(validation("action: Invalid option: expected one of \"resume\"|\"retry-from-checkpoint\"|\"review-changes\"|\"discard-worktree\"")),
    }
    with_task(rt, id, |x| x.router_limit = None);
    log_event(rt, id, "task.resumed", if action == "resume" { "Resumed by user" } else { "Retrying from last checkpoint (user-initiated)" }, "user");
    set_status(ctx, rt, id, "running", "Resumed — waiting for the next checkpoint", meta);
    if ctx.cfg.run_agents {
        crate::runner::start(ctx, rt, id);
    }
    get(rt, id)
}

/// PRD-14 budgets: any limit reached pauses the task with its partial result.
pub fn record_usage(ctx: &Ctx, rt: &Rt, id: &str, tokens: f64, cost: f64, minutes: f64) -> ApiResult<Task> {
    get(rt, id)?;
    // the cost meter's session and monthly totals (cost.rs)
    crate::cost::record(ctx, tokens, cost);
    let (ratio, status, goal) = with_task(rt, id, |t| {
        let b = &mut t.budget;
        b.tokens_used += tokens;
        b.cost_used = ((b.cost_used + cost) * 10_000.0).round() / 10_000.0;
        b.time_used += minutes;
        let r = |used: f64, lim: f64| if lim > 0.0 { used / lim } else if used > 0.0 { f64::INFINITY } else { 0.0 };
        (r(b.tokens_used, b.token_limit).max(r(b.cost_used, b.cost_limit)).max(r(b.time_used, b.time_limit)), t.status.clone(), t.goal.clone())
    })
    .unwrap();
    if ratio >= 1.0 && status == "running" {
        clear_timer(rt, id);
        log_event(rt, id, "task.paused", "Budget limit reached — paused with partial result", "system");
        emit(ctx, rt, "task.paused", json!({ "taskId": id, "reason": "budget" }), &EventMeta::default());
        set_status(ctx, rt, id, "paused", "Budget limit reached — resume, retry, or review the partial changes", &EventMeta::default());
    } else if ratio >= 0.8 {
        emit(ctx, rt, "task.budgetWarning", json!({ "taskId": id, "ratio": ratio }), &EventMeta::default());
        crate::settings::notify(ctx, "warning", &format!("Budget at {}% — {}", (ratio * 100.0).round(), take(&goal, 40)), rt.name());
    }
    get(rt, id)
}

/// Gateway restart: running tasks move to recovery-required (UX-09).
pub fn recover_on_startup(ctx: &Ctx, rt: &Rt) {
    crate::mcp_calls::recover_on_startup(rt);
    let running: Vec<String> = rt.store.read(|d| d.tasks.iter().filter(|x| x.status == "running").map(|t| t.id.clone()).collect());
    for id in running {
        log_event(rt, &id, "task.recoveryRequired", "Gateway restarted — task moved to recovery-required", "system");
        emit(ctx, rt, "task.recoveryRequired", json!({ "taskId": id }), &EventMeta::default());
        set_status(ctx, rt, &id, "recovery-required", "Gateway restarted mid-task — choose how to resume", &EventMeta::default());
    }
}

fn notes_path(rt: &Rt, t: &Task) -> std::path::PathBuf {
    rt.root().join(&t.file_path)
}
fn write_notes_file(rt: &Rt, t: &Task) {
    let p = notes_path(rt, t);
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(p, &t.notes);
}
pub fn set_notes(ctx: &Ctx, rt: &Rt, id: &str, notes: &str, meta: &EventMeta) -> ApiResult<Task> {
    get(rt, id)?;
    let t = with_task(rt, id, |t| {
        t.notes = notes.into();
        t.clone()
    })
    .unwrap();
    write_notes_file(rt, &t);
    log_event(rt, id, "task.fileModified", &format!("Notes edited ({})", t.file_path), "user");
    emit(ctx, rt, "task.fileModified", json!({ "taskId": id, "filePath": t.file_path }), meta);
    Ok(t)
}

// ── Archive and Trash ──
fn shelve(ctx: &Ctx, rt: &Rt, id: &str, archived: Option<Option<String>>, trashed: Option<Option<String>>, meta: &EventMeta) -> ApiResult<Task> {
    let t = get(rt, id)?;
    let shelving = archived.as_ref().is_some_and(|a| a.is_some()) || trashed.as_ref().is_some_and(|a| a.is_some());
    if !FINISHED.contains(&t.status.as_str()) && shelving {
        return Err(conflict("TASK_NOT_FINISHED", format!("Task {id} is {} — only finished tasks can be archived or moved to the Trash", t.status)));
    }
    let t = with_task(rt, id, |t| {
        if let Some(a) = archived {
            t.archived_at = a;
        }
        if let Some(tr) = trashed {
            t.trashed_at = tr;
        }
        t.clone()
    })
    .unwrap();
    emit(ctx, rt, "task.updated", json!({ "taskId": id, "archivedAt": t.archived_at, "trashedAt": t.trashed_at }), meta);
    Ok(t)
}
pub fn archive(ctx: &Ctx, rt: &Rt, id: &str, meta: &EventMeta) -> ApiResult<Task> {
    shelve(ctx, rt, id, Some(Some(now_iso())), None, meta)
}
pub fn trash(ctx: &Ctx, rt: &Rt, id: &str, meta: &EventMeta) -> ApiResult<Task> {
    let t = get(rt, id)?;
    shelve(ctx, rt, id, Some(Some(t.archived_at.unwrap_or_else(now_iso))), Some(Some(now_iso())), meta)
}
/// Back to the task list (from the archive or the Trash).
pub fn restore(ctx: &Ctx, rt: &Rt, id: &str, meta: &EventMeta) -> ApiResult<Task> {
    shelve(ctx, rt, id, Some(None), Some(None), meta)
}
/// Delete every task in the Trash for good (with its notes file, worktree and change sets).
pub async fn empty_trash(ctx: &Ctx, rt: &Rt, meta: &EventMeta) -> ApiResult<Value> {
    let ids: Vec<String> = rt.store.read(|d| d.tasks.iter().filter(|t| t.trashed_at.is_some()).map(|t| t.id.clone()).collect());
    for id in &ids {
        remove(ctx, rt, id, meta).await?;
    }
    Ok(json!({ "deleted": ids.len() }))
}
/// Housekeeping (hourly, and when the project opens): finished tasks are archived after Settings → Tasks "archive after"
/// days; archived ones move to the Trash after "move to Trash after" more days. Nothing is deleted here.
pub fn housekeeping(ctx: &Ctx, rt: &Rt, now: i64) -> Value {
    let s = crate::settings::get(ctx);
    let day = 86_400_000i64;
    let archive_days = match s.task_archive_days {
        None => Some(14),
        Some(v) => v,
    };
    let trash_days = match s.task_trash_days {
        None => Some(30),
        Some(v) => v,
    };
    let at = crate::util::iso_ms(now);
    let (archived, trashed) = rt.store.write_quiet(|d| {
        let (mut a, mut t) = (0, 0);
        for task in d.tasks.iter_mut().filter(|x| FINISHED.contains(&x.status.as_str())) {
            if task.archived_at.is_none() && archive_days.is_some_and(|days| now - parse_ms(&task.updated_at).unwrap_or(now) > days * day) {
                task.archived_at = Some(at.clone());
                a += 1;
            } else if let (Some(arch), None, Some(days)) = (task.archived_at.clone(), &task.trashed_at, trash_days) {
                if now - parse_ms(&arch).unwrap_or(now) > days * day {
                    task.trashed_at = Some(at.clone());
                    t += 1;
                }
            }
        }
        (a, t)
    });
    if archived > 0 || trashed > 0 {
        rt.store.save();
        emit(ctx, rt, "tasks.housekept", json!({ "archived": archived, "trashed": trashed }), &EventMeta::default());
    }
    json!({ "archived": archived, "trashed": trashed })
}
/// Archive and Trash on their own: once shortly after the project opens, then hourly.
pub fn start_housekeeping(ctx: &Ctx, rt: &Rt) {
    let (ctx2, rt2) = (ctx.clone(), rt.clone());
    tokio::spawn(async move {
        let mut wait = Duration::from_secs(10);
        loop {
            tokio::select! { _ = tokio::time::sleep(wait) => {}, _ = rt2.stop.cancelled() => return, _ = ctx2.shutdown.cancelled() => return }
            housekeeping(&ctx2, &rt2, now_ms());
            wait = Duration::from_secs(3600);
        }
    });
}

pub async fn remove(ctx: &Ctx, rt: &Rt, id: &str, meta: &EventMeta) -> ApiResult<()> {
    let t = get(rt, id)?;
    clear_timer(rt, id);
    crate::runner::stop(rt, id);
    if let Some(w) = &t.worktree {
        crate::git::remove_worktree(rt, &w.path, Some(&w.branch)).await;
    }
    let _ = std::fs::remove_file(notes_path(rt, &t));
    rt.store.write(|d| {
        d.tasks.retain(|x| x.id != id);
        d.events.retain(|e| e.task_id != id);
        d.changesets.retain(|c| c.task_id != id);
    });
    emit(ctx, rt, "task.removed", json!({ "taskId": id, "filePath": t.file_path }), meta);
    Ok(())
}

pub fn note_reviewer(rt: &Rt, task_id: &str, reviewer: &str, files: &[String]) {
    if with_task(rt, task_id, |t| {
        t.evidence.reviewer = Some(reviewer.into());
        for f in files {
            if !t.evidence.files_changed.contains(f) {
                t.evidence.files_changed.push(f.clone());
            }
        }
    })
    .is_some()
    {
        log_event(rt, task_id, "changeset.approved", &format!("Change approved by {reviewer}"), reviewer);
    }
}
pub fn on_change_rejected(ctx: &Ctx, rt: &Rt, task_id: &str, reason: &str) {
    if with_task(rt, task_id, |t| t.next_action = format!("Change rejected: {reason} — edit the reason or retry the task")).is_some() {
        log_event(rt, task_id, "changeset.rejected", &format!("Change rejected: {reason}"), "user");
        crate::settings::notify(ctx, "change-rejected", &format!("✕ Change rejected — {reason}"), rt.name());
    }
}

/// Durable log for `/task` requests (PRD-18).
pub fn log_request(ctx: &Ctx, rt: &Rt, session_id: &str, goal: &str) -> TaskRequestLogEntry {
    let id = rt.store.write(|d| {
        d.seq += 1;
        format!("req-{}", d.seq)
    });
    let file_path = format!(".koy/tasks/requests/{id}.md");
    let entry = TaskRequestLogEntry { id: id.clone(), session_id: session_id.into(), goal: goal.into(), requested_at: now_iso(), file_path: file_path.clone(), task_id: None, applied_from_chat: None };
    let _ = std::fs::create_dir_all(rt.root().join(".koy/tasks/requests"));
    let _ = std::fs::write(rt.root().join(&file_path), format!("# Task request {id}\n\n- Requested: {}\n- Source session: {session_id}\n\n{goal}\n", entry.requested_at));
    rt.store.write(|d| d.requests.push(entry.clone()));
    emit(ctx, rt, "chat.taskRequestLogged", json!({ "requestId": id, "filePath": file_path }), &EventMeta::default());
    entry
}

/// The list item for `GET /tasks?view=compact` (~10× smaller than the full task).
pub fn compact(t: &Task) -> Value {
    json!({ "id": t.id, "goal": t.goal, "role": t.role, "status": t.status, "nextAction": t.next_action, "createdAt": t.created_at, "updatedAt": t.updated_at,
        "dependsOn": t.depends_on, "parentId": t.parent_id, "archivedAt": t.archived_at, "trashedAt": t.trashed_at, "modelName": t.resolution.model_name })
}

#[cfg(test)]
mod tests {

    #[test]
    fn a_router_pause_says_when_the_allowance_is_back() {
        let now = now_ms();
        let r = crate::account::RouterRefusal { kind: "day".into(), code: None, message: "You've used today's AI allowance".into(), until: now + 3_600_000 };
        let text = router_pause_text(&r, now);
        assert!(text.starts_with(&format!("Afliz AI Router: today's allowance is used up, back at {} — ", crate::account::back_at(r.until, now))), "{text}");
        let org = crate::account::RouterRefusal { kind: "org".into(), ..r };
        assert!(router_pause_text(&org, now).contains("(KOY asks the router again at "));
    }

    #[tokio::test]
    async fn a_model_switch_shows_on_the_task_and_in_its_activity() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = crate::context::test_ctx(dir.path());
        let folder = dir.path().join("proj");
        std::fs::create_dir_all(&folder).unwrap();
        let (p, _) = ctx.projects.open_folder(&ctx, folder.to_str().unwrap(), false, &EventMeta::default()).await.unwrap();
        let rt = ctx.projects.get(&p.id).unwrap();
        let m = |id: &str, name: &str, prov: &str| Model { id: id.into(), name: name.into(), kind: "cloud".into(), provider_id: prov.into(), active: true, policies: vec![], remote_id: None };
        ctx.global.write(|g| {
            g.models.push(m("shared-1-afliz-ai-router-pro-afliz/glm-4.7-flash", "GLM 4.7 Flash", "shared-1-afliz-ai-router-pro-afliz"));
            g.models.push(m("deepseek-chat", "DeepSeek Chat (V3)", "deepseek"));
        });
        rt.store.write(|d| d.tasks.push(Task { id: "t-1".into(), goal: "g".into(), status: "running".into(), model_id: Some("shared-1-afliz-ai-router-pro-afliz/glm-4.7-flash".into()), ..Default::default() }));
        note_model_switch(&ctx, &rt, "t-1", "deepseek-chat", "Afliz AI Router responded 429", "implement");
        let t = get(&rt, "t-1").unwrap();
        assert_eq!(t.model_id.as_deref(), Some("deepseek-chat"));
        assert_eq!(t.model_switches.len(), 1);
        let s = &t.model_switches[0];
        assert_eq!((s.from.as_str(), s.to.as_str(), s.paid), ("GLM 4.7 Flash", "DeepSeek Chat (V3)", true));
        assert_eq!(t.next_action, "Switched from GLM 4.7 Flash to DeepSeek Chat (V3) (billed per token on your key): Afliz AI Router responded 429");
        let ev = rt.store.read(|d| d.events.iter().filter(|e| e.task_id == "t-1" && e.kind == "runner.modelSwitched").map(|e| e.text.clone()).collect::<Vec<_>>());
        assert_eq!(ev, vec![t.next_action.clone()]);
        // the task as the API returns it carries the switch
        assert_eq!(serde_json::to_value(&t).unwrap()["modelSwitches"][0]["paid"], true);
    }
    use super::*;
    #[test]
    fn goal_matching() {
        assert_eq!(normalise_goal("Write **tests** for `@src/convert.js`!"), normalise_goal("write tests for src/convert.js"));
        assert!(same_goal("Implement src/notes.js with add and list", "implement src/notes.js with add and list."));
        assert!(same_goal("Write system tests for convert in test/system/convert.system.test.js", "Write the system tests for the converter in test/system/convert.system.test.js"));
        assert!(!same_goal("Write note a", "Write note b"));
        assert!(!same_goal("Add tests in test/a.test.js", "Add tests in test/b.test.js"));
        assert!(!same_goal("In src/a.ts — add a double(n) function", "In src/a.ts — add a half(n) function"));
        assert!(!same_goal("Create src/notes.js with add and list functions", "Add a delete-by-id function and an update function to src/notes.js"));
    }
}
