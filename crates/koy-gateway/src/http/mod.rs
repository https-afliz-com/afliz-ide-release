//! The HTTP surface: `/api/v1` (bearer token), the event stream, the streaming endpoints, Swagger UI and the GitHub
//! sign-in window's pages. One route table drives everything; the OpenAPI document ships with the crate.

pub mod req;
pub mod routes;

use crate::context::Ctx;
use crate::errors::{validation, HttpError};
use crate::events::EventMeta;
use axum::body::{Body, Bytes};
use axum::extract::{RawPathParams, RawQuery, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, on, MethodFilter, MethodRouter};
use axum::Router;
use futures::future::BoxFuture;
use req::Req;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::convert::Infallible;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

pub const API_PREFIX: &str = "/api/v1";

pub type Handler = Arc<dyn Fn(Req) -> BoxFuture<'static, Result<Value, HttpError>> + Send + Sync>;
pub struct RouteDef {
    pub method: Method,
    pub path: &'static str,
    pub status: u16,
    pub scoped: bool,
    pub handler: Handler,
}

static OPENAPI: LazyLock<Value> = LazyLock::new(|| serde_json::from_str(include_str!("../../data/openapi.json")).expect("openapi.json"));

fn header_str(h: &HeaderMap, k: &str) -> Option<String> {
    h.get(k).and_then(|v| v.to_str().ok()).map(str::to_string).filter(|s| !s.is_empty())
}
pub fn meta_of(h: &HeaderMap) -> EventMeta {
    EventMeta {
        request_id: header_str(h, "x-request-id"),
        project_id: header_str(h, "x-koy-project-id"),
        actor_id: Some(header_str(h, "x-koy-actor-id").unwrap_or_else(|| "user".into())),
        client: header_str(h, "x-koy-client"),
    }
}
fn query_map(q: Option<&str>) -> HashMap<String, String> {
    let mut m = HashMap::new();
    for (k, v) in url::form_urlencoded::parse(q.unwrap_or("").as_bytes()) {
        m.entry(k.into_owned()).or_insert_with(|| v.into_owned());
    }
    m
}
fn json_reply(status: u16, v: &Value) -> Response {
    let mut r = (StatusCode::from_u16(status).unwrap_or(StatusCode::OK), axum::Json(v)).into_response();
    r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}
fn error_reply(e: &HttpError) -> Response {
    if e.status >= 500 {
        eprintln!("[unhandled] {}", crate::redact::redact_secrets(&e.message));
    }
    json_reply(e.status, &e.body())
}

async fn dispatch(ctx: Ctx, def: Arc<RouteDef>, params: RawPathParams, query: Option<String>, headers: HeaderMap, body: Bytes) -> Response {
    let meta = meta_of(&headers);
    let params: HashMap<String, String> = params.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    let status = def.status;
    let run = async move {
        let rt = if def.scoped {
            let Some(pid) = meta.project_id.clone() else {
                return Err(crate::errors::bad_request("PROJECT_REQUIRED", "Header x-koy-project-id is required for this operation"));
            };
            Some(ctx.projects.get(&pid)?)
        } else {
            meta.project_id.as_ref().and_then(|p| ctx.projects.get(p).ok())
        };
        let body: Value = if body.iter().all(|b| b.is_ascii_whitespace()) {
            json!({})
        } else {
            serde_json::from_slice(&body).map_err(|e| validation(format!("body: Invalid JSON — {e}")))?
        };
        let r = Req { ctx: ctx.clone(), meta: meta.clone(), rt, params, query: query_map(query.as_deref()), body };
        (def.handler)(r).await
    };
    // A handler that panics answers 500 instead of dropping the connection.
    match tokio::spawn(run).await {
        Ok(Ok(v)) => {
            if status == 204 {
                return StatusCode::NO_CONTENT.into_response();
            }
            let v = if v.is_null() { json!({ "ok": true }) } else { v };
            json_reply(status, &v)
        }
        Ok(Err(e)) => error_reply(&e),
        Err(e) => error_reply(&crate::errors::internal(format!("Internal error: {e}"))),
    }
}

/// Every API call needs the bearer token (SSE may use ?token=). Access tokens never get terminals or secrets.
/// KOY_HTTP_LOG=1: one line per request (method, path, status) on stderr — for debugging the shell and clients.
async fn log_requests(req: Request, next: Next) -> Response {
    let (m, p) = (req.method().clone(), req.uri().path().to_string());
    let r = next.run(req).await;
    eprintln!("[http] {m} {p} → {}", r.status().as_u16());
    r
}

