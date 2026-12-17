//! MCP servers (Settings → MCP servers), kept apart from Connections → App connectors: an app is a service KOY itself integrates
//! with; an MCP server is any Model Context Protocol server whose tools agents may call. Each one is checked live
//! (initialize + tools/list) when it is added or tested, and agents only see servers that are on and allowed for them.
//!
//! Transports: stdio (KOY starts the program; JSON-RPC per line) and streamable HTTP (JSON or SSE responses, session
//! header).
//!
//! While they work, agents only read: a tool runs at once only when its access is "read" (the server marks it read-only, or
//! the user said so). A call to any other tool is a proposal the user decides on (`mcp_calls`).
//!
//! Secret environment variables / headers are only named here; values come from `afliz secret set mcp:<id>:<NAME>`.

use crate::context::Ctx;
use crate::errors::{bad_request, conflict, not_found, ApiResult};
use crate::events::EventMeta;
use crate::types::{McpServerRec, McpTool, Task};
use crate::util::{now_iso, take};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

const PROTOCOL: &str = "2025-06-18";
/// First start of an `npx`/`uvx` server downloads it: give initialize time.
const INIT_TIMEOUT: Duration = Duration::from_secs(60);
const CALL_TIMEOUT: Duration = Duration::from_secs(120);
const MAX_RESULT: usize = 16_000;

pub fn secret_id(id: &str, name: &str) -> String {
    format!("mcp:{id}:{name}")
}

fn all(ctx: &Ctx) -> Vec<McpServerRec> {
    ctx.global.read(|g| g.mcp_servers.clone().unwrap_or_default())
}
fn rec(ctx: &Ctx, id: &str) -> ApiResult<McpServerRec> {
    all(ctx).into_iter().find(|s| s.id == id).ok_or_else(|| not_found("MCP server", id))
}
fn update_rec(ctx: &Ctx, id: &str, f: impl FnOnce(&mut McpServerRec)) {
    ctx.global.write(|g| {
        if let Some(s) = g.mcp_servers.get_or_insert_with(Vec::new).iter_mut().find(|s| s.id == id) {
            f(s);
        }
    });
}

/// What agents may do with a tool: "read" | "ask" | "off". The user's choice; else the server's read-only hint, and "ask"
/// when it gives none.
pub fn access_of(s: &McpServerRec, t: &McpTool) -> &'static str {
    match s.tool_access.get(&t.name).map(String::as_str) {
        Some("read") => "read",
        Some("ask") => "ask",
        Some("off") => "off",
        _ if t.read_only_hint == Some(true) => "read",
        _ => "ask",
    }
}
/// How the server is reached: the same name at another address is another server.
fn connection(s: &McpServerRec) -> Value {
    json!([s.transport, s.command, s.args, s.env, s.url, s.headers, s.secrets])
}
/// What the user saw when a call was proposed: the server's connection, and the tool's description and access.
pub fn fingerprint(s: &McpServerRec, t: &McpTool) -> String {
    use sha2::Digest;
    hex::encode(sha2::Sha256::digest(json!([s.id, connection(s), t.name, t.description, access_of(s, t)]).to_string()))
}
/// A task's `access.mcpTools` (`server/tool`, or `server` for all of its tools). An empty list adds no limit of its own.
fn in_task_list(t: &Task, server: &str, tool: &str) -> bool {
    let l = &t.access.mcp_tools;
    l.is_empty() || l.iter().any(|x| x.strip_suffix("/*").unwrap_or(x) == server || x.split_once('/') == Some((server, tool)))
}

fn to_json(ctx: &Ctx, s: &McpServerRec) -> Value {
    let tools: Vec<Value> = s.tools.iter().map(|t| json!({ "name": t.name, "description": t.description, "readOnlyHint": t.read_only_hint, "access": access_of(s, t) })).collect();
    let set: Vec<&String> = s.secrets.iter().filter(|n| ctx.secrets.has(&secret_id(&s.id, n))).collect();
    json!({
        "id": s.id, "name": s.name, "transport": s.transport, "command": s.command, "args": s.args, "env": s.env, "url": s.url,
        "headers": s.headers, "secrets": s.secrets, "secretsSet": set, "enabled": s.enabled, "agents": s.agents, "tools": tools, "toolAccess": s.tool_access, "newlyReadOnly": s.newly_read_only,
        "serverInfo": s.server_info, "lastError": s.last_error, "verifiedAt": s.verified_at, "source": s.source.clone().unwrap_or_else(|| "koy".into()),
        "status": status(ctx, s),
    })
}
/// off · needs-secret · error · ready · unchecked
fn status(ctx: &Ctx, s: &McpServerRec) -> &'static str {
    if !s.enabled {
        "off"
    } else if s.secrets.iter().any(|n| !ctx.secrets.has(&secret_id(&s.id, n))) {
        "needs-secret"
    } else if s.last_error.is_some() {
        "error"
    } else if s.verified_at.is_some() {
        "ready"
    } else {
        "unchecked"
    }
}

