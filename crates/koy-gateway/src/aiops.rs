//! AIOps keeps an eye on GitHub: the Actions runs of a commit with KOY's GitHub sign-in. A watch is a task (role AIOps)
//! that stays running until every workflow of that commit has finished — done when they all pass, failed (with the
//! failing runs and their links) when one fails — and AIOps learns from it.

use crate::context::Ctx;
use crate::errors::{conflict, ApiResult};
use crate::events::EventMeta;
use crate::memory::{learn_lesson, learn_skill, project_key};
use crate::project::Rt;
use crate::tasks::{finish_run, start_run, RunFinish, RunStart};
use crate::types::Task;
use crate::util::{js_str, now_ms, take};
use parking_lot::Mutex;
use serde_json::Value;
use std::collections::HashMap;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone)]
pub struct WorkflowRun {
    pub id: i64,
    pub name: String,
    pub status: String,
    pub conclusion: Option<String>,
    pub url: String,
    pub event: String,
    pub branch: String,
}
const POLL: Duration = Duration::from_secs(30);
/// How a watch's summary starts when nothing was checked: no code ran, so there is no failure to fix (monitor.rs).
pub const DIDNT_RUN: &str = "CI didn't run";
fn done(r: &WorkflowRun) -> bool {
    r.status == "completed"
}
fn ok(r: &WorkflowRun) -> bool {
    ["success", "skipped", "neutral"].contains(&r.conclusion.as_deref().unwrap_or(""))
}
fn line(r: &WorkflowRun) -> String {
    format!(
        "{} {} — {}{}",
        if done(r) { if ok(r) { "✓" } else { "✖" } } else { "◐" },
        r.name,
        if done(r) { r.conclusion.clone().unwrap_or_default() } else { r.status.clone() },
        if r.event.is_empty() { String::new() } else { format!(" ({}{})", r.event, if r.branch.is_empty() { String::new() } else { format!(" · {}", r.branch) }) }
    )
}

/// GitHub never started these jobs (a billing block, for one): failed, but with no runner and no steps.
fn never_started(jobs: &[Value]) -> bool {
    let unstarted = |j: &Value| j["steps"].as_array().is_none_or(|s| s.is_empty()) && j["runner_id"].as_i64().unwrap_or(0) == 0;
    !jobs.is_empty() && jobs.iter().all(unstarted) && jobs.iter().any(|j| j["conclusion"] == "failure")
}
/// Why the failed runs didn't run, when none of them started. Anything unreadable counts as a real failure.
async fn didnt_run_reason(ctx: &Ctx, rt: &Rt, failed: &[&WorkflowRun]) -> Option<String> {
    let repo = repo(ctx, rt).await.ok()?;
    let mut first_job = None;
    for r in failed {
        let list = crate::github::request(ctx, "GET", &format!("/repos/{repo}/actions/runs/{}/jobs?per_page=100", r.id), None, false).await.ok()?;
        let jobs = list["jobs"].as_array().cloned().unwrap_or_default();
        if !never_started(&jobs) {
            return None;
        }
        first_job = first_job.or(jobs.first().and_then(|j| j["id"].as_i64()));
    }
    let said = match first_job {
        Some(id) => crate::github::request(ctx, "GET", &format!("/repos/{repo}/check-runs/{id}/annotations"), None, false).await.ok(),
        None => None,
    };
    let message = said.as_ref().and_then(|a| a[0]["message"].as_str()).map(|m| take(m, 300).to_string());
    Some(message.unwrap_or_else(|| "GitHub didn't start its jobs.".to_string()))
}
fn has_workflows(rt: &Rt) -> bool {
    std::fs::read_dir(rt.root().join(".github/workflows")).is_ok_and(|mut d| d.next().is_some())
}

#[derive(Default)]
pub struct AiopsState {
    watching: Mutex<HashMap<String, CancellationToken>>,
}

