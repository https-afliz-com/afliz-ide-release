//! Afliz AI Router's smart auto, KOY IDE's side (design "Smart auto routing", approved 2026-11-11). KOY Router keeps
//! choosing among the models on this computer and the person's own keys; Afliz AI Router is one candidate, "Afliz AI
//! Router (auto)", and when it is chosen KOY sends model `auto` with what it knows about the task:
//!
//!   X-KOY-Task: simple|normal|complex          `routing::complexity` of the task
//!   X-KOY-Profile: auto|fast|balanced|…        the agent's routing profile
//!   X-KOY-Private: 1                           the workspace is high-risk or has secret findings
//!   X-KOY-Deadline-Ms: <ms>                    how long KOY waits for the answer (calls that aren't streamed)
//!
//! The router chooses its own model and says which in `X-Afliz-Route: <class> · <Afliz model> · thinking <level> · ~<n> s`
//! (streamed and not), using Afliz's model names only. KOY shows it on the reply's model line and on the agent's task,
//! and counts the call's time for that task class, so the speed KOY Router plans with for "Afliz AI Router (auto)" is
//! the one it really gets for simple, normal and complex work. The router's own models (`afliz-*`) stay in the list for
//! a person to pin: a pinned model is sent as that model and wins on the server.

use crate::router::Scope;
use crate::types::Model;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::future::Future;
use std::sync::Arc;

/// The candidate's model id (the router provider's id + its remote id, as `models::apply_shared_models` names a model
/// whose id is taken: `auto` is the chat's own "Auto").
pub const MODEL_ID: &str = "shared-afliz-ai-router/auto";
/// What is sent as `model`.
pub const REMOTE: &str = "auto";
pub const NAME: &str = "Afliz AI Router (auto)";

pub fn is_auto(m: &Model) -> bool {
    m.id == MODEL_ID
}
/// One of the router's own models: listed and pinnable, but never ranked against the others (its auto stands for them).
pub fn is_router_model(m: &Model) -> bool {
    m.provider_id == crate::account::ROUTER_PROVIDER && !is_auto(m)
}

/// What KOY tells the router about a call.
#[derive(Debug, Clone, PartialEq)]
pub struct Hints {
    pub task: &'static str,
    pub profile: &'static str,
    pub private: bool,
    pub deadline_ms: Option<u64>,
}

/// The routing profiles the router knows; review-only asks for the strongest model, anything else lets it decide.
pub fn profile_header(p: &str) -> &'static str {
    match p {
        "fast" => "fast",
        "balanced" => "balanced",
        "performance" | "review-only" => "performance",
        "reliable" => "reliable",
        "private-local" => "private-local",
        _ => "auto",
    }
}

impl Hints {
    /// From KOY Router's scope: its task class, the profile, and the workspace's risk (as `models::resolve` reads it).
    pub fn of(scope: &Scope, deadline_ms: Option<u64>) -> Self {
        let private = scope.trust.as_ref().is_some_and(|t| t.risk_level == "high" || !t.secret_findings.is_empty());
        Hints { task: crate::routing::complexity(&scope.task), profile: profile_header(&scope.profile), private, deadline_ms }
    }
    /// A call that came without a scope (a one-off helper call): the class from its last question, the router decides
    /// the rest.
    pub fn guess(input: &crate::llm::CompletionInput) -> Self {
        let goal = input.messages.iter().rev().find(|m| m.role == "user").map(|m| crate::util::take(&m.content, 2000).to_string());
        Hints { task: crate::routing::complexity(&crate::routing::TaskTraits { goal, ..Default::default() }), profile: "auto", private: false, deadline_ms: None }
    }
    pub fn headers(&self) -> Vec<(&'static str, String)> {
        let mut h = vec![("x-koy-task", self.task.to_string()), ("x-koy-profile", self.profile.to_string())];
        if self.private {
            h.push(("x-koy-private", "1".into()));
        }
        if let Some(ms) = self.deadline_ms {
            h.push(("x-koy-deadline-ms", ms.to_string()));
        }
        h
    }
}

/// The router's choice for one call, from `X-Afliz-Route`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Route {
    /// simple | normal | complex
    pub task: String,
    /// The Afliz model that answered ("Afliz Fast").
    pub model: String,
    /// none | low | medium | high
    pub thinking: String,
    /// About how long the router expected it to take.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seconds: Option<u32>,
}

/// A header value as text: UTF-8, or Latin-1 (how Node and the Fetch API put "·" on the wire).
pub fn header_text(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => bytes.iter().map(|b| *b as char).collect(),
    }
}

