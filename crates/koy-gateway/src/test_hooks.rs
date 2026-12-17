//! Test hooks — the API tests' way into the gateway's internals, compiled only into sandbox-capable builds and switched
//! on only with KOY_TEST_HOOKS=1 (`/api/v1/__test/…`, still behind the bearer token). Release builds have none of it.
//!
//!   KOY_TEST_MODEL_HOOK=<url>   every model call (run, complete, completeAuto) is offered to the test first: it
//!                               answers `{ "passthrough": true }` or the result (`{ "error": … }` for a failure)

use crate::events::EventMeta;
use parking_lot::Mutex;
use serde_json::{json, Value};

pub fn enabled() -> bool {
    cfg!(feature = "sandbox") && std::env::var("KOY_TEST_HOOKS").as_deref() == Ok("1")
}

/// The test's answer for a model call, if it gives one.
pub async fn model_hook(f: &str, mut payload: Value) -> Option<Result<Value, String>> {
    if !cfg!(feature = "sandbox") {
        return None;
    }
    let url = std::env::var("KOY_TEST_MODEL_HOOK").ok().filter(|u| !u.is_empty())?;
    payload["fn"] = json!(f);
    let r = crate::llm::HTTP.post(url).json(&payload).send().await.ok()?;
    let v: Value = r.json().await.ok()?;
    if v["passthrough"] == true {
        return None;
    }
    if let Some(e) = v["error"].as_str() {
        return Some(Err(e.to_string()));
    }
    Some(Ok(v))
}

/// Auto's candidates as the test narrowed them (PUT /__test/auto-candidates).
static AUTO_IDS: Mutex<Option<Vec<String>>> = Mutex::new(None);
pub fn filter_candidates(list: &mut Vec<crate::types::Model>) {
    if let Some(ids) = AUTO_IDS.lock().as_ref() {
        list.retain(|m| ids.contains(&m.id));
    }
}

/// Set `value` at `path` (keys, indexes, or `{ "id": … }` to pick an array element by id).
pub fn set_path(root: &mut Value, path: &[Value], value: Value) -> bool {
    let Some((last, init)) = path.split_last() else {
        *root = value;
        return true;
    };
    let mut cur = root;
    for p in init {
        let next = match p {
            Value::String(k) => {
                if cur.get(k.as_str()).is_none_or(|v| v.is_null()) {
                    cur[k.as_str()] = json!({});
                }
                cur.get_mut(k.as_str())
            }
            Value::Number(n) => cur.get_mut(n.as_u64().unwrap_or(0) as usize),
            Value::Object(o) => {
                let id = o.get("id").cloned();
                cur.as_array_mut().and_then(|a| a.iter_mut().find(|x| x.get("id") == id.as_ref()))
            }
            _ => None,
        };
        let Some(n) = next else { return false };
        cur = n;
    }
    match last {
        Value::String(k) => cur[k.as_str()] = value,
        Value::Number(n) => match cur.get_mut(n.as_u64().unwrap_or(0) as usize) {
            Some(x) => *x = value,
            None => return false,
        },
        _ => return false,
    }
    true
}

pub mod routes {
    use super::*;
    use crate::errors::{bad_request, not_found, ApiResult};
    use crate::http::req::{j, Req};
    use crate::http::RouteDef;
    use axum::http::Method as M;
    use std::future::Future;
    use std::sync::Arc;

