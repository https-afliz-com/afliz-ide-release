//! Apps Connectivity incl. OS-scoped shell integrations (PRD-09, PRD-16). Each connect authenticates against the
//! service (or the local tool) and reports who KOY is connected as; credentials only persist after a successful check.

use crate::context::Ctx;
use crate::errors::{bad_request, conflict, not_found, ApiResult};
use crate::events::EventMeta;
use crate::seed::{AppDef, APP_DEFS, REMOVED_APPS};
use crate::types::{AppState, GitHubState};
use crate::util::now_iso;
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// Apps removed from KOY: forget their state and delete their stored credentials. Slack and Google sign-in, too.
pub fn init(ctx: &Ctx) {
    let mut changed = false;
    for (key, fields) in REMOVED_APPS {
        if ctx.global.read(|g| g.apps.contains_key(*key)) {
            ctx.global.write_quiet(|g| g.apps.remove(*key));
            changed = true;
        }
        for f in *fields {
            let id = format!("app:{key}:{f}");
            if ctx.secrets.has(&id) {
                ctx.secrets.delete(&id);
            }
        }
    }
    for id in ["slack:userToken", "slack:refreshToken", "slack:clientSecret", "google:refreshToken", "google:clientSecret"] {
        if ctx.secrets.has(id) {
            ctx.secrets.delete(id);
        }
    }
    ctx.global.write_quiet(|g| {
        for k in ["slack", "google", "feedbackOutbox"] {
            if g.extra.remove(k).is_some() {
                changed = true;
            }
        }
        for k in ["slackChannel", "slackClientId", "slackCommands", "googleClientId", "feedbackUrl"] {
            if g.settings.extra.remove(k).is_some() {
                changed = true;
            }
        }
    });
    if changed {
        ctx.global.save();
    }
}

fn def(key: &str) -> ApiResult<&'static AppDef> {
    APP_DEFS.iter().find(|a| a.key == key).ok_or_else(|| not_found("App", key))
}
fn secret_id(app: &str, field: &str) -> String {
    format!("app:{app}:{field}")
}

pub fn is_connected(ctx: &Ctx, key: &str) -> bool {
    ctx.global.read(|g| g.apps.get(key).is_some_and(|a| a.connected)) && (key != "github" || github_signed_in(ctx).is_some())
}
fn github_signed_in(ctx: &Ctx) -> Option<GitHubState> {
    crate::github::token(ctx).and_then(|_| ctx.global.read(|g| g.github.clone()))
}
pub fn shell_key(ctx: &Ctx) -> &'static str {
    if ctx.cfg.platform == "win32" { "powershell" } else { "terminal" }
}
pub fn find_key(q: &str) -> Option<String> {
    let n = q.trim().to_lowercase();
    if n.is_empty() {
        return None;
    }
    APP_DEFS.iter().find(|a| a.key == n || a.name.to_lowercase().contains(&n)).map(|a| a.key.clone())
}
fn attachments(d: &AppDef) -> Vec<String> {
    if d.used_in.starts_with("Not yet used") { vec![] } else { vec![d.used_in.clone()] }
}
pub fn is_secret_field(app: &str, field: &str) -> bool {
    def(app).is_ok_and(|d| d.fields.iter().any(|x| x.key == field && x.secret))
}
/// One secret field of an app, set from the terminal (afliz secret set app:<app>:<field>); Connect then uses it.
pub fn set_secret_field(ctx: &Ctx, app: &str, field: &str, value: &str) -> ApiResult<String> {
    let d = def(app)?;
    let Some(f) = d.fields.iter().find(|x| x.key == field && x.secret) else {
        let names: Vec<&str> = d.fields.iter().filter(|x| x.secret).map(|x| x.key.as_str()).collect();
        return Err(bad_request("NOT_A_SECRET_FIELD", format!("{} has no secret field \"{field}\" ({})", d.name, if names.is_empty() { "none".into() } else { names.join(", ") })));
    };
    if value.trim().is_empty() {
        ctx.secrets.delete(&secret_id(app, field));
    } else {
        let _ = ctx.secrets.set(&secret_id(app, field), value.trim());
    }
    Ok(format!("{}: {} {} — finish with Connect in KOY", d.name, f.label, if value.trim().is_empty() { "removed" } else { "saved" }))
}

