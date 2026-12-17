//! Sign in with GitHub — every path ends in a token stored encrypted:
//!  1. First run: KOY creates a private GitHub App for the user (manifest flow): create → install → authorize.
//!  2. Afterwards (or with your own OAuth App + secret): browser sign-in, authorization code + PKCE, loopback redirect.
//!  3. OAuth App client ID without a secret: the device flow (one-time code).
//!  4. A personal access token.
//! GitHub App user tokens expire (8 h); they are refreshed automatically with the stored refresh token.

use crate::context::Ctx;
use crate::errors::{bad_request, conflict, ApiResult};
use crate::events::EventMeta;
use crate::llm::HTTP;
use crate::types::{GitHubAppRec, GitHubState, GitHubUser};
use crate::util::{at_str, js_str, now_ms, rand_b64url};
use base64::Engine;
use parking_lot::Mutex;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

const TOKEN_ID: &str = "github:token";
const REFRESH_ID: &str = "github:refreshToken";
const SECRET_ID: &str = "github:clientSecret";
/// Gateway paths GitHub redirects the sign-in window to.
pub const OAUTH_CALLBACK_PATH: &str = "/oauth/github/callback";
pub const MANIFEST_PATH: &str = "/oauth/github/manifest";
pub const MANIFEST_CALLBACK_PATH: &str = "/oauth/github/manifest/callback";
/// OAuth App scopes: `repo` covers clone/fetch/push and branches on private repos; `read:org` the optional checks permission.
const SCOPES: &str = "repo read:org";
const UA: &str = "KOY-IDE";

pub fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;")
}

struct DeviceFlow {
    device_code: String,
    user_code: String,
    verification_uri: String,
    expires_at: i64,
    interval: u64,
    cancel: CancellationToken,
}
struct WebPending {
    verifier: Option<String>,
    redirect_uri: String,
    expires_at: i64,
}

#[derive(Default)]
pub struct GitHubSvc {
    flow: Mutex<Option<DeviceFlow>>,
    web: Mutex<HashMap<String, WebPending>>,
    manifests: Mutex<HashMap<String, (i64, Option<String>)>>,
    install_auth: Mutex<Option<(String, i64)>>,
    error: Mutex<Option<String>>,
}

pub fn client_id(ctx: &Ctx) -> Option<String> {
    ctx.cfg.github_client_id.clone().or_else(|| ctx.global.read(|g| g.settings.github_client_id.clone()).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()))
}
fn client_secret(ctx: &Ctx) -> Option<String> {
    std::env::var("KOY_GITHUB_CLIENT_SECRET").ok().filter(|s| !s.is_empty()).or_else(|| ctx.secrets.get(SECRET_ID))
}
/// Store the OAuth App client secret (encrypted). Empty removes it.
pub fn set_client_secret(ctx: &Ctx, secret: &str) {
    if secret.trim().is_empty() {
        ctx.secrets.delete(SECRET_ID);
    } else {
        let _ = ctx.secrets.set(SECRET_ID, secret.trim());
    }
}
/// Current token (may be expired) — for "is GitHub connected" checks. Network calls use `fresh_token()`.
pub fn token(ctx: &Ctx) -> Option<String> {
    if ctx.global.read(|g| g.github.is_some()) { ctx.secrets.get(TOKEN_ID) } else { None }
}
pub fn signed_in(ctx: &Ctx) -> bool {
    status(ctx)["state"] == "signed-in"
}

async fn post_form(ctx: &Ctx, url: &str, body: Value) -> Result<Value, String> {
    let _ = ctx;
    let r = HTTP
        .post(url)
        .header("accept", "application/json")
        .header("user-agent", UA)
        .json(&body)
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let status = r.status();
    let j: Value = r.json().await.unwrap_or(json!({}));
    if !status.is_success() && j["error"].is_null() {
        return Err(format!("GitHub responded {}", status.as_u16()));
    }
    Ok(j)
}