/// `normal · Afliz Fast (office) · thinking low · ~8 s`. None when it isn't one (then the reply shows what it shows
/// without the header). A model name that isn't Afliz's is never shown.
pub fn parse_route(v: &str) -> Option<Route> {
    let parts: Vec<&str> = v.split(['·', '|']).map(str::trim).filter(|p| !p.is_empty()).collect();
    let task = parts.first()?.to_ascii_lowercase();
    if !["simple", "normal", "complex"].contains(&task.as_str()) {
        return None;
    }
    let model = parts.get(1).map(|m| crate::util::take(m, 60).to_string()).filter(|m| m.to_ascii_lowercase().starts_with("afliz")).unwrap_or_else(|| crate::router::AFLIZ.to_string());
    let mut r = Route { task, model, thinking: String::new(), seconds: None };
    for p in parts.iter().skip(2) {
        if let Some(l) = p.strip_prefix("thinking").map(|l| l.trim().to_ascii_lowercase()) {
            if ["none", "low", "medium", "high"].contains(&l.as_str()) {
                r.thinking = l;
            }
        } else if let Some(c) = crate::re!(r"^~?\s*(\d+(?:\.\d+)?)\s*s$").captures(p) {
            r.seconds = c[1].parse::<f64>().ok().map(|s| s.round().max(1.0) as u32);
        }
    }
    Some(r)
}

#[derive(Clone)]
struct Call {
    hints: Hints,
    route: Arc<Mutex<Option<Route>>>,
}
tokio::task_local! {
    /// The hints for the calls inside `with_hints`, and the route the router reported for the last of them.
    static CALL: Call;
}

/// Run calls with these hints (None: as they are) and get back the router's choice for the last call to Afliz AI Router
/// (auto) among them.
pub async fn with_hints<F: Future>(hints: Option<Hints>, f: F) -> (F::Output, Option<Route>) {
    // boxed: the calls it wraps (a whole chat round) are big futures, and a debug build's stack is small
    let Some(hints) = hints else { return (Box::pin(f).await, None) };
    let sink = Arc::new(Mutex::new(None));
    let out = CALL.scope(Call { hints, route: sink.clone() }, Box::pin(f)).await;
    let r = sink.lock().take();
    (out, r)
}
pub fn hints() -> Option<Hints> {
    CALL.try_with(|c| c.hints.clone()).ok()
}
pub fn report(r: &Route) {
    let _ = CALL.try_with(|c| *c.route.lock() = Some(r.clone()));
}

/// Where a call's time is also counted: per task class.
pub fn stats_key(task: &str) -> String {
    format!("{MODEL_ID}#{task}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_routers_choice() {
        let r = parse_route("normal · Afliz Fast (office) · thinking low · ~8 s").unwrap();
        assert_eq!(r, Route { task: "normal".into(), model: "Afliz Fast (office)".into(), thinking: "low".into(), seconds: Some(8) });
        // Latin-1 on the wire (Node), and no time
        let v = header_text(b"complex \xb7 Afliz Pro \xb7 thinking medium");
        assert_eq!(parse_route(&v).unwrap(), Route { task: "complex".into(), model: "Afliz Pro".into(), thinking: "medium".into(), seconds: None });
        assert_eq!(parse_route("simple · Afliz Coder · thinking none · ~0.4 s").unwrap().seconds, Some(1));
        // never a provider's name, and nothing that isn't a route
        assert_eq!(parse_route("simple · gpt-oss-120b · thinking none · ~5 s").unwrap().model, "Afliz AI Router");
        assert_eq!(parse_route("whatever"), None);
        assert_eq!(parse_route(""), None);
    }

    #[test]
    fn says_what_it_knows_about_the_task() {
        let trust = crate::types::WorkspaceTrust { risk_level: "high".into(), ..Default::default() };
        let scope = Scope { profile: "review-only".into(), task: crate::routing::TaskTraits { goal: Some("Refactor the auth module".into()), ..Default::default() }, trust: Some(trust), ..Default::default() };
        let h = Hints::of(&scope, Some(90_000));
        assert_eq!(h.headers(), vec![("x-koy-task", "complex".into()), ("x-koy-profile", "performance".into()), ("x-koy-private", "1".into()), ("x-koy-deadline-ms", "90000".into())]);
        let h = Hints::of(&Scope { profile: "fast".into(), task: crate::routing::TaskTraits { goal: Some("fix a typo in the README".into()), ..Default::default() }, ..Default::default() }, None);
        assert_eq!(h.headers(), vec![("x-koy-task", "simple".into()), ("x-koy-profile", "fast".into())]);
        let g = Hints::guess(&crate::llm::CompletionInput { messages: vec![crate::llm::ChatTurn::user("add a greeting")], ..Default::default() });
        assert_eq!((g.task, g.profile, g.private), ("normal", "auto", false));
    }

    #[tokio::test]
    async fn the_route_comes_back_from_inside_the_call() {
        let h = Hints { task: "simple", profile: "auto", private: false, deadline_ms: None };
        let (out, r) = with_hints(Some(h.clone()), async {
            assert_eq!(hints(), Some(h.clone()));
            report(&Route { task: "simple".into(), model: "Afliz Fast".into(), ..Default::default() });
            7
        })
        .await;
        assert_eq!((out, r.map(|r| r.model)), (7, Some("Afliz Fast".to_string())));
        assert_eq!(with_hints(None, async { hints() }).await, (None, None));
    }
}
