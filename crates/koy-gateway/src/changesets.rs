//! Diff-first review loop: every agent file change has a diff, a source task and a reviewer (PRD-02). Approving applies
//! the patch — merged three ways when the file changed since the task started — and commits only its files.

use crate::agents::{EXPLORE_DOCS, PRD_DOC, REQUIREMENTS_DOC, STUB_DATA_DIR, TRD_DOC};
use crate::context::Ctx;
use crate::diff::{apply_patch, build_patch, count_patch, patch_base};
use crate::errors::{bad_request, conflict, not_found, ApiResult, HttpError};
use crate::events::EventMeta;
use crate::project::Rt;
use crate::types::{ChangeFile, ChangeSet, Task};
use crate::util::{now_iso, take};
use serde_json::{json, Value};
use std::path::Path;

/// Step-up approval is required for these paths (PRD §5 security).
fn protected(path: &str) -> Option<&'static str> {
    if crate::re!(r"(^|/)(package-lock\.json|yarn\.lock|pnpm-lock\.yaml|go\.sum|Cargo\.lock|poetry\.lock)$").is_match(path) {
        Some("dependency lockfile")
    } else if crate::re!(r"(^|/)\.env(\..+)?$").is_match(path) || crate::re!(r"\.(pem|key|p12)$").is_match(path) {
        Some("secret-adjacent file")
    } else if crate::re!(r"(^|/)\.github/workflows/").is_match(path) {
        Some("CI configuration")
    } else if crate::re!(r"(?i)(^|/)(prod|production)[^/]*\.(ya?ml|json|toml)$").is_match(path) {
        Some("production configuration")
    } else {
        None
    }
}

/// One file of a change set as approving it lands.
enum Landing {
    Patch(String),
    Content(Option<String>),
    Landed,
    Conflict { reason: String, text: Option<String> },
}

/// The lines around each conflict marker block (what both sides wrote), bounded.
fn conflict_hunks(text: &str, max: usize) -> String {
    let lines: Vec<&str> = text.split('\n').collect();
    let mut out: Vec<String> = vec![];
    let mut shown = 0;
    let mut i = 0;
    while i < lines.len() && shown < max {
        if !lines[i].starts_with("<<<<<<< ") {
            i += 1;
            continue;
        }
        let end = lines.iter().enumerate().skip(i + 1).find(|(_, l)| l.starts_with(">>>>>>> ")).map(|(j, _)| j);
        let block: Vec<&str> = lines[i..end.map(|e| e + 1).unwrap_or(lines.len())].to_vec();
        if block.len() > 40 {
            out.extend(block[..20].iter().map(|s| s.to_string()));
            out.push(format!("… ({} more lines)", block.len() - 40));
            out.extend(block[block.len() - 20..].iter().map(|s| s.to_string()));
        } else {
            out.extend(block.iter().map(|s| s.to_string()));
        }
        shown += 1;
        i = end.map(|e| e + 1).unwrap_or(lines.len());
    }
    out.join("\n")
}

/// MERGE_CONFLICT: which files conflict and why, with both sides of each conflicting part.
fn conflict_error(cs: &ChangeSet, files: &[(String, String, Option<String>)]) -> HttpError {
    let head = format!(
        "{}'s change can't be applied to the project as it is now — {} with changes committed since the task started:",
        cs.task_id,
        if files.len() == 1 { "a file conflicts".to_string() } else { format!("{} files conflict", files.len()) }
    );
    let mut body = vec![head];
    for (p, reason, text) in files {
        let hunks = text.as_deref().map(|t| conflict_hunks(t, 3)).unwrap_or_default();
        body.push(format!("- {p}: {reason}{}", if hunks.is_empty() { String::new() } else { format!("\n```\n{hunks}\n```") }));
    }
    body.push("Edit the staged file to resolve it, reject the change, or retry the task from the current code.".into());
    conflict("MERGE_CONFLICT", body.join("\n")).details(json!({ "changesetId": cs.id, "taskId": cs.task_id,
        "files": files.iter().map(|(p, r, t)| json!({ "path": p, "reason": r, "merged": t })).collect::<Vec<_>>() }))
}

fn emit(ctx: &Ctx, rt: &Rt, kind: &str, payload: Value, meta: &EventMeta) {
    ctx.bus.emit(kind, payload, &meta.project(&rt.id));
}

