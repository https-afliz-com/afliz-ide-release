//! Providers, models, per-model policy, routing-profile resolution and the model router. PRD-06, 17, 20–23, 26.

use crate::context::Ctx;
use crate::errors::{bad_request, conflict, not_found, ApiResult, HttpError};
use crate::events::EventMeta;
use crate::llm::{self, Completion, CompletionInput, ProviderError};
use crate::routing::{self, complexity, fits_memory, fmt_cost, fmt_latency, score, traits, TaskTraits, Traits};
use crate::seed::{self, profile_by_key, provider_type, DEMO_POLICIES, PROFILES};
use crate::types::*;
use crate::util::{now_iso, now_ms};
use parking_lot::Mutex;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use tokio_util::sync::CancellationToken;

#[derive(Default)]
pub struct ModelsState {
    warmed_at: Mutex<HashMap<String, i64>>,
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LlmResult {
    pub text: String,
    pub model_id: String,
    pub stub: bool,
    /// The conversation's images were left out (the model can't see images).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub images_dropped: bool,
}

/// Old roster names → today's agents, so existing "Allowed for" policies keep working.
fn renamed(x: &str) -> &'static [&'static str] {
    match x {
        "planner" => &["plan"],
        "coder" => &["implement"],
        "tester" => &["verify"],
        "security" | "security reviewer" => &["review"],
        _ => &[],
    }
}

/// On start: bring old data up to date; real installs drop the demo seed and mirror what Ollama has installed.
pub fn init(ctx: &Ctx) {
    if ctx.global.write_quiet(seed::migrate_global) {
        ctx.global.save();
    }
    if ctx.cfg.env != crate::config::KoyEnv::Sandbox && !ctx.cfg.stub_llm {
        drop_demo_data(ctx);
        sync_local_models(ctx);
    }
}

/// One-time: real installs drop the demo seed — example policies and key-less example cloud providers.
fn drop_demo_data(ctx: &Ctx) {
    let done = ctx.global.read(|g| g.migrations.as_ref().is_some_and(|m| m.iter().any(|x| x == "real-data-v1")));
    if done {
        return;
    }
    let keyless: Vec<String> = ctx.global.read(|g| {
        g.providers.iter().filter(|p| ["anthropic", "openai"].contains(&p.id.as_str())).map(|p| p.id.clone()).collect()
    });
    let gone: Vec<String> = keyless.into_iter().filter(|id| !ctx.secrets.has(&format!("provider:{id}"))).collect();
    ctx.global.write(|g| {
        for m in g.models.iter_mut() {
            m.policies.retain(|p| !DEMO_POLICIES.contains(&p.text.as_str()));
        }
        g.providers.retain(|p| !gone.contains(&p.id));
        g.models.retain(|m| !gone.contains(&m.provider_id));
        if let Some(sel) = g.settings.selected_model_id.clone() {
            if sel != AUTO_MODEL && !g.models.iter().any(|m| m.id == sel) {
                g.settings.selected_model_id = Some(AUTO_MODEL.into());
            }
        }
        g.migrations.get_or_insert_with(Vec::new).push("real-data-v1".into());
    });
}

/// Mirror what Ollama actually has installed: new pulls appear (on), deleted ones disappear. Local endpoints only.
pub fn sync_local_models(ctx: &Ctx) -> (Vec<String>, Vec<String>) {
    if ctx.cfg.env == crate::config::KoyEnv::Sandbox || ctx.cfg.stub_llm {
        return (vec![], vec![]); // demo data is never touched
    }
    let Some(p) = ctx.global.read(|g| g.providers.iter().find(|x| x.kind_type == "ollama").cloned()) else { return (vec![], vec![]) };
    if !crate::re!(r"^https?://(127\.0\.0\.1|localhost)(:|/|$)").is_match(p.endpoint.as_deref().unwrap_or("http://127.0.0.1")) {
        return (vec![], vec![]);
    }
    let installed = crate::local_models::installed_ollama_models(&ctx.cfg.ollama_models_dir);
    let names: std::collections::HashSet<String> = installed.iter().map(|m| m.name.clone()).collect();
    let (added, removed) = ctx.global.write_quiet(|g| {
        let mut added = vec![];
        let mut removed = vec![];
        for m in &installed {
            if !g.models.iter().any(|x| x.remote() == m.name && x.provider_id == p.id) {
                g.models.push(Model { id: m.name.clone(), name: crate::local_models::pretty_model_name(&m.name), kind: "local".into(), provider_id: p.id.clone(), active: true, policies: vec![], remote_id: None });
                added.push(m.name.clone());
            }
        }
        g.models.retain(|x| {
            let keep = x.provider_id != p.id || names.contains(x.remote());
            if !keep {
                removed.push(x.id.clone());
            }
            keep
        });
        (added, removed)
    });
    if !added.is_empty() || !removed.is_empty() {
        ctx.global.save();
    }
    (added, removed)
}

fn to_provider(ctx: &Ctx, p: &ProviderRec) -> Provider {
    Provider {
        id: p.id.clone(),
        kind_type: p.kind_type.clone(),
        name: p.name.clone(),
        kind: p.kind.clone(),
        status: p.status.clone(),
        data_transfer_allowed: if p.kind == "local" { None } else { p.data_transfer_allowed },
        endpoint: p.endpoint.clone(),
        has_key: ctx.secrets.has(&format!("provider:{}", p.id)),
        last_error: p.last_error.clone(),
        checked_at: p.checked_at.clone(),
    }
}
pub fn provider_rec(ctx: &Ctx, id: &str) -> Option<ProviderRec> {
    ctx.global.read(|g| g.providers.iter().find(|x| x.id == id).cloned())
}
fn provider(ctx: &Ctx, id: &str) -> ApiResult<ProviderRec> {
    provider_rec(ctx, id).ok_or_else(|| not_found("Provider", id))
}
fn update_provider_rec(ctx: &Ctx, id: &str, f: impl FnOnce(&mut ProviderRec)) {
    ctx.global.write(|g| {
        if let Some(p) = g.providers.iter_mut().find(|x| x.id == id) {
            f(p);
        }
    });
}
pub fn get_provider(ctx: &Ctx, id: &str) -> ApiResult<Provider> {
    Ok(to_provider(ctx, &provider(ctx, id)?))
}
pub fn list_providers(ctx: &Ctx) -> Vec<Provider> {
    let ps = ctx.global.read(|g| g.providers.clone());
    ps.iter().map(|p| to_provider(ctx, p)).collect()
}
pub fn find_provider(ctx: &Ctx, q: &str) -> Option<ProviderRec> {
    let n = q.trim().to_lowercase();
    ctx.global.read(|g| g.providers.iter().find(|p| p.id.to_lowercase() == n || p.name.to_lowercase().contains(&n)).cloned())
}

/// MLX (mlx-lm) runs on macOS on Apple silicon only; elsewhere the provider type is hidden and refused.
pub fn mlx_supported() -> bool {
    cfg!(all(target_os = "macos", target_arch = "aarch64")) || std::env::var("KOY_MLX_SUPPORTED").is_ok_and(|v| v == "1")
}