/// Display names that depend on the OS (Mail → Apple Mail / Outlook).
fn display_name(ctx: &Ctx, d: &AppDef) -> String {
    if d.key == "mail" {
        let c = ctx.mail.client();
        return if c == "default mail client" { "Mail (default client)".into() } else { c.into() };
    }
    d.name.clone()
}

fn to_app(ctx: &Ctx, d: &AppDef) -> Value {
    let st = ctx.global.read(|g| g.apps.get(&d.key).cloned());
    let applies = d.os_scope.is_none() || (d.os_scope.as_deref() == Some("win32")) == (ctx.cfg.platform == "win32");
    let connected = is_connected(ctx, &d.key);
    let gh = if d.key == "github" { github_signed_in(ctx) } else { None };
    let st_ = st.clone().unwrap_or_default();
    json!({
        "key": d.key, "name": display_name(ctx, d), "icon": d.icon, "usedIn": d.used_in, "perms": d.perms, "auth": d.auth, "fields": d.fields,
        "config": st_.config.clone().unwrap_or_default(),
        "secretsSet": d.fields.iter().filter(|f| f.secret && ctx.secrets.has(&secret_id(&d.key, &f.key))).map(|f| f.key.clone()).collect::<Vec<_>>(),
        "connected": connected, "grantedPerms": st_.granted_perms, "attachments": if connected { attachments(d) } else { vec![] },
        "account": gh.map(|g| format!("@{}", g.user.login)).or_else(|| st_.account.clone().flatten()),
        "lastError": st_.last_error.clone().flatten(), "verifiedAt": st_.verified_at.clone().flatten(),
        "osScope": d.os_scope, "recommendedForThisOS": d.os_scope.is_some() && applies,
    })
}
/// OS-scoped integrations only appear on their own OS: PowerShell on Windows, Terminal on macOS/Linux.
fn for_this_os(ctx: &Ctx, d: &AppDef) -> bool {
    d.os_scope.is_none() || (d.os_scope.as_deref() == Some("win32")) == (ctx.cfg.platform == "win32")
}
/// Apps only some computers have: the Browser is the Researcher's (Afliz signature).
fn visible(ctx: &Ctx, key: &str) -> bool {
    key != "browser" || ctx.signature.has("research")
}
pub fn list(ctx: &Ctx) -> Vec<Value> {
    APP_DEFS.iter().filter(|d| for_this_os(ctx, d) && visible(ctx, &d.key)).map(|d| to_app(ctx, d)).collect()
}
pub fn get(ctx: &Ctx, key: &str) -> ApiResult<Value> {
    Ok(to_app(ctx, def(key)?))
}
pub fn granted(ctx: &Ctx, key: &str) -> Vec<String> {
    ctx.global.read(|g| g.apps.get(key).map(|a| a.granted_perms.clone()).unwrap_or_default())
}

/// Stored credentials for an app, secrets decrypted — for server-side use only.
pub fn credentials(ctx: &Ctx, key: &str) -> BTreeMap<String, String> {
    let Ok(d) = def(key) else { return BTreeMap::new() };
    let mut out = ctx.global.read(|g| g.apps.get(key).and_then(|a| a.config.clone()).unwrap_or_default());
    for f in d.fields.iter().filter(|f| f.secret) {
        if let Some(v) = ctx.secrets.get(&secret_id(key, &f.key)) {
            out.insert(f.key.clone(), v);
        }
    }
    out
}