pub fn all(rt: &Rt, task_id: Option<&str>) -> Vec<ChangeSet> {
    rt.store.read(|d| d.changesets.iter().filter(|c| task_id.is_none_or(|t| c.task_id == t)).cloned().collect())
}
pub fn get(rt: &Rt, id: &str) -> ApiResult<ChangeSet> {
    rt.store.read(|d| d.changesets.iter().find(|c| c.id == id).cloned()).ok_or_else(|| not_found("Change set", id))
}
fn with_cs<R>(rt: &Rt, id: &str, f: impl FnOnce(&mut ChangeSet) -> R) -> Option<R> {
    rt.store.write(|d| d.changesets.iter_mut().find(|c| c.id == id).map(f))
}
fn file(path: &str, patch: String) -> ChangeFile {
    let (a, d) = count_patch(&patch);
    ChangeFile { path: path.into(), additions: a, deletions: d, patch, reviewed: false }
}

pub fn create(ctx: &Ctx, rt: &Rt, task_id: &str, files: Vec<(String, String)>, base_revision: Option<String>) -> ChangeSet {
    let blocked: Vec<String> = files.iter().filter_map(|(p, _)| protected(p).map(|w| format!("{p} ({w})"))).collect();
    let task = rt.store.read(|d| d.task(task_id).cloned());
    let test_warning = task
        .filter(|t| t.evidence.required_evidence.iter().any(|r| r == "tests") && !crate::re!(r"(?i)^passed").is_match(&t.evidence.tests))
        .map(|t| format!("Tests {} — approving commits code whose tests don't pass, and the task can't complete until they do.", t.evidence.tests));
    let n = files.len();
    let cs = rt.store.write(|d| {
        d.seq += 1;
        let cs = ChangeSet {
            id: format!("cs-{}", d.seq),
            task_id: task_id.into(),
            base_revision,
            files: files.into_iter().map(|(p, patch)| file(&p, patch)).collect(),
            status: if blocked.is_empty() { "pending".into() } else { "policy-blocked".into() },
            reviewer: None,
            reviewed_at: None,
            rejection_reason: None,
            blocked_reason: if blocked.is_empty() { None } else { Some(format!("Touches {} — step-up approval required", blocked.join(", "))) },
            test_warning,
            commit: None,
        };
        d.changesets.push(cs.clone());
        cs
    });
    emit(ctx, rt, "changeset.created", json!({ "changesetId": cs.id, "taskId": task_id, "files": n }), &EventMeta::default());
    cs
}

fn assert_open(cs: &ChangeSet) -> ApiResult<()> {
    if ["approved", "committed", "rejected"].contains(&cs.status.as_str()) {
        return Err(conflict("CHANGESET_CLOSED", format!("Change set {} is already {}", cs.id, cs.status)));
    }
    Ok(())
}

pub fn edit_file(ctx: &Ctx, rt: &Rt, id: &str, path: &str, patch: &str, meta: &EventMeta) -> ApiResult<ChangeSet> {
    let cs = get(rt, id)?;
    assert_open(&cs)?;
    if !cs.files.iter().any(|f| f.path == path) {
        return Err(not_found("File in change set", path));
    }
    with_cs(rt, id, |c| {
        if let Some(f) = c.files.iter_mut().find(|f| f.path == path) {
            *f = file(path, patch.into());
        }
    });
    emit(ctx, rt, "changeset.updated", json!({ "changesetId": id, "path": path, "reviewerAdjusted": true }), meta);
    get(rt, id)
}

/// A project-relative path that stays inside the project and isn't a secret file.
fn check_path(ctx: &Ctx, rt: &Rt, rel: &str) -> ApiResult<String> {
    let clean = rel.trim().replace('\\', "/");
    let clean = clean.strip_prefix("./").unwrap_or(&clean).trim_start_matches('/').to_string();
    let abs = crate::project::normalize(&rt.root().join(&clean));
    if clean.is_empty() || clean.ends_with('/') || !crate::files::inside_root(&rt.root(), &abs) || clean.split('/').any(|s| s == ".git") {
        return Err(bad_request("PATH_OUTSIDE_PROJECT", "Choose a file path inside the project"));
    }
    if crate::chat_context::is_secret_path(ctx, rt, &clean) {
        return Err(bad_request("SECRET_PATH", format!("{clean} is a secret-like file — KOY doesn't write it")));
    }
    Ok(clean)
}

