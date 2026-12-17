//! Claude Code CLI as a model provider: agents and chat run on the user's paid Claude plan (Pro, Max, Team or
//! Enterprise) through `claude -p`, with no API key in KOY. It is validated automatically — at start, every 30 minutes,
//! before calls when the last check is stale, and on Test: the CLI is found (login PATH and the usual install folders),
//! its version read, and `claude auth status` must report a signed-in Claude account with a paid plan.
//!
//! Every call strips API-key variables (ANTHROPIC_API_KEY and friends) so it bills the plan, never an API account; runs
//! in an empty folder with built-in tools off and no MCP servers, so it only answers — KOY's runner does the work.

use crate::context::Ctx;
use crate::llm::{ChatTurn, Completion, CompletionInput, ProviderError};
use crate::util::{now_iso, take};
use serde::Serialize;
use serde_json::{json, Value};
use std::process::Stdio;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio_util::sync::CancellationToken;

pub const PROVIDER: &str = "claude-code";
/// What the Orchestrator runs on while Claude Code is ready, strongest first.
pub const ORCHESTRATOR_MODELS: &[&str] = &["claude-code:opus", "claude-code:sonnet", "claude-code:haiku"];
const STALE: Duration = Duration::from_secs(30 * 60);
const CALL_TIMEOUT: Duration = Duration::from_secs(600);
/// Plans that include Claude Code.
const PAID: &[&str] = &["pro", "max", "team", "enterprise"];
/// Variables that would make the CLI bill an API account (or another cloud) instead of the user's plan.
const STRIP_ENV: &[&str] = &["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN", "ANTHROPIC_BASE_URL", "CLAUDE_CODE_USE_BEDROCK", "CLAUDE_CODE_USE_VERTEX", "CLAUDE_CODE_USE_FOUNDRY", "CLAUDECODE", "CLAUDE_CODE_ENTRYPOINT"];

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub installed: bool,
    pub path: Option<String>,
    pub version: Option<String>,
    pub logged_in: bool,
    pub auth_method: Option<String>,
    pub plan: Option<String>,
    pub account: Option<String>,
    /// Signed in with a paid Claude plan: KOY may use it.
    pub ok: bool,
    pub message: String,
    pub checked_at: Option<String>,
    /// What to do next, when not ok.
    pub fix: Option<String>,
    #[serde(skip)]
    flags: Vec<String>,
}

static CACHE: Mutex<Option<(Instant, Status)>> = Mutex::new(None);

/// The last check (no I/O). `None` until the first check finishes.
pub fn cached() -> Option<Status> {
    CACHE.lock().unwrap().as_ref().map(|(_, s)| s.clone())
}
pub fn usable() -> bool {
    cached().is_some_and(|s| s.ok)
}

fn find_cli() -> Option<std::path::PathBuf> {
    // KOY_CLAUDE_CLI names the CLI to use, and only that one: a path that isn't a file means there is none (the API
    // tests set it so this computer's own Claude Code never answers them)
    if let Some(p) = std::env::var_os("KOY_CLAUDE_CLI") {
        return Some(std::path::PathBuf::from(p)).filter(|p| p.is_file());
    }
    crate::util::which("claude")
}

fn command(bin: &std::path::Path) -> tokio::process::Command {
    let mut c = tokio::process::Command::new(bin);
    c.env("PATH", crate::util::login_path()).env("DISABLE_AUTOUPDATER", "1").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    for k in STRIP_ENV {
        c.env_remove(k);
    }
    for (k, _) in std::env::vars().filter(|(k, _)| k.starts_with("KOY_")) {
        c.env_remove(k);
    }
    #[cfg(windows)]
    c.creation_flags(0x0800_0000);
    c
}

async fn out(bin: &std::path::Path, args: &[&str], ms: u64) -> Result<(bool, String, String), String> {
    let mut c = command(bin);
    c.args(args);
    let o = tokio::time::timeout(Duration::from_millis(ms), c.output()).await.map_err(|_| format!("claude {} timed out", args.join(" ")))?.map_err(|e| e.to_string())?;
    Ok((o.status.success(), String::from_utf8_lossy(&o.stdout).into_owned(), String::from_utf8_lossy(&o.stderr).into_owned()))
}