/// GET /providers/types: every provider type this computer can add, with its defaults (MLX only on Apple silicon).
pub fn provider_types() -> Vec<Value> {
    PROVIDER_TYPES
        .iter()
        .filter(|t| **t != "mlx" || mlx_supported())
        .filter_map(|t| provider_type(t).map(|d| json!({ "type": t, "name": d.name, "kind": d.kind, "needsKey": d.needs_key, "defaultEndpoint": d.default_endpoint })))
        .collect()
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct AddProviderRequest {
    #[serde(rename = "type")]
    pub kind_type: String,
    pub name: Option<String>,
    pub api_key: Option<String>,
    pub endpoint: Option<String>,
    pub data_transfer_allowed: Option<bool>,
}

pub fn add_provider(ctx: &Ctx, req: AddProviderRequest, meta: &EventMeta) -> ApiResult<Provider> {
    let t = provider_type(&req.kind_type).ok_or_else(|| crate::errors::validation(format!("type: Invalid option: expected one of {}", PROVIDER_TYPES.join("|"))))?;
    if req.kind_type == "mlx" && !mlx_supported() {
        return Err(bad_request("MLX_UNSUPPORTED", "MLX runs only on macOS on Apple silicon — use Ollama, LM Studio or a llama.cpp server (custom provider) here"));
    }
    // A key-less provider is added as 'not-configured': its key comes from the terminal (afliz secret set provider:<id>).
    if t.needs_endpoint && req.endpoint.as_deref().unwrap_or("").is_empty() && t.default_endpoint.is_none() {
        return Err(bad_request("ENDPOINT_REQUIRED", format!("{} needs an endpoint URL", t.name)));
    }
    if t.kind == "cloud" && req.data_transfer_allowed.is_none() {
        return Err(bad_request("DATA_TRANSFER_CHOICE_REQUIRED", "Choose whether KOY may send workspace data to this provider (PRD-21)"));
    }
    let exists = ctx.global.read(|g| g.providers.iter().any(|p| p.id == req.kind_type));
    let mut id = req.kind_type.clone();
    if exists {
        if req.kind_type != "custom" {
            return Err(conflict("PROVIDER_EXISTS", format!("{} is already connected", t.name)));
        }
        id = ctx.global.write(|g| {
            g.seq += 1;
            format!("custom-{}", g.seq)
        });
    }
    let endpoint = req.endpoint.as_deref().map(str::trim).filter(|e| !e.is_empty()).map(str::to_string).or_else(|| t.default_endpoint.clone());
    let rec = ProviderRec {
        id: id.clone(),
        kind_type: req.kind_type.clone(),
        name: req.name.clone().unwrap_or_else(|| t.name.clone()),
        kind: t.kind.clone(),
        status: if t.needs_key { "connected".into() } else { "no-key-needed".into() },
        data_transfer_allowed: if t.kind == "local" { None } else { Some(req.data_transfer_allowed.unwrap_or(false)) },
        endpoint,
        last_error: None,
        checked_at: None,
    };
    if let Some(k) = req.api_key.as_deref().filter(|k| !k.is_empty()) {
        let _ = ctx.secrets.set(&format!("provider:{id}"), k);
    }
    ctx.global.write(|g| {
        if rec.kind_type == crate::claude_code::PROVIDER {
            g.claude_code_removed = None;
        }
        g.providers.push(rec.clone());
        for (mid, mname) in &t.models {
            if !g.models.iter().any(|m| &m.id == mid) {
                g.models.push(Model { id: mid.clone(), name: mname.clone(), kind: t.kind.clone(), provider_id: id.clone(), active: t.kind == "cloud", policies: vec![], remote_id: None });
            }
        }
    });
    ctx.bus.emit("provider.added", json!({ "providerId": id, "type": req.kind_type }), meta);
    Ok(to_provider(ctx, &rec))
}

/// A model server an organization shares through the account portal (policy.sharedModels, GET /api/portal/me/models).
#[derive(Debug, Clone, PartialEq)]
pub struct SharedModels {
    pub org_id: String,
    pub org: String,
    pub name: String,
    pub base_url: String,
    pub api_key: String,
    pub models: Vec<String>,
    /// Names to show for some of `models` (Afliz AI Router's, from its model list); the id otherwise.
    pub labels: std::collections::BTreeMap<String, String>,
}

/// Providers the portal shares have ids `shared-<org>-<name>`; KOY adds, updates and removes them itself.
pub const SHARED_PREFIX: &str = "shared-";

/// The portal's answer: the servers with an http(s) base URL and at least one model.
pub fn read_shared_models(j: &Value) -> Vec<SharedModels> {
    let Some(a) = j["models"].as_array() else { return vec![] };
    a.iter()
        .filter_map(|m| {
            let base_url = m["baseUrl"].as_str()?.trim().trim_end_matches('/').to_string();
            if !(base_url.starts_with("https://") || base_url.starts_with("http://")) {
                return None;
            }
            let models: Vec<String> = m["models"].as_array()?.iter().filter_map(|x| x.as_str()).map(str::trim).filter(|x| !x.is_empty()).map(String::from).collect();
            (!models.is_empty()).then(|| SharedModels {
                org_id: js_str(&m["orgId"]),
                org: m["orgName"].as_str().unwrap_or("your organization").into(),
                name: m["name"].as_str().map(str::trim).filter(|n| !n.is_empty()).unwrap_or("Shared models").into(),
                base_url,
                api_key: m["apiKey"].as_str().unwrap_or("").trim().into(),
                models,
                labels: Default::default(),
            })
        })
        .collect()
}

fn js_str(v: &Value) -> String {
    v.as_str().map(str::to_string).unwrap_or_else(|| if v.is_null() { String::new() } else { v.to_string() })
}

pub fn shared_id(s: &SharedModels) -> String {
    let slug: String = format!("{}-{}", s.org_id, s.name).to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    format!("{SHARED_PREFIX}{}", crate::re!(r"-+").replace_all(slug.trim_matches('-'), "-"))
}

/// Make the providers match what the portal shares: each server an OpenAI-compatible (`custom`) provider with its key
/// in the keychain and its models active; servers the portal no longer shares are removed. `[]` removes them all
/// (signed out, or the organization stopped sharing).
pub fn apply_shared_models(ctx: &Ctx, shared: &[SharedModels]) {
    let meta = EventMeta::default();
    let ids: Vec<String> = shared.iter().map(shared_id).collect();
    let gone: Vec<String> = ctx.global.read(|g| g.providers.iter().filter(|p| p.id.starts_with(SHARED_PREFIX) && !ids.contains(&p.id)).map(|p| p.id.clone()).collect());
    for id in &gone {
        ctx.global.write(|g| {
            g.models.retain(|m| &m.provider_id != id);
            g.providers.retain(|p| &p.id != id);
        });
        ctx.secrets.delete(&format!("provider:{id}"));
        ctx.bus.emit("provider.removed", json!({ "providerId": id, "shared": true }), &meta);
    }
    for (s, id) in shared.iter().zip(&ids) {
        let key = if s.api_key.is_empty() { "-" } else { &s.api_key };
        if ctx.secrets.get(&format!("provider:{id}")).as_deref() != Some(key) {
            let _ = ctx.secrets.set(&format!("provider:{id}"), key);
        }
        let added = ctx.global.write(|g| {
            // Afliz AI Router goes by its own name; an organization's server by its name and the organization's
            let router = id == crate::account::ROUTER_PROVIDER;
            let rec = ProviderRec {
                id: id.clone(),
                kind_type: "custom".into(),
                name: if router { crate::router::AFLIZ.into() } else { format!("{} ({})", s.name, s.org) },
                kind: "cloud".into(),
                status: "connected".into(),
                // the organization chose this server for its members
                data_transfer_allowed: Some(true),
                endpoint: Some(s.base_url.clone()),
                last_error: None,
                checked_at: None,
            };
            let added = match g.providers.iter_mut().find(|p| &p.id == id) {
                Some(p) => {
                    p.name = rec.name;
                    p.endpoint = rec.endpoint;
                    p.data_transfer_allowed = rec.data_transfer_allowed;
                    false
                }
                None => {
                    g.providers.push(rec);
                    true
                }
            };
            // its models: the model's own id unless another provider already has it
            g.models.retain(|m| &m.provider_id != id || s.models.iter().any(|x| x == m.remote()) || (router && crate::afliz_auto::is_auto(m)));
            let label = |remote: &String| s.labels.get(remote).cloned().unwrap_or_else(|| if router { crate::router::AFLIZ.into() } else { remote.clone() });
            for remote in &s.models {
                if let Some(m) = g.models.iter_mut().find(|m| &m.provider_id == id && m.remote() == remote) {
                    m.name = label(remote);
                    continue;
                }
                let local = if g.models.iter().any(|m| &m.id == remote) { format!("{id}/{remote}") } else { remote.clone() };
                g.models.push(Model { id: local.clone(), name: label(remote), kind: "cloud".into(), provider_id: id.clone(), active: true, policies: vec![], remote_id: (&local != remote).then(|| remote.clone()) });
            }
            // Afliz AI Router's auto: the one candidate KOY Router ranks for it (afliz_auto.rs)
            if router && !g.models.iter().any(crate::afliz_auto::is_auto) {
                g.models.push(Model { id: crate::afliz_auto::MODEL_ID.into(), name: crate::afliz_auto::NAME.into(), kind: "cloud".into(), provider_id: id.clone(), active: true, policies: vec![], remote_id: Some(crate::afliz_auto::REMOTE.into()) });
            }
            added
        });
        ctx.bus.emit(if added { "provider.added" } else { "provider.updated" }, json!({ "providerId": id, "type": "custom", "shared": true }), &meta);
    }
}

/// Remove one provider the portal shares (Afliz AI Router, switched off), its models and its key; the others stay.
pub fn remove_shared_provider(ctx: &Ctx, id: &str) {
    let had = ctx.global.write(|g| {
        let had = g.providers.iter().any(|p| p.id == id);
        g.models.retain(|m| m.provider_id != id);
        g.providers.retain(|p| p.id != id);
        had
    });
    ctx.secrets.delete(&format!("provider:{id}"));
    if had {
        ctx.bus.emit("provider.removed", json!({ "providerId": id, "shared": true }), &EventMeta::default());
    }
}

/// Agent names whose profile currently resolves to this model (PRD-22/26), in every open project.
pub fn agents_using_model(ctx: &Ctx, model_id: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for rt in ctx.projects.all() {
        for a in crate::agents::using_model(ctx, Some(&rt), model_id) {
            if !out.contains(&a) {
                out.push(a);
            }
        }
    }
    out
}

fn removal_warning(ctx: &Ctx, p: &ProviderRec) -> Option<Value> {
    let (models, sel) = ctx.global.read(|g| {
        let ms: Vec<Model> = g.models.iter().filter(|m| m.provider_id == p.id && m.active).cloned().collect();
        let sel = ms.iter().any(|m| Some(&m.id) == g.settings.selected_model_id.as_ref());
        (ms, sel)
    });
    if models.is_empty() {
        return None;
    }
    let mut agents: Vec<String> = vec![];
    for m in &models {
        for a in agents_using_model(ctx, &m.id) {
            if !agents.contains(&a) {
                agents.push(a);
            }
        }
    }
    let names: Vec<String> = models.iter().map(|m| m.name.clone()).collect();
    let message = format!(
        "Removing {} deactivates {}. Dependent tasks or chat sessions will need to switch model.{}{}",
        p.name,
        names.join(", "),
        if agents.is_empty() { String::new() } else { format!(" Assigned agents: {}.", agents.join(", ")) },
        if sel { " This is the model currently selected in Chat." } else { "" }
    );
    Some(json!({ "models": names, "agents": agents, "selectedInChat": sel, "message": message }))
}
pub fn removal_warning_for(ctx: &Ctx, id: &str) -> ApiResult<Option<Value>> {
    Ok(removal_warning(ctx, &provider(ctx, id)?))
}

pub fn remove_provider(ctx: &Ctx, id: &str, confirm: bool, meta: &EventMeta) -> ApiResult<()> {
    let p = provider(ctx, id)?;
    let w = removal_warning(ctx, &p);
    if let (Some(w), false) = (&w, confirm) {
        let mut payload = w.clone();
        payload["providerId"] = json!(id);
        ctx.bus.emit("model.deactivationWarned", payload, meta);
        return Err(conflict("CONFIRMATION_REQUIRED", w["message"].as_str().unwrap_or("")).details(w.clone()));
    }
    let removed = ctx.global.write(|g| {
        let removed: Vec<String> = g.models.iter().filter(|m| m.provider_id == id).map(|m| m.id.clone()).collect();
        g.models.retain(|m| m.provider_id != id);
        g.providers.retain(|x| x.id != id);
        if p.kind_type == crate::claude_code::PROVIDER {
            g.claude_code_removed = Some(true);
        }
        if g.settings.selected_model_id.as_ref().is_some_and(|s| removed.contains(s)) {
            g.settings.selected_model_id = None;
        }
        removed
    });
    ctx.secrets.delete(&format!("provider:{id}"));
    ctx.bus.emit("provider.removed", json!({ "providerId": id, "deactivated": removed }), meta);
    if w.is_some() {
        ctx.bus.emit("model.deactivated", json!({ "modelIds": removed, "reason": "provider-removed" }), meta);
    }
    Ok(())
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct UpdateProviderRequest {
    pub api_key: Option<String>,
    pub endpoint: Option<String>,
    pub name: Option<String>,
}

/// Rotate the API key, change the endpoint or rename a provider. A changed key/endpoint is re-tested.
pub async fn update_provider(ctx: &Ctx, id: &str, req: UpdateProviderRequest, meta: &EventMeta) -> ApiResult<Provider> {
    let p = provider(ctx, id)?;
    let t = provider_type(&p.kind_type).ok_or_else(|| not_found("Provider type", &p.kind_type))?;
    if req.endpoint.is_some() && !t.needs_endpoint {
        return Err(bad_request("ENDPOINT_NOT_SUPPORTED", format!("{} does not take an endpoint", t.name)));
    }
    if req.api_key.is_some() && !t.needs_key && p.kind_type != "custom" {
        return Err(bad_request("KEY_NOT_SUPPORTED", format!("{} does not use an API key", t.name)));
    }
    if let Some(k) = &req.api_key {
        if k.trim().is_empty() {
            ctx.secrets.delete(&format!("provider:{id}"));
        } else {
            let _ = ctx.secrets.set(&format!("provider:{id}"), k.trim());
        }
    }
    update_provider_rec(ctx, id, |p| {
        if let Some(n) = req.name.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
            p.name = n.into();
        }
        if let Some(e) = &req.endpoint {
            p.endpoint = Some(e.trim().to_string()).filter(|e| !e.is_empty()).or_else(|| t.default_endpoint.clone());
        }
        if let Some(k) = &req.api_key {
            p.status = if k.trim().is_empty() { "not-configured".into() } else { "connected".into() };
        }
    });
    ctx.bus.emit("provider.updated", json!({ "providerId": id, "keyChanged": req.api_key.is_some(), "endpointChanged": req.endpoint.is_some() }), meta);
    if (req.api_key.as_deref().is_some_and(|k| !k.trim().is_empty()) || req.endpoint.is_some()) && !ctx.cfg.stub_llm {
        test(ctx, id, meta).await?;
    }
    get_provider(ctx, id)
}

async fn before_call(ctx: &Ctx, p: &ProviderRec) {
    // Local models start the light Ollama runner on demand (never in the sandbox: it uses the stub model).
    if p.kind_type == "ollama" && !ctx.cfg.stub_llm {
        crate::ollama::ensure_running(ctx).await;
    }
}

/// Live connection test: lists the provider's models with the stored credentials. Models the provider serves that KOY
/// doesn't know yet are added (inactive — the user turns them on).
pub async fn test(ctx: &Ctx, id: &str, meta: &EventMeta) -> ApiResult<Value> {
    let p = provider(ctx, id)?;
    let t = provider_type(&p.kind_type).ok_or_else(|| not_found("Provider type", &p.kind_type))?;
    let key = ctx.secrets.get(&format!("provider:{id}"));
    let done = |ok: bool, message: String, models: Vec<String>, added: Vec<String>| {
        update_provider_rec(ctx, id, |p| {
            p.last_error = if ok { None } else { Some(message.clone()) };
            p.checked_at = Some(now_iso());
            if t.needs_key {
                p.status = if key.is_none() { "not-configured".into() } else if ok { "connected".into() } else { "failed".into() };
            } else if p.kind_type == crate::claude_code::PROVIDER {
                p.status = if ok { "connected".into() } else { "failed".into() };
            }
        });
        ctx.bus.emit("provider.tested", json!({ "providerId": id, "ok": ok, "models": models.len(), "added": added }), meta);
        json!({ "ok": ok, "message": message, "models": models, "added": added })
    };
    if t.needs_key && key.is_none() {
        return Ok(done(false, format!("Add an API key for {} first", p.name), vec![], vec![]));
    }
    // Privacy mode: not even a model list from a cloud provider (its last result stays as it was).
    if crate::privacy::blocks(ctx, &p) {
        return Ok(json!({ "ok": false, "message": crate::privacy::refusal(&p).message, "models": [], "added": [] }));
    }
    before_call(ctx, &p).await;
    match llm::list_remote_models(&p, key.as_deref()).await {
        Ok(remote) => {
            let added = ctx.global.write(|g| {
                let mut added = vec![];
                for r in &remote {
                    let local_id = if matches!(p.kind_type.as_str(), "lmstudio" | "mlx") { format!("{}:{}", p.kind_type, r.id) } else { r.id.clone() };
                    if g.models.iter().any(|m| m.id == local_id) {
                        continue;
                    }
                    g.models.push(Model {
                        id: local_id.clone(), name: r.name.clone(), kind: p.kind.clone(), provider_id: id.into(), active: false, policies: vec![],
                        remote_id: (local_id != r.id).then(|| r.id.clone()),
                    });
                    added.push(local_id);
                }
                added
            });
            let msg = format!(
                "{} is reachable — {} model{} available{}",
                p.name,
                remote.len(),
                if remote.len() == 1 { "" } else { "s" },
                if added.is_empty() { String::new() } else { format!(", {} new (turned off until you enable them)", added.len()) }
            );
            Ok(done(true, msg, remote.iter().map(|r| r.id.clone()).collect(), added))
        }
        Err(e) => Ok(done(false, e.message, vec![], vec![])),
    }
}

/// Register a model by name — for providers whose list endpoint doesn't show deployments (Azure, custom gateways).
pub fn add_model(ctx: &Ctx, provider_id: &str, id: &str, name: Option<&str>, meta: &EventMeta) -> ApiResult<Model> {
    let p = provider(ctx, provider_id)?;
    if ctx.global.read(|g| g.models.iter().any(|m| m.id == id)) {
        return Err(conflict("MODEL_EXISTS", format!("A model with id \"{id}\" already exists")));
    }
    let m = Model {
        id: id.into(),
        name: name.map(str::trim).filter(|n| !n.is_empty()).unwrap_or(id).to_string(),
        kind: p.kind.clone(),
        provider_id: provider_id.into(),
        active: true,
        policies: vec![],
        remote_id: None,
    };
    ctx.global.write(|g| g.models.push(m.clone()));
    ctx.bus.emit("provider.updated", json!({ "providerId": provider_id, "modelAdded": id }), meta);
    Ok(m)
}

/// Drop models (e.g. a deleted Ollama model). Clears the chat selection if it pointed at one.
pub fn forget_models(ctx: &Ctx, ids: &[String]) {
    if ids.is_empty() {
        return;
    }
    ctx.global.write(|g| {
        g.models.retain(|m| !ids.contains(&m.id));
        if g.settings.selected_model_id.as_ref().is_some_and(|s| ids.contains(s)) {
            g.settings.selected_model_id = None;
        }
    });
}

pub fn ensure_local_provider(ctx: &Ctx, kind: &str) -> ProviderRec {
    if let Some(p) = ctx.global.read(|g| g.providers.iter().find(|p| p.kind_type == kind).cloned()) {
        return p;
    }
    let _ = add_provider(ctx, AddProviderRequest { kind_type: kind.into(), ..Default::default() }, &EventMeta::default());
    ctx.global.read(|g| g.providers.iter().find(|p| p.kind_type == kind).cloned()).expect("local provider")
}

pub fn set_data_transfer(ctx: &Ctx, id: &str, allowed: bool, confirm: Option<bool>, meta: &EventMeta) -> ApiResult<Provider> {
    let p = provider(ctx, id)?;
    if p.kind == "local" {
        return Err(bad_request("LOCAL_PROVIDER", "Local providers never transmit data off the machine and have no transfer setting"));
    }
    if allowed && confirm != Some(true) {
        return Err(conflict("CONFIRMATION_REQUIRED", format!("Allow KOY to send workspace data (code, file contents, prompts) to {}?", p.name)).details(json!({ "providerId": id })));
    }
    update_provider_rec(ctx, id, |p| p.data_transfer_allowed = Some(allowed));
    ctx.bus.emit("provider.dataPolicyChanged", json!({ "providerId": id, "allowed": allowed }), meta);
    get_provider(ctx, id)
}

pub fn list_models(ctx: &Ctx) -> Vec<Model> {
    ctx.global.read(|g| g.models.clone())
}
pub fn get_model(ctx: &Ctx, id: &str) -> ApiResult<Model> {
    ctx.global.read(|g| g.models.iter().find(|m| m.id == id).cloned()).ok_or_else(|| not_found("Model", id))
}
pub fn detail(ctx: &Ctx, id: &str) -> ApiResult<Value> {
    let m = get_model(ctx, id)?;
    let p = provider(ctx, &m.provider_id)?;
    let mut v = serde_json::to_value(&m).unwrap();
    v["providerName"] = json!(p.name);
    v["dataTransferAllowed"] = if p.kind == "local" { Value::Null } else { json!(p.data_transfer_allowed) };
    v["assignedAgents"] = json!(agents_using_model(ctx, id));
    Ok(v)
}

pub fn set_active(ctx: &Ctx, id: &str, active: bool, confirm: Option<bool>, meta: &EventMeta) -> ApiResult<Model> {
    let m = get_model(ctx, id)?;
    if m.active && !active {
        let agents = agents_using_model(ctx, id);
        let sel = ctx.global.read(|g| g.settings.selected_model_id.as_deref() == Some(id));
        let message = format!(
            "Turn off {}? Dependent tasks or chat sessions will need to switch model.{}{}",
            m.name,
            if agents.is_empty() { String::new() } else { format!(" Assigned agents: {}.", agents.join(", ")) },
            if sel { " It is the model currently selected in Chat." } else { "" }
        );
        let w = json!({ "models": [m.name], "agents": agents, "selectedInChat": sel, "message": message });
        if confirm != Some(true) {
            let mut payload = w.clone();
            payload["modelId"] = json!(id);
            ctx.bus.emit("model.deactivationWarned", payload, meta);
            return Err(conflict("CONFIRMATION_REQUIRED", message).details(w));
        }
        ctx.global.write(|g| {
            if let Some(x) = g.models.iter_mut().find(|x| x.id == id) {
                x.active = false;
            }
            if sel {
                g.settings.selected_model_id = None;
            }
        });
        ctx.bus.emit("model.deactivated", json!({ "modelIds": [id], "reason": "user" }), meta);
    } else {
        ctx.global.write(|g| {
            if let Some(x) = g.models.iter_mut().find(|x| x.id == id) {
                x.active = active;
            }
        });
    }
    get_model(ctx, id)
}

pub fn add_policy(ctx: &Ctx, model_id: &str, text: &str, meta: &EventMeta) -> ApiResult<ModelPolicy> {
    get_model(ctx, model_id)?;
    let pol = ctx.global.write(|g| {
        g.seq += 1;
        let pol = ModelPolicy { id: format!("p{}", g.seq), model_id: model_id.into(), text: text.into(), enabled: true };
        if let Some(m) = g.models.iter_mut().find(|m| m.id == model_id) {
            m.policies.push(pol.clone());
        }
        pol
    });
    ctx.bus.emit("model.policyChanged", json!({ "modelId": model_id, "policyId": pol.id, "change": "created" }), meta);
    Ok(pol)
}
pub fn patch_policy(ctx: &Ctx, model_id: &str, pid: &str, text: Option<String>, enabled: Option<bool>, meta: &EventMeta) -> ApiResult<ModelPolicy> {
    get_model(ctx, model_id)?;
    let pol = ctx.global.write(|g| {
        let m = g.models.iter_mut().find(|m| m.id == model_id)?;
        let p = m.policies.iter_mut().find(|p| p.id == pid)?;
        if let Some(t) = text {
            p.text = t;
        }
        if let Some(e) = enabled {
            p.enabled = e;
        }
        Some(p.clone())
    });
    let pol = pol.ok_or_else(|| not_found("Policy", pid))?;
    ctx.bus.emit("model.policyChanged", json!({ "modelId": model_id, "policyId": pid, "change": "updated" }), meta);
    Ok(pol)
}
pub fn remove_policy(ctx: &Ctx, model_id: &str, pid: &str, meta: &EventMeta) -> ApiResult<()> {
    let m = get_model(ctx, model_id)?;
    if !m.policies.iter().any(|p| p.id == pid) {
        return Err(not_found("Policy", pid));
    }
    ctx.global.write(|g| {
        if let Some(m) = g.models.iter_mut().find(|m| m.id == model_id) {
            m.policies.retain(|p| p.id != pid);
        }
    });
    ctx.bus.emit("model.policyChanged", json!({ "modelId": model_id, "policyId": pid, "change": "deleted" }), meta);
    Ok(())
}

/// "Allowed for: Planner, Coder" policies restrict which agents may use a model (PRD-26).
pub fn is_role_allowed(m: &Model, role_key: &str, role_name: &str) -> bool {
    let rules: Vec<&ModelPolicy> = m.policies.iter().filter(|p| p.enabled && crate::re!(r"(?i)^allowed for:").is_match(&p.text)).collect();
    if rules.is_empty() {
        return true;
    }
    // Every enabled "Allowed for" rule must permit the agent (rules narrow; they never widen each other).
    rules.iter().all(|r| {
        let rest = crate::re!(r"(?i)^allowed for:").replace(&r.text, "");
        let mut allowed: Vec<String> = vec![];
        for x in rest.split(',') {
            let x = crate::re!(r"\(.*?\)").replace_all(x, "").trim().to_lowercase();
            allowed.extend(renamed(&x).iter().map(|s| s.to_string()));
            allowed.push(x);
        }
        allowed.contains(&role_key.to_lowercase()) || allowed.contains(&role_name.to_lowercase())
    })
}

pub fn profiles() -> Vec<RoutingProfile> {
    PROFILES.clone()
}

/// Why a model can't be used right now (None = usable). Cloud needs a key and allowed data transfer; local must fit in memory.
pub(crate) fn blocker(ctx: &Ctx, g: &GlobalData, m: &Model) -> Option<String> {
    let Some(p) = g.providers.iter().find(|x| x.id == m.provider_id) else { return Some("provider removed".into()) };
    if !m.active {
        return Some("turned off".into());
    }
    if g.settings.privacy_mode == Some(true) && !crate::privacy::stays_local(p) {
        return Some("privacy mode is on — local models only".into());
    }
    if p.kind == "cloud" {
        if p.data_transfer_allowed != Some(true) {
            return Some(format!("data transfer to {} is blocked", p.name));
        }
        if provider_type(&p.kind_type).is_some_and(|t| t.needs_key) && !ctx.secrets.has(&format!("provider:{}", p.id)) && !ctx.cfg.stub_llm {
            return Some(format!("no {} API key", p.name));
        }
        if p.kind_type == crate::claude_code::PROVIDER && !ctx.cfg.stub_llm && !crate::claude_code::usable() {
            return Some(crate::claude_code::cached().map(|s| s.message).unwrap_or_else(|| "Claude Code is being checked".into()));
        }
    } else if !fits_memory(traits(m, None).size_b, ctx.cfg.memory_bytes) {
        return Some(format!("too large for {} GB RAM", (ctx.cfg.memory_bytes as f64 / 1e9).round()));
    }
    None
}

struct Scored {
    model: Model,
    score: f64,
    t: Traits,
    note: String,
}
struct Ranked {
    eligible: Vec<Scored>,
    excluded: Vec<(Model, String)>,
}

fn rank(ctx: &Ctx, g: &GlobalData, profile: &str, task: &TaskTraits, c: &str) -> Ranked {
    let mut eligible: Vec<Scored> = vec![];
    let mut excluded: Vec<(Model, String)> = vec![];
    // Review-only prefers a different model family than the one that would write the code (independent check).
    let coder_family = if profile == "review-only" {
        rank(ctx, g, "balanced", &TaskTraits { role: Some("coder".into()), ..task.clone() }, c).eligible.first().map(|s| s.t.family.clone())
    } else {
        None
    };
    for m in &g.models {
        if let Some(b) = blocker(ctx, g, m) {
            if m.active {
                excluded.push((m.clone(), b));
            }
            continue;
        }
        if profile == "private-local" && m.kind != "local" {
            continue;
        }
        // Afliz AI Router competes as one candidate, its auto; its own models run only when pinned.
        if crate::afliz_auto::is_router_model(m) && task.model_id.as_deref() != Some(m.id.as_str()) {
            continue;
        }
        if let Some(role) = &task.role {
            let rn = task.role_name.clone().unwrap_or_else(|| role.clone());
            if !is_role_allowed(m, role, &rn) {
                excluded.push((m.clone(), format!("policy doesn't allow {rn}")));
                continue;
            }
        }
        let stats = |k: &str| g.model_stats.as_ref().and_then(|s| s.get(k));
        let t = if crate::afliz_auto::is_auto(m) {
            // what it measured for this task class, else for all of them
            routing::auto_traits(c, stats(&crate::afliz_auto::stats_key(c)).filter(|s| s.calls >= 3.0).or(stats(&m.id)))
        } else {
            traits(m, stats(&m.id))
        };
        let sc = score(profile, &t, c, coder_family.as_deref());
        let what = match profile {
            "private-local" => "best local model that fits this machine".to_string(),
            "fast" => "fastest capable model".to_string(),
            "review-only" => "strongest independent reviewer".to_string(),
            "performance" => "best results".to_string(),
            "reliable" => if m.kind == "local" { "free local model".to_string() } else { "lowest-cost capable model".to_string() },
            _ => format!("best fit for a {c} task"),
        };
        let note = format!("{}: {} — quality {:.1}, speed {:.1}{}, {}.", m.name, what, t.quality, t.speed, if t.measured { " (measured)" } else { "" }, fmt_cost(&t));
        eligible.push(Scored { model: m.clone(), score: sc, t, note });
    }
    eligible.sort_by(|x, y| y.score.partial_cmp(&x.score).unwrap_or(std::cmp::Ordering::Equal));
    Ranked { eligible, excluded }
}

/// While Afliz AI Router or an organization's models can take the task, models billed per token on the user's own key
/// rank after every model that isn't (score order kept within each group). The paid model that would have been first, if
/// one would have.
fn paid_after_router(eligible: &mut Vec<Scored>) -> Option<String> {
    if !eligible.iter().any(|e| e.model.provider_id.starts_with(SHARED_PREFIX)) {
        return None;
    }
    let first = eligible.first().filter(|e| crate::runner::pays_per_token(&e.model)).map(|e| e.model.name.clone());
    eligible.sort_by_key(|e| crate::runner::pays_per_token(&e.model)); // stable: keeps the score order
    first
}

fn round2(x: f64) -> f64 {
    (x * 100.0).round() / 100.0
}

/// The concrete profile for a key: Auto chooses from workspace risk and task difficulty (and says why).
fn profile_for(ctx: &Ctx, g: &GlobalData, key: &str, task: &TaskTraits, c: &str, risky: bool) -> (String, Option<String>) {
    if key == "auto" {
        let order: &[&str] = if risky {
            &["private-local", "balanced", "fast"]
        } else if c == "simple" {
            &["fast", "balanced", "private-local"]
        } else {
            &["balanced", "fast", "private-local"]
        };
        let resolved = order.iter().find(|k| !rank(ctx, g, k, task, c).eligible.is_empty()).copied().unwrap_or(order[0]);
        let mut reason = if risky {
            "Workspace risk or detected secrets favour a local model".to_string()
        } else {
            match c {
                "simple" => "Simple task: the fastest capable model".into(),
                "complex" => "Complex task: quality weighted highest".into(),
                _ => "Normal task: best quality/speed/cost balance".into(),
            }
        };
        if resolved != order[0] {
            reason.push_str(&format!(" (no usable model for {})", profile_label(order[0])));
        }
        (resolved.to_string(), Some(reason))
    } else {
        (key.to_string(), None)
    }
}

/// KOY AI Router: every usable model for this profile and task, best score first, with its traits.
pub(crate) fn router_ranking(ctx: &Ctx, key: &str, trust: Option<&WorkspaceTrust>, task: &TaskTraits) -> Vec<(Model, f64, Traits)> {
    let g = ctx.global.read(|g| g.clone());
    let c = complexity(task);
    let risky = trust.is_some_and(|t| t.risk_level == "high" || !t.secret_findings.is_empty());
    let (resolved, _) = profile_for(ctx, &g, key, task, c, risky);
    rank(ctx, &g, &resolved, task, c).eligible.into_iter().map(|s| (s.model, s.score, s.t)).collect()
}

/// Evaluate every model for this profile and task and pick the best one. Auto first chooses the profile from workspace
/// risk and task difficulty. Fails closed: blocked providers, missing keys, "Allowed for" policies and models that don't
/// fit in memory are never chosen — the next best eligible model is, and the reason says so.
pub fn resolve(ctx: &Ctx, key: &str, trust: Option<&WorkspaceTrust>, task: &TaskTraits) -> ProfileResolution {
    let g = ctx.global.read(|g| g.clone());
    let c = complexity(task);
    let risky = trust.is_some_and(|t| t.risk_level == "high" || !t.secret_findings.is_empty());
    let (resolved, auto_reason) = profile_for(ctx, &g, key, task, c, risky);
    let Ranked { mut eligible, mut excluded } = rank(ctx, &g, &resolved, task, c);
    // Afliz AI Router (or an organization's models) first: a key billed per token isn't spent without the user's say.
    let held_back = if task.model_id.is_none() && crate::account::router_chosen(ctx) { paid_after_router(&mut eligible) } else { None };
    let mut best: Option<(Model, Traits, String)> = eligible.first().map(|s| match &held_back {
        Some(p) => (s.model.clone(), s.t.clone(), format!("{} Chosen over {p}, which is billed per token on your key.", s.note)),
        None => (s.model.clone(), s.t.clone(), s.note.clone()),
    });
    if let Some(pin) = &task.model_id {
        // A pinned model wins if it is usable under this profile; otherwise nothing runs and the warning says why.
        let found = eligible.iter().find(|e| &e.model.id == pin);
        best = found.map(|e| (e.model.clone(), e.t.clone(), format!("{}: chosen by you.", e.model.name)));
        if found.is_none() {
            let out = excluded.iter().find(|(m, _)| &m.id == pin).map(|(_, r)| r.clone());
            let m = g.models.iter().find(|x| &x.id == pin).cloned();
            let reason = out.unwrap_or_else(|| match &m {
                None => "unknown model".into(),
                Some(m) if !m.active => "switched off".into(),
                Some(_) => format!("not usable with {}", profile_label(&resolved)),
            });
            let model = m.unwrap_or_else(|| Model { id: pin.clone(), name: pin.clone(), kind: "cloud".into(), provider_id: String::new(), active: false, policies: vec![], remote_id: None });
            excluded.insert(0, (model, reason));
        }
    }
    let base = profile_by_key(&resolved);
    let prov = best.as_ref().and_then(|(m, _, _)| g.providers.iter().find(|p| p.id == m.provider_id).cloned());
    let why = excluded.iter().take(4).map(|(m, r)| format!("{}: {}", m.name, r)).collect::<Vec<_>>().join("; ");
    let mut candidates: Vec<Candidate> = eligible.iter().map(|e| Candidate { model_id: e.model.id.clone(), name: e.model.name.clone(), score: round2(e.score), note: e.note.clone(), eligible: true }).collect();
    candidates.extend(excluded.iter().map(|(m, r)| Candidate { model_id: m.id.clone(), name: m.name.clone(), score: 0.0, note: r.clone(), eligible: false }));
    candidates.truncate(8);
    ProfileResolution {
        requested: key.into(),
        resolved: resolved.clone(),
        auto_reason,
        profile: match &best {
            Some((_, t, _)) => RoutingProfile { latency: fmt_latency(t), cost: fmt_cost(t), ..base.clone() },
            None => base.clone(),
        },
        model_id: best.as_ref().map(|b| b.0.id.clone()),
        model_name: best.as_ref().map(|b| b.0.name.clone()),
        provider_name: prov.map(|p| p.name),
        warning: if best.is_some() {
            None
        } else {
            Some(format!("No usable model for {}{}", base.label, if why.is_empty() { " — add an API key or install a local model".to_string() } else { format!(" — {why}") }))
        },
        reason: best.as_ref().map(|(_, _, note)| {
            if eligible.len() > 1 && task.model_id.is_none() && held_back.is_none() {
                format!("{} Beat {} ({:.1}).", note, eligible[1].model.name, eligible[1].score)
            } else {
                note.clone()
            }
        }),
        complexity: Some(c.into()),
        candidates: Some(candidates),
        via: None,
    }
}

/// Record real latency / output size / failures per model — routing uses these over catalog guesses.
fn record_stats(ctx: &Ctx, model_id: &str, ms: i64, out_tokens: u64, failed: bool) {
    ctx.global.write(|g| {
        let s = g.model_stats.get_or_insert_with(Default::default).entry(model_id.to_string()).or_default();
        s.calls += 1.0;
        if failed {
            s.failures += 1.0;
        } else {
            s.total_ms += ms as f64;
            s.out_tokens += out_tokens as f64;
        }
    });
}

/// A call to Afliz AI Router (auto) carries the task's hints (afliz_auto.rs; guessed from the conversation when the
/// caller gave none). The router's choice comes back to the caller, and the call's time is also counted for the task
/// class it ran as, so KOY Router plans with that class's real speed. Any other model: the call as it is.
async fn via_auto(ctx: &Ctx, m: &Model, input: &CompletionInput, call: impl std::future::Future<Output = Result<Completion, ProviderError>>) -> Result<Completion, ProviderError> {
    if !crate::afliz_auto::is_auto(m) {
        return call.await;
    }
    let hints = crate::afliz_auto::hints().unwrap_or_else(|| crate::afliz_auto::Hints::guess(input));
    let t0 = now_ms();
    let (r, header) = llm::with_headers(hints.headers(), call).await;
    let route = header.as_deref().and_then(crate::afliz_auto::parse_route);
    let class = route.as_ref().map(|r| r.task.clone()).unwrap_or_else(|| hints.task.to_string());
    match &r {
        Ok(c) => record_stats(ctx, &crate::afliz_auto::stats_key(&class), now_ms() - t0, if c.output_tokens > 0 { c.output_tokens } else { (c.text.chars().count() as u64).div_ceil(4) }, false),
        Err(_) => record_stats(ctx, &crate::afliz_auto::stats_key(&class), now_ms() - t0, 0, true),
    }
    if let Some(route) = &route {
        crate::afliz_auto::report(route);
    }
    r
}

/// Gate every model call: active model, and fail closed when a cloud provider's data transfer is blocked (PRD §5).
fn gate(ctx: &Ctx, model_id: &str, meta: &EventMeta) -> ApiResult<(Model, ProviderRec)> {
    let m = get_model(ctx, model_id)?;
    let p = provider(ctx, &m.provider_id)?;
    if !m.active {
        return Err(conflict("MODEL_INACTIVE", format!("{} is not active", m.name)));
    }
    // Privacy mode: no call to a cloud model, whoever asks for it (privacy.rs).
    if crate::privacy::blocks(ctx, &p) {
        ctx.bus.emit("model.policyDenied", json!({ "modelId": model_id, "providerId": p.id, "reason": "privacy-mode" }), meta);
        return Err(crate::privacy::refusal(&p));
    }
    if p.kind == "cloud" && p.data_transfer_allowed != Some(true) {
        ctx.bus.emit("model.policyDenied", json!({ "modelId": model_id, "providerId": p.id, "reason": "data-transfer-blocked" }), meta);
        return Err(conflict("DATA_TRANSFER_BLOCKED", format!("Data transfer to {} is blocked — no request was sent", p.name)));
    }
    Ok((m, p))
}

/// Load a local model before an agent's first call. Best effort; skipped when warmed in the last 25 minutes.
pub async fn warm(ctx: &Ctx, model_id: &str, meta: &EventMeta) {
    if ctx.cfg.stub_llm {
        return;
    }
    let Some(m) = list_models(ctx).into_iter().find(|x| x.id == model_id) else { return };
    if m.kind != "local" {
        return;
    }
    if now_ms() - ctx.models.warmed_at.lock().get(&m.id).copied().unwrap_or(0) < 25 * 60_000 {
        return;
    }
    let Ok(p) = provider(ctx, &m.provider_id) else { return };
    let t0 = now_ms();
    before_call(ctx, &p).await;
    if let Ok(true) = llm::warm_local(&p, m.remote()).await {
        ctx.models.warmed_at.lock().insert(m.id.clone(), now_ms());
        ctx.bus.emit("model.warmed", json!({ "modelId": m.id, "ms": now_ms() - t0 }), meta);
    }
}

/// A model call failed: an error in KOY's terms (the provider's message, or a gateway error).
#[derive(Debug, Clone)]
pub enum CallError {
    Provider(String),
    Http(HttpError),
    Aborted,
}
impl CallError {
    pub fn message(&self) -> String {
        match self {
            CallError::Provider(m) => m.clone(),
            CallError::Http(h) => h.message.clone(),
            CallError::Aborted => "aborted".into(),
        }
    }
}
impl From<HttpError> for CallError {
    fn from(e: HttpError) -> Self {
        CallError::Http(e)
    }
}
impl From<CallError> for HttpError {
    fn from(e: CallError) -> Self {
        match e {
            CallError::Http(h) => h,
            other => crate::errors::internal(other.message()),
        }
    }
}

/// Whether a model takes images (`None`: unknown — KOY tries, see `llm::accepts_images`).
pub fn sees_images(ctx: &Ctx, model_id: &str) -> Option<bool> {
    let m = get_model(ctx, model_id).ok()?;
    let p = provider(ctx, &m.provider_id).ok()?;
    image_support(&p, &m)
}
fn image_support(p: &ProviderRec, m: &Model) -> Option<bool> {
    llm::accepts_images(p, &format!("{} {}", m.remote(), m.name))
}
/// The conversation as this model can take it: without its images when the model can't see them.
fn fit_images<'a>(p: &ProviderRec, m: &Model, input: &'a CompletionInput) -> (std::borrow::Cow<'a, CompletionInput>, bool) {
    if llm::has_images(input) && image_support(p, m) == Some(false) {
        (std::borrow::Cow::Owned(llm::without_images(input)), true)
    } else {
        (std::borrow::Cow::Borrowed(input), false)
    }
}
/// A server that refused a request because of its images (a model that can't see them, behind an OpenAI-compatible
/// API): worth one more try with the text alone.
fn refused_images(e: &ProviderError) -> bool {
    crate::re!(r"(?i)image|vision|multi-?modal|image_url|content.*(array|list|type)").is_match(&e.message) || e.status.is_some_and(|s| matches!(s, 400 | 415 | 422))
}
/// Auto with images attached: models that see images first, then the ones that may, then the rest.
fn order_for_images(ctx: &Ctx, input: &CompletionInput, mut list: Vec<Model>) -> Vec<Model> {
    if llm::has_images(input) {
        let rank = |m: &Model| match provider(ctx, &m.provider_id).ok().and_then(|p| image_support(&p, m)) {
            Some(true) => 0,
            None => 1,
            Some(false) => 2,
        };
        list.sort_by_key(rank);
    }
    list
}