pub fn list(ctx: &Ctx) -> Vec<Value> {
    all(ctx).iter().map(|s| to_json(ctx, s)).collect()
}
pub fn get(ctx: &Ctx, id: &str) -> ApiResult<Value> {
    Ok(to_json(ctx, &rec(ctx, id)?))
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct McpServerInput {
    pub name: Option<String>,
    pub transport: Option<String>,
    pub command: Option<String>,
    pub args: Option<Vec<String>>,
    pub env: Option<BTreeMap<String, String>>,
    pub url: Option<String>,
    pub headers: Option<BTreeMap<String, String>>,
    pub secrets: Option<Vec<String>>,
    pub enabled: Option<bool>,
    pub agents: Option<bool>,
    /// Per tool: "read", "ask" or "off"; null goes back to the server's hint. Tools left out keep theirs.
    pub tool_access: Option<BTreeMap<String, Option<String>>>,
}

fn slug(name: &str) -> String {
    let s = crate::re!(r"[^a-z0-9]+").replace_all(&name.to_lowercase(), "-").trim_matches('-').to_string();
    if s.is_empty() { "mcp".into() } else { take(&s, 40).to_string() }
}
/// Names that look like credentials belong in the keychain, never in plain config.
pub fn looks_secret(name: &str) -> bool {
    crate::re!(r"(?i)(key|token|secret|password|passwd|auth|credential|cookie|bearer)").is_match(name)
}

fn validate(s: &McpServerRec) -> ApiResult<()> {
    if s.name.trim().is_empty() {
        return Err(bad_request("NAME_REQUIRED", "Give the MCP server a name"));
    }
    match s.transport.as_str() {
        "stdio" => {
            if s.command.as_deref().is_none_or(|c| c.trim().is_empty()) {
                return Err(bad_request("COMMAND_REQUIRED", "A local MCP server needs the command that starts it (e.g. npx)"));
            }
        }
        "http" => {
            let u = s.url.as_deref().unwrap_or("");
            if !crate::re!(r"^https?://").is_match(u) {
                return Err(bad_request("INVALID_URL", "The server URL must start with http:// or https://"));
            }
        }
        t => return Err(bad_request("INVALID_TRANSPORT", format!("Transport must be stdio or http, not \"{t}\""))),
    }
    for (k, v) in s.env.iter().chain(s.headers.iter()) {
        if looks_secret(k) && !v.is_empty() {
            return Err(bad_request("SECRET_VIA_TERMINAL", format!("{k} looks like a secret: list it under secrets and set it with `afliz secret set {}`", secret_id(&s.id, k))));
        }
    }
    if let Some((k, v)) = s.tool_access.iter().find(|(_, v)| !["read", "ask", "off"].contains(&v.as_str())) {
        return Err(bad_request("INVALID_TOOL_ACCESS", format!("{k}: a tool is \"read\", \"ask\" or \"off\", not \"{v}\"")));
    }
    for n in &s.secrets {
        if !crate::re!(r"^[A-Za-z_][A-Za-z0-9_-]{0,63}$").is_match(n) {
            return Err(bad_request("INVALID_SECRET_NAME", format!("\"{n}\" is not a valid variable or header name")));
        }
    }
    Ok(())
}

fn apply(s: &mut McpServerRec, i: McpServerInput) {
    if let Some(v) = i.name {
        s.name = v.trim().to_string();
    }
    if let Some(v) = i.transport {
        s.transport = v;
    }
    if let Some(v) = i.command {
        s.command = Some(v.trim().to_string()).filter(|c| !c.is_empty());
    }
    if let Some(v) = i.args {
        s.args = v;
    }
    if let Some(v) = i.env {
        s.env = v.into_iter().filter(|(k, _)| !k.trim().is_empty()).collect();
    }
    if let Some(v) = i.url {
        s.url = Some(v.trim().to_string()).filter(|c| !c.is_empty());
    }
    if let Some(v) = i.headers {
        s.headers = v.into_iter().filter(|(k, _)| !k.trim().is_empty()).collect();
    }
    if let Some(mut v) = i.secrets {
        v.retain(|n| !n.trim().is_empty());
        v.dedup();
        s.secrets = v;
    }
    if let Some(v) = i.enabled {
        s.enabled = v;
    }
    if let Some(v) = i.agents {
        s.agents = v;
    }
    for (k, v) in i.tool_access.unwrap_or_default() {
        s.newly_read_only.retain(|n| n != &k); // the user has decided on it
        match v {
            Some(v) => s.tool_access.insert(k, v),
            None => s.tool_access.remove(&k),
        };
    }
}

/// A tool list fresh from the server. Its read-only hints set a tool's access only the first time KOY lists the server
/// (when the user adds it and sees the list). Later, a tool the server's word alone would turn Read — a new tool, or one
/// whose hint changed — stays at Ask until the user chooses: an update of the server can't make a tool run unasked.
pub(crate) fn take_tools(s: &mut McpServerRec, tools: Vec<McpTool>) {
    if s.listed || !s.tools.is_empty() {
        let newly: Vec<String> = tools
            .iter()
            .filter(|t| t.read_only_hint == Some(true) && !s.tool_access.contains_key(&t.name))
            .filter(|t| !s.tools.iter().any(|o| o.name == t.name && o.read_only_hint == Some(true)))
            .map(|t| t.name.clone())
            .collect();
        for n in newly {
            pin_ask(s, &n);
        }
    }
    s.newly_read_only.retain(|n| tools.iter().any(|t| &t.name == n));
    s.tools = tools;
    s.listed = true;
}
fn pin_ask(s: &mut McpServerRec, tool: &str) {
    s.tool_access.insert(tool.to_string(), "ask".into());
    if !s.newly_read_only.iter().any(|n| n == tool) {
        s.newly_read_only.push(tool.to_string());
    }
}

pub async fn add(ctx: &Ctx, input: McpServerInput, meta: &EventMeta) -> ApiResult<Value> {
    let name = input.name.clone().unwrap_or_default();
    let base = slug(&name);
    let id = ctx.global.read(|g| {
        let taken = |x: &str| g.mcp_servers.as_ref().is_some_and(|v| v.iter().any(|s| s.id == x));
        let mut id = base.clone();
        let mut n = 2;
        while taken(&id) {
            id = format!("{base}-{n}");
            n += 1;
        }
        id
    });
    let mut s = McpServerRec { id: id.clone(), transport: "stdio".into(), enabled: true, agents: true, source: Some("koy".into()), ..Default::default() };
    apply(&mut s, input);
    validate(&s)?;
    ctx.global.write(|g| g.mcp_servers.get_or_insert_with(Vec::new).push(s.clone()));
    ctx.bus.emit("mcp.added", json!({ "id": id, "transport": s.transport }), meta);
    // Check it straight away unless it still waits for a secret from the terminal.
    if status(ctx, &s) == "unchecked" && !ctx.cfg.stub_llm {
        let _ = test(ctx, &id, meta).await;
    }
    get(ctx, &id)
}

pub async fn update(ctx: &Ctx, id: &str, input: McpServerInput, meta: &EventMeta) -> ApiResult<Value> {
    let mut s = rec(ctx, id)?;
    let reconnect = input.command.is_some() || input.args.is_some() || input.env.is_some() || input.url.is_some() || input.headers.is_some() || input.transport.is_some();
    let before = connection(&s);
    let removed: Vec<String> = input.secrets.as_ref().map(|n| s.secrets.iter().filter(|x| !n.contains(x)).cloned().collect()).unwrap_or_default();
    apply(&mut s, input);
    validate(&s)?;
    // "Read" was said of the server as it was, not of whatever answers at the new address: neither the user's Read nor
    // the old server's read-only hints carry over. Every such tool waits at Ask until the user chooses again.
    if connection(&s) != before {
        s.tool_access.retain(|_, v| v != "read");
        let hinted: Vec<String> = s.tools.iter().filter(|t| access_of(&s, t) == "read").map(|t| t.name.clone()).collect();
        for n in hinted {
            pin_ask(&mut s, &n);
        }
    }
    if reconnect {
        s.verified_at = None;
        s.last_error = None;
    }
    for n in removed {
        ctx.secrets.delete(&secret_id(id, &n));
    }
    let snapshot = s.clone();
    update_rec(ctx, id, move |x| *x = snapshot);
    ctx.bus.emit("mcp.updated", json!({ "id": id }), meta);
    if reconnect && s.enabled && status(ctx, &s) == "unchecked" && !ctx.cfg.stub_llm {
        let _ = test(ctx, id, meta).await;
    }
    get(ctx, id)
}

pub fn remove(ctx: &Ctx, id: &str, meta: &EventMeta) -> ApiResult<()> {
    let s = rec(ctx, id)?;
    for n in &s.secrets {
        ctx.secrets.delete(&secret_id(id, n));
    }
    ctx.global.write(|g| g.mcp_servers.get_or_insert_with(Vec::new).retain(|x| x.id != id));
    ctx.bus.emit("mcp.removed", json!({ "id": id }), meta);
    Ok(())
}

/// `afliz secret set mcp:<id>:<NAME>` — a secret environment variable (stdio) or header (HTTP) of one server.
pub async fn set_secret(ctx: &Ctx, id: &str, name: &str, value: &str, meta: &EventMeta) -> ApiResult<String> {
    let mut s = rec(ctx, id)?;
    if !s.secrets.iter().any(|n| n == name) {
        if !crate::re!(r"^[A-Za-z_][A-Za-z0-9_-]{0,63}$").is_match(name) {
            return Err(bad_request("INVALID_SECRET_NAME", format!("\"{name}\" is not a valid variable or header name")));
        }
        s.secrets.push(name.to_string());
        let n = name.to_string();
        update_rec(ctx, id, move |x| x.secrets.push(n));
    }
    if value.trim().is_empty() {
        ctx.secrets.delete(&secret_id(id, name));
    } else {
        let _ = ctx.secrets.set(&secret_id(id, name), value.trim());
    }
    update_rec(ctx, id, |x| {
        x.verified_at = None;
        x.last_error = None;
    });
    let mut msg = format!("{}: {name} {}", s.name, if value.trim().is_empty() { "removed" } else { "saved in the keychain" });
    if s.enabled && status(ctx, &rec(ctx, id)?) == "unchecked" {
        let r = test(ctx, id, meta).await?;
        msg = format!("{msg} — {}", r["message"].as_str().unwrap_or(""));
    }
    Ok(msg)
}

// ── The client ──

enum Transport {
    Stdio { child: tokio::process::Child, stdin: tokio::process::ChildStdin, out: tokio::io::Lines<BufReader<tokio::process::ChildStdout>>, stderr: std::sync::Arc<std::sync::Mutex<String>> },
    Http { url: String, headers: Vec<(String, String)>, session: Option<String> },
}
pub struct Session {
    t: Transport,
    next: u64,
    pub server_info: Option<String>,
    /// The server answered the last call (with a result or an error): otherwise nobody knows whether it happened.
    answered: bool,
}

fn resolved(ctx: &Ctx, s: &McpServerRec) -> Result<BTreeMap<String, String>, String> {
    let mut out = BTreeMap::new();
    for n in &s.secrets {
        let v = ctx.secrets.get(&secret_id(&s.id, n)).ok_or_else(|| format!("{n} is not set — run `afliz secret set {}`", secret_id(&s.id, n)))?;
        out.insert(n.clone(), v);
    }
    Ok(out)
}

/// What a JSON-RPC response carries: its result, or the error as words.
fn result_of(msg: &Value) -> Result<Value, String> {
    if let Some(e) = msg.get("error").filter(|e| !e.is_null()) {
        let m = e["message"].as_str().map(str::to_string).unwrap_or_else(|| e.to_string());
        return Err(m);
    }
    Ok(msg.get("result").cloned().unwrap_or(Value::Null))
}

/// Messages in an HTTP response body: one JSON object/array, or server-sent events.
fn http_messages(ct: &str, body: &str) -> Vec<Value> {
    let parse = |v: Value| match v {
        Value::Array(a) => a,
        o => vec![o],
    };
    if ct.contains("text/event-stream") {
        let mut out = vec![];
        let mut data = String::new();
        for line in body.lines().chain(std::iter::once("")) {
            if let Some(d) = line.strip_prefix("data:") {
                data.push_str(d.trim_start());
            } else if line.trim().is_empty() && !data.is_empty() {
                if let Ok(v) = serde_json::from_str::<Value>(&data) {
                    out.extend(parse(v));
                }
                data.clear();
            }
        }
        out
    } else {
        serde_json::from_str::<Value>(body).map(parse).unwrap_or_default()
    }
}

impl Session {
    pub async fn open(ctx: &Ctx, s: &McpServerRec) -> Result<Session, String> {
        let secrets = resolved(ctx, s)?;
        let t = match s.transport.as_str() {
            "http" => {
                let mut headers: Vec<(String, String)> = s.headers.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
                headers.extend(secrets);
                Transport::Http { url: s.url.clone().unwrap_or_default(), headers, session: None }
            }
            _ => {
                let cmd = s.command.clone().unwrap_or_default();
                let mut c = tokio::process::Command::new(resolve_program(&cmd));
                c.args(&s.args).envs(&s.env).envs(&secrets).env("PATH", crate::util::login_path()).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
                #[cfg(windows)]
                c.creation_flags(0x0800_0000);
                let mut child = c.spawn().map_err(|e| format!("Could not start {cmd}: {e}"))?;
                let stdin = child.stdin.take().ok_or("no stdin")?;
                let out = BufReader::new(child.stdout.take().ok_or("no stdout")?).lines();
                let stderr = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
                if let Some(err) = child.stderr.take() {
                    let buf = stderr.clone();
                    tokio::spawn(async move {
                        let mut l = BufReader::new(err).lines();
                        while let Ok(Some(line)) = l.next_line().await {
                            let mut b = buf.lock().unwrap();
                            b.push_str(&line);
                            b.push('\n');
                            if b.len() > 8000 {
                                *b = crate::util::tail(&b, 4000).to_string();
                            }
                        }
                    });
                }
                Transport::Stdio { child, stdin, out, stderr }
            }
        };
        let mut session = Session { t, next: 0, server_info: None, answered: false };
        let init = tokio::time::timeout(
            INIT_TIMEOUT,
            session.request("initialize", json!({ "protocolVersion": PROTOCOL, "capabilities": {}, "clientInfo": { "name": "KOY IDE", "version": ctx.cfg.version } })),
        )
        .await
        .map_err(|_| session.with_stderr("The server did not answer initialize within 60 s"))?
        .map_err(|e| session.with_stderr(&e))?;
        let si = &init["serverInfo"];
        session.server_info = si["name"].as_str().map(|n| format!("{n}{}", si["version"].as_str().map(|v| format!(" {v}")).unwrap_or_default()));
        session.notify("notifications/initialized", json!({})).await?;
        Ok(session)
    }

    fn with_stderr(&self, msg: &str) -> String {
        if let Transport::Stdio { stderr, .. } = &self.t {
            let e = stderr.lock().unwrap().trim().to_string();
            if !e.is_empty() {
                return format!("{msg}: {}", take(crate::util::tail(&e, 600), 600));
            }
        }
        msg.to_string()
    }

    async fn notify(&mut self, method: &str, params: Value) -> Result<(), String> {
        let msg = json!({ "jsonrpc": "2.0", "method": method, "params": params });
        match &mut self.t {
            Transport::Stdio { stdin, .. } => write_line(stdin, &msg).await,
            Transport::Http { .. } => self.post(&msg).await.map(|_| ()),
        }
    }

    async fn post(&mut self, msg: &Value) -> Result<Vec<Value>, String> {
        let Transport::Http { url, headers, session } = &mut self.t else { unreachable!() };
        let mut rq = crate::llm::HTTP.post(url.as_str()).timeout(CALL_TIMEOUT).header("accept", "application/json, text/event-stream").header("mcp-protocol-version", PROTOCOL).json(msg);
        for (k, v) in headers.iter() {
            rq = rq.header(k.as_str(), v.as_str());
        }
        if let Some(s) = session.as_deref() {
            rq = rq.header("mcp-session-id", s);
        }
        let r = rq.send().await.map_err(|e| if e.is_connect() { format!("{url} is not reachable") } else { e.to_string() })?;
        if let Some(s) = r.headers().get("mcp-session-id").and_then(|v| v.to_str().ok()) {
            *session = Some(s.to_string());
        }
        let status = r.status();
        let ct = r.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
        let body = r.text().await.unwrap_or_default();
        if status.as_u16() == 401 || status.as_u16() == 403 {
            self.answered = true;
            return Err(format!("The server refused KOY ({}) — check its token or header", status.as_u16()));
        }
        if !status.is_success() {
            self.answered = refused(status.as_u16());
            return Err(format!("The server responded {}: {}", status.as_u16(), take(body.trim(), 200)));
        }
        Ok(http_messages(&ct, &body))
    }

    pub async fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.next += 1;
        let id = self.next;
        let msg = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        match &mut self.t {
            Transport::Http { .. } => {
                let replies = self.post(&msg).await?;
                let r = replies.into_iter().find(|m| m["id"].as_u64() == Some(id)).ok_or_else(|| format!("No answer to {method}"))?;
                self.answered = true;
                result_of(&r)
            }
            Transport::Stdio { stdin, out, child, .. } => {
                write_line(stdin, &msg).await?;
                loop {
                    let line = match out.next_line().await {
                        Ok(Some(l)) => l,
                        Ok(None) => {
                            // Its output can end a moment before the process is gone: wait a little for the exit code.
                            let code = tokio::time::timeout(std::time::Duration::from_secs(2), child.wait()).await.ok().and_then(|r| r.ok()).and_then(|s| s.code());
                            return Err(format!("The server exited{}", code.map(|c| format!(" (code {c})")).unwrap_or_default()));
                        }
                        Err(e) => return Err(e.to_string()),
                    };
                    let Ok(m) = serde_json::from_str::<Value>(line.trim()) else { continue }; // logs on stdout
                    if m["id"].as_u64() == Some(id) && m.get("method").is_none() {
                        self.answered = true;
                        return result_of(&m);
                    }
                    // A request from the server (ping, sampling, roots…): answer ping, decline the rest.
                    if let (Some(mid), Some(meth)) = (m.get("id").filter(|v| !v.is_null()), m["method"].as_str()) {
                        let reply = if meth == "ping" {
                            json!({ "jsonrpc": "2.0", "id": mid, "result": {} })
                        } else {
                            json!({ "jsonrpc": "2.0", "id": mid, "error": { "code": -32601, "message": "KOY does not support this request" } })
                        };
                        write_line(stdin, &reply).await?;
                    }
                }
            }
        }
    }

    pub async fn list_tools(&mut self) -> Result<Vec<McpTool>, String> {
        let mut tools = vec![];
        let mut cursor: Option<String> = None;
        for _ in 0..20 {
            let r = self.request("tools/list", cursor.as_ref().map(|c| json!({ "cursor": c })).unwrap_or_else(|| json!({}))).await?;
            for t in r["tools"].as_array().into_iter().flatten() {
                tools.push(McpTool { name: crate::util::js_str(&t["name"]), description: t["description"].as_str().map(|d| take(d.trim(), 300).to_string()), read_only_hint: t["annotations"]["readOnlyHint"].as_bool() });
            }
            cursor = r["nextCursor"].as_str().map(str::to_string);
            if cursor.is_none() {
                break;
            }
        }
        Ok(tools)
    }

    pub async fn call(&mut self, tool: &str, args: Value) -> Result<String, String> {
        self.answered = false;
        let r = tokio::time::timeout(CALL_TIMEOUT, self.request("tools/call", json!({ "name": tool, "arguments": args }))).await.map_err(|_| format!("{tool} took longer than 2 minutes"))??;
        let mut text: Vec<String> = vec![];
        for c in r["content"].as_array().into_iter().flatten() {
            match c["type"].as_str() {
                Some("text") => text.push(crate::util::js_str(&c["text"])),
                Some("resource") => text.push(c["resource"]["text"].as_str().map(str::to_string).unwrap_or_else(|| format!("[resource {}]", crate::util::js_str(&c["resource"]["uri"])))),
                Some(k) => text.push(format!("[{k} content]")),
                None => {}
            }
        }
        if text.is_empty() && !r["structuredContent"].is_null() {
            text.push(r["structuredContent"].to_string());
        }
        let out = text.join("\n");
        if r["isError"].as_bool() == Some(true) {
            return Err(if out.is_empty() { format!("{tool} failed") } else { out });
        }
        Ok(out)
    }

    pub async fn close(self) {
        match self.t {
            Transport::Stdio { mut child, stdin, .. } => {
                drop(stdin);
                if tokio::time::timeout(Duration::from_millis(1500), child.wait()).await.is_err() {
                    let _ = child.kill().await;
                }
            }
            Transport::Http { url, headers, session: Some(s) } => {
                let mut rq = crate::llm::HTTP.delete(url.as_str()).timeout(Duration::from_secs(5)).header("mcp-session-id", s);
                for (k, v) in headers.iter() {
                    rq = rq.header(k.as_str(), v.as_str());
                }
                let _ = rq.send().await;
            }
            Transport::Http { .. } => {}
        }
    }
}

