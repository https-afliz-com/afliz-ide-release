//! One unified human-to-KOY conversation with per-project, file-backed session tabs (PRD-05). Free text goes to the
//! Orchestrator (which can read the project and hand work to agents); `/commands` run commands.

use crate::chat_context::{describe_call, project_overview, project_run_command, run_tool, split_at_calls, strip_tool_calls, ToolCallFilter, PASSIVE, TOOL_HELP};
use crate::context::Ctx;
use crate::errors::{conflict, not_found, ApiResult};
use crate::events::EventMeta;
use crate::llm::{ChatTurn, CompletionInput};
use crate::memory::project_key;
use crate::project::Rt;
use crate::types::*;
use crate::util::{now_iso, now_ms, parse_ms, take};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use tokio::sync::mpsc::UnboundedSender;
use tokio_util::sync::CancellationToken;

/// Model ↔ tool rounds per message before it must answer with what it has.
const MAX_TOOL_ROUNDS: usize = 6;

pub enum StreamEvent {
    Delta(String),
    Model(String),
}
#[derive(Clone)]
pub struct ChatStream {
    pub tx: UnboundedSender<StreamEvent>,
    pub cancel: CancellationToken,
}
impl ChatStream {
    fn delta(&self, t: &str) {
        let _ = self.tx.send(StreamEvent::Delta(t.to_string()));
    }
    fn model(&self, m: &str) {
        let _ = self.tx.send(StreamEvent::Model(m.to_string()));
    }
}

pub fn get(rt: &Rt, id: &str) -> ApiResult<ChatSession> {
    rt.store.read(|d| d.sessions.iter().find(|s| s.id == id).cloned()).ok_or_else(|| not_found("Chat session", id))
}
fn with_session<R>(rt: &Rt, id: &str, f: impl FnOnce(&mut ChatSession) -> R) -> Option<R> {
    rt.store.write(|d| d.sessions.iter_mut().find(|s| s.id == id).map(f))
}

/// Open tabs; closing the last one always leaves a fresh blank session (PRD-05).
pub fn open(ctx: &Ctx, rt: &Rt) -> Vec<ChatSession> {
    let open: Vec<ChatSession> = rt.store.read(|d| d.sessions.iter().filter(|s| s.open).cloned().collect());
    if open.is_empty() {
        return vec![create(ctx, rt, None).unwrap()];
    }
    open
}
/// `auto` or an active model id.
fn check_model(ctx: &Ctx, model_id: &str) -> ApiResult<()> {
    if model_id != AUTO_MODEL && !crate::models::get_model(ctx, model_id)?.active {
        return Err(conflict("MODEL_INACTIVE", "That model is not active"));
    }
    Ok(())
}
/// New sessions use the explicit model, else the last one picked, else Auto.
pub fn create(ctx: &Ctx, rt: &Rt, model_id: Option<&str>) -> ApiResult<ChatSession> {
    if let Some(m) = model_id {
        check_model(ctx, m)?;
    }
    let last = crate::settings::get(ctx).selected_model_id;
    let chosen = model_id.map(str::to_string).unwrap_or_else(|| match last {
        Some(l) if l == AUTO_MODEL || crate::models::list_models(ctx).iter().any(|m| m.id == l && m.active) => l,
        _ => AUTO_MODEL.into(),
    });
    let s = rt.store.write(|d| {
        d.seq += 1;
        let n = d.seq;
        let s = ChatSession { id: format!("s-{n}"), project_id: rt.id.clone(), title: "New chat".into(), model_id: Some(chosen), file_path: format!(".koy/chat/session-{n}.md"), created_at: now_iso(), open: true, messages: vec![], ..Default::default() };
        d.sessions.push(s.clone());
        s
    });
    Ok(s)
}
pub fn close(ctx: &Ctx, rt: &Rt, id: &str) -> ApiResult<Vec<ChatSession>> {
    get(rt, id)?;
    rt.store.write(|d| {
        if let Some(s) = d.sessions.iter_mut().find(|s| s.id == id) {
            s.open = false;
        }
        d.sessions.retain(|s| s.id != id || !s.messages.is_empty());
    });
    Ok(open(ctx, rt))
}
/// Switch the model for this conversation from the next message on (no new session).
pub fn set_model(ctx: &Ctx, rt: &Rt, id: &str, model_id: &str) -> ApiResult<ChatSession> {
    get(rt, id)?;
    check_model(ctx, model_id)?;
    with_session(rt, id, |s| s.model_id = Some(model_id.into()));
    crate::settings::patch_internal(ctx, json!({ "selectedModelId": model_id }));
    get(rt, id)
}
pub fn reopen(rt: &Rt, id: &str) -> ApiResult<ChatSession> {
    get(rt, id)?;
    with_session(rt, id, |s| s.open = true);
    get(rt, id)
}

pub fn history(rt: &Rt, q: Option<&str>) -> Vec<Value> {
    let n = q.unwrap_or("").trim().to_lowercase();
    let mut out: Vec<Value> = rt.store.read(|d| {
        d.sessions
            .iter()
            .filter(|s| !s.messages.is_empty())
            .filter(|s| n.is_empty() || s.title.to_lowercase().contains(&n) || s.messages.iter().any(|m| m.text.to_lowercase().contains(&n)))
            .map(|s| json!({ "id": s.id, "title": s.title, "filePath": s.file_path, "savedAt": s.messages.last().unwrap().at, "preview": take(&s.messages[0].text, 90) }))
            .collect()
    });
    out.sort_by(|a, b| b["savedAt"].as_str().cmp(&a["savedAt"].as_str()));
    out
}

fn push(rt: &Rt, sid: &str, role: &str, text: &str, model_id: Option<&str>, actions: Vec<ChatAction>) -> String {
    push_via(rt, sid, role, text, model_id, None, actions)
}
fn push_via(rt: &Rt, sid: &str, role: &str, text: &str, model_id: Option<&str>, via: Option<&str>, actions: Vec<ChatAction>) -> String {
    rt.store.write(|d| {
        d.seq += 1;
        let id = format!("m-{}", d.seq);
        if let Some(s) = d.sessions.iter_mut().find(|s| s.id == sid) {
            let duration_ms = if role == "agent" { reply_ms(&s.messages, now_ms()) } else { None };
            s.messages.push(ChatMessage { id: id.clone(), role: role.into(), text: text.into(), at: now_iso(), model_id: model_id.map(str::to_string), via: via.map(str::to_string), actions: if actions.is_empty() { None } else { Some(actions) }, attachments: None, route: None, duration_ms, unanswered: None, hint: None });
        }
        id
    })
}
/// How long a reply took: from the user's message it answers (the last message, when that is the user's) to `now`.
/// A stopped reply is saved too, so it gets its time as well.
fn reply_ms(messages: &[ChatMessage], now: i64) -> Option<u64> {
    let last = messages.last().filter(|m| m.role == "user")?;
    let at = parse_ms(&last.at)?;
    u64::try_from(now.saturating_sub(at)).ok()
}
fn write_file(rt: &Rt, sid: &str) {
    let Ok(s) = get(rt, sid) else { return };
    let abs = rt.root().join(&s.file_path);
    if let Some(p) = abs.parent() {
        let _ = std::fs::create_dir_all(p);
    }
    let files = |m: &ChatMessage| match m.attachments.as_deref() {
        Some(a) if !a.is_empty() => format!("\n_Attached: {}_\n", a.iter().map(|f| f.name.as_str()).collect::<Vec<_>>().join(", ")),
        _ => String::new(),
    };
    let body: Vec<String> = s.messages.iter().map(|m| format!("**{}**{} · {}\n\n{}\n{}", m.role, m.model_id.as_ref().map(|x| if m.via.is_some() { format!(" (via {} · {x})", crate::router::LABEL) } else { format!(" ({x})") }).unwrap_or_default(), m.at, m.text, files(m))).collect();
    let _ = std::fs::write(abs, format!("# {}\n\nModel: {}\n\n{}", s.title, s.model_id.clone().unwrap_or_else(|| AUTO_MODEL.into()), body.join("\n")));
}