fn needs_key(p: &ProviderRec) -> bool {
    provider_type(&p.kind_type).is_some_and(|t| t.needs_key)
}
/// Afliz AI Router while its allowance is used up: the router's own words, without asking it again until the reset.
fn router_held(p: &ProviderRec) -> Option<CallError> {
    if p.id != crate::account::ROUTER_PROVIDER {
        return None;
    }
    crate::account::router_limit().map(|(m, _)| CallError::Provider(format!("{} responded 429: {m}", p.name)))
}
fn router_answered(p: &ProviderRec) {
    if p.id == crate::account::ROUTER_PROVIDER {
        crate::account::note_router_ok();
    }
}

pub(crate) fn retryable(msg: &str) -> bool {
    crate::re!(r"(?i)unreachable|timeout|timed out|aborted|ECONNRESET|socket hang up|overloaded|rate limit|\b(429|500|502|503|504|529)\b").is_match(msg)
}
fn note_failure(ctx: &Ctx, p: &ProviderRec, model_id: &str, t0: i64, e: &ProviderError) -> String {
    record_stats(ctx, model_id, now_ms() - t0, 0, true);
    if p.id == crate::account::ROUTER_PROVIDER {
        crate::account::note_router_failure(e.status, &e.message, e.code.as_deref());
    }
    let msg = if e.message.starts_with(&p.name) { e.message.clone() } else { format!("{}: {}", p.name, e.message) };
    update_provider_rec(ctx, &p.id, |r| {
        r.last_error = Some(msg.clone());
        r.checked_at = Some(now_iso());
    });
    msg
}