/// A usable token: refreshes an expiring GitHub App user token first.
pub async fn fresh_token(ctx: &Ctx) -> Option<String> {
    let s = ctx.global.read(|g| g.github.clone());
    let t = token(ctx);
    let (Some(s), Some(t)) = (s, t.clone()) else { return t };
    let Some(exp) = s.expires_at else { return Some(t) };
    if exp - now_ms() > 120_000 {
        return Some(t);
    }
    let (Some(refresh), Some(id), Some(secret)) = (ctx.secrets.get(REFRESH_ID), client_id(ctx), client_secret(ctx)) else { return Some(t) };
    let url = format!("{}/login/oauth/access_token", ctx.cfg.github_endpoints.web);
    match post_form(ctx, &url, json!({ "client_id": id, "client_secret": secret, "grant_type": "refresh_token", "refresh_token": refresh })).await {
        Ok(j) if j["access_token"].is_string() => {
            store_token(ctx, &j);
            Some(js_str(&j["access_token"]))
        }
        Ok(j) => {
            let why = j["error_description"].as_str().or(j["error"].as_str()).unwrap_or("refresh failed").to_string();
            *ctx.github.error.lock() = Some(format!("GitHub session expired — sign in again ({why})"));
            Some(t)
        }
        Err(e) => {
            *ctx.github.error.lock() = Some(format!("GitHub session expired — sign in again ({e})"));
            Some(t)
        }
    }
}
fn store_token(ctx: &Ctx, j: &Value) {
    let _ = ctx.secrets.set(TOKEN_ID, &js_str(&j["access_token"]));
    if let Some(r) = j["refresh_token"].as_str() {
        let _ = ctx.secrets.set(REFRESH_ID, r);
    }
    crate::redact::register_secret(&js_str(&j["access_token"]));
    ctx.global.write(|g| {
        if let Some(gh) = g.github.as_mut() {
            gh.expires_at = j["expires_in"].as_f64().map(|s| now_ms() + (s * 1000.0) as i64);
        }
    });
}

pub fn status(ctx: &Ctx) -> Value {
    let expired = ctx.github.flow.lock().as_ref().is_some_and(|f| now_ms() > f.expires_at);
    if expired {
        cancel_flow(ctx, Some("The sign-in code expired — start again".into()), &EventMeta::default());
    }
    let (s, app) = ctx.global.read(|g| (g.github.clone(), g.github_app.clone()));
    let cid = client_id(ctx);
    let web = cid.is_some() && client_secret(ctx).is_some();
    let flow = ctx.github.flow.lock();
    let error = ctx.github.error.lock().clone();
    json!({
        "state": if s.is_some() { "signed-in" } else if flow.is_some() { "pending" } else if error.is_some() { "error" } else { "signed-out" },
        "user": s.as_ref().map(|s| &s.user), "scopes": s.as_ref().map(|s| s.scopes.clone()).unwrap_or_default(), "method": s.as_ref().map(|s| s.method.clone()),
        "userCode": flow.as_ref().map(|f| f.user_code.clone()), "verificationUri": flow.as_ref().map(|f| f.verification_uri.clone()),
        "expiresAt": flow.as_ref().map(|f| crate::util::iso_ms(f.expires_at)),
        "error": error, "clientIdConfigured": cid.is_some(), "webFlowAvailable": web,
        "signInMode": if web { "web" } else if cid.is_some() { "device" } else { "setup" },
        "app": app.map(|a| json!({ "name": a.name, "slug": a.slug, "htmlUrl": a.html_url, "owner": a.owner, "ownerType": a.owner_type.unwrap_or_else(|| "User".into()),
            "installUrl": format!("{}/apps/{}/installations/new", ctx.cfg.github_endpoints.web, a.slug) })),
    })
}

/// One entry point for the "Sign in with GitHub" button: returns the URL to open in the browser.
pub async fn begin_sign_in(ctx: &Ctx, meta: &EventMeta, org: Option<String>, new_app: bool) -> ApiResult<Value> {
    if org.is_some() || new_app {
        return Ok(json!({ "url": start_manifest_flow(ctx, meta, org)?, "mode": "setup" }));
    }
    let mode = status(ctx)["signInMode"].as_str().unwrap_or("setup").to_string();
    match mode.as_str() {
        "web" => Ok(json!({ "url": start_web_flow(ctx, meta)?["authorizeUrl"], "mode": "web" })),
        "device" => {
            let s = start_device_flow(ctx, meta).await?;
            Ok(json!({ "url": s["verificationUri"], "mode": "device", "userCode": s["userCode"] }))
        }
        _ => Ok(json!({ "url": start_manifest_flow(ctx, meta, None)?, "mode": "setup" })),
    }
}