fn scripts(rt: &Rt) -> Vec<String> {
    crate::tools::package_scripts(&rt.root())
}

/// A project command the user confirmed in the dialog (`/run` of a command off the safe list). Runs in the project
/// folder — the deny-list still applies — and the output lands in the conversation.
pub async fn run_confirmed(ctx: &Ctx, rt: &Rt, id: &str, command: &str, meta: &EventMeta, always: bool) -> ApiResult<Value> {
    get(rt, id)?;
    if !crate::connections::is_connected(ctx, crate::connections::shell_key(ctx)) {
        return Err(conflict("SHELL_NOT_CONNECTED", "Connect Terminal / PowerShell in Connections → App connectors to run commands from Chat"));
    }
    push(rt, id, "user", &format!("/run {command}  _(confirmed{})_", if always { ", always allowed in this project" } else { "" }), None, vec![]);
    let r = crate::tools::in_project(ctx, rt, command, "chat", true, &[], meta).await?;
    // "Always allow": this exact command runs without asking next time (deny-list still applies).
    if always {
        rt.store.write(|d| {
            let list = d.allowed_runs.get_or_insert_with(Vec::new);
            if !list.iter().any(|x| x == command) {
                list.push(command.into());
            }
        });
    }
    push(rt, id, "agent", &crate::chat_commands::command_reply(command, &r, &format!("**{}**", rt.name())), None, vec![]);
    write_file(rt, id);
    ctx.bus.emit("chat.updated", json!({ "sessionId": id }), &EventMeta::of_project(&rt.id));
    Ok(json!({ "session": get(rt, id)?, "effects": [{ "type": "refresh", "what": ["git", "files"] }] }))
}

/// Project files referenced with `@path` (only paths that exist inside the project).
pub fn mentions(rt: &Rt, text: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for c in crate::re!(r"(?:^|[\s(])@([\w.\-/]+[\w])").captures_iter(text) {
        let rel = c[1].strip_prefix("./").unwrap_or(&c[1]).to_string();
        if let Ok(abs) = crate::files::resolve(&rt.root(), &rel) {
            if abs.is_file() && !out.contains(&rel) {
                out.push(rel);
            }
        }
    }
    out
}

/// Contents of mentioned files for the model (bounded).
fn file_context(rt: &Rt, files: &[String]) -> String {
    let mut budget: i64 = 24_000;
    let mut parts = vec![];
    for f in files {
        let Ok(body) = crate::files::read(&rt.root(), f) else { continue };
        let take_n = (budget.max(0) as usize).min(10_000);
        let t = take(&body, take_n).to_string();
        budget -= t.chars().count() as i64;
        let truncated = t.chars().count() < body.chars().count();
        parts.push(format!("--- @{f} ---\n{t}{}", if truncated { "\n… (truncated)" } else { "" }));
        if budget <= 0 {
            break;
        }
    }
    if parts.is_empty() { String::new() } else { format!("\n\nFiles the user referenced:\n{}", parts.join("\n\n")) }
}

/// Post into a session from outside a request (e.g. a task created from this chat reached review).
pub fn post_update(ctx: &Ctx, rt: &Rt, session_id: &str, text: &str, actions: Vec<ChatAction>) {
    if get(rt, session_id).is_err() {
        return;
    }
    push(rt, session_id, "agent", text, None, actions);
    write_file(rt, session_id);
    ctx.bus.emit("chat.updated", json!({ "sessionId": session_id }), &EventMeta::of_project(&rt.id));
}

fn suggest(command: &str, label: &str) -> Value {
    json!({ "type": "suggest-command", "command": command, "label": label })
}

/// Send a message. `/command …` runs a command; `@path` mentions project files. With `stream`, model replies arrive
/// token by token; cancelling it stops generation — the partial reply is kept, marked as stopped.
/// "ok", "yes, go ahead", "được", "ok làm đi"… — a short answer that only says yes.
pub fn is_yes(l: &str) -> bool {
    l.chars().count() <= 40
        && crate::re!(r"^(?:(?:ok\w*|yes|yep|yeah|yup|sure|go|ahead|do|it|please|pls|now|let'?s|y|làm|đi|được|rồi|đồng|ý|có|ừ|ừm|vâng|dạ|oke|okie|run|thanks|thank|you|cảm|ơn|nhé|nha)[\s,.!]*)+$").is_match(l)
        && crate::re!(r"\b(ok\w*|yes|yep|yeah|yup|sure|go|do it|run it|y|oke|okie)\b|làm|được|đồng ý|có|ừ|vâng|dạ").is_match(l)
}

/// "no", "cancel", "thôi", "không"… — a short answer that says no.
pub fn is_no(l: &str) -> bool {
    l.chars().count() <= 30 && crate::re!(r"^(?:no|nope|nah|cancel|stop|don'?t|never ?mind|không|thôi|hủy|huỷ|đừng)\b").is_match(l)
}

/// What the Orchestrator's last reply offered, if it is the last message and still has its buttons: every skill it
/// suggested, then its main offer (the plan, the assignment or the command — the first button). Quick answers to its
/// questions aren't commands and aren't run.
pub fn offer_of(actions: &[ChatAction]) -> Vec<String> {
    let cmds: Vec<&str> = actions.iter().map(|a| a.command.trim()).filter(|c| c.starts_with('/')).collect();
    let mut out: Vec<String> = cmds.iter().filter(|c| c.starts_with("/skill ")).map(|c| c.to_string()).collect();
    if let Some(main) = cmds.iter().find(|c| !c.starts_with("/skill ")) {
        out.push(main.to_string());
    }
    out
}
fn offered(rt: &Rt, id: &str) -> Option<Vec<String>> {
    let s = get(rt, id).ok()?;
    let last = s.messages.iter().rev().find(|m| m.role != "system")?;
    if last.role != "agent" {
        return None;
    }
    Some(offer_of(last.actions.as_deref()?)).filter(|o| !o.is_empty())
}