async fn run_out(cmd: &str, args: &[&str], ms: u64) -> Result<String, String> {
    let mut c = tokio::process::Command::new(cmd);
    c.args(args).kill_on_drop(true);
    let out = tokio::time::timeout(std::time::Duration::from_millis(ms), c.output()).await.map_err(|_| format!("{cmd} timed out"))?.map_err(|e| e.to_string())?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() { format!("exit {}", out.status.code().unwrap_or(1)) } else { err });
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Real verification per app: each call reports who/what KOY is connected as.
async fn verify(ctx: &Ctx, key: &str, creds: &BTreeMap<String, String>) -> Result<Option<String>, String> {
    match key {
        "terminal" => {
            let shell = std::env::var("SHELL").unwrap_or_else(|_| if ctx.cfg.platform == "darwin" { "/bin/zsh".into() } else { "/bin/bash".into() });
            let out = run_out(&shell, &["-c", "echo \"$0 $ZSH_VERSION$BASH_VERSION\""], 5000).await.map_err(|e| format!("Could not start {shell}: {e}"))?;
            let a = crate::re!(r"^.*/").replace(out.trim(), "").into_owned();
            Ok(Some(if a.is_empty() { shell } else { a }))
        }
        "browser" => {
            let path = creds.get("path").filter(|p| !p.is_empty()).cloned();
            let bin = crate::browser::find_browser(ctx.cfg.platform, path.as_deref())
                .ok_or_else(|| if let Some(p) = &path { format!("{p} was not found") } else { "No Chrome, Edge, Brave or Chromium found on this computer — install one, or set its program path".into() })?;
            Ok(Some(crate::browser::browser_version(&bin).await?))
        }
        "filesystem" => {
            let home = crate::util::home_dir();
            std::fs::read_dir(&home).map_err(|e| e.to_string())?;
            Ok(Some(home.to_string_lossy().into_owned()))
        }
        "powershell" => {
            for exe in ["pwsh", "powershell"] {
                if let Ok(v) = run_out(exe, &["-NoProfile", "-NonInteractive", "-Command", "$PSVersionTable.PSVersion.ToString()"], 10_000).await {
                    return Ok(Some(format!("{exe} {}", v.trim())));
                }
            }
            Err("PowerShell was not found on this machine".into())
        }
        "mail" => crate::mail::verify(ctx).await.map(Some),
        _ => Ok(None),
    }
}

pub async fn connect(ctx: &Ctx, key: &str, granted: Vec<String>, incoming: BTreeMap<String, String>, meta: &EventMeta) -> ApiResult<Value> {
    let d = def(key)?;
    if d.os_scope.is_some() && (d.os_scope.as_deref() == Some("win32")) != (ctx.cfg.platform == "win32") {
        return Err(bad_request("WRONG_OS_INTEGRATION", format!("{} is not available on this operating system", d.name)));
    }
    let missing: Vec<&str> = d.perms.iter().filter(|p| p.required && !granted.contains(&p.key)).map(|p| p.label.as_str()).collect();
    if !granted.iter().any(|g| d.perms.iter().any(|p| &p.key == g)) {
        return Err(bad_request("NO_PERMISSIONS", format!("Grant at least one permission to connect {}", d.name)));
    }
    if !missing.is_empty() {
        return Err(bad_request("REQUIRED_SCOPES_MISSING", format!("Required permissions not granted: {}", missing.join("; "))));
    }
    if d.auth == "github" && github_signed_in(ctx).is_none() {
        return Err(conflict("GITHUB_SIGN_IN_REQUIRED", "Sign in with GitHub first"));
    }
    // Merge new values over stored ones (blank secret = keep stored), check required fields, then verify live.
    let mut creds = credentials(ctx, key);
    for f in &d.fields {
        if let Some(v) = incoming.get(&f.key).map(|v| v.trim().to_string()) {
            if !v.is_empty() || !f.secret {
                creds.insert(f.key.clone(), v);
            }
        }
        if f.kind == "url" {
            if let Some(v) = creds.get(&f.key).filter(|v| !v.is_empty()) {
                if !crate::re!(r"^https?://").is_match(v) {
                    return Err(bad_request("INVALID_URL", format!("{} must start with http:// or https://", f.label)));
                }
            }
        }
    }
    let empty: Vec<&str> = d.fields.iter().filter(|f| f.required && creds.get(&f.key).is_none_or(|v| v.is_empty())).map(|f| f.label.as_str()).collect();
    if !empty.is_empty() {
        return Err(bad_request("CREDENTIALS_REQUIRED", format!("Fill in: {}", empty.join(", "))));
    }
    let account = match verify(ctx, key, &creds).await {
        Ok(a) => a,
        Err(msg) => {
            ctx.bus.emit("connection.failed", json!({ "app": key, "error": msg }), meta);
            return Err(bad_request("CONNECTION_FAILED", msg));
        }
    };
    for f in d.fields.iter().filter(|f| f.secret) {
        if let Some(v) = creds.get(&f.key).filter(|v| !v.is_empty()) {
            let _ = ctx.secrets.set(&secret_id(key, &f.key), v);
        }
    }
    let config: BTreeMap<String, String> = d.fields.iter().filter(|f| !f.secret).filter_map(|f| creds.get(&f.key).filter(|v| !v.is_empty()).map(|v| (f.key.clone(), v.clone()))).collect();
    let perms: Vec<String> = granted.into_iter().filter(|g| d.perms.iter().any(|p| &p.key == g)).collect();
    ctx.global.write(|g| {
        g.apps.insert(
            key.into(),
            AppState { connected: true, granted_perms: perms.clone(), config: Some(config), account: Some(account.clone()), last_error: Some(None), verified_at: Some(Some(now_iso())) },
        );
    });
    ctx.bus.emit("connection.connected", json!({ "app": key, "scopes": perms, "account": account }), meta);
    Ok(to_app(ctx, d))
}

