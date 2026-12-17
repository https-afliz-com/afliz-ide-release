//! Jira through Atlassian's OAuth 2.0 (3LO): "Connect Jira" opens Atlassian's consent page in the browser; the callback
//! lands on a local port KOY listens on only while signing in. Tickets (a JQL query) become draft tasks in the open
//! project, and their status stays in step both ways. Tokens and the client secret stay in the secret store.

use crate::context::Ctx;
use crate::errors::{bad_request, conflict, ApiResult};
use crate::events::{on_events, EventMeta};
use crate::project::Rt;
use crate::redact::{redact_secrets, register_secret};
use crate::types::{JiraData, JiraLink};
use crate::util::{enc, js_str, now_ms, take};
use parking_lot::Mutex;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

pub const JIRA_CALLBACK_PATH: &str = "/oauth/jira/callback";
const SCOPES: &str = "read:jira-work write:jira-work read:jira-user read:me offline_access";
const DEFAULT_JQL: &str = "assignee = currentUser() AND statusCategory != Done ORDER BY updated DESC";
const SECRET_CLIENT: &str = "jira:clientSecret";
const SECRET_REFRESH: &str = "jira:refreshToken";

#[derive(Default)]
pub struct JiraState {
    access: Mutex<Option<(String, i64)>>,
    pending: Mutex<HashMap<String, (String, i64)>>,
    listener: Mutex<Option<CancellationToken>>,
    syncing: Mutex<std::collections::HashSet<String>>,
    started: Mutex<bool>,
}

pub struct JiraIssue {
    pub key: String,
    pub url: String,
    pub summary: String,
    pub description: String,
    pub category: String,
    pub status: String,
    pub kind: String,
}

/// Atlassian Document Format → plain text (paragraphs, lists, code), enough for a task's context.
pub fn adf_text(node: &Value) -> String {
    match node {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        _ => {
            let t = node["type"].as_str().unwrap_or("");
            if t == "text" {
                return js_str(&node["text"]);
            }
            if t == "hardBreak" {
                return "\n".into();
            }
            let inner: String = node["content"].as_array().map(|a| a.iter().map(adf_text).collect()).unwrap_or_default();
            match t {
                "listItem" => format!("- {}\n", inner.trim()),
                "codeBlock" => format!("```\n{inner}\n```\n\n"),
                "paragraph" | "heading" | "blockquote" => format!("{inner}\n\n"),
                _ => inner,
            }
        }
    }
}
/// Plain text → a minimal ADF document (for comments).
fn adf(text: &str) -> Value {
    let paras: Vec<Value> = crate::re!(r"\n{2,}").split(text).map(|p| json!({ "type": "paragraph", "content": [{ "type": "text", "text": p }] })).collect();
    json!({ "type": "doc", "version": 1, "content": paras })
}

/// Which Jira status category a KOY task status means (None: don't move the ticket).
pub fn category_for(status: &str) -> Option<&'static str> {
    match status {
        "queued" | "running" | "awaiting-approval" | "paused" | "recovery-required" => Some("indeterminate"),
        "done" => Some("done"),
        _ => None,
    }
}

fn data(ctx: &Ctx) -> JiraData {
    ctx.global.read(|g| g.jira.clone().unwrap_or_default())
}
fn set_data(ctx: &Ctx, f: impl FnOnce(&mut JiraData)) {
    ctx.global.write(|g| f(g.jira.get_or_insert_with(Default::default)));
}
fn client_id(ctx: &Ctx) -> Option<String> {
    ctx.global.read(|g| g.settings.jira_client_id()).or_else(|| std::env::var("KOY_JIRA_CLIENT_ID").ok())
}
fn client_secret(ctx: &Ctx) -> Option<String> {
    std::env::var("KOY_JIRA_CLIENT_SECRET").ok().filter(|s| !s.is_empty()).or_else(|| ctx.secrets.get(SECRET_CLIENT))
}
pub fn set_client_secret(ctx: &Ctx, secret: &str) {
    if !secret.trim().is_empty() {
        let _ = ctx.secrets.set(SECRET_CLIENT, secret.trim());
        register_secret(secret.trim());
    }
}
pub fn connected(ctx: &Ctx) -> bool {
    ctx.secrets.get(SECRET_REFRESH).is_some() && data(ctx).site.is_some()
}
fn redirect_uri(ctx: &Ctx, port: u16) -> String {
    let _ = ctx;
    format!("http://localhost:{port}{JIRA_CALLBACK_PATH}")
}