/// `files` are attached to this message (dropped, pasted or picked in the chat): they go to the model with it and are
/// never copied into the project.
#[allow(clippy::too_many_arguments)]
pub async fn send(ctx: &Ctx, rt: &Rt, id: &str, text: &str, meta: &EventMeta, stream: Option<ChatStream>, active_file: Option<String>, open_files: Vec<String>, files: Vec<crate::chat_files::Upload>) -> ApiResult<Value> {
    get(rt, id)?;
    if text.trim().is_empty() && files.is_empty() {
        return Err(crate::errors::validation("text: Too small: expected string to have >=1 characters"));
    }
    if !files.is_empty() && text.trim_start().starts_with('/') {
        return Err(crate::errors::bad_request("FILES_WITH_COMMAND", "Attached files go with a question, not with a /command — send them in a message"));
    }
    // Chat always follows the routing profiles (the Orchestrator's, Manage Agents): no per-chat model any more.
    with_session(rt, id, |s| s.model_id = Some(AUTO_MODEL.into()));
    let trimmed = text.trim().to_string();
    // The Orchestrator offered something (a plan, an assignment, a command, a skill): "OK" runs it, "no" drops it — no
    // clicking, no typing the command again.
    let answer = trimmed.to_lowercase();
    if files.is_empty() && (is_yes(&answer) || is_no(&answer)) {
        if let Some(offer) = offered(rt, id) {
            push(rt, id, "user", text, None, vec![]);
            // the offer's buttons go: it can't run twice
            with_session(rt, id, |s| {
                if let Some(m) = s.messages.iter_mut().rev().find(|m| m.role == "agent" && m.actions.is_some()) {
                    m.actions = None;
                }
            });
            let mut effects = vec![];
            if is_no(&answer) {
                push(rt, id, "agent", "OK — I didn't run anything.", None, vec![]);
            } else {
                for c in offer {
                    ctx.bus.emit("chat.command.received", json!({ "command": c.split_whitespace().next().unwrap_or("").trim_start_matches('/'), "sessionId": id, "via": "ok" }), &meta.project(&rt.id));
                    let r = crate::chat_commands::run_slash(ctx, rt, id, &c, meta, vec![]).await?;
                    push(rt, id, "agent", &r.reply, None, vec![]);
                    effects.extend(r.effects);
                }
            }
            write_file(rt, id);
            return Ok(json!({ "session": get(rt, id)?, "effects": effects }));
        }
    }
    let cmd = crate::re!(r"^/(\w+)\s*([\s\S]*)$").captures(&trimmed).map(|c| (c[1].to_string(), c[2].to_string()));
    let ments = mentions(rt, &trimmed);
    // Habit from before: "@task …" (a command name, not a file) → point at the slash form.
    let legacy = if cmd.is_none() {
        crate::re!(r"^@(\w+)\b\s*([\s\S]*)$").captures(&trimmed).map(|c| (c[1].to_string(), c[2].to_string())).filter(|(n, _)| crate::chat_commands::command_names().contains(&n.to_lowercase()) && !ments.contains(n))
    } else {
        None
    };
    // A message with files is a question about them: it goes to the Orchestrator, never to a command.
    let mut intent = if cmd.is_some() || legacy.is_some() || !files.is_empty() { None } else { crate::intent::detect_intent(&trimmed) };
    // "run the tests" → this project's test command; a phrase that isn't a command goes to the model instead.
    if let Some(i) = intent.clone() {
        if let Some(phrase) = i.command.strip_prefix("/run ") {
            match project_run_command(rt, phrase) {
                Some(resolved) => intent = Some(crate::intent::Intent { command: format!("/run {resolved}"), label: format!("Run {resolved}"), safe: i.safe }),
                None if crate::re!(r"(?i)^(the|a|an|my|all|our)\s|\s(the|and|then|it)\s").is_match(phrase) => intent = None,
                None => {}
            }
            if let Some(i2) = intent.as_mut() {
                i2.safe = crate::tools::is_safe_project_command(i2.command.strip_prefix("/run ").unwrap_or(""), &scripts(rt));
            }
        }
    }
    let is_command = cmd.is_some() || legacy.is_some() || intent.is_some();
    // Commands never need a model; free text needs a usable one.
    if !is_command && crate::models::auto_candidates(ctx).is_empty() {
        return Err(crate::models::no_active_model(ctx));
    }
    let user_msg = push(rt, id, "user", text, None, vec![]);
    if !files.is_empty() {
        let p = crate::chat_files::prepare(files);
        with_session(rt, id, |s| {
            if let Some(m) = s.messages.iter_mut().find(|m| m.id == user_msg) {
                m.attachments = Some(p.meta.clone());
            }
        });
        rt.chat_files.lock().put(&user_msg, p.entry);
    }
    if cmd.is_none() && legacy.is_none() && !trimmed.is_empty() {
        crate::memory::learn_from_chat(ctx, &trimmed);
    }
    if get(rt, id)?.title == "New chat" {
        let names = || get(rt, id).ok().and_then(|s| s.messages.iter().find(|m| m.id == user_msg).and_then(|m| m.attachments.clone())).unwrap_or_default().iter().map(|a| a.name.clone()).collect::<Vec<_>>().join(", ");
        let title = take(&crate::util::squash_ws(if trimmed.is_empty() { names() } else { text.to_string() }.as_str()), 40).to_string();
        with_session(rt, id, |s| s.title = title);
    }
    let mut effects: Vec<Value>;
    if let Some((n, rest)) = &legacy {
        let slash = format!("/{}{}", n.to_lowercase(), if rest.is_empty() { String::new() } else { format!(" {rest}") });
        effects = vec![suggest(&slash, &format!("Run {}", take(&slash, 40)))];
        push(rt, id, "agent", &format!("Commands start with `/` now (`@` mentions a file). Did you mean `{slash}`?"), None, vec![]);
    } else if let Some(i) = intent.as_ref().filter(|i| i.safe) {
        // Plain language that clearly asks for a read-only command: run it.
        let r = crate::chat_commands::run_slash(ctx, rt, id, &i.command, meta, vec![]).await?;
        // `/git ship` is a preview with its own words; the rest say what ran.
        let reply = if i.command.starts_with("/git ship") { r.reply.clone() } else { format!("Ran `{}`:\n{}", i.command, r.reply) };
        push(rt, id, "agent", &reply, None, vec![]);
        effects = r.effects;
    } else if let Some(i) = &intent {
        // Anything that changes state is offered as a one-click suggestion, never run from plain language.
        push(rt, id, "agent", &format!("I can do that with `{}` — run it?", i.command), None, vec![]);
        effects = vec![suggest(&i.command, &i.label)];
    } else if let Some((name, rest)) = &cmd {
        ctx.bus.emit("chat.command.received", json!({ "command": name, "sessionId": id }), &meta.project(&rt.id));
        let r = crate::chat_commands::handle_command(ctx, rt, id, &name.to_lowercase(), rest.trim(), meta, ments.clone()).await?;
        push(rt, id, "agent", &r.reply, None, vec![]);
        effects = r.effects;
    } else {
        effects = answer_message(ctx, rt, id, &user_msg, &ments, active_file.as_deref(), &open_files, meta, stream).await?;
    }
    // Afliz AI Router refused it (an allowance used up): it stays as "Not answered yet", with nothing added to it.
    if is_unanswered(rt, id, &user_msg) {
        write_file(rt, id);
        return Ok(json!({ "session": get(rt, id)?, "effects": effects }));
    }
    // Planning something big on local models only: a one-time tip with a button to add a cloud key.
    let asked = match &cmd {
        Some((n, rest)) => {
            if n.to_lowercase() == "task" && !crate::re!(r"(?i)^(list|diff|apply|reject|edit|remove|compose|plan)\b").is_match(rest) {
                rest.clone()
            } else {
                String::new()
            }
        }
        None if intent.is_some() || legacy.is_some() => String::new(),
        None => trimmed.clone(),
    };
    if !asked.is_empty() && !rt.tipped.lock().contains(id) {
        // KOY AI Router with a usable model runs the work: no "only local models are set up" tip.
        let has_cloud = crate::models::auto_candidates(ctx).iter().any(|m| m.kind == "cloud") || crate::router::applies(ctx, &crate::router::Scope::general());
        if let Some((tip, actions)) = crate::tips::complex_build_tip(&asked, has_cloud) {
            rt.tipped.lock().insert(id.into());
            with_session(rt, id, |s| {
                if let Some(m) = s.messages.last_mut() {
                    m.text = format!("{}\n\n{tip}", m.text);
                }
            });
            effects.extend(actions.iter().map(|a| suggest(&a.command, &a.label)));
        }
    }
    keep_actions(rt, id, &effects);
    write_file(rt, id);
    Ok(json!({ "session": get(rt, id)?, "effects": effects }))
}

/// One-click follow-ups are stored on the reply, so they survive reloads.
fn keep_actions(rt: &Rt, id: &str, effects: &[Value]) {
    let actions: Vec<ChatAction> = effects
        .iter()
        .filter(|e| e["type"] == "suggest-command")
        .map(|e| ChatAction { command: crate::util::js_str(&e["command"]), label: crate::util::js_str(&e["label"]) })
        .collect();
    if !actions.is_empty() {
        with_session(rt, id, |s| {
            if let Some(m) = s.messages.last_mut() {
                m.actions = Some(actions);
            }
        });
    }
}

fn is_unanswered(rt: &Rt, id: &str, message_id: &str) -> bool {
    get(rt, id).is_ok_and(|s| s.messages.iter().any(|m| m.id == message_id && m.unanswered.is_some()))
}

