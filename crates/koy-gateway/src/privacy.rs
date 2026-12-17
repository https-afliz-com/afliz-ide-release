//! Privacy mode (Settings → Privacy, the lock in the status bar): local models only. While it is on, the gateway
//! refuses every call to a cloud model — the user's own keys, Claude Code, Afliz AI Router and organizations' shared
//! models alike — before anything is sent, and routing (KOY AI Router, Auto, the profiles) never picks one.
//!
//! "Local" is a local provider (Ollama, LM Studio, MLX) or a custom OpenAI-compatible endpoint on this computer's
//! loopback address (a llama.cpp `llama-server`, say). What still reaches Afliz while it is on is listed next to the
//! switch (apps/frontend `PrivacySection`): it isn't model traffic.

use crate::context::Ctx;
use crate::errors::{conflict, HttpError};
use crate::types::ProviderRec;
use serde_json::json;

/// The switch's name, as the UI shows it: every refusal names it.
pub const SWITCH: &str = "Privacy mode";
pub const CODE: &str = "PRIVACY_MODE";

pub fn on(ctx: &Ctx) -> bool {
    ctx.global.read(|g| g.settings.privacy_mode == Some(true))
}

/// An endpoint on this computer (127.0.0.0/8, ::1, localhost).
pub fn loopback(endpoint: Option<&str>) -> bool {
    let Some(u) = endpoint.and_then(|e| url::Url::parse(e.trim()).ok()) else { return false };
    match u.host() {
        Some(url::Host::Domain(d)) => d.eq_ignore_ascii_case("localhost") || d.to_ascii_lowercase().ends_with(".localhost"),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

/// Whether a call to this provider stays on this computer.
pub fn stays_local(p: &ProviderRec) -> bool {
    p.kind == "local" || (p.kind_type == "custom" && loopback(p.endpoint.as_deref()))
}

/// Privacy mode is on and this provider is in the cloud: the call must not be made.
pub fn blocks(ctx: &Ctx, p: &ProviderRec) -> bool {
    on(ctx) && !stays_local(p)
}

/// Why a cloud call was refused (409 PRIVACY_MODE), naming the switch and where it is.
pub fn refusal(p: &ProviderRec) -> HttpError {
    conflict(
        CODE,
        format!("{SWITCH} is on, so KOY uses local models only and sent nothing to {}. Turn {SWITCH} off (Settings → Privacy, or the lock in the status bar) to use cloud models.", p.name),
    )
    .details(json!({ "providerId": p.id, "setting": "privacyMode" }))
}

/// No local model can run the call while privacy mode is on.
pub fn no_local_model() -> HttpError {
    conflict(
        CODE,
        format!("{SWITCH} is on and no local model is ready. Turn on a model in Connections → Model keys → Local LLM (Ollama, LM Studio, MLX or a server on this computer), or turn {SWITCH} off (Settings → Privacy, or the lock in the status bar)."),
    )
    .details(json!({ "goTo": "connections", "setting": "privacyMode" }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(kind_type: &str, kind: &str, endpoint: Option<&str>) -> ProviderRec {
        ProviderRec { id: kind_type.into(), kind_type: kind_type.into(), name: kind_type.into(), kind: kind.into(), status: "connected".into(), data_transfer_allowed: Some(true), endpoint: endpoint.map(str::to_string), last_error: None, checked_at: None }
    }

    #[test]
    fn loopback_addresses() {
        for e in ["http://127.0.0.1:8080/v1", "http://localhost:8080", "http://[::1]:8080/v1", "http://127.1.2.3/v1", "http://llama.localhost/v1"] {
            assert!(loopback(Some(e)), "{e}");
        }
        for e in ["https://api.openai.com/v1", "http://192.168.1.20:8080/v1", "http://localhost.example.com/v1", "not a url"] {
            assert!(!loopback(Some(e)), "{e}");
        }
        assert!(!loopback(None));
    }

    #[test]
    fn what_stays_local() {
        assert!(stays_local(&rec("ollama", "local", Some("http://127.0.0.1:11434"))));
        assert!(stays_local(&rec("mlx", "local", Some("http://127.0.0.1:8080/v1"))));
        // llama.cpp's llama-server through the custom provider, on this computer
        assert!(stays_local(&rec("custom", "cloud", Some("http://127.0.0.1:8080/v1"))));
        assert!(!stays_local(&rec("custom", "cloud", Some("https://gateway.example.com/v1"))));
        assert!(!stays_local(&rec("openai", "cloud", Some("http://127.0.0.1:8080/v1"))));
        assert!(!stays_local(&rec("anthropic", "cloud", None)));
    }

    /// Privacy mode end to end in the gateway: a cloud model is refused before anything is sent, a local one answers,
    /// routing only offers local models and says so.
    #[tokio::test]
    async fn refuses_cloud_calls_and_lets_local_ones_through() {
        use crate::events::EventMeta;
        use crate::llm::{ChatTurn, CompletionInput};
        use crate::types::Model;
        use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
        // One OpenAI-compatible server stands in for both the cloud provider and the local one: it counts the calls.
        let calls = std::sync::Arc::new(AtomicUsize::new(0));
        let c2 = calls.clone();
        let app = axum::Router::new().route(
            "/v1/chat/completions",
            axum::routing::post(move |axum::Json(b): axum::Json<serde_json::Value>| {
                c2.fetch_add(1, SeqCst);
                async move { axum::Json(json!({ "choices": [{ "message": { "role": "assistant", "content": format!("hi from {}", b["model"].as_str().unwrap_or("")) } }], "usage": { "prompt_tokens": 3, "completion_tokens": 4 } })) }
            }),
        );
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/v1", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        let dir = std::env::temp_dir().join(format!("koy-privacy-{}", crate::util::rand_hex(6)));
        let cfg = crate::config::load(crate::config::Overrides { data_dir: Some(dir.clone()), env: Some(crate::config::KoyEnv::Development), stub_llm: Some(false), port: Some(0), token: Some("t".into()), ollama_models_dir: Some(dir.join("ollama")), ..Default::default() }).unwrap();
        let ctx = crate::context::create(cfg, None).unwrap();
        ctx.global.write(|g| {
            g.providers.retain(|p| p.id != "openai" && p.id != "lmstudio");
            g.models.retain(|m| m.provider_id != "openai");
            g.providers.push(ProviderRec { id: "openai".into(), kind_type: "openai".into(), name: "OpenAI".into(), kind: "cloud".into(), status: "connected".into(), data_transfer_allowed: Some(true), endpoint: Some(base.clone()), ..Default::default() });
            g.providers.push(ProviderRec { id: "lmstudio".into(), kind_type: "lmstudio".into(), name: "LM Studio".into(), kind: "local".into(), status: "no-key-needed".into(), endpoint: Some(base.clone()), ..Default::default() });
            g.models.push(Model { id: "gpt-test-mini".into(), name: "GPT test mini".into(), kind: "cloud".into(), provider_id: "openai".into(), active: true, policies: vec![], remote_id: None });
            g.models.push(Model { id: "lmstudio:qwen2.5-coder-7b".into(), name: "qwen2.5-coder 7B".into(), kind: "local".into(), provider_id: "lmstudio".into(), active: true, policies: vec![], remote_id: Some("qwen2.5-coder-7b".into()) });
        });
        ctx.secrets.set("provider:openai", "sk-test").unwrap();
        let input = CompletionInput { messages: vec![ChatTurn::user("hello")], ..Default::default() };
        let meta = EventMeta::default();
        // off: the cloud model answers
        assert_eq!(crate::models::run(&ctx, "gpt-test-mini", &input, &meta).await.unwrap().text, "hi from gpt-test-mini");
        assert_eq!(calls.load(SeqCst), 1);
        crate::settings::patch(&ctx, &json!({ "privacyMode": true })).unwrap();
        // on: refused, nothing sent, and the error names the switch
        match crate::models::run(&ctx, "gpt-test-mini", &input, &meta).await {
            Err(crate::models::CallError::Http(e)) => assert!(e.code == CODE && e.message.starts_with("Privacy mode is on"), "{e:?}"),
            r => panic!("{:?}", r.map(|c| c.text)),
        }
        assert_eq!(calls.load(SeqCst), 1);
        // a local model still answers
        assert_eq!(crate::models::run(&ctx, "lmstudio:qwen2.5-coder-7b", &input, &meta).await.unwrap().text, "hi from qwen2.5-coder-7b");
        // routing offers local models only, and says why it picked one
        let scope = crate::router::Scope { task: crate::routing::TaskTraits { goal: Some("fix a typo in the readme".into()), ..Default::default() }, ..crate::router::Scope::general() };
        let pool = crate::router::pool(&ctx, &scope);
        assert!(!pool.is_empty() && pool.iter().all(|e| e.model.kind == "local"), "{:?}", pool.iter().map(|e| &e.model.id).collect::<Vec<_>>());
        assert!(!crate::models::auto_candidates(&ctx).iter().any(|m| m.id == "gpt-test-mini"));
        let e = pool.iter().find(|e| e.model.id == "lmstudio:qwen2.5-coder-7b").unwrap();
        assert_eq!(crate::router::hint(&ctx, &scope, e, "best fit for the task (score 0.71)", None), "Picked qwen2.5-coder 7B: simple task, best fit of your models, local model ready, privacy mode on");
        let routed = crate::router::complete(&ctx, &scope, &crate::router::Request { full: input.clone(), ..Default::default() }, &meta).await.unwrap();
        assert!(routed.hint.contains("local model ready") && routed.hint.ends_with("privacy mode on"), "{}", routed.hint);
        // with no local model left, the error still names the switch
        ctx.global.write(|g| g.models.iter_mut().filter(|m| m.kind == "local").for_each(|m| m.active = false));
        assert_eq!(crate::models::no_active_model(&ctx).code, CODE);
    }

    #[test]
    fn refusal_names_the_switch() {
        let e = refusal(&rec("anthropic", "cloud", None));
        assert_eq!(e.code, CODE);
        assert!(e.message.contains("Privacy mode is on") && e.message.contains("sent nothing to anthropic") && e.message.contains("Settings → Privacy"));
    }
}