/// One model call that fails on provider errors and reports token usage — the agent runner's entry point.
pub async fn run(ctx: &Ctx, model_id: &str, input: &CompletionInput, meta: &EventMeta) -> Result<Completion, CallError> {
    if let Some(r) = crate::test_hooks::model_hook("run", json!({ "id": model_id, "input": input })).await {
        return r.map_err(CallError::Provider).and_then(|v| serde_json::from_value(v).map_err(|e| CallError::Provider(e.to_string())));
    }
    run_unhooked(ctx, model_id, input, meta).await
}
/// `run` without the test hook (what a test's own fake calls as "the original").
pub async fn run_unhooked(ctx: &Ctx, model_id: &str, input: &CompletionInput, meta: &EventMeta) -> Result<Completion, CallError> {
    run_attempts(ctx, model_id, input, meta, 3).await
}
/// One try only (KOY AI Router moves to the next model instead of retrying); test hooks still apply.
pub async fn run_once(ctx: &Ctx, model_id: &str, input: &CompletionInput, meta: &EventMeta) -> Result<Completion, CallError> {
    if let Some(r) = crate::test_hooks::model_hook("run", json!({ "id": model_id, "input": input })).await {
        return r.map_err(CallError::Provider).and_then(|v| serde_json::from_value(v).map_err(|e| CallError::Provider(e.to_string())));
    }
    run_attempts(ctx, model_id, input, meta, 1).await
}
/// The test hook for a chat reply (`complete`), when a test answers it.
pub async fn chat_hook(model_id: &str, input: &CompletionInput) -> Option<Result<Completion, CallError>> {
    let r = crate::test_hooks::model_hook("complete", json!({ "id": model_id, "input": input })).await?;
    Some(r.map_err(CallError::Provider).and_then(|v| serde_json::from_value::<LlmResult>(v).map(|l| Completion { text: l.text, ..Default::default() }).map_err(|e| CallError::Provider(e.to_string()))))
}
async fn run_attempts(ctx: &Ctx, model_id: &str, input: &CompletionInput, meta: &EventMeta, attempts: usize) -> Result<Completion, CallError> {
    let (m, p) = gate(ctx, model_id, meta)?;
    let (fitted, mut dropped) = fit_images(&p, &m, input);
    let mut input = fitted;
    if ctx.cfg.stub_llm {
        return Ok(crate::llm::Completion { images_dropped: dropped, ..crate::stub::stub_complete(&m.name, &input) });
    }
    let key = ctx.secrets.get(&format!("provider:{}", p.id));
    if needs_key(&p) && key.is_none() {
        return Err(CallError::Provider(format!("{} has no API key — add one in Connections → Model keys", p.name)));
    }
    if let Some(e) = router_held(&p) {
        return Err(e);
    }
    let t0 = now_ms();
    before_call(ctx, &p).await;
    // Busy or slow providers (a local model loading, 429 / 5xx, a dropped connection) get two more tries with backoff.
    // A server that refuses the images gets the text alone once more; that try doesn't count as an attempt.
    let mut attempt = 0;
    loop {
        match via_auto(ctx, &m, &input, llm::complete_with(&p, key.as_deref(), m.remote(), &input)).await {
            Ok(mut r) => {
                if p.last_error.is_some() {
                    update_provider_rec(ctx, &p.id, |r| r.last_error = None);
                }
                router_answered(&p);
                let out = if r.output_tokens > 0 { r.output_tokens } else { (r.text.chars().count() as u64).div_ceil(4) };
                record_stats(ctx, &m.id, now_ms() - t0, out, false);
                r.images_dropped = dropped;
                return Ok(r);
            }
            Err(e) => {
                if !dropped && llm::has_images(&input) && refused_images(&e) {
                    // The server refused the images: the text alone (the chat says the model didn't see them).
                    input = std::borrow::Cow::Owned(llm::without_images(&input));
                    dropped = true;
                    continue;
                }
                // a used-up allowance isn't a busy moment: no second try
                let limit = p.id == crate::account::ROUTER_PROVIDER && e.status == Some(429);
                if !retryable(&e.message) || limit || attempt + 1 >= attempts {
                    return Err(CallError::Provider(note_failure(ctx, &p, &m.id, t0, &e)));
                }
                ctx.bus.emit("model.retry", json!({ "modelId": m.id, "attempt": attempt + 1, "reason": crate::util::take(&e.message, 200) }), meta);
                tokio::time::sleep(std::time::Duration::from_millis([3000, 10_000][attempt])).await;
                attempt += 1;
            }
        }
    }
}