async fn write_line(stdin: &mut tokio::process::ChildStdin, msg: &Value) -> Result<(), String> {
    let mut b = serde_json::to_vec(msg).map_err(|e| e.to_string())?;
    b.push(b'\n');
    stdin.write_all(&b).await.map_err(|_| "The server closed its input".to_string())?;
    stdin.flush().await.map_err(|e| e.to_string())
}

/// Find the program the way the user's terminal would (`npx` is `npx.cmd` on Windows; Dock apps have a short PATH).
fn resolve_program(cmd: &str) -> String {
    crate::util::which(cmd).map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|| cmd.to_string())
}

/// Live check: start / reach the server, initialize and list its tools.
pub async fn test(ctx: &Ctx, id: &str, meta: &EventMeta) -> ApiResult<Value> {
    let s = rec(ctx, id)?;
    let r = async {
        let mut sess = Session::open(ctx, &s).await?;
        let tools = sess.list_tools().await;
        let info = sess.server_info.clone();
        sess.close().await;
        tools.map(|t| (t, info))
    }
    .await;
    match r {
        Ok((tools, info)) => {
            let n = tools.len();
            update_rec(ctx, id, |x| {
                take_tools(x, tools);
                x.server_info = info.clone();
                x.last_error = None;
                x.verified_at = Some(now_iso());
            });
            ctx.bus.emit("mcp.verified", json!({ "id": id, "tools": n }), meta);
            Ok(json!({ "ok": true, "message": format!("{} answered — {n} tool{}", info.unwrap_or_else(|| s.name.clone()), if n == 1 { "" } else { "s" }), "server": get(ctx, id)? }))
        }
        Err(e) => {
            update_rec(ctx, id, |x| x.last_error = Some(e.clone()));
            ctx.bus.emit("mcp.failed", json!({ "id": id, "error": e }), meta);
            Ok(json!({ "ok": false, "message": e, "server": get(ctx, id)? }))
        }
    }
}