async fn auth(State(ctx): State<Ctx>, req: Request, next: Next) -> Response {
    let path = req.uri().path().to_string();
    let Some(rel) = path.strip_prefix(API_PREFIX) else { return next.run(req).await };
    if rel == "/health" || rel == "/openapi.json" || rel == "/docs" || rel.starts_with("/docs/") || req.method() == Method::OPTIONS {
        return next.run(req).await;
    }
    if crate::desk::open_path(req.method().as_str(), rel) {
        // No token, so only from this computer's own apps: a local Host (no DNS rebinding), no web page's Origin, and a
        // JSON body (a page can't send one without asking first).
        let h = req.headers();
        let host = h.get(header::HOST).and_then(|v| v.to_str().ok()).unwrap_or("");
        let local_host = ["127.0.0.1", "localhost", "[::1]"].iter().any(|l| host == *l || host.starts_with(&format!("{l}:")));
        let origin = h.get(header::ORIGIN).and_then(|v| v.to_str().ok());
        let own_origin = origin.is_none_or(|o| ctx.cfg.cors_origins.iter().any(|c| c == o));
        let json_body = req.method() != Method::POST || h.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).is_some_and(|c| c.starts_with("application/json"));
        if !local_host || !own_origin || !json_body {
            return json_reply(403, &json!({ "error": { "code": "LOCAL_APPS_ONLY", "message": "Only an app on this computer can ask to connect to the desk" } }));
        }
        return next.run(req).await;
    }
    let sse = rel == "/events" || crate::re!(r"^/terminals/[\w-]+/stream$").is_match(rel);
    let bearer = match req.headers().get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()) {
        Some(h) => crate::re!(r"(?i)^Bearer\s+").replace(h, "").into_owned(),
        None if sse => query_map(req.uri().query()).get("token").cloned().unwrap_or_default(),
        None => String::new(),
    };
    let own = bearer.len() == ctx.cfg.token.len() && subtle::ConstantTimeEq::ct_eq(bearer.as_bytes(), ctx.cfg.token.as_bytes()).into();
    // A connected app's desk token opens only the desk's read and decide calls.
    if !own && bearer.starts_with(crate::desk::CLIENT_PREFIX) {
        if !crate::desk::accepts_client(&ctx, &bearer) {
            return json_reply(401, &json!({ "error": { "code": "UNAUTHORIZED", "message": "This app's connection to KOY IDE 2 was removed — connect it again" } }));
        }
        if !crate::desk::client_may(req.method().as_str(), rel) {
            return json_reply(403, &json!({ "error": { "code": "DESK_ONLY", "message": "A connected app may only read the desk and decide" } }));
        }
        return next.run(req).await;
    }
    if !own && !crate::account::accepts_token(&ctx, &bearer) {
        return json_reply(401, &json!({ "error": { "code": "UNAUTHORIZED", "message": "Missing or invalid bearer token" } }));
    }
    if !own && crate::desk::app_only(rel) {
        return json_reply(403, &json!({ "error": { "code": "APP_ONLY", "message": "Only KOY IDE 2 itself can change the desk's settings and connections" } }));
    }
    if !own && (crate::re!(r"^/terminals(/|$)").is_match(rel) || rel.starts_with("/secrets/")) {
        return json_reply(403, &json!({ "error": { "code": "NOT_WITH_ACCESS_TOKEN", "message": "Terminals and secrets are not available with an access token" } }));
    }
    next.run(req).await
}

fn sse_response(stream: impl futures::Stream<Item = Result<Bytes, Infallible>> + Send + 'static) -> Response {
    Response::builder()
        .status(200)
        .header(header::CONTENT_TYPE, "text/event-stream")
        .header(header::CACHE_CONTROL, "no-cache")
        .header(header::CONNECTION, "keep-alive")
        .header("x-accel-buffering", "no")
        .body(Body::from_stream(stream))
        .unwrap()
}

