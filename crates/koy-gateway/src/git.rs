//! Thin wrapper over the git CLI for one project root (PRD-07, PRD-19): status, branches with Git-standard safety,
//! commits, remote sync with the GitHub sign-in or this computer's own Git credentials, and task worktrees.

use crate::context::Ctx;
use crate::errors::{bad_request, conflict, forbidden, not_found, ApiResult, HttpError};
use crate::project::Rt;
use crate::types::{Branch, GitFileChange, GitStatus};
use crate::util::now_ms;
use base64::Engine;
use serde_json::json;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

#[derive(Debug, Clone, Default)]
pub struct Out {
    pub stdout: String,
    pub stderr: String,
    pub code: i32,
}

/// Run a command (no shell). Read-only git commands must not take .git/index.lock while KOY commits.
pub async fn run(cmd: &str, args: &[&str], cwd: &Path, timeout_ms: u64, env: &[(&str, String)]) -> Out {
    let mut c = tokio::process::Command::new(cmd);
    c.args(args).current_dir(cwd).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    if cmd == "git" {
        c.env("GIT_OPTIONAL_LOCKS", "0");
    }
    for (k, v) in env {
        c.env(k, v);
    }
    #[cfg(windows)]
    c.creation_flags(0x0800_0000);
    match tokio::time::timeout(Duration::from_millis(timeout_ms), c.output()).await {
        Ok(Ok(o)) => Out { stdout: String::from_utf8_lossy(&o.stdout).into_owned(), stderr: String::from_utf8_lossy(&o.stderr).into_owned(), code: o.status.code().unwrap_or(1) },
        Ok(Err(e)) => Out { stdout: String::new(), stderr: e.to_string(), code: if e.kind() == std::io::ErrorKind::NotFound { 127 } else { 1 } },
        Err(_) => Out { stdout: String::new(), stderr: format!("{cmd} timed out"), code: 1 },
    }
}

pub fn is_protected_branch(name: &str) -> bool {
    matches!(name, "main" | "master" | "develop") || name.starts_with("release/")
}

/// Environment for network git calls with the signed-in GitHub token: an HTTP header through GIT_CONFIG_* — never on
/// the command line (visible in `ps`) or written into .git/config.
pub fn remote_env(token: Option<&str>) -> Vec<(&'static str, String)> {
    // Never wait for a password prompt nobody can answer.
    let mut env = vec![("GIT_TERMINAL_PROMPT", "0".to_string())];
    if std::env::var("GIT_SSH_COMMAND").is_err() && std::env::var("GIT_SSH").is_err() {
        env.push(("GIT_SSH_COMMAND", "ssh -o BatchMode=yes".into()));
    }
    if let Some(t) = token {
        env.push(("GIT_CONFIG_COUNT", "1".into()));
        env.push(("GIT_CONFIG_KEY_0", "http.https://github.com/.extraheader".into()));
        env.push(("GIT_CONFIG_VALUE_0", format!("AUTHORIZATION: basic {}", base64::engine::general_purpose::STANDARD.encode(format!("x-access-token:{t}")))));
    }
    env
}

/// Clone into `<parent_dir>/<name>`; refuses to overwrite an existing folder.
pub async fn clone_repo(url: &str, parent_dir: &str, name: &str, token: Option<&str>) -> ApiResult<String> {
    let parent = Path::new(parent_dir);
    if !parent.is_absolute() {
        return Err(bad_request("INVALID_PATH", "Choose an absolute folder to clone into"));
    }
    if !parent.is_dir() {
        return Err(bad_request("INVALID_PATH", format!("{parent_dir} is not a folder")));
    }
    let dest = parent.join(name);
    if dest.exists() {
        return Err(conflict("ALREADY_EXISTS", format!("{} already exists — pick another folder", dest.display())));
    }
    let d = dest.to_string_lossy().into_owned();
    let r = run("git", &["clone", "--", url, &d], parent, 600_000, &remote_env(token)).await;
    if r.code != 0 {
        return Err(conflict("CLONE_FAILED", if r.stderr.trim().is_empty() { "git clone failed".into() } else { r.stderr.trim().to_string() }));
    }
    Ok(d)
}