pub fn status(ctx: &Ctx) -> Value {
    let d = data(ctx);
    json!({ "connected": connected(ctx), "site": d.site, "sites": d.sites, "account": d.account, "jql": d.jql.clone().unwrap_or_else(|| DEFAULT_JQL.into()), "defaultJql": DEFAULT_JQL,
        "lastSync": d.last_sync, "clientIdSet": client_id(ctx).is_some(), "clientSecretSet": client_secret(ctx).is_some(), "redirectUri": redirect_uri(ctx, ctx.cfg.jira_callback_port) })
}
pub fn set_options(ctx: &Ctx, jql: Option<Option<String>>, site_id: Option<String>) -> ApiResult<Value> {
    if let Some(j) = jql {
        set_data(ctx, |d| d.jql = j.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()));
    }
    if let Some(id) = site_id {
        let s = data(ctx).sites.into_iter().find(|x| x.id == id).ok_or_else(|| bad_request("UNKNOWN_SITE", "That Jira site is not one your account can use"))?;
        set_data(ctx, |d| d.site = Some(s));
    }
    Ok(status(ctx))
}

/// Start "Connect Jira": listen for the callback, return Atlassian's consent page to open in the browser.
pub async fn begin_sign_in(ctx: &Ctx) -> ApiResult<Value> {
    let (Some(id), Some(_)) = (client_id(ctx), client_secret(ctx)) else {
        return Err(bad_request("JIRA_APP_MISSING", "Add your Atlassian OAuth app client ID and secret first (developer.atlassian.com → your app → Settings)"));
    };
    let port = listen(ctx).await?;
    let state = crate::util::rand_hex(16);
    let uri = redirect_uri(ctx, port);
    ctx.jira.pending.lock().insert(state.clone(), (uri.clone(), now_ms() + 10 * 60_000));
    let q = crate::util::query(&[
        ("audience", "api.atlassian.com".into()),
        ("client_id", id),
        ("scope", SCOPES.into()),
        ("redirect_uri", uri),
        ("state", state),
        ("response_type", "code".into()),
        ("prompt", "consent".into()),
    ]);
    Ok(json!({ "url": format!("{}/authorize?{q}", ctx.cfg.jira_endpoints.auth) }))
}

/// The callback listener: localhost only (IPv4 and IPv6), only while a sign-in is pending.
async fn listen(ctx: &Ctx) -> ApiResult<u16> {
    if ctx.jira.listener.lock().is_some() {
        return Ok(ctx.cfg.jira_callback_port);
    }
    let port = ctx.cfg.jira_callback_port;
    let v4 = tokio::net::TcpListener::bind(("127.0.0.1", port)).await.map_err(|e| {
        if e.kind() == std::io::ErrorKind::AddrInUse {
            conflict("JIRA_PORT_BUSY", format!("Port {port} is in use — close the app using it, or set KOY_JIRA_CALLBACK_PORT and register that callback URL"))
        } else {
            crate::errors::internal(e.to_string())
        }
    })?;
    let stop = CancellationToken::new();
    let make_app = |ctx: Ctx| {
        axum::Router::new().route(
            JIRA_CALLBACK_PATH,
            axum::routing::get(move |axum::extract::Query(q): axum::extract::Query<HashMap<String, String>>| {
                let ctx = ctx.clone();
                async move {
                    let (ok, msg) = complete_sign_in(&ctx, &q).await;
                    axum::response::Html(crate::github::result_page(ok, &msg).replace("GitHub sign-in", "Jira"))
                }
            }),
        )
    };
    for l in [Some(v4), tokio::net::TcpListener::bind(("::1", port)).await.ok()].into_iter().flatten() {
        let app = make_app(ctx.clone());
        let s = stop.clone();
        tokio::spawn(async move {
            let _ = axum::serve(l, app).with_graceful_shutdown(async move { s.cancelled().await }).await;
        });
    }
    *ctx.jira.listener.lock() = Some(stop.clone());
    let ctx2 = ctx.clone();
    tokio::spawn(async move {
        tokio::select! { _ = tokio::time::sleep(Duration::from_secs(600)) => close_listener(&ctx2), _ = stop.cancelled() => {} }
    });
    Ok(port)
}
fn close_listener(ctx: &Ctx) {
    if let Some(s) = ctx.jira.listener.lock().take() {
        s.cancel();
    }
}