/// Set a file's whole new content in an open change set (edit a staged file, or add another file to it).
pub fn set_file_content(ctx: &Ctx, rt: &Rt, id: &str, rel: &str, content: &str, meta: &EventMeta) -> ApiResult<ChangeSet> {
    let cs = get(rt, id)?;
    assert_open(&cs)?;
    let clean = check_path(ctx, rt, rel)?;
    let before = std::fs::read_to_string(rt.root().join(&clean)).ok();
    if before.as_deref() == Some(content) {
        return Err(bad_request("NO_CHANGE", format!("{clean} already has this content")));
    }
    let patch = build_patch(&clean, before.as_deref(), content);
    let hit = protected(&clean);
    with_cs(rt, id, |c| {
        match c.files.iter_mut().find(|f| f.path == clean) {
            Some(f) => *f = file(&clean, patch.clone()),
            None => c.files.push(file(&clean, patch.clone())),
        }
        if let Some(w) = hit {
            c.status = "policy-blocked".into();
            c.blocked_reason = Some(format!("Touches {clean} ({w}) — step-up approval required"));
        } else if c.status == "partially-reviewed" {
            c.status = "pending".into();
        }
    });
    emit(ctx, rt, "changeset.updated", json!({ "changesetId": id, "path": clean, "reviewerAdjusted": true }), meta);
    get(rt, id)
}

/// A staged file as it would be after approval (for editing it), and as it is now.
pub fn file_content(ctx: &Ctx, rt: &Rt, id: &str, rel: &str) -> ApiResult<Value> {
    let cs = get(rt, id)?;
    let f = cs.files.iter().find(|f| f.path == rel).ok_or_else(|| not_found("File in change set", rel))?;
    let original = check_path(ctx, rt, rel).ok().and_then(|c| std::fs::read_to_string(rt.root().join(c)).ok());
    let content = apply_patch(original.as_deref(), &f.patch).ok_or_else(|| conflict("PATCH_STALE", format!("{rel} changed since this change was staged — edit it in the editor instead")))?;
    Ok(json!({ "path": rel, "content": content, "original": original }))
}

/// A file change made in a task (Tasks → Changes): added to its open change set, or a new one for the task.
pub fn add_to_task(ctx: &Ctx, rt: &Rt, task_id: &str, rel: &str, content: &str, meta: &EventMeta) -> ApiResult<ChangeSet> {
    if rt.store.read(|d| d.task(task_id).is_none()) {
        return Err(not_found("Task", task_id));
    }
    if let Some(open) = all(rt, Some(task_id)).into_iter().find(|c| c.is_open()) {
        return set_file_content(ctx, rt, &open.id, rel, content, meta);
    }
    let clean = check_path(ctx, rt, rel)?;
    let before = std::fs::read_to_string(rt.root().join(&clean)).ok();
    if before.as_deref() == Some(content) {
        return Err(bad_request("NO_CHANGE", format!("{clean} already has this content")));
    }
    let cs = create(ctx, rt, task_id, vec![(clean.clone(), build_patch(&clean, before.as_deref(), content))], None);
    let actor = meta.actor_id.clone().unwrap_or_else(|| "user".into());
    crate::tasks::log_event(rt, task_id, "changeset.created", &format!("{clean} changed by {} in Tasks", meta.actor_id.clone().unwrap_or_else(|| "you".into())), &actor);
    Ok(cs)
}

pub fn mark_reviewed(ctx: &Ctx, rt: &Rt, id: &str, path: &str, meta: &EventMeta) -> ApiResult<ChangeSet> {
    let cs = get(rt, id)?;
    assert_open(&cs)?;
    if !cs.files.iter().any(|f| f.path == path) {
        return Err(not_found("File in change set", path));
    }
    with_cs(rt, id, |c| {
        if let Some(f) = c.files.iter_mut().find(|f| f.path == path) {
            f.reviewed = true;
        }
        if c.status == "pending" {
            c.status = "partially-reviewed".into();
        }
    });
    emit(ctx, rt, "changeset.updated", json!({ "changesetId": id, "path": path, "reviewed": true }), meta);
    get(rt, id)
}