/// `owner/repo` for GitHub remotes in HTTPS or SSH form.
pub fn parse_github_remote(url: &str) -> Option<String> {
    crate::re!(r"github\.com[/:]([^/\s]+)/([^/\s]+?)(?:\.git)?/?$").captures(url.trim()).map(|c| format!("{}/{}", &c[1], &c[2]))
}

/// Git couldn't commit: say why in words people can act on (most often: no Git name and email on this machine).
pub fn commit_error(output: &str) -> HttpError {
    if crate::re!(r"(?i)tell me who you are|no email was given|unable to auto-detect email|empty ident").is_match(output) {
        return conflict("GIT_IDENTITY_MISSING", "Git needs your name and email before it can commit: run  git config --global user.name \"Your Name\"  and  git config --global user.email \"you@example.com\"  — then approve again.");
    }
    conflict("NOTHING_TO_COMMIT", if output.trim().is_empty() { "Nothing to commit".to_string() } else { output.trim().to_string() })
}

/// One git call on this repository, serialized with every other.
pub async fn git(rt: &Rt, args: &[&str]) -> Out {
    let _g = rt.git_lock.lock().await;
    run("git", args, &rt.root(), 30_000, &[]).await
}

fn github_connected(ctx: &Ctx) -> bool {
    crate::connections::is_connected(ctx, "github")
}

/// Network git with the signed-in GitHub token (or this computer's own Git setup when not signed in).
async fn git_remote(ctx: &Ctx, rt: &Rt, args: &[&str]) -> Out {
    let via_app = github_connected(ctx);
    let token = if via_app { crate::github::fresh_token(ctx).await } else { None };
    let r = {
        let _g = rt.git_lock.lock().await;
        run("git", args, &rt.root(), 120_000, &remote_env(token.as_deref())).await
    };
    // A GitHub App may not touch workflow files (or lacks access); the user's own Git credentials may — try them once.
    if r.code != 0 && via_app && crate::re!(r"(?i)without `?workflows?`? permission|Permission to .* denied|403").is_match(&r.stderr) && local_credentials(rt).await.is_some() {
        let own = {
            let _g = rt.git_lock.lock().await;
            run("git", args, &rt.root(), 120_000, &remote_env(None)).await
        };
        if own.code == 0 {
            let why = if crate::re!(r"(?i)workflow").is_match(&r.stderr) { "workflow files need its \"Workflows\" permission" } else { "no access" };
            return Out { stderr: format!("{}\n(pushed with this computer's Git credentials: KOY's GitHub App isn't allowed to — {why})", own.stderr).trim().to_string(), ..own };
        }
    }
    r
}

pub async fn is_repo(rt: &Rt) -> bool {
    rt.root().join(".git").exists() || git(rt, &["rev-parse", "--is-inside-work-tree"]).await.stdout.trim() == "true"
}
async fn need_repo(rt: &Rt) -> ApiResult<()> {
    if is_repo(rt).await { Ok(()) } else { Err(bad_request("NOT_A_GIT_REPO", "This project is not a Git repository")) }
}

/// Point `origin` at a GitHub repository (adding it if missing) and fetch it.
pub async fn set_origin(ctx: &Ctx, rt: &Rt, url: &str) -> ApiResult<serde_json::Value> {
    need_repo(rt).await?;
    let has = git(rt, &["remote", "get-url", "origin"]).await.code == 0;
    let args: [&str; 4] = if has { ["remote", "set-url", "origin", url] } else { ["remote", "add", "origin", url] };
    let r = git(rt, &args).await;
    if r.code != 0 {
        return Err(conflict("REMOTE_FAILED", r.stderr.trim()));
    }
    let f = git_remote(ctx, rt, &["fetch", "--prune", "origin"]).await;
    if f.code != 0 {
        return Err(remote_error(ctx, "FETCH_FAILED", &f));
    }
    Ok(json!({ "origin": url, "fetched": true }))
}
pub async fn origin_url(rt: &Rt) -> Option<String> {
    let r = git(rt, &["remote", "get-url", "origin"]).await;
    (r.code == 0).then(|| r.stdout.trim().to_string())
}