pub async fn complete_sign_in(ctx: &Ctx, q: &HashMap<String, String>) -> (bool, String) {
    let p = q.get("state").and_then(|s| ctx.jira.pending.lock().remove(s));
    let r = async {
        let Some((uri, exp)) = p.filter(|(_, exp)| *exp >= now_ms()) else { return (false, "This sign-in link expired — start again from KOY.".to_string()) };
        let _ = exp;
        let Some(code) = q.get("code").filter(|_| !q.contains_key("error")) else {
            return (false, q.get("error_description").or(q.get("error")).cloned().unwrap_or_else(|| "Jira did not grant access".into()));
        };
        let res: Result<(bool, String), String> = async {
            token_request(ctx, json!({ "grant_type": "authorization_code", "code": code, "redirect_uri": uri })).await?;
            let sites = jira_json(ctx, &format!("{}/oauth/token/accessible-resources", ctx.cfg.jira_endpoints.api), "GET", None).await.map_err(|e| e.message)?;
            let jira: Vec<crate::types::JiraSite> = sites
                .as_array()
                .cloned()
                .unwrap_or_default()
                .iter()
                .filter(|s| s["scopes"].as_array().is_some_and(|a| a.iter().any(|x| x.as_str().unwrap_or("").contains("jira"))))
                .map(|s| crate::types::JiraSite { id: js_str(&s["id"]), url: js_str(&s["url"]), name: js_str(&s["name"]) })
                .collect();
            if jira.is_empty() {
                return Ok((false, "Your Atlassian account has no Jira site this app can use.".into()));
            }
            let me = jira_json(ctx, &format!("{}/me", ctx.cfg.jira_endpoints.api), "GET", None).await.unwrap_or(json!({}));
            let prev = data(ctx).site.map(|s| s.id);
            let site = jira.iter().find(|s| Some(&s.id) == prev.as_ref()).cloned().unwrap_or_else(|| jira[0].clone());
            let account = me["email"].as_str().or(me["name"].as_str()).map(str::to_string);
            set_data(ctx, |d| {
                d.sites = jira.clone();
                d.site = Some(site.clone());
                d.account = account.clone();
            });
            start_sync(ctx);
            Ok((true, format!("Connected to Jira ({}){}.", site.name, account.map(|a| format!(" as {a}")).unwrap_or_default())))
        }
        .await;
        res.unwrap_or_else(|e| (false, format!("Couldn't connect Jira: {e}")))
    }
    .await;
    if ctx.jira.pending.lock().is_empty() {
        close_listener(ctx);
    }
    r
}

pub fn sign_out(ctx: &Ctx) {
    ctx.secrets.delete(SECRET_REFRESH);
    *ctx.jira.access.lock() = None;
    set_data(ctx, |d| {
        d.site = None;
        d.sites = vec![];
        d.account = None;
    });
}