/// "Approve & commit": applies the (possibly edited) patch and commits only those files.
pub async fn approve(ctx: &Ctx, rt: &Rt, id: &str, reviewer: &str, step_up: bool, meta: &EventMeta) -> ApiResult<(ChangeSet, Option<String>)> {
    let cs = get(rt, id)?;
    assert_open(&cs)?;
    if cs.status == "policy-blocked" && !step_up {
        return Err(conflict("STEP_UP_REQUIRED", cs.blocked_reason.clone().unwrap_or_else(|| "Step-up approval required".into())));
    }
    if let (Some(w), false) = (&cs.test_warning, step_up) {
        return Err(conflict("TESTS_NOT_PASSING", w.clone()));
    }
    let mut commit: Option<String> = None;
    let mut landed: Vec<String> = vec![];
    if crate::git::is_repo(rt).await {
        // Every file is checked (and merged when it changed since) before anything is written: a conflict leaves the
        // project as it was.
        let plan = landing(ctx, rt, &cs).await?;
        let conflicts: Vec<(String, String, Option<String>)> = plan.iter().filter_map(|(p, l)| if let Landing::Conflict { reason, text } = l { Some((p.clone(), reason.clone(), text.clone())) } else { None }).collect();
        if !conflicts.is_empty() {
            return Err(conflict_error(&cs, &conflicts));
        }
        for (p, l) in &plan {
            match l {
                Landing::Patch(patch) => crate::git::apply(rt, patch, false).await?,
                Landing::Content(c) => {
                    let abs = rt.root().join(check_path(ctx, rt, p)?);
                    match c {
                        None => {
                            let _ = std::fs::remove_file(&abs);
                        }
                        Some(text) => {
                            if let Some(d) = abs.parent() {
                                std::fs::create_dir_all(d)?;
                            }
                            std::fs::write(&abs, text)?;
                        }
                    }
                }
                _ => {}
            }
        }
        landed = plan.iter().filter(|(_, l)| matches!(l, Landing::Landed)).map(|(p, _)| p.clone()).collect();
        if !landed.is_empty() {
            crate::tasks::log_event(rt, &cs.task_id, "changeset.alreadyLanded", &format!("Already in the project (another task committed the same content): {}", landed.join(", ")), "system");
        }
        let merged: Vec<String> = plan.iter().filter(|(_, l)| matches!(l, Landing::Content(_))).map(|(p, _)| p.clone()).collect();
        if !merged.is_empty() {
            crate::tasks::log_event(rt, &cs.task_id, "changeset.merged", &format!("Merged with changes made since this task started: {}", merged.join(", ")), "system");
        }
        let task = rt.store.read(|d| d.task(&cs.task_id).cloned());
        let changed: Vec<String> = cs.files.iter().map(|f| f.path.clone()).filter(|f| !landed.contains(f)).collect();
        // The requirements document follows every change, in the same commit.
        let docs = task.as_ref().map(|t| update_requirements_doc(ctx, rt, t, &changed)).unwrap_or_default();
        // A fix for a GitHub issue says so, so the issue closes when it reaches the default branch.
        let issue = task.as_ref().and_then(|t| t.loop_run_id.clone()).and_then(|lr| rt.store.read(|d| d.loop_runs().iter().find(|r| r.id == lr).and_then(|r| r.options.get("issue").cloned())));
        let fixes = issue.map(|i| format!("\n\nFixes #{i}")).unwrap_or_default();
        // Everything already landed (a parallel task made the same change): nothing to commit.
        if !changed.is_empty() {
            let mut paths = changed.clone();
            paths.extend(docs);
            let goal = task.as_ref().map(|t| t.goal.clone()).unwrap_or_else(|| "Agent change".into());
            commit = crate::git::commit_paths(rt, &format!("{goal} (KOY {}){fixes}", cs.task_id), &paths).await?;
        }
    }
    let now = now_iso();
    let cs = with_cs(rt, id, |c| {
        c.status = if commit.is_some() { "committed".into() } else { "approved".into() };
        c.reviewer = Some(reviewer.into());
        c.reviewed_at = Some(now.clone());
        c.commit = commit.clone();
        c.files.iter_mut().for_each(|f| f.reviewed = true);
        c.clone()
    })
    .unwrap();
    // Quality's stub data (git-ignored, so not in the patch) comes along, so the approved tests run in your copy too.
    if let Some(wt) = rt.store.read(|d| d.task(&cs.task_id).and_then(|t| t.worktree.clone())) {
        let src = Path::new(&wt.path).join(STUB_DATA_DIR);
        if src.exists() {
            let _ = crate::homefs::copy_all(&src, &rt.root().join(STUB_DATA_DIR));
        }
    }
    crate::tasks::note_reviewer(rt, &cs.task_id, reviewer, &cs.files.iter().map(|f| f.path.clone()).collect::<Vec<_>>());
    emit(ctx, rt, "changeset.reviewed", json!({ "changesetId": id, "decision": "approved", "commit": commit }), &meta.actor(reviewer));
    // Approving the task's change (its last open one) is the review the task was waiting for: it finishes.
    let owner = rt.store.read(|d| d.task(&cs.task_id).cloned());
    let open = rt.store.read(|d| d.changesets.iter().any(|x| x.task_id == cs.task_id && !["approved", "committed", "rejected"].contains(&x.status.as_str())));
    if owner.as_ref().is_some_and(|o| o.status == "awaiting-approval") && !open {
        let _ = crate::tasks::approve(ctx, rt, &cs.task_id, reviewer, meta);
    }
    // Other tasks whose change is now already in the project (or that were queued to do the same work) are superseded.
    if let Some(c) = &commit {
        crate::tasks::supersede_landed(ctx, rt, &cs.task_id, &cs.files.iter().map(|f| f.path.clone()).collect::<Vec<_>>(), c).await;
    }
    Ok((cs, commit))
}