/// The first JSON object in a command's output (some versions print a line before it).
fn json_in(s: &str) -> Option<Value> {
    serde_json::from_str::<Value>(s.trim()).ok().filter(Value::is_object).or_else(|| {
        let (a, b) = (s.find('{')?, s.rfind('}')?);
        serde_json::from_str::<Value>(&s[a..=b]).ok()
    })
}
fn field<'a>(j: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    keys.iter().find_map(|k| j.get(*k).filter(|v| !v.is_null()))
}

/// What `claude auth status` says, as (logged in, auth method, plan, account).
pub fn parse_auth(stdout: &str) -> (bool, Option<String>, Option<String>, Option<String>) {
    if let Some(j) = json_in(stdout) {
        let logged = field(&j, &["loggedIn", "logged_in", "authenticated"]).and_then(Value::as_bool).unwrap_or(false);
        let s = |keys: &[&str]| field(&j, keys).and_then(Value::as_str).map(str::to_string);
        let plan = s(&["subscriptionType", "subscription_type", "subscription", "plan"]).map(|p| p.to_lowercase());
        let account = s(&["email", "emailAddress", "account"]).or_else(|| s(&["orgName", "organization"]));
        return (logged, s(&["authMethod", "auth_method", "authType"]), plan, account);
    }
    // Text output: "Logged in as you@x.com (Claude Max)".
    let t = stdout.to_lowercase();
    let logged = t.contains("logged in") && !t.contains("not logged in");
    let plan = PAID.iter().find(|p| crate::re!(r"(?i)claude (pro|max|team|enterprise)").captures(&t).is_some_and(|c| &c[1] == **p)).map(|p| p.to_string());
    let account = crate::re!(r"[\w.+-]+@[\w-]+\.[\w.]+").find(stdout).map(|m| m.as_str().to_string());
    (logged, (t.contains("api key")).then(|| "api-key".into()), plan, account)
}

fn plan_name(p: &str) -> String {
    let mut c = p.chars();
    c.next().map(|f| format!("Claude {}{}", f.to_uppercase(), c.as_str())).unwrap_or_default()
}

/// Find the CLI and check sign-in and plan. Cheap (no model call): `--version`, `--help` and `auth status`.
pub async fn check() -> Status {
    let mut s = Status { checked_at: Some(now_iso()), ..Default::default() };
    let Some(bin) = find_cli() else {
        s.message = "Claude Code is not installed".into();
        s.fix = Some("Install it (https://claude.com/claude-code), sign in with `claude`, then Test again".into());
        return store(s);
    };
    s.installed = true;
    s.path = Some(bin.to_string_lossy().into_owned());
    match out(&bin, &["--version"], 15_000).await {
        Ok((true, v, _)) => s.version = Some(v.trim().trim_end_matches("(Claude Code)").trim().to_string()),
        Ok((false, _, e)) | Err(e) => {
            s.message = format!("Claude Code did not start: {}", take(e.trim(), 200));
            s.fix = Some("Reinstall Claude Code, then Test again".into());
            return store(s);
        }
    }
    if let Ok((_, h, _)) = out(&bin, &["--help"], 15_000).await {
        s.flags = crate::re!(r"--[a-z][a-z-]+").find_iter(&h).map(|m| m.as_str().to_string()).collect();
    }
    let mut auth = out(&bin, &["auth", "status", "--json"], 20_000).await;
    if !matches!(&auth, Ok((true, o, _)) if json_in(o).is_some()) {
        auth = out(&bin, &["auth", "status"], 20_000).await;
    }
    let (o, e) = match auth {
        Ok((_, o, e)) => (o, e),
        Err(e) => (String::new(), e),
    };
    let (logged, method, plan, account) = parse_auth(&format!("{o}\n{e}"));
    s.logged_in = logged;
    s.auth_method = method.clone();
    s.plan = plan.clone();
    s.account = account;
    let api_key = method.as_deref().is_some_and(|m| crate::re!(r"(?i)api|console|key").is_match(m));
    if !logged {
        s.message = "Claude Code is installed but not signed in".into();
        s.fix = Some("Run `claude` in a terminal and sign in with your Claude account (Pro, Max, Team or Enterprise)".into());
    } else if api_key && plan.is_none() {
        s.message = "Claude Code is signed in with an API key (billed per token), not a Claude plan".into();
        s.fix = Some("Run `claude /login` and choose your Claude account — or use the Anthropic provider for API keys".into());
    } else if let Some(p) = plan.as_deref() {
        if PAID.contains(&p) {
            s.ok = true;
            s.message = format!("Signed in{} · {}", s.account.as_deref().map(|a| format!(" as {a}")).unwrap_or_default(), plan_name(p));
        } else {
            s.message = format!("Your Claude account is on the {} plan, which does not include Claude Code", plan_name(p));
            s.fix = Some("Upgrade to Claude Pro or Max at claude.ai/upgrade, then Test again".into());
        }
    } else {
        // Signed in, plan not reported (older CLI): the CLI itself refuses accounts without Claude Code access.
        s.ok = true;
        s.message = format!("Signed in{} · plan not reported by this Claude Code version", s.account.as_deref().map(|a| format!(" as {a}")).unwrap_or_default());
    }
    store(s)
}
fn store(s: Status) -> Status {
    *CACHE.lock().unwrap() = Some((Instant::now(), s.clone()));
    s
}