/// Token endpoint; Atlassian rotates refresh tokens, so each new one is saved.
async fn token_request(ctx: &Ctx, mut body: Value) -> Result<String, String> {
    body["client_id"] = json!(client_id(ctx));
    body["client_secret"] = json!(client_secret(ctx));
    let r = crate::llm::HTTP.post(format!("{}/oauth/token", ctx.cfg.jira_endpoints.auth)).json(&body).timeout(Duration::from_secs(20)).send().await.map_err(|e| e.to_string())?;
    let ok = r.status().is_success();
    let code = r.status().as_u16();
    let j: Value = r.json().await.unwrap_or(json!({}));
    let Some(token) = j["access_token"].as_str().filter(|_| ok) else {
        if body["grant_type"] == "refresh_token" && crate::re!(r"(?i)invalid_grant|unauthorized").is_match(&j.to_string()) {
            sign_out(ctx);
        }
        return Err(j["error_description"].as_str().or(j["error"].as_str()).map(str::to_string).unwrap_or_else(|| format!("token {code}")));
    };
    register_secret(token);
    if let Some(r) = j["refresh_token"].as_str() {
        let _ = ctx.secrets.set(SECRET_REFRESH, r);
        register_secret(r);
    }
    let exp = now_ms() + j["expires_in"].as_i64().unwrap_or(3600) * 1000 - 60_000;
    *ctx.jira.access.lock() = Some((token.to_string(), exp));
    Ok(token.to_string())
}
async fn token(ctx: &Ctx) -> ApiResult<String> {
    if let Some((t, exp)) = ctx.jira.access.lock().clone() {
        if exp > now_ms() {
            return Ok(t);
        }
    }
    let refresh = ctx.secrets.get(SECRET_REFRESH).ok_or_else(|| conflict("JIRA_NOT_CONNECTED", "Connect Jira first (Connections → App connectors → Jira)"))?;
    token_request(ctx, json!({ "grant_type": "refresh_token", "refresh_token": refresh })).await.map_err(|e| conflict("JIRA_ERROR", e))
}
async fn jira_json(ctx: &Ctx, url: &str, method: &str, body: Option<Value>) -> ApiResult<Value> {
    let t = token(ctx).await?;
    let m = reqwest::Method::from_bytes(method.as_bytes()).unwrap_or(reqwest::Method::GET);
    let mut rq = crate::llm::HTTP.request(m, url).bearer_auth(t).header("accept", "application/json").timeout(Duration::from_secs(30));
    if let Some(b) = body {
        rq = rq.json(&b);
    }
    let r = rq.send().await.map_err(|e| conflict("JIRA_ERROR", e.to_string()))?;
    let s = r.status().as_u16();
    if s == 204 {
        return Ok(Value::Null);
    }
    let text = r.text().await.unwrap_or_default();
    if !(200..300).contains(&s) {
        return Err(conflict("JIRA_ERROR", format!("Jira {s}: {}", take(&redact_secrets(&text), 300))));
    }
    Ok(if text.is_empty() { Value::Null } else { serde_json::from_str(&text).unwrap_or(Value::Null) })
}
async fn api(ctx: &Ctx, path: &str, method: &str, body: Option<Value>) -> ApiResult<Value> {
    let site = data(ctx).site.ok_or_else(|| conflict("JIRA_NOT_CONNECTED", "Connect Jira first (Connections → App connectors → Jira)"))?;
    jira_json(ctx, &format!("{}/ex/jira/{}/rest/api/3{path}", ctx.cfg.jira_endpoints.api, site.id), method, body).await
}
fn issue(ctx: &Ctx, raw: &Value) -> JiraIssue {
    let f = &raw["fields"];
    let site = data(ctx).site.map(|s| s.url).unwrap_or_default();
    let key = js_str(&raw["key"]);
    JiraIssue {
        url: format!("{site}/browse/{key}"),
        summary: js_str(&f["summary"]),
        description: take(adf_text(&f["description"]).trim(), 6000).to_string(),
        category: f["status"]["statusCategory"]["key"].as_str().unwrap_or("new").into(),
        status: js_str(&f["status"]["name"]),
        kind: js_str(&f["issuetype"]["name"]),
        key,
    }
}

pub async fn search(ctx: &Ctx) -> ApiResult<Vec<JiraIssue>> {
    let jql = data(ctx).jql.unwrap_or_else(|| DEFAULT_JQL.into());
    let q = crate::util::query(&[("jql", jql), ("fields", "summary,description,status,issuetype".into()), ("maxResults", "50".into())]);
    let r = api(ctx, &format!("/search/jql?{q}"), "GET", None).await?;
    Ok(r["issues"].as_array().cloned().unwrap_or_default().iter().map(|i| issue(ctx, i)).collect())
}