/// How each file of a change lands on the project as it is now: as is, merged three ways, already landed, or a conflict.
async fn landing(ctx: &Ctx, rt: &Rt, cs: &ChangeSet) -> ApiResult<Vec<(String, Landing)>> {
    let mut out = vec![];
    for f in &cs.files {
        match crate::git::apply(rt, &f.patch, true).await {
            Ok(()) => out.push((f.path.clone(), Landing::Patch(f.patch.clone()))),
            Err(e) if e.code == "PATCH_DOES_NOT_APPLY" => out.push((f.path.clone(), merge(ctx, rt, cs, &f.path, &f.patch, &e.message).await?)),
            Err(e) => return Err(e),
        }
    }
    Ok(out)
}

/// LF line endings. Git stores LF, but the file on disk has CRLF when Git converts it (`core.autocrlf`, the default of
/// Git for Windows): the merge compares and merges in LF, and what it writes keeps the file's own line endings.
pub fn lf(s: &str) -> String {
    s.replace("\r\n", "\n")
}

/// The three-way merge of one file whose patch no longer applies.
async fn merge(ctx: &Ctx, rt: &Rt, cs: &ChangeSet, rel: &str, patch: &str, why: &str) -> ApiResult<Landing> {
    let ours = check_path(ctx, rt, rel).ok().and_then(|c| std::fs::read_to_string(rt.root().join(c)).ok());
    let crlf = ours.as_deref().is_some_and(|o| o.contains("\r\n"));
    let landing = merge_lf(rt, cs, rel, &lf(patch), why, ours.as_deref().map(lf)).await?;
    Ok(match landing {
        Landing::Content(Some(text)) if crlf => Landing::Content(Some(text.replace('\n', "\r\n"))),
        other => other,
    })
}

async fn merge_lf(rt: &Rt, cs: &ChangeSet, rel: &str, patch: &str, why: &str, ours: Option<String>) -> ApiResult<Landing> {
    let base: Option<Option<String>> = match &cs.base_revision {
        Some(rev) => Some(crate::git::show(rt, rev, rel).await.map(|b| lf(&b))),
        None => patch_base(patch).ok(),
    };
    let deleted = crate::re!(r"(?m)^deleted file mode").is_match(patch);
    let Some(base) = base else {
        return Ok(Landing::Conflict { reason: format!("the change can't be matched to the file as it is now ({})", why.lines().next().unwrap_or("")), text: None });
    };
    let theirs: Option<String> = if deleted { None } else { apply_patch(base.as_deref(), patch) };
    if !deleted && theirs.is_none() {
        return Ok(Landing::Conflict { reason: format!("the change can't be matched to the file as it is now ({})", why.lines().next().unwrap_or("")), text: None });
    }
    if ours == theirs {
        return Ok(Landing::Landed);
    }
    if deleted {
        return Ok(if ours == base { Landing::Content(None) } else { Landing::Conflict { reason: "this task deletes it, but it was changed since the task started".into(), text: None } });
    }
    let theirs = theirs.unwrap();
    let Some(ours) = ours else {
        return Ok(if base.is_none() { Landing::Content(Some(theirs)) } else { Landing::Conflict { reason: "it was deleted since this task started, but this task changes it".into(), text: None } });
    };
    let base_label = cs.base_revision.as_ref().map(|r| format!("base {}", take(r, 7))).unwrap_or_else(|| "base".into());
    let (text, conflicts) = crate::git::merge_file(rt, &ours, base.as_deref().unwrap_or(""), &theirs, ["current", &base_label, &cs.task_id]).await?;
    if conflicts == 0 {
        return Ok(Landing::Content(Some(text)));
    }
    let parts = format!("{conflicts} conflicting part{}", crate::util::plural(conflicts as usize));
    Ok(Landing::Conflict {
        reason: if base.is_none() {
            format!("another task created it since this task started, with different content ({parts})")
        } else {
            format!("it was changed since this task started and both edits touch the same lines ({parts})")
        },
        text: Some(text),
    })
}