/// The model's answer to the user message `user_msg` (the conversation's last): saved as the reply, or — when Afliz AI
/// Router refused it because an allowance is used up — the message is marked as not answered yet, and what was already
/// said (tools it had looked at) is kept as the reply so far.
#[allow(clippy::too_many_arguments)]
async fn answer_message(ctx: &Ctx, rt: &Rt, id: &str, user_msg: &str, ments: &[String], active_file: Option<&str>, open_files: &[String], meta: &EventMeta, stream: Option<ChatStream>) -> ApiResult<Vec<Value>> {
    let (text, model_id, eff, via, route, images_dropped, refused, hint) = Box::pin(converse(ctx, rt, id, ments, active_file, open_files, meta, stream)).await?;
    if let Some(r) = refused {
        if !text.trim().is_empty() {
            push_via(rt, id, "agent", &text, model_id.as_deref(), via, vec![]);
        }
        let kind = r.kind.clone();
        with_session(rt, id, |s| {
            if let Some(m) = s.messages.iter_mut().find(|m| m.id == user_msg) {
                m.unanswered = Some(r);
            }
        });
        ctx.bus.emit("chat.unanswered", json!({ "sessionId": id, "messageId": user_msg, "kind": kind }), &meta.project(&rt.id));
        return Ok(vec![]);
    }
    push_via(rt, id, "agent", &text, model_id.as_deref(), via, vec![]);
    if hint.is_some() {
        // KOY AI Router picked the model: why, in one line under the reply
        with_session(rt, id, |s| {
            if let Some(m) = s.messages.last_mut() {
                m.hint = hint;
            }
        });
    }
    if route.is_some() {
        // Afliz AI Router (auto) answered: the model line says which model it chose
        with_session(rt, id, |s| {
            if let Some(m) = s.messages.last_mut() {
                m.route = route;
            }
        });
    }
    // The model that answered couldn't see this message's images: the chat says so under the message.
    if images_dropped {
        with_session(rt, id, |s| {
            for m in s.messages.iter_mut().filter(|m| m.id == user_msg) {
                for a in m.attachments.iter_mut().flatten().filter(|a| a.kind == "image" && a.note.is_none()) {
                    a.note = Some("not-seen".into());
                }
            }
        });
    }
    Ok(eff)
}

/// "Try again": a message Afliz AI Router didn't answer goes to the model again, in the same conversation. It moves to
/// the end (as the question now being answered, with its files) and is answered as if just sent.
#[allow(clippy::too_many_arguments)]
pub async fn retry(ctx: &Ctx, rt: &Rt, id: &str, message_id: &str, meta: &EventMeta, stream: Option<ChatStream>, active_file: Option<String>, open_files: Vec<String>) -> ApiResult<Value> {
    let s = get(rt, id)?;
    let Some(m) = s.messages.iter().find(|m| m.id == message_id && m.role == "user").cloned() else {
        return Err(crate::errors::not_found("Message", message_id));
    };
    if m.unanswered.is_none() {
        return Err(crate::errors::conflict("ALREADY_ANSWERED", "This message was already answered"));
    }
    if crate::models::auto_candidates(ctx).is_empty() {
        return Err(crate::models::no_active_model(ctx));
    }
    with_session(rt, id, |s| {
        if let Some(i) = s.messages.iter().position(|x| x.id == message_id) {
            let mut x = s.messages.remove(i);
            x.unanswered = None;
            x.at = now_iso();
            s.messages.push(x);
        }
    });
    let ments = mentions(rt, m.text.trim());
    let effects = answer_message(ctx, rt, id, message_id, &ments, active_file.as_deref(), &open_files, meta, stream).await?;
    keep_actions(rt, id, &effects);
    write_file(rt, id);
    Ok(json!({ "session": get(rt, id)?, "effects": effects }))
}

