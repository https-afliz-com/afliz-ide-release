//! GitHub issues for KOY: the context troubleshooting agents work from (issue, comments, the failed CI job's log),
//! comments with their results, new issues from triaged feedback, and a watcher that offers to troubleshoot new
//! `koy-troubleshoot` issues (from CI or feedback). Everything posted is scrubbed of secrets.

use crate::context::Ctx;
use crate::errors::{bad_request, ApiResult};
use crate::github::request;
use crate::project::Rt;
use crate::redact::redact_secrets;
use crate::util::{enc, js_str, take};
use serde_json::{json, Value};
use std::time::Duration;

/// Where KOY files feedback issues when the open project has no GitHub remote (KOY IDE 2's own repository).
pub const DEFAULT_ISSUES_REPO: &str = "https-afliz-com/afliz-ide";

#[derive(Default)]
pub struct IssuesState {
    started: parking_lot::Mutex<bool>,
}

pub struct IssueDetails {
    pub title: String,
    pub text: String,
}

/// The repository for a project: its GitHub `origin`, else Settings → GitHub → Issues repository, else KOY's own.
pub async fn repo_for(ctx: &Ctx, rt: Option<&Rt>) -> String {
    if let Some(rt) = rt {
        if let Ok(s) = crate::git::status(ctx, rt).await {
            if let Some(r) = s.github_repo {
                return r;
            }
        }
    }
    ctx.global.read(|g| g.settings.issues_repo()).unwrap_or_else(|| DEFAULT_ISSUES_REPO.into())
}

/// Issue text, recent comments, and the log excerpt of every CI job the issue links to — what the agents read.
pub async fn details(ctx: &Ctx, repo: &str, n: i64) -> ApiResult<IssueDetails> {
    if !crate::re!(r"^[\w.-]+/[\w.-]+$").is_match(repo) || n < 1 {
        return Err(bad_request("BAD_ISSUE", format!("Not an issue: {repo}#{n}")));
    }
    let issue = request(ctx, "GET", &format!("/repos/{repo}/issues/{n}"), None, false).await?;
    let comments: Vec<Value> = request(ctx, "GET", &format!("/repos/{repo}/issues/{n}/comments?per_page=20"), None, false).await.ok().and_then(|v| v.as_array().cloned()).unwrap_or_default();
    let body = js_str(&issue["body"]);
    let all = format!("{body}\n{}", comments.iter().map(|c| js_str(&c["body"])).collect::<Vec<_>>().join("\n"));
    let mut jobs: Vec<String> = vec![];
    for c in crate::re!(r"actions/runs/\d+/job/(\d+)").captures_iter(&all) {
        if !jobs.contains(&c[1].to_string()) {
            jobs.push(c[1].to_string());
        }
    }
    jobs.truncate(3);
    let mut logs: Vec<String> = vec![];
    for id in jobs {
        match request(ctx, "GET", &format!("/repos/{repo}/actions/jobs/{id}/logs"), None, true).await {
            Ok(log) => {
                let log = js_str(&log);
                let lines: Vec<&str> = log.split('\n').collect();
                let i = lines.iter().position(|l| crate::re!(r"(?i)##\[error\]|\berror\b|✖|✘|FAIL\b").is_match(l));
                let at = i.unwrap_or(lines.len());
                let from = at.saturating_sub(60);
                let to = (at + 40).min(lines.len());
                logs.push(format!("### CI job {id} log{}\n{}", if i.is_some() { " (around the first error)" } else { " (end)" }, lines[from..to].join("\n")));
            }
            Err(e) => logs.push(format!("### CI job {id}: log not available ({})", e.message)),
        }
    }
    let labels: Vec<String> = issue["labels"].as_array().map(|a| a.iter().map(|l| l["name"].as_str().map(str::to_string).unwrap_or_else(|| js_str(l))).collect()).unwrap_or_default();
    let mut parts = vec![
        format!("# {repo}#{n}: {}", js_str(&issue["title"])),
        format!("State: {} · labels: {} · {}", js_str(&issue["state"]), if labels.is_empty() { "none".into() } else { labels.join(", ") }, js_str(&issue["html_url"])),
        String::new(),
        take(crate::re!(r"<!--[\s\S]*?-->").replace_all(&body, "").trim(), 6000).to_string(),
    ];
    let start = comments.len().saturating_sub(8);
    for c in &comments[start..] {
        parts.push(format!("\n## Comment by {} ({})\n{}", c["user"]["login"].as_str().unwrap_or("someone"), js_str(&c["created_at"]), take(&js_str(&c["body"]), 2000)));
    }
    if !logs.is_empty() {
        parts.push(String::new());
        parts.extend(logs);
    }
    Ok(IssueDetails { title: js_str(&issue["title"]), text: take(&redact_secrets(&parts.join("\n")), 16_000).to_string() })
}

