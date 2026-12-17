//! Built-in catalogs (routing profiles, provider types, apps) and the initial / migrated global data.

use crate::types::*;
use serde::{Deserialize, Serialize};
use serde_json::Map;
use std::collections::BTreeMap;
use std::sync::LazyLock;

/// PRD "Model routing profiles". Each profile points at a default model; Auto resolves at runtime.
pub static PROFILES: LazyLock<Vec<RoutingProfile>> = LazyLock::new(|| serde_json::from_str(include_str!("../data/profiles.json")).unwrap());
pub fn profile_by_key(k: &str) -> RoutingProfile {
    PROFILES.iter().find(|p| p.key == k).cloned().unwrap_or_else(|| PROFILES[0].clone())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderTypeDef {
    pub name: String,
    pub kind: String,
    pub needs_key: bool,
    pub needs_endpoint: bool,
    pub default_endpoint: Option<String>,
    pub endpoint_hint: Option<String>,
    /// Models added when the provider is connected. Everything else comes from live discovery.
    pub models: Vec<(String, String)>,
}
pub static PROVIDER_TYPE_DEFS: LazyLock<BTreeMap<String, ProviderTypeDef>> = LazyLock::new(|| {
    let mut defs: BTreeMap<String, ProviderTypeDef> = serde_json::from_str(include_str!("../data/provider-types.json")).unwrap();
    // KOY_OLLAMA_ENDPOINT / KOY_LMSTUDIO_ENDPOINT / KOY_MLX_ENDPOINT replace a local runtime's default address. The API tests point them at
    // a closed port so a server running on the test machine (an Ollama serving other work) never joins their routing.
    for (kind, var) in [("ollama", "KOY_OLLAMA_ENDPOINT"), ("lmstudio", "KOY_LMSTUDIO_ENDPOINT"), ("mlx", "KOY_MLX_ENDPOINT")] {
        if let (Some(d), Some(e)) = (defs.get_mut(kind), std::env::var(var).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty())) {
            d.default_endpoint = Some(e);
        }
    }
    defs
});
pub fn provider_type(t: &str) -> Option<&'static ProviderTypeDef> {
    PROVIDER_TYPE_DEFS.get(t)
}