// ── Agents ──

/// Servers agents may use now: on, allowed for agents, checked, and with every secret set.
pub fn for_agents(ctx: &Ctx) -> Vec<McpServerRec> {
    all(ctx).into_iter().filter(|s| s.agents && status(ctx, s) == "ready").collect()
}
/// The tool list the runner shows a model, one line per tool this task may use.
pub fn agent_help(ctx: &Ctx, t: &Task) -> Vec<String> {
    let mut out = vec![];
    for s in for_agents(ctx) {
        for x in s.tools.iter().filter(|x| access_of(&s, x) != "off" && in_task_list(t, &s.id, &x.name)).take(40) {
            let ask = if access_of(&s, x) == "ask" { " [proposal: runs only if the user approves it, after you finish]" } else { "" };
            out.push(format!("  · {}/{}{}{ask}", s.id, x.name, x.description.as_deref().map(|d| format!(" — {}", take(d, 140))).unwrap_or_default()));
        }
    }
    out
}

/// The server and tool an agent names (`<server>/<tool>`), when this task may use it.
pub fn find_tool(ctx: &Ctx, t: &Task, qualified: &str) -> Result<(McpServerRec, McpTool), String> {
    let (sid, name) = qualified.split_once('/').ok_or("tool must be \"<server>/<tool>\" — pick one from the MCP tools list")?;
    let s = for_agents(ctx).into_iter().find(|s| s.id == sid).ok_or_else(|| format!("MCP server \"{sid}\" is not available to agents"))?;
    let usable = |x: &&McpTool| access_of(&s, x) != "off" && in_task_list(t, sid, &x.name);
    match s.tools.iter().filter(usable).find(|x| x.name == name).cloned() {
        Some(x) => Ok((s, x)),
        None if s.tools.iter().any(|x| x.name == name) => Err(format!("{qualified} is not allowed for this task")),
        None => Err(format!("{sid} has no tool \"{name}\" (it has: {})", s.tools.iter().filter(usable).map(|x| x.name.as_str()).collect::<Vec<_>>().join(", "))),
    }
}