    fn r<F, Fut>(method: M, path: &'static str, scoped: bool, f: F) -> RouteDef
    where
        F: Fn(Req) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ApiResult<Value>> + Send + 'static,
    {
        RouteDef { method, path, status: 200, scoped, handler: Arc::new(move |req| Box::pin(f(req))) }
    }
    fn input(r: &Req) -> ApiResult<crate::llm::CompletionInput> {
        serde_json::from_value(r.body["input"].clone()).map_err(|e| bad_request("BAD_INPUT", e.to_string()))
    }
    fn path_of(r: &Req) -> Vec<Value> {
        r.body["path"].as_array().cloned().unwrap_or_default()
    }

    pub fn all() -> Vec<RouteDef> {
        vec![
            // ── secrets and stored state ──
            r(M::GET, "/__test/secrets/{id}", false, |r| async move { j(json!({ "value": r.ctx.secrets.get(&r.p("id")) })) }),
            r(M::PUT, "/__test/secrets/{id}", false, |r| async move {
                match r.body["value"].as_str() {
                    Some(v) => r.ctx.secrets.set(&r.p("id"), v).map_err(|e| crate::errors::internal(e.to_string()))?,
                    None => r.ctx.secrets.delete(&r.p("id")),
                }
                j(json!({ "ok": true }))
            }),
            r(M::GET, "/__test/global", false, |r| async move { j(r.ctx.global.read(|g| g.clone())) }),
            r(M::PATCH, "/__test/global", false, |r| async move {
                let mut v = serde_json::to_value(r.ctx.global.read(|g| g.clone())).unwrap();
                if !set_path(&mut v, &path_of(&r), r.body["value"].clone()) {
                    return Err(bad_request("BAD_PATH", "no such path"));
                }
                let g: crate::types::GlobalData = serde_json::from_value(v).map_err(|e| bad_request("BAD_VALUE", e.to_string()))?;
                r.ctx.global.write(|x| *x = g);
                j(json!({ "ok": true }))
            }),
            r(M::GET, "/__test/project", true, |r| async move { j(r.rt()?.store.read(|d| d.clone())) }),
            r(M::PATCH, "/__test/project", true, |r| async move {
                let rt = r.rt()?;
                let mut v = serde_json::to_value(rt.store.read(|d| d.clone())).unwrap();
                if !set_path(&mut v, &path_of(&r), r.body["value"].clone()) {
                    return Err(bad_request("BAD_PATH", "no such path"));
                }
                let d: crate::types::ProjectData = serde_json::from_value(v).map_err(|e| bad_request("BAD_VALUE", e.to_string()))?;
                rt.store.write(|x| *x = d);
                j(json!({ "ok": true }))
            }),
            // ── services, called directly ──
            r(M::POST, "/__test/tasks/{id}/fail", true, |r| async move {
                crate::tasks::fail_task(&r.ctx, &r.rt()?, &r.p("id"), r.body["why"].as_str().unwrap_or("failed"));
                j(json!({ "ok": true }))
            }),
            r(M::POST, "/__test/tasks/housekeeping", true, |r| async move {
                let now = r.body["now"].as_i64().unwrap_or_else(crate::util::now_ms);
                j(crate::tasks::housekeeping(&r.ctx, &r.rt()?, now))
            }),
            r(M::POST, "/__test/pipelines/tick", true, |r| async move {
                crate::pipelines::tick(&r.ctx, &r.rt()?);
                j(json!({ "ok": true }))
            }),
            r(M::GET, "/__test/loops/schedules", true, |r| async move {
                let s: Vec<Value> = crate::loops::schedules(&r.rt()?).into_iter().map(|s| json!({ "loop": s.loop_key, "schedule": s.schedule, "options": s.options })).collect();
                j(s)
            }),
            r(M::POST, "/__test/loops/tick", true, |r| async move {
                let now = r.body["now"].as_i64().unwrap_or_else(crate::util::now_ms);
                let at = chrono::DateTime::from_timestamp_millis(now).unwrap_or_default().with_timezone(&chrono::Local);
                j(crate::loops::tick(&r.ctx, &r.rt()?, at).await)
            }),
            r(M::GET, "/__test/monitor/incidents/{id}", true, |r| async move { j(crate::monitor::incident(&r.rt()?, &r.p("id"))) }),
            r(M::POST, "/__test/monitor/sweep", true, |r| async move {
                let at = r.body["at"].as_i64().unwrap_or_else(crate::util::now_ms);
                j(crate::monitor::sweep(&r.ctx, &r.rt()?, at))
            }),
            // A fake load for autoscale (null: read the computer again), then one step of the scaler.
            r(M::POST, "/__test/autoscale", false, |r| async move {
                let load = r.body["cpu"].as_f64().map(|cpu| crate::autoscale::Load { cpu, free_mem: r.body["freeMem"].as_f64().unwrap_or(0.5) });
                if r.body.get("cpu").is_some() || r.body.get("reset").is_some() {
                    crate::autoscale::set_fake(load, r.body["reset"] == true);
                }
                j(if r.body["step"] == true { crate::autoscale::step(&r.ctx) } else { crate::autoscale::status(&r.ctx) })
            }),
            r(M::POST, "/__test/emit", false, |r| async move {
                let meta = EventMeta { project_id: r.body["projectId"].as_str().map(str::to_string), ..Default::default() };
                r.ctx.bus.emit(r.body["type"].as_str().unwrap_or(""), r.body["payload"].clone(), &meta);
                j(json!({ "ok": true }))
            }),
            r(M::POST, "/__test/runner/system", true, |r| async move {
                let t: crate::types::Task = serde_json::from_value(r.body["task"].clone()).map_err(|e| bad_request("BAD_TASK", e.to_string()))?;
                j(json!({ "system": crate::runner::system(&r.ctx, &r.rt()?, &t) }))
            }),
            r(M::POST, "/__test/changesets", true, |r| async move {
                let files: Vec<(String, String)> = r.body["files"].as_array().map(|a| a.iter().map(|f| (crate::util::js_str(&f["path"]), crate::util::js_str(&f["patch"]))).collect()).unwrap_or_default();
                j(crate::changesets::create(&r.ctx, &r.rt()?, r.body["taskId"].as_str().unwrap_or(""), files, r.body["baseRevision"].as_str().map(str::to_string)))
            }),
            r(M::POST, "/__test/issues/close-verified", false, |r| async move { j(crate::issues::close_verified(&r.ctx).await) }),
            r(M::POST, "/__test/aiops/watch", true, |r| async move {
                let o = crate::aiops::WatchOpts {
                    r#ref: None,
                    sha: r.body["sha"].as_str().map(str::to_string),
                    label: r.body["label"].as_str().map(str::to_string),
                    timeout_min: None,
                    session_id: None,
                    parent_id: None,
                };
                j(crate::aiops::watch(&r.ctx, &r.rt()?, o, &r.meta).await?)
            }),
            r(M::POST, "/__test/analytics/drain", false, |r| async move {
                let (summary, deleted) = r.ctx.analytics.drain();
                j(json!({ "deleted": deleted, "summary": summary }))
            }),
            r(M::POST, "/__test/analytics/flush", false, |r| async move { j(json!({ "sent": crate::analytics::flush(&r.ctx).await.ok() })) }),
            r(M::POST, "/__test/github/fresh-token", false, |r| async move { j(json!({ "token": crate::github::fresh_token(&r.ctx).await })) }),
            r(M::GET, "/__test/terminals/env", false, |r| async move { j(r.ctx.terminals.env().into_iter().collect::<std::collections::BTreeMap<_, _>>()) }),
            r(M::POST, "/__test/git/reset-creds", true, |r| async move {
                *r.rt()?.git_creds.lock() = None;
                j(json!({ "ok": true }))
            }),
            r(M::POST, "/__test/logs", true, |r| async move { j(json!({ "text": crate::logs::collect_logs(&r.ctx, &r.rt()?, r.body["filter"].as_str()).await })) }),
            // ── models: the originals a test's fake can call, and Auto's candidates ──
            r(M::POST, "/__test/models/run", false, |r| async move {
                let i = input(&r)?;
                j(crate::models::run_unhooked(&r.ctx, r.body["id"].as_str().unwrap_or(""), &i, &r.meta).await.map_err(crate::errors::HttpError::from)?)
            }),
            r(M::POST, "/__test/models/complete", false, |r| async move {
                let i = input(&r)?;
                j(crate::models::complete_unhooked(&r.ctx, r.body["id"].as_str().unwrap_or(""), &i, &r.meta).await.map_err(crate::errors::HttpError::from)?)
            }),
            r(M::POST, "/__test/models/completeAuto", false, |r| async move {
                let i = input(&r)?;
                j(crate::models::complete_auto_unhooked(&r.ctx, &i, &r.meta).await.map_err(crate::errors::HttpError::from)?)
            }),
            r(M::GET, "/__test/models/autoCandidates", false, |r| async move {
                let saved = AUTO_IDS.lock().take();
                let all = crate::models::auto_candidates(&r.ctx);
                *AUTO_IDS.lock() = saved;
                j(all)
            }),
            r(M::PUT, "/__test/auto-candidates", false, |r| async move {
                *AUTO_IDS.lock() = r.body["ids"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect());
                j(json!({ "ok": true }))
            }),
            r(M::POST, "/__test/llm/complete", false, |r| async move {
                let id = r.body["providerId"].as_str().unwrap_or("").to_string();
                let p = crate::models::provider_rec(&r.ctx, &id).ok_or_else(|| not_found("Provider", &id))?;
                let key = r.ctx.secrets.get(&format!("provider:{id}"));
                let i = input(&r)?;
                let c = crate::llm::complete_with(&p, key.as_deref(), r.body["remoteId"].as_str().unwrap_or(""), &i).await.map_err(|e| bad_request("PROVIDER_ERROR", e.message))?;
                j(c)
            }),
            r(M::GET, "/__test/projects", false, |r| async move { j(r.ctx.projects.all().iter().map(|p| json!({ "id": p.id, "root": p.root_str() })).collect::<Vec<_>>()) }),
            r(M::GET, "/__test/projects/{id}", false, |r| async move {
                let rt = r.ctx.projects.get(&r.p("id")).map_err(|_| not_found("Project", &r.p("id")))?;
                j(json!({ "id": rt.id, "root": rt.root_str() }))
            }),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sets_paths() {
        let mut v = json!({ "tasks": [{ "id": "t-1", "status": "draft" }] });
        assert!(set_path(&mut v, &[json!("tasks"), json!({ "id": "t-1" }), json!("status")], json!("running")));
        assert_eq!(v["tasks"][0]["status"], "running");
        assert!(set_path(&mut v, &[json!("a"), json!("b")], json!(1)));
        assert_eq!(v["a"]["b"], 1);
    }
}