/// Model IDs shipped by earlier KOY builds that the providers never served (or placeholders). `None` drops the model.
pub fn legacy_model_id(id: &str) -> Option<Option<&'static str>> {
    Some(match id {
        "claude-sonnet-5" => Some("claude-sonnet-5-5"),
        "gpt-5.2" => Some("gpt-5.5"),
        "gemini-2.5-pro" | "gemini-2.5-flash" => Some("gemini-3.8-flash"),
        "deepseek-v3" => Some("qwen2.5-coder:7b"),
        "qwen2.5-coder-7b" => Some("qwen2.5-coder:7b"),
        "llama3-8b" => Some("llama3.1:8b"),
        "kimi-k2" | "azure-gpt-5.2" | "bedrock-claude-sonnet" | "custom-model" => None,
        _ => return None,
    })
}
pub fn canonical_model_id(id: Option<&str>) -> Option<String> {
    let id = id?;
    match legacy_model_id(id) {
        Some(to) => to.map(str::to_string),
        None => Some(id.to_string()),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppPerm {
    pub key: String,
    pub label: String,
    pub required: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppField {
    pub key: String,
    pub label: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub required: bool,
    pub placeholder: Option<String>,
    pub secret: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppDef {
    pub key: String,
    pub name: String,
    pub icon: String,
    pub used_in: String,
    pub perms: Vec<AppPerm>,
    pub os_scope: Option<String>,
    pub auth: String,
    pub fields: Vec<AppField>,
}
pub static APP_DEFS: LazyLock<Vec<AppDef>> = LazyLock::new(|| serde_json::from_str(include_str!("../data/app-defs.json")).unwrap());

/// Apps that earlier builds offered and were removed; their saved state and credentials are deleted on start.
pub const REMOVED_APPS: &[(&str, &[&str])] =
    &[("jenkins", &["apiToken"]), ("argocd", &["token"]), ("jira", &["apiToken"]), ("notion", &["token"]), ("slack", &["botToken"])];

pub const DEFAULT_RAIL: &[&str] = &["explorer", "scm", "agents", "tasks", "robotics", "connections"];

pub fn default_settings() -> Settings {
    Settings {
        theme: "dark".into(),
        text_scale: "medium".into(),
        telemetry_consent: None,
        tier: "community".into(),
        rail_order: DEFAULT_RAIL.iter().map(|s| s.to_string()).collect(),
        selected_model_id: None,
        routing_profile: "balanced".into(),
        github_client_id: None,
        jira_client_id: None,
        mail_notify_to: None,
        notifications: NotificationToggles { approval_needed: true, change_rejected: true, warning_raised: true, task_failed: true },
        device_check_done: false,
        max_local_runners: 1,
        model_mode: None,
        afliz_router: None,
        router_notice_done: None,
        issues_repo: None,
        issue_watch: None,
        agent_memory: None,
        auto_retry: None,
        autoscale: None,
        orchestrator_advice: None,
        paid_fallback: None,
        privacy_mode: None,
        usd_vnd_rate: None,
        task_archive_days: None,
        task_trash_days: None,
        ga_measurement_id: None,
        projects_dir: None,
        extra: Map::new(),
    }
}

pub fn provider(kind_type: &str, data_transfer: Option<bool>, status: &str) -> ProviderRec {
    let t = provider_type(kind_type).expect("known provider type");
    ProviderRec {
        id: kind_type.into(),
        kind_type: kind_type.into(),
        name: t.name.clone(),
        kind: t.kind.clone(),
        status: status.into(),
        data_transfer_allowed: data_transfer,
        endpoint: t.default_endpoint.clone(),
        last_error: None,
        checked_at: None,
    }
}
pub fn model(id: &str, name: &str, provider_id: &str, active: bool, policies: &[&str]) -> Model {
    Model {
        id: id.into(),
        name: name.into(),
        kind: provider_type(provider_id).map(|t| t.kind.clone()).unwrap_or_else(|| "cloud".into()),
        provider_id: provider_id.into(),
        active,
        policies: policies
            .iter()
            .enumerate()
            .map(|(i, text)| ModelPolicy { id: format!("p{}", i + 1), model_id: id.into(), text: text.to_string(), enabled: true })
            .collect(),
        remote_id: None,
    }
}

fn empty_global(providers: Vec<ProviderRec>, models: Vec<Model>, migrations: Option<Vec<String>>) -> GlobalData {
    GlobalData {
        claude_code_removed: None,
        jira: None,
        agent_defaults: None,
        account: None,
        workspace_folders: None,
        install_id: None,
        announced: None,
        access_tokens: None,
        providers,
        models,
        apps: BTreeMap::new(),
        github: None,
        github_app: None,
        settings: default_settings(),
        recent: vec![],
        notifications: vec![],
        trust: BTreeMap::new(),
        seq: 0,
        model_stats: None,
        router_usage: None,
        cost_months: None,
        migrations,
        issue_watch: None,
        client_id: None,
        mcp_servers: None,
        extra: Map::new(),
    }
}

/// Initial data. `demo` (sandbox and stub-model tests only) seeds example cloud providers, models and policies; real
/// installs start with just the local Ollama provider — models are discovered from what is actually installed.
pub fn default_global(demo: bool) -> GlobalData {
    if !demo || !crate::config::SANDBOX_AVAILABLE {
        let mut g = empty_global(vec![provider("ollama", None, "no-key-needed")], vec![], Some(vec!["real-data-v1".into(), "local-default-7b".into()]));
        // a new install: Afliz AI Router is the default AI (an existing install keeps what it uses, account.rs `router_chosen`)
        g.settings.afliz_router = Some("on".into());
        return g;
    }
    // Sandbox and tests only (the stub model's demo providers and models).
    empty_global(
        vec![provider("anthropic", Some(true), "not-configured"), provider("openai", Some(true), "not-configured"), provider("ollama", None, "no-key-needed")],
        vec![
            model("claude-opus-5-5", "Claude Opus 5.5", "anthropic", true, &[]),
            model("claude-sonnet-5-5", "Claude Sonnet 5.5", "anthropic", true, &["Allowed for: Planner, Coder, Security reviewer", "Requires reviewer approval on write actions"]),
            model("claude-haiku-4-5", "Claude Haiku 4.5", "anthropic", true, &[]),
            model("gpt-5.5", "GPT-5.5", "openai", true, &["Allowed for: Security reviewer (read-only)"]),
            // Local models run on Ollama; tags are `name:size`. The 7B is the Private / local default; the 1.5B the fast fallback.
            model("qwen2.5-coder:7b", "Qwen2.5-Coder 7B", "ollama", true, &["Outbound network denied by default"]),
            model("qwen2.5-coder:1.5b", "Qwen2.5-Coder 1.5B", "ollama", true, &[]),
            model("llama3.1:8b", "Llama 3.1 8B", "ollama", false, &[]),
        ],
        None,
    )
}

/// Example policies the demo seed used to ship — removed from real installs by the real-data migration.
pub const DEMO_POLICIES: &[&str] = &[
    "Allowed for: Planner, Coder, Security reviewer",
    "Requires reviewer approval on write actions",
    "Allowed for: Security reviewer (read-only)",
    "Allowed for: Tester",
    "Outbound network denied by default",
];

/// Bring a global.json written by an older build up to date (model IDs, new settings keys, provider fields).
pub fn migrate_global(g: &mut GlobalData) -> bool {
    let mut changed = false;
    for p in g.providers.iter_mut() {
        if p.kind_type == "ollama" && (p.endpoint.as_deref() == Some("http://localhost:11434") || p.name == "Ollama / local") {
            p.name = "Ollama".into();
            changed = true;
        }
    }
    let mut out: Vec<Model> = vec![];
    let all = g.models.clone();
    for m in all.iter() {
        let Some(to) = legacy_model_id(&m.id) else {
            out.push(m.clone());
            continue;
        };
        changed = true;
        let Some(to) = to else { continue };
        let moved: Vec<ModelPolicy> = m.policies.iter().map(|p| ModelPolicy { model_id: to.into(), ..p.clone() }).collect();
        if let Some(existing) = out.iter_mut().find(|x| x.id == to) {
            existing.policies.extend(moved);
            continue;
        }
        if all.iter().any(|x| x.id == to) {
            // Arrives later in the list: its policies join it then.
            out.push(Model { id: to.into(), policies: moved, ..all.iter().find(|x| x.id == to).unwrap().clone() });
            continue;
        }
        let def = PROVIDER_TYPE_DEFS.values().flat_map(|t| t.models.iter()).find(|(id, _)| id == to);
        out.push(Model {
            id: to.into(),
            name: def.map(|d| d.1.clone()).unwrap_or_else(|| if m.provider_id == "ollama" { to.into() } else { m.name.clone() }),
            policies: moved,
            ..m.clone()
        });
    }
    // De-duplicate (a mapped model that also existed under its new id keeps one entry with every policy).
    let mut dedup: Vec<Model> = vec![];
    for m in out {
        if let Some(e) = dedup.iter_mut().find(|x| x.id == m.id) {
            for p in m.policies {
                if !e.policies.iter().any(|x| x.id == p.id && x.text == p.text) {
                    e.policies.push(p);
                }
            }
        } else {
            dedup.push(m);
        }
    }
    let mut out = dedup;
    // Providers seeded before Opus 5.5 existed get it too.
    if g.providers.iter().any(|p| p.id == "anthropic") && !out.iter().any(|m| m.id == "claude-opus-5-5") {
        out.insert(0, model("claude-opus-5-5", "Claude Opus 5.5", "anthropic", true, &[]));
        changed = true;
    }
    // The light local default (Private / local profile) — added for data from builds that predate it.
    if g.providers.iter().any(|p| p.id == "ollama") && !out.iter().any(|m| m.id == "qwen2.5-coder:1.5b") {
        out.push(model("qwen2.5-coder:1.5b", "Qwen2.5-Coder 1.5B", "ollama", true, &[]));
        changed = true;
    }
    // One-time: the 7B became the Private / local default — make sure it exists and is on (later user choices stick).
    let migrations = g.migrations.get_or_insert_with(Vec::new);
    if !migrations.iter().any(|m| m == "local-default-7b") && g.providers.iter().any(|p| p.id == "ollama") {
        if let Some(m7) = out.iter_mut().find(|m| m.id == "qwen2.5-coder:7b") {
            m7.active = true;
        } else {
            out.push(model("qwen2.5-coder:7b", "Qwen2.5-Coder 7B", "ollama", true, &[]));
        }
        migrations.push("local-default-7b".into());
        changed = true;
    }
    g.models = out;
    let sel = canonical_model_id(g.settings.selected_model_id.as_deref());
    if sel != g.settings.selected_model_id {
        g.settings.selected_model_id = sel;
        changed = true;
    }
    changed
}

#[derive(Debug, Clone)]
pub struct DefaultAgent {
    pub key: &'static str,
    pub name: &'static str,
    pub role: &'static str,
    pub icon: &'static str,
    pub tools: &'static [&'static str],
    pub profile: &'static str,
}
pub const DEFAULT_AGENTS: &[DefaultAgent] = &[
    DefaultAgent { key: "planner", name: "Planner", role: "Decomposes goals into sub-tasks", icon: "→", tools: &["fs:read"], profile: "balanced" },
    DefaultAgent { key: "coder", name: "Coder", role: "Implements changes in an isolated worktree", icon: "＜＞", tools: &["fs:read", "fs:write", "shell:allowlisted"], profile: "balanced" },
    DefaultAgent { key: "tester", name: "Tester", role: "Runs builds and tests", icon: "flask", tools: &["fs:read", "shell:allowlisted"], profile: "private-local" },
    DefaultAgent { key: "security", name: "Security reviewer", role: "Independent read-only review", icon: "shield", tools: &["fs:read"], profile: "review-only" },
];
