//! Local model manager on top of the Ollama server API: list, pull (with progress, pause, resume, cancel) and delete,
//! and KOY's own light runner, started on demand.

use crate::context::Ctx;
use crate::errors::{bad_request, conflict, ApiResult};
use crate::events::EventMeta;
use crate::llm::HTTP;
use futures::StreamExt;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct OllamaPull {
    pub name: String,
    pub status: String,
    pub completed: u64,
    pub total: u64,
    pub done: bool,
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub paused: Option<bool>,
}

#[derive(Default)]
pub struct OllamaState {
    pulls: Mutex<BTreeMap<String, (u64, OllamaPull)>>,
    seq: Mutex<u64>,
    aborts: Mutex<BTreeMap<String, CancellationToken>>,
    child: Mutex<Option<std::process::Child>>,
    starting: tokio::sync::Mutex<()>,
}

fn endpoint(ctx: &Ctx) -> String {
    crate::models::ensure_local_provider(ctx, "ollama").endpoint.unwrap_or_else(|| "http://127.0.0.1:11434".into()).trim_end_matches('/').to_string()
}

async fn reachable(ctx: &Ctx) -> bool {
    HTTP.get(format!("{}/api/version", endpoint(ctx))).timeout(Duration::from_millis(1500)).send().await.map(|r| r.status().is_success()).unwrap_or(false)
}

pub fn managed(ctx: &Ctx) -> bool {
    let mut c = ctx.ollama.child.lock();
    match c.as_mut() {
        Some(ch) => matches!(ch.try_wait(), Ok(None)),
        None => false,
    }
}

