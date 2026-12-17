//! Your account, in the community edition (afliz-ide-release): there's no KOY ID sign-in, licence or Afliz AI Router
//! here, and every feature is unlocked. Named access tokens for the CLI, the SDK and other tools work as in KOY IDE.
//! This file stands in for the account module of the official KOY IDE (download it at afliz.com), with the same
//! interface, so the rest of the gateway is the same code in both.
use crate::context::Ctx;
use crate::errors::{forbidden, ApiResult};
use crate::types::{AccessToken, AccountUser};
use crate::util::{now_iso, now_ms, parse_ms};
use parking_lot::Mutex;
use serde_json::{json, Value};

/// The edition's name, in the account status and the messages below.
pub const EDITION: &str = "community";
const OFFICIAL: &str = "Sign-in, KOY Pro plans and Afliz AI Router are part of the official KOY IDE (afliz.com) — this community edition has every feature unlocked and runs on your own model keys and local models";

pub const PRO_FEATURES: &[&str] = &["subagents", "access-tokens", "multi-folder", "robotics"];
pub fn feature_text(f: &str) -> &'static str {
    match f {
        "subagents" => "Sub-agents — specialists under each lead agent (Product Owner, UI/UX, Frontend, Backend, Database, Monitor, CyberSecurity …)",
        "access-tokens" => "Access tokens — use KOY from the CLI, the SDK and other tools with your own named tokens",
        "multi-folder" => "Tasks in several project folders at once",
        "robotics" => "Robotics — build robots in 3D, virtual robots and the robot builder",
        _ => "",
    }
}

#[derive(Default)]
pub struct AccountState {
    /// Called once a browser sign-in succeeds; there's none in this edition, so it's kept and never called.
    on_signed_in: Mutex<Option<std::sync::Arc<dyn Fn() + Send + Sync>>>,
}

pub(crate) fn live(ctx: &Ctx) -> bool {
    ctx.cfg.env == crate::config::KoyEnv::Production
}
/// No licence service in this edition: an empty address (KOY_LICENSE_API for one of your own).
pub(crate) fn license_api(_ctx: &Ctx) -> String {
    std::env::var("KOY_LICENSE_API").unwrap_or_default().trim_end_matches('/').to_string()
}

pub fn start(_ctx: &Ctx) {}
pub fn developer(_ctx: &Ctx) -> bool {
    false
}
/// Every feature, always.
pub fn features(_ctx: &Ctx) -> Vec<String> {
    PRO_FEATURES.iter().map(|s| s.to_string()).collect()
}
pub fn has(_ctx: &Ctx, f: &str) -> bool {
    PRO_FEATURES.contains(&f)
}
pub fn signed_in(_ctx: &Ctx) -> bool {
    false
}
pub fn check_plan(_ctx: &Ctx, _now: i64) -> bool {
    false
}
/// Every sub-agent and any number of project folders.
pub fn allowance(_ctx: &Ctx) -> (Option<Vec<String>>, Option<i64>) {
    (None, None)
}
pub fn require_subagent(_ctx: &Ctx, _key: &str) -> ApiResult<()> {
    Ok(())
}
fn folders(ctx: &Ctx) -> Vec<String> {
    ctx.global.read(|g| g.workspace_folders.clone().unwrap_or_default())
}
pub fn require_folder(ctx: &Ctx, path: &str) -> ApiResult<()> {
    if !folders(ctx).iter().any(|p| p == path) {
        ctx.global.write(|g| g.workspace_folders.get_or_insert_with(Vec::new).push(path.into()));
    }
    Ok(())
}
pub fn release_folder(ctx: &Ctx, path: &str) -> Value {
    ctx.global.write(|g| g.workspace_folders.get_or_insert_with(Vec::new).retain(|p| p != path));
    crate::types::ok()
}
pub fn require(_ctx: &Ctx, _f: &str) -> ApiResult<()> {
    Ok(())
}

pub fn status(ctx: &Ctx) -> Value {
    json!({
        "edition": EDITION, "source": null, "org": null, "policy": null, "locale": null, "notice": null,
        "signedIn": false, "user": null, "plan": EDITION, "features": features(ctx), "licenseExpires": null, "developer": false,
        "checkedAt": null, "lastError": null, "allowance": { "subagents": "all", "extraFolders": null }, "workspaceFolders": folders(ctx),
        "signingIn": false,
    })
}

pub fn signing_in(_ctx: &Ctx) -> bool {
    false
}
pub fn on_signed_in(ctx: &Ctx, f: impl Fn() + Send + Sync + 'static) {
    *ctx.account.on_signed_in.lock() = Some(std::sync::Arc::new(f));
}
pub fn cancel_sign_in(_ctx: &Ctx) {}
fn not_here() -> crate::errors::HttpError {
    forbidden("NOT_IN_COMMUNITY_EDITION", OFFICIAL)
}
pub async fn start_sign_in(_ctx: &Ctx) -> ApiResult<Value> {
    Err(not_here())
}
pub async fn complete_sign_in(_ctx: &Ctx, _id_token: &str, _refresh_token: &str, _user: AccountUser) -> Result<(), String> {
    Err(OFFICIAL.into())
}
pub fn sign_out(ctx: &Ctx) -> Value {
    status(ctx)
}
pub fn machine_id() -> Option<String> {
    None
}
pub fn install_license(_ctx: &Ctx, _token: &str) -> ApiResult<Value> {
    Err(not_here())
}
pub fn portal_link(_ctx: &Ctx) -> Value {
    json!({ "url": "https://afliz.com" })
}
pub async fn refresh(ctx: &Ctx) -> Value {
    status(ctx)
}

