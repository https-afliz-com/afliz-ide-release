//! Every `/api/v1` operation (the streaming ones live in `http/mod.rs`). The OpenAPI document (data/openapi.json)
//! describes the same operations; `scoped` ones need the `x-koy-project-id` header.

use super::req::{j, Req};
use super::RouteDef;
use crate::errors::{conflict, forbidden, not_found, validation, ApiResult};
use crate::types::PROFILE_KEYS;
use axum::http::Method;
use serde_json::{json, Value};
use std::future::Future;
use std::sync::Arc;

const S: bool = true; // scoped: needs the project header
const U: bool = false;

fn r<F, Fut>(method: Method, path: &'static str, status: u16, scoped: bool, f: F) -> RouteDef
where
    F: Fn(Req) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = ApiResult<Value>> + Send + 'static,
{
    RouteDef { method, path, status, scoped, handler: Arc::new(move |req| Box::pin(f(req))) }
}
use Method as M;

fn ok() -> ApiResult<Value> {
    Ok(json!({ "ok": true }))
}
fn profile_key(r: &Req, k: &str) -> ApiResult<String> {
    r.one_of(k, PROFILE_KEYS)
}
/// Analytics is Afliz's own: the Afliz business signature on this computer (and, to read its data, the afliz CLI).
fn analytics_signed(r: &Req) -> ApiResult<()> {
    if !r.ctx.signature.has("analytics") {
        return Err(forbidden("AFLIZ_SIGNATURE_REQUIRED", "Analytics is for Afliz's own development — it needs the Afliz business signature on this computer"));
    }
    Ok(())
}
fn analytics_cli(r: &Req) -> ApiResult<()> {
    analytics_signed(r)?;
    if r.meta.client.as_deref() != Some("cli") {
        return Err(forbidden("CLI_ONLY", "Analytics data is read only through the afliz CLI (afliz analytics …)"));
    }
    Ok(())
}
fn remote_synced(r: &Req, rt: &crate::project::Rt, action: &str) {
    r.ctx.bus.emit("git.remoteSynced", json!({ "action": action }), &r.meta.project(&rt.id));
}

pub fn all() -> Vec<RouteDef> {
    let mut v = workspace();
    v.extend(agents());
    v.extend(platform());
    if crate::test_hooks::enabled() {
        v.extend(crate::test_hooks::routes::all());
    }
    v
}

fn workspace() -> Vec<RouteDef> {
    vec![
        r(M::GET, "/projects/recent", 200, U, |r| async move { j(r.ctx.projects.recent(&r.ctx)) }),
        r(M::GET, "/tasks/everywhere", 200, U, |r| async move {
            let out: Vec<Value> = r
                .ctx
                .projects
                .tasks_everywhere(&r.ctx, 40)
                .into_iter()
                .map(|(path, name, id, tasks)| {
                    json!({ "project": { "path": path, "name": name, "id": id }, "tasks": tasks.iter().map(|t| {
                        let mut c = crate::tasks::compact(t);
                        c["archivedAt"] = Value::Null;
                        c["trashedAt"] = Value::Null;
                        c
                    }).collect::<Vec<_>>() })
                })
                .collect();
            j(out)
        }),
        r(M::POST, "/projects/workspace/release", 200, U, |r| async move {
            let p = r.s("path", 1, usize::MAX)?;
            j(crate::account::release_folder(&r.ctx, &p))
        }),
        r(M::POST, "/projects/open", 200, U, |r| async move {
            let path = r.s("path", 1, usize::MAX)?;
            let is_new = r.ob("isNew")?.unwrap_or(false);
            if r.ob("workspace")?.unwrap_or(false) {
                crate::account::require_folder(&r.ctx, &path)?;
            }
            let (project, trust_required) = r.ctx.projects.open_folder(&r.ctx, &path, is_new, &r.meta).await?;
            j(json!({ "project": project, "trustRequired": trust_required }))
        }),
        r(M::POST, "/projects/create", 200, U, |r| async move {
            let description = r.s("description", 3, 4000)?;
            let name = r.os("name", 80)?;
            let parent = r.os("parentDir", usize::MAX)?.or_else(|| crate::settings::get(&r.ctx).projects_dir.flatten());
            let (dir, warning) = crate::project::create_project_folder(&description, name.as_deref(), parent.as_deref())?;
            let (project, trust_required) = r.ctx.projects.open_folder(&r.ctx, &dir.to_string_lossy(), true, &r.meta).await?;
            let mut out = json!({ "project": project, "trustRequired": trust_required });
            if let Some(w) = warning {
                out["warning"] = json!(w);
            }
            j(out)
        }),
        r(M::GET, "/projects/{id}", 200, U, |r| async move { j(r.ctx.projects.get(&r.p("id"))?.project.clone()) }),
        r(M::POST, "/projects/{id}/close", 200, U, |r| async move {
            r.ctx.projects.close(&r.ctx, &r.p("id"))?;
            ok()
        }),
        // ── Workspace Trust ──
        r(M::GET, "/trust", 200, S, |r| async move {
            let rt = r.rt()?;
            match crate::trust::get(&r.ctx, &rt) {
                Some(t) => j(t),
                None => j(crate::trust::assess(&r.ctx, &rt, &r.meta).await),
            }
        }),
        r(M::POST, "/trust/assess", 200, S, |r| async move { j(crate::trust::assess(&r.ctx, &r.rt()?, &r.meta).await) }),
        r(M::POST, "/trust/accept", 200, S, |r| async move {
            r.one_of("mode", &["trust-defaults", "configure-limits", "no-agent-access"])?;
            let req: crate::trust::AcceptTrust = r.de()?;
            j(crate::trust::accept(&r.ctx, &r.rt()?, req, &r.meta).await?)
        }),
        // ── Explorer ──
        r(M::GET, "/fs/tree", 200, S, |r| async move { j(crate::files::tree(&r.rt()?.root(), ".", 6)?) }),
        r(M::GET, "/fs/files", 200, S, |r| async move {
            let q = r.q("q").unwrap_or_default();
            let limit = r.q_int("limit", 1, 100, Some(30))?.unwrap_or(30) as usize;
            j(crate::files::find_files(&crate::files::flat(&r.rt()?.root()), &q, limit))
        }),
        r(M::POST, "/fs/entries", 201, S, |r| async move {
            let p = r.s("path", 1, usize::MAX)?;
            let t = r.one_of("type", &["file", "folder"])?;
            crate::files::create(&r.rt()?.root(), &p, &t)?;
            ok()
        }),
        r(M::PATCH, "/fs/entries", 200, S, |r| async move {
            let (p, n) = (r.s("path", 1, usize::MAX)?, r.s("newPath", 1, usize::MAX)?);
            crate::files::rename(&r.rt()?.root(), &p, &n)?;
            ok()
        }),
        r(M::DELETE, "/fs/entries", 200, S, |r| async move {
            let p = r.q_req("path", 0)?;
            crate::files::remove(&r.rt()?.root(), &p)?;
            ok()
        }),
        r(M::GET, "/fs/content", 200, S, |r| async move {
            let p = r.q_req("path", 0)?;
            j(crate::files::open(&r.rt()?.root(), &p)?)
        }),
        r(M::PUT, "/fs/content", 200, S, |r| async move {
            let (p, c) = (r.s("path", 0, usize::MAX)?, r.s("content", 0, usize::MAX)?);
            crate::files::write(&r.rt()?.root(), &p, &c)?;
            ok()
        }),
        // ── Source Control ──
        r(M::GET, "/git/status", 200, S, |r| async move { j(crate::git::status(&r.ctx, &r.rt()?).await?) }),
        r(M::GET, "/git/diff", 200, S, |r| async move {
            let p = r.q_req("path", 1)?;
            j(crate::git::diff_file(&r.rt()?, &p).await?)
        }),
        r(M::GET, "/git/branches", 200, S, |r| async move { j(crate::git::branches(&r.ctx, &r.rt()?).await) }),
        r(M::POST, "/git/checkout", 200, S, |r| async move {
            let name = r.s("name", 1, usize::MAX)?;
            let res = match r.os("dirtyResolution", usize::MAX)? {
                Some(x) if x != "stash" && x != "discard" => return Err(validation("dirtyResolution: Invalid option: expected one of \"stash\"|\"discard\"")),
                x => x,
            };
            let confirm = r.ob("confirmDiscard")?.unwrap_or(false);
            j(crate::git::checkout(&r.ctx, &r.rt()?, &name, res.as_deref(), confirm).await?)
        }),
        r(M::POST, "/git/branches", 201, S, |r| async move {
            let name = r.s("name", 1, usize::MAX)?;
            let from = r.os("from", usize::MAX)?;
            crate::git::create(&r.rt()?, &name, from.as_deref()).await?;
            ok()
        }),
        r(M::PATCH, "/git/branches/{name}", 200, S, |r| async move {
            let n = r.s("newName", 1, usize::MAX)?;
            crate::git::rename(&r.rt()?, &r.p("name"), &n).await?;
            ok()
        }),
        r(M::DELETE, "/git/branches/{name}", 200, S, |r| async move {
            crate::git::delete(&r.rt()?, &r.p("name")).await?;
            ok()
        }),
        r(M::POST, "/git/commit", 200, S, |r| async move {
            let m = r.s("message", 1, usize::MAX)?;
            j(json!({ "commit": crate::git::commit(&r.rt()?, &m).await? }))
        }),
        r(M::POST, "/git/remote", 200, S, |r| async move {
            let full = r.s("fullName", 3, usize::MAX)?;
            let rt = r.rt()?;
            let (url, _) = crate::github::clone_url(&r.ctx, &full).await?;
            let out = crate::git::set_origin(&r.ctx, &rt, &url).await?;
            remote_synced(&r, &rt, "remote");
            j(out)
        }),
        r(M::POST, "/git/fetch", 200, S, |r| async move {
            let rt = r.rt()?;
            let out = crate::git::fetch(&r.ctx, &rt).await?;
            remote_synced(&r, &rt, out["action"].as_str().unwrap_or("fetch"));
            j(out)
        }),
        r(M::POST, "/git/pull", 200, S, |r| async move {
            let rt = r.rt()?;
            let out = crate::git::pull(&r.ctx, &rt).await?;
            remote_synced(&r, &rt, out["action"].as_str().unwrap_or("pull"));
            j(out)
        }),
        r(M::POST, "/git/pull-request", 200, S, |r| async move {
            let base = r.os("base", usize::MAX)?;
            let title = r.os("title", 250)?;
            let body = r.os("body", 60_000)?;
            j(crate::pulls::open_pull_request(&r.ctx, &r.rt()?, base, title, body).await?)
        }),
        r(M::POST, "/git/sync", 200, S, |r| async move {
            let rt = r.rt()?;
            let out = crate::git::sync(&r.ctx, &rt).await?;
            remote_synced(&r, &rt, "push");
            j(out)
        }),
        r(M::GET, "/search", 200, S, |r| async move {
            let q = r.q("q").unwrap_or_default();
            j(crate::search::search(&r.ctx, Some(&r.rt()?), &q).await)
        }),
    ]
}

fn agents() -> Vec<RouteDef> {
    vec![
        r(M::GET, "/agents", 200, S, |r| async move { j(crate::agents::list(&r.ctx, Some(&r.rt()?))) }),
        r(M::GET, "/agents/library", 200, S, |r| async move { j(crate::agents::library(&r.ctx, Some(&r.rt()?))) }),
        r(M::PUT, "/agents/library/{key}/enabled", 200, S, |r| async move {
            let on = r.b("enabled")?;
            j(crate::agents::set_enabled(&r.ctx, Some(&r.rt()?), &r.p("key"), on)?)
        }),
        // ── The Orchestrator's team report ──
        r(M::GET, "/agents/report", 200, S, |r| async move {
            let rt = r.rt()?;
            let keys: Vec<String> = crate::agents::roster(&r.ctx, Some(&rt)).into_iter().map(|a| a.key).collect();
            let pk = crate::memory::project_key(&rt.root_str());
            let tasks = rt.store.read(|d| d.tasks.clone());
            j(crate::report::agent_reports(&tasks, &keys, |k| crate::memory::skill_count(&r.ctx, &pk, k)))
        }),
        r(M::POST, "/agents/{key}/skills", 200, S, |r| async move {
            let rt = r.rt()?;
            let text = r.s("text", 0, usize::MAX)?.trim().to_string();
            if text.chars().count() < 8 {
                return Err(validation("text: Too small: expected string to have >=8 characters"));
            }
            if text.chars().count() > 400 {
                return Err(validation("text: Too big: expected string to have <=400 characters"));
            }
            let key = r.p("key");
            let a = crate::agents::find(&r.ctx, Some(&rt), &key).ok_or_else(|| not_found("Agent", &key))?;
            let pk = crate::memory::project_key(&rt.root_str());
            if !crate::memory::add_skill(&r.ctx, &pk, &a.key, &text) {
                return Err(conflict("MEMORY_OFF", "Agent memory is off (Settings → Privacy) — turn it on to give agents skills"));
            }
            j(json!({ "ok": true, "skills": crate::memory::skill_count(&r.ctx, &pk, &a.key) }))
        }),
        // With no folder open, Manage Agents shows and edits the defaults every project starts from.
        r(M::GET, "/agents/defaults", 200, U, |r| async move { j(crate::agents::list(&r.ctx, None)) }),
        r(M::GET, "/agents/defaults/library", 200, U, |r| async move { j(crate::agents::library(&r.ctx, None)) }),
        r(M::PUT, "/agents/defaults/library/{key}/enabled", 200, U, |r| async move {
            let on = r.b("enabled")?;
            j(crate::agents::set_enabled(&r.ctx, None, &r.p("key"), on)?)
        }),
        r(M::PUT, "/agents/defaults/{key}/profile", 200, U, |r| async move {
            let p = profile_key(&r, "profile")?;
            j(crate::agents::set_profile(&r.ctx, None, &r.p("key"), &p)?)
        }),
        // ── Pipelines ──
        r(M::GET, "/pipelines", 200, S, |r| async move { j(crate::pipelines::list(&r.ctx, &r.rt()?)) }),
        r(M::POST, "/pipelines/{name}/run", 202, S, |r| async move {
            let approve = r.ob("approve")?.unwrap_or(false);
            let only = r.os("only", usize::MAX)?;
            let from = r.os("from", usize::MAX)?;
            let sid = r.ns("sessionId", usize::MAX)?.flatten();
            j(crate::pipelines::start(&r.ctx, &r.rt()?, &r.p("name"), approve, only, from, sid, &r.meta)?)
        }),
        r(M::GET, "/pipelines/suggestions", 200, S, |r| async move { j(crate::pipelines::suggest(&r.ctx, &r.rt()?)) }),
        r(M::PUT, "/pipelines/{name}", 200, S, |r| async move {
            r.os("description", 400)?;
            let steps = r.body.get("steps").and_then(|s| s.as_array()).ok_or_else(|| validation("steps: Invalid input: expected array, received undefined"))?;
            if steps.is_empty() {
                return Err(validation("steps: Too small: expected array to have >=1 items"));
            }
            if steps.len() > 30 {
                return Err(validation("steps: Too big: expected array to have <=30 items"));
            }
            for (i, s) in steps.iter().enumerate() {
                let run = s.get("run").and_then(|x| x.as_str()).ok_or_else(|| validation(format!("steps.{i}.run: Invalid input: expected string, received undefined")))?;
                if run.is_empty() || run.chars().count() > 2000 {
                    return Err(validation(format!("steps.{i}.run: Too small or too big: expected 1–2000 characters")));
                }
                if s.get("name").and_then(|x| x.as_str()).is_some_and(|n| n.chars().count() > 120) {
                    return Err(validation(format!("steps.{i}.name: Too big: expected string to have <=120 characters")));
                }
            }
            let input: crate::pipelines::PipelineInput = r.de()?;
            j(crate::pipelines::save(&r.ctx, &r.rt()?, &r.p("name"), input)?)
        }),
        r(M::DELETE, "/pipelines/{name}", 200, S, |r| async move { j(crate::pipelines::remove(&r.ctx, &r.rt()?, &r.p("name"))?) }),
        r(M::PUT, "/pipelines/{name}/schedule", 200, S, |r| async move {
            let cron = match r.body.get("cron") {
                Some(Value::Null) => None,
                Some(Value::String(s)) if s.chars().count() <= 100 => Some(s.clone()),
                Some(Value::String(_)) => return Err(validation("cron: Too big: expected string to have <=100 characters")),
                other => return Err(validation(format!("cron: Invalid input: expected string, received {}", if other.is_none() { "undefined" } else { "other" }))),
            };
            j(crate::pipelines::set_schedule(&r.ctx, &r.rt()?, &r.p("name"), cron.as_deref())?)
        }),
        r(M::PUT, "/pipeline-secrets/{name}", 200, S, |r| async move {
            let rt = r.rt()?;
            let value = r.s("value", 0, 4000)?;
            let name = r.p("name");
            crate::secret_slots::refuse_from_app(&r.meta, &format!("pipeline:{}:{name}", rt.id), Some(&value))?;
            crate::pipelines::set_secret(&r.ctx, &name, Some(&value))?;
            ok()
        }),
        r(M::GET, "/pipeline-runs", 200, S, |r| async move { j(crate::pipelines::history(&r.rt()?)) }),
        r(M::GET, "/pipeline-runs/{id}", 200, S, |r| async move { j(crate::pipelines::run_(&r.rt()?, &r.p("id"))?) }),
        r(M::POST, "/pipeline-runs/{id}/cancel", 200, S, |r| async move { j(crate::pipelines::cancel(&r.rt()?, &r.p("id"))?) }),
        // ── Loops ──
        r(M::GET, "/loops", 200, S, |r| async move { j(crate::loops::list(&r.rt()?)) }),
        r(M::POST, "/loops", 201, S, |r| async move {
            let lp = r.s("loop", 0, usize::MAX)?;
            let goal = r.os("goal", usize::MAX)?.unwrap_or_default();
            let options = r.record("options")?;
            let sid = r.ns("sessionId", usize::MAX)?.flatten();
            j(crate::loops::start(&r.ctx, &r.rt()?, &lp, &goal, options, sid, &r.meta).await?)
        }),
        r(M::GET, "/loops/{id}", 200, S, |r| async move { j(crate::loops::get(&r.rt()?, &r.p("id"))?) }),
        r(M::POST, "/loops/{id}/continue", 200, S, |r| async move {
            let note = r.os("note", usize::MAX)?.unwrap_or_default();
            j(crate::loops::continue_run(&r.ctx, &r.rt()?, &r.p("id"), &note).await?)
        }),
        r(M::POST, "/loops/{id}/cancel", 200, S, |r| async move { j(crate::loops::cancel(&r.ctx, &r.rt()?, &r.p("id")).await?) }),
        // ── Security audit (CyberSecurity's full audit) ──
        r(M::GET, "/security/audits", 200, S, |r| async move { j(crate::security::audit_run::list(&r.ctx, &r.rt()?)) }),
        r(M::GET, "/security/audits/estimate", 200, S, |r| async move {
            let profile = crate::security::audit::Profile::parse(&r.q("profile").unwrap_or_default()).ok_or_else(|| crate::errors::bad_request("BAD_PROFILE", "profile: quick or standard"))?;
            let paths: Vec<String> = r.q("paths").unwrap_or_default().split(',').map(str::trim).filter(|p| !p.is_empty()).map(str::to_string).collect();
            j(crate::security::audit_run::estimate(&r.ctx, &r.rt()?, profile, &paths)?)
        }),
        r(M::POST, "/security/audits", 201, S, |r| async move {
            let profile = crate::security::audit::Profile::parse(&r.os("profile", 20)?.unwrap_or_default()).ok_or_else(|| crate::errors::bad_request("BAD_PROFILE", "profile: quick or standard"))?;
            let paths = r.oarr("paths")?.unwrap_or_default();
            let rt = r.rt()?;
            // It spends agent runs and tokens: the cost is shown first, and the call repeated with confirm: true.
            if r.ob("confirm")? != Some(true) {
                let e = crate::security::audit_run::estimate(&r.ctx, &rt, profile, &paths)?;
                return Err(crate::errors::conflict("CONFIRMATION_REQUIRED", e["text"].as_str().unwrap_or("Confirm the security audit").to_string()).details(e));
            }
            let budget = r.on("budget")?.filter(|b| *b >= 1.0).map(|b| b as u32);
            let req = crate::security::audit_run::StartRequest { profile, paths, in_repo: r.ob("inRepo")?.unwrap_or(false), budget_agents: budget, session_id: r.ns("sessionId", 200)?.flatten() };
            j(crate::security::audit_run::start(&r.ctx, &rt, req, &r.meta).await?)
        }),
        r(M::GET, "/security/audits/{id}", 200, S, |r| async move { j(crate::security::audit_run::get(&r.ctx, &r.rt()?, &r.p("id"))?) }),
        r(M::POST, "/security/audits/{id}/cancel", 200, S, |r| async move { j(crate::security::audit_run::cancel(&r.ctx, &r.rt()?, &r.p("id")).await?) }),
        r(M::PUT, "/agents/{key}/profile", 200, S, |r| async move {
            let p = profile_key(&r, "profile")?;
            j(crate::agents::set_profile(&r.ctx, Some(&r.rt()?), &r.p("key"), &p)?)
        }),
        // ── Tasks ──
        r(M::GET, "/tasks", 200, S, |r| async move {
            let rt = r.rt()?;
            let view = r.q("view");
            if view.as_deref().is_some_and(|v| v != "full" && v != "compact") {
                return Err(validation("view: Invalid option: expected one of \"full\"|\"compact\""));
            }
            let ts = crate::tasks::list(&r.ctx, &rt, r.q("q").as_deref(), r.q("status").as_deref(), r.q("agent").as_deref());
            if view.as_deref() == Some("compact") {
                return j(ts.iter().map(crate::tasks::compact).collect::<Vec<_>>());
            }
            j(ts)
        }),
        r(M::GET, "/tasks/summary", 200, S, |r| async move { j(crate::tasks::summary(&r.rt()?)) }),
        r(M::GET, "/tasks/requests", 200, S, |r| async move { j(r.rt()?.store.read(|d| d.requests.clone())) }),
        r(M::POST, "/tasks", 201, S, |r| async move {
            let req: crate::tasks::CreateTask = r.de()?;
            req.validate()?;
            j(crate::tasks::create(&r.ctx, &r.rt()?, req, &r.meta).await?)
        }),
        r(M::POST, "/scan", 200, S, |r| async move {
            let security = r.ob("security")?.unwrap_or(true);
            let perf = r.ob("perf")?.unwrap_or(true);
            j(crate::scan::full_scan(&r.ctx, &r.rt()?, security, perf).await)
        }),
        // ── AIOps › Monitor ──
        r(M::GET, "/monitor", 200, S, |r| async move { j(crate::monitor::status(&r.ctx, &r.rt()?)) }),
        r(M::PUT, "/monitor", 200, S, |r| async move {
            let p: crate::monitor::ConfigPatch = r.de()?;
            j(crate::monitor::set_config(&r.ctx, &r.rt()?, p)?)
        }),
        r(M::POST, "/monitor/check", 200, S, |r| async move { j(crate::monitor::check(&r.ctx, &r.rt()?).await) }),
        r(M::POST, "/monitor/incidents/{id}/fix", 200, S, |r| async move {
            let rt = r.rt()?;
            let id = r.p("id");
            j(crate::monitor::fix(&r.ctx, &rt, &id).await?)
        }),
        r(M::POST, "/monitor/incidents/{id}/dismiss", 200, S, |r| async move { j(crate::monitor::dismiss(&r.rt()?, &r.p("id"))?) }),
        // ── Archive and Trash ──
        r(M::DELETE, "/tasks/trash", 200, S, |r| async move { j(crate::tasks::empty_trash(&r.ctx, &r.rt()?, &r.meta).await?) }),
        r(M::POST, "/tasks/housekeeping", 200, S, |r| async move { j(crate::tasks::housekeeping(&r.ctx, &r.rt()?, crate::util::now_ms())) }),
        r(M::POST, "/tasks/{id}/archive", 200, S, |r| async move { j(crate::tasks::archive(&r.ctx, &r.rt()?, &r.p("id"), &r.meta)?) }),
        r(M::POST, "/tasks/{id}/trash", 200, S, |r| async move { j(crate::tasks::trash(&r.ctx, &r.rt()?, &r.p("id"), &r.meta)?) }),
        r(M::POST, "/tasks/{id}/restore", 200, S, |r| async move { j(crate::tasks::restore(&r.ctx, &r.rt()?, &r.p("id"), &r.meta)?) }),
        r(M::GET, "/tasks/{id}", 200, S, |r| async move { j(crate::tasks::get(&r.rt()?, &r.p("id"))?) }),
        r(M::DELETE, "/tasks/{id}", 200, S, |r| async move {
            crate::tasks::remove(&r.ctx, &r.rt()?, &r.p("id"), &r.meta).await?;
            ok()
        }),
        r(M::GET, "/tasks/{id}/events", 200, S, |r| async move { j(crate::tasks::events(&r.rt()?, &r.p("id"))?) }),
        r(M::GET, "/tasks/{id}/evidence", 200, S, |r| async move { j(crate::tasks::get(&r.rt()?, &r.p("id"))?.evidence) }),
        r(M::PUT, "/tasks/{id}/notes", 200, S, |r| async move {
            let n = r.s("notes", 0, usize::MAX)?;
            j(crate::tasks::set_notes(&r.ctx, &r.rt()?, &r.p("id"), &n, &r.meta)?)
        }),
        r(M::POST, "/tasks/{id}/launch", 200, S, |r| async move { j(crate::tasks::launch(&r.ctx, &r.rt()?, &r.p("id")).await?) }),
        r(M::POST, "/tasks/{id}/approve", 200, S, |r| async move { j(crate::tasks::approve(&r.ctx, &r.rt()?, &r.p("id"), &r.actor(), &r.meta)?) }),
        r(M::POST, "/tasks/{id}/decline", 200, S, |r| async move {
            let reason = reason(&r)?;
            j(crate::tasks::decline(&r.ctx, &r.rt()?, &r.p("id"), &reason, &r.actor(), &r.meta)?)
        }),
        r(M::POST, "/tasks/{id}/mcp-calls/{callId}/run", 200, S, |r| async move { j(crate::mcp_calls::run(&r.ctx, &r.rt()?, &r.p("id"), &r.p("callId"), &r.actor(), &r.meta)?) }),
        r(M::POST, "/tasks/{id}/mcp-calls/{callId}/decline", 200, S, |r| async move { j(crate::mcp_calls::decline(&r.ctx, &r.rt()?, &r.p("id"), &r.p("callId"), &r.actor(), &r.meta)?) }),
        r(M::POST, "/tasks/{id}/cancel", 200, S, |r| async move { j(crate::tasks::cancel(&r.ctx, &r.rt()?, &r.p("id"), &r.meta)?) }),
        r(M::POST, "/tasks/{id}/recovery", 200, S, |r| async move {
            let a = r.one_of("action", &["resume", "retry-from-checkpoint", "review-changes", "discard-worktree"])?;
            j(crate::tasks::recover(&r.ctx, &r.rt()?, &r.p("id"), &a, &r.meta).await?)
        }),
        r(M::POST, "/tasks/{id}/changes", 200, S, |r| async move {
            let (p, c) = (r.s("path", 1, usize::MAX)?, r.s("content", 0, 2_000_000)?);
            j(crate::changesets::add_to_task(&r.ctx, &r.rt()?, &r.p("id"), &p, &c, &r.meta)?)
        }),
        r(M::POST, "/tasks/{id}/usage", 200, S, |r| async move {
            let (t, c, m) = (r.on("tokens")?.unwrap_or(0.0), r.on("cost")?.unwrap_or(0.0), r.on("minutes")?.unwrap_or(0.0));
            j(crate::tasks::record_usage(&r.ctx, &r.rt()?, &r.p("id"), t, c, m)?)
        }),
        // ── Review ──
        r(M::GET, "/changesets", 200, S, |r| async move { j(crate::changesets::all(&r.rt()?, r.q("taskId").as_deref())) }),
        r(M::GET, "/changesets/{id}", 200, S, |r| async move { j(crate::changesets::get(&r.rt()?, &r.p("id"))?) }),
        r(M::PATCH, "/changesets/{id}/files", 200, S, |r| async move {
            let (p, patch) = (r.s("path", 0, usize::MAX)?, r.s("patch", 0, usize::MAX)?);
            j(crate::changesets::edit_file(&r.ctx, &r.rt()?, &r.p("id"), &p, &patch, &r.meta)?)
        }),
        r(M::GET, "/changesets/{id}/files/content", 200, S, |r| async move {
            let p = r.q_req("path", 0)?;
            j(crate::changesets::file_content(&r.ctx, &r.rt()?, &r.p("id"), &p)?)
        }),
        r(M::POST, "/changesets/{id}/files/content", 200, S, |r| async move {
            let (p, c) = (r.s("path", 1, usize::MAX)?, r.s("content", 0, 2_000_000)?);
            j(crate::changesets::set_file_content(&r.ctx, &r.rt()?, &r.p("id"), &p, &c, &r.meta)?)
        }),
        r(M::POST, "/changesets/{id}/review-file", 200, S, |r| async move {
            let p = r.s("path", 0, usize::MAX)?;
            j(crate::changesets::mark_reviewed(&r.ctx, &r.rt()?, &r.p("id"), &p, &r.meta)?)
        }),
        r(M::POST, "/changesets/{id}/approve", 200, S, |r| async move {
            let step_up = r.ob("stepUp")?.unwrap_or(false);
            let (cs, commit) = crate::changesets::approve(&r.ctx, &r.rt()?, &r.p("id"), &r.actor(), step_up, &r.meta).await?;
            j(json!({ "changeset": cs, "commit": commit }))
        }),
        r(M::POST, "/changesets/{id}/reject", 200, S, |r| async move {
            let reason = reason(&r)?;
            j(crate::changesets::reject(&r.ctx, &r.rt()?, &r.p("id"), &reason, &r.actor(), &r.meta)?)
        }),
    ]
}

/// `{ reason }`, trimmed, required.
fn reason(r: &Req) -> ApiResult<String> {
    let s = r.s("reason", 0, usize::MAX)?.trim().to_string();
    if s.is_empty() {
        return Err(validation("reason: A one-line reason is required"));
    }
    Ok(s)
}

fn platform() -> Vec<RouteDef> {
    vec![
        r(M::GET, "/system/device", 200, U, |r| async move {
            let dir = r.ctx.cfg.ollama_models_dir.clone();
            let device = crate::device::detect_device(&dir).await;
            let installed: Vec<String> = crate::local_models::installed_ollama_models(&dir).into_iter().map(|m| m.name).collect();
            let rec = crate::device::recommend(&device, &installed);
            j(json!({ "device": device, "recommendation": rec }))
        }),
        // Autoscale: how busy the computer is, and how many agent tasks it has room for (Settings → This computer).
        r(M::GET, "/system/load", 200, U, |r| async move { j(crate::autoscale::status(&r.ctx)) }),
        r(M::GET, "/routing/profiles", 200, U, |_r| async move { j(crate::models::profiles()) }),
        // KOY AI Router: the mode, the pool with how much of each model's limit is left, and the model the
        // next chat reply will really use (Settings › Connections › Model keys).
        r(M::GET, "/routing/app-router", 200, U, |r| async move {
            let rt = match &r.meta.project_id {
                Some(p) => r.ctx.projects.get(p).ok(),
                None => None,
            };
            let scope = crate::router::Scope::general();
            let mut v = crate::router::status(&r.ctx, &scope);
            v["chat"] = match &rt {
                Some(rt) => crate::chat::planned_model(&r.ctx, rt),
                None => v["next"].clone(),
            };
            j(v)
        }),
        r(M::GET, "/routing/profiles/{key}/resolve", 200, U, |r| async move {
            let key = r.p("key");
            if !PROFILE_KEYS.contains(&key.as_str()) {
                return Err(validation(format!("key: Invalid option: expected one of {}", PROFILE_KEYS.join("|"))));
            }
            let rt = match &r.meta.project_id {
                Some(p) => Some(r.ctx.projects.get(p)?),
                None => None,
            };
            let role = r.q("role");
            let agent = role.as_ref().zip(rt.as_ref()).and_then(|(k, rt)| crate::agents::find(&r.ctx, Some(rt), k));
            let trust = rt.as_ref().and_then(|rt| crate::trust::get(&r.ctx, rt));
            let traits = crate::routing::TaskTraits {
                goal: r.q("goal"),
                role: agent.as_ref().map(|a| a.key.clone()).or(role),
                role_name: agent.as_ref().map(|a| a.name.clone()),
                scope_paths: r.q("scope").map(|s| s.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect()),
                ..Default::default()
            };
            let base = crate::models::resolve(&r.ctx, &key, trust.as_ref(), &traits);
            j(crate::router::resolution(&r.ctx, &crate::router::Scope { profile: key.clone(), task: traits, trust, ..Default::default() }, base))
        }),
        // ── Providers ──
        r(M::GET, "/providers", 200, U, |r| async move { j(crate::models::list_providers(&r.ctx)) }),
        // the provider types this computer can add (MLX only on macOS on Apple silicon)
        r(M::GET, "/providers/types", 200, U, |_r| async move { j(crate::models::provider_types()) }),
        r(M::POST, "/providers", 201, U, |r| async move {
            let t = r.one_of("type", crate::types::PROVIDER_TYPES)?;
            let req: crate::models::AddProviderRequest = r.de()?;
            crate::secret_slots::refuse_from_app(&r.meta, &format!("provider:{t}"), req.api_key.as_deref())?;
            let p = crate::models::add_provider(&r.ctx, req, &r.meta)?;
            // Discover the models it actually serves right away (local servers especially).
            if !r.ctx.cfg.stub_llm {
                let _ = crate::models::test(&r.ctx, &p.id, &r.meta).await;
            }
            j(crate::models::get_provider(&r.ctx, &p.id)?)
        }),
        r(M::PATCH, "/providers/{id}", 200, U, |r| async move {
            let req: crate::models::UpdateProviderRequest = r.de()?;
            let id = r.p("id");
            crate::secret_slots::refuse_from_app(&r.meta, &format!("provider:{id}"), req.api_key.as_deref())?;
            j(crate::models::update_provider(&r.ctx, &id, req, &r.meta).await?)
        }),
        r(M::PUT, "/secrets/{slot}", 200, U, |r| async move {
            let slot = r.p("slot");
            if slot.chars().count() > 200 {
                return Err(validation("slot: Too big: expected string to have <=200 characters"));
            }
            let value = r.s("value", 0, 8000)?;
            j(crate::secret_slots::set_secret(&r.ctx, &slot, &value, &r.meta).await?)
        }),
        r(M::POST, "/providers/{id}/test", 200, U, |r| async move { j(crate::models::test(&r.ctx, &r.p("id"), &r.meta).await?) }),
        r(M::POST, "/providers/{id}/models", 201, U, |r| async move {
            let id = r.s("id", 1, usize::MAX)?;
            let name = r.os("name", usize::MAX)?;
            j(crate::models::add_model(&r.ctx, &r.p("id"), &id, name.as_deref(), &r.meta)?)
        }),
        // ── Local models ──
        r(M::GET, "/ollama", 200, U, |r| async move { j(crate::ollama::status(&r.ctx).await) }),
        r(M::POST, "/ollama/start", 200, U, |r| async move {
            if !crate::ollama::ensure_running(&r.ctx).await {
                return Err(conflict("OLLAMA_START_FAILED", "Could not start Ollama — see logs/ollama-serve.log in the KOY data folder"));
            }
            j(crate::ollama::status(&r.ctx).await)
        }),
        r(M::POST, "/ollama/pull", 202, U, |r| async move { j(crate::ollama::pull(&r.ctx, &model_name(&r)?, &r.meta)?) }),
        r(M::POST, "/ollama/pull/pause", 200, U, |r| async move { j(crate::ollama::pause(&r.ctx, &model_name(&r)?, &r.meta)?) }),
        r(M::POST, "/ollama/pull/cancel", 200, U, |r| async move { j(crate::ollama::cancel(&r.ctx, &model_name(&r)?, &r.meta)?) }),
        r(M::DELETE, "/ollama/models", 200, U, |r| async move {
            let n = r.q_req("name", 1)?;
            crate::ollama::remove(&r.ctx, &n, &r.meta).await?;
            ok()
        }),
        // ── GitHub ──
        r(M::GET, "/github/auth", 200, U, |r| async move { j(crate::github::status(&r.ctx)) }),
        r(M::POST, "/github/auth/device", 200, U, |r| async move { j(crate::github::start_device_flow(&r.ctx, &r.meta).await?) }),
        r(M::POST, "/github/auth/begin", 200, U, |r| async move {
            let org = r.os("org", usize::MAX)?;
            let new_app = r.ob("newApp")?.unwrap_or(false);
            j(crate::github::begin_sign_in(&r.ctx, &r.meta, org, new_app).await?)
        }),
        r(M::GET, "/github/repos", 200, U, |r| async move { j(crate::github::list_repos(&r.ctx, &r.q("q").unwrap_or_default()).await?) }),
        r(M::POST, "/github/clone", 200, U, |r| async move {
            let full = r.s("fullName", 3, usize::MAX)?;
            let parent = r.s("parentDir", 1, usize::MAX)?;
            let (url, repo) = crate::github::clone_url(&r.ctx, &full).await?;
            let name = crate::util::js_str(&repo["fullName"]).split('/').nth(1).unwrap_or("repo").to_string();
            let token = crate::github::fresh_token(&r.ctx).await;
            j(json!({ "path": crate::git::clone_repo(&url, &parent, &name, token.as_deref()).await? }))
        }),
        r(M::POST, "/github/auth/web", 200, U, |r| async move { j(crate::github::start_web_flow(&r.ctx, &r.meta)?) }),
        r(M::PUT, "/github/oauth-app", 200, U, |r| async move {
            let id = r.os("clientId", usize::MAX)?;
            let secret = r.os("clientSecret", usize::MAX)?;
            if let Some(id) = id {
                let v = if id.trim().is_empty() { Value::Null } else { json!(id.trim()) };
                crate::settings::patch(&r.ctx, &json!({ "githubClientId": v }))?;
            }
            crate::secret_slots::refuse_from_app(&r.meta, "github:oauth-secret", secret.as_deref())?;
            if let Some(s) = secret {
                crate::github::set_client_secret(&r.ctx, &s);
            }
            j(crate::github::status(&r.ctx))
        }),
        r(M::POST, "/github/auth/token", 200, U, |r| async move {
            let t = r.s("token", 10, usize::MAX)?;
            crate::secret_slots::refuse_from_app(&r.meta, "github:token", Some(&t))?;
            j(crate::github::use_token(&r.ctx, &t, &r.meta).await?)
        }),
        // ── Weekly GitHub report ──
        r(M::GET, "/github/report", 200, S, |r| async move {
            let rt = r.rt()?;
            let b = crate::github_report::build_now(&r.ctx, &rt, chrono::Local::now()).await?;
            j(json!({ "report": b.weekly, "html": b.html, "path": b.path.to_string_lossy(), "settings": crate::github_report::status(&rt) }))
        }),
        r(M::GET, "/github/report/settings", 200, S, |r| async move { j(crate::github_report::status(&r.rt()?)) }),
        r(M::PUT, "/github/report/settings", 200, S, |r| async move {
            let rt = r.rt()?;
            let to = r.os("to", 2000)?;
            let schedule = r.os("schedule", 100)?;
            let enabled = r.ob("enabled")?.unwrap_or(false);
            if enabled {
                // Turning on a recurring email is an explicit user choice.
                crate::mail::require_confirm(r.body.get("confirm").unwrap_or(&Value::Null))?;
            }
            j(json!(crate::github_report::set_config(&rt, to.as_deref(), schedule.as_deref(), enabled)?))
        }),
        r(M::POST, "/github/report/send", 200, S, |r| async move {
            let rt = r.rt()?;
            crate::mail::require_confirm(r.body.get("confirm").unwrap_or(&Value::Null))?;
            let to = match r.os("to", 2000)? {
                Some(t) => t,
                None => crate::github_report::config(&rt).map(|c| c.to).filter(|t| !t.is_empty()).ok_or_else(|| validation("to: Who should get the report?"))?,
            };
            if !crate::github_report::valid_recipients(&to) {
                return Err(validation("to: Use email addresses separated by commas"));
            }
            let b = crate::github_report::build_now(&r.ctx, &rt, chrono::Local::now()).await?;
            let sent = crate::github_report::send(&r.ctx, &b, &to, &r.meta).await?;
            j(json!({ "sent": sent, "period": b.weekly.period, "path": b.path.to_string_lossy() }))
        }),
        r(M::DELETE, "/github/auth", 200, U, |r| async move {
            crate::github::sign_out(&r.ctx, &r.meta);
            j(crate::github::status(&r.ctx))
        }),
        r(M::DELETE, "/providers/{id}", 200, U, |r| async move {
            let c = r.confirm_q()?;
            crate::models::remove_provider(&r.ctx, &r.p("id"), c, &r.meta)?;
            ok()
        }),
        r(M::PUT, "/providers/{id}/data-transfer", 200, U, |r| async move {
            let allowed = r.b("allowed")?;
            let confirm = r.ob("confirm")?;
            j(crate::models::set_data_transfer(&r.ctx, &r.p("id"), allowed, confirm, &r.meta)?)
        }),
        // ── Models ──
        r(M::GET, "/models", 200, U, |r| async move { j(crate::models::list_models(&r.ctx)) }),
        r(M::GET, "/models/{id}", 200, U, |r| async move { j(crate::models::detail(&r.ctx, &r.p("id"))?) }),
        r(M::PUT, "/models/{id}/active", 200, U, |r| async move {
            let active = r.b("active")?;
            let confirm = r.ob("confirm")?;
            j(crate::models::set_active(&r.ctx, &r.p("id"), active, confirm, &r.meta)?)
        }),
        r(M::POST, "/models/{id}/policies", 201, U, |r| async move {
            let t = r.s("text", 1, usize::MAX)?;
            j(crate::models::add_policy(&r.ctx, &r.p("id"), &t, &r.meta)?)
        }),
        r(M::PATCH, "/models/{id}/policies/{policyId}", 200, U, |r| async move {
            let text = r.os("text", usize::MAX)?;
            if text.as_deref() == Some("") {
                return Err(validation("text: Too small: expected string to have >=1 characters"));
            }
            let enabled = r.ob("enabled")?;
            j(crate::models::patch_policy(&r.ctx, &r.p("id"), &r.p("policyId"), text, enabled, &r.meta)?)
        }),
        r(M::DELETE, "/models/{id}/policies/{policyId}", 200, U, |r| async move {
            crate::models::remove_policy(&r.ctx, &r.p("id"), &r.p("policyId"), &r.meta)?;
            ok()
        }),
        // ── Connections ──
        r(M::GET, "/apps", 200, U, |r| async move { j(crate::connections::list(&r.ctx)) }),
        // the installed apps' own icons (macOS), key → PNG data URL
        r(M::GET, "/apps/icons", 200, U, |_r| async move { j(crate::appicons::icons().await) }),
        r(M::POST, "/apps/{key}/connect", 200, U, |r| async move {
            let key = r.p("key");
            let granted = r.oarr("grantedPerms")?.ok_or_else(|| validation("grantedPerms: Invalid input: expected array, received undefined"))?;
            let creds = r.record("credentials")?;
            for (k, v) in &creds {
                if crate::connections::is_secret_field(&key, k) {
                    crate::secret_slots::refuse_from_app(&r.meta, &format!("app:{key}:{k}"), Some(v))?;
                }
            }
            j(crate::connections::connect(&r.ctx, &key, granted, creds, &r.meta).await?)
        }),
        r(M::POST, "/apps/{key}/test", 200, U, |r| async move { j(crate::connections::test(&r.ctx, &r.p("key"), &r.meta).await?) }),
        r(M::DELETE, "/apps/{key}", 200, U, |r| async move {
            let key = r.p("key");
            crate::connections::disconnect(&r.ctx, &key, r.confirm_q()?, &r.meta)?;
            if key == "github" {
                crate::github::sign_out(&r.ctx, &r.meta);
            }
            ok()
        }),
        // ── MCP servers (Settings → MCP servers; separate from Connections → App connectors) ──
        r(M::GET, "/mcp", 200, U, |r| async move { j(crate::mcp::list(&r.ctx)) }),
        r(M::POST, "/mcp", 201, U, |r| async move {
            let input: crate::mcp::McpServerInput = r.de()?;
            j(crate::mcp::add(&r.ctx, input, &r.meta).await?)
        }),
        r(M::GET, "/mcp/import", 200, U, |_r| async move { j(crate::mcp::importable()) }),
        r(M::POST, "/mcp/import", 200, U, |r| async move {
            let names = r.oarr("names")?;
            j(crate::mcp::import(&r.ctx, names, &r.meta).await?)
        }),
        r(M::GET, "/mcp/{id}", 200, U, |r| async move { j(crate::mcp::get(&r.ctx, &r.p("id"))?) }),
        r(M::PATCH, "/mcp/{id}", 200, U, |r| async move {
            let input: crate::mcp::McpServerInput = r.de()?;
            j(crate::mcp::update(&r.ctx, &r.p("id"), input, &r.meta).await?)
        }),
        r(M::POST, "/mcp/{id}/test", 200, U, |r| async move { j(crate::mcp::test(&r.ctx, &r.p("id"), &r.meta).await?) }),
        r(M::DELETE, "/mcp/{id}", 200, U, |r| async move {
            crate::mcp::remove(&r.ctx, &r.p("id"), &r.meta)?;
            ok()
        }),
        // ── Claude Code (the user's Claude plan through the claude CLI) ──
        r(M::GET, "/claude-code", 200, U, |r| async move {
            let force = r.q("refresh").is_some_and(|v| v == "1" || v == "true");
            j(crate::claude_code::describe(&r.ctx, force).await)
        }),
        // ── Mail ──
        r(M::GET, "/mail/status", 200, U, |r| async move { j(crate::mail::status(&r.ctx)) }),
        r(M::GET, "/mail/inbox", 200, U, |r| async move {
            let n = r.q_int("limit", 1, 50, Some(10))?.unwrap_or(10) as usize;
            j(crate::mail::inbox(&r.ctx, n).await?)
        }),
        r(M::GET, "/mail/message", 200, U, |r| async move { j(crate::mail::read(&r.ctx, &r.q_req("id", 1)?).await?) }),
        r(M::POST, "/mail/send", 200, U, |r| async move {
            let to = r.s("to", 3, usize::MAX)?;
            if !crate::re!(r"^[^\s@,;]+@[^\s@,;]+\.[^\s@,;]+(\s*[,;]\s*[^\s@,;]+@[^\s@,;]+\.[^\s@,;]+)*$").is_match(&to) {
                return Err(validation("to: Use email addresses separated by commas"));
            }
            let subject = r.s("subject", 1, 300)?;
            let body = r.s("body", 0, 100_000)?;
            crate::mail::require_confirm(r.body.get("confirm").unwrap_or(&Value::Null))?;
            j(crate::mail::send(&r.ctx, &to, &subject, &body, &r.meta).await?)
        }),
        // ── Chat ──
        r(M::GET, "/chat/sessions", 200, S, |r| async move { j(crate::chat::open(&r.ctx, &r.rt()?)) }),
        r(M::POST, "/chat/sessions", 201, S, |r| async move {
            let m = r.os("modelId", usize::MAX)?;
            j(crate::chat::create(&r.ctx, &r.rt()?, m.as_deref())?)
        }),
        r(M::PATCH, "/chat/sessions/{id}", 200, S, |r| async move {
            let m = r.s("modelId", 1, usize::MAX)?;
            j(crate::chat::set_model(&r.ctx, &r.rt()?, &r.p("id"), &m)?)
        }),
        r(M::GET, "/chat/sessions/{id}", 200, S, |r| async move { j(crate::chat::get(&r.rt()?, &r.p("id"))?) }),
        r(M::POST, "/chat/sessions/{id}/close", 200, S, |r| async move { j(crate::chat::close(&r.ctx, &r.rt()?, &r.p("id"))?) }),
        r(M::POST, "/chat/sessions/{id}/reopen", 200, S, |r| async move { j(crate::chat::reopen(&r.rt()?, &r.p("id"))?) }),
        r(M::POST, "/chat/sessions/{id}/messages", 200, S, |r| async move {
            let active = r.ns("activeFile", usize::MAX)?.flatten();
            let open = r.oarr("openFiles")?.unwrap_or_default();
            if open.len() > 50 {
                return Err(validation("openFiles: Too big: expected array to have <=50 items"));
            }
            // "Try again": the message Afliz AI Router didn't answer goes again, as it was
            if let Some(mid) = r.os("retry", 200)? {
                return j(crate::chat::retry(&r.ctx, &r.rt()?, &r.p("id"), &mid, &r.meta, None, active, open).await?);
            }
            let files = crate::chat_files::parse(&r.body)?;
            let text = r.s("text", if files.is_empty() { 1 } else { 0 }, usize::MAX)?;
            j(crate::chat::send(&r.ctx, &r.rt()?, &r.p("id"), &text, &r.meta, None, active, open, files).await?)
        }),
        r(M::POST, "/chat/sessions/{id}/run", 200, S, |r| async move {
            let c = r.s("command", 1, 2000)?;
            let always = r.ob("always")?.unwrap_or(false);
            j(crate::chat::run_confirmed(&r.ctx, &r.rt()?, &r.p("id"), &c, &r.meta, always).await?)
        }),
        r(M::GET, "/chat/history", 200, S, |r| async move { j(crate::chat::history(&r.rt()?, r.q("q").as_deref())) }),
        // ── Agent memory: counts only ──
        r(M::GET, "/memory", 200, U, |r| async move { j(crate::memory::status(&r.ctx)) }),
        r(M::POST, "/memory/forget", 200, U, |r| async move {
            crate::memory::forget_all(&r.ctx);
            ok()
        }),
        // ── Terminals ──
        r(M::GET, "/terminals", 200, U, |r| async move { j(r.ctx.terminals.list()) }),
        r(M::POST, "/terminals", 200, U, |r| async move {
            let title = r.os("title", 40)?;
            let int = |k: &str| -> ApiResult<Option<u32>> {
                match r.on(k)? {
                    Some(n) if n.fract() != 0.0 => Err(validation(format!("{k}: Invalid input: expected int, received number"))),
                    Some(n) => Ok(Some(n.max(0.0) as u32)),
                    None => Ok(None),
                }
            };
            let (cols, rows) = (int("cols")?, int("rows")?);
            let cwd = match &r.meta.project_id {
                Some(p) => Some(r.ctx.projects.get(p)?.root_str()),
                None => None,
            };
            j(r.ctx.terminals.create(cwd, title, cols, rows)?)
        }),
        r(M::POST, "/terminals/{id}/input", 200, U, |r| async move {
            let d = r.s("data", 0, 100_000)?;
            r.ctx.terminals.write(&r.p("id"), &d)?;
            ok()
        }),
        r(M::PATCH, "/terminals/{id}", 200, U, |r| async move {
            let t = r.s("title", 1, 40)?;
            r.ctx.terminals.rename(&r.p("id"), &t)?;
            ok()
        }),
        r(M::DELETE, "/terminals/{id}", 200, U, |r| async move {
            r.ctx.terminals.close(&r.p("id"))?;
            ok()
        }),
        // ── Account ──
        r(M::GET, "/router/status", 200, U, |r| async move { j(crate::account::router_status(&r.ctx).await) }),
        // Connections: Afliz AI Router as your AI, or not ({ "use": bool }); and the one-time notice, closed
        r(M::POST, "/router/choice", 200, U, |r| async move {
            let on = r.body["use"].as_bool().ok_or_else(|| crate::errors::validation("use: Invalid input: expected boolean"))?;
            j(crate::account::set_router_choice(&r.ctx, on).await)
        }),
        r(M::POST, "/router/notice-dismissed", 200, U, |r| async move {
            crate::account::dismiss_router_notice(&r.ctx);
            ok()
        }),
        // ── Robotics (KOY Pro) ──
        r(M::GET, "/robotics", 200, S, |r| async move {
            crate::account::require(&r.ctx, "robotics")?;
            j(crate::robotics::status(&r.rt()?.root()))
        }),
        r(M::PUT, "/robotics/robots/{id}", 200, S, |r| async move {
            crate::account::require(&r.ctx, "robotics")?;
            j(crate::robotics::save(&r.rt()?.root(), &r.p("id"), &r.body["robot"], r.body["bom"].as_str())?)
        }),
        r(M::GET, "/account", 200, U, |r| async move { j(crate::account::status(&r.ctx)) }),
        r(M::POST, "/account/sign-in", 200, U, |r| async move { j(crate::account::start_sign_in(&r.ctx).await?) }),
        r(M::POST, "/account/sign-out", 200, U, |r| async move { j(crate::account::sign_out(&r.ctx)) }),
        r(M::POST, "/account/license", 200, U, |r| async move {
            let l = r.s("license", 20, 4000)?;
            j(crate::account::install_license(&r.ctx, &l)?)
        }),
        r(M::POST, "/account/refresh", 200, U, |r| async move { j(crate::account::refresh(&r.ctx).await) }),
        r(M::POST, "/account/portal-link", 200, U, |r| async move { j(crate::account::portal_link(&r.ctx)) }),
        r(M::GET, "/account/plans", 200, U, |r| async move {
            let mut p = crate::account::plans(&r.ctx).await;
            let (up, manage) = crate::account::urls(&r.ctx);
            p["upgradeUrl"] = json!(up);
            p["manageUrl"] = json!(manage);
            p["features"] = json!(crate::account::PRO_FEATURES.iter().map(|k| json!({ "key": k, "text": crate::account::feature_text(k) })).collect::<Vec<_>>());
            j(p)
        }),
        // ── The desk (Afliz only): the KOY products board and reviewed pull requests; KOY Agents connects to it ──
        r(M::GET, "/desk", 200, U, |r| async move {
            let since = r.q("since").and_then(|s| s.parse::<i64>().ok());
            j(crate::desk::view(&r.ctx, since).await?)
        }),
        r(M::POST, "/desk/items/{id}/decide", 200, U, |r| async move {
            let d = r.s("decision", 1, 10)?;
            let by = r.os("by", 20)?.unwrap_or_else(|| "app".into());
            j(crate::desk::decide(&r.ctx, &r.p("id"), &d, &by).await?)
        }),
        r(M::POST, "/desk/prs/decide", 200, U, |r| async move {
            let repo = r.s("repo", 3, 100)?;
            let n = r.body["number"].as_i64().ok_or_else(|| validation("number: expected a pull request number"))?;
            let sha = r.os("sha", 64)?.unwrap_or_default();
            let choice = r.s("choice", 1, 10)?;
            let by = r.os("by", 20)?.unwrap_or_else(|| "app".into());
            j(crate::desk::pr_decide(&r.ctx, &repo, n, &sha, &choice, &by).await?)
        }),
        r(M::POST, "/desk/auto-approve/run", 200, U, |r| async move { j(json!({ "events": crate::desk::auto_pass(&r.ctx).await? })) }),
        r(M::PUT, "/desk/settings", 200, U, |r| async move {
            let on = r.body["autoApprove"].as_bool().ok_or_else(|| validation("autoApprove: expected true or false"))?;
            j(crate::desk::set_auto_approve(&r.ctx, on)?)
        }),
        r(M::POST, "/desk/pair", 200, U, |r| async move {
            let n = r.s("name", 1, 40)?;
            j(crate::desk::pair_request(&r.ctx, &n)?)
        }),
        r(M::GET, "/desk/pair/{id}", 200, U, |r| async move { j(crate::desk::pair_status(&r.p("id"), &r.q("secret").unwrap_or_default())) }),
        r(M::GET, "/desk/hello", 200, U, |r| async move { j(crate::desk::hello(&r.ctx, &r.q("client").unwrap_or_default(), &r.q("nonce").unwrap_or_default())?) }),
        r(M::GET, "/desk/pairs", 200, U, |r| async move { j(crate::desk::pair_list(&r.ctx)) }),
        r(M::POST, "/desk/pairs/{id}/answer", 200, U, |r| async move {
            let allow = r.body["allow"].as_bool().ok_or_else(|| validation("allow: expected true or false"))?;
            j(crate::desk::pair_answer(&r.ctx, &r.p("id"), allow)?)
        }),
        r(M::GET, "/desk/clients", 200, U, |r| async move { j(crate::desk::clients(&r.ctx)) }),
        r(M::DELETE, "/desk/clients/{id}", 200, U, |r| async move {
            let id = r.p("id");
            if !crate::desk::revoke(&r.ctx, &id) {
                return Err(not_found("Connected app", &id));
            }
            ok()
        }),
        r(M::GET, "/account/tokens", 200, U, |r| async move { j(crate::account::list_tokens(&r.ctx)) }),
        r(M::POST, "/account/tokens", 200, U, |r| async move {
            let n = r.s("name", 1, 60)?;
            j(crate::account::create_token(&r.ctx, &n)?)
        }),
        r(M::DELETE, "/account/tokens/{id}", 200, U, |r| async move {
            let id = r.p("id");
            if !crate::account::revoke_token(&r.ctx, &id) {
                return Err(not_found("Access token", &id));
            }
            ok()
        }),
        // ── Usage analytics (with consent): to GA4 for everyone; kept on this device only on Afliz's own computers ──
        r(M::POST, "/analytics/events", 200, U, |r| async move {
            let events = r.body.get("events").and_then(|e| e.as_array()).ok_or_else(|| validation("events: Invalid input: expected array, received undefined"))?;
            if events.len() > 200 {
                return Err(validation("events: Too big: expected array to have <=200 items"));
            }
            let raw: Vec<crate::analytics::RawEvent> = serde_json::from_value(Value::Array(events.clone())).map_err(|e| validation(format!("events: {e}")))?;
            j(crate::analytics::add(&r.ctx, raw, r.ctx.signature.has("analytics")))
        }),
        r(M::GET, "/analytics/events", 200, U, |r| async move {
            analytics_cli(&r)?;
            let n = r.q_int("limit", 1, 20_000, Some(20_000))?.unwrap_or(20_000) as usize;
            j(r.ctx.analytics.list(n))
        }),
        r(M::DELETE, "/analytics/events", 200, U, |r| async move {
            analytics_cli(&r)?;
            j(r.ctx.analytics.clear())
        }),
        r(M::GET, "/analytics/summary", 200, U, |r| async move {
            analytics_cli(&r)?;
            let mut s = r.ctx.analytics.summary(&r.ctx.analytics.list(20_000));
            s["enabled"] = json!(crate::analytics::enabled(&r.ctx));
            s["ga"] = crate::analytics::ga_status(&r.ctx);
            j(s)
        }),
        r(M::GET, "/analytics/insights", 200, U, |r| async move {
            analytics_cli(&r)?;
            j(r.ctx.analytics.insights())
        }),
        r(M::POST, "/analytics/insights", 200, U, |r| async move {
            analytics_cli(&r)?;
            let t = r.s("text", 3, 2000)?;
            j(r.ctx.analytics.add_insight(&t, "you"))
        }),
        r(M::PUT, "/analytics/insights/{id}", 200, U, |r| async move {
            analytics_cli(&r)?;
            let t = r.s("text", 3, 2000)?;
            let id = r.p("id");
            j(r.ctx.analytics.update_insight(&id, &t).ok_or_else(|| not_found("Insight", &id))?)
        }),
        r(M::DELETE, "/analytics/insights/{id}", 200, U, |r| async move {
            analytics_cli(&r)?;
            let id = r.p("id");
            if !r.ctx.analytics.delete_insight(&id) {
                return Err(not_found("Insight", &id));
            }
            ok()
        }),
        r(M::PUT, "/analytics/ga", 200, U, |r| async move {
            analytics_signed(&r)?;
            let mid = r.ns("measurementId", usize::MAX)?;
            if let Some(Some(m)) = &mid {
                if !crate::re!(r"^G-[A-Z0-9]{4,20}$").is_match(m) {
                    return Err(validation("measurementId: Invalid string: must match pattern /^G-[A-Z0-9]{4,20}$/"));
                }
            }
            let secret = r.ns("apiSecret", 200)?;
            if let Some(Some(s)) = &secret {
                if s.chars().count() < 8 {
                    return Err(validation("apiSecret: Too small: expected string to have >=8 characters"));
                }
            }
            crate::secret_slots::refuse_from_app(&r.meta, "analytics:ga-secret", secret.clone().flatten().as_deref())?;
            if let Some(m) = mid {
                crate::settings::patch(&r.ctx, &json!({ "gaMeasurementId": m }))?;
            }
            if let Some(s) = secret {
                crate::analytics::set_ga_secret(&r.ctx, s.as_deref());
            }
            j(crate::analytics::ga_status(&r.ctx))
        }),
        r(M::POST, "/analytics/ga/test", 200, U, |r| async move {
            analytics_signed(&r)?;
            j(crate::analytics::test(&r.ctx).await)
        }),
        r(M::POST, "/feedback", 200, U, |r| async move {
            let t = r.s("text", 3, 4000)?;
            let locale = r.body["locale"].as_str().filter(|l| l.len() <= 16).map(str::to_string);
            let root = r.ctx.projects.all().last().map(|p| p.root_str());
            j(crate::feedback::submit(&r.ctx, &t, locale.as_deref(), root.as_deref()).await?)
        }),
        // ── Jira ──
        r(M::GET, "/jira", 200, U, |r| async move { j(crate::jira::status(&r.ctx)) }),
        r(M::PUT, "/jira/client-secret", 200, U, |r| async move {
            let s = r.s("clientSecret", 10, usize::MAX)?;
            crate::secret_slots::refuse_from_app(&r.meta, "jira:client-secret", Some(&s))?;
            crate::jira::set_client_secret(&r.ctx, &s);
            ok()
        }),
        r(M::POST, "/jira/sign-in", 200, U, |r| async move { j(crate::jira::begin_sign_in(&r.ctx).await?) }),
        r(M::POST, "/jira/sign-out", 200, U, |r| async move {
            crate::jira::sign_out(&r.ctx);
            ok()
        }),
        r(M::PATCH, "/jira", 200, U, |r| async move {
            let jql = r.ns("jql", 2000)?;
            let site = r.os("siteId", usize::MAX)?;
            j(crate::jira::set_options(&r.ctx, jql, site)?)
        }),
        r(M::POST, "/jira/pull", 200, S, |r| async move {
            let rt = r.rt()?;
            let out = crate::jira::pull(&r.ctx, &rt).await?;
            let ids: Vec<String> = rt.store.read(|d| d.jira_links.as_ref().map(|l| l.keys().cloned().collect()).unwrap_or_default());
            for id in ids {
                crate::jira::sync_task(&r.ctx, &rt, &id).await;
            }
            j(out)
        }),
        r(M::POST, "/issues/check", 200, U, |r| async move { j(crate::issues::check(&r.ctx).await) }),
        // ── Settings ──
        r(M::GET, "/settings", 200, U, |r| async move { j(crate::settings::get(&r.ctx)) }),
        // the cost meter: agent tasks' model calls this session and this month, in USD and VND (approximate)
        r(M::GET, "/usage/cost", 200, U, |r| async move { j(crate::cost::summary(&r.ctx)) }),
        r(M::PATCH, "/settings", 200, U, |r| async move { j(crate::settings::patch(&r.ctx, &r.body)?) }),
        r(M::GET, "/notifications", 200, U, |r| async move { j(crate::settings::list(&r.ctx)) }),
        r(M::POST, "/notifications/read-all", 200, U, |r| async move {
            crate::settings::read_all(&r.ctx);
            ok()
        }),
    ]
}

fn model_name(r: &Req) -> ApiResult<String> {
    let n = r.s("name", 1, usize::MAX)?;
    if !crate::re!(r"^[\w./:-]+$").is_match(&n) {
        return Err(validation("name: Invalid model name"));
    }
    Ok(n)
}
