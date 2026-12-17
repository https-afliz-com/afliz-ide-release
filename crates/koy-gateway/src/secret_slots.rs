//! Secrets (API keys, tokens, client secrets) are only ever entered in a terminal — `afliz secret set <slot>`, which asks
//! for the value without echoing it — and kept in the operating system's keychain. The app never has a field for one.
//!
//!   provider:<id>             a model provider's API key (tests the connection)
//!   github:token              a GitHub personal access token (signs in)
//!   github:oauth-secret       your GitHub OAuth App's client secret
//!   jira:client-secret        your Atlassian OAuth app's client secret
//!   app:<app>:<field>         a connected app's secret field (then Connect in KOY)
//!   pipeline:<project>:<name> a secret pipeline steps get as an environment variable
//!   mcp:<server>:<NAME>       an MCP server's secret environment variable (local) or header (remote)

use crate::context::Ctx;
use crate::errors::{bad_request, forbidden, ApiResult};
use crate::events::EventMeta;
use serde_json::{json, Value};

pub fn secret_command(slot: &str) -> String {
    format!("afliz secret set {slot}")
}

/// The app's own screens (x-koy-client: app) never send a secret: they show the terminal command instead.
pub fn refuse_from_app(meta: &EventMeta, slot: &str, value: Option<&str>) -> ApiResult<()> {
    if meta.client.as_deref() == Some("app") && value.is_some_and(|v| !v.trim().is_empty()) {
        return Err(forbidden("SECRET_VIA_TERMINAL", format!("Secrets are entered in the terminal, never in the app: {}", secret_command(slot))).details(json!({ "command": secret_command(slot) })));
    }
    Ok(())
}

pub async fn set_secret(ctx: &Ctx, slot: &str, value: &str, meta: &EventMeta) -> ApiResult<Value> {
    if meta.client.as_deref() != Some("cli") {
        return Err(forbidden("SECRET_VIA_TERMINAL", format!("Set secrets from a terminal: {}", secret_command(slot))).details(json!({ "command": secret_command(slot) })));
    }
    let mut parts = slot.splitn(3, ':');
    let (kind, a, b) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let done = |message: String| {
        ctx.bus.emit("secret.changed", json!({ "slot": slot }), meta);
        Ok(json!({ "ok": true, "message": message }))
    };
    match kind {
        "provider" => {
            let r = crate::models::update_provider(ctx, a, crate::models::UpdateProviderRequest { api_key: Some(value.to_string()), endpoint: None, name: None }, meta).await?;
            return done(format!("{}: key {} — {}", r.name, if value.trim().is_empty() { "removed" } else { "saved in the keychain" }, r.status));
        }
        "github" if a == "token" => {
            let g = crate::github::use_token(ctx, value, meta).await?;
            return done(format!("GitHub: signed in{}", g["user"]["login"].as_str().map(|l| format!(" as @{l}")).unwrap_or_default()));
        }
        "github" if a == "oauth-secret" => {
            crate::github::set_client_secret(ctx, value);
            return done("GitHub OAuth App: client secret saved in the keychain".into());
        }
        "jira" if a == "client-secret" => {
            crate::jira::set_client_secret(ctx, value);
            return done("Jira: client secret saved in the keychain".into());
        }
        "app" if !a.is_empty() && !b.is_empty() => {
            let m = crate::connections::set_secret_field(ctx, a, b, value)?;
            return done(m);
        }
        "mcp" if !a.is_empty() && !b.is_empty() => {
            let m = crate::mcp::set_secret(ctx, a, b, value, meta).await?;
            return done(m);
        }
        "pipeline" if !a.is_empty() && !b.is_empty() => {
            ctx.projects.get(a)?;
            crate::pipelines::set_secret(ctx, b, Some(value))?;
            return done(format!("Pipeline secret {b}: {}", if value.trim().is_empty() { "removed" } else { "saved in the keychain" }));
        }
        _ => {}
    }
    Err(bad_request("UNKNOWN_SECRET", format!("No secret called \"{slot}\". Examples: provider:deepseek, github:token, jira:client-secret, app:<app>:<field>, mcp:<server>:<NAME>, pipeline:<project>:<name>")))
}
