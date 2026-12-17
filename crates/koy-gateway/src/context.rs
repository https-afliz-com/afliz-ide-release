//! Everything the gateway shares: configuration, the event bus, global state, secrets and each service's own state.

use crate::config::{Config, KoyEnv};
use crate::events::{EventBus, EventMeta};
use crate::secrets::{FileSecretStore, SecretStore};
use crate::store::JsonStore;
use crate::types::GlobalData;
use parking_lot::RwLock;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

pub struct AppCtx {
    pub cfg: Config,
    pub bus: EventBus,
    pub global: JsonStore<GlobalData>,
    pub secrets: Arc<dyn SecretStore>,
    pub models: crate::models::ModelsState,
    pub ollama: crate::ollama::OllamaState,
    pub github: crate::github::GitHubSvc,
    pub mail: crate::mail::MailService,
    pub projects: crate::project::Registry,
    pub issues: crate::issues::IssuesState,
    pub memory: crate::memory::Memory,
    pub analytics: crate::analytics::Analytics,
    pub signature: crate::signature::Signature,
    pub account: crate::account::AccountState,
    pub terminals: crate::terminals::Terminals,
    pub jira: crate::jira::JiraState,
    pub aiops: crate::aiops::AiopsState,
    /// The cost meter's session total (cost.rs).
    pub cost: crate::cost::CostState,
    /// The gateway's own base URL (set once it listens) — OAuth redirects come back to it.
    pub gateway_url: RwLock<String>,
    /// Stops background loops when the gateway closes.
    pub shutdown: CancellationToken,
}
pub type Ctx = Arc<AppCtx>;

impl AppCtx {
    pub fn gateway_url(&self) -> String {
        self.gateway_url.read().clone()
    }
    pub fn sandbox(&self) -> bool {
        self.cfg.env == KoyEnv::Sandbox
    }
}

/// Announcements every install sees once (in the notifications list).
const ANNOUNCE: &[(&str, &str)] = &[(
    "launch-trial",
    "Launch offer: sign in and every KOY feature is free for your first month — all sub-agents, any number of folders, access tokens. Paid plans are coming soon.",
)];

pub fn create(cfg: Config, secrets: Option<Arc<dyn SecretStore>>) -> anyhow::Result<Ctx> {
    // Demo data only for the sandbox and stub-model tests; development and production run on real data.
    let demo = cfg.env == KoyEnv::Sandbox || cfg.stub_llm;
    let global = JsonStore::open(&cfg.data_dir.join("global.json"), || crate::seed::default_global(demo));
    let secrets: Arc<dyn SecretStore> = match secrets {
        Some(s) => s,
        None => Arc::new(FileSecretStore::new(&cfg.data_dir)?),
    };
    let memory = crate::memory::Memory::new(&cfg.data_dir, secrets.as_ref());
    let ctx = Arc::new(AppCtx {
        bus: EventBus::new(),
        global,
        models: Default::default(),
        ollama: Default::default(),
        github: crate::github::GitHubSvc::default(),
        mail: crate::mail::MailService::new(cfg.mail_driver, cfg.platform, &cfg.data_dir),
        projects: Default::default(),
        issues: Default::default(),
        memory,
        analytics: crate::analytics::Analytics::new(&cfg.data_dir),
        signature: crate::signature::Signature::new(&cfg),
        account: Default::default(),
        terminals: crate::terminals::Terminals::new(cfg.platform),
        jira: Default::default(),
        aiops: Default::default(),
        cost: Default::default(),
        gateway_url: RwLock::new(String::new()),
        shutdown: CancellationToken::new(),
        secrets,
        cfg,
    });
    crate::models::init(&ctx);
    crate::connections::init(&ctx);
    crate::project::Registry::watch(&ctx);
    if ctx.cfg.env != KoyEnv::Sandbox {
        for (id, text) in ANNOUNCE {
            let seen = ctx.global.read(|g| g.announced.as_ref().is_some_and(|a| a.iter().any(|x| x == id)));
            if !seen {
                crate::settings::notify(&ctx, "info", text, "KOY IDE 2");
                ctx.global.write(|g| g.announced.get_or_insert_with(Vec::new).push(id.to_string()));
            }
        }
    }
    Ok(ctx)
}

/// Background work that starts once the gateway listens (never in the sandbox: it would reach real services).
pub fn start_background(ctx: &Ctx) {
    crate::account::start(ctx);
    crate::autoscale::start(ctx);
    crate::memory::start(ctx);
    if ctx.cfg.env != KoyEnv::Sandbox {
        crate::issues::start_watching(ctx);
        crate::jira::start_sync(ctx);
        crate::claude_code::start(ctx);
        crate::desk::start(ctx);
    }
    let _ = EventMeta::default();
}

/// A gateway context on a throwaway data folder (unit tests; needs a Tokio runtime).
#[cfg(test)]
pub fn test_ctx(dir: &std::path::Path) -> Ctx {
    let cfg = crate::config::load(crate::config::Overrides { data_dir: Some(dir.to_path_buf()), env: Some(KoyEnv::Sandbox), port: Some(0), token: Some("t".into()), ..Default::default() }).unwrap();
    create(cfg, None).unwrap()
}