/// The cached check, refreshed when older than 30 minutes (or `force`).
pub async fn status(force: bool) -> Status {
    if !force {
        if let Some((at, s)) = CACHE.lock().unwrap().clone() {
            if at.elapsed() < STALE {
                return s;
            }
        }
    }
    check().await
}

/// Record the result on the provider (status + error). Ready and not added yet → added automatically (signing in to
/// Claude Code on a paid plan is the user's choice to use it), unless the user removed it before.
pub fn sync_provider(ctx: &Ctx, s: &Status) {
    let (has, removed) = ctx.global.read(|g| (g.providers.iter().any(|p| p.kind_type == PROVIDER), g.claude_code_removed.unwrap_or(false)));
    if s.ok && !has && !removed {
        let req = crate::models::AddProviderRequest { kind_type: PROVIDER.into(), data_transfer_allowed: Some(true), ..Default::default() };
        let _ = crate::models::add_provider(ctx, req, &crate::events::EventMeta::default());
    }
    let changed = ctx.global.write(|g| {
        let Some(p) = g.providers.iter_mut().find(|p| p.kind_type == PROVIDER) else { return None };
        let before = (p.status.clone(), p.last_error.clone());
        p.status = if s.ok { "connected".into() } else { "failed".into() };
        p.last_error = (!s.ok).then(|| format!("{}{}", s.message, s.fix.as_deref().map(|f| format!(" — {f}")).unwrap_or_default()));
        p.checked_at = s.checked_at.clone();
        (before != (p.status.clone(), p.last_error.clone())).then(|| p.id.clone())
    });
    if let Some(id) = changed {
        ctx.bus.emit("provider.updated", json!({ "providerId": id, "claudeCode": s.ok }), &crate::events::EventMeta::default());
    }
}

/// Check at start and every 30 minutes (outside the sandbox), so the provider's state is always current.
pub fn start(ctx: &Ctx) {
    let ctx = ctx.clone();
    tokio::spawn(async move {
        loop {
            let s = check().await;
            sync_provider(&ctx, &s);
            tokio::select! {
                _ = tokio::time::sleep(STALE) => {}
                _ = ctx.shutdown.cancelled() => break,
            }
        }
    });
}

/// GET /claude-code: the check, whether KOY uses it yet, and the models it offers.
pub async fn describe(ctx: &Ctx, force: bool) -> Value {
    let s = status(force).await;
    sync_provider(ctx, &s);
    let added = ctx.global.read(|g| g.providers.iter().any(|p| p.kind_type == PROVIDER));
    json!({ "status": s, "added": added, "models": crate::seed::provider_type(PROVIDER).map(|t| t.models.clone()).unwrap_or_default() })
}