pub async fn repo(ctx: &Ctx, rt: &Rt) -> ApiResult<String> {
    crate::git::status(ctx, rt).await?.github_repo.ok_or_else(|| conflict("NOT_GITHUB", "This project's origin is not a GitHub repository"))
}
pub async fn sha(rt: &Rt, r#ref: &str) -> ApiResult<String> {
    let r = crate::git::run("git", &["rev-parse", "--verify", &format!("{}^{{commit}}", r#ref)], &rt.root(), 30_000, &[]).await;
    if r.code != 0 {
        return Err(conflict("UNKNOWN_REF", format!("No commit \"{}\" here (fetch first?)", r#ref)));
    }
    Ok(r.stdout.trim().to_string())
}

/// The workflow runs of a commit (newest first), or of a branch.
pub async fn runs(ctx: &Ctx, rt: &Rt, sha: Option<&str>, branch: Option<&str>) -> ApiResult<Vec<WorkflowRun>> {
    if !crate::github::signed_in(ctx) {
        return Err(conflict("GITHUB_NOT_CONNECTED", "Sign in to GitHub in KOY so AIOps can read GitHub Actions (Source Control → Sign in with GitHub)"));
    }
    let repo = repo(ctx, rt).await?;
    let mut q = vec![("per_page", "30".to_string())];
    if let Some(s) = sha {
        q.push(("head_sha", s.into()));
    }
    if let Some(b) = branch {
        q.push(("branch", b.into()));
    }
    match crate::github::request(ctx, "GET", &format!("/repos/{repo}/actions/runs?{}", crate::util::query(&q)), None, false).await {
        Ok(r) => Ok(r["workflow_runs"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|x| WorkflowRun {
                id: x["id"].as_i64().unwrap_or(0),
                name: x["name"].as_str().or(x["display_title"].as_str()).unwrap_or("").into(),
                status: js_str(&x["status"]),
                conclusion: x["conclusion"].as_str().map(str::to_string),
                url: js_str(&x["html_url"]),
                event: js_str(&x["event"]),
                branch: js_str(&x["head_branch"]),
            })
            .collect()),
        Err(e) if crate::re!(r"(?i)403|404|Resource not accessible").is_match(&e.message) => {
            Err(conflict("GITHUB_ACTIONS_FORBIDDEN", format!("KOY's GitHub App can't read GitHub Actions on {repo} — accept its new permissions on GitHub (Actions: read)")))
        }
        Err(e) => Err(e),
    }
}

pub struct WatchOpts {
    pub r#ref: Option<String>,
    pub sha: Option<String>,
    pub label: Option<String>,
    pub timeout_min: Option<i64>,
    pub session_id: Option<String>,
    pub parent_id: Option<String>,
}

/// Watch a commit's workflows as an AIOps task (returns the task at once).
pub async fn watch(ctx: &Ctx, rt: &Rt, o: WatchOpts, meta: &EventMeta) -> ApiResult<Task> {
    let sha = match o.sha.clone() {
        Some(s) => s,
        None => sha(rt, o.r#ref.as_deref().unwrap_or("HEAD")).await?,
    };
    let key = format!("{}:{}", rt.id, sha);
    if ctx.aiops.watching.lock().contains_key(&key) {
        let existing = rt.store.read(|d| d.tasks.iter().rev().find(|t| t.role == "aiops" && t.status == "running" && t.goal.contains(take(&sha, 7))).cloned());
        if let Some(t) = existing {
            return Ok(t);
        }
    }
    let label = o.label.clone().unwrap_or_else(|| format!("{} @ {}", o.r#ref.as_deref().unwrap_or("HEAD"), take(&sha, 7)));
    let t = start_run(ctx, rt, RunStart {
        role: "aiops".into(),
        goal: format!("Watch GitHub for {label} ({})", take(&sha, 7)),
        parent_id: o.parent_id.clone(),
        events: vec![("aiops.watch".into(), format!("Watching the GitHub Actions runs of {sha}"))],
    }, meta);
    let say = {
        let (rt, sid) = (rt.clone(), o.session_id.clone());
        move |ctx: &Ctx, text: &str| {
            if let Some(s) = &sid {
                crate::chat::post_update(ctx, &rt, s, text, vec![]);
            }
        }
    };
    say(ctx, &format!("AIOps is watching GitHub for **{label}** — {}", t.id));
    let until = now_ms() + o.timeout_min.unwrap_or(120) * 60_000;
    let cancel = CancellationToken::new();
    // Not signed in to GitHub (e.g. the headless CLI): a push with a version tag is followed through its public release.
    let tag = crate::re!(r"\bv\d+\.\d+\.\d+(-beta\.\d+)?\b").find(&label).map(|m| m.as_str().to_string());
    if !crate::github::signed_in(ctx) {
        if let Some(tag) = tag {
            let rkey = format!("{}:{}", rt.id, tag);
            ctx.aiops.watching.lock().insert(rkey.clone(), cancel.clone());
            let (ctx2, rt2, tid, meta2) = (ctx.clone(), rt.clone(), t.id.clone(), meta.clone());
            tokio::spawn(async move { watch_release(&ctx2, &rt2, &tid, &tag, &label, until, &rkey, cancel, say, &meta2).await });
            return Ok(t);
        }
    }
    ctx.aiops.watching.lock().insert(key.clone(), cancel.clone());
    let (ctx2, rt2, tid, meta2, timeout) = (ctx.clone(), rt.clone(), t.id.clone(), meta.clone(), o.timeout_min.unwrap_or(120));
    tokio::spawn(async move {
        let started = now_ms();
        let mut seen: HashMap<i64, String> = HashMap::new();
        let mut first = true;
        loop {
            let wait = if first { Duration::from_secs(5) } else { POLL };
            first = false;
            tokio::select! { _ = tokio::time::sleep(wait) => {}, _ = cancel.cancelled() => return, _ = ctx2.shutdown.cancelled() => return }
            let ctx = &ctx2;
            let rs = match runs(ctx, &rt2, Some(&sha), None).await {
                Ok(r) => r,
                Err(e) => {
                    ctx.aiops.watching.lock().remove(&key);
                    finish_run(ctx, &rt2, &tid, RunFinish { ok: false, summary: format!("Couldn't read GitHub: {}", e.message), findings: Some(vec![e.message.clone()]), ..Default::default() }, &meta2);
                    learn_lesson(ctx, &project_key(&rt2.root_str()), "aiops", &format!("Watching GitHub failed: {}", take(&e.message, 200)));
                    return say(ctx, &format!("✖ AIOps can't watch GitHub: {}", e.message));
                }
            };
            for r in &rs {
                let st = format!("{}/{}", r.status, r.conclusion.clone().unwrap_or_default());
                if seen.get(&r.id) != Some(&st) {
                    seen.insert(r.id, st);
                    crate::tasks::log_event(&rt2, &tid, "aiops.run", &format!("{} — {}", line(r), r.url), "aiops");
                }
            }
            let failed: Vec<&WorkflowRun> = rs.iter().filter(|r| done(r) && !ok(r)).collect();
            let pending: Vec<&WorkflowRun> = rs.iter().filter(|r| !done(r)).collect();
            // Finished: every run done (with a short grace period for workflows that start a little after the push).
            if !rs.is_empty() && pending.is_empty() && (!failed.is_empty() || now_ms() - started > 90_000) {
                ctx.aiops.watching.lock().remove(&key);
                if !failed.is_empty() {
                    if let Some(reason) = didnt_run_reason(ctx, &rt2, &failed).await {
                        let list = rs.iter().map(|r| format!("- {} — {}", line(r), r.url)).collect::<Vec<_>>().join("\n");
                        finish_run(ctx, &rt2, &tid, RunFinish { ok: false, summary: format!("{DIDNT_RUN} for {label}, so nothing was checked: {reason}\n{list}"), findings: Some(vec![reason.clone()]), ..Default::default() }, &meta2);
                        return say(ctx, &format!("⚠ {DIDNT_RUN} for **{label}**: {reason} ({tid})"));
                    }
                }
                let all_ok = failed.is_empty();
                let summary = format!(
                    "{} for {label}:\n{}",
                    if all_ok { "All workflows passed".to_string() } else { format!("{} workflow{} failed", failed.len(), crate::util::plural(failed.len())) },
                    rs.iter().map(|r| format!("- {} — {}", line(r), r.url)).collect::<Vec<_>>().join("\n")
                );
                finish_run(ctx, &rt2, &tid, RunFinish { ok: all_ok, summary, findings: Some(failed.iter().map(|r| format!("{}: {} — {}", r.name, r.conclusion.clone().unwrap_or_default(), r.url)).collect()), ..Default::default() }, &meta2);
                let pk = project_key(&rt2.root_str());
                if all_ok {
                    learn_skill(ctx, &pk, "aiops", &format!("GitHub workflows for \"{label}\": {} pass (about {} min)", rs.iter().map(|r| r.name.clone()).collect::<Vec<_>>().join(", "), (now_ms() - started) / 60_000));
                } else {
                    learn_lesson(ctx, &pk, "aiops", &format!("GitHub {} failed for \"{label}\" — the Report issues job files it as a koy-troubleshoot issue", failed.iter().map(|r| r.name.clone()).collect::<Vec<_>>().join(", ")));
                }
                let what = if all_ok { "all workflows passed".to_string() } else { failed.iter().map(|r| format!("[{}]({}) {}", r.name, r.url, r.conclusion.clone().unwrap_or_default())).collect::<Vec<_>>().join(", ") };
                return say(ctx, &format!("{} GitHub for **{label}**: {what} ({tid})", if all_ok { "✓" } else { "✖" }));
            }
            // No workflows and no runs: there's nothing to wait for.
            let nothing_to_run = rs.is_empty() && now_ms() - started > 90_000 && !has_workflows(&rt2);
            if rs.is_empty() && (nothing_to_run || now_ms() > until) {
                ctx.aiops.watching.lock().remove(&key);
                let reason = if nothing_to_run { "this project has no GitHub workflows." } else { "no workflow started." };
                finish_run(ctx, &rt2, &tid, RunFinish { ok: false, summary: format!("{DIDNT_RUN} for {label}, so nothing was checked: {reason}"), findings: Some(vec![reason.to_string()]), ..Default::default() }, &meta2);
                return say(ctx, &format!("⚠ {DIDNT_RUN} for **{label}**: {reason} ({tid})"));
            }
            if now_ms() > until {
                ctx.aiops.watching.lock().remove(&key);
                let why = if pending.is_empty() { "no workflow started".to_string() } else { format!("{} still running", pending.iter().map(|r| r.name.clone()).collect::<Vec<_>>().join(", ")) };
                finish_run(ctx, &rt2, &tid, RunFinish { ok: false, summary: format!("Stopped watching {label}: {why} after {timeout} minutes"), findings: Some(pending.iter().map(|r| format!("{}: {} — {}", r.name, r.status, r.url)).collect()), ..Default::default() }, &meta2);
                return say(ctx, &format!("⏱ AIOps stopped watching **{label}** ({tid})."));
            }
        }
    });
    Ok(t)
}

/// Without a GitHub sign-in: follow the public release of a tag in koy-ide-releases until it is published.
#[allow(clippy::too_many_arguments)]
async fn watch_release(ctx: &Ctx, rt: &Rt, task_id: &str, tag: &str, label: &str, until: i64, key: &str, cancel: CancellationToken, say: impl Fn(&Ctx, &str), meta: &EventMeta) {
    let repo = std::env::var("KOY_RELEASES_REPO").unwrap_or_else(|_| "https-afliz-com/koy-ide-releases".into());
    crate::tasks::log_event(rt, task_id, "aiops.watch", &format!("Not signed in to GitHub: following the public release {repo}@{tag} instead of the workflows"), "aiops");
    let mut last = String::new();
    let started = now_ms();
    let mut wait = Duration::from_secs(1);
    loop {
        tokio::select! { _ = tokio::time::sleep(wait) => {}, _ = cancel.cancelled() => return, _ = ctx.shutdown.cancelled() => return }
        wait = POLL;
        let mut st = "not created yet".to_string();
        let mut finished = false;
        match crate::llm::HTTP
            .get(format!("{}/repos/{repo}/releases/tags/{tag}", ctx.cfg.github_endpoints.api))
            .header("accept", "application/vnd.github+json")
            .header("user-agent", "koy-aiops")
            .timeout(Duration::from_secs(20))
            .send()
            .await
        {
            Ok(r) if r.status().is_success() => {
                let j: Value = r.json().await.unwrap_or(Value::Null);
                let n = j["assets"].as_array().map(|a| a.len()).unwrap_or(0);
                st = if j["draft"] == true { format!("draft, {n} files") } else { format!("published{}, {n} files", if j["prerelease"] == true { " (pre-release)" } else { "" }) };
                finished = j["draft"] != true && n > 0;
            }
            Ok(_) => {}
            Err(e) => st = format!("GitHub didn't answer ({e})"),
        }
        if st != last {
            last = st.clone();
            crate::tasks::log_event(rt, task_id, "aiops.release", &format!("{tag}: {st}"), "aiops");
        }
        if finished {
            ctx.aiops.watching.lock().remove(key);
            finish_run(ctx, rt, task_id, RunFinish { ok: true, summary: format!("{tag} is {st} — https://github.com/{repo}/releases/tag/{tag}"), ..Default::default() }, meta);
            learn_skill(ctx, &project_key(&rt.root_str()), "aiops", &format!("{label}: the release appears in {repo} about {} min after the push", (now_ms() - started) / 60_000));
            return say(ctx, &format!("✓ {tag} is {st} ({task_id})"));
        }
        if now_ms() > until {
            ctx.aiops.watching.lock().remove(key);
            finish_run(ctx, rt, task_id, RunFinish { ok: false, summary: format!("{tag} still {st} — check the Release workflow on GitHub"), findings: Some(vec![format!("{tag}: {st}")]), ..Default::default() }, meta);
            return say(ctx, &format!("⏱ {tag} isn't published yet ({task_id})"));
        }
    }
}

/// Watches still going (a CLI waits for them before it exits).
pub fn active(ctx: &Ctx) -> usize {
    ctx.aiops.watching.lock().len()
}
pub fn stop(ctx: &Ctx) {
    for (_, c) in ctx.aiops.watching.lock().drain() {
        c.cancel();
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_job_that_never_started_has_no_runner_and_no_steps() {
        let blocked = json!({ "conclusion": "failure", "runner_id": 0, "runner_name": "", "steps": [] });
        let ran = json!({ "conclusion": "failure", "runner_id": 12, "steps": [{ "name": "test" }] });
        assert!(never_started(&[blocked.clone(), blocked.clone()]));
        assert!(!never_started(&[ran.clone()]));
        assert!(!never_started(&[blocked.clone(), ran]), "one job really ran, so it's a real failure");
        assert!(!never_started(&[]), "no jobs tells us nothing");
        assert!(!never_started(&[json!({ "conclusion": "skipped", "runner_id": 0, "steps": [] })]));
    }
}