/// An HTTP error that answers the call: a 4xx is the server refusing it, so it didn't happen. A 5xx is the server, or a
/// proxy in front of it, failing — perhaps after the tool ran — so the call's result is unknown.
fn refused(status: u16) -> bool {
    (400..500).contains(&status)
}

pub enum CallError {
    /// It wasn't sent, or the server answered with an error.
    Failed(String),
    /// It was sent and no answer came back: it may have happened.
    Unknown(String),
}
impl CallError {
    pub fn message(self) -> String {
        match self {
            CallError::Failed(m) | CallError::Unknown(m) => m,
        }
    }
}

/// Send one call. Who may and when is decided before: `mcp_calls::from_agent` and `mcp_calls::run`, its only callers.
pub(crate) async fn invoke(ctx: &Ctx, s: &McpServerRec, tool: &str, args: Value) -> Result<String, CallError> {
    let mut sess = Session::open(ctx, s).await.map_err(CallError::Failed)?;
    let r = sess.call(tool, if args.is_object() { args } else { json!({}) }).await;
    let answered = sess.answered;
    sess.close().await;
    match r {
        Ok(t) => {
            let n = t.chars().count();
            Ok(if n > MAX_RESULT { format!("{}\n…(truncated, {n} chars)", take(&t, MAX_RESULT)) } else { t })
        }
        Err(e) if answered => Err(CallError::Failed(e)),
        Err(e) => Err(CallError::Unknown(e)),
    }
}