/// Make sure an Ollama server answers; start KOY's managed runner if needed. Concurrent callers share one start.
pub async fn ensure_running(ctx: &Ctx) -> bool {
    let _one = ctx.ollama.starting.lock().await;
    if reachable(ctx).await {
        return true;
    }
    let Some(bin) = ctx.cfg.ollama_bin.clone().filter(|b| b.exists()) else { return false };
    let Ok(url) = url::Url::parse(&endpoint(ctx)) else { return false };
    let host = url.host_str().unwrap_or("").to_string();
    if !["127.0.0.1", "localhost"].contains(&host.as_str()) {
        return false; // never start a server for a remote endpoint
    }
    if !managed(ctx) {
        let logs = ctx.cfg.data_dir.join("logs");
        let _ = std::fs::create_dir_all(&logs);
        let log = std::fs::OpenOptions::new().create(true).append(true).open(logs.join("ollama-serve.log"));
        let mut cmd = std::process::Command::new(&bin);
        cmd.arg("serve")
            .env("OLLAMA_HOST", format!("{}:{}", host, url.port().unwrap_or(11434)))
            .env("OLLAMA_NUM_PARALLEL", ctx.global.read(|g| g.settings.max_local_runners).to_string())
            .stdin(std::process::Stdio::null());
        if let Ok(f) = log {
            if let Ok(f2) = f.try_clone() {
                cmd.stdout(f).stderr(f2);
            }
        }
        if let Ok(child) = cmd.spawn() {
            *ctx.ollama.child.lock() = Some(child);
            ctx.bus.emit("ollama.started", json!({ "bin": bin.to_string_lossy(), "endpoint": url.origin().ascii_serialization() }), &EventMeta::default());
        }
    }
    for _ in 0..60 {
        if reachable(ctx).await {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    false
}

/// Stop the runner KOY started (an Ollama the user runs themselves is left alone).
pub fn stop(ctx: &Ctx) {
    if let Some(mut c) = ctx.ollama.child.lock().take() {
        let _ = c.kill();
    }
}

async fn get(ctx: &Ctx, path: &str) -> Result<Value, String> {
    let r = HTTP.get(format!("{}{}", endpoint(ctx), path)).timeout(Duration::from_secs(5)).send().await.map_err(|e| e.to_string())?;
    if !r.status().is_success() {
        return Err(format!("Ollama responded {}", r.status().as_u16()));
    }
    r.json().await.map_err(|e| e.to_string())
}

fn pulls(ctx: &Ctx) -> Vec<OllamaPull> {
    ctx.ollama.pulls.lock().values().map(|(_, p)| p.clone()).collect()
}

pub async fn status(ctx: &Ctx) -> Value {
    crate::models::sync_local_models(ctx);
    let ep = endpoint(ctx);
    let ps = pulls(ctx);
    let can_start = ctx.cfg.ollama_bin.is_some();
    let (v, tags, running) = tokio::join!(get(ctx, "/api/version"), get(ctx, "/api/tags"), get(ctx, "/api/ps"));
    match (v, tags) {
        (Ok(v), Ok(tags)) => {
            let running: Vec<String> = running.ok().and_then(|p| p["models"].as_array().map(|a| a.iter().map(|m| crate::util::js_str(&m["name"])).collect())).unwrap_or_default();
            let known: BTreeMap<String, bool> = crate::models::list_models(ctx).into_iter().filter(|m| m.provider_id == "ollama").map(|m| (m.remote().to_string(), m.active)).collect();
            let models: Vec<Value> = tags["models"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .iter()
                .map(|m| {
                    let name = crate::util::js_str(&m["name"]);
                    json!({
                        "name": name, "size": m["size"].as_u64().unwrap_or(0), "modifiedAt": m["modified_at"].clone(), "family": m["details"]["family"].clone(),
                        "parameterSize": m["details"]["parameter_size"].clone(), "quantization": m["details"]["quantization_level"].clone(),
                        "running": running.contains(&name), "active": known.get(&name).copied().unwrap_or(false),
                    })
                })
                .collect();
            json!({ "reachable": true, "endpoint": ep, "version": v["version"].clone(), "error": null, "pulls": ps, "canStart": can_start, "managed": managed(ctx), "models": models })
        }
        (Err(e), _) | (_, Err(e)) => {
            let refused = e.contains("Connection refused") || e.contains("error sending request");
            let error = if refused {
                if can_start { "Ollama isn't running. Start KOY's light runner, or your own Ollama app.".to_string() } else { format!("Ollama isn't running at {ep}. Start the Ollama app (or `ollama serve`) and refresh.") }
            } else {
                e
            };
            json!({ "reachable": false, "endpoint": ep, "version": null, "pulls": ps, "models": [], "canStart": can_start, "managed": false, "error": error })
        }
    }
}

fn emit_pull(ctx: &Ctx, p: &OllamaPull, meta: &EventMeta) {
    ctx.bus.emit("ollama.pullProgress", serde_json::to_value(p).unwrap(), meta);
}

/// Starts a pull in the background; progress arrives as `ollama.pullProgress` events and in `status().pulls`.
pub fn pull(ctx: &Ctx, name: &str, meta: &EventMeta) -> ApiResult<OllamaPull> {
    let cur = ctx.ollama.pulls.lock().get(name).map(|(_, p)| p.clone());
    if let Some(c) = &cur {
        if !c.done && c.paused != Some(true) {
            return Err(conflict("PULL_IN_PROGRESS", format!("{name} is already downloading")));
        }
    }
    // Resuming a paused download: Ollama keeps the downloaded part and continues from it.
    let resuming = cur.as_ref().is_some_and(|c| c.paused == Some(true));
    let st = OllamaPull {
        name: name.into(),
        status: if resuming { "resuming".into() } else { "starting".into() },
        completed: if resuming { cur.as_ref().unwrap().completed } else { 0 },
        total: if resuming { cur.as_ref().unwrap().total } else { 0 },
        done: false,
        error: None,
        paused: Some(false),
    };
    let gen = {
        let mut s = ctx.ollama.seq.lock();
        *s += 1;
        *s
    };
    ctx.ollama.pulls.lock().insert(name.into(), (gen, st.clone()));
    let (ctx2, meta2, name2) = (ctx.clone(), meta.clone(), name.to_string());
    tokio::spawn(async move { run_pull(&ctx2, &name2, gen, &meta2).await });
    Ok(st)
}

fn update(ctx: &Ctx, name: &str, gen: u64, f: impl FnOnce(&mut OllamaPull)) -> Option<OllamaPull> {
    let mut p = ctx.ollama.pulls.lock();
    match p.get_mut(name) {
        Some((g, st)) if *g == gen => {
            f(st);
            Some(st.clone())
        }
        _ => None,
    }
}

async fn run_pull(ctx: &Ctx, name: &str, gen: u64, meta: &EventMeta) {
    let cancel = CancellationToken::new();
    ctx.ollama.aborts.lock().insert(name.into(), cancel.clone());
    let result: Result<(), String> = async {
        ensure_running(ctx).await;
        let r = HTTP.post(format!("{}/api/pull", endpoint(ctx))).json(&json!({ "model": name, "stream": true })).send().await.map_err(|e| {
            if e.is_connect() { "Ollama isn't running".to_string() } else { e.to_string() }
        })?;
        if !r.status().is_success() {
            let s = r.status().as_u16();
            return Err(format!("Ollama responded {}: {}", s, crate::util::take(&r.text().await.unwrap_or_default(), 200)));
        }
        let mut stream = r.bytes_stream();
        let mut buf: Vec<u8> = vec![];
        let mut last = 0i64;
        loop {
            let chunk = tokio::select! { c = stream.next() => c, _ = cancel.cancelled() => return Err("aborted".into()) };
            let Some(chunk) = chunk else { break };
            buf.extend_from_slice(&chunk.map_err(|e| e.to_string())?);
            while let Some(nl) = buf.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = buf.drain(..=nl).collect();
                let line = String::from_utf8_lossy(&line).trim().to_string();
                if line.is_empty() {
                    continue;
                }
                let j: Value = serde_json::from_str(&line).map_err(|e| e.to_string())?;
                if let Some(e) = j["error"].as_str() {
                    return Err(e.to_string());
                }
                let st = update(ctx, name, gen, |st| {
                    if let Some(s) = j["status"].as_str() {
                        st.status = s.into();
                    }
                    if let Some(t) = j["total"].as_u64().filter(|t| *t > 0) {
                        st.total = t;
                        st.completed = j["completed"].as_u64().unwrap_or(0);
                    }
                });
                if let Some(st) = st {
                    if crate::util::now_ms() - last >= 400 {
                        last = crate::util::now_ms();
                        emit_pull(ctx, &st, meta);
                    }
                }
            }
        }
        Ok(())
    }
    .await;
    ctx.ollama.aborts.lock().remove(name);
    match result {
        Ok(()) => {
            update(ctx, name, gen, |st| {
                st.status = "success".into();
                st.done = true;
            });
            // A model the user just downloaded is meant to be used: register and switch it on.
            let _ = crate::models::test(ctx, "ollama", meta).await;
            if let Some(m) = crate::models::list_models(ctx).into_iter().find(|x| x.provider_id == "ollama" && x.remote() == name) {
                if !m.active {
                    let _ = crate::models::set_active(ctx, &m.id, true, None, meta);
                }
            }
        }
        Err(e) => {
            let cur = ctx.ollama.pulls.lock().get(name).cloned();
            match cur {
                Some((g, st)) if g == gen && st.paused != Some(true) && st.status != "cancelled" => {
                    update(ctx, name, gen, |st| {
                        st.error = Some(e);
                        st.status = "failed".into();
                        st.done = true;
                    });
                }
                Some((_, st)) => return emit_pull(ctx, &st, meta), // paused or cancelled by you
                None => return,
            }
        }
    }
    if let Some((_, st)) = ctx.ollama.pulls.lock().get(name).cloned() {
        emit_pull(ctx, &st, meta);
    }
    // Keep finished entries briefly so the UI can show the outcome.
    let (ctx2, name2) = (ctx.clone(), name.to_string());
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(60)).await;
        let mut p = ctx2.ollama.pulls.lock();
        if p.get(&name2).is_some_and(|(g, _)| *g == gen) {
            p.remove(&name2);
        }
    });
}

