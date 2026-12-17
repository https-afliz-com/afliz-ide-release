//! KOY gateway: the local REST + SSE API behind the desktop app, the afliz CLI and the SDK — projects, Git, agent tasks
//! and their review, chat with the Orchestrator, models and providers, connections. One process serves one user.

pub mod account;
pub mod afliz_auto;
pub mod agents;
pub mod autoscale;
pub mod aiops;
pub mod analytics;
pub mod appicons;
pub mod browser;
pub mod changesets;
pub mod chat;
pub mod chat_commands;
pub mod chat_context;
pub mod chat_files;
pub mod cli;
pub mod config;
pub mod connections;
pub mod context;
pub mod cost;
pub mod cron;
pub mod desk;
pub mod device;
pub mod diff;
pub mod errors;
pub mod events;
pub mod feedback;
pub mod files;
pub mod git;
pub mod github;
pub mod github_report;
pub mod homefs;
pub mod http;
pub mod intent;
pub mod issues;
pub mod jira;
pub mod koy_yaml;
pub mod llm;
pub mod mcp;
pub mod mcp_calls;
pub mod claude_code;
pub mod local_models;
pub mod logs;
pub mod loops;
pub mod mail;
pub mod memory;
pub mod models;
pub mod monitor;
pub mod ollama;
pub mod pipelines;
pub mod privacy;
pub mod project;
pub mod pulls;
pub mod redact;
pub mod report;
pub mod requirements;
pub mod requirements_doc;
pub mod retry;
pub mod robotics;
pub mod router;
pub mod routing;
pub mod runner;
pub mod scan;
pub mod search;
pub mod secret_slots;
pub mod secrets;
pub mod security;
pub mod seed;
pub mod settings;
pub mod signals;
pub mod signature;
pub mod store;
pub mod stub;
pub mod tasks;
pub mod terminals;
pub mod test_hooks;
pub mod tips;
pub mod tools;
pub mod trust;
pub mod types;
#[macro_use]
pub mod util;

pub use config::{Config, KoyEnv, Overrides};
pub use context::Ctx;

use std::path::PathBuf;
use std::sync::Arc;

/// A gateway that is listening. `close()` stops it and writes everything to disk.
pub struct RunningServer {
    pub url: String,
    pub token: String,
    pub port: u16,
    pub ctx: Ctx,
    stop: tokio_util::sync::CancellationToken,
    task: tokio::task::JoinHandle<()>,
}

impl RunningServer {
    pub async fn close(self) {
        let ctx = self.ctx.clone();
        ctx.shutdown.cancel();
        self.stop.cancel();
        let _ = tokio::time::timeout(std::time::Duration::from_secs(5), self.task).await;
        flush(&ctx);
    }
}

/// Everything in memory to disk (also used when the desktop app quits).
pub fn flush(ctx: &Ctx) {
    crate::aiops::stop(ctx);
    crate::jira::stop(ctx);
    crate::ollama::stop(ctx);
    ctx.terminals.close_all();
    ctx.memory.flush();
    for p in ctx.projects.all() {
        p.stop.cancel();
        p.store.flush();
    }
    ctx.global.flush();
}

/// How terminals in the app reach `afliz`: an explicit launcher (KOY_CLI_PATH), this repository's node CLI when
/// developing, else this binary's own `afliz` mode.
fn afliz_launcher() -> Option<String> {
    let q = |p: &std::path::Path| format!("\"{}\"", p.display());
    if let Some(p) = std::env::var("KOY_CLI_PATH").ok().filter(|p| std::path::Path::new(p).exists()) {
        return Some(if p.ends_with(".cjs") || p.ends_with(".js") { format!("node {}", q(std::path::Path::new(&p))) } else { q(std::path::Path::new(&p)) });
    }
    if let Some(bin) = std::env::var("KOY_GATEWAY_BIN").ok().map(PathBuf::from).filter(|p| p.exists()) {
        return Some(format!("{} afliz", q(&bin)));
    }
    let exe = std::env::current_exe().ok()?;
    let name = exe.file_stem()?.to_string_lossy().to_lowercase();
    // The gateway binary itself, or the desktop app (which forwards `--afliz …` to the same code).
    Some(if name.starts_with("koy-gateway") { format!("{} afliz", q(&exe)) } else { format!("{} --afliz", q(&exe)) })
}

/// Start the gateway: used by `koy-gateway` (standalone), by the desktop app (in-process) and by tests.
pub async fn start_server(overrides: Overrides, secrets: Option<Arc<dyn secrets::SecretStore>>) -> anyhow::Result<RunningServer> {
    let cfg = config::load(overrides)?;
    redact::register_secret(&cfg.token); // the gateway token never appears in output, chat or issues
    let ctx = context::create(cfg, secrets)?;
    let listener = tokio::net::TcpListener::bind((ctx.cfg.host.as_str(), ctx.cfg.port)).await?;
    let port = listener.local_addr()?.port();
    let url = format!("http://{}:{port}", ctx.cfg.host);
    *ctx.gateway_url.write() = url.clone();
    context::start_background(&ctx);
    if let Some(launcher) = afliz_launcher() {
        ctx.terminals.use_cli(&ctx.cfg.data_dir.join("bin"), &launcher, &url, &ctx.cfg.token);
    }
    let app = http::router(ctx.clone());
    let stop = tokio_util::sync::CancellationToken::new();
    let s2 = stop.clone();
    let task = tokio::spawn(async move {
        let _ = axum::serve(listener, app).with_graceful_shutdown(async move { s2.cancelled().await }).await;
    });
    Ok(RunningServer { token: ctx.cfg.token.clone(), url, port, ctx, stop, task })
}