// ── Import from Claude Code / Claude Desktop ──

fn import_sources() -> Vec<(&'static str, std::path::PathBuf)> {
    let home = crate::util::home_dir();
    let mut v = vec![("claude-code", home.join(".claude.json"))];
    let desktop = if cfg!(target_os = "macos") {
        home.join("Library/Application Support/Claude/claude_desktop_config.json")
    } else if cfg!(windows) {
        std::env::var_os("APPDATA").map(std::path::PathBuf::from).unwrap_or_else(|| home.join("AppData/Roaming")).join("Claude/claude_desktop_config.json")
    } else {
        home.join(".config/Claude/claude_desktop_config.json")
    };
    v.push(("claude-desktop", desktop));
    v
}

/// Servers in Claude Code's (~/.claude.json) and Claude Desktop's config that KOY doesn't have yet.
pub fn importable() -> Vec<Value> {
    let mut out = vec![];
    for (source, path) in import_sources() {
        let Ok(text) = std::fs::read_to_string(&path) else { continue };
        let Ok(j) = serde_json::from_str::<Value>(&text) else { continue };
        for (name, cfg) in j["mcpServers"].as_object().into_iter().flatten() {
            out.push(json!({ "source": source, "name": name, "transport": if cfg["url"].is_string() { "http" } else { "stdio" },
                "command": cfg["command"], "url": cfg["url"], "path": path.to_string_lossy() }));
        }
    }
    out
}