/// While Claude Code is ready, the Orchestrator runs on it: the strongest Claude Code model routing allows (blocked or
/// switched-off ones are skipped). `None` when it isn't ready, none is usable, or the Orchestrator is kept private/local.
pub fn orchestrator_resolution(ctx: &Ctx, profile: &str, trust: Option<&crate::types::WorkspaceTrust>) -> Option<crate::types::ProfileResolution> {
    if profile == "private-local" || !usable() {
        return None;
    }
    ORCHESTRATOR_MODELS.iter().find_map(|m| {
        let t = crate::routing::TaskTraits { role: Some("orchestrator".into()), role_name: Some("Orchestrator".into()), model_id: Some((*m).into()), ..Default::default() };
        let r = crate::models::resolve(ctx, "performance", trust, &t);
        r.model_id.is_some().then(|| crate::types::ProfileResolution { requested: profile.into(), reason: r.reason.clone().map(|x| format!("Claude Code is ready — {x}")), ..r })
    })
}

/// Model id → the CLI's `--model` value (`claude-code:sonnet` → `sonnet`).
pub fn alias(model: &str) -> &str {
    model.strip_prefix("claude-code:").unwrap_or(model)
}

/// One prompt for the CLI from KOY's conversation (the CLI takes a single user message per call).
pub fn prompt_of(input: &CompletionInput, system_flag: bool) -> String {
    let mut p = String::new();
    if !system_flag {
        if let Some(s) = &input.system {
            p.push_str(&format!("<instructions>\n{s}\n</instructions>\n\n"));
        }
    }
    let n = input.messages.len();
    if n > 1 {
        p.push_str("<conversation>\n");
        for m in &input.messages[..n - 1] {
            p.push_str(&format!("<{0}>\n{1}\n</{0}>\n", if m.role == "assistant" { "assistant" } else { "user" }, m.content));
        }
        p.push_str("</conversation>\n\nReply to this last message as the assistant:\n\n");
    }
    p.push_str(input.messages.last().map(|m: &ChatTurn| m.content.as_str()).unwrap_or(""));
    if input.json {
        p.push_str("\n\nReply with exactly one JSON object and nothing else.");
    }
    p
}

fn args_for(s: &Status, model: &str, input: &CompletionInput, stream: bool) -> (Vec<String>, bool) {
    let has = |f: &str| s.flags.is_empty() || s.flags.iter().any(|x| x == f);
    let mut a: Vec<String> = vec!["-p".into(), "--model".into(), alias(model).into(), "--output-format".into(), if stream { "stream-json" } else { "json" }.into()];
    if stream {
        a.push("--verbose".into());
        if has("--include-partial-messages") {
            a.push("--include-partial-messages".into());
        }
    }
    // A batch file (npm's `claude.cmd` on Windows) can't be given a multi-line argument safely — Rust refuses to start it:
    // the instructions go with the prompt on stdin instead.
    let batch = s.path.as_deref().is_some_and(|p| crate::re!(r"(?i)\.(cmd|bat)$").is_match(p));
    let system_flag = input.system.is_some() && has("--system-prompt") && !batch;
    if let (true, Some(sys)) = (system_flag, &input.system) {
        a.extend(["--system-prompt".into(), sys.clone()]);
    }
    if has("--tools") {
        a.extend(["--tools".into(), String::new()]);
    } else {
        a.extend(["--disallowedTools".into(), "Bash Edit Write MultiEdit NotebookEdit WebFetch WebSearch Task Read Glob Grep".into()]);
    }
    if has("--strict-mcp-config") {
        a.push("--strict-mcp-config".into());
    }
    if has("--no-session-persistence") {
        a.push("--no-session-persistence".into());
    }
    a.extend(["--max-turns".into(), "1".into()]);
    (a, system_flag)
}