pub async fn comment(ctx: &Ctx, repo: &str, n: i64, body: &str) -> ApiResult<Value> {
    request(ctx, "POST", &format!("/repos/{repo}/issues/{n}/comments"), Some(json!({ "body": take(&redact_secrets(body), 60_000) })), false).await
}
pub async fn create(ctx: &Ctx, repo: &str, title: &str, body: &str, labels: &[&str]) -> ApiResult<(i64, String)> {
    for name in labels {
        let color = match *name {
            "bug" => "d73a4a",
            "feedback" => "0e8a16",
            _ => "5319e7",
        };
        let _ = request(ctx, "POST", &format!("/repos/{repo}/labels"), Some(json!({ "name": name, "color": color })), false).await;
    }
    let i = request(ctx, "POST", &format!("/repos/{repo}/issues"), Some(json!({ "title": take(&redact_secrets(title), 250), "body": take(&redact_secrets(body), 60_000), "labels": labels })), false).await?;
    Ok((i["number"].as_i64().unwrap_or(0), js_str(&i["html_url"])))
}
/// Close an issue: `completed` (fixed) or `not_planned` (waived — labelled `koy-waived`), with a comment saying why.
pub async fn close(ctx: &Ctx, repo: &str, n: i64, reason: &str, text: &str) -> ApiResult<()> {
    comment(ctx, repo, n, text).await?;
    if reason == "not_planned" {
        let _ = request(ctx, "POST", &format!("/repos/{repo}/labels"), Some(json!({ "name": "koy-waived", "color": "bfbfbf" })), false).await;
        let _ = request(ctx, "POST", &format!("/repos/{repo}/issues/{n}/labels"), Some(json!({ "labels": ["koy-waived"] })), false).await;
    }
    request(ctx, "PATCH", &format!("/repos/{repo}/issues/{n}"), Some(json!({ "state": "closed", "state_reason": reason })), false).await?;
    Ok(())
}

/// CI on a commit: passed (every check run finished green), failed, or still pending / not pushed yet.
pub async fn ci_status(ctx: &Ctx, repo: &str, sha: &str) -> &'static str {
    let r = request(ctx, "GET", &format!("/repos/{repo}/commits/{sha}/check-runs?per_page=100"), None, false).await.ok();
    let runs: Vec<Value> = r.and_then(|r| r["check_runs"].as_array().cloned()).unwrap_or_default();
    if runs.is_empty() || runs.iter().any(|c| c["status"] != "completed") {
        return "pending";
    }
    if runs.iter().all(|c| ["success", "skipped", "neutral"].contains(&c["conclusion"].as_str().unwrap_or(""))) { "passed" } else { "failed" }
}

pub struct Alert {
    pub number: i64,
    pub pkg: String,
    pub severity: String,
    pub patched: Option<String>,
    pub summary: String,
}
/// Open Dependabot alerts: package, severity and the first patched version (None when there is no fix yet).
pub async fn dependabot_alerts(ctx: &Ctx, repo: &str) -> ApiResult<Vec<Alert>> {
    let list = request(ctx, "GET", &format!("/repos/{repo}/dependabot/alerts?state=open&per_page=100"), None, false).await?;
    Ok(list
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|a| Alert {
            number: a["number"].as_i64().unwrap_or(0),
            pkg: a["dependency"]["package"]["name"].as_str().unwrap_or("?").into(),
            severity: a["security_advisory"]["severity"].as_str().or(a["security_vulnerability"]["severity"].as_str()).unwrap_or("unknown").into(),
            patched: a["security_vulnerability"]["first_patched_version"]["identifier"].as_str().map(str::to_string),
            summary: a["security_advisory"]["summary"].as_str().unwrap_or("").into(),
        })
        .collect())
}
/// Waive a Dependabot alert (dismissed, with the reason on record).
pub async fn dismiss_alert(ctx: &Ctx, repo: &str, n: i64, reason: &str, text: &str) -> ApiResult<()> {
    request(ctx, "PATCH", &format!("/repos/{repo}/dependabot/alerts/{n}"), Some(json!({ "state": "dismissed", "dismissed_reason": reason, "dismissed_comment": take(text, 280) })), false).await?;
    Ok(())
}

