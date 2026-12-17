//! Pull requests for the current branch: AIOps' write-up when there is one, pushed with your credentials, opened with
//! the GitHub sign-in (or GitHub's prefilled compare page in the browser). Never merges.

use crate::context::Ctx;
use crate::errors::{bad_request, conflict, ApiResult};
use crate::git::{is_protected_branch, parse_github_remote, run};
use crate::project::Rt;
use crate::redact::redact_secrets;
use crate::util::{enc, js_str, take};
use serde_json::{json, Value};

/// Title and body for a pull request: AIOps' write-up for this branch when there is one, otherwise the branch's commits.
pub async fn pull_request_text(rt: &Rt, base: &str) -> (String, String) {
    let aiops = rt.store.read(|d| {
        d.tasks
            .iter()
            .rev()
            .find(|t| t.role == "aiops" && t.status == "done" && t.result.as_ref().is_some_and(|r| crate::re!(r"(?i)\bTITLE\s*:").is_match(&r.summary)))
            .map(|t| (t.id.clone(), t.result.clone().unwrap().summary))
    });
    if let Some((id, s)) = aiops {
        let title = crate::re!(r"(?i)TITLE\s*:\s*(.+)").captures(&s).map(|c| c[1].trim().to_string()).unwrap_or_default();
        let body = crate::re!(r"(?im)^.*TITLE\s*:.*\n?").replace(&s, "").trim().to_string();
        return (title, format!("{body}\n\n_Written by KOY IDE 2's AIOps agent ({id})._"));
    }
    let log = run("git", &["log", "--format=- %s", &format!("origin/{base}..HEAD")], &rt.root(), 30_000, &[]).await;
    let commits: Vec<String> = if log.code == 0 { log.stdout.trim().split('\n').filter(|l| !l.is_empty()).map(str::to_string).collect() } else { vec![] };
    let title = if commits.len() == 1 {
        commits[0].chars().skip(2).collect()
    } else {
        format!("{}: {} change{}", crate::git::current_branch(rt).await.unwrap_or_default(), commits.len(), crate::util::plural(commits.len()))
    };
    (title, if commits.is_empty() { String::new() } else { format!("## Changes\n{}", commits.join("\n")) })
}

/// Open a pull request for the current branch: push it, then create the PR with the GitHub sign-in — or, without one,
/// return GitHub's prefilled compare page to open in the browser. An existing open PR for the branch is returned instead.
pub async fn open_pull_request(ctx: &Ctx, rt: &Rt, base: Option<String>, title: Option<String>, body: Option<String>) -> ApiResult<Value> {
    let root = rt.root();
    // The configured URL (not `remote get-url`, which applies url.*.insteadOf rewrites).
    let origin = run("git", &["config", "--get", "remote.origin.url"], &root, 10_000, &[]).await.stdout.trim().to_string();
    let Some(repo) = (!origin.is_empty()).then(|| parse_github_remote(&origin)).flatten() else {
        return Err(bad_request("NOT_GITHUB", "This project's origin is not a GitHub repository"));
    };
    let Some(head) = crate::git::current_branch(rt).await else { return Err(conflict("DETACHED_HEAD", "Check out a branch first")) };
    let def = run("git", &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"], &root, 10_000, &[]).await.stdout.trim().trim_start_matches("origin/").to_string();
    let def = if def.is_empty() { "main".to_string() } else { def };
    let base = base.map(|b| b.trim().to_string()).filter(|b| !b.is_empty()).unwrap_or(def);
    if head == base {
        return Err(conflict("SAME_BRANCH", format!("You are on {base} — create a branch for the change first (/git create <name>)")));
    }
    if is_protected_branch(&head) {
        return Err(conflict("PROTECTED_HEAD", format!("{head} is a protected branch — open the pull request from a feature branch")));
    }
    crate::git::sync(ctx, rt).await?;
    let (t0, b0) = pull_request_text(rt, &base).await;
    let title = take(&redact_secrets(title.as_deref().map(str::trim).filter(|s| !s.is_empty()).unwrap_or(&t0)), 250).to_string();
    let body = take(&redact_secrets(body.as_deref().map(str::trim).filter(|s| !s.is_empty()).unwrap_or(&b0)), 60_000).to_string();
    let owner = repo.split('/').next().unwrap_or("").to_string();
    let mut refused: Option<&str> = None;
    if crate::github::signed_in(ctx) {
        match crate::github::request(ctx, "POST", &format!("/repos/{repo}/pulls"), Some(json!({ "title": title, "head": head, "base": base, "body": body })), false).await {
            Ok(pr) => return Ok(json!({ "opened": "created", "number": pr["number"], "url": js_str(&pr["html_url"]), "base": base, "head": head })),
            Err(e) => {
                // Already open: return that one.
                let open = crate::github::request(ctx, "GET", &format!("/repos/{repo}/pulls?state=open&head={}", enc(&format!("{owner}:{head}"))), None, false).await.unwrap_or(Value::Null);
                if let Some(p) = open.as_array().and_then(|a| a.first()) {
                    return Ok(json!({ "opened": "existing", "number": p["number"], "url": js_str(&p["html_url"]), "base": base, "head": head }));
                }
                if !crate::re!(r"(?i)403|404|Resource not accessible").is_match(&e.message) && e.status != 403 && e.status != 404 {
                    return Err(e);
                }
                refused = Some("KOY's GitHub App isn't allowed to open pull requests on this repository — accept its new permissions (Pull requests: write) on GitHub");
            }
        }
    }
    let q = crate::util::query(&[("expand", "1".to_string()), ("title", title.clone()), ("body", take(&body, 4000).to_string())]);
    let mut out = json!({ "opened": "browser", "url": format!("{}/{repo}/compare/{}...{}?{q}", ctx.cfg.github_endpoints.web, enc(&base), enc(&head)), "base": base, "head": head });
    if let Some(r) = refused {
        out["reason"] = json!(r);
    }
    Ok(out)
}