// ── Afliz AI Router: not in this edition (the model router itself is; it uses your own keys and local models) ──
/// The provider id Afliz AI Router would have; nothing adds it here.
pub(crate) const ROUTER_PROVIDER: &str = "shared-afliz-ai-router";
pub(crate) fn router_chosen(_ctx: &Ctx) -> bool {
    false
}
pub(crate) fn note_router_failure(_status: Option<u16>, _message: &str, _code: Option<&str>) {}
pub(crate) fn note_router_ok() {}
#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RouterRefusal {
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    pub message: String,
    pub until: i64,
}
pub(crate) fn router_refusal(_error: &str) -> Option<RouterRefusal> {
    None
}
pub(crate) fn router_refusal_any(_error: &str) -> Option<RouterRefusal> {
    None
}
/// When an allowance is back, in this computer's time: "17:00", or "Thu 3 Dec 17:00" when it isn't today.
pub(crate) fn back_at(until: i64, now: i64) -> String {
    use chrono::TimeZone;
    let (Some(u), Some(n)) = (chrono::Local.timestamp_millis_opt(until).single(), chrono::Local.timestamp_millis_opt(now).single()) else { return String::new() };
    if u.date_naive() == n.date_naive() { u.format("%H:%M").to_string() } else { u.format("%a %-d %b %H:%M").to_string() }
}
pub(crate) fn router_limit() -> Option<(String, i64)> {
    None
}
pub async fn router_status(_ctx: &Ctx) -> Value {
    json!({ "available": false, "chosen": false, "edition": EDITION, "reason": OFFICIAL })
}
pub async fn set_router_choice(ctx: &Ctx, _on: bool) -> Value {
    router_status(ctx).await
}
pub fn dismiss_router_notice(_ctx: &Ctx) {}
pub fn afliz_employee(_email: Option<&str>) -> bool {
    false
}
pub async fn plans(_ctx: &Ctx) -> Value {
    json!({ "plans": [], "billing": "off", "trialDays": null, "edition": EDITION })
}
pub fn urls(_ctx: &Ctx) -> (String, String) {
    ("https://afliz.com".into(), "https://afliz.com".into())
}

// ── access tokens: named bearer tokens for the CLI, the SDK and other tools ──
pub fn list_tokens(ctx: &Ctx) -> Vec<Value> {
    ctx.global.read(|g| g.access_tokens.clone().unwrap_or_default()).iter().map(|t| json!({ "id": t.id, "name": t.name, "createdAt": t.created_at, "lastUsed": t.last_used })).collect()
}
/// A new token — shown once; KOY keeps only its hash.
pub fn create_token(ctx: &Ctx, name: &str) -> ApiResult<Value> {
    let token = format!("koy_pat_{}", crate::util::rand_b64url(24));
    let n = crate::util::take(name.trim(), 60);
    let t = AccessToken {
        id: format!("tok-{}", crate::util::rand_hex(4)),
        name: if n.is_empty() { "token".into() } else { n.into() },
        hash: crate::util::sha256_hex(token.as_bytes()),
        created_at: now_iso(),
        last_used: None,
    };
    ctx.global.write(|g| g.access_tokens.get_or_insert_with(Vec::new).push(t.clone()));
    Ok(json!({ "id": t.id, "name": t.name, "token": token, "createdAt": t.created_at }))
}
pub fn revoke_token(ctx: &Ctx, id: &str) -> bool {
    ctx.global.write(|g| {
        let list = g.access_tokens.get_or_insert_with(Vec::new);
        let before = list.len();
        list.retain(|t| t.id != id);
        list.len() < before
    })
}
pub fn accepts_token(ctx: &Ctx, bearer: &str) -> bool {
    if !bearer.starts_with("koy_pat_") {
        return false;
    }
    let hash = crate::util::sha256_hex(bearer.as_bytes());
    let found = ctx.global.read(|g| {
        g.access_tokens.as_ref().and_then(|ts| ts.iter().find(|t| subtle::ConstantTimeEq::ct_eq(t.hash.as_bytes(), hash.as_bytes()).into()).map(|t| (t.id.clone(), t.last_used.clone())))
    });
    let Some((id, last)) = found else { return false };
    if last.as_deref().and_then(parse_ms).is_none_or(|l| now_ms() - l > 60_000) {
        ctx.global.write(|g| {
            if let Some(t) = g.access_tokens.as_mut().and_then(|ts| ts.iter_mut().find(|t| t.id == id)) {
                t.last_used = Some(now_iso());
            }
        });
    }
    true
}