/// Fixed issues close themselves: a troubleshoot run whose fix was committed waits until that commit is on GitHub and
/// its CI passed, then closes the issue.
pub async fn close_verified(ctx: &Ctx) -> Vec<String> {
    let mut closed = vec![];
    for rt in ctx.projects.all() {
        let runs = rt.store.read(|d| d.loop_runs().to_vec());
        for run in runs {
            let o = &run.options;
            if run.loop_key != "troubleshoot" || run.status != "done" || o.contains_key("closed") || o.contains_key("waived") {
                continue;
            }
            let (Some(issue), Some(repo)) = (o.get("issue").cloned(), o.get("repo").cloned()) else { continue };
            let Some(commit) = crate::loops::fix_commit(&rt, &run) else { continue };
            let set_opt = |k: &str, v: &str| {
                rt.store.write(|d| {
                    if let Some(r) = d.loop_runs.as_mut().and_then(|rs| rs.iter_mut().find(|r| r.id == run.id)) {
                        r.options.insert(k.into(), v.into());
                    }
                })
            };
            if o.get("fixCommit") != Some(&commit) {
                set_opt("fixCommit", &commit);
            }
            let st = request(ctx, "GET", &format!("/repos/{repo}/issues/{issue}"), None, false).await.ok();
            if st.as_ref().is_some_and(|i| i["state"] == "closed") {
                set_opt("closed", "already");
                continue;
            }
            match ci_status(ctx, &repo, &commit).await {
                "passed" => {
                    let n: i64 = issue.parse().unwrap_or(0);
                    if close(ctx, &repo, n, "completed", &format!("Fixed in {} (KOY IDE 2 (v{})) — CI passed on that commit, so this issue is closed.", take(&commit, 7), run.id)).await.is_ok() {
                        set_opt("closed", "ci-passed");
                        closed.push(format!("{repo}#{issue}"));
                        crate::settings::notify(ctx, "info", &format!("✓ {repo}#{issue} closed — its fix passed CI"), &rt.project.name);
                    }
                }
                "failed" if !o.contains_key("ciFailedNoted") => {
                    let n: i64 = issue.parse().unwrap_or(0);
                    let _ = comment(ctx, &repo, n, &format!("CI failed on the fix {} (KOY IDE 2 (v{})) — the issue stays open. Run `/troubleshoot {issue}` again.", take(&commit, 7), run.id)).await;
                    set_opt("ciFailedNoted", "1");
                }
                _ => {}
            }
        }
    }
    closed
}

/// Every 10 minutes: new open `koy-troubleshoot` issues in the open projects' repositories → a notification.
pub fn start_watching(ctx: &Ctx) {
    {
        let mut s = ctx.issues.started.lock();
        if *s {
            return;
        }
        *s = true;
    }
    let ctx2 = ctx.clone();
    tokio::spawn(async move {
        tokio::select! { _ = tokio::time::sleep(Duration::from_secs(60)) => {}, _ = ctx2.shutdown.cancelled() => return }
        loop {
            let _ = check(&ctx2).await;
            tokio::select! { _ = tokio::time::sleep(Duration::from_secs(600)) => {}, _ = ctx2.shutdown.cancelled() => return }
        }
    });
}

pub async fn check(ctx: &Ctx) -> Vec<Value> {
    if !crate::github::signed_in(ctx) || ctx.global.read(|g| g.settings.issue_watch == Some(false)) {
        return vec![];
    }
    close_verified(ctx).await;
    let mut found = vec![];
    let mut repos: Vec<String> = vec![];
    for rt in ctx.projects.all() {
        let r = repo_for(ctx, Some(&rt)).await;
        if !repos.contains(&r) {
            repos.push(r);
        }
    }
    for repo in repos {
        let since = ctx.global.read(|g| g.issue_watch.as_ref().and_then(|m| m.get(&repo).cloned()));
        let url = format!("/repos/{repo}/issues?state=open&labels=koy-troubleshoot&sort=created&direction=desc&per_page=20{}", since.as_ref().map(|s| format!("&since={}", enc(s))).unwrap_or_default());
        let list: Vec<Value> = request(ctx, "GET", &url, None, false).await.ok().and_then(|v| v.as_array().cloned()).unwrap_or_default();
        let Some(since) = since else {
            // First look: remember, don't flood with old issues.
            ctx.global.write(|g| g.issue_watch.get_or_insert_with(Default::default).insert(repo.clone(), crate::util::now_iso()));
            continue;
        };
        let fresh: Vec<&Value> = list.iter().filter(|i| i["pull_request"].is_null() && js_str(&i["created_at"]) > since).collect();
        for i in fresh.into_iter().rev() {
            found.push(json!({ "repo": repo, "number": i["number"], "title": i["title"] }));
            crate::settings::notify(ctx, "warning", &format!("{repo}#{}: {} — troubleshoot it with /troubleshoot {}", i["number"], js_str(&i["title"]), i["number"]), &repo);
        }
        if !list.is_empty() {
            let newest = list.iter().map(|i| js_str(&i["created_at"])).fold(since.clone(), |m, c| if c > m { c } else { m });
            ctx.global.write(|g| g.issue_watch.get_or_insert_with(Default::default).insert(repo.clone(), newest));
        }
    }
    ctx.global.save();
    found
}