/// New tickets → draft tasks in this project (each once). The task's goal starts with the ticket key.
pub async fn pull(ctx: &Ctx, rt: &Rt) -> ApiResult<Value> {
    let known: Vec<String> = rt.store.read(|d| d.jira_links.as_ref().map(|l| l.values().map(|x| x.key.clone()).collect()).unwrap_or_default());
    let mut created = vec![];
    for i in search(ctx).await? {
        if known.contains(&i.key) {
            continue;
        }
        let spec = crate::intent::parse_task_description(&format!("{}\n{}", i.summary, i.description));
        let req = crate::tasks::CreateTask {
            goal: take(&format!("{}: {}", i.key, i.summary), 300).to_string(),
            role: Some(spec.role.clone()),
            draft: true,
            scope_paths: Some(spec.scope_paths.clone()),
            context: Some(format!("JIRA TICKET {} ({}, {}) — {}{}", i.key, i.kind, i.status, i.url, if i.description.is_empty() { String::new() } else { format!("\n\n{}", i.description) })),
            ..Default::default()
        };
        let t = crate::tasks::create(ctx, rt, req, &EventMeta::default()).await?;
        rt.store.write(|d| {
            d.jira_links.get_or_insert_with(Default::default).insert(t.id.clone(), JiraLink { key: i.key.clone(), url: i.url.clone(), category: Some(i.category.clone()), task_status: Some(t.status.clone()), commented: None });
        });
        crate::tasks::log_event(rt, &t.id, "jira.linked", &format!("Pulled from Jira {} — {}", i.key, i.url), "system");
        created.push(json!({ "key": i.key, "taskId": t.id }));
    }
    set_data(ctx, |d| d.last_sync = Some(crate::util::now_iso()));
    let linked = rt.store.read(|d| d.jira_links.as_ref().map(|l| l.len()).unwrap_or(0));
    Ok(json!({ "created": created, "linked": linked }))
}

/// Bring one linked task and its ticket into step (whichever side changed since the last sync wins).
pub async fn sync_task(ctx: &Ctx, rt: &Rt, task_id: &str) {
    let link = rt.store.read(|d| d.jira_links.as_ref().and_then(|l| l.get(task_id).cloned()));
    let task = rt.store.read(|d| d.task(task_id).cloned());
    let (Some(link), Some(t)) = (link, task) else { return };
    if !ctx.jira.syncing.lock().insert(task_id.to_string()) {
        return;
    }
    let set_link = |f: &dyn Fn(&mut JiraLink)| {
        rt.store.write(|d| {
            if let Some(l) = d.jira_links.as_mut().and_then(|l| l.get_mut(task_id)) {
                f(l);
            }
        })
    };
    let r: ApiResult<()> = async {
        let raw = api(ctx, &format!("/issue/{}?fields=summary,status,issuetype,description", enc(&link.key)), "GET", None).await?;
        let iss = issue(ctx, &raw);
        if Some(&iss.category) != link.category.as_ref() {
            // Jira changed: KOY follows.
            if iss.category == "done" && !["done", "failed", "cancelled"].contains(&t.status.as_str()) {
                crate::tasks::log_event(rt, &t.id, "jira.sync", &format!("{} was closed in Jira ({}) — cancelling this task", link.key, iss.status), "system");
                let _ = crate::tasks::cancel(ctx, rt, &t.id, &EventMeta::default());
            } else if iss.category == "indeterminate" && t.status == "drafted" {
                crate::tasks::log_event(rt, &t.id, "jira.sync", &format!("{} moved to {} in Jira — starting this task", link.key, iss.status), "system");
                let _ = crate::tasks::launch(ctx, rt, &t.id).await;
            }
            let c = iss.category.clone();
            set_link(&|l| l.category = Some(c.clone()));
        } else if Some(&t.status) != link.task_status.as_ref() {
            // KOY changed: the ticket follows.
            if let Some(want) = category_for(&t.status).filter(|w| *w != iss.category) {
                let tr = api(ctx, &format!("/issue/{}/transitions", enc(&link.key)), "GET", None).await?;
                let found = tr["transitions"].as_array().cloned().unwrap_or_default().into_iter().find(|x| x["to"]["statusCategory"]["key"] == want);
                match found {
                    Some(tr) => {
                        api(ctx, &format!("/issue/{}/transitions", enc(&link.key)), "POST", Some(json!({ "transition": { "id": tr["id"] } }))).await?;
                        set_link(&|l| l.category = Some(want.into()));
                        let name = tr["to"]["name"].as_str().or(tr["name"].as_str()).unwrap_or("").to_string();
                        crate::tasks::log_event(rt, &t.id, "jira.sync", &format!("Moved {} to {} in Jira", link.key, name), "system");
                    }
                    None => crate::tasks::log_event(rt, &t.id, "jira.sync", &format!("{}: no Jira transition leads to {} from {}", link.key, if want == "done" { "Done" } else { "In Progress" }, iss.status), "system"),
                }
            }
            if t.status == "done" && link.commented != Some(true) {
                let commit = crate::changesets::all(rt, Some(&t.id)).into_iter().filter_map(|c| c.commit).last();
                let name = crate::agents::find(ctx, Some(rt), &t.role).map(|a| a.name).unwrap_or_else(|| t.role.clone());
                let text = format!(
                    "Done in KOY IDE 2 ({}, {}){}.\n\n{}",
                    t.id,
                    name,
                    commit.map(|c| format!(" — commit {}", take(&c, 7))).unwrap_or_default(),
                    take(t.result.as_ref().map(|r| r.summary.as_str()).unwrap_or(""), 1500)
                );
                let _ = api(ctx, &format!("/issue/{}/comment", enc(&link.key)), "POST", Some(json!({ "body": adf(&redact_secrets(&text)) }))).await;
                set_link(&|l| l.commented = Some(true));
            }
        }
        let st = t.status.clone();
        set_link(&|l| l.task_status = Some(st.clone()));
        Ok(())
    }
    .await;
    if let Err(e) = r {
        crate::tasks::log_event(rt, task_id, "jira.error", &format!("Jira sync: {}", e.message), "system");
    }
    ctx.jira.syncing.lock().remove(task_id);
}