/// Words people can act on, from the CLI's error text.
fn friendly(msg: &str) -> String {
    let m = msg.trim();
    if crate::re!(r"(?i)usage limit|limit reached|5-hour limit|weekly limit").is_match(m) {
        return format!("Claude Code: your Claude plan's usage limit is reached — {}", take(m, 200));
    }
    if crate::re!(r"(?i)not logged in|please run /login|invalid api key|oauth token|authentication").is_match(m) {
        *CACHE.lock().unwrap() = None; // check again before the next call
        return "Claude Code is not signed in — run `claude` in a terminal and sign in with your Claude account".into();
    }
    format!("Claude Code: {}", take(m, 400))
}

fn result_of(j: &Value) -> Result<Completion, ProviderError> {
    let text = j["result"].as_str().unwrap_or("").to_string();
    if j["is_error"].as_bool() == Some(true) || j["subtype"].as_str().is_some_and(|s| s.starts_with("error")) {
        return Err(ProviderError { message: friendly(if text.is_empty() { j["subtype"].as_str().unwrap_or("error") } else { &text }), status: None, code: None });
    }
    let u = &j["usage"];
    let input = u["input_tokens"].as_u64().unwrap_or(0) + u["cache_read_input_tokens"].as_u64().unwrap_or(0) + u["cache_creation_input_tokens"].as_u64().unwrap_or(0);
    Ok(Completion { text, input_tokens: input, output_tokens: u["output_tokens"].as_u64().unwrap_or(0), images_dropped: false })
}

async fn spawn(model: &str, input: &CompletionInput, stream: bool) -> Result<tokio::process::Child, ProviderError> {
    let s = status(false).await;
    if !s.ok {
        return Err(ProviderError { message: format!("{}{}", s.message, s.fix.map(|f| format!(" — {f}")).unwrap_or_default()), status: None, code: None });
    }
    let bin = s.path.clone().map(std::path::PathBuf::from).ok_or_else(|| ProviderError { message: "Claude Code is not installed".into(), status: None, code: None })?;
    let (args, system_flag) = args_for(&s, model, input, stream);
    // An empty folder: no project files, CLAUDE.md or project settings reach the model.
    let dir = std::env::temp_dir().join("koy-claude-code");
    let _ = std::fs::create_dir_all(&dir);
    let mut c = command(&bin);
    c.args(&args).current_dir(&dir).stdin(Stdio::piped());
    let mut child = c.spawn().map_err(|e| ProviderError { message: format!("Could not start Claude Code: {e}"), status: None, code: None })?;
    let prompt = prompt_of(input, system_flag);
    let mut stdin = child.stdin.take().expect("stdin");
    tokio::spawn(async move {
        let _ = stdin.write_all(prompt.as_bytes()).await;
        let _ = stdin.shutdown().await;
    });
    Ok(child)
}

pub async fn complete(model: &str, input: &CompletionInput) -> Result<Completion, ProviderError> {
    let child = spawn(model, input, false).await?;
    let o = tokio::time::timeout(CALL_TIMEOUT, child.wait_with_output()).await.map_err(|_| ProviderError { message: "Claude Code took longer than 10 minutes".into(), status: None, code: None })?.map_err(|e| ProviderError { message: e.to_string(), status: None, code: None })?;
    let stdout = String::from_utf8_lossy(&o.stdout);
    match json_in(&stdout) {
        Some(j) => result_of(&j),
        None => Err(ProviderError { message: friendly(&format!("{}{}", String::from_utf8_lossy(&o.stderr), stdout)), status: None, code: None }),
    }
}