/// Auto (chat): every active model a call could actually reach — cloud ones need a key and allowed data transfer —
/// ordered lightest first: small/fast cloud tiers, then local models by size, then the rest.
pub fn auto_candidates(ctx: &Ctx) -> Vec<Model> {
    let size = |m: &Model| crate::re!(r"(?i)[:-](\d+(?:\.\d+)?)b\b").captures(m.remote()).and_then(|c| c[1].parse::<f64>().ok()).unwrap_or(50.0);
    let rank = |m: &Model| {
        if m.kind == "cloud" && crate::re!(r"(?i)haiku|mini|flash|lite|nano").is_match(&m.id) {
            0
        } else if m.kind == "local" {
            1
        } else {
            2
        }
    };
    let g = ctx.global.read(|g| g.clone());
    let mut out: Vec<Model> = g
        .models
        .iter()
        .filter(|m| {
            if !m.active || crate::afliz_auto::is_router_model(m) {
                return false;
            }
            let Some(p) = g.providers.iter().find(|x| x.id == m.provider_id) else { return false };
            if p.kind == "local" {
                return true;
            }
            if g.settings.privacy_mode == Some(true) && !crate::privacy::stays_local(p) {
                return false;
            }
            p.data_transfer_allowed == Some(true) && (!needs_key(p) || ctx.secrets.has(&format!("provider:{}", p.id)) || ctx.cfg.stub_llm)
        })
        .cloned()
        .collect();
    crate::test_hooks::filter_candidates(&mut out);
    out.sort_by(|x, y| {
        rank(x).cmp(&rank(y)).then_with(|| if rank(x) == 1 { size(x).partial_cmp(&size(y)).unwrap_or(std::cmp::Ordering::Equal) } else { std::cmp::Ordering::Equal })
    });
    out
}

