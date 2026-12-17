//! In-process event bus. The client renders state from these events (PRD §6); services react to each other through it.

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::VecDeque;
use tokio::sync::{broadcast, mpsc};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KoyEvent {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub schema_version: u8,
    pub request_id: Option<String>,
    pub project_id: Option<String>,
    pub actor_id: Option<String>,
    pub timestamp: String,
    pub payload: Value,
}
impl KoyEvent {
    pub fn str(&self, key: &str) -> Option<&str> {
        self.payload.get(key).and_then(Value::as_str)
    }
}

/// Envelope metadata every command carries (PRD §6).
#[derive(Debug, Clone, Default)]
pub struct EventMeta {
    pub request_id: Option<String>,
    pub project_id: Option<String>,
    pub actor_id: Option<String>,
    pub client: Option<String>,
}
impl EventMeta {
    pub fn project(&self, id: &str) -> Self {
        Self { project_id: Some(id.to_string()), ..self.clone() }
    }
    pub fn actor(&self, a: &str) -> Self {
        Self { actor_id: Some(a.to_string()), ..self.clone() }
    }
    pub fn of_project(id: &str) -> Self {
        Self { project_id: Some(id.to_string()), ..Default::default() }
    }
    pub fn of_actor(a: &str) -> Self {
        Self { actor_id: Some(a.to_string()), ..Default::default() }
    }
}

pub struct EventBus {
    ring: Mutex<VecDeque<KoyEvent>>,
    tx: broadcast::Sender<KoyEvent>,
    subs: Mutex<Vec<mpsc::UnboundedSender<KoyEvent>>>,
}

impl Default for EventBus {
    fn default() -> Self {
        Self::new()
    }
}

impl EventBus {
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(2048);
        Self { ring: Mutex::new(VecDeque::new()), tx, subs: Mutex::new(Vec::new()) }
    }

    pub fn emit(&self, kind: &str, payload: Value, meta: &EventMeta) -> KoyEvent {
        let payload = match payload {
            Value::Object(_) => payload,
            Value::Null => Value::Object(Map::new()),
            other => serde_json::json!({ "value": other }),
        };
        let ev = KoyEvent {
            id: crate::util::uuid(),
            kind: kind.to_string(),
            schema_version: 1,
            request_id: meta.request_id.clone(),
            project_id: meta.project_id.clone(),
            actor_id: meta.actor_id.clone(),
            timestamp: crate::util::now_iso(),
            payload,
        };
        {
            let mut r = self.ring.lock();
            r.push_back(ev.clone());
            if r.len() > 500 {
                r.pop_front();
            }
        }
        let _ = self.tx.send(ev.clone());
        self.subs.lock().retain(|s| s.send(ev.clone()).is_ok());
        ev
    }

    /// Every event, in order, for a service that reacts to them (handled on its own task, never re-entrantly).
    pub fn subscribe(&self) -> mpsc::UnboundedReceiver<KoyEvent> {
        let (tx, rx) = mpsc::unbounded_channel();
        self.subs.lock().push(tx);
        rx
    }
    /// For the SSE stream (a slow client may miss events; it reconnects with Last-Event-ID).
    pub fn stream(&self) -> broadcast::Receiver<KoyEvent> {
        self.tx.subscribe()
    }
    /// Events after `id` (a reconnecting client's Last-Event-ID).
    pub fn since(&self, id: Option<&str>) -> Vec<KoyEvent> {
        let Some(id) = id else { return vec![] };
        let r = self.ring.lock();
        match r.iter().position(|e| e.id == id) {
            Some(i) => r.iter().skip(i + 1).cloned().collect(),
            None => vec![],
        }
    }
}

/// Run `f` for every event from `rx` on its own task (the bus' subscribers).
pub fn on_events<F>(mut rx: mpsc::UnboundedReceiver<KoyEvent>, mut f: F)
where
    F: FnMut(KoyEvent) + Send + 'static,
{
    tokio::spawn(async move {
        while let Some(e) = rx.recv().await {
            f(e);
        }
    });
}