/// Streams text deltas (`--include-partial-messages`), or whole assistant messages on CLIs without it.
pub async fn stream(model: &str, input: &CompletionInput, on_delta: &mut (dyn FnMut(&str) + Send), cancel: &CancellationToken) -> Result<Completion, ProviderError> {
    let mut child = spawn(model, input, true).await?;
    let mut lines = BufReader::new(child.stdout.take().expect("stdout")).lines();
    let mut err = child.stderr.take().expect("stderr");
    let err_task = tokio::spawn(async move {
        let mut s = String::new();
        let _ = tokio::io::AsyncReadExt::read_to_string(&mut err, &mut s).await;
        s
    });
    let (mut streamed, mut partial) = (String::new(), false);
    let deadline = tokio::time::sleep(CALL_TIMEOUT);
    tokio::pin!(deadline);
    loop {
        let line = tokio::select! {
            l = lines.next_line() => l.map_err(|e| ProviderError { message: e.to_string(), status: None, code: None })?,
            _ = cancel.cancelled() => { let _ = child.kill().await; return Err(ProviderError { message: "aborted".into(), status: None, code: None }); }
            _ = &mut deadline => { let _ = child.kill().await; return Err(ProviderError { message: "Claude Code took longer than 10 minutes".into(), status: None, code: None }); }
        };
        let Some(line) = line else { break };
        let Ok(j) = serde_json::from_str::<Value>(line.trim()) else { continue };
        match j["type"].as_str() {
            Some("stream_event") => {
                let e = &j["event"];
                if e["type"] == "content_block_delta" && e["delta"]["type"] == "text_delta" {
                    let t = e["delta"]["text"].as_str().unwrap_or("");
                    partial = true;
                    streamed.push_str(t);
                    on_delta(t);
                }
            }
            Some("assistant") if !partial => {
                let t: String = j["message"]["content"].as_array().into_iter().flatten().filter(|b| b["type"] == "text").map(|b| b["text"].as_str().unwrap_or("")).collect();
                if !t.is_empty() {
                    streamed.push_str(&t);
                    on_delta(&t);
                }
            }
            Some("result") => {
                let _ = child.wait().await;
                let mut r = result_of(&j)?;
                // What was streamed is what the user saw; the result carries the usage.
                if !streamed.is_empty() {
                    r.text = streamed;
                } else if !r.text.is_empty() {
                    on_delta(&r.text.clone());
                }
                return Ok(r);
            }
            _ => {}
        }
    }
    let _ = child.wait().await;
    let e = err_task.await.unwrap_or_default();
    if !streamed.is_empty() {
        return Ok(Completion { text: streamed, input_tokens: 0, output_tokens: 0, images_dropped: false });
    }
    Err(ProviderError { message: friendly(if e.trim().is_empty() { "the CLI ended without an answer" } else { &e }), status: None, code: None })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_auth_status_json_and_text() {
        let (l, m, p, a) = parse_auth(r#"{"loggedIn":true,"authMethod":"claude.ai","apiProvider":"firstParty","email":"me@x.dev","subscriptionType":"max"}"#);
        assert!(l);
        assert_eq!(m.as_deref(), Some("claude.ai"));
        assert_eq!(p.as_deref(), Some("max"));
        assert_eq!(a.as_deref(), Some("me@x.dev"));
        let (l, _, p, a) = parse_auth("Logged in as me@x.dev (Claude Pro)");
        assert!(l);
        assert_eq!(p.as_deref(), Some("pro"));
        assert_eq!(a.as_deref(), Some("me@x.dev"));
        assert!(!parse_auth(r#"{"loggedIn":false}"#).0);
        assert!(!parse_auth("Not logged in").0);
    }

    #[test]
    fn builds_one_prompt_from_a_conversation() {
        let input = CompletionInput { system: Some("Be brief".into()), messages: vec![ChatTurn::user("hi"), ChatTurn::assistant("hello"), ChatTurn::user("2+2?")], json: true, max_tokens: None };
        let p = prompt_of(&input, false);
        assert!(p.starts_with("<instructions>\nBe brief"));
        assert!(p.contains("<assistant>\nhello\n</assistant>"));
        assert!(p.contains("2+2?"));
        assert!(p.ends_with("Reply with exactly one JSON object and nothing else."));
        assert!(!prompt_of(&input, true).contains("<instructions>"));
        assert_eq!(alias("claude-code:opus"), "opus");
    }

    #[test]
    fn results_and_errors() {
        let ok = result_of(&json!({ "type": "result", "subtype": "success", "is_error": false, "result": "4", "usage": { "input_tokens": 10, "output_tokens": 2 } })).unwrap();
        assert_eq!((ok.text.as_str(), ok.input_tokens, ok.output_tokens), ("4", 10, 2));
        let e = result_of(&json!({ "type": "result", "is_error": true, "result": "Claude AI usage limit reached|1760000000" })).unwrap_err();
        assert!(e.message.contains("usage limit"));
    }
}