/// Streaming variant of `run`: same gating, stats and error handling; `on_delta` receives text as it is generated.
pub async fn stream(ctx: &Ctx, model_id: &str, input: &CompletionInput, on_delta: &mut (dyn FnMut(&str) + Send), cancel: &CancellationToken, meta: &EventMeta) -> Result<Completion, CallError> {
    let (m, p) = gate(ctx, model_id, meta)?;
    let (fitted, dropped) = fit_images(&p, &m, input);
    let input = fitted.as_ref();
    if ctx.cfg.stub_llm {
        let r = crate::llm::Completion { images_dropped: dropped, ..crate::stub::stub_complete(&m.name, input) };
        for w in crate::stub::split_keep_ws(&r.text) {
            if cancel.is_cancelled() {
                break;
            }
            on_delta(&w);
            tokio::time::sleep(std::time::Duration::from_millis(12)).await;
        }
        return Ok(r);
    }
    let key = ctx.secrets.get(&format!("provider:{}", p.id));
    if needs_key(&p) && key.is_none() {
        return Err(CallError::Provider(format!("{} has no API key — add one in Connections → Model keys", p.name)));
    }
    if let Some(e) = router_held(&p) {
        return Err(e);
    }
    let t0 = now_ms();
    before_call(ctx, &p).await;
    let mut started = false;
    let first = {
        let mut d = |t: &str| {
            started = true;
            on_delta(t);
        };
        via_auto(ctx, &m, input, llm::stream_with(&p, key.as_deref(), m.remote(), input, &mut d, cancel)).await
    };
    // The server refused the images before answering: the text alone (the chat says the model didn't see them).
    let (r, dropped) = match first {
        Err(e) if !dropped && !started && !cancel.is_cancelled() && llm::has_images(input) && refused_images(&e) => {
            ctx.bus.emit("model.retry", json!({ "modelId": m.id, "attempt": 1, "reason": "images refused — sending the text alone" }), meta);
            let bare = llm::without_images(input);
            (via_auto(ctx, &m, &bare, llm::stream_with(&p, key.as_deref(), m.remote(), &bare, on_delta, cancel)).await, true)
        }
        r => (r, dropped),
    };
    match r {
        Ok(mut r) => {
            if p.last_error.is_some() {
                update_provider_rec(ctx, &p.id, |r| r.last_error = None);
            }
            router_answered(&p);
            let out = if r.output_tokens > 0 { r.output_tokens } else { (r.text.chars().count() as u64).div_ceil(4) };
            record_stats(ctx, &m.id, now_ms() - t0, out, false);
            r.images_dropped = dropped;
            Ok(r)
        }
        Err(_) if cancel.is_cancelled() => Err(CallError::Aborted),
        Err(e) => Err(CallError::Provider(note_failure(ctx, &p, &m.id, t0, &e))),
    }
}