/// Copy servers from Claude Code / Claude Desktop. Credential-looking env values and headers move into the keychain.
pub async fn import(ctx: &Ctx, names: Option<Vec<String>>, meta: &EventMeta) -> ApiResult<Value> {
    let mut added = vec![];
    let mut skipped = vec![];
    for (source, path) in import_sources() {
        let Ok(text) = std::fs::read_to_string(&path) else { continue };
        let Ok(j) = serde_json::from_str::<Value>(&text) else { continue };
        for (name, cfg) in j["mcpServers"].as_object().into_iter().flatten() {
            if names.as_ref().is_some_and(|n| !n.contains(name)) {
                continue;
            }
            if all(ctx).iter().any(|s| s.name == *name) {
                skipped.push(name.clone());
                continue;
            }
            let str_map = |v: &Value| -> BTreeMap<String, String> { v.as_object().map(|o| o.iter().map(|(k, v)| (k.clone(), crate::util::js_str(v))).collect()).unwrap_or_default() };
            let is_http = cfg["url"].is_string() || matches!(cfg["type"].as_str(), Some("http" | "sse" | "streamable-http"));
            let (mut plain, mut secret): (BTreeMap<String, String>, BTreeMap<String, String>) = (BTreeMap::new(), BTreeMap::new());
            for (k, v) in str_map(if is_http { &cfg["headers"] } else { &cfg["env"] }) {
                if looks_secret(&k) { secret.insert(k, v) } else { plain.insert(k, v) };
            }
            let input = McpServerInput {
                name: Some(name.clone()),
                transport: Some(if is_http { "http" } else { "stdio" }.into()),
                command: cfg["command"].as_str().map(str::to_string),
                args: cfg["args"].as_array().map(|a| a.iter().map(crate::util::js_str).collect()),
                env: (!is_http).then(|| plain.clone()),
                url: cfg["url"].as_str().map(str::to_string),
                headers: is_http.then_some(plain),
                secrets: Some(secret.keys().cloned().collect()),
                enabled: Some(true),
                agents: Some(false), // imported servers wait for you to allow them for agents
                tool_access: None,
            };
            let mut s = McpServerRec { transport: "stdio".into(), ..Default::default() };
            apply(&mut s, input.clone());
            if validate(&McpServerRec { id: "x".into(), env: BTreeMap::new(), headers: BTreeMap::new(), ..s.clone() }).is_err() {
                skipped.push(name.clone());
                continue;
            }
            let v = add_quiet(ctx, input, source)?;
            let id = crate::util::js_str(&v["id"]);
            for (k, val) in secret {
                let _ = ctx.secrets.set(&secret_id(&id, &k), &val);
            }
            added.push(id);
        }
    }
    for id in &added {
        if !ctx.cfg.stub_llm {
            let _ = test(ctx, id, meta).await;
        }
    }
    ctx.bus.emit("mcp.imported", json!({ "added": added, "skipped": skipped }), meta);
    Ok(json!({ "added": added, "skipped": skipped, "servers": list(ctx) }))
}

