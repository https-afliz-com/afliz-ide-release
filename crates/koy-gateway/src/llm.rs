//! Provider adapters: one provider-neutral conversation, translated to each provider's wire format.

use crate::types::ProviderRec;
use crate::util::{at, js_str};
use futures::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::LazyLock;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ChatTurn {
    pub role: String,
    pub content: String,
    /// Images that go with this turn (chat attachments), for models that can see them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<TurnImage>,
}
impl ChatTurn {
    pub fn user(c: impl Into<String>) -> Self {
        Self { role: "user".into(), content: c.into(), images: vec![] }
    }
    pub fn assistant(c: impl Into<String>) -> Self {
        Self { role: "assistant".into(), content: c.into(), images: vec![] }
    }
}

/// An image in a turn: its name (for the note when a model can't see it), MIME type and base64 bytes.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TurnImage {
    pub name: String,
    pub mime: String,
    pub data: String,
}

/// Whether a model takes image parts: `Some(true)` it does, `Some(false)` it doesn't, `None` unknown (an
/// OpenAI-compatible server such as Afliz AI Router: KOY tries, and sends the text alone if the server refuses).
pub fn accepts_images(p: &ProviderRec, model: &str) -> Option<bool> {
    let m = model.to_lowercase();
    // Model families that see images, by the names they're served under.
    let seeing = crate::re!(r"vision|llava|moondream|minicpm-v|pixtral|gemma-?[34]|qwen[\d.]*-?vl|[-_:.]vl\b|glm-?4(\.\d+)?v|internvl|mistral-small-?3\.[12]|llama-?4|gpt-4o|gpt-4\.1|gpt-5|claude|gemini|kimi-vl|multimodal|omni").is_match(&m);
    match p.kind_type.as_str() {
        "anthropic" | "google" => Some(true),
        "claude-code" | "deepseek" => Some(false),
        "openai" | "azure" => {
            if crate::re!(r"^(gpt-3\.5|o1-mini|o3-mini)").is_match(&m) {
                Some(false)
            } else if crate::re!(r"^(gpt-4o|gpt-4\.1|gpt-4\.5|gpt-4-turbo|gpt-5|o1|o3|o4|chatgpt-4o)").is_match(&m) {
                Some(true)
            } else {
                None
            }
        }
        "bedrock" => crate::re!(r"claude|nova-(lite|pro|premier)|llama3-2-(11|90)b|llama4|pixtral").is_match(&m).then_some(true),
        // Local models: the vision ones say so in their names.
        "ollama" | "lmstudio" => Some(seeing),
        // mlx_lm.server serves text models only (images need mlx-vlm, a different server).
        "mlx" => Some(false),
        _ => seeing.then_some(true),
    }
}