/// Streaming Auto: rotates to the next candidate only if a model fails before producing any text.
pub async fn stream_auto(
    ctx: &Ctx,
    input: &CompletionInput,
    on_delta: &mut (dyn FnMut(&str) + Send),
    on_model: &mut (dyn FnMut(&str) + Send),
    cancel: &CancellationToken,
    meta: &EventMeta,
) -> Result<LlmResult, CallError> {
    let scope = crate::router::Scope::general();
    if crate::router::applies(ctx, &scope) {
        let req = crate::router::Request { full: input.clone(), ..Default::default() };
        return match crate::router::stream(ctx, &scope, &req, on_delta, on_model, cancel, meta).await {
            Ok(r) => Ok(LlmResult { model_id: r.model_id, stub: ctx.cfg.stub_llm, text: r.completion.text, images_dropped: r.completion.images_dropped }),
            Err(CallError::Provider(m)) if !cancel.is_cancelled() => {
                let text = format!("[{m}]");
                on_delta(&text);
                Ok(LlmResult { model_id: String::new(), stub: true, text, images_dropped: false })
            }
            Err(e) => Err(e),
        };
    }
    let mut tried: Vec<String> = vec![];
    let mut errors: Vec<String> = vec![];
    for m in order_for_images(ctx, input, auto_candidates(ctx)) {
        tried.push(m.id.clone());
        on_model(&m.id);
        let mut started = false;
        let r = {
            let mut d = |t: &str| {
                started = true;
                on_delta(t);
            };
            stream(ctx, &m.id, input, &mut d, cancel, meta).await
        };
        match r {
            Ok(r) => return Ok(LlmResult { model_id: m.id, stub: ctx.cfg.stub_llm, text: r.text, images_dropped: r.images_dropped }),
            Err(e) => {
                if cancel.is_cancelled() || started {
                    return Err(e);
                }
                errors.push(format!("{}: {}", m.name, e.message()));
                ctx.bus.emit("chat.modelRotated", json!({ "from": m.id, "reason": e.message() }), meta);
            }
        }
    }
    if tried.is_empty() {
        return Err(CallError::Http(no_active_model(ctx)));
    }
    let text = format!("[Every model failed — {}]", errors.join("; "));
    on_delta(&text);
    Ok(LlmResult { model_id: tried.last().cloned().unwrap_or_default(), stub: true, text, images_dropped: false })
}

pub fn no_active_model(ctx: &Ctx) -> HttpError {
    if crate::privacy::on(ctx) {
        return crate::privacy::no_local_model();
    }
    conflict("NO_ACTIVE_MODEL", "No usable model — add an API key or turn on a local model in Connections → Model keys").details(json!({ "goTo": "connections" }))
}

/// Auto mode: try candidates in order, rotating to the next one when a model fails.
pub async fn complete_auto(ctx: &Ctx, input: &CompletionInput, meta: &EventMeta) -> Result<LlmResult, CallError> {
    if let Some(r) = crate::test_hooks::model_hook("completeAuto", json!({ "input": input })).await {
        return r.map_err(CallError::Provider).and_then(|v| serde_json::from_value(v).map_err(|e| CallError::Provider(e.to_string())));
    }
    complete_auto_unhooked(ctx, input, meta).await
}
pub async fn complete_auto_unhooked(ctx: &Ctx, input: &CompletionInput, meta: &EventMeta) -> Result<LlmResult, CallError> {
    if crate::router::applies(ctx, &crate::router::Scope::general()) {
        return crate::router::complete_auto(ctx, input, meta).await;
    }
    let mut tried: Vec<String> = vec![];
    let mut errors: Vec<String> = vec![];
    for m in order_for_images(ctx, input, auto_candidates(ctx)) {
        tried.push(m.id.clone());
        match run(ctx, &m.id, input, meta).await {
            Ok(r) => return Ok(LlmResult { model_id: m.id, stub: ctx.cfg.stub_llm, text: r.text, images_dropped: r.images_dropped }),
            Err(e) => {
                errors.push(format!("{}: {}", m.name, e.message()));
                ctx.bus.emit("chat.modelRotated", json!({ "from": m.id, "reason": e.message() }), meta);
            }
        }
    }
    if tried.is_empty() {
        return Err(CallError::Http(no_active_model(ctx)));
    }
    Ok(LlmResult { model_id: tried.last().cloned().unwrap_or_default(), stub: true, text: format!("[Every model failed — {}]", errors.join("; ")), images_dropped: false })
}

/// Chat entry point: provider errors come back as an inline `[…]` reply so the conversation stays usable.
pub async fn complete(ctx: &Ctx, model_id: &str, input: &CompletionInput, meta: &EventMeta) -> Result<LlmResult, CallError> {
    if let Some(r) = crate::test_hooks::model_hook("complete", json!({ "id": model_id, "input": input })).await {
        return r.map_err(CallError::Provider).and_then(|v| serde_json::from_value(v).map_err(|e| CallError::Provider(e.to_string())));
    }
    complete_unhooked(ctx, model_id, input, meta).await
}
pub async fn complete_unhooked(ctx: &Ctx, model_id: &str, input: &CompletionInput, meta: &EventMeta) -> Result<LlmResult, CallError> {
    let (m, _) = gate(ctx, model_id, meta)?;
    match run(ctx, model_id, input, meta).await {
        Ok(r) => Ok(LlmResult { model_id: model_id.into(), stub: ctx.cfg.stub_llm, text: r.text, images_dropped: r.images_dropped }),
        Err(e) => {
            let msg = e.message();
            Ok(LlmResult {
                model_id: model_id.into(),
                stub: true,
                text: if msg.contains("no API key") { format!("[{msg}, then send again.]") } else { format!("[{} failed: {}]", m.name, msg) },
                images_dropped: false,
            })
        }
    }
}