/// The event stream: events since Last-Event-ID, then everything new (optionally only one project's).
async fn events(State(ctx): State<Ctx>, RawQuery(q): RawQuery, headers: HeaderMap) -> Response {
    let only = query_map(q.as_deref()).get("projectId").cloned();
    let keep = move |e: &crate::events::KoyEvent| match (&only, &e.project_id) {
        (Some(o), Some(p)) => o == p,
        _ => true,
    };
    let frame = |e: &crate::events::KoyEvent| Bytes::from(format!("id: {}\ndata: {}\n\n", e.id, serde_json::to_string(e).unwrap_or_default()));
    let past: Vec<Bytes> = ctx.bus.since(header_str(&headers, "last-event-id").as_deref()).iter().filter(|e| keep(e)).map(frame).collect();
    let mut rx = ctx.bus.stream();
    let shutdown = ctx.shutdown.clone();
    let s = async_stream::stream! {
        for b in past { yield Ok(b); }
        yield Ok(Bytes::from_static(b": connected\n\n"));
        let mut ping = tokio::time::interval(Duration::from_secs(25));
        ping.tick().await;
        loop {
            tokio::select! {
                e = rx.recv() => match e {
                    Ok(e) => if keep(&e) { yield Ok(frame(&e)) },
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => break,
                },
                _ = ping.tick() => yield Ok(Bytes::from_static(b": ping\n\n")),
                _ = shutdown.cancelled() => break,
            }
        }
    };
    sse_response(s)
}

/// A terminal's output: what it printed so far, then everything new; `exit` when it ends.
async fn terminal_stream(State(ctx): State<Ctx>, axum::extract::Path(id): axum::extract::Path<String>) -> Response {
    let data = |d: &str| Bytes::from(format!("data: {}\n\n", serde_json::to_string(d).unwrap()));
    let exit = |c: i32| Bytes::from(format!("event: exit\ndata: {c}\n\n"));
    let shutdown = ctx.shutdown.clone();
    match ctx.terminals.stream(&id) {
        Err(_) => sse_response(futures::stream::iter([Ok(exit(-1))])),
        Ok((buf, done, mut rx)) => {
            let s = async_stream::stream! {
                if !buf.is_empty() { yield Ok(data(&buf)); }
                if let Some(c) = done { yield Ok(exit(c)); return; }
                let mut ping = tokio::time::interval(Duration::from_secs(25));
                ping.tick().await;
                loop {
                    tokio::select! {
                        m = rx.recv() => match m {
                            Ok(crate::terminals::TermOut::Data(d)) => yield Ok(data(&d)),
                            Ok(crate::terminals::TermOut::Exit(c)) => { yield Ok(exit(c)); break; }
                            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                            Err(_) => break,
                        },
                        _ = ping.tick() => yield Ok(Bytes::from_static(b": ping\n\n")),
                        _ = shutdown.cancelled() => break,
                    }
                }
            };
            sse_response(s)
        }
    }
}