/// Free text → the model, which sees a snapshot of the open project and may read, list and search files and run
/// read-only commands (`[[tool …]]` lines) before answering. Tool calls never reach the user's screen.
#[allow(clippy::too_many_arguments)]
#[allow(clippy::type_complexity)]
async fn converse(ctx: &Ctx, rt: &Rt, sid: &str, ments: &[String], active_file: Option<&str>, open_files: &[String], meta: &EventMeta, stream: Option<ChatStream>) -> ApiResult<(String, Option<String>, Vec<Value>, Option<&'static str>, Option<crate::afliz_auto::Route>, bool, Option<crate::account::RouterRefusal>, Option<String>)> {
    let started_at = now_iso();
    let s = get(rt, sid)?;
    // Last turns as a real conversation; system/command lines stay out. Providers need it to start with a user turn.
    let mut turns: Vec<ChatTurn> = with_files(rt, &s.messages[s.messages.len().saturating_sub(21)..]);
    while turns.first().is_some_and(|t| t.role != "user") {
        turns.remove(0);
    }
    let mut images_dropped = false;
    let overview = project_overview(ctx, rt, active_file, open_files).await;
    // Requirements skill: a request that is too vague to build gets a nudge to ask first.
    let asked_text = s.messages.iter().rev().find(|x| x.role == "user").map(|m| m.text.clone()).unwrap_or_default();
    let empty_project = !crate::files::tree(&rt.root(), ".", 1).unwrap_or_default().iter().any(|n| (n.kind == "file" && crate::re!(r"\.(m?[jt]sx?|py|go|rs)$").is_match(&n.name)) || n.name == "src");
    let cl = crate::requirements::clarity(&asked_text, empty_project);
    // The user is answering the Orchestrator's questions: don't nudge for more — after two rounds, decide and assign.
    const ASKED: &str = "**Before I hand this out:**";
    let mut rounds = 0;
    for x in s.messages.iter().filter(|x| x.role == "agent").rev() {
        if x.text.contains(ASKED) {
            rounds += 1;
        } else {
            break;
        }
    }
    let clear_hint = if rounds >= 2 {
        format!("\nNOTE: you have already asked the user {rounds} rounds of questions. Do not ask again: choose sensible defaults for anything still open, state them in one line, and write the [[assign]] line(s) now.")
    } else if rounds > 0 {
        "\nNOTE: the user just answered your questions. Ask again only if something essential is still unknown; otherwise state any defaults you chose and write the [[assign]] line(s) now.".to_string()
    } else if cl.clear {
        String::new()
    } else {
        format!(
            "\nNOTE: the user's last request is missing {} — ask about it with [[ask]] (for example: {}) before assigning work.",
            cl.missing.join(", "),
            cl.questions.iter().map(|q| format!("\"{}\"", q.question)).collect::<Vec<_>>().join("; ")
        )
    };
    let roster = crate::agents::roster(ctx, Some(rt));
    let team = roster
        .iter()
        .filter(|a| a.key != "orchestrator")
        .map(|a| format!("- {}: {} — {}{}", a.key, a.name, take(a.role.split(". ").next().unwrap_or(""), 120), if a.read_only { " (read-only)" } else { "" }))
        .collect::<Vec<_>>()
        .join("\n");
    let memory = crate::memory::context_for(ctx, &project_key(&rt.root_str()), None, "").join("\n");
    let has = |k: &str| roster.iter().any(|a| a.key == k);
    // Who does what (docs/AGENTS.md): a model left to guess gives a bug report to Implement and a fix to Quality.
    let duties = [
        format!("- What to build, user stories, requirements: {} (writes docs/PRD.md and docs/TRD.md only).", if has("ba") { "ba for the user stories, then explore for the technical requirements" } else { "explore" }),
        format!("- New code and its unit tests: {}.", ["frontend", "backend", "database"].iter().filter(|k| has(k)).map(|k| k.to_string()).chain(std::iter::once("implement".to_string())).collect::<Vec<_>>().join(" / ")),
        "- System and integration tests, checking that it all works: quality — AFTER the code; it writes tests only, never product code.".to_string(),
        "- A reported bug, an error, a failing check or test: troubleshoot — never implement or quality. After quality in a plan, it also fixes what quality found.".to_string(),
        format!(
            "- A security review: {}.",
            if has("cybersecurity") { "cybersecurity (read-only: it reads the code and runs none of it; confirmed findings come with their fix — put troubleshoot after it when the user wants them fixed)" } else { "quality (read-only, findings)" }
        ),
        "- A full security audit of the whole project, with reports and a coverage ledger: never an [[assign]] — offer [[suggest /audit]] (quick) or [[suggest /audit standard]]; it shows the cost and asks the user first.".to_string(),
        "- CI/CD, release, deployment, configuration, and the text for a pull request: aiops (read-only) — last. AIOps only writes the text; it creates nothing.".to_string(),
        "- Committing, pushing or opening a pull request yourself, when the user asks: never an agent. Offer [[suggest /git ship --commit]] (commit, then open the pull request), [[suggest /git ship]] (the pull request alone), [[suggest /git ship --commit --no-pr]] (commit only) or [[suggest /git ship --push]] (push only): it shows the user what it will do first.".to_string(),
        "A plan goes in that order: specify → build → test → fix → review → ship. Leave out the steps the request doesn't need.".to_string(),
    ]
    .join("\n");
    let system = format!(
        "You are the Orchestrator of KOY IDE 2: the agent the user talks to. The user has the project below open — you can see it: use the overview, and read files with tools before answering anything about their contents. Answer questions yourself. When the user wants work done (research, a plan, code changes, tests, a review), hand it to the right agent with an [[assign <agent> <goal>]] line — the user approves it with one click — and say who does what. For work with several steps, write one [[assign]] line per step, in order (e.g. explore, then implement, then quality): KOY offers them as a plan that runs step by step, and every agent also gets the user's full message. Each goal must be specific — name the files, functions and behaviour to build (never just \"make the tests pass\"). Your team is fixed: never create, add or enable agents — when the user wants an agent to work differently, teach the one they have a skill with [[suggest /skill <agent> …]]. When you offer work, end by asking the user to reply OK: their OK runs what you offered, so never ask them to type or copy a command. Follow the user's instructions; answer concisely, with Markdown code blocks for code.\n\n{}{clear_hint}{memory}\n\nYOUR AGENTS\n{team}\n\nWHO DOES WHAT\n{duties}\n\n{TOOL_HELP}\n\nOPEN PROJECT\n{overview}{}",
        crate::requirements::REQUIREMENTS_SKILL,
        file_context(rt, ments)
    );
    let m = meta.project(&rt.id);
    let (scope, routed) = chat_scope(ctx, rt, &asked_text);
    // Chats use the Orchestrator's routing profile (Manage Agents): Performance / Reliable pick that model.
    let mut model_id: Option<String> = None;
    if !routed {
        model_id = manual_model(ctx, rt);
    }
    // The whole conversation since the running summary. Once it reaches 60 % of a context window, the older turns are
    // folded into the summary. KOY AI Router: the smallest window in the pool, written by the cheapest model (local
    // first). "Choose models myself": the window of the model this chat uses, written by that same model.
    let mut summary = s.summary.clone();
    {
        let start = s.summarized.min(s.messages.len());
        // each user turn with the files attached to it
        let mut kept: Vec<(usize, ChatTurn)> = with_files_at(rt, &s.messages[start..])
            .into_iter()
            .map(|(i, t)| (start + i, if t.role == "user" || !routed { t } else { ChatTurn::assistant(crate::router::strip_provider_specific(&t.content)) }))
            .collect();
        let all: Vec<ChatTurn> = kept.iter().map(|x| x.1.clone()).collect();
        let window = if routed { crate::router::smallest_window(&crate::router::pool(ctx, &scope)) } else { crate::router::window_of(ctx, model_id.as_deref()) };
        if crate::router::history_tokens(&all) as f64 >= crate::router::SUMMARY_AT * window as f64 && kept.len() > crate::router::KEEP_TURNS {
            let mut fold = kept.len() - crate::router::KEEP_TURNS;
            while fold < kept.len() && kept[fold].1.role != "user" {
                fold += 1;
            }
            if fold < kept.len() {
                let older: Vec<ChatTurn> = kept[..fold].iter().map(|x| x.1.clone()).collect();
                let folded = if routed {
                    crate::router::summarize(ctx, &scope, summary.as_deref(), &older, &m).await
                } else {
                    crate::router::summarize_on(ctx, model_id.as_deref(), summary.as_deref(), &older, &m).await
                };
                let upto = kept[fold].0;
                summary = Some(folded.clone());
                with_session(rt, sid, |x| {
                    x.summary = Some(folded);
                    x.summarized = upto;
                });
                kept.drain(..fold);
            }
        }
        turns = kept.into_iter().map(|x| x.1).collect();
        while turns.first().is_some_and(|t| t.role != "user") {
            turns.remove(0);
        }
    }
    let system = match &summary {
        Some(sm) if !sm.is_empty() => format!("{system}\n\nEARLIER IN THIS CONVERSATION (summary)\n{sm}"),
        _ => system,
    };
    // The model this conversation is on (kept while it is still the best fit and under its limits).
    let mut current: Option<String> = s.messages.iter().rev().find(|x| x.role == "agent" && x.via.as_deref() == Some(crate::router::ROUTER)).and_then(|x| x.model_id.clone());
    let mut work = crate::router::Work { files: ments.to_vec(), ..Default::default() };
    // Images attached and the Orchestrator's model can't see them: this message goes to one that can, if there is one.
    if let Some(mid) = model_id.clone() {
        if turns.iter().any(|t| !t.images.is_empty()) && crate::models::sees_images(ctx, &mid) == Some(false) {
            if let Some(c) = crate::models::auto_candidates(ctx).into_iter().find(|c| crate::models::sees_images(ctx, &c.id) == Some(true)) {
                model_id = Some(c.id);
            }
        }
    }
    let mut prose: Vec<String> = vec![];
    let mut looked: Vec<String> = vec![];
    let mut suggestions: Vec<(String, String)> = vec![];
    // The message being answered: assigned agents get its full text as their spec (`--from`).
    let from = s.messages.iter().rev().find(|x| x.role == "user").map(|x| x.id.clone());
    let mut steps: Vec<(String, String)> = vec![];
    let mut questions: Vec<String> = vec![];
    let partial = parking_lot::Mutex::new(String::new());
    let find_agent = |k: &str| crate::agents::find(ctx, Some(rt), k);
    // Afliz AI Router (auto)'s choice for the last round, and what it is told when KOY AI Router isn't choosing.
    let mut route: Option<crate::afliz_auto::Route> = None;
    // Why KOY AI Router picked the model of the last round (router::hint).
    let mut hint: Option<String> = None;
    let hints = || Some(crate::afliz_auto::Hints::of(&scope, None));
    // Afliz AI Router refused a round because an allowance is used up: the message isn't answered (yet).
    let mut refused: Option<crate::account::RouterRefusal> = None;
    for round in 0..MAX_TOOL_ROUNDS {
        let last = round == MAX_TOOL_ROUNDS - 1;
        let input = CompletionInput {
            system: Some(if last { format!("{system}\n\nYou have used all your tool calls: answer now with what you have, without tool calls.") } else { system.clone() }),
            messages: turns.clone(),
            ..Default::default()
        };
        let text: String;
        if let Some(st) = &stream {
            // A model that has asked for tools must stop and wait. Small models often keep going and invent the results,
            // so once a tool call is followed by more prose, that prose is hidden and generation is stopped.
            let round_cancel = st.cancel.child_token();
            let waiting = AtomicBool::new(false);
            let cut = AtomicBool::new(false);
            let mut raw = String::new();
            let mut filter = ToolCallFilter::new();
            let emit = |x: &str| {
                if waiting.load(Relaxed) {
                    if !x.trim().is_empty() && !cut.swap(true, Relaxed) {
                        round_cancel.cancel();
                    }
                    return;
                }
                partial.lock().push_str(x);
                st.delta(x);
            };
            let on_call = |call: &str| {
                if !crate::re!(r"^\[\[(suggest|assign|change|ask)\b").is_match(call) {
                    waiting.store(true, Relaxed);
                }
            };
            let r = {
                let mut on_delta = |t: &str| {
                    raw.push_str(t);
                    if cut.load(Relaxed) {
                        return;
                    }
                    filter.push(t, &mut |x| emit(x), &mut |c| on_call(c));
                };
                if routed {
                    work.plan = steps.iter().map(|(k, g)| format!("{k}: {g}")).collect();
                    let req = crate::router::Request { handoff: Some(crate::router::handoff_input(input.system.as_deref(), None, &turns, &work, crate::router::KEEP_TURNS, false, false, None)), full: input.clone(), current: current.clone(), max_wait_ms: 20_000 };
                    let mut on_model = |mid: &str| st.model(mid);
                    crate::router::stream(ctx, &scope, &req, &mut on_delta, &mut on_model, &round_cancel, &m).await.map(|r| {
                        hint = Some(r.hint);
                        (r.completion.text, Some(r.model_id), r.route, r.completion.images_dropped)
                    })
                } else {
                match &model_id {
                    None => {
                        let mut on_model = |mid: &str| st.model(mid);
                        let (r, rt) = crate::afliz_auto::with_hints(hints(), crate::models::stream_auto(ctx, &input, &mut on_delta, &mut on_model, &round_cancel, &m)).await;
                        r.map(|r| (r.text, Some(r.model_id), rt, r.images_dropped))
                    }
                    Some(mid) => {
                        if round == 0 {
                            st.model(mid);
                        }
                        let (r, rt) = crate::afliz_auto::with_hints(hints(), crate::models::stream(ctx, mid, &input, &mut on_delta, &round_cancel, &m)).await;
                        r.map(|r| (r.text, None, rt, r.images_dropped))
                    }
                }
                }
            };
            match r {
                Ok((t, mid, rt, dropped)) => {
                    route = rt;
                    if let Some(mid) = mid {
                        current = Some(mid.clone());
                        model_id = Some(mid);
                    }
                    images_dropped |= dropped;
                    text = if cut.load(Relaxed) { raw.clone() } else { t };
                    filter.flush(&mut |x| emit(x), &mut |_| {});
                }
                Err(e) => {
                    if !cut.load(Relaxed) || st.cancel.is_cancelled() {
                        filter.flush(&mut |x| emit(x), &mut |_| {});
                        if st.cancel.is_cancelled() {
                            let mut all = prose.clone();
                            all.push(partial.lock().clone());
                            return Ok((format!("{} _(stopped)_", strip_tool_calls(&all.join("\n\n"))).trim().to_string(), model_id, vec![], routed.then_some(crate::router::ROUTER), route, images_dropped, None, hint));
                        }
                        if let crate::models::CallError::Http(h) = &e {
                            if h.code == "NO_ACTIVE_MODEL" || h.code == crate::privacy::CODE {
                                return Err(h.clone());
                            }
                        }
                        if let Some(r) = crate::account::router_refusal(&e.message()) {
                            refused = Some(r);
                            break;
                        }
                        prose.push(format!("[{}]", e.message()));
                        break;
                    }
                    text = raw.clone(); // we stopped it: the tool calls are complete
                }
            }
        } else {
            let r = if routed {
                work.plan = steps.iter().map(|(k, g)| format!("{k}: {g}")).collect();
                let req = crate::router::Request { handoff: Some(crate::router::handoff_input(input.system.as_deref(), None, &turns, &work, crate::router::KEEP_TURNS, false, false, None)), full: input.clone(), current: current.clone(), max_wait_ms: 20_000 };
                match crate::router::complete_chat(ctx, &scope, &req, &m).await {
                    Ok(r) => {
                        route = r.route;
                        hint = Some(r.hint);
                        crate::models::LlmResult { model_id: r.model_id, stub: ctx.cfg.stub_llm, text: r.completion.text, images_dropped: r.completion.images_dropped }
                    }
                    Err(crate::models::CallError::Provider(msg)) => crate::models::LlmResult { model_id: current.clone().unwrap_or_default(), stub: true, text: format!("[{msg}]"), images_dropped: false },
                    Err(e) => return Err(e.into()),
                }
            } else {
                let (r, rt) = crate::afliz_auto::with_hints(hints(), async {
                    match &model_id {
                        None => crate::models::complete_auto(ctx, &input, &m).await,
                        Some(mid) => crate::models::complete(ctx, mid, &input, &m).await,
                    }
                })
                .await;
                route = rt;
                r?
            };
            // a failed call comes back as "[its error]"
            if r.text.starts_with('[') {
                if let Some(x) = crate::account::router_refusal(&r.text) {
                    refused = Some(x);
                    break;
                }
            }
            text = r.text;
            images_dropped |= r.images_dropped;
            if !r.model_id.is_empty() {
                current = Some(r.model_id.clone());
                model_id = Some(r.model_id);
            }
        }
        let (said, calls) = split_at_calls(&text);
        if !said.is_empty() {
            prose.push(said.clone());
        }
        for c in calls.iter().filter(|c| c.tool == "suggest" && c.arg.starts_with('/')) {
            if !suggestions.iter().any(|x| x.0 == c.arg) {
                suggestions.push((c.arg.clone(), format!("Run {}", take(&c.arg, 40))));
            }
        }
        // [[assign implement add input validation]] → a one-click "Assign to Implement" button (/task --agent …).
        for c in calls.iter().filter(|c| c.tool == "assign") {
            let mut parts = c.arg.split_whitespace();
            let Some(key) = parts.next() else { continue };
            let goal = parts.collect::<Vec<_>>().join(" ");
            let Some(agent) = find_agent(key) else { continue };
            if agent.key == "orchestrator" || goal.chars().count() < 3 {
                continue;
            }
            if !steps.iter().any(|x| x.0 == agent.key && x.1 == goal) {
                steps.push((agent.key.clone(), goal.replace("||", "|")));
            }
            let command = format!("/task --agent {}{} {goal}", agent.key, from.as_ref().map(|f| format!(" --from {f}")).unwrap_or_default());
            if !suggestions.iter().any(|x| x.0 == command) {
                suggestions.push((command, format!("Assign to {}: {}", agent.name, take(&goal, 40))));
            }
        }
        // [[change src/a.ts what]] → "Change src/a.ts" (/task change …): Implement edits that one file.
        for c in calls.iter().filter(|c| c.tool == "change") {
            let mut parts = c.arg.split_whitespace();
            let Some(file) = parts.next() else { continue };
            let what = parts.collect::<Vec<_>>().join(" ");
            if what.chars().count() < 3 {
                continue;
            }
            let command = format!("/task change {file} {what}");
            if !suggestions.iter().any(|x| x.0 == command) {
                suggestions.push((command, format!("Change {}", take(file, 40))));
            }
        }
        // [[ask question | answer 1 | answer 2]] → the question in the reply, quick answers as buttons.
        for c in calls.iter().filter(|c| c.tool == "ask") {
            let parts: Vec<String> = c.arg.split('|').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect();
            let Some(q) = parts.first() else { continue };
            questions.push(q.clone());
            for o in parts.iter().skip(1).take(3) {
                if !suggestions.iter().any(|x| &x.0 == o) {
                    suggestions.push((o.clone(), take(o, 60).to_string()));
                }
            }
        }
        let tools: Vec<_> = calls.iter().filter(|c| !PASSIVE.contains(&c.tool.as_str())).take(6).cloned().collect();
        if tools.is_empty() || last {
            break;
        }
        // Run the calls, show progress, and hand the results back as the next user turn.
        let mut results = vec![];
        for c in &tools {
            let note = describe_call(c);
            if let Some(st) = &stream {
                let mut p = partial.lock();
                let t = format!("{}_{}…_\n\n", if !p.is_empty() && !p.ends_with('\n') { "\n\n" } else { "" }, crate::util::capitalize(&note));
                p.push_str(&t);
                drop(p);
                st.delta(&t);
            }
            if !looked.contains(&note) {
                looked.push(note);
            }
            let out = run_tool(ctx, rt, c, sid).await;
            work.notes.push(format!("{}: {}", describe_call(c), take(out.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim(), 160)));
            if let Some(p) = c.arg.split_whitespace().next().filter(|p| p.contains('/') || p.contains('.')) {
                if !work.files.iter().any(|f| f == p) {
                    work.files.push(p.to_string());
                }
            }
            results.push(format!("{}\n{}", c.raw, out));
        }
        ctx.bus.emit("chat.toolsUsed", json!({ "sessionId": sid, "calls": tools.iter().map(|c| c.raw.clone()).collect::<Vec<_>>() }), &m);
        let mut assistant = vec![];
        if !said.is_empty() {
            assistant.push(said.clone());
        }
        assistant.extend(tools.iter().map(|c| c.raw.clone()));
        turns.push(ChatTurn::assistant(assistant.join("\n")));
        turns.push(ChatTurn::user(format!("TOOL RESULTS (not written by the user)\n\n{}\n\nContinue: more tool calls if you need them, otherwise answer the user.", results.join("\n\n---\n\n"))));
    }
    if let Some(r) = refused {
        // what it looked at and said before the refusal stays as the reply so far
        let said = prose.join("\n\n").trim().to_string();
        let text = if looked.is_empty() || said.is_empty() { said } else { format!("_Looked at: {}_\n\n{said}", looked.join(" · ")) };
        return Ok((text, model_id, vec![], routed.then_some(crate::router::ROUTER), route, images_dropped, Some(r), hint));
    }
    // The model wrote its plan as prose ("1. **implement** — write src/a.js …") without [[assign]] lines.
    if steps.is_empty() && questions.is_empty() {
        for line in prose.join("\n").split('\n') {
            if let Some(c) = crate::re!(r"^\s*\d+[.)]\s+\*\*([\w-]+)\*\*\s*[—–:-]+\s*(.{3,})$").captures(line) {
                if let Some(agent) = find_agent(&c[1].to_lowercase()).filter(|a| a.key != "orchestrator") {
                    steps.push((agent.key, c[2].replace("**", "").replace("||", "|").trim().to_string()));
                }
            }
        }
    }
    // Numbered requirements the model didn't turn into steps: KOY offers one task per requirement itself.
    let builds = crate::re!(r"(?i)\b(add|build|create|make|write|implement|fix|apply|remove|change|update|refactor|improve|rename|move|support|handle|close|run)\b").is_match(&asked_text);
    let listed = if questions.is_empty() && builds { crate::requirements::split_requirements(&asked_text) } else { None };
    let mut order = String::new();
    if let Some(l) = &listed {
        if steps.len() == l.items.len() && steps.len() >= 2 {
            let ord = crate::requirements::order_requirements(&l.items);
            if ord.changed {
                steps = ord.order.iter().map(|i| steps[*i].clone()).collect();
                order = format!(", best order {}", ord.order.iter().map(|i| (i + 1).to_string()).collect::<Vec<_>>().join(" → "));
            }
        }
    }
    if steps.len() < 2 {
        if let Some(reqs) = &listed {
            let ord = crate::requirements::order_requirements(&reqs.items);
            if ord.changed {
                order = format!(", best order {}", ord.order.iter().map(|i| (i + 1).to_string()).collect::<Vec<_>>().join(" → "));
            }
            for it in &ord.items {
                let goal = format!("{}{it}", if reqs.preamble.is_empty() { String::new() } else { format!("{} — ", reqs.preamble) }).replace("||", "|");
                steps.push((crate::intent::parse_task_description(it).role, goal));
            }
        }
    }
    let name_of = |k: &str| find_agent(k).map(|a| a.name).unwrap_or_else(|| k.to_string());
    // Models ignore WHO DOES WHAT (a bug fix to Backend, unit tests to Quality): KOY corrects the plan itself, and the
    // "Assign to …" buttons with it.
    if !steps.is_empty() {
        steps = crate::intent::correct_plan(steps, if questions.is_empty() { &asked_text } else { "" }, has);
        let pre = from.as_ref().map(|f| format!(" --from {f}")).unwrap_or_default();
        for (c, l) in suggestions.iter_mut() {
            let Some(rest) = c.strip_prefix("/task --agent ") else { continue };
            let Some((k, g)) = rest.split_once(' ').map(|(k, g)| (k.to_string(), g.strip_prefix(pre.trim_start()).map(str::trim_start).unwrap_or(g).to_string())) else { continue };
            if let Some(s) = steps.iter().find(|s| s.1 == g.replace("||", "|") && s.0 != k) {
                *l = format!("Assign to {}: {}", name_of(&s.0), take(&g, 40));
                *c = format!("/task --agent {}{pre} {g}", s.0);
            }
        }
    }
    // Two or more steps: one "Run plan" button chains them (each starts when the one before is done).
    if steps.len() >= 2 {
        let command = format!("/task plan{} {}", from.as_ref().map(|f| format!(" --from {f}")).unwrap_or_default(), steps.iter().map(|(k, g)| format!("{k}: {g}")).collect::<Vec<_>>().join(" || "));
        let label = if !order.is_empty() {
            format!("Run plan ({} requirements{order})", steps.len())
        } else {
            format!("Run plan ({} steps: {})", steps.len(), steps.iter().map(|(k, _)| name_of(k)).collect::<Vec<_>>().join(" → "))
        };
        suggestions.insert(0, (command, label));
    }
    // One step and no button for it yet ("Run plan" needs two): offer "Assign to <agent>".
    if steps.len() == 1 && !suggestions.iter().any(|x| x.0.starts_with("/task")) {
        let (k, g) = &steps[0];
        suggestions.insert(0, (format!("/task --agent {k}{} {g}", from.as_ref().map(|f| format!(" --from {f}")).unwrap_or_default()), format!("Assign to {}: {}", name_of(k), take(g, 40))));
    }
    if !questions.is_empty() {
        prose.push(format!("{ASKED}\n{}", questions.iter().enumerate().map(|(i, q)| format!("{}. {q}", i + 1)).collect::<Vec<_>>().join("\n")));
    }
    let answer = prose.join("\n\n").trim().to_string();
    let answer = if answer.is_empty() { if suggestions.is_empty() { "(no answer)".to_string() } else { "Here is what I would run:".to_string() } } else { answer };
    let text = if looked.is_empty() { answer.clone() } else { format!("_Looked at: {}_\n\n{answer}", looked.join(" · ")) };
    // The Orchestrator's own work (reading the project, planning) is an agent run like any other: it shows in Tasks.
    if !looked.is_empty() || !steps.is_empty() {
        let mut events: Vec<(String, String, Option<String>)> = vec![("chat.request".into(), format!("From chat {sid}"), Some("user".into()))];
        events.extend(looked.iter().map(|l| ("tool.call".into(), l.clone(), None)));
        if !steps.is_empty() {
            events.push(("plan".into(), format!("Planned {} step{}: {}", steps.len(), crate::util::plural(steps.len()), steps.iter().map(|s| s.0.clone()).collect::<Vec<_>>().join(" → ")), None));
        }
        crate::tasks::record_run(ctx, rt, crate::tasks::RunRecord {
            role: "orchestrator".into(),
            goal: asked_text.clone(),
            ok: !answer.starts_with('['),
            summary: answer.clone(),
            findings: steps.iter().enumerate().map(|(i, (k, g))| format!("{}. {}: {g}", i + 1, name_of(k))).collect(),
            events,
            model_id: model_id.clone(),
            loop_run_id: None,
            started_at: Some(started_at),
            parent_id: None,
            running: false,
        }, &m);
    }
    Ok((text, model_id, suggestions.into_iter().map(|(c, l)| suggest(&c, &l)).collect(), routed.then_some(crate::router::ROUTER), route, images_dropped, None, hint))
}