/// Every open project: new tickets in, statuses both ways.
pub async fn sync_all(ctx: &Ctx) -> usize {
    if !connected(ctx) {
        return 0;
    }
    let mut created = 0;
    for rt in ctx.projects.all() {
        let has_links = rt.store.read(|d| d.jira_links.is_some());
        if !has_links && crate::trust::get(ctx, &rt).is_none() {
            continue;
        }
        if let Ok(r) = pull(ctx, &rt).await {
            created += r["created"].as_array().map(|a| a.len()).unwrap_or(0);
        }
        let ids: Vec<String> = rt.store.read(|d| d.jira_links.as_ref().map(|l| l.keys().cloned().collect()).unwrap_or_default());
        for id in ids {
            sync_task(ctx, &rt, &id).await;
        }
    }
    created
}

/// A linked task changed status → its ticket follows right away; every 5 minutes everything is checked.
pub fn start_sync(ctx: &Ctx) {
    {
        let mut s = ctx.jira.started.lock();
        if *s || ctx.sandbox() {
            return;
        }
        *s = true;
    }
    let ctx2 = ctx.clone();
    on_events(ctx.bus.subscribe(), move |e| {
        if e.kind != "task.statusChanged" || !connected(&ctx2) {
            return;
        }
        let Some(rt) = ctx2.projects.all().into_iter().find(|p| Some(&p.id) == e.project_id.as_ref()) else { return };
        let id = e.str("taskId").unwrap_or("").to_string();
        if rt.store.read(|d| d.jira_links.as_ref().is_some_and(|l| l.contains_key(&id))) {
            let ctx3 = ctx2.clone();
            tokio::spawn(async move { sync_task(&ctx3, &rt, &id).await });
        }
    });
    let ctx3 = ctx.clone();
    tokio::spawn(async move {
        loop {
            tokio::select! { _ = tokio::time::sleep(Duration::from_secs(300)) => {}, _ = ctx3.shutdown.cancelled() => return }
            sync_all(&ctx3).await;
        }
    });
}
pub fn stop(ctx: &Ctx) {
    close_listener(ctx);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn adf_and_status_categories() {
        let d = serde_json::json!({ "type": "doc", "content": [{ "type": "paragraph", "content": [{ "type": "text", "text": "Return a * b, with tests." }] }] });
        assert_eq!(adf_text(&d).trim(), "Return a * b, with tests.");
        assert_eq!(["running", "awaiting-approval", "done", "drafted", "failed"].map(category_for), [Some("indeterminate"), Some("indeterminate"), Some("done"), None, None]);
    }
}