/// Streaming chat: `model` → `delta`… → `done` (the saved session + effects), or `error`. Closing the request stops
/// generation; the partial reply is kept.
async fn chat_stream(State(ctx): State<Ctx>, axum::extract::Path(id): axum::extract::Path<String>, headers: HeaderMap, body: Bytes) -> Response {
    let ev = |event: &str, data: &Value| Ok::<Bytes, Infallible>(Bytes::from(format!("event: {event}\ndata: {}\n\n", serde_json::to_string(data).unwrap())));
    let err_json = |e: &HttpError| {
        let mut v = json!({ "code": e.code, "message": e.message });
        if let Some(d) = &e.details {
            v["details"] = d.clone();
        }
        v
    };
    let meta = meta_of(&headers);
    let prepared = (|| {
        let pid = meta.project_id.clone().ok_or_else(|| crate::errors::bad_request("PROJECT_REQUIRED", "Header x-koy-project-id is required"))?;
        let b: Value = if body.is_empty() { json!({}) } else { serde_json::from_slice(&body).map_err(|e| validation(format!("body: Invalid JSON — {e}")))? };
        let r = Req { ctx: ctx.clone(), meta: meta.clone(), rt: None, params: HashMap::new(), query: HashMap::new(), body: b };
        let active = r.ns("activeFile", usize::MAX)?.flatten();
        let open = r.oarr("openFiles")?.unwrap_or_default();
        if open.len() > 50 {
            return Err(validation("openFiles: Too big: expected array to have <=50 items"));
        }
        // "Try again": the message Afliz AI Router didn't answer goes again, as it was
        let retry = r.os("retry", 200)?;
        let (files, text) = if retry.is_some() {
            (vec![], String::new())
        } else {
            let files = crate::chat_files::parse(&r.body)?;
            let text = r.s("text", if files.is_empty() { 1 } else { 0 }, usize::MAX)?;
            (files, text)
        };
        let rt = ctx.projects.get(&pid)?;
        Ok::<_, HttpError>((rt, text, active, open, files, retry))
    })();
    let (rt, text, active, open, files, retry) = match prepared {
        Ok(x) => x,
        Err(e) => return sse_response(futures::stream::iter([ev("error", &err_json(&e))])),
    };
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let cancel = tokio_util::sync::CancellationToken::new();
    let stream = crate::chat::ChatStream { tx, cancel: cancel.clone() };
    let meta = EventMeta { project_id: Some(rt.id.clone()), actor_id: Some("user".into()), ..meta };
    let ctx2 = ctx.clone();
    let mut job = tokio::spawn(async move {
        match retry {
            Some(mid) => crate::chat::retry(&ctx2, &rt, &id, &mid, &meta, Some(stream), active, open).await,
            None => crate::chat::send(&ctx2, &rt, &id, &text, &meta, Some(stream), active, open, files).await,
        }
    });
    // Stops generation when the client goes away (the stream is dropped).
    let guard = cancel.drop_guard();
    let s = async_stream::stream! {
        let _guard = guard;
        loop {
            tokio::select! {
                m = rx.recv() => match m {
                    Some(crate::chat::StreamEvent::Delta(t)) => yield ev("delta", &json!({ "text": t })),
                    Some(crate::chat::StreamEvent::Model(m)) => yield ev("model", &json!({ "modelId": m })),
                    None => {}
                },
                r = &mut job => {
                    while let Ok(m) = rx.try_recv() {
                        match m {
                            crate::chat::StreamEvent::Delta(t) => yield ev("delta", &json!({ "text": t })),
                            crate::chat::StreamEvent::Model(m) => yield ev("model", &json!({ "modelId": m })),
                        }
                    }
                    match r {
                        Ok(Ok(v)) => yield ev("done", &v),
                        Ok(Err(e)) => yield ev("error", &err_json(&e)),
                        Err(e) => yield ev("error", &json!({ "code": "INTERNAL", "message": e.to_string() })),
                    }
                    break;
                }
            }
        }
    };
    sse_response(s)
}

async fn github_callback(State(ctx): State<Ctx>, RawQuery(q): RawQuery) -> Response {
    let (ok, msg) = crate::github::complete_web_flow(&ctx, &query_map(q.as_deref())).await;
    Html(crate::github::result_page(ok, &msg)).into_response()
}
async fn github_manifest(State(ctx): State<Ctx>, RawQuery(q): RawQuery) -> Response {
    let state = query_map(q.as_deref()).get("state").cloned().unwrap_or_default();
    let (status, html) = crate::github::manifest_page(&ctx, &state);
    (StatusCode::from_u16(status).unwrap_or(StatusCode::OK), Html(html)).into_response()
}
async fn github_manifest_callback(State(ctx): State<Ctx>, RawQuery(q): RawQuery) -> Response {
    let (redirect, _, msg) = crate::github::complete_manifest(&ctx, &query_map(q.as_deref())).await;
    match redirect {
        Some(r) => Response::builder().status(302).header(header::LOCATION, r).body(Body::empty()).unwrap(),
        None => Html(crate::github::result_page(false, &msg)).into_response(),
    }
}