/// The Orchestrator's router scope, and whether KOY AI Router runs this chat (router mode with a usable model).
fn chat_scope(ctx: &Ctx, rt: &Rt, asked: &str) -> (crate::router::Scope, bool) {
    let prof = crate::agents::find(ctx, Some(rt), "orchestrator").map(|o| crate::agents::profile_of(ctx, Some(rt), &o)).unwrap_or_else(|| "auto".into());
    let task = crate::routing::TaskTraits { role: Some("orchestrator".into()), role_name: Some("Orchestrator".into()), goal: (!asked.is_empty()).then(|| asked.to_string()), ..Default::default() };
    let mut scope = crate::router::Scope { profile: prof, task, trust: crate::trust::get(ctx, rt), ..Default::default() };
    // On Auto the Orchestrator plans with a strong cloud model when one is usable (light models lose the spec).
    if scope.profile == "auto" && crate::router::pool(ctx, &scope).iter().any(|e| e.model.kind == "cloud") {
        scope.profile = "performance".into();
    }
    // The Orchestrator's own model (its profile's pick) comes first while it has room.
    scope.prefer = crate::models::resolve(ctx, &scope.profile, scope.trust.as_ref(), &crate::routing::TaskTraits { goal: None, ..scope.task.clone() }).model_id;
    let routed = crate::router::applies(ctx, &scope);
    (scope, routed)
}