/// `org`: create the app owned by that organization (a private app can only be installed on the account that owns it).
pub fn start_manifest_flow(ctx: &Ctx, meta: &EventMeta, org: Option<String>) -> ApiResult<String> {
    let gw = ctx.gateway_url();
    if gw.is_empty() {
        return Err(conflict("GATEWAY_NOT_READY", "The gateway is not listening yet"));
    }
    if let Some(o) = &org {
        if !crate::re!(r"^[A-Za-z0-9](?:[A-Za-z0-9-]{0,37}[A-Za-z0-9])?$").is_match(o) {
            return Err(bad_request("INVALID_ORG", format!("\"{o}\" is not a valid GitHub organization name")));
        }
    }
    let state = rand_b64url(24);
    ctx.github.manifests.lock().insert(state.clone(), (now_ms() + 15 * 60_000, org.clone()));
    *ctx.github.error.lock() = None;
    ctx.bus.emit("github.signInStarted", json!({ "method": "app-setup", "org": org }), meta);
    Ok(format!("{gw}{MANIFEST_PATH}?state={state}"))
}

/// What KOY's GitHub App asks for. The desk (src/desk.rs) needs `organization_projects` to read and move the board's
/// items and `pull_requests: write` to merge or close a reviewed pull request; an app created before it lacks both.
pub static PERMISSIONS: std::sync::LazyLock<Value> = std::sync::LazyLock::new(|| {
    json!({ "contents": "write", "metadata": "read", "checks": "read", "pull_requests": "write", "issues": "write", "actions": "read", "organization_projects": "write" })
});