/// Pause a download: it stops, the downloaded part stays on disk, and pull() (Resume) continues from it.
pub fn pause(ctx: &Ctx, name: &str, meta: &EventMeta) -> ApiResult<OllamaPull> {
    let st = {
        let mut p = ctx.ollama.pulls.lock();
        let Some((_, st)) = p.get_mut(name).filter(|(_, s)| !s.done) else { return Err(conflict("NOT_DOWNLOADING", format!("{name} isn't downloading"))) };
        if st.paused == Some(true) {
            return Ok(st.clone());
        }
        st.paused = Some(true);
        st.status = "paused".into();
        st.clone()
    };
    if let Some(c) = ctx.ollama.aborts.lock().remove(name) {
        c.cancel();
    }
    emit_pull(ctx, &st, meta);
    Ok(st)
}

/// Cancel a download (running or paused) and delete what was downloaded so far.
pub fn cancel(ctx: &Ctx, name: &str, meta: &EventMeta) -> ApiResult<OllamaPull> {
    let (gen, st) = {
        let mut p = ctx.ollama.pulls.lock();
        let Some((g, st)) = p.get_mut(name).filter(|(_, s)| !s.done) else { return Err(conflict("NOT_DOWNLOADING", format!("{name} isn't downloading"))) };
        st.status = "cancelled".into();
        st.paused = Some(false);
        st.done = true;
        (*g, st.clone())
    };
    if let Some(c) = ctx.ollama.aborts.lock().remove(name) {
        c.cancel();
    }
    // Ollama names unfinished layers "<digest>-partial*"; with no other download running they are all this one's.
    let others = ctx.ollama.pulls.lock().iter().any(|(k, (_, p))| k != name && !p.done);
    if !others {
        let blobs = ctx.cfg.ollama_models_dir.join("blobs");
        if let Ok(rd) = std::fs::read_dir(&blobs) {
            for e in rd.flatten() {
                if crate::re!(r"-partial(-\d+)?$").is_match(&e.file_name().to_string_lossy()) {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
    }
    emit_pull(ctx, &st, meta);
    let (ctx2, name2) = (ctx.clone(), name.to_string());
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(5)).await;
        let mut p = ctx2.ollama.pulls.lock();
        if p.get(&name2).is_some_and(|(g, _)| *g == gen) {
            p.remove(&name2);
        }
    });
    Ok(st)
}

pub async fn remove(ctx: &Ctx, name: &str, meta: &EventMeta) -> ApiResult<()> {
    if name.trim().is_empty() {
        return Err(bad_request("NAME_REQUIRED", "Model name is required"));
    }
    let r = HTTP.delete(format!("{}/api/delete", endpoint(ctx))).json(&json!({ "model": name })).send().await;
    match r {
        Ok(r) if r.status().is_success() => {}
        Ok(r) => return Err(conflict("OLLAMA_DELETE_FAILED", format!("Ollama could not delete {name}: {}", crate::util::take(&r.text().await.unwrap_or_default(), 200)))),
        Err(e) => return Err(conflict("OLLAMA_DELETE_FAILED", format!("Ollama could not delete {name}: {e}"))),
    }
    let ids: Vec<String> = crate::models::list_models(ctx).into_iter().filter(|m| m.provider_id == "ollama" && m.remote() == name).map(|m| m.id).collect();
    crate::models::forget_models(ctx, &ids);
    ctx.bus.emit("ollama.modelDeleted", json!({ "name": name }), meta);
    Ok(())
}