/// "Choose models myself": the Orchestrator's routing profile, or Claude Code when it is signed in on a paid plan.
fn manual_model(ctx: &Ctx, rt: &Rt) -> Option<String> {
    let mut model_id: Option<String> = None;
    if let Some(orch) = crate::agents::find(ctx, Some(rt), "orchestrator") {
        let mut prof = crate::agents::profile_of(ctx, Some(rt), &orch);
        if prof == "auto" && crate::models::auto_candidates(ctx).iter().any(|x| x.kind == "cloud") {
            prof = "performance".into();
        }
        if prof != "auto" {
            let trust = crate::trust::get(ctx, rt);
            model_id = crate::models::resolve(ctx, &prof, trust.as_ref(), &crate::routing::TaskTraits { role: Some("orchestrator".into()), role_name: Some("Orchestrator".into()), ..Default::default() }).model_id;
        }
        // (Claude Code is a cloud model: never while privacy mode is on)
        if let Some(r) = crate::claude_code::orchestrator_resolution(ctx, &prof, crate::trust::get(ctx, rt).as_ref()).filter(|_| !crate::privacy::on(ctx)) {
            model_id = r.model_id;
        }
    }
    model_id
}

/// The model the next chat reply will really use (the Connections card): the router's pick, or the manual choice.
pub fn planned_model(ctx: &Ctx, rt: &Rt) -> Value {
    let (scope, routed) = chat_scope(ctx, rt, "");
    let mut v = planned(ctx, rt, &scope, routed);
    let base = crate::types::ProfileResolution { model_id: if routed { scope.prefer.clone() } else { manual_model(ctx, rt) }, ..Default::default() };
    v["route"] = json!(crate::router::agent_route(ctx, &scope, &base));
    v
}
fn planned(ctx: &Ctx, rt: &Rt, scope: &crate::router::Scope, routed: bool) -> Value {
    if routed {
        let (c, skipped) = crate::router::choose(ctx, scope, crate::router::DEFAULT_OUTPUT, &std::collections::HashSet::new(), None);
        return match c {
            Some(c) => json!({ "via": crate::router::ROUTER, "modelId": c.entry.model.id, "name": c.entry.model.name, "reason": c.why }),
            None => json!({ "via": crate::router::ROUTER, "modelId": null, "name": null, "reason": skipped.iter().take(3).map(|(e, w)| format!("{}: {w}", e.model.name)).collect::<Vec<_>>().join("; ") }),
        };
    }
    let id = manual_model(ctx, rt);
    let name = id.as_ref().and_then(|i| crate::models::list_models(ctx).into_iter().find(|m| &m.id == i).map(|m| m.name));
    json!({ "via": crate::router::MANUAL, "modelId": id, "name": name.or_else(|| id.is_none().then(|| "Auto".to_string())), "reason": if id.is_none() { json!("Auto: the lightest usable model first") } else { Value::Null } })
}