const SWAGGER_HTML: &str = r##"<!doctype html><html lang="en"><head><meta charset="utf-8"><title>KOY Gateway API</title>
<link rel="icon" href="favicon-32x32.png"><link rel="stylesheet" href="swagger-ui.css"></head>
<body><div id="swagger-ui"></div><script src="swagger-ui-bundle.js"></script>
<script>window.ui = SwaggerUIBundle({ url: "../openapi.json", dom_id: "#swagger-ui", persistAuthorization: true, tagsSorter: "alpha" });</script></body></html>"##;
async fn docs(axum::extract::Path(file): axum::extract::Path<String>) -> Response {
    let (body, kind): (&'static [u8], &str) = match file.as_str() {
        "" | "index.html" => (SWAGGER_HTML.as_bytes(), "text/html; charset=utf-8"),
        "swagger-ui.css" => (include_bytes!("../../assets/swagger/swagger-ui.css"), "text/css"),
        "swagger-ui-bundle.js" => (include_bytes!("../../assets/swagger/swagger-ui-bundle.js"), "application/javascript"),
        "favicon-32x32.png" => (include_bytes!("../../assets/swagger/favicon-32x32.png"), "image/png"),
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    ([(header::CONTENT_TYPE, kind)], body).into_response()
}

fn method_filter(m: &Method) -> MethodFilter {
    match *m {
        Method::GET => MethodFilter::GET,
        Method::POST => MethodFilter::POST,
        Method::PUT => MethodFilter::PUT,
        Method::PATCH => MethodFilter::PATCH,
        Method::DELETE => MethodFilter::DELETE,
        _ => MethodFilter::GET,
    }
}

pub fn router(ctx: Ctx) -> Router {
    let mut by_path: BTreeMap<String, MethodRouter<Ctx>> = BTreeMap::new();
    for def in routes::all() {
        let def = Arc::new(def);
        let path = format!("{API_PREFIX}{}", def.path);
        let f = method_filter(&def.method);
        let h = move |State(ctx): State<Ctx>, params: RawPathParams, RawQuery(q): RawQuery, headers: HeaderMap, body: Bytes| {
            let def = def.clone();
            async move { dispatch(ctx, def, params, q, headers, body).await }
        };
        let mr = by_path.remove(&path).unwrap_or_default();
        by_path.insert(path, mr.on(f, h));
    }
    let mut app: Router<Ctx> = Router::new();
    for (p, mr) in by_path {
        app = app.route(&p, mr);
    }
    let health = |State(ctx): State<Ctx>| async move { axum::Json(json!({ "status": "ok", "version": ctx.cfg.version, "env": ctx.cfg.env.as_str() })) };
    app = app
        .route(&format!("{API_PREFIX}/health"), get(health))
        .route(&format!("{API_PREFIX}/openapi.json"), get(|| async { axum::Json(OPENAPI.clone()) }))
        .route(&format!("{API_PREFIX}/docs"), get(|| async { Redirect::permanent(&format!("{API_PREFIX}/docs/")) }))
        .route(&format!("{API_PREFIX}/docs/"), get(|| async { Html(SWAGGER_HTML) }))
        .route(&format!("{API_PREFIX}/docs/{{file}}"), get(docs))
        .route(&format!("{API_PREFIX}/events"), get(events))
        .route(&format!("{API_PREFIX}/terminals/{{id}}/stream"), get(terminal_stream))
        // Files attached in chat come with the message (up to 25 MB, base64 for images).
        .route(&format!("{API_PREFIX}/chat/sessions/{{id}}/messages/stream"), on(MethodFilter::POST, chat_stream).layer(axum::extract::DefaultBodyLimit::max(40 * 1024 * 1024)))
        .route(crate::github::OAUTH_CALLBACK_PATH, get(github_callback))
        .route(crate::github::MANIFEST_PATH, get(github_manifest))
        .route(crate::github::MANIFEST_CALLBACK_PATH, get(github_manifest_callback))
        .fallback(|req: Request| async move {
            let path = req.uri().path().to_string();
            json_reply(404, &json!({ "error": { "code": "NOT_FOUND", "message": format!("No route for {} {path}", req.method()) } }))
        });
    let origins: Vec<HeaderValue> = ctx.cfg.cors_origins.iter().filter_map(|o| HeaderValue::from_str(o).ok()).collect();
    let cors = tower_http::cors::CorsLayer::new()
        .allow_origin(tower_http::cors::AllowOrigin::list(origins))
        .allow_methods([Method::GET, Method::HEAD, Method::PUT, Method::PATCH, Method::POST, Method::DELETE])
        .allow_headers(["content-type", "authorization", "x-request-id", "x-koy-project-id", "x-koy-actor-id", "x-koy-schema-version", "x-koy-client", "last-event-id"].map(|h| h.parse::<header::HeaderName>().unwrap()));
    let app = if std::env::var("KOY_HTTP_LOG").as_deref() == Ok("1") { app.layer(middleware::from_fn(log_requests)) } else { app };
    app.layer(middleware::from_fn_with_state(ctx.clone(), auth))
        .layer(axum::extract::DefaultBodyLimit::max(5 * 1024 * 1024))
        .layer(cors)
        .with_state(ctx)
}