/// Re-run the live check with the stored credentials.
pub async fn test(ctx: &Ctx, key: &str, meta: &EventMeta) -> ApiResult<Value> {
    let d = def(key)?;
    if d.auth == "github" {
        return Ok(match github_signed_in(ctx) {
            Some(gh) => json!({ "ok": true, "account": format!("@{}", gh.user.login), "message": format!("Signed in to GitHub as @{}", gh.user.login) }),
            None => json!({ "ok": false, "account": null, "message": "Not signed in to GitHub" }),
        });
    }
    let st = ctx.global.read(|g| g.apps.get(key).cloned());
    let Some(st) = st.filter(|s| s.connected) else { return Ok(json!({ "ok": false, "account": null, "message": format!("{} is not connected", d.name) })) };
    match verify(ctx, key, &credentials(ctx, key)).await {
        Ok(account) => {
            ctx.global.write(|g| {
                if let Some(a) = g.apps.get_mut(key) {
                    a.account = Some(account.clone());
                    a.last_error = Some(None);
                    a.verified_at = Some(Some(now_iso()));
                }
            });
            ctx.bus.emit("connection.verified", json!({ "app": key, "account": account }), meta);
            Ok(json!({ "ok": true, "account": account, "message": format!("Connected as {}", account.unwrap_or_default()) }))
        }
        Err(e) => {
            ctx.global.write(|g| {
                if let Some(a) = g.apps.get_mut(key) {
                    a.last_error = Some(Some(e.clone()));
                }
            });
            ctx.bus.emit("connection.failed", json!({ "app": key, "error": e }), meta);
            Ok(json!({ "ok": false, "account": st.account.flatten(), "message": e }))
        }
    }
}

/// Disconnect removes workflow/notification attachments and deletes stored credentials.
pub fn disconnect(ctx: &Ctx, key: &str, confirm: bool, meta: &EventMeta) -> ApiResult<()> {
    let d = def(key)?;
    if !ctx.global.read(|g| g.apps.get(key).is_some_and(|a| a.connected)) {
        return Ok(());
    }
    let att = attachments(d);
    if !confirm {
        return Err(conflict("CONFIRMATION_REQUIRED", format!("Disconnecting {} will stop: {}.", d.name, if att.is_empty() { "nothing currently attached".into() } else { att.join(", ") }))
            .details(json!({ "attachments": att })));
    }
    for f in d.fields.iter().filter(|f| f.secret) {
        ctx.secrets.delete(&secret_id(key, &f.key));
    }
    ctx.global.write(|g| g.apps.remove(key));
    ctx.bus.emit("connection.disconnected", json!({ "app": key, "removedAttachments": att }), meta);
    Ok(())
}

/// GitHub sign-in/out drives the GitHub app's connection state.
pub fn sync_github(ctx: &Ctx, state: Option<&GitHubState>, meta: &EventMeta) {
    match state {
        Some(s) => {
            let st = ctx.global.write(|g| {
                let st = g.apps.entry("github".into()).or_insert_with(|| AppState { connected: true, granted_perms: vec!["read".into(), "branches".into()], ..Default::default() });
                st.connected = true;
                st.account = Some(Some(format!("@{}", s.user.login)));
                st.last_error = Some(None);
                st.verified_at = Some(Some(now_iso()));
                if s.scopes.iter().any(|x| x == "read:org") && !st.granted_perms.iter().any(|p| p == "checks") {
                    st.granted_perms.push("checks".into());
                }
                st.clone()
            });
            ctx.bus.emit("connection.connected", json!({ "app": "github", "scopes": st.granted_perms, "account": st.account.flatten() }), meta);
        }
        None => {
            if ctx.global.read(|g| g.apps.contains_key("github")) {
                ctx.global.write(|g| g.apps.remove("github"));
                ctx.bus.emit("connection.disconnected", json!({ "app": "github", "removedAttachments": ["Source control"] }), meta);
            }
        }
    }
}