/// Keep KOY's own state (.koy/) out of Git status/stash/commit without touching the user's .gitignore.
pub fn exclude_koy_dir(rt: &Rt) {
    let f = rt.root().join(".git").join("info").join("exclude");
    if !f.parent().is_some_and(|p| p.exists()) {
        return;
    }
    let cur = std::fs::read_to_string(&f).unwrap_or_default();
    if !crate::re!(r"(?m)^\.koy/?$").is_match(&cur) {
        let _ = std::fs::write(&f, format!("{cur}{}.koy/\n", if !cur.is_empty() && !cur.ends_with('\n') { "\n" } else { "" }));
    }
}

pub async fn head(rt: &Rt) -> Option<String> {
    let r = git(rt, &["rev-parse", "HEAD"]).await;
    (r.code == 0).then(|| r.stdout.trim().to_string())
}
/// Latest commits, one line each (`abc1234 message (2 days ago)`).
pub async fn log(rt: &Rt, n: usize) -> Vec<String> {
    let r = git(rt, &["log", &format!("-{n}"), "--format=%h %s (%cr)"]).await;
    if r.code == 0 { r.stdout.lines().filter(|l| !l.is_empty()).map(str::to_string).collect() } else { vec![] }
}
/// Any read-only git command (arguments, no shell), for `/git <command>` in chat.
pub async fn read_only(rt: &Rt, args: &[String]) -> ApiResult<Out> {
    need_repo(rt).await?;
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    Ok(git(rt, &a).await)
}
pub async fn current_branch(rt: &Rt) -> Option<String> {
    let r = git(rt, &["symbolic-ref", "--short", "HEAD"]).await;
    if r.code == 0 {
        return Some(r.stdout.trim().to_string());
    }
    let d = git(rt, &["rev-parse", "--abbrev-ref", "HEAD"]).await;
    (d.code == 0 && d.stdout.trim() != "HEAD").then(|| d.stdout.trim().to_string())
}

/// What changed in one working-tree file, as a unified diff against HEAD. Untracked files show as all-added.
pub async fn diff_file(rt: &Rt, rel: &str) -> ApiResult<serde_json::Value> {
    let clean = crate::re!(r"^\.?/+").replace(rel, "").into_owned();
    if clean.is_empty() || clean.split('/').any(|s| s == ".." || s == ".git") || Path::new(rel).is_absolute() {
        return Err(bad_request("BAD_PATH", "Path must be inside the project"));
    }
    let abs = rt.root().join(&clean);
    let tracked = git(rt, &["ls-files", "--error-unmatch", "--", &clean]).await.code == 0;
    let has_head = git(rt, &["rev-parse", "--verify", "HEAD"]).await.code == 0;
    if tracked && has_head {
        let d = git(rt, &["diff", "--no-color", "--no-ext-diff", "HEAD", "--", &clean]).await;
        return Ok(json!({ "path": clean, "patch": d.stdout, "binary": crate::re!(r"(?m)^Binary files ").is_match(&d.stdout), "untracked": false }));
    }
    if !abs.exists() || abs.is_dir() {
        return Err(not_found("File", &clean));
    }
    let buf = std::fs::read(&abs)?;
    if buf[..buf.len().min(8000)].contains(&0) {
        return Ok(json!({ "path": clean, "patch": "", "binary": true, "untracked": !tracked }));
    }
    Ok(json!({ "path": clean, "patch": crate::diff::build_patch(&clean, None, &String::from_utf8_lossy(&buf)), "binary": false, "untracked": !tracked }))
}