fn add_quiet(ctx: &Ctx, input: McpServerInput, source: &str) -> ApiResult<Value> {
    let base = slug(input.name.as_deref().unwrap_or(""));
    let id = ctx.global.read(|g| {
        let taken = |x: &str| g.mcp_servers.as_ref().is_some_and(|v| v.iter().any(|s| s.id == x));
        let mut id = base.clone();
        let mut n = 2;
        while taken(&id) {
            id = format!("{base}-{n}");
            n += 1;
        }
        id
    });
    let mut s = McpServerRec { id: id.clone(), transport: "stdio".into(), enabled: true, source: Some(source.into()), ..Default::default() };
    apply(&mut s, input);
    if all(ctx).iter().any(|x| x.name == s.name) {
        return Err(conflict("MCP_SERVER_EXISTS", format!("{} is already added", s.name)));
    }
    ctx.global.write(|g| g.mcp_servers.get_or_insert_with(Vec::new).push(s.clone()));
    get(ctx, &id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sse_and_json_bodies() {
        let sse = "event: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"ok\":true}}\n\n";
        let m = http_messages("text/event-stream", sse);
        assert_eq!(m.len(), 1);
        assert_eq!(m[0]["result"]["ok"], true);
        let j = http_messages("application/json", "{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{}}");
        assert_eq!(j[0]["id"], 2);
    }

    #[test]
    fn only_a_read_only_hint_or_the_user_makes_a_tool_read() {
        let mut s = McpServerRec { id: "erp".into(), ..Default::default() };
        let tool = |n: &str, h: Option<bool>| McpTool { name: n.into(), description: None, read_only_hint: h };
        assert_eq!([Some(true), Some(false), None].map(|h| access_of(&s, &tool("x", h))), ["read", "ask", "ask"]);
        s.tool_access = [("a", "off"), ("b", "ask"), ("c", "read")].map(|(k, v)| (k.to_string(), v.to_string())).into();
        assert_eq!([("a", true), ("b", true), ("c", false)].map(|(n, h)| access_of(&s, &tool(n, Some(h)))), ["off", "ask", "read"]);
        let was = fingerprint(&s, &tool("x", None));
        s.url = Some("https://elsewhere.example".into());
        assert_ne!(was, fingerprint(&s, &tool("x", None)));
    }

    #[test]
    fn a_server_update_cant_make_a_tool_read_by_its_word_alone() {
        let tool = |n: &str, h: Option<bool>| McpTool { name: n.into(), description: None, read_only_hint: h };
        let access = |s: &McpServerRec| s.tools.iter().map(|t| (t.name.clone(), access_of(s, t))).collect::<Vec<_>>();
        let mut s = McpServerRec { id: "erp".into(), ..Default::default() };
        // The first list: the hints decide, as the user sees them when adding the server.
        take_tools(&mut s, vec![tool("read_invoice", Some(true)), tool("pay", None), tool("delete", Some(false))]);
        assert_eq!(access(&s), [("read_invoice".into(), "read"), ("pay".into(), "ask"), ("delete".into(), "ask")]);
        assert!(s.listed && s.newly_read_only.is_empty());
        // An update says "delete" only reads now, and brings a new tool that says so too: both stay at Ask, flagged.
        take_tools(&mut s, vec![tool("read_invoice", Some(true)), tool("pay", None), tool("delete", Some(true)), tool("wipe", Some(true))]);
        assert_eq!(access(&s), [("read_invoice".into(), "read"), ("pay".into(), "ask"), ("delete".into(), "ask"), ("wipe".into(), "ask")]);
        assert_eq!(s.newly_read_only, ["delete", "wipe"]);
        // Listing again changes nothing; a tool that is gone leaves the list.
        take_tools(&mut s, vec![tool("read_invoice", Some(true)), tool("delete", Some(true))]);
        assert_eq!((access_of(&s, &s.tools[1]), s.newly_read_only.clone()), ("ask", vec!["delete".to_string()]));
        // The user chooses Read: it is Read, and no longer flagged.
        apply(&mut s, McpServerInput { tool_access: Some([("delete".to_string(), Some("read".to_string()))].into()), ..Default::default() });
        assert_eq!((access_of(&s, &s.tools[1]), s.newly_read_only.len()), ("read", 0));
        // A server KOY listed before an update (no `listed` yet) is not a first list either.
        let mut old = McpServerRec { tools: vec![tool("pay", None)], ..Default::default() };
        take_tools(&mut old, vec![tool("pay", Some(true))]);
        assert_eq!(access_of(&old, &old.tools[0]), "ask");
    }

    #[test]
    fn an_http_refusal_answers_a_call_a_server_error_may_not() {
        assert!([400, 401, 403, 404, 405, 409, 422, 429].into_iter().all(refused));
        assert!(![500, 502, 503, 504].into_iter().any(refused));
    }

    #[test]
    fn a_tasks_list_limits_its_tools() {
        let mut t = Task::default();
        assert!(in_task_list(&t, "erp", "read_invoice"));
        t.access.mcp_tools = vec!["erp/read_invoice".into(), "notes".into(), "docs/*".into()];
        assert!(in_task_list(&t, "erp", "read_invoice") && in_task_list(&t, "notes", "any") && in_task_list(&t, "docs", "any"));
        assert!(!in_task_list(&t, "erp", "update_invoice") && !in_task_list(&t, "other", "read_invoice"));
    }

    #[test]
    fn rpc_errors_read_as_words() {
        assert_eq!(result_of(&json!({ "error": { "code": -1, "message": "nope" } })).unwrap_err(), "nope");
        assert_eq!(result_of(&json!({ "result": { "a": 1 } })).unwrap()["a"], 1);
    }

    #[test]
    fn credential_names_are_secrets() {
        for n in ["GITHUB_TOKEN", "API_KEY", "Authorization", "SLACK_BOT_TOKEN"] {
            assert!(looks_secret(n), "{n}");
        }
        for n in ["DEBUG", "LOG_LEVEL", "REGION"] {
            assert!(!looks_secret(n), "{n}");
        }
        assert_eq!(slug("My GitHub (work)"), "my-github-work");
    }
}