/// Local page that posts the app manifest to GitHub (GitHub only accepts it as a form POST).
pub fn manifest_page(ctx: &Ctx, state: &str) -> (u16, String) {
    let pending = ctx.github.manifests.lock().get(state).cloned();
    let Some((exp, org)) = pending.filter(|(exp, _)| *exp >= now_ms()) else { return (400, result_page(false, "This setup link expired — start again from KOY")) };
    let _ = exp;
    let gw = ctx.gateway_url();
    let name = format!("KOY {}{}", org.as_ref().map(|o| format!("{} ", crate::util::take(o, 20))).unwrap_or_else(|| "IDE ".into()), crate::util::rand_hex(3));
    let manifest = json!({
        "name": name, "url": "https://github.com",
        "description": format!("Private GitHub App created by KOY for {}: Git fetch/pull/push and branches for the repositories you choose.", org.as_ref().map(|o| format!("the {o} organization")).unwrap_or_else(|| "your account".into())),
        "redirect_url": format!("{gw}{MANIFEST_CALLBACK_PATH}"),
        "callback_urls": [format!("{gw}{OAUTH_CALLBACK_PATH}")],
        "request_oauth_on_install": true, "public": false,
        "hook_attributes": { "url": "https://example.invalid/koy-no-webhooks", "active": false },
        // issues: CI / feedback reports and troubleshooting comments; actions: read the logs of a failed CI run;
        // organization_projects and pull_requests (write): the desk moves board items and merges or closes reviewed PRs.
        "default_permissions": PERMISSIONS.clone(),
    });
    let action = format!("{}{}/settings/apps/new?state={}", esc(&ctx.cfg.github_endpoints.web), org.as_ref().map(|o| format!("/organizations/{}", esc(o))).unwrap_or_default(), esc(state));
    let who = org.as_ref().map(|o| format!("the <b>{}</b> organization", esc(o))).unwrap_or_else(|| "your account".into());
    (200, format!(r#"<!doctype html><meta charset=utf-8><title>KOY — set up GitHub</title>
<body style="font:15px system-ui;background:#111217;color:#e8e6e3;display:grid;place-items:center;height:100vh;margin:0">
<form method="post" action="{action}" style="text-align:center;max-width:420px">
<p>KOY will create a private GitHub App for {who} so it can work with the repositories you choose.</p>
<input type="hidden" name="manifest" value="{}">
<button style="font:inherit;padding:8px 16px;border-radius:6px;border:0;background:#2da44e;color:#fff;cursor:pointer">Continue on GitHub</button></form>
<script>document.forms[0].submit()</script></body>"#, esc(&manifest.to_string())))
}

fn fail(ctx: &Ctx, m: &str) -> String {
    *ctx.github.error.lock() = Some(m.to_string());
    ctx.bus.emit("github.signedOut", json!({ "reason": m }), &EventMeta::default());
    m.to_string()
}

/// GitHub created the app: fetch its credentials, then send the window on to the install page.
pub async fn complete_manifest(ctx: &Ctx, params: &HashMap<String, String>) -> (Option<String>, bool, String) {
    let state = params.get("state");
    let pending = state.and_then(|s| ctx.github.manifests.lock().remove(s));
    let Some((exp, org)) = pending.filter(|(exp, _)| *exp >= now_ms()) else {
        return (None, false, fail(ctx, "This setup link expired or was already used — start again from KOY"));
    };
    let _ = exp;
    let Some(code) = params.get("code") else { return (None, false, fail(ctx, "GitHub did not return the new app")) };
    let url = format!("{}/app-manifests/{}/conversions", ctx.cfg.github_endpoints.api, crate::util::enc(code));
    let app: Value = match HTTP.post(&url).header("accept", "application/vnd.github+json").header("user-agent", UA).timeout(Duration::from_secs(20)).send().await {
        Ok(r) => {
            let s = r.status();
            let j: Value = r.json().await.unwrap_or(json!({}));
            if !s.is_success() || j["client_id"].is_null() {
                let m = j["message"].as_str().map(str::to_string).unwrap_or_else(|| format!("GitHub responded {}", s.as_u16()));
                return (None, false, fail(ctx, &format!("Could not finish creating the GitHub App: {m}")));
            }
            j
        }
        Err(e) => return (None, false, fail(ctx, &format!("Could not finish creating the GitHub App: {e}"))),
    };
    set_client_secret(ctx, &js_str(&app["client_secret"]));
    let rec = GitHubAppRec {
        id: app["id"].as_i64().unwrap_or(0),
        slug: js_str(&app["slug"]),
        name: js_str(&app["name"]),
        html_url: js_str(&app["html_url"]),
        owner: Some(app["owner"]["login"].as_str().map(str::to_string).or(org.clone()).unwrap_or_default()),
        owner_type: Some(if app["owner"]["type"] == "Organization" || org.is_some() { "Organization".into() } else { "User".into() }),
        created_at: crate::util::now_iso(),
    };
    ctx.global.write(|g| {
        g.settings.github_client_id = Some(js_str(&app["client_id"]));
        g.github_app = Some(rec.clone());
    });
    *ctx.github.install_auth.lock() = Some((format!("{}{}", ctx.gateway_url(), OAUTH_CALLBACK_PATH), now_ms() + 30 * 60_000));
    ctx.bus.emit("github.signInStarted", json!({ "method": "app-created", "slug": rec.slug }), &EventMeta::default());
    (Some(format!("{}/apps/{}/installations/new", ctx.cfg.github_endpoints.web, crate::util::enc(&rec.slug))), true, format!("Created {}", rec.name))
}

async fn api(ctx: &Ctx, path: &str) -> ApiResult<Value> {
    let token = fresh_token(ctx).await.ok_or_else(|| conflict("GITHUB_NOT_CONNECTED", "Sign in with GitHub first"))?;
    let r = HTTP
        .get(format!("{}{}", ctx.cfg.github_endpoints.api, path))
        .bearer_auth(token)
        .header("accept", "application/vnd.github+json")
        .header("user-agent", UA)
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .map_err(|e| conflict("GITHUB_API_FAILED", e.to_string()))?;
    if r.status().as_u16() == 401 {
        return Err(conflict("GITHUB_TOKEN_INVALID", "GitHub rejected the session — sign in again"));
    }
    if !r.status().is_success() {
        let s = r.status().as_u16();
        let j: Value = r.json().await.unwrap_or(json!({}));
        return Err(conflict("GITHUB_API_FAILED", format!("GitHub responded {s}: {}", js_str(&j["message"]))));
    }
    r.json().await.map_err(|e| conflict("GITHUB_API_FAILED", e.to_string()))
}

/// Any GitHub REST call with the signed-in account (issues, comments, Actions logs). `raw` returns the text (logs).
pub async fn request(ctx: &Ctx, method: &str, path: &str, body: Option<Value>, raw: bool) -> ApiResult<Value> {
    let token = fresh_token(ctx).await.ok_or_else(|| conflict("GITHUB_NOT_CONNECTED", "Sign in with GitHub first (Source Control → Sign in with GitHub)"))?;
    let m = reqwest::Method::from_bytes(method.as_bytes()).unwrap_or(reqwest::Method::GET);
    let mut rq = HTTP
        .request(m, format!("{}{}", ctx.cfg.github_endpoints.api, path))
        .bearer_auth(token)
        .header("accept", if raw { "application/vnd.github.raw" } else { "application/vnd.github+json" })
        .header("user-agent", UA)
        .timeout(Duration::from_secs(30));
    if let Some(b) = body {
        rq = rq.json(&b);
    }
    let r = rq.send().await.map_err(|e| conflict("GITHUB_API_FAILED", e.to_string()))?;
    let s = r.status().as_u16();
    if s == 401 {
        return Err(conflict("GITHUB_TOKEN_INVALID", "GitHub rejected the session — sign in again"));
    }
    if s == 403 || s == 404 {
        return Err(conflict(
            "GITHUB_FORBIDDEN",
            format!(
                "GitHub refused {method} {} ({s}) — the sign-in needs Issues{} access on that repository (a GitHub App installation may need to accept the new permissions)",
                path.split('?').next().unwrap_or(path),
                if path.contains("/actions/") { " and Actions" } else { "" }
            ),
        ));
    }
    if !(200..300).contains(&s) {
        let j: Value = r.json().await.unwrap_or(json!({}));
        return Err(conflict("GITHUB_API_FAILED", format!("GitHub responded {s}: {}", js_str(&j["message"]))));
    }
    if raw {
        return Ok(Value::String(r.text().await.unwrap_or_default()));
    }
    if s == 204 {
        return Ok(Value::Null);
    }
    Ok(r.json().await.unwrap_or(Value::Null))
}

fn to_repo(r: &Value) -> Value {
    json!({ "fullName": r["full_name"], "owner": r["owner"]["login"].as_str().unwrap_or(""),
        "ownerType": if r["owner"]["type"] == "Organization" { "Organization" } else { "User" },
        "private": r["private"].as_bool().unwrap_or(false), "defaultBranch": r["default_branch"].as_str().unwrap_or("main"),
        "htmlUrl": r["html_url"], "description": r["description"].clone(),
        "pushable": if r["permissions"].is_object() { r["permissions"]["push"].as_bool().unwrap_or(false) } else { true } })
}

/// Repositories KOY can use: with KOY's GitHub App, those it is installed on; otherwise the ones you can reach.
pub async fn list_repos(ctx: &Ctx, q: &str) -> ApiResult<Vec<Value>> {
    let (has_app, method) = ctx.global.read(|g| (g.github_app.is_some(), g.github.as_ref().map(|s| s.method.clone())));
    let mut repos: Vec<Value> = vec![];
    if has_app && method.as_deref() == Some("oauth") {
        let inst = api(ctx, "/user/installations?per_page=100").await?;
        for i in inst["installations"].as_array().cloned().unwrap_or_default() {
            let page = api(ctx, &format!("/user/installations/{}/repositories?per_page=100", i["id"])).await?;
            repos.extend(page["repositories"].as_array().cloned().unwrap_or_default().iter().map(to_repo));
        }
    } else {
        let list = api(ctx, "/user/repos?per_page=100&sort=updated&affiliation=owner,collaborator,organization_member").await?;
        repos = list.as_array().cloned().unwrap_or_default().iter().map(to_repo).collect();
    }
    let n = q.trim().to_lowercase();
    repos.retain(|r| n.is_empty() || js_str(&r["fullName"]).to_lowercase().contains(&n));
    repos.sort_by_key(|r| js_str(&r["fullName"]));
    Ok(repos)
}

/// HTTPS clone URL for a repository KOY can see (never an arbitrary URL from the client).
pub async fn clone_url(ctx: &Ctx, full_name: &str) -> ApiResult<(String, Value)> {
    if !crate::re!(r"^[\w.-]+/[\w.-]+$").is_match(full_name) {
        return Err(bad_request("INVALID_REPO", "Use owner/repository"));
    }
    let r = api(ctx, &format!("/repos/{full_name}")).await?;
    let url = js_str(&r["clone_url"]);
    let web = &ctx.cfg.github_endpoints.web;
    let allowed = url.starts_with(&format!("{web}/")) || (ctx.cfg.env != crate::config::KoyEnv::Production && web != "https://github.com" && url.starts_with("file://"));
    if !allowed {
        return Err(conflict("INVALID_REPO", "GitHub returned an unexpected clone URL"));
    }
    Ok((url, to_repo(&r)))
}

pub fn start_web_flow(ctx: &Ctx, meta: &EventMeta) -> ApiResult<Value> {
    let (Some(cid), Some(_)) = (client_id(ctx), client_secret(ctx)) else {
        return Err(bad_request("GITHUB_OAUTH_APP_INCOMPLETE", "Add the OAuth App client ID and client secret in Settings → GitHub"));
    };
    let gw = ctx.gateway_url();
    if gw.is_empty() {
        return Err(conflict("GATEWAY_NOT_READY", "The gateway is not listening yet"));
    }
    let now = now_ms();
    ctx.github.web.lock().retain(|_, v| v.expires_at >= now);
    let state = rand_b64url(24);
    let verifier = rand_b64url(48);
    let redirect_uri = format!("{gw}{OAUTH_CALLBACK_PATH}");
    ctx.github.web.lock().insert(state.clone(), WebPending { verifier: Some(verifier.clone()), redirect_uri: redirect_uri.clone(), expires_at: now + 10 * 60_000 });
    *ctx.github.error.lock() = None;
    use sha2::Digest;
    let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(sha2::Sha256::digest(verifier.as_bytes()));
    let mut q = vec![("client_id", cid), ("redirect_uri", redirect_uri), ("state", state), ("allow_signup", "true".into()), ("code_challenge", challenge), ("code_challenge_method", "S256".into())];
    if !ctx.global.read(|g| g.github_app.is_some()) {
        q.push(("scope", SCOPES.into())); // GitHub Apps use the app's permissions, not scopes
    }
    ctx.bus.emit("github.signInStarted", json!({ "method": "oauth-web" }), meta);
    Ok(json!({ "authorizeUrl": format!("{}/login/oauth/authorize?{}", ctx.cfg.github_endpoints.web, crate::util::query(&q)) }))
}

/// GitHub redirected back: our single-use state (or the one-time install authorization), exchange the code, adopt the token.
pub async fn complete_web_flow(ctx: &Ctx, params: &HashMap<String, String>) -> (bool, String) {
    let state = params.get("state");
    let mut pending = state.and_then(|s| ctx.github.web.lock().remove(s));
    if pending.is_none() {
        let mut ia = ctx.github.install_auth.lock();
        if let Some((uri, exp)) = ia.clone() {
            if exp > now_ms() && (params.contains_key("setup_action") || state.is_none()) {
                pending = Some(WebPending { verifier: None, redirect_uri: uri, expires_at: exp });
                *ia = None;
            }
        }
    }
    if let Some(e) = params.get("error") {
        let m = if e == "access_denied" { "Sign-in was cancelled on GitHub".to_string() } else { params.get("error_description").cloned().unwrap_or_else(|| e.clone()) };
        return (false, fail(ctx, &m));
    }
    let Some(p) = pending.filter(|p| p.expires_at >= now_ms()) else { return (false, fail(ctx, "This sign-in link expired or was already used — start again from KOY")) };
    let Some(code) = params.get("code") else { return (false, fail(ctx, "GitHub did not return an authorization code")) };
    let mut body = json!({ "client_id": client_id(ctx), "client_secret": client_secret(ctx), "code": code, "redirect_uri": p.redirect_uri });
    if let Some(v) = &p.verifier {
        body["code_verifier"] = json!(v);
    }
    let j = match post_form(ctx, &format!("{}/login/oauth/access_token", ctx.cfg.github_endpoints.web), body).await {
        Ok(j) => j,
        Err(e) => return (false, fail(ctx, &format!("Could not reach GitHub: {e}"))),
    };
    if j["access_token"].is_null() {
        let m = if j["error"] == "incorrect_client_credentials" {
            "GitHub rejected the client ID / secret — check Settings → GitHub".to_string()
        } else {
            j["error_description"].as_str().or(j["error"].as_str()).unwrap_or("Token exchange failed").to_string()
        };
        return (false, fail(ctx, &m));
    }
    if let Err(e) = adopt(ctx, &js_str(&j["access_token"]), "oauth", &EventMeta::default(), &j).await {
        return (false, fail(ctx, &e.message));
    }
    let login = ctx.global.read(|g| g.github.as_ref().map(|s| s.user.login.clone())).unwrap_or_default();
    (true, format!("Signed in to GitHub as @{login}"))
}

pub async fn start_device_flow(ctx: &Ctx, meta: &EventMeta) -> ApiResult<Value> {
    let cid = client_id(ctx).ok_or_else(|| bad_request("GITHUB_CLIENT_ID_MISSING", "Set a GitHub OAuth App client ID (Settings → GitHub) or sign in with a personal access token"))?;
    cancel_flow(ctx, None, &EventMeta::default());
    let j = post_form(ctx, &format!("{}/login/device/code", ctx.cfg.github_endpoints.web), json!({ "client_id": cid, "scope": SCOPES }))
        .await
        .map_err(|e| conflict("GITHUB_DEVICE_FLOW_FAILED", e))?;
    if let Some(e) = j["error"].as_str() {
        return Err(conflict(
            "GITHUB_DEVICE_FLOW_FAILED",
            if e == "device_flow_disabled" { "Device flow is disabled for this OAuth App — enable it in the app settings on GitHub".to_string() } else { j["error_description"].as_str().unwrap_or(e).to_string() },
        ));
    }
    let cancel = CancellationToken::new();
    *ctx.github.flow.lock() = Some(DeviceFlow {
        device_code: js_str(&j["device_code"]),
        user_code: js_str(&j["user_code"]),
        verification_uri: js_str(&j["verification_uri"]),
        expires_at: now_ms() + j["expires_in"].as_i64().unwrap_or(900) * 1000,
        interval: j["interval"].as_u64().unwrap_or(5),
        cancel: cancel.clone(),
    });
    let (ctx2, meta2) = (ctx.clone(), meta.clone());
    tokio::spawn(async move { poll(ctx2, cid, meta2, cancel).await });
    ctx.bus.emit("github.signInStarted", json!({ "method": "oauth" }), meta);
    Ok(status(ctx))
}

async fn poll(ctx: Ctx, client_id: String, meta: EventMeta, cancel: CancellationToken) {
    loop {
        let interval = match ctx.github.flow.lock().as_ref() {
            Some(f) => f.interval,
            None => return,
        };
        tokio::select! { _ = tokio::time::sleep(Duration::from_secs(interval)) => {}, _ = cancel.cancelled() => return }
        let (device_code, expired) = match ctx.github.flow.lock().as_ref() {
            Some(f) => (f.device_code.clone(), now_ms() > f.expires_at),
            None => return,
        };
        if expired {
            return cancel_flow(&ctx, Some("The sign-in code expired — start again".into()), &meta);
        }
        let Ok(j) = post_form(&ctx, &format!("{}/login/oauth/access_token", ctx.cfg.github_endpoints.web), json!({ "client_id": client_id, "device_code": device_code, "grant_type": "urn:ietf:params:oauth:grant-type:device_code" })).await else {
            continue; // transient network error: keep polling
        };
        if cancel.is_cancelled() {
            return;
        }
        if j["access_token"].is_string() {
            *ctx.github.flow.lock() = None;
            if let Err(e) = adopt(&ctx, &js_str(&j["access_token"]), "oauth", &meta, &j).await {
                fail(&ctx, &e.message);
            }
            return;
        }
        match j["error"].as_str() {
            Some("authorization_pending") => continue,
            Some("slow_down") => {
                if let Some(f) = ctx.github.flow.lock().as_mut() {
                    f.interval = j["interval"].as_u64().unwrap_or(f.interval + 5);
                }
            }
            Some("access_denied") => return cancel_flow(&ctx, Some("Sign-in was cancelled on GitHub".into()), &meta),
            Some("expired_token") => return cancel_flow(&ctx, Some("The sign-in code expired — start again".into()), &meta),
            other => return cancel_flow(&ctx, Some(j["error_description"].as_str().or(other).unwrap_or("GitHub sign-in failed").to_string()), &meta),
        }
    }
}

pub fn cancel_flow(ctx: &Ctx, error: Option<String>, meta: &EventMeta) {
    let had = ctx.github.flow.lock().take();
    if let Some(f) = &had {
        f.cancel.cancel();
    }
    *ctx.github.error.lock() = error.clone();
    if had.is_some() {
        ctx.bus.emit("github.signedOut", json!({ "reason": error.unwrap_or_else(|| "cancelled".into()) }), meta);
    }
}

pub async fn use_token(ctx: &Ctx, token: &str, meta: &EventMeta) -> ApiResult<Value> {
    cancel_flow(ctx, None, &EventMeta::default());
    adopt(ctx, token.trim(), "token", meta, &json!({})).await?;
    Ok(status(ctx))
}

async fn adopt(ctx: &Ctx, token: &str, method: &str, meta: &EventMeta, grant: &Value) -> ApiResult<()> {
    let r = HTTP
        .get(format!("{}/user", ctx.cfg.github_endpoints.api))
        .bearer_auth(token)
        .header("accept", "application/vnd.github+json")
        .header("user-agent", UA)
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .map_err(|e| conflict("GITHUB_UNREACHABLE", e.to_string()))?;
    if r.status().as_u16() == 401 {
        return Err(bad_request("GITHUB_TOKEN_INVALID", "GitHub rejected the token"));
    }
    if !r.status().is_success() {
        return Err(conflict("GITHUB_UNREACHABLE", format!("GitHub responded {}", r.status().as_u16())));
    }
    // Classic/OAuth tokens report scopes; GitHub App and fine-grained tokens don't.
    let scopes: Vec<String> = r.headers().get("x-oauth-scopes").and_then(|v| v.to_str().ok()).unwrap_or("").split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
    let u: Value = r.json().await.unwrap_or(json!({}));
    ctx.secrets.delete(REFRESH_ID);
    let state = GitHubState {
        user: GitHubUser { login: js_str(&u["login"]), name: u["name"].as_str().map(str::to_string), avatar_url: js_str(&u["avatar_url"]) },
        scopes: scopes.clone(),
        method: method.into(),
        expires_at: None,
    };
    ctx.global.write(|g| g.github = Some(state.clone()));
    let mut grant = grant.clone();
    grant["access_token"] = json!(token);
    store_token(ctx, &grant);
    *ctx.github.error.lock() = None;
    ctx.bus.emit("github.signedIn", json!({ "login": state.user.login, "method": method, "scopes": scopes }), meta);
    crate::connections::sync_github(ctx, Some(&state), meta);
    Ok(())
}

pub fn sign_out(ctx: &Ctx, meta: &EventMeta) {
    cancel_flow(ctx, None, &EventMeta::default());
    if ctx.global.read(|g| g.github.is_none()) {
        return;
    }
    ctx.secrets.delete(TOKEN_ID);
    ctx.secrets.delete(REFRESH_ID);
    ctx.global.write(|g| g.github = None);
    ctx.bus.emit("github.signedOut", json!({ "reason": "user" }), meta);
    crate::connections::sync_github(ctx, None, meta);
}

pub fn result_page(ok: bool, msg: &str) -> String {
    format!(
        r#"<!doctype html><meta charset=utf-8><title>KOY — GitHub sign-in</title>
<body style="font:15px system-ui;background:#111217;color:#e8e6e3;display:grid;place-items:center;height:100vh;margin:0">
<div style="text-align:center;max-width:380px"><div style="font-size:40px">{}</div><p>{}</p>
<p style="color:#8b8e98;font-size:13px">{}</p></div>
{}</body>"#,
        if ok { "✓" } else { "✕" },
        esc(msg),
        if ok { "You can close this tab — KOY has been updated." } else { "Close this tab and try again in KOY." },
        if ok { "<script>setTimeout(() => window.close(), 1200)</script>" } else { "" }
    )
}

/// The signed-in login, if any.
pub fn login(ctx: &Ctx) -> Option<String> {
    ctx.global.read(|g| g.github.as_ref().map(|s| s.user.login.clone()))
}

/// `j.foo?.bar` helper for callers that read GitHub objects.
pub fn s(j: &Value, path: &str) -> String {
    at_str(j, path).unwrap_or_default()
}