/// The same conversation without images: each turn says which images it had, so the model knows they were there.
pub fn without_images(input: &CompletionInput) -> CompletionInput {
    let mut out = input.clone();
    for t in out.messages.iter_mut().filter(|t| !t.images.is_empty()) {
        let names = t.images.iter().map(|i| i.name.clone()).collect::<Vec<_>>().join(", ");
        t.content = format!("{}\n\n(Images attached but not shown — this model can't see images: {names}. Say so if the answer depends on them.)", t.content);
        t.images.clear();
    }
    out
}
pub fn has_images(input: &CompletionInput) -> bool {
    input.messages.iter().any(|t| !t.images.is_empty())
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CompletionInput {
    pub system: Option<String>,
    pub messages: Vec<ChatTurn>,
    /// Ask for a single JSON object (provider JSON mode where available). Used by the agent runner.
    pub json: bool,
    pub max_tokens: Option<u32>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Completion {
    pub text: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    /// The images in the conversation were left out: the model can't see images (or its server refused them).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub images_dropped: bool,
}

#[derive(Debug, Clone)]
pub struct RemoteModel {
    pub id: String,
    pub name: String,
}

/// A provider failure, as words people can act on.
#[derive(Debug, Clone)]
pub struct ProviderError {
    pub message: String,
    pub status: Option<u16>,
    /// The provider's own error code (`error.code`), when it sent one: Afliz AI Router says which allowance is used up
    /// (`member_day_exceeded`, `member_quota_exceeded`, `quota_exceeded`).
    pub code: Option<String>,
}
impl std::fmt::Display for ProviderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for ProviderError {}
fn perr(message: impl Into<String>) -> ProviderError {
    ProviderError { message: message.into(), status: None, code: None }
}

tokio::task_local! {
    /// Where a routed call collects the rate-limit headers of the replies it gets (KOY AI Router).
    static RATE_SINK: std::sync::Arc<parking_lot::Mutex<Option<crate::router::RateHeaders>>>;
}
/// Run a model call and collect what its provider said about its limits (`x-ratelimit-*`, `anthropic-ratelimit-*`,
/// `retry-after`) on the last reply.
pub async fn with_rate_sink<F: std::future::Future>(f: F) -> (F::Output, Option<crate::router::RateHeaders>) {
    let sink = std::sync::Arc::new(parking_lot::Mutex::new(None));
    let out = RATE_SINK.scope(sink.clone(), f).await;
    let h = sink.lock().take();
    (out, h)
}
fn note_headers(h: &reqwest::header::HeaderMap) {
    let _ = RATE_SINK.try_with(|s| {
        if let Some(r) = crate::router::parse_rate_headers(h.iter().filter_map(|(k, v)| Some((k.as_str(), v.to_str().ok()?))), crate::util::now_ms()) {
            *s.lock() = Some(r);
        }
    });
    let _ = EXTRA.try_with(|x| {
        if let Some(v) = h.get("x-afliz-route") {
            *x.1.lock() = Some(crate::afliz_auto::header_text(v.as_bytes()));
        }
    });
}

tokio::task_local! {
    /// Request headers a call adds, and where the reply's `X-Afliz-Route` goes (Afliz AI Router's auto: afliz_auto.rs).
    static EXTRA: (Vec<(&'static str, String)>, std::sync::Arc<parking_lot::Mutex<Option<String>>>);
}
/// Run a model call with these extra request headers; returns what the reply said in `X-Afliz-Route`, if anything.
pub async fn with_headers<F: std::future::Future>(headers: Vec<(&'static str, String)>, f: F) -> (F::Output, Option<String>) {
    let sink = std::sync::Arc::new(parking_lot::Mutex::new(None));
    let out = EXTRA.scope((headers, sink.clone()), Box::pin(f)).await;
    let route = sink.lock().take();
    (out, route)
}
fn extra_headers() -> Vec<(&'static str, String)> {
    EXTRA.try_with(|x| x.0.clone()).unwrap_or_default()
}

const TIMEOUT: Duration = Duration::from_secs(120);
/// Local models (Ollama, LM Studio, MLX) on a laptop: loading a 7B model and an 8K-token agent turn can take minutes.
pub const LOCAL_TIMEOUT: Duration = Duration::from_secs(600);

pub static HTTP: LazyLock<reqwest::Client> = LazyLock::new(|| reqwest::Client::builder().user_agent("KOY-IDE").build().expect("http client"));

fn timeout_for(p: &ProviderRec) -> Duration {
    if matches!(p.kind_type.as_str(), "ollama" | "lmstudio" | "mlx") { LOCAL_TIMEOUT } else { TIMEOUT }
}
fn trim_slash(s: &str) -> String {
    s.trim_end_matches('/').to_string()
}
fn ollama_base(p: &ProviderRec) -> String {
    trim_slash(p.endpoint.as_deref().unwrap_or("http://127.0.0.1:11434"))
}

/// Context window to ask Ollama for: 8K covers a chat with the project overview; 16K when it doesn't fit.
pub fn ollama_context(system: Option<&str>, messages: &[ChatTurn]) -> u32 {
    // An image costs about as much as 2,400 characters of text.
    let chars = system.map(|s| s.chars().count()).unwrap_or(0) + messages.iter().map(|m| m.content.chars().count() + m.images.len() * 2400).sum::<usize>();
    if chars as f64 / 3.0 + 2048.0 <= 8192.0 { 8192 } else { 16384 }
}

fn origin(url: &str) -> String {
    url::Url::parse(url).map(|u| u.origin().ascii_serialization()).unwrap_or_else(|_| url.to_string())
}
fn connect_error(p: &ProviderRec, url: &str, e: &reqwest::Error) -> ProviderError {
    if e.is_connect() {
        let refused = format!("{e:?}").contains("Connection refused") || format!("{e:?}").contains("ConnectionRefused");
        if refused {
            return perr(format!("{} is not running at {}", p.name, origin(url)));
        }
    }
    if e.is_timeout() {
        return perr(format!("{} is unreachable: The operation was aborted due to timeout", p.name));
    }
    perr(format!("{} is unreachable: {}", p.name, e))
}

fn error_message(text: &str) -> String {
    match serde_json::from_str::<Value>(text) {
        Ok(j) => {
            let m = at(&j, "error.message");
            let m = if !m.is_null() { m.clone() } else if !j["error"].is_null() { j["error"].clone() } else if !j["message"].is_null() { j["message"].clone() } else { Value::String(crate::util::take(text, 200).to_string()) };
            match m {
                Value::String(s) => s,
                other => other.to_string(),
            }
        }
        Err(_) => crate::util::take(text, 200).to_string(),
    }
}

/// The error code in an OpenAI-style error body (`{"error":{"code":"…"}}`), if it is a word.
fn error_code(text: &str) -> Option<String> {
    let j: Value = serde_json::from_str(text).ok()?;
    j["error"]["code"].as_str().or(j["code"].as_str()).map(str::trim).filter(|c| !c.is_empty() && c.len() <= 64).map(str::to_string)
}

async fn http(p: &ProviderRec, method: reqwest::Method, url: &str, headers: &[(&str, String)], body: Option<Value>) -> Result<Value, ProviderError> {
    let mut rq = HTTP.request(method, url).timeout(timeout_for(p));
    for (k, v) in headers.iter().cloned().chain(extra_headers()) {
        rq = rq.header(k, v);
    }
    if let Some(b) = body {
        rq = rq.json(&b);
    }
    let r = rq.send().await.map_err(|e| connect_error(p, url, &e))?;
    note_headers(r.headers());
    let status = r.status();
    let text = r.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(ProviderError { message: format!("{} responded {}: {}", p.name, status.as_u16(), error_message(&text)), status: Some(status.as_u16()), code: error_code(&text) });
    }
    Ok(if text.is_empty() { Value::Null } else { serde_json::from_str(&text).unwrap_or(Value::Null) })
}
async fn get(p: &ProviderRec, url: &str, headers: &[(&str, String)]) -> Result<Value, ProviderError> {
    http(p, reqwest::Method::GET, url, headers, None).await
}
async fn post(p: &ProviderRec, url: &str, headers: &[(&str, String)], body: Value) -> Result<Value, ProviderError> {
    http(p, reqwest::Method::POST, url, headers, Some(body)).await
}

/// Load a local model into memory before the first real call (Ollama: an empty generate request with keep_alive).
pub async fn warm_local(p: &ProviderRec, model: &str) -> Result<bool, ProviderError> {
    if p.kind_type != "ollama" {
        return Ok(false);
    }
    post(p, &format!("{}/api/generate", ollama_base(p)), &[], json!({ "model": model, "prompt": "", "keep_alive": "30m" })).await?;
    Ok(true)
}

/// Bedrock's "endpoint" field holds a region (or a full runtime URL).
fn bedrock_region(p: &ProviderRec) -> String {
    let e = p.endpoint.clone().unwrap_or_else(|| "us-east-1".into());
    if e.starts_with("http:") || e.starts_with("https:") {
        crate::re!(r"bedrock(?:-runtime)?\.([a-z0-9-]+)\.amazonaws").captures(&e).map(|c| c[1].to_string()).unwrap_or_else(|| "us-east-1".into())
    } else {
        e
    }
}
fn openai_base(p: &ProviderRec) -> String {
    trim_slash(p.endpoint.as_deref().unwrap_or(match p.kind_type.as_str() {
        "openai" => "https://api.openai.com/v1",
        "deepseek" => "https://api.deepseek.com",
        "groq" => "https://api.groq.com/openai/v1",
        "mlx" => "http://127.0.0.1:8080/v1",
        _ => "",
    }))
}
/// JSON mode: LM Studio rejects it, mlx_lm.server ignores it and DeepSeek's reasoner doesn't support it — the prompt
/// asks for JSON anyway.
fn json_mode(p: &ProviderRec, model: &str) -> bool {
    !matches!(p.kind_type.as_str(), "lmstudio" | "mlx") && !(p.kind_type == "deepseek" && crate::re!(r"reasoner|r1").is_match(model))
}
fn azure_base(p: &ProviderRec) -> String {
    let base = trim_slash(p.endpoint.as_deref().unwrap_or(""));
    format!("{}/openai/v1", crate::re!(r"/openai(/v1)?$").replace(&base, ""))
}

/// Claude models where the server-side refusal fallback (`fallbacks: "default"`) applies.
fn fallback_model(m: &str) -> bool {
    matches!(m, "claude-opus-5-5" | "claude-sonnet-5-5" | "claude-opus-5" | "claude-fable-5-1")
}
const ANTHROPIC: &str = "https://api.anthropic.com/v1";

fn anthropic_headers(key: &str, fallback: bool) -> Vec<(&'static str, String)> {
    let mut h = vec![("x-api-key", key.to_string()), ("anthropic-version", "2023-06-01".to_string())];
    if fallback {
        h.push(("anthropic-beta", "server-side-fallback-2026-07-01".to_string()));
    }
    h
}
fn anthropic_error(p: &ProviderRec, e: ProviderError) -> ProviderError {
    match e.status {
        Some(401) => ProviderError { message: format!("{} rejected the API key", p.name), status: Some(401), code: None },
        Some(429) => ProviderError { message: format!("{} rate limit reached — try again shortly", p.name), status: Some(429), code: None },
        _ => e,
    }
}
/// The Anthropic SDK retried once on a dropped connection, 429 and 5xx: so does this.
async fn anthropic_call(p: &ProviderRec, url: &str, headers: &[(&str, String)], body: Option<Value>) -> Result<Value, ProviderError> {
    let first = match &body {
        Some(b) => post(p, url, headers, b.clone()).await,
        None => get(p, url, headers).await,
    };
    match first {
        Err(e) if e.status.is_none_or(|s| s == 429 || s >= 500) => {
            tokio::time::sleep(Duration::from_millis(800)).await;
            match body {
                Some(b) => post(p, url, headers, b).await,
                None => get(p, url, headers).await,
            }
        }
        other => other,
    }
}

/// OpenAI-compatible chat messages; a turn with images becomes text + `image_url` parts (data URLs).
fn messages_json(system: Option<&str>, messages: &[ChatTurn]) -> Vec<Value> {
    let mut out = vec![];
    if let Some(s) = system {
        out.push(json!({ "role": "system", "content": s }));
    }
    out.extend(messages.iter().map(|m| {
        if m.images.is_empty() {
            return json!({ "role": m.role, "content": m.content });
        }
        let mut parts = vec![json!({ "type": "text", "text": m.content })];
        parts.extend(m.images.iter().map(|i| json!({ "type": "image_url", "image_url": { "url": format!("data:{};base64,{}", i.mime, i.data) } })));
        json!({ "role": m.role, "content": parts })
    }));
    out
}
/// Ollama's chat messages: images go as base64 strings next to the text.
fn ollama_messages(system: Option<&str>, messages: &[ChatTurn]) -> Vec<Value> {
    let mut out = vec![];
    if let Some(s) = system {
        out.push(json!({ "role": "system", "content": s }));
    }
    out.extend(messages.iter().map(|m| {
        let mut v = json!({ "role": m.role, "content": m.content });
        if !m.images.is_empty() {
            v["images"] = json!(m.images.iter().map(|i| i.data.clone()).collect::<Vec<_>>());
        }
        v
    }));
    out
}
/// Anthropic messages: images as base64 image blocks before the text.
fn anthropic_messages(messages: &[ChatTurn]) -> Vec<Value> {
    messages
        .iter()
        .map(|m| {
            if m.images.is_empty() {
                return json!({ "role": m.role, "content": m.content });
            }
            let mut blocks: Vec<Value> = m.images.iter().map(|i| json!({ "type": "image", "source": { "type": "base64", "media_type": i.mime, "data": i.data } })).collect();
            blocks.push(json!({ "type": "text", "text": m.content }));
            json!({ "role": m.role, "content": blocks })
        })
        .collect()
}
fn google_contents(messages: &[ChatTurn]) -> Vec<Value> {
    messages
        .iter()
        .map(|m| {
            let mut parts = vec![json!({ "text": m.content })];
            parts.extend(m.images.iter().map(|i| json!({ "inline_data": { "mime_type": i.mime, "data": i.data } })));
            json!({ "role": if m.role == "assistant" { "model" } else { "user" }, "parts": parts })
        })
        .collect()
}
fn bedrock_messages(messages: &[ChatTurn]) -> Vec<Value> {
    messages
        .iter()
        .map(|m| {
            let mut content = vec![json!({ "text": m.content })];
            content.extend(m.images.iter().map(|i| json!({ "image": { "format": i.mime.trim_start_matches("image/").replace("jpg", "jpeg"), "source": { "bytes": i.data } } })));
            json!({ "role": m.role, "content": content })
        })
        .collect()
}

/// Ask the provider which models it serves. Doubles as the connection test.
pub async fn list_remote_models(p: &ProviderRec, key: Option<&str>) -> Result<Vec<RemoteModel>, ProviderError> {
    let key_s = key.unwrap_or("").to_string();
    match p.kind_type.as_str() {
        "claude-code" => {
            let s = crate::claude_code::status(true).await;
            if !s.ok {
                return Err(perr(format!("{}{}", s.message, s.fix.map(|f| format!(" — {f}")).unwrap_or_default())));
            }
            let models = crate::seed::provider_type("claude-code").map(|t| t.models.clone()).unwrap_or_default();
            Ok(models.into_iter().map(|(id, name)| RemoteModel { id, name }).collect())
        }
        "anthropic" => {
            let mut out = vec![];
            let mut after: Option<String> = None;
            loop {
                let url = format!("{ANTHROPIC}/models?limit=100{}", after.as_ref().map(|a| format!("&after_id={a}")).unwrap_or_default());
                let j = anthropic_call(p, &url, &anthropic_headers(&key_s, false), None).await.map_err(|e| anthropic_error(p, e))?;
                for m in j["data"].as_array().cloned().unwrap_or_default() {
                    out.push(RemoteModel { id: js_str(&m["id"]), name: m["display_name"].as_str().map(str::to_string).unwrap_or_else(|| js_str(&m["id"])) });
                }
                if j["has_more"].as_bool() == Some(true) {
                    after = j["last_id"].as_str().map(str::to_string);
                    if after.is_none() {
                        break;
                    }
                } else {
                    break;
                }
            }
            Ok(out)
        }
        "openai" | "deepseek" | "groq" | "custom" | "lmstudio" | "mlx" => {
            let headers: Vec<(&str, String)> = if key.is_some() { vec![("authorization", format!("Bearer {key_s}"))] } else { vec![] };
            let j = get(p, &format!("{}/models", openai_base(p)), &headers).await?;
            let mut ids: Vec<String> = j["data"].as_array().map(|a| a.iter().map(|m| js_str(&m["id"])).collect()).unwrap_or_default();
            // OpenAI's list also includes embeddings, TTS, image and moderation models — keep chat-capable families.
            if p.kind_type == "openai" {
                ids.retain(|id| crate::re!(r"^(gpt-|o\d|chatgpt-)").is_match(id) && !crate::re!(r"(audio|realtime|transcribe|tts|image|search|embedding)").is_match(id));
            }
            ids.sort();
            Ok(ids.into_iter().map(|id| RemoteModel { name: id.clone(), id }).collect())
        }
        "azure" => {
            let j = get(p, &format!("{}/models", azure_base(p)), &[("api-key", key_s)]).await?;
            Ok(j["data"].as_array().map(|a| a.iter().map(|m| RemoteModel { id: js_str(&m["id"]), name: js_str(&m["id"]) }).collect()).unwrap_or_default())
        }
        "google" => {
            let j = get(p, "https://generativelanguage.googleapis.com/v1beta/models?pageSize=200", &[("x-goog-api-key", key_s)]).await?;
            Ok(j["models"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter(|m| m["supportedGenerationMethods"].as_array().is_some_and(|x| x.iter().any(|v| v == "generateContent")))
                        .map(|m| {
                            let name = js_str(&m["name"]);
                            RemoteModel { id: name.trim_start_matches("models/").to_string(), name: m["displayName"].as_str().map(str::to_string).unwrap_or(name) }
                        })
                        .collect()
                })
                .unwrap_or_default())
        }
        "bedrock" => {
            let j = get(p, &format!("https://bedrock.{}.amazonaws.com/foundation-models?byOutputModality=TEXT", bedrock_region(p)), &[("authorization", format!("Bearer {key_s}"))]).await?;
            Ok(j["modelSummaries"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .map(|m| {
                            let id = js_str(&m["modelId"]);
                            let name = match m["providerName"].as_str() {
                                Some(pn) => format!("{} {}", pn, m["modelName"].as_str().unwrap_or(&id)),
                                None => id.clone(),
                            };
                            RemoteModel { id, name }
                        })
                        .collect()
                })
                .unwrap_or_default())
        }
        "ollama" => {
            let j = get(p, &format!("{}/api/tags", ollama_base(p)), &[]).await?;
            Ok(j["models"].as_array().map(|a| a.iter().map(|m| RemoteModel { id: js_str(&m["name"]), name: js_str(&m["name"]) }).collect()).unwrap_or_default())
        }
        _ => Err(perr(format!("{} has no adapter", p.name))),
    }
}

fn openai_url_headers(p: &ProviderRec, key: Option<&str>) -> (String, Vec<(&'static str, String)>) {
    if p.kind_type == "azure" {
        (format!("{}/chat/completions", azure_base(p)), vec![("api-key", key.unwrap_or("").to_string())])
    } else {
        (format!("{}/chat/completions", openai_base(p)), key.map(|k| vec![("authorization", format!("Bearer {k}"))]).unwrap_or_default())
    }
}

fn anthropic_body(model: &str, input: &CompletionInput, stream: bool) -> Value {
    let mut body = json!({ "model": model, "max_tokens": input.max_tokens.unwrap_or(16000), "messages": anthropic_messages(&input.messages) });
    if let Some(s) = &input.system {
        body["system"] = json!(s);
    }
    if fallback_model(model) {
        body["fallbacks"] = json!("default");
    }
    if stream {
        body["stream"] = json!(true);
    }
    body
}

/// Send one conversation to the provider; returns the assistant's text and token usage.
pub async fn complete_with(p: &ProviderRec, key: Option<&str>, model: &str, input: &CompletionInput) -> Result<Completion, ProviderError> {
    let done = |text: String, i: u64, o: u64| Completion { text, input_tokens: i, output_tokens: o, images_dropped: false };
    let sys = input.system.as_deref();
    match p.kind_type.as_str() {
        "claude-code" => crate::claude_code::complete(model, input).await,
        "anthropic" => {
            let r = anthropic_call(p, &format!("{ANTHROPIC}/messages"), &anthropic_headers(key.unwrap_or(""), fallback_model(model)), Some(anthropic_body(model, input, false)))
                .await
                .map_err(|e| anthropic_error(p, e))?;
            let (i, o) = (r["usage"]["input_tokens"].as_u64().unwrap_or(0), r["usage"]["output_tokens"].as_u64().unwrap_or(0));
            if r["stop_reason"] == "refusal" {
                let cat = r["stop_details"]["category"].as_str().map(|c| format!(" ({c})")).unwrap_or_default();
                return Ok(done(format!("[{model} declined this request{cat}]"), i, o));
            }
            let text: String = r["content"].as_array().map(|a| a.iter().filter(|b| b["type"] == "text").map(|b| js_str(&b["text"])).collect()).unwrap_or_default();
            Ok(done(if r["stop_reason"] == "max_tokens" { format!("{text}\n\n[truncated: reached max_tokens]") } else { text }, i, o))
        }
        "openai" | "deepseek" | "groq" | "custom" | "lmstudio" | "mlx" | "azure" => {
            let (url, headers) = openai_url_headers(p, key);
            let mut body = json!({ "model": model, "messages": messages_json(sys, &input.messages) });
            if input.json && json_mode(p, model) {
                body["response_format"] = json!({ "type": "json_object" });
            }
            let j = post(p, &url, &headers, body).await?;
            Ok(done(js_str(&j["choices"][0]["message"]["content"]), j["usage"]["prompt_tokens"].as_u64().unwrap_or(0), j["usage"]["completion_tokens"].as_u64().unwrap_or(0)))
        }
        "google" => {
            let mut body = json!({ "contents": google_contents(&input.messages) });
            if let Some(s) = sys {
                body["systemInstruction"] = json!({ "parts": [{ "text": s }] });
            }
            if input.json {
                body["generationConfig"] = json!({ "responseMimeType": "application/json" });
            }
            let j = post(p, &format!("https://generativelanguage.googleapis.com/v1beta/models/{}:generateContent", crate::util::enc(model)), &[("x-goog-api-key", key.unwrap_or("").to_string())], body).await?;
            let (i, o) = (j["usageMetadata"]["promptTokenCount"].as_u64().unwrap_or(0), j["usageMetadata"]["candidatesTokenCount"].as_u64().unwrap_or(0));
            let c = &j["candidates"][0];
            if c.is_null() {
                if let Some(reason) = j["promptFeedback"]["blockReason"].as_str() {
                    return Ok(done(format!("[{model} blocked the prompt: {reason}]"), i, o));
                }
            }
            let text: String = c["content"]["parts"].as_array().map(|a| a.iter().map(|x| js_str(&x["text"])).collect()).unwrap_or_default();
            Ok(done(text, i, o))
        }
        "bedrock" => {
            let mut body = json!({ "messages": bedrock_messages(&input.messages) });
            if let Some(s) = sys {
                body["system"] = json!([{ "text": s }]);
            }
            let j = post(p, &format!("https://bedrock-runtime.{}.amazonaws.com/model/{}/converse", bedrock_region(p), crate::util::enc(model)), &[("authorization", format!("Bearer {}", key.unwrap_or("")))], body).await?;
            let text: String = j["output"]["message"]["content"].as_array().map(|a| a.iter().map(|x| js_str(&x["text"])).collect()).unwrap_or_default();
            Ok(done(text, j["usage"]["inputTokens"].as_u64().unwrap_or(0), j["usage"]["outputTokens"].as_u64().unwrap_or(0)))
        }
        "ollama" => {
            let mut body = json!({ "model": model, "stream": false, "messages": ollama_messages(sys, &input.messages), "options": { "num_ctx": ollama_context(sys, &input.messages) } });
            if input.json {
                body["format"] = json!("json");
            }
            let j = post(p, &format!("{}/api/chat", ollama_base(p)), &[], body).await?;
            Ok(done(js_str(&j["message"]["content"]), j["prompt_eval_count"].as_u64().unwrap_or(0), j["eval_count"].as_u64().unwrap_or(0)))
        }
        _ => Err(perr(format!("{} has no adapter", p.name))),
    }
}

async fn open_stream(p: &ProviderRec, url: &str, headers: &[(&str, String)], body: Value, cancel: &CancellationToken) -> Result<reqwest::Response, ProviderError> {
    let mut rq = HTTP.post(url).json(&body);
    for (k, v) in headers.iter().cloned().chain(extra_headers()) {
        rq = rq.header(k, v);
    }
    let r = tokio::select! {
        r = rq.send() => r.map_err(|e| connect_error(p, url, &e))?,
        _ = cancel.cancelled() => return Err(perr("aborted")),
    };
    note_headers(r.headers());
    let status = r.status();
    if !status.is_success() {
        let text = r.text().await.unwrap_or_default();
        return Err(ProviderError { message: format!("{} responded {}: {}", p.name, status.as_u16(), error_message(&text)), status: Some(status.as_u16()), code: error_code(&text) });
    }
    Ok(r)
}

/// Lines of a streamed body (NDJSON or server-sent events), until it ends or `cancel` fires.
async fn for_each_line(r: reqwest::Response, cancel: &CancellationToken, mut f: impl FnMut(&str) -> Result<bool, ProviderError>) -> Result<(), ProviderError> {
    let mut s = r.bytes_stream();
    let mut buf: Vec<u8> = vec![];
    loop {
        let chunk = tokio::select! {
            c = s.next() => c,
            _ = cancel.cancelled() => return Err(perr("aborted")),
        };
        let Some(chunk) = chunk else { break };
        let chunk = chunk.map_err(|e| perr(format!("stream interrupted: {e}")))?;
        buf.extend_from_slice(&chunk);
        while let Some(nl) = buf.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = buf.drain(..=nl).collect();
            let line = String::from_utf8_lossy(&line);
            let line = line.trim();
            if !line.is_empty() && !f(line)? {
                return Ok(());
            }
        }
    }
    let rest = String::from_utf8_lossy(&buf);
    let rest = rest.trim();
    if !rest.is_empty() {
        f(rest)?;
    }
    Ok(())
}

/// Streaming completion: `on_delta` gets text as the model produces it. Ollama (NDJSON), OpenAI-compatible servers
/// (SSE) and Anthropic (SSE) stream token by token; other providers deliver the reply as a single chunk.
pub async fn stream_with(
    p: &ProviderRec,
    key: Option<&str>,
    model: &str,
    input: &CompletionInput,
    on_delta: &mut (dyn FnMut(&str) + Send),
    cancel: &CancellationToken,
) -> Result<Completion, ProviderError> {
    let sys = input.system.as_deref();
    let mut text = String::new();
    let (mut in_tok, mut out_tok) = (0u64, 0u64);
    let mut emit = |t: &str, text: &mut String| {
        if !t.is_empty() {
            text.push_str(t);
            on_delta(t);
        }
    };
    match p.kind_type.as_str() {
        "claude-code" => crate::claude_code::stream(model, input, on_delta, cancel).await,
        "ollama" => {
            let r = open_stream(p, &format!("{}/api/chat", ollama_base(p)), &[], json!({ "model": model, "stream": true, "messages": ollama_messages(sys, &input.messages), "options": { "num_ctx": ollama_context(sys, &input.messages) } }), cancel).await?;
            for_each_line(r, cancel, |line| {
                let j: Value = serde_json::from_str(line).map_err(|e| perr(e.to_string()))?;
                if let Some(err) = j.get("error").filter(|e| !e.is_null()) {
                    return Err(perr(format!("{}: {}", p.name, js_str(err))));
                }
                emit(j["message"]["content"].as_str().unwrap_or(""), &mut text);
                if j["done"].as_bool() == Some(true) {
                    in_tok = j["prompt_eval_count"].as_u64().unwrap_or(0);
                    out_tok = j["eval_count"].as_u64().unwrap_or(0);
                }
                Ok(true)
            })
            .await?;
            Ok(Completion { text, input_tokens: in_tok, output_tokens: out_tok, images_dropped: false })
        }
        "openai" | "deepseek" | "groq" | "custom" | "lmstudio" | "mlx" | "azure" => {
            let (url, headers) = openai_url_headers(p, key);
            let mut body = json!({ "model": model, "stream": true, "messages": messages_json(sys, &input.messages) });
            if p.kind_type == "openai" {
                body["stream_options"] = json!({ "include_usage": true });
            }
            let r = open_stream(p, &url, &headers, body, cancel).await?;
            for_each_line(r, cancel, |line| {
                let Some(data) = line.strip_prefix("data:") else { return Ok(true) };
                let data = data.trim();
                if data == "[DONE]" {
                    return Ok(false);
                }
                let j: Value = serde_json::from_str(data).map_err(|e| perr(e.to_string()))?;
                emit(j["choices"][0]["delta"]["content"].as_str().unwrap_or(""), &mut text);
                if j["usage"].is_object() {
                    in_tok = j["usage"]["prompt_tokens"].as_u64().unwrap_or(0);
                    out_tok = j["usage"]["completion_tokens"].as_u64().unwrap_or(0);
                }
                Ok(true)
            })
            .await?;
            Ok(Completion { text, input_tokens: in_tok, output_tokens: out_tok, images_dropped: false })
        }
        "anthropic" => {
            let r = open_stream(p, &format!("{ANTHROPIC}/messages"), &anthropic_headers(key.unwrap_or(""), fallback_model(model)), anthropic_body(model, input, true), cancel)
                .await
                .map_err(|e| anthropic_error(p, e))?;
            let mut stop: Option<String> = None;
            let mut category: Option<String> = None;
            for_each_line(r, cancel, |line| {
                let Some(data) = line.strip_prefix("data:") else { return Ok(true) };
                let j: Value = match serde_json::from_str(data.trim()) {
                    Ok(j) => j,
                    Err(_) => return Ok(true),
                };
                match j["type"].as_str() {
                    Some("message_start") => in_tok = j["message"]["usage"]["input_tokens"].as_u64().unwrap_or(0),
                    Some("content_block_delta") if j["delta"]["type"] == "text_delta" => emit(j["delta"]["text"].as_str().unwrap_or(""), &mut text),
                    Some("message_delta") => {
                        out_tok = j["usage"]["output_tokens"].as_u64().unwrap_or(out_tok);
                        stop = j["delta"]["stop_reason"].as_str().map(str::to_string);
                        category = j["delta"]["stop_details"]["category"].as_str().map(str::to_string);
                    }
                    Some("error") => return Err(perr(format!("{} responded: {}", p.name, js_str(&j["error"]["message"])))),
                    _ => {}
                }
                Ok(true)
            })
            .await?;
            if stop.as_deref() == Some("refusal") && text.is_empty() {
                let msg = format!("[{model} declined this request{}]", category.map(|c| format!(" ({c})")).unwrap_or_default());
                emit(&msg, &mut text);
            }
            Ok(Completion { text, input_tokens: in_tok, output_tokens: out_tok, images_dropped: false })
        }
        _ => {
            let r = complete_with(p, key, model, input).await?;
            emit(&r.text.clone(), &mut text);
            Ok(r)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_providers_error_code_is_kept() {
        assert_eq!(error_code(r#"{"error":{"message":"limit","type":"rate_limit_error","code":"member_day_exceeded"}}"#).as_deref(), Some("member_day_exceeded"));
        assert_eq!(error_code(r#"{"code":"quota_exceeded","message":"x"}"#).as_deref(), Some("quota_exceeded"));
        assert_eq!(error_code(r#"{"error":{"message":"no code"}}"#), None);
        assert_eq!(error_code(r#"{"error":{"code":429}}"#), None);
        assert_eq!(error_code("<html>busy</html>"), None);
    }

    fn prov(kind: &str) -> ProviderRec {
        ProviderRec { id: kind.into(), kind_type: kind.into(), name: kind.into(), kind: "cloud".into(), status: "connected".into(), data_transfer_allowed: Some(true), endpoint: None, last_error: None, checked_at: None }
    }
    fn with_image() -> CompletionInput {
        let mut t = ChatTurn::user("what is wrong here?");
        t.images.push(TurnImage { name: "shot.png".into(), mime: "image/png".into(), data: "iVBORw0K".into() });
        CompletionInput { system: Some("sys".into()), messages: vec![ChatTurn::user("hi"), ChatTurn::assistant("hello"), t], ..Default::default() }
    }

    #[test]
    fn which_models_see_images() {
        assert_eq!(accepts_images(&prov("anthropic"), "claude-haiku-4-5"), Some(true));
        assert_eq!(accepts_images(&prov("google"), "gemini-2.5-flash"), Some(true));
        assert_eq!(accepts_images(&prov("openai"), "gpt-5.5"), Some(true));
        assert_eq!(accepts_images(&prov("openai"), "gpt-3.5-turbo"), Some(false));
        assert_eq!(accepts_images(&prov("deepseek"), "deepseek-chat"), Some(false));
        assert_eq!(accepts_images(&prov("claude-code"), "sonnet"), Some(false));
        assert_eq!(accepts_images(&prov("ollama"), "qwen2.5-coder:7b"), Some(false));
        assert_eq!(accepts_images(&prov("ollama"), "llava:7b"), Some(true));
        assert_eq!(accepts_images(&prov("ollama"), "qwen2.5vl:7b"), Some(true));
        assert_eq!(accepts_images(&prov("ollama"), "gemma3:4b"), Some(true));
        // An OpenAI-compatible server (Afliz AI Router, a shared model): unknown, KOY tries.
        assert_eq!(accepts_images(&prov("custom"), "glm-4.7-flash"), None);
        assert_eq!(accepts_images(&prov("custom"), "glm-4.5v"), Some(true));
    }

    #[test]
    fn images_go_as_each_provider_wants_them() {
        let i = with_image();
        let oa = messages_json(i.system.as_deref(), &i.messages);
        assert_eq!(oa[1], json!({ "role": "user", "content": "hi" }));
        assert_eq!(oa[3]["content"][0], json!({ "type": "text", "text": "what is wrong here?" }));
        assert_eq!(oa[3]["content"][1], json!({ "type": "image_url", "image_url": { "url": "data:image/png;base64,iVBORw0K" } }));
        let ol = ollama_messages(i.system.as_deref(), &i.messages);
        assert_eq!(ol[3], json!({ "role": "user", "content": "what is wrong here?", "images": ["iVBORw0K"] }));
        assert!(ol[1].get("images").is_none());
        let an = anthropic_body("claude-haiku-4-5", &i, false);
        assert_eq!(an["messages"][0], json!({ "role": "user", "content": "hi" }));
        assert_eq!(an["messages"][2]["content"][0], json!({ "type": "image", "source": { "type": "base64", "media_type": "image/png", "data": "iVBORw0K" } }));
        assert_eq!(an["messages"][2]["content"][1], json!({ "type": "text", "text": "what is wrong here?" }));
        assert_eq!(google_contents(&i.messages)[2]["parts"][1], json!({ "inline_data": { "mime_type": "image/png", "data": "iVBORw0K" } }));
        assert_eq!(bedrock_messages(&i.messages)[2]["content"][1], json!({ "image": { "format": "png", "source": { "bytes": "iVBORw0K" } } }));
        // A turn without images serializes as before (the test hooks and Anthropic see no new field).
        assert_eq!(serde_json::to_value(ChatTurn::user("x")).unwrap(), json!({ "role": "user", "content": "x" }));
    }

    #[test]
    fn without_images_the_model_is_told_they_were_there() {
        let i = without_images(&with_image());
        assert!(!has_images(&i) && has_images(&with_image()));
        assert!(i.messages[2].content.starts_with("what is wrong here?"));
        assert!(i.messages[2].content.contains("this model can't see images: shot.png"));
        assert_eq!(i.messages[0].content, "hi");
    }
}