/// Measured traits for one model (the runner's cost estimate and the local-slot memory check use them).
pub fn traits_of(ctx: &Ctx, m: &Model) -> Traits {
    let stats = ctx.global.read(|g| g.model_stats.as_ref().and_then(|s| s.get(&m.id).cloned()));
    routing::traits(m, stats.as_ref())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_paid_key_ranks_after_the_router_and_free_models_while_the_router_can_take_the_task() {
        let m = |id: &str, name: &str, kind: &str, prov: &str| Model { id: id.into(), name: name.into(), kind: kind.into(), provider_id: prov.into(), active: true, policies: vec![], remote_id: None };
        let sc = |m: Model, score: f64| Scored { t: traits(&m, None), model: m, score, note: String::new() };
        let ds = m("deepseek-chat", "DeepSeek Chat (V3)", "cloud", "deepseek");
        let gpt = m("gpt-4.1-mini", "GPT-4.1 mini", "cloud", "openai");
        let glm = m("shared-1-afliz-ai-router-pro-afliz/glm-4.7-flash", "GLM 4.7 Flash", "cloud", "shared-1-afliz-ai-router-pro-afliz");
        let local = m("qwen2.5-coder:7b", "Qwen2.5 Coder 7B", "local", "ollama");
        let ids = |v: &[Scored]| v.iter().map(|e| e.model.id.clone()).collect::<Vec<_>>();
        // DeepSeek scores highest; the router's model goes first, the paid keys keep their order after the free ones
        let mut v = vec![sc(ds.clone(), 9.0), sc(gpt.clone(), 8.0), sc(local.clone(), 5.0), sc(glm.clone(), 2.6)];
        assert_eq!(paid_after_router(&mut v).as_deref(), Some("DeepSeek Chat (V3)"));
        assert_eq!(ids(&v), [local.id.clone(), glm.id.clone(), ds.id.clone(), gpt.id.clone()]);
        // the router already first: nothing held back, order unchanged
        let mut v = vec![sc(glm.clone(), 9.0), sc(ds.clone(), 8.0)];
        assert_eq!(paid_after_router(&mut v), None);
        assert_eq!(ids(&v), [glm.id.clone(), ds.id.clone()]);
        // no router or organization's model to use: ranked as before (a paid key may win over a local one)
        let mut v = vec![sc(ds.clone(), 9.0), sc(local.clone(), 5.0)];
        assert_eq!(paid_after_router(&mut v), None);
        assert_eq!(ids(&v), [ds.id, local.id]);
    }

    #[tokio::test]
    async fn afliz_ai_router_is_a_provider_under_its_own_name() {
        let dir = std::env::temp_dir().join(format!("koy-router-{}", crate::util::rand_hex(6)));
        let ctx = crate::context::test_ctx(&dir);
        let j = json!({ "models": [{ "name": "Afliz AI Router", "baseUrl": "https://relay.afliz.com/v1/koy", "apiKey": "router-token", "models": ["afliz-router"], "orgId": "", "orgName": "Afliz", "via": "plan", "plan": "pro" }] });
        apply_shared_models(&ctx, &read_shared_models(&j));
        let p = ctx.global.read(|g| g.providers.iter().filter(|p| p.id.starts_with(SHARED_PREFIX)).cloned().collect::<Vec<_>>());
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].id, "shared-afliz-ai-router");
        assert_eq!(p[0].endpoint.as_deref(), Some("https://relay.afliz.com/v1/koy"));
        assert_eq!(ctx.secrets.get("provider:shared-afliz-ai-router").as_deref(), Some("router-token"));
        // a fresh token an hour later replaces the old one, with no second provider
        let j2 = json!({ "models": [{ "name": "Afliz AI Router", "baseUrl": "https://relay.afliz.com/v1/koy", "apiKey": "newer-token", "models": ["afliz-router"], "orgId": "", "orgName": "Afliz", "via": "plan" }] });
        apply_shared_models(&ctx, &read_shared_models(&j2));
        assert_eq!(ctx.global.read(|g| g.providers.iter().filter(|p| p.id.starts_with(SHARED_PREFIX)).count()), 1);
        assert_eq!(ctx.secrets.get("provider:shared-afliz-ai-router").as_deref(), Some("newer-token"));
    }

    #[tokio::test]
    async fn afliz_ai_router_competes_as_one_candidate_and_its_own_models_run_only_when_pinned() {
        use crate::afliz_auto::{is_auto, is_router_model, stats_key, MODEL_ID};
        let dir = std::env::temp_dir().join(format!("koy-auto-{}", crate::util::rand_hex(6)));
        let ctx = crate::context::test_ctx(&dir);
        let j = json!({ "models": [{ "name": "Afliz AI Router", "baseUrl": "https://relay.afliz.com/v1/koy", "apiKey": "router-token", "models": ["afliz-fast", "afliz-pro"], "orgId": "", "orgName": "Afliz" }] });
        apply_shared_models(&ctx, &read_shared_models(&j));
        apply_shared_models(&ctx, &read_shared_models(&j)); // a renewal keeps one auto
        let router: Vec<Model> = ctx.global.read(|g| g.models.iter().filter(|m| m.provider_id == crate::account::ROUTER_PROVIDER).cloned().collect());
        assert_eq!(router.iter().map(|m| (m.id.as_str(), m.remote())).collect::<Vec<_>>(), vec![("afliz-fast", "afliz-fast"), ("afliz-pro", "afliz-pro"), (MODEL_ID, "auto")]);
        assert_eq!(router.iter().find(|m| is_auto(m)).unwrap().name, "Afliz AI Router (auto)");
        // KOY Router ranks the router once, as its auto; never its models one by one
        for profile in ["balanced", "fast", "performance", "reliable"] {
            let ranked = router_ranking(&ctx, profile, None, &TaskTraits::default());
            assert!(ranked.iter().any(|(m, _, _)| is_auto(m)), "{profile}");
            assert!(!ranked.iter().any(|(m, _, _)| is_router_model(m)), "{profile}");
        }
        assert!(auto_candidates(&ctx).iter().any(is_auto) && !auto_candidates(&ctx).iter().any(is_router_model));
        let r = resolve(&ctx, "balanced", None, &TaskTraits::default());
        assert!(r.candidates.unwrap().iter().any(|c| c.model_id == MODEL_ID && c.note.contains("included in your plan")));
        // a model the person pinned is that model
        let r = resolve(&ctx, "balanced", None, &TaskTraits { model_id: Some("afliz-pro".into()), ..Default::default() });
        assert_eq!(r.model_id.as_deref(), Some("afliz-pro"));
        // its traits follow the task class until KOY has measured that class
        let auto_of = |c: &str| {
            let task = TaskTraits { goal: Some(c.into()), ..Default::default() };
            router_ranking(&ctx, "balanced", None, &task).into_iter().find(|(m, _, _)| is_auto(m)).unwrap().2
        };
        let (simple, complex) = (auto_of("fix a typo"), auto_of("refactor the parser"));
        assert!(simple.speed > complex.speed && complex.quality > simple.quality && !complex.measured);
        ctx.global.write(|g| {
            g.model_stats.get_or_insert_with(Default::default).insert(stats_key("complex"), ModelStats { calls: 4.0, failures: 0.0, total_ms: 8000.0, out_tokens: 800.0 });
        });
        let measured = auto_of("refactor the parser");
        assert!(measured.measured && measured.speed != complex.speed);
        assert!(!auto_of("fix a typo").measured);
    }

    // Afliz AI Router and the account portal: the official edition only
    #[ignore = "the official edition only"]
    #[tokio::test]
    async fn the_portal_s_shared_models_become_providers_and_go_with_it() {
        let dir = std::env::temp_dir().join(format!("koy-shared-{}", crate::util::rand_hex(6)));
        let ctx = crate::context::test_ctx(&dir);
        let j = json!({ "models": [
            { "orgId": "7", "orgName": "Afliz", "name": "GLM", "baseUrl": "https://glm.afliz.com/v1/", "apiKey": "sk-1", "models": ["glm-4.7-flash"] },
            { "orgId": "7", "orgName": "Afliz", "name": "bad", "baseUrl": "glm.afliz.com", "apiKey": "", "models": ["x"] }
        ] });
        let shared = read_shared_models(&j);
        assert_eq!(shared.len(), 1);
        apply_shared_models(&ctx, &shared);
        apply_shared_models(&ctx, &shared); // a renewal changes nothing
        let p = ctx.global.read(|g| g.providers.iter().filter(|p| p.id.starts_with(SHARED_PREFIX)).cloned().collect::<Vec<_>>());
        assert_eq!(p.len(), 1);
        assert_eq!((p[0].id.as_str(), p[0].kind_type.as_str(), p[0].endpoint.as_deref()), ("shared-7-glm", "custom", Some("https://glm.afliz.com/v1")));
        assert_eq!(ctx.secrets.get("provider:shared-7-glm").as_deref(), Some("sk-1"));
        let m = ctx.global.read(|g| g.models.iter().filter(|m| m.provider_id == "shared-7-glm").cloned().collect::<Vec<_>>());
        assert_eq!(m.len(), 1);
        assert_eq!((m[0].remote(), m[0].active), ("glm-4.7-flash", true));

        assert!(crate::account::afliz_employee(Some("Anh@Afliz.com")));
        assert!(!crate::account::afliz_employee(Some("minh@acme.vn")) && !crate::account::afliz_employee(Some("x@afliz.com.vn")) && !crate::account::afliz_employee(None));

        apply_shared_models(&ctx, &[]);
        assert!(ctx.global.read(|g| !g.providers.iter().any(|p| p.id.starts_with(SHARED_PREFIX)) && !g.models.iter().any(|m| m.provider_id.starts_with(SHARED_PREFIX))));
        assert_eq!(ctx.secrets.get("provider:shared-7-glm"), None);
    }
}