pub async fn status(ctx: &Ctx, rt: &Rt) -> ApiResult<GitStatus> {
    let gh = github_connected(ctx);
    if !is_repo(rt).await {
        return Ok(GitStatus { is_repo: false, github_connected: gh, ..Default::default() });
    }
    let porcelain = git(rt, &["status", "--porcelain", "-uall"]).await.stdout;
    let mut num = std::collections::HashMap::new();
    for line in git(rt, &["diff", "HEAD", "--numstat"]).await.stdout.lines().filter(|l| !l.is_empty()) {
        let p: Vec<&str> = line.split('\t').collect();
        if p.len() >= 3 {
            num.insert(p[2].to_string(), (p[0].parse::<i64>().unwrap_or(0), p[1].parse::<i64>().unwrap_or(0)));
        }
    }
    let files: Vec<GitFileChange> = porcelain
        .lines()
        .filter(|l| !l.is_empty() && !l.get(3..).unwrap_or("").starts_with(".koy/"))
        .map(|l| {
            let p = l.get(3..).unwrap_or("").trim_matches('"').to_string();
            let (a, d) = num.get(&p).copied().unwrap_or((0, 0));
            let st = l.get(..2).unwrap_or("").trim();
            GitFileChange { path: p, status: if st.is_empty() { "?".into() } else { st.into() }, additions: a, deletions: d }
        })
        .collect();
    let up = git(rt, &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"]).await;
    let (mut ahead, mut behind) = (0, 0);
    if up.code == 0 {
        let c = git(rt, &["rev-list", "--left-right", "--count", "@{u}...HEAD"]).await;
        let n: Vec<i64> = c.stdout.split_whitespace().map(|x| x.parse().unwrap_or(0)).collect();
        behind = n.first().copied().unwrap_or(0);
        ahead = n.get(1).copied().unwrap_or(0);
    }
    let origin = origin_url(rt).await;
    Ok(GitStatus {
        is_repo: true,
        branch: current_branch(rt).await,
        dirty: !files.is_empty(),
        files,
        github_connected: gh,
        upstream: (up.code == 0).then(|| up.stdout.trim().to_string()),
        ahead,
        behind,
        github_repo: origin.as_deref().and_then(parse_github_remote),
        remote_auth: remote_auth(ctx, rt).await,
    })
}

pub async fn branches(ctx: &Ctx, rt: &Rt) -> Vec<Branch> {
    if !is_repo(rt).await {
        return vec![];
    }
    let cur = current_branch(rt).await;
    let local: Vec<String> = git(rt, &["for-each-ref", "--format=%(refname:short)", "refs/heads"]).await.stdout.lines().filter(|l| !l.is_empty()).map(str::to_string).collect();
    let task_for = |b: &str| crate::tasks::task_for_branch(rt, b).map(|(id, _)| id);
    let mut out: Vec<Branch> = local.iter().map(|n| Branch { name: n.clone(), current: Some(n) == cur.as_ref(), protected: is_protected_branch(n), remote: false, task_id: task_for(n) }).collect();
    if let Some(c) = &cur {
        if !local.contains(c) {
            out.insert(0, Branch { name: c.clone(), current: true, protected: is_protected_branch(c), remote: false, task_id: None });
        }
    }
    if remote_auth(ctx, rt).await.is_some() {
        for r in git(rt, &["for-each-ref", "--format=%(refname:short)", "refs/remotes"]).await.stdout.lines().filter(|b| !b.is_empty() && !b.ends_with("/HEAD")) {
            let short = crate::re!(r"^[^/]+/").replace(r, "").into_owned();
            out.push(Branch { name: r.into(), current: false, protected: is_protected_branch(&short), remote: true, task_id: None });
        }
    }
    out
}

/// PRD-19: a clean tree switches immediately; a dirty tree needs stash/discard first.
pub async fn checkout(ctx: &Ctx, rt: &Rt, name: &str, resolution: Option<&str>, confirm_discard: bool) -> ApiResult<serde_json::Value> {
    need_repo(rt).await?;
    let cur = current_branch(rt).await;
    if Some(name) == cur.as_deref() {
        return Ok(json!({ "branch": name, "stashed": false, "notice": null }));
    }
    if git(rt, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{name}")]).await.code != 0 {
        return Err(not_found("Branch", name));
    }
    let st = status(ctx, rt).await?;
    let mut stashed = false;
    if st.dirty {
        match resolution {
            None => return Err(conflict("DIRTY_TREE", "Uncommitted changes block the switch. Stash or discard them first.").details(json!({ "files": st.files, "branch": cur }))),
            Some("discard") => {
                if !confirm_discard {
                    return Err(conflict("CONFIRMATION_REQUIRED", format!("Discard all uncommitted changes on {}? This can't be undone.", cur.clone().unwrap_or_default())));
                }
                git(rt, &["reset", "--hard"]).await;
                git(rt, &["clean", "-fd", "-e", ".koy"]).await;
            }
            Some(_) => {
                let r = git(rt, &["stash", "push", "-u", "-m", &format!("KOY auto-stash before switching to {name}")]).await;
                if r.code != 0 {
                    return Err(conflict("STASH_FAILED", if r.stderr.trim().is_empty() { "Could not stash changes".to_string() } else { r.stderr.trim().to_string() }));
                }
                stashed = true;
            }
        }
    }
    let r = git(rt, &["checkout", name]).await;
    if r.code != 0 {
        return Err(conflict("CHECKOUT_FAILED", r.stderr.trim()));
    }
    let t = cur.as_deref().and_then(|c| crate::tasks::task_for_branch(rt, c));
    let notice = match t {
        Some((id, true)) => json!(format!("Task {id} is still using {}'s isolated worktree — switching your editor's branch won't interrupt it.", cur.unwrap_or_default())),
        _ => serde_json::Value::Null,
    };
    Ok(json!({ "branch": name, "stashed": stashed, "notice": notice }))
}

pub async fn create(rt: &Rt, name: &str, from: Option<&str>) -> ApiResult<()> {
    need_repo(rt).await?;
    let r = match from {
        Some(f) => git(rt, &["checkout", "-b", name, f]).await,
        None => git(rt, &["checkout", "-b", name]).await,
    };
    if r.code != 0 {
        return Err(conflict("BRANCH_CREATE_FAILED", r.stderr.trim()));
    }
    Ok(())
}
pub async fn rename(rt: &Rt, name: &str, new_name: &str) -> ApiResult<()> {
    need_repo(rt).await?;
    if is_protected_branch(name) {
        return Err(forbidden("PROTECTED_BRANCH", format!("\"{name}\" is protected and can't be renamed")));
    }
    let r = git(rt, &["branch", "-m", name, new_name]).await;
    if r.code != 0 {
        return Err(conflict("BRANCH_RENAME_FAILED", r.stderr.trim()));
    }
    Ok(())
}
pub async fn delete(rt: &Rt, name: &str) -> ApiResult<()> {
    need_repo(rt).await?;
    if is_protected_branch(name) {
        return Err(forbidden("PROTECTED_BRANCH", format!("\"{name}\" is protected and can't be deleted")));
    }
    if Some(name) == current_branch(rt).await.as_deref() {
        return Err(conflict("CURRENT_BRANCH", format!("\"{name}\" is the current branch — switch to another branch first")));
    }
    let r = git(rt, &["branch", "-D", name]).await;
    if r.code != 0 {
        return Err(conflict("BRANCH_DELETE_FAILED", r.stderr.trim()));
    }
    Ok(())
}
pub async fn commit(rt: &Rt, message: &str) -> ApiResult<Option<String>> {
    need_repo(rt).await?;
    git(rt, &["add", "-A"]).await;
    let r = git(rt, &["commit", "-m", message]).await;
    if r.code != 0 {
        return Err(commit_error(&format!("{}{}", r.stdout, r.stderr)));
    }
    Ok(head(rt).await)
}
/// Commit only the given paths, leaving unrelated working-tree changes alone.
pub async fn commit_paths(rt: &Rt, message: &str, paths: &[String]) -> ApiResult<Option<String>> {
    need_repo(rt).await?;
    let mut add = vec!["add", "--"];
    add.extend(paths.iter().map(String::as_str));
    git(rt, &add).await;
    let mut c = vec!["commit", "-m", message, "--"];
    c.extend(paths.iter().map(String::as_str));
    let r = git(rt, &c).await;
    if r.code != 0 {
        return Err(commit_error(&format!("{}{}", r.stdout, r.stderr)));
    }
    Ok(head(rt).await)
}

/// This computer's own Git credentials: an SSH remote (keys / ssh-agent), or a credential helper in the global, system
/// or repository config. Checked at most once a minute.
pub async fn local_credentials(rt: &Rt) -> Option<String> {
    if let Some((at, v)) = rt.git_creds.lock().clone() {
        if now_ms() - at < 60_000 {
            return v;
        }
    }
    let origin = origin_url(rt).await;
    let value = if origin.as_deref().is_some_and(|o| crate::re!(r"^(ssh://|[\w.-]+@[\w.-]+:)").is_match(o)) {
        Some("ssh".to_string())
    } else if git(rt, &["config", "--get-regexp", r"^credential\..*helper$"]).await.stdout.lines().any(|l| l.split_whitespace().nth(1).is_some()) {
        Some("helper".to_string())
    } else {
        None
    };
    *rt.git_creds.lock() = Some((now_ms(), value.clone()));
    value
}
/// How remote actions authenticate: the GitHub sign-in, this computer's Git credentials, or nothing.
pub async fn remote_auth(ctx: &Ctx, rt: &Rt) -> Option<String> {
    if github_connected(ctx) {
        return Some("github".into());
    }
    local_credentials(rt).await.map(|_| "git".into())
}
async fn need_remote(ctx: &Ctx, rt: &Rt) -> ApiResult<()> {
    need_repo(rt).await?;
    let origin = origin_url(rt).await.ok_or_else(|| conflict("NO_REMOTE", "This repository has no \"origin\" remote"))?;
    if parse_github_remote(&origin).is_some() && remote_auth(ctx, rt).await.is_none() {
        return Err(conflict("GITHUB_NOT_CONNECTED", "No way to reach GitHub yet: sign in with GitHub in KOY (Source Control), or set up Git on this computer (an SSH key, or a credential helper — e.g. `gh auth setup-git` or Git Credential Manager) and try again"));
    }
    Ok(())
}
fn remote_error(ctx: &Ctx, code: &str, r: &Out) -> HttpError {
    let msg = if r.stderr.trim().is_empty() { r.stdout.trim() } else { r.stderr.trim() };
    if crate::re!(r"(?i)Authentication failed|could not read Username|terminal prompts disabled|403|Permission .* denied|Repository not found|publickey").is_match(msg) {
        return conflict(
            "REMOTE_AUTH_FAILED",
            if github_connected(ctx) {
                format!("GitHub refused access — check that your account can push to this repository and that the token has the \"repo\" scope.\n{msg}")
            } else {
                format!("The remote refused your Git credentials on this computer — check them in a terminal (`git push`), or sign in with GitHub in KOY.\n{msg}")
            },
        );
    }
    conflict(code, if msg.is_empty() { "git failed" } else { msg })
}
pub async fn fetch(ctx: &Ctx, rt: &Rt) -> ApiResult<serde_json::Value> {
    need_remote(ctx, rt).await?;
    let r = git_remote(ctx, rt, &["fetch", "--prune", "origin"]).await;
    if r.code != 0 {
        return Err(remote_error(ctx, "FETCH_FAILED", &r));
    }
    let out = if r.stderr.trim().is_empty() { r.stdout.trim() } else { r.stderr.trim() };
    Ok(json!({ "action": "fetch", "output": if out.is_empty() { "Up to date" } else { out } }))
}
/// Fast-forward only: KOY never creates merge commits on the user's behalf.
pub async fn pull(ctx: &Ctx, rt: &Rt) -> ApiResult<serde_json::Value> {
    need_remote(ctx, rt).await?;
    if status(ctx, rt).await?.dirty {
        return Err(conflict("DIRTY_TREE", "Commit or stash your changes before pulling"));
    }
    let r = git_remote(ctx, rt, &["pull", "--ff-only"]).await;
    if r.code != 0 {
        return Err(if crate::re!(r"(?i)diverge|fast-forward").is_match(&r.stderr) {
            conflict("PULL_NOT_FAST_FORWARD", "Your branch and the remote have diverged — rebase or merge in a terminal first")
        } else {
            remote_error(ctx, "PULL_FAILED", &r)
        });
    }
    Ok(json!({ "action": "pull", "output": if r.stdout.trim().is_empty() { r.stderr.trim() } else { r.stdout.trim() } }))
}
pub async fn sync(ctx: &Ctx, rt: &Rt) -> ApiResult<serde_json::Value> {
    need_remote(ctx, rt).await?;
    let r = git_remote(ctx, rt, &["push", "--set-upstream", "origin", "HEAD"]).await;
    if r.code != 0 {
        return Err(remote_error(ctx, "PUSH_FAILED", &r));
    }
    Ok(json!({ "pushed": true }))
}

/// Isolated task worktree at a pinned base revision (PRD-13).
pub async fn add_worktree(rt: &Rt, dir: &Path, branch: &str, base: &str) -> Result<(), String> {
    let d = dir.to_string_lossy().into_owned();
    let r = git(rt, &["worktree", "add", "-b", branch, &d, base]).await;
    if r.code != 0 {
        return Err(r.stderr.trim().to_string());
    }
    link_dependencies(rt, dir);
    Ok(())
}
/// A fresh worktree has no installed dependencies: each `node_modules` of the project is linked into it.
pub fn link_dependencies(rt: &Rt, dir: &Path) {
    let root = rt.root();
    fn walk(root: &Path, dir: &Path, rel: &str, depth: usize) {
        let Ok(rd) = std::fs::read_dir(root.join(rel)) else { return };
        for d in rd.flatten() {
            if !d.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                continue;
            }
            let name = d.file_name().to_string_lossy().into_owned();
            if name == ".git" || name == ".koy" {
                continue;
            }
            let p = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
            if name == "node_modules" {
                let target = dir.join(&p);
                if target.parent().is_some_and(|x| x.exists()) && !target.exists() {
                    #[cfg(unix)]
                    let _ = std::os::unix::fs::symlink(root.join(&p), &target);
                    #[cfg(windows)]
                    let _ = std::process::Command::new("cmd").args(["/C", "mklink", "/J", &target.to_string_lossy(), &root.join(&p).to_string_lossy()]).output();
                }
                continue;
            }
            if depth < 3 {
                walk(root, dir, &p, depth + 1);
            }
        }
    }
    walk(&root, dir, "", 0);
    // Git must not see the links as new files (".gitignore: node_modules/" only matches real folders).
    let f = root.join(".git").join("info").join("exclude");
    if f.parent().is_some_and(|p| p.exists()) {
        let cur = std::fs::read_to_string(&f).unwrap_or_default();
        if !crate::re!(r"(?m)^node_modules$").is_match(&cur) {
            let _ = std::fs::write(&f, format!("{cur}{}node_modules\n", if !cur.is_empty() && !cur.ends_with('\n') { "\n" } else { "" }));
        }
    }
}
/// Undo link_dependencies() in a worktree: its links to the project's `node_modules` go, the project's folders stay.
pub fn unlink_dependencies(dir: &Path) {
    fn walk(dir: &Path, depth: usize) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for d in rd.flatten() {
            let Ok(ft) = d.file_type() else { continue };
            let name = d.file_name().to_string_lossy().into_owned();
            if name == "node_modules" && ft.is_symlink() {
                // A Windows junction is removed as a folder, its target stays.
                if std::fs::remove_file(d.path()).is_err() {
                    let _ = std::fs::remove_dir(d.path());
                }
            } else if ft.is_dir() && depth < 3 && ![".git", ".koy", "node_modules"].contains(&name.as_str()) {
                walk(&d.path(), depth + 1);
            }
        }
    }
    walk(dir, 0);
}
pub async fn remove_worktree(rt: &Rt, dir: &str, branch: Option<&str>) {
    git(rt, &["worktree", "remove", "--force", dir]).await;
    if let Some(b) = branch {
        git(rt, &["branch", "-D", b]).await;
    }
}
/// `git apply` a patch (or only check it).
pub async fn apply(rt: &Rt, patch: &str, check: bool) -> ApiResult<()> {
    let dir = rt.root().join(".koy");
    let _ = std::fs::create_dir_all(&dir);
    let tmp = dir.join(format!("apply-{}-{}.patch", now_ms(), crate::util::rand_hex(3)));
    std::fs::write(&tmp, if patch.ends_with('\n') { patch.to_string() } else { format!("{patch}\n") })?;
    let t = tmp.to_string_lossy().into_owned();
    let mut args = vec!["apply", "--whitespace=nowarn"];
    if check {
        args.push("--check");
    }
    args.push(&t);
    let r = git(rt, &args).await;
    let _ = std::fs::remove_file(&tmp);
    if r.code != 0 {
        return Err(conflict("PATCH_DOES_NOT_APPLY", if r.stderr.trim().is_empty() { "Patch does not apply".to_string() } else { r.stderr.trim().to_string() }));
    }
    Ok(())
}
/// A file as it is at a revision (None when it doesn't exist there).
pub async fn show(rt: &Rt, rev: &str, rel: &str) -> Option<String> {
    let r = git(rt, &["show", &format!("{rev}:{rel}")]).await;
    (r.code == 0).then_some(r.stdout)
}
/// Three-way merge of one file's text (`git merge-file`): `conflicts` counts the conflicting hunks.
pub async fn merge_file(rt: &Rt, ours: &str, base: &str, theirs: &str, labels: [&str; 3]) -> ApiResult<(String, i32)> {
    let dir = std::env::temp_dir().join(format!("koy-merge-{}", crate::util::rand_hex(6)));
    std::fs::create_dir_all(&dir)?;
    let (o, b, t) = (dir.join("ours"), dir.join("base"), dir.join("theirs"));
    std::fs::write(&o, ours)?;
    std::fs::write(&b, base)?;
    std::fs::write(&t, theirs)?;
    let (os, bs, ts) = (o.to_string_lossy().into_owned(), b.to_string_lossy().into_owned(), t.to_string_lossy().into_owned());
    let r = run("git", &["merge-file", "-p", "-L", labels[0], "-L", labels[1], "-L", labels[2], &os, &bs, &ts], &rt.root(), 30_000, &[]).await;
    let _ = std::fs::remove_dir_all(&dir);
    if r.code < 0 || r.code > 127 {
        return Err(crate::errors::internal(if r.stderr.trim().is_empty() { "git merge-file failed".to_string() } else { r.stderr.trim().to_string() }));
    }
    Ok((r.stdout, r.code))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn explains_a_missing_identity() {
        assert!(commit_error("Author identity unknown\n*** Please tell me who you are.").message.starts_with("Git needs your name and email"));
        assert_eq!(commit_error("nothing to commit, working tree clean").message, "nothing to commit, working tree clean");
    }
    #[test]
    fn parses_github_remotes() {
        assert_eq!(parse_github_remote("https://github.com/acme/koy.git").as_deref(), Some("acme/koy"));
        assert_eq!(parse_github_remote("git@github.com:acme/koy.git").as_deref(), Some("acme/koy"));
        assert_eq!(parse_github_remote("https://gitlab.com/acme/koy.git"), None);
    }
}