/// The conversation's turns, each user message with the files attached to it: their text after the message and their
/// images as parts — the images of the last `IMAGE_TURNS` messages that had any; earlier ones, and files from before
/// the gateway restarted, by name only.
fn with_files(rt: &Rt, messages: &[ChatMessage]) -> Vec<ChatTurn> {
    with_files_at(rt, messages).into_iter().map(|x| x.1).collect()
}
/// `with_files`, each turn with the index of its message in `messages`.
fn with_files_at(rt: &Rt, messages: &[ChatMessage]) -> Vec<(usize, ChatTurn)> {
    use crate::chat_files::IMAGE_TURNS;
    let cache = rt.chat_files.lock();
    let mut image_turns = 0;
    let mut out: Vec<(usize, ChatTurn)> = messages
        .iter()
        .enumerate()
        .rev()
        // a message Afliz AI Router refused isn't part of the conversation the model sees (until it's tried again)
        .filter(|(_, m)| m.role != "system" && m.unanswered.is_none())
        .map(|(i, m)| {
            if m.role != "user" {
                return (i, ChatTurn::assistant(m.text.clone()));
            }
            let mut t = ChatTurn::user(if m.text.trim().is_empty() && m.attachments.is_some() { "(See the attached files.)".to_string() } else { m.text.clone() });
            let names = |kind: Option<&str>| m.attachments.iter().flatten().filter(|a| kind.is_none_or(|k| a.kind == k)).map(|a| a.name.clone()).collect::<Vec<_>>().join(", ");
            match cache.get(&m.id) {
                Some(e) => {
                    t.content.push_str(&e.block);
                    if !e.images.is_empty() {
                        if image_turns < IMAGE_TURNS {
                            t.images = e.images.clone();
                        } else {
                            t.content.push_str(&format!("\n(Images from earlier in the conversation, not shown again: {}.)", names(Some("image"))));
                        }
                        image_turns += 1;
                    }
                }
                None if m.attachments.as_ref().is_some_and(|a| !a.is_empty()) => {
                    t.content.push_str(&format!("\n\n(The user attached {} to this message; their contents are no longer available.)", names(None)));
                }
                None => {}
            }
            (i, t)
        })
        .collect();
    out.reverse();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(command: &str) -> ChatAction {
        ChatAction { command: command.into(), label: command.into() }
    }

    #[test]
    fn ok_runs_the_main_offer_and_every_skill_but_never_quick_answers() {
        let plan = [a("/task plan explore: x || implement: y"), a("/task --agent explore x"), a("/skill quality run e2e too")];
        assert_eq!(offer_of(&plan), vec!["/skill quality run e2e too", "/task plan explore: x || implement: y"]);
        assert_eq!(offer_of(&[a("Yes, the API"), a("No, the UI")]), Vec::<String>::new());
        assert_eq!(offer_of(&[a("/run npm test")]), vec!["/run npm test"]);
    }

    fn msg(role: &str, at: &str) -> ChatMessage {
        ChatMessage { id: "m".into(), role: role.into(), text: "x".into(), at: at.into(), ..Default::default() }
    }

    #[test]
    fn a_reply_keeps_how_long_it_took_from_the_users_message() {
        let now = parse_ms("2026-11-14T08:00:14.500Z").unwrap();
        assert_eq!(reply_ms(&[msg("user", "2026-11-14T08:00:00.000Z")], now), Some(14_500));
        // only a reply to the user's message: an agent line after another agent line has nothing to time
        assert_eq!(reply_ms(&[msg("user", "2026-11-14T08:00:00.000Z"), msg("agent", "2026-11-14T08:00:05.000Z")], now), None);
        assert_eq!(reply_ms(&[], now), None);
        // a clock that went back never gives a huge number
        assert_eq!(reply_ms(&[msg("user", "2026-11-14T08:00:20.000Z")], now), None);
    }

    #[test]
    fn yes_and_no_in_english_and_vietnamese() {
        for y in ["ok", "okay", "yes", "yes please", "go ahead", "ok, go ahead!", "do it", "run it", "được", "ok làm đi", "đồng ý", "oke"] {
            assert!(is_yes(y), "{y}");
        }
        for n in ["ok but use vitest", "what does it do?", "please", "no", "add tests for the parser"] {
            assert!(!is_yes(n), "{n}");
        }
        for n in ["no", "cancel", "thôi", "không", "don't"] {
            assert!(is_no(n), "{n}");
        }
    }
}