/// The README's opening paragraph (the business summary a new requirements document starts from).
fn readme_summary(root: &Path) -> String {
    std::fs::read_to_string(root.join("README.md"))
        .ok()
        .and_then(|r| crate::re!(r"\n\s*\n").split(&r).map(str::trim).find(|p| !p.is_empty() && !p.starts_with('#') && !p.starts_with('_') && !p.starts_with('<')).map(str::to_string))
        .unwrap_or_default()
}

/// Refresh the TRD (tech stack + change log) for an approved change to product files; the paths written.
fn update_requirements_doc(ctx: &Ctx, rt: &Rt, task: &Task, files: &[String]) -> Vec<String> {
    let product: Vec<String> = files.iter().filter(|r| !EXPLORE_DOCS.contains(&r.as_str()) && *r != ".gitignore" && !r.starts_with(&format!("{STUB_DATA_DIR}/"))).cloned().collect();
    if product.is_empty() || task.role == "explore" {
        return vec![];
    }
    let abs = rt.root().join(TRD_DOC);
    let current = std::fs::read_to_string(&abs).ok();
    let stack: Vec<String> = crate::chat_context::project_conventions(&rt.root()).lines.into_iter().filter(|l| !crate::re!(r"^Run the tests|^Other checks").is_match(l)).collect();
    let agent = crate::agents::find(ctx, Some(rt), &task.role).map(|a| a.name).unwrap_or_else(|| task.role.clone());
    let next = crate::requirements_doc::update_trd(current.as_deref(), rt.name(), &stack, &crate::requirements_doc::Entry {
        date: take(&now_iso(), 10).to_string(),
        task: task.id.clone(),
        agent,
        goal: task.goal.clone(),
        files: product,
    });
    if std::fs::create_dir_all(abs.parent().unwrap()).and_then(|_| std::fs::write(&abs, next)).is_err() {
        return vec![];
    }
    // The first time: the PRD too (its overview from the README), so both documents exist for Explore to fill in.
    let prd = rt.root().join(PRD_DOC);
    if !prd.exists() && !rt.root().join(REQUIREMENTS_DOC).exists() {
        let _ = std::fs::write(&prd, crate::requirements_doc::new_prd(rt.name(), &readme_summary(&rt.root())));
        return vec![TRD_DOC.into(), PRD_DOC.into()];
    }
    vec![TRD_DOC.into()]
}

pub fn reject(ctx: &Ctx, rt: &Rt, id: &str, reason: &str, reviewer: &str, meta: &EventMeta) -> ApiResult<ChangeSet> {
    let cs = get(rt, id)?;
    assert_open(&cs)?;
    if reason.trim().is_empty() {
        return Err(bad_request("REASON_REQUIRED", "A one-line reason is required to reject a change"));
    }
    let now = now_iso();
    let cs = with_cs(rt, id, |c| {
        c.status = "rejected".into();
        c.rejection_reason = Some(reason.trim().into());
        c.reviewer = Some(reviewer.into());
        c.reviewed_at = Some(now.clone());
        c.clone()
    })
    .unwrap();
    crate::tasks::on_change_rejected(ctx, rt, &cs.task_id, reason.trim());
    if let Some(task) = rt.store.read(|d| d.task(&cs.task_id).cloned()) {
        crate::memory::learn_from_task(ctx, &crate::memory::project_key(&rt.root_str()), &task, "rejected", Some(reason.trim()));
    }
    emit(ctx, rt, "changeset.reviewed", json!({ "changesetId": id, "decision": "rejected", "reason": reason }), &meta.actor(reviewer));
    Ok(cs)
}
