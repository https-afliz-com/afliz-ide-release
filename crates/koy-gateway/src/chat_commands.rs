//! Chat commands (UI §6). Every command invokes the SAME service functions the UI uses, so none of them can bypass
//! confirmation, trust, GitHub gating or the tool gateway. Destructive actions return a `confirm` effect; the client
//! confirms through the normal REST call.

use crate::context::Ctx;
use crate::errors::{ApiResult, HttpError};
use crate::events::EventMeta;
use crate::project::Rt;
use crate::types::*;
use crate::util::{enc, js_str, take};
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::LazyLock;

pub struct Out {
    pub reply: String,
    pub effects: Vec<Value>,
}
fn out(reply: impl Into<String>, effects: Vec<Value>) -> Out {
    Out { reply: reply.into(), effects }
}
fn refresh(what: &[&str]) -> Value {
    json!({ "type": "refresh", "what": what })
}
fn suggest(command: &str, label: &str) -> Value {
    json!({ "type": "suggest-command", "command": command, "label": label })
}
fn confirm(message: &str, method: &str, url: &str, body: Option<Value>) -> Value {
    let mut v = json!({ "type": "confirm", "message": message, "method": method, "url": url });
    if let Some(b) = body {
        v["body"] = b;
    }
    v
}

#[derive(Deserialize)]
struct CommandDef {
    name: String,
    summary: String,
}
static COMMANDS: LazyLock<Vec<CommandDef>> = LazyLock::new(|| serde_json::from_str(include_str!("../data/chat-commands.json")).unwrap());
pub fn command_names() -> Vec<String> {
    COMMANDS.iter().map(|c| c.name.clone()).collect()
}
pub fn help() -> String {
    COMMANDS.iter().map(|c| format!("- `/{}` — {}", c.name, c.summary)).collect::<Vec<_>>().join("\n") + "\n\nMention files with `@path` (e.g. `@src/math.js`)."
}

/// `/name rest` → the command.
pub async fn run_slash(ctx: &Ctx, rt: &Rt, sid: &str, cmd: &str, meta: &EventMeta, mentions: Vec<String>) -> ApiResult<Out> {
    let c = crate::re!(r"^/(\w+)\s*([\s\S]*)$").captures(cmd).map(|c| (c[1].to_lowercase(), c[2].trim().to_string())).unwrap_or_default();
    handle_command(ctx, rt, sid, &c.0, &c.1, meta, mentions).await
}

pub fn handle_command<'a>(ctx: &'a Ctx, rt: &'a Rt, sid: &'a str, name: &'a str, rest: &'a str, meta: &'a EventMeta, mentions: Vec<String>) -> std::pin::Pin<Box<dyn std::future::Future<Output = ApiResult<Out>> + Send + 'a>> {
    Box::pin(async move {
        let c = Cmd { ctx, rt, sid, meta, mentions };
        let r = match name {
            "task" => task(&c, rest).await,
            "plugin" => plugin(&c, rest),
            "git" => git(&c, rest).await,
            "run" => run_cmd(&c, rest).await,
            "loop" => loop_cmd(&c, rest).await,
            "troubleshoot" => troubleshoot(&c, rest).await,
            "improve" => improve(&c, rest).await,
            "audit" => audit(&c, rest).await,
            "perf" => {
                let goal = if rest.trim().is_empty() { "Measure this project's performance — its tests, build and any benchmark scripts — and find the slowest parts" } else { rest.trim() };
                task(&c, &format!("--agent quality {goal}")).await
            }
            "report" if split(rest).0 == "github" => github_report(&c, &split(rest).1).await,
            "report" => {
                let keys: Vec<String> = crate::agents::roster(ctx, Some(rt)).into_iter().map(|a| a.key).collect();
                let pk = crate::memory::project_key(&rt.root_str());
                let tasks = rt.store.read(|d| d.tasks.clone());
                let reports = crate::report::agent_reports(&tasks, &keys, |k| crate::memory::skill_count(ctx, &pk, k));
                Ok(out(crate::report::report_text(&reports, |k| crate::agents::find(ctx, Some(rt), k).map(|a| a.name).unwrap_or_else(|| k.to_string())), vec![]))
            }
            "skill" => skill(&c, rest),
            "issues" => issues(&c, rest).await,
            "jira" => jira(&c, rest).await,
            "pipeline" => pipeline(&c, rest).await,
            "aiops" => aiops(&c, rest).await,
            "robot" => robot(&c, rest),
            // Removed: describe the change as a task instead (the agent edits, you review).
            "editfile" => Ok(out("`/editfile` was removed — describe the change with `/task <what to change in which file>`; the agent makes it and you review it.", vec![])),
            "feedback" => feedback(&c, rest).await,
            "llmprovider" => llm_provider(&c, rest),
            "secret" => {
                let slot = rest.split_whitespace().next().unwrap_or("");
                if !crate::re!(r"(?i)^[a-z]+:[\w.-]+(:[\w.-]+)?$").is_match(slot) {
                    Ok(out("Which secret? `/secret provider:deepseek`, `/secret github:token`, `/secret jira:client-secret`, `/secret app:<app>:<field>`. Never paste a key in chat.", vec![]))
                } else {
                    Ok(out(
                        format!("Enter it in the terminal — `afliz secret set {slot}` asks for it without showing it, and keeps it in your system keychain."),
                        vec![json!({ "type": "run-in-terminal", "command": format!("afliz secret set {slot}") })],
                    ))
                }
            }
            "policy" => policy(&c, rest),
            "mail" => mail(&c, rest).await,
            "help" => Ok(out(help(), vec![])),
            other => Ok(out(format!("Unknown command `/{other}`.\n\n{}", help()), vec![])),
        };
        match r {
            Err(e) if e.status < 500 => Ok(out(format!("⚠ {}", e.message), vec![])),
            other => other,
        }
    })
}

/// `/skill <agent> <what it should do from now on>`: teach one of your agents a skill for this project (agent memory),
/// the same as Manage Agents → the agent → Report. Only agents you have — chat never makes or enables agents.
fn skill(c: &Cmd, rest: &str) -> ApiResult<Out> {
    let rest = rest.trim();
    let usage = "Which agent, and what should it do? `/skill quality always run the e2e tests too` — `/report` lists your agents.";
    let Some((who, what)) = rest.split_once(char::is_whitespace) else { return Ok(out(usage, vec![])) };
    // a key ("quality") or a name, also of two words ("Product Owner")
    let found = crate::agents::find(c.ctx, Some(c.rt), who).map(|a| (a, what.trim().to_string())).or_else(|| {
        let mut words = rest.splitn(3, char::is_whitespace);
        let two = format!("{} {}", words.next()?, words.next()?);
        crate::agents::find(c.ctx, Some(c.rt), &two).map(|a| (a, words.next().unwrap_or("").trim().to_string()))
    });
    let Some((agent, what)) = found else {
        return Ok(out(format!("You don't have an agent called “{who}” — `/report` lists your agents. KOY doesn't make new agents from chat; teach one you have instead."), vec![]));
    };
    let what = what.trim_start_matches([':', '—', '-']).trim();
    if what.chars().count() < 8 || what.chars().count() > 400 {
        return Ok(out(format!("Say what **{}** should do in 8 to 400 characters. {usage}", agent.name), vec![]));
    }
    let pk = crate::memory::project_key(&c.rt.root_str());
    if !crate::memory::add_skill(c.ctx, &pk, &agent.key, what) {
        return Ok(out("Agent memory is off (Settings → Privacy) — turn it on to give agents skills.", vec![]));
    }
    let n = crate::memory::skill_count(c.ctx, &pk, &agent.key);
    Ok(out(format!("**{}** learned: “{what}” — it uses this on its next tasks in this project ({n} skill{}).", agent.name, crate::util::plural(n)), vec![refresh(&["agents"])]))
}

struct Cmd<'a> {
    ctx: &'a Ctx,
    rt: &'a Rt,
    sid: &'a str,
    meta: &'a EventMeta,
    mentions: Vec<String>,
}

fn split(s: &str) -> (String, String) {
    match crate::re!(r"^(\S+)\s*([\s\S]*)$").captures(s) {
        Some(c) => (c[1].to_lowercase(), c[2].trim().to_string()),
        None => (String::new(), String::new()),
    }
}

/// Changed files as a fenced diff (bounded so a huge change doesn't flood the chat).
pub fn diff_block(files: &[ChangeFile], limit: usize) -> String {
    let mut body = files.iter().map(|f| f.patch.trim_end().to_string()).collect::<Vec<_>>().join("\n");
    if body.chars().count() > limit {
        body = format!("{}\n… (truncated — see Source Control)", take(&body, limit));
    }
    format!("```diff\n{body}\n```")
}

/// Output of a project command as a chat reply.
pub fn command_reply(command: &str, r: &crate::tools::ToolResult, where_: &str) -> String {
    let joined = format!("{}{}", r.stdout, if r.stderr.is_empty() { String::new() } else { format!("{}{}", if r.stdout.is_empty() { "" } else { "\n" }, r.stderr) });
    let text = crate::redact::redact_secrets(joined.trim());
    let t = crate::util::tail(&text, 6000);
    format!("{} `{command}` in {where_} exited {}\n```\n{}\n```", if r.code == 0 { "✓" } else { "✖" }, r.code, if t.is_empty() { "(no output)" } else { t })
}

enum FromChatErr {
    Create { message: String, goal: String, request_id: String, file_path: String },
    Other(HttpError),
}

/// "3 deliverables, 2 functions, 4 checks" — what the refined spec holds.
fn spec_size(spec: &str) -> String {
    let lines: Vec<&str> = spec.split('\n').collect();
    let count = |heading: &str| match lines.iter().position(|l| l.starts_with(heading)) {
        None => 0,
        Some(i) => lines[i + 1..].iter().take_while(|l| l.starts_with("- ")).count(),
    };
    let parts: Vec<String> = [("deliverable", count("DELIVERABLES")), ("function", count("FUNCTIONS")), ("check", count("BEHAVIOUR"))]
        .iter()
        .filter(|(_, c)| *c > 0)
        .map(|(w, c)| format!("{c} {w}{}", crate::util::plural(*c)))
        .collect();
    if parts.is_empty() { "goal and rules".into() } else { parts.join(", ") }
}

fn describe_created(t: &Task, logged: Option<&str>) -> String {
    let mut l = vec![format!("Created **{}** ({}) from your description{}.", t.id, t.status, logged.map(|f| format!(" — logged at `{f}`")).unwrap_or_default()), format!("- **Goal:** {}", t.goal)];
    if let Some(a) = &t.acceptance_criteria {
        l.push(format!("- **Done when:** {a}"));
    }
    l.push(format!("- **Scope:** {} · **Role:** {} · **Approval:** {}", t.scope.paths.iter().map(|p| format!("`{p}`")).collect::<Vec<_>>().join(", "), t.role, t.approval_policy));
    if !t.depends_on.is_empty() {
        l.push(format!("- **Starts after:** {}", t.depends_on.join(", ")));
    }
    if let Some(c) = t.context.as_deref().filter(|c| c.starts_with("REFINED SPEC")) {
        l.push(format!("- **Spec:** refined for the agent — {}", spec_size(c)));
    }
    l.push(format!(
        "- **Model:** {} ({}){}",
        t.resolution.model_name.clone().unwrap_or_else(|| "—".into()),
        t.resolution.resolved,
        t.resolution.reason.as_ref().map(|r| format!(" — {r}")).unwrap_or_default()
    ));
    l.join("\n")
}

/// The Orchestrator's reply to a chat request (its plan), without the "Looked at" line, bounded.
fn orchestrator_plan(session: &ChatSession, from: &str) -> Option<String> {
    let i = session.messages.iter().position(|m| m.id == from)?;
    let reply = session.messages[i + 1..].iter().find(|m| m.role != "system")?;
    if reply.role == "user" {
        return None;
    }
    let t = crate::re!(r"^_Looked at:.*_\n\n").replace(&reply.text, "").trim().to_string();
    let steps: Vec<String> = reply
        .actions
        .as_ref()
        .and_then(|a| a.iter().find(|a| a.command.starts_with("/task plan")))
        .map(|a| crate::re!(r"\s*\|\|\s*").split(&crate::re!(r"^/task plan\s+(--from\s+\S+\s+)?").replace(&a.command, "")).map(str::to_string).collect())
        .unwrap_or_default();
    let mut all = vec![t];
    if !steps.is_empty() {
        all.push("Steps:".into());
        all.extend(steps.iter().enumerate().map(|(i, x)| format!("{}. {x}", i + 1)));
    }
    let all = all.join("\n").trim().to_string();
    (all.chars().count() > 20).then(|| take(&all, 3000).to_string())
}

/// The text of the chat request a task came from (`--from m-12`), or the description itself when it is detailed.
fn request_text(session: &ChatSession, from: Option<&str>, description: &str) -> Option<String> {
    if let Some(m) = from.and_then(|f| session.messages.iter().find(|m| m.id == f && m.role == "user")) {
        return Some(m.text.trim().to_string());
    }
    (description.chars().count() > 120).then(|| description.to_string())
}

struct Part {
    k: usize,
    n: usize,
    whole: String,
}
#[derive(Default)]
struct FromChat {
    agent_key: Option<String>,
    from: Option<String>,
    depends_on: Vec<String>,
    request_id: Option<String>,
    part: Option<Part>,
}

fn strip_at(s: &str) -> String {
    crate::re!(r"(^|[^\w])@([\w./-]+)").replace_all(s, "$1$2").into_owned()
}

async fn create_from_chat(c: &Cmd<'_>, mentions: &[String], description: &str, o: FromChat) -> Result<Task, FromChatErr> {
    let (ctx, rt) = (c.ctx, c.rt);
    let entry = match &o.request_id {
        Some(id) => rt.store.read(|d| d.requests.iter().find(|r| &r.id == id).cloned()).unwrap(),
        None => crate::tasks::log_request(ctx, rt, c.sid, description),
    };
    let session = crate::chat::get(rt, c.sid).map_err(FromChatErr::Other)?;
    let request = request_text(&session, o.from.as_deref(), description);
    let mut spec = crate::intent::parse_task_description(&strip_at(description));
    let goal0 = spec.goal.clone();
    if !mentions.is_empty() {
        spec.scope_paths = mentions.to_vec(); // @files the user named are the scope
    }
    // A model only helps read short, loose descriptions; detailed ones are parsed directly.
    let detailed = description.chars().count() > 160 || crate::re!(r"[\w/-]+\.[a-z]{1,4}\b").is_match(description) || o.part.is_some();
    if !detailed && !crate::models::auto_candidates(ctx).is_empty() {
        let input = crate::llm::CompletionInput { system: Some(crate::intent::TASK_SPEC_PROMPT.into()), messages: vec![crate::llm::ChatTurn::user(description)], json: true, max_tokens: Some(600) };
        if let Ok(Ok(r)) = tokio::time::timeout(std::time::Duration::from_secs(20), crate::models::complete_auto(ctx, &input, c.meta)).await {
            // Files the user actually named beat the model's guess (small models mangle paths).
            let named = if spec.scope_paths.iter().any(|p| !crate::intent::DEFAULT_SCOPE.contains(&p.as_str())) { Some(spec.scope_paths.clone()) } else { None };
            if let Some(j) = crate::re!(r"\{[\s\S]*\}").find(&r.text).and_then(|m| serde_json::from_str::<Value>(m.as_str()).ok()) {
                spec = crate::intent::merge_spec(spec, &j);
            }
            if let Some(n) = named {
                spec.scope_paths = n;
            }
            if !mentions.is_empty() {
                spec.scope_paths = mentions.to_vec();
            }
        }
    }
    // A rewritten goal must keep every file the description names; otherwise keep the user's own words.
    let files: Vec<String> = crate::re!(r"[\w./-]+\.(?:[jt]sx?|mjs|cjs|py|go|rs|json|md|css|html)\b").find_iter(description).map(|m| m.as_str().to_string()).collect();
    if files.iter().any(|f| !spec.goal.contains(f.as_str())) {
        spec.goal = if goal0.chars().count() > 300 { format!("{}…", take(&goal0, 297)) } else { goal0 };
    }
    if let Some(r) = &request {
        let mut all = spec.scope_paths.clone();
        for p in crate::intent::parse_task_description(r).scope_paths {
            if !all.contains(&p) {
                all.push(p);
            }
        }
        spec.scope_paths = crate::intent::widen_scope(&all);
    }
    if let Some(k) = &o.agent_key {
        spec.role = k.clone();
    }
    // The Orchestrator's requirements skill: a precise spec for the model, then the user's own words.
    let refined = crate::requirements::refine_request(request.as_deref().unwrap_or(description), &crate::chat_context::project_conventions(&rt.root()).lines);
    let plan = o.from.as_deref().and_then(|f| orchestrator_plan(&session, f));
    let part_note = o.part.as_ref().map(|p| format!("REQUIREMENT {} OF {} — do only this one (the others are separate tasks, before or after yours):\n{description}", p.k, p.n));
    let mut parts: Vec<String> = vec![];
    parts.extend(part_note);
    parts.extend(refined);
    if let Some(p) = &o.part {
        parts.push(format!("THE FULL REQUEST (for context):\n{}", p.whole));
    } else if let Some(r) = request.as_ref().filter(|r| **r != spec.goal) {
        parts.push(format!("THE USER'S REQUEST (verbatim — build or check ALL of it, with these exact file names, functions and behaviour):\n{r}"));
    }
    if let Some(p) = plan {
        parts.push(format!("THE ORCHESTRATOR'S PLAN:\n{p}"));
    }
    let context = if parts.is_empty() { None } else { Some(parts.join("\n\n")) };
    let req = crate::tasks::CreateTask {
        goal: strip_at(&spec.goal),
        role: Some(spec.role.clone()),
        // An explicit "private" / "quick" in the description wins; otherwise the agent's routing profile.
        profile: if spec.profile == "auto" { None } else { Some(spec.profile.clone()) },
        acceptance_criteria: spec.acceptance_criteria.clone(),
        context: context.map(|c| take(&c, 20_000).to_string()),
        scope_paths: Some(spec.scope_paths.clone()),
        approval_policy: Some(spec.approval_policy.clone()),
        request_id: Some(entry.id.clone()),
        depends_on: o.depends_on.clone(),
        ..Default::default()
    };
    match crate::tasks::create(ctx, rt, req, c.meta).await {
        Ok(t) => Ok(t),
        Err(e) if e.status < 500 => Err(FromChatErr::Create { message: e.message, goal: spec.goal, request_id: entry.id, file_path: entry.file_path }),
        Err(e) => Err(FromChatErr::Other(e)),
    }
}

async fn task(c: &Cmd<'_>, rest: &str) -> ApiResult<Out> {
    let (ctx, rt) = (c.ctx, c.rt);
    let (sub, arg) = split(rest);
    if sub == "diff" || sub == "apply" || sub == "reject" {
        let mut words = arg.split_whitespace();
        let id = words.next().unwrap_or("");
        let why = words.collect::<Vec<_>>().join(" ");
        let Some(t) = (!id.is_empty()).then(|| crate::tasks::find(rt, id)).flatten() else { return Ok(out(format!("No task matches \"{id}\". Try `/task list`."), vec![])) };
        let all = crate::changesets::all(rt, Some(&t.id));
        let open: Vec<ChangeSet> = all.iter().filter(|c| c.is_open()).cloned().collect();
        if sub == "diff" {
            let src: Vec<ChangeSet> = if open.is_empty() { all.last().cloned().into_iter().collect() } else { open };
            let files: Vec<ChangeFile> = src.into_iter().flat_map(|c| c.files).collect();
            if files.is_empty() {
                return Ok(out(format!("**{}** has no staged changes ({}).", t.id, t.status), vec![]));
            }
            return Ok(out(format!("**{}** · {} file{}\n{}", t.id, files.len(), crate::util::plural(files.len()), diff_block(&files, 6000)), vec![]));
        }
        if open.is_empty() {
            return Ok(out(format!("**{}** has no changes waiting for review ({}).", t.id, t.status), vec![]));
        }
        if sub == "reject" {
            let reason = why.trim();
            if reason.is_empty() {
                return Ok(out("Usage: `/task reject <id> <reason>`", vec![]));
            }
            for cs in &open {
                crate::changesets::reject(ctx, rt, &cs.id, reason, "user", c.meta)?;
            }
            return Ok(out(
                format!("Rejected {} for **{}**: {reason}", if open.len() == 1 { "the change".to_string() } else { format!("{} change sets", open.len()) }, t.id),
                vec![refresh(&["tasks", "changesets"])],
            ));
        }
        // apply: protected paths still need the explicit step-up confirmation.
        if let Some(b) = open.iter().find(|x| x.status == "policy-blocked" || x.test_warning.is_some()) {
            let why = [b.blocked_reason.clone(), b.test_warning.clone()].into_iter().flatten().collect::<Vec<_>>().join("\n");
            return Ok(out(format!("⚠ {why}"), vec![confirm(&format!("{why}\n\nApprove anyway?"), "POST", &format!("/changesets/{}/approve", b.id), Some(json!({ "stepUp": true })))]));
        }
        let mut done: Vec<String> = vec![];
        let mut files: Vec<String> = vec![];
        for cs in &open {
            let (_, commit) = crate::changesets::approve(ctx, rt, &cs.id, "user", false, c.meta).await?;
            if let Some(cm) = commit {
                done.push(take(&cm, 7).to_string());
            }
            files.extend(cs.files.iter().map(|f| f.path.clone()));
        }
        rt.store.write(|d| {
            if let Some(r) = d.requests.iter_mut().find(|r| r.task_id.as_deref() == Some(&t.id)) {
                r.applied_from_chat = Some(true);
            }
        });
        if crate::tasks::get(rt, &t.id)?.status == "awaiting-approval" {
            let _ = crate::tasks::approve(ctx, rt, &t.id, "user", c.meta);
        }
        let stats = open.iter().flat_map(|c| c.files.iter()).map(|x| format!("`{}` (+{} −{})", x.path, x.additions, x.deletions)).collect::<Vec<_>>().join(", ");
        let mut uniq: Vec<String> = vec![];
        for f in files {
            if !uniq.contains(&f) {
                uniq.push(f);
            }
        }
        let mut effects: Vec<Value> = uniq.iter().take(3).map(|p| json!({ "type": "select-file", "path": p })).collect();
        effects.push(refresh(&["files", "git", "tasks"]));
        return Ok(out(format!("Applied{} — {stats}.", if done.is_empty() { String::new() } else { format!(" and committed {}", done.join(", ")) }), effects));
    }
    if sub == "list" {
        let ts = crate::tasks::list(ctx, rt, None, None, None);
        return Ok(out(if ts.is_empty() { "No tasks yet. Describe one: `/task <what you want done>`.".to_string() } else { ts.iter().map(|t| format!("- **{}** · {} · {}", t.id, t.status, t.goal)).collect::<Vec<_>>().join("\n") }, vec![]));
    }
    if sub == "edit" || sub == "remove" {
        let Some(t) = crate::tasks::find(rt, &arg) else { return Ok(out(format!("No task matches \"{arg}\". Try `/task list`."), vec![])) };
        if sub == "edit" {
            return Ok(out(format!("Opening {} in Tasks.", t.id), vec![json!({ "type": "navigate", "to": "tasks", "id": t.id })]));
        }
        return Ok(out(
            format!("Remove **{}**? This deletes `{}` too.", t.id, t.file_path),
            vec![confirm(&format!("Remove task \"{}\"? This deletes {} too — can't be undone.", t.goal, t.file_path), "DELETE", &format!("/tasks/{}", t.id), None)],
        ));
    }
    if sub == "compose" {
        // The full Composer, prefilled.
        let entry = crate::tasks::log_request(ctx, rt, c.sid, if arg.is_empty() { "(empty goal)" } else { &arg });
        return Ok(out(
            format!("Opening Task Composer{}. Your request is logged at `{}`.", if arg.is_empty() { String::new() } else { format!(" with \"{arg}\"") }, entry.file_path),
            vec![json!({ "type": "open-task-composer", "goal": arg, "requestId": entry.id })],
        ));
    }
    if sub == "plan" {
        return task_plan(c, &arg, None).await;
    }
    // `/task change <path> <what>` — a quick one-file change: Implement edits only that file.
    if sub == "change" {
        let mut words = arg.split_whitespace();
        let file = words.next().unwrap_or("");
        let what = words.collect::<Vec<_>>().join(" ");
        let rel = file.strip_prefix('@').unwrap_or(file);
        let rel = rel.strip_prefix("./").unwrap_or(rel).to_string();
        if rel.is_empty() || what.chars().count() < 3 {
            return Ok(out("Usage: `/task change <path> <what to change>` — e.g. `/task change src/api.ts validate the email field`", vec![]));
        }
        return match create_from_chat(c, std::slice::from_ref(&rel), &format!("In {rel}: {what}"), FromChat { agent_key: Some("implement".into()), ..Default::default() }).await {
            Ok(t) => Ok(out(format!("{}\n\nThe change to `{rel}` appears here as a diff to apply or reject when it's ready.", describe_created(&t, None)), vec![refresh(&["tasks"])])),
            Err(FromChatErr::Create { message, .. }) => Ok(out(format!("⚠ {message}"), vec![])),
            Err(FromChatErr::Other(e)) => Err(e),
        };
    }
    // `/task <description>`: log it, turn it into a spec, create the task right away. Leading flags: `--agent <key>`,
    // `--from <message id>` (the chat request it came from), `--after <task id>` (start when that task is done).
    let mut description = if sub == "create" { arg.clone() } else { rest.to_string() };
    let mut agent_flag: Option<String> = None;
    let mut from: Option<String> = None;
    let mut after: Option<String> = None;
    while let Some(m) = crate::re!(r"^--(agent|from|after)\s+(\S+)\s*").captures(&description) {
        let v = m[2].to_string();
        match &m[1] {
            "agent" => agent_flag = Some(v),
            "from" => from = Some(v),
            _ => after = Some(v),
        }
        let len = m.get(0).unwrap().end();
        description = description[len..].to_string();
    }
    let agent_key = agent_flag.as_ref().and_then(|a| crate::agents::find(ctx, Some(rt), a)).map(|a| a.key);
    if let (Some(a), None) = (&agent_flag, &agent_key) {
        return Ok(out(format!("No agent \"{a}\" in the roster — see Manage Agents."), vec![]));
    }
    let after_task = after.as_ref().map(|a| crate::tasks::find(rt, a));
    if let (Some(a), Some(None)) = (&after, &after_task) {
        return Ok(out(format!("No task matches \"{a}\"."), vec![]));
    }
    if description.is_empty() {
        return Ok(out("Usage: `/task <describe the task>` · `/task compose <goal>` · `/task plan <agent>: <goal> || <agent>: <goal>` · `/task list` · `/task edit|remove <id>`", vec![]));
    }
    // Numbered requirements (1, 2, 3 …) become one small task each, run one after another.
    if let Some(reqs) = crate::requirements::split_requirements(&description) {
        // Best order first: foundations, then what builds on them.
        let ord = crate::requirements::order_requirements(&reqs.items);
        let steps: Vec<String> = ord
            .items
            .iter()
            .map(|item| {
                let role = agent_key.clone().unwrap_or_else(|| crate::intent::parse_task_description(item).role);
                format!("{role}: {}{item}", if reqs.preamble.is_empty() { String::new() } else { format!("{} — ", reqs.preamble) }).replace("||", "|")
            })
            .collect();
        let mut planned = task_plan(c, &format!("{}{}", from.as_ref().map(|f| format!("--from {f} ")).unwrap_or_default(), steps.join(" || ")), Some(&description)).await?;
        if ord.changed {
            planned.reply = format!("Ordered for the best result — {} ({}).\n\n{}", ord.order.iter().map(|i| (i + 1).to_string()).collect::<Vec<_>>().join(" → "), ord.why.join("; "), planned.reply);
        }
        return Ok(planned);
    }
    let before: Vec<String> = rt.store.read(|d| d.tasks.iter().map(|t| t.id.clone()).collect());
    match create_from_chat(c, &c.mentions, &description, FromChat { agent_key, from, depends_on: after_task.flatten().map(|t| vec![t.id]).unwrap_or_default(), ..Default::default() }).await {
        Ok(t) => {
            let open_it = suggest(&format!("/task edit {}", t.id), &format!("Open {} in Tasks", t.id));
            if before.contains(&t.id) {
                let name = crate::agents::find(ctx, Some(rt), &t.role).map(|a| a.name).unwrap_or_else(|| t.role.clone());
                return Ok(out(format!("**{}** ({name}) is already {} with this goal — not queued again.", t.id, t.status), vec![open_it, refresh(&["tasks"])]));
            }
            let logged = rt.store.read(|d| d.requests.iter().find(|r| r.task_id.as_deref() == Some(&t.id)).map(|r| r.file_path.clone()));
            Ok(out(describe_created(&t, logged.as_deref()), vec![open_it, refresh(&["tasks"])]))
        }
        Err(FromChatErr::Create { message, goal, request_id, file_path }) => Ok(out(
            format!("⚠ {message}\nOpening the Task Composer with your description so you can adjust it. (Logged at `{file_path}`.)"),
            vec![json!({ "type": "open-task-composer", "goal": goal, "requestId": request_id })],
        )),
        Err(FromChatErr::Other(e)) => Err(e),
    }
}

/// `/task plan [--from m-12] explore: <goal> || implement: <goal> || quality: <goal>` — the Orchestrator's plan as a
/// chain: each step starts when the one before it is done and gets its results; every step sees the original request.
async fn task_plan(c: &Cmd<'_>, arg: &str, whole: Option<&str>) -> ApiResult<Out> {
    let (ctx, rt) = (c.ctx, c.rt);
    let mut rest = arg.to_string();
    let mut from: Option<String> = None;
    if let Some(f) = crate::re!(r"^--from\s+(\S+)\s*").captures(&rest) {
        from = Some(f[1].to_string());
        let len = f.get(0).unwrap().end();
        rest = rest[len..].to_string();
    }
    let steps: Vec<(String, String)> = crate::re!(r"\s*\|\|\s*")
        .split(&rest)
        .filter_map(|x| crate::re!(r"^(\w[\w-]*)\s*:\s*([\s\S]{3,})$").captures(x.trim()).map(|m| (m[1].to_string(), m[2].to_string())))
        .collect();
    if steps.is_empty() {
        return Ok(out("Usage: `/task plan <agent>: <goal> || <agent>: <goal> …` (e.g. `implement: add src/x.js || quality: run the tests`)", vec![]));
    }
    for (key, _) in &steps {
        if !crate::agents::find(ctx, Some(rt), key).is_some_and(|a| a.key != "orchestrator") {
            let names: Vec<String> = crate::agents::roster(ctx, Some(rt)).into_iter().filter(|a| a.key != "orchestrator").map(|a| a.name).collect();
            return Ok(out(format!("No agent \"{key}\" for a plan step — use {}.", names.join(", ")), vec![]));
        }
    }
    let mut made: Vec<Task> = vec![];
    let mut merged: Vec<String> = vec![];
    let before: Vec<String> = rt.store.read(|d| d.tasks.iter().map(|t| t.id.clone()).collect());
    let session = crate::chat::get(rt, c.sid)?;
    let full = whole.map(str::to_string).or_else(|| from.as_ref().and_then(|f| session.messages.iter().find(|m| &m.id == f).map(|m| m.text.clone())));
    let n = steps.len();
    for (i, (key, goal)) in steps.iter().enumerate() {
        let agent_key = crate::agents::find(ctx, Some(rt), key).map(|a| a.key);
        let part = full.as_ref().filter(|_| n > 1).map(|w| Part { k: i + 1, n, whole: w.clone() });
        let depends_on = made.last().map(|t| vec![t.id.clone()]).unwrap_or_default();
        match create_from_chat(c, &c.mentions, goal.trim(), FromChat { agent_key, from: from.clone(), depends_on, part, ..Default::default() }).await {
            Ok(t) => {
                // The same step twice in the plan, or a step already queued: the open task is reused, not queued again.
                if before.contains(&t.id) || made.iter().any(|x| x.id == t.id) {
                    if !merged.contains(&t.id) {
                        merged.push(t.id.clone());
                    }
                    if !made.iter().any(|x| x.id == t.id) {
                        made.push(t);
                    }
                } else {
                    made.push(t);
                }
            }
            Err(FromChatErr::Create { message, .. }) => {
                return Ok(out(
                    format!("⚠ Step {} couldn't be created: {message}{}", made.len() + 1, if made.is_empty() { String::new() } else { format!(" (created {})", made.iter().map(|t| t.id.clone()).collect::<Vec<_>>().join(", ")) }),
                    vec![refresh(&["tasks"])],
                ))
            }
            Err(FromChatErr::Other(e)) => return Err(e),
        }
    }
    let mut lines = vec![format!("Plan started — {} step{}, each one after the last:", made.len(), crate::util::plural(made.len()))];
    for (i, t) in made.iter().enumerate() {
        let name = crate::agents::find(ctx, Some(rt), &t.role).map(|a| a.name).unwrap_or_else(|| t.role.clone());
        let state = if merged.contains(&t.id) { format!("already {} — not queued again", t.status) } else { t.status.clone() };
        lines.push(format!("{}. **{}** · {name} — {} _({state}, {})_", i + 1, t.id, t.goal, t.resolution.model_name.clone().unwrap_or_else(|| "—".into())));
    }
    Ok(out(lines.join("\n"), vec![suggest(&format!("/task edit {}", made[0].id), &format!("Open {} in Tasks", made[0].id)), refresh(&["tasks"])]))
}

fn plugin(c: &Cmd<'_>, rest: &str) -> ApiResult<Out> {
    let ctx = c.ctx;
    let (sub, arg) = split(rest);
    if sub == "list" || sub.is_empty() {
        let apps: Vec<Value> = crate::connections::list(ctx).into_iter().filter(|a| a["connected"] == true).collect();
        return Ok(out(if apps.is_empty() { "No apps connected yet.".to_string() } else { apps.iter().map(|a| format!("- **{}** — {}", js_str(&a["name"]), js_str(&a["usedIn"]))).collect::<Vec<_>>().join("\n") }, vec![]));
    }
    if sub == "create" {
        let manifest = json!({ "name": if arg.is_empty() { "new-integration".to_string() } else { arg.clone() }, "transport": "mcp", "scopes": ["read"], "status": "draft — not installed" });
        return Ok(out(
            format!("Draft integration manifest for review (nothing was installed or connected):\n```json\n{}\n```", serde_json::to_string_pretty(&manifest).unwrap()),
            vec![json!({ "type": "navigate", "to": "connections" })],
        ));
    }
    let Some(key) = crate::connections::find_key(&arg) else { return Ok(out(format!("No app matches \"{arg}\"."), vec![])) };
    if sub == "edit" {
        return Ok(out(format!("Opening {key} connection settings."), vec![json!({ "type": "open-app-connect", "appKey": key })]));
    }
    if sub == "remove" {
        let app = crate::connections::get(ctx, &key)?;
        let name = js_str(&app["name"]);
        if app["connected"] != true {
            return Ok(out(format!("{name} isn't connected."), vec![]));
        }
        let att: Vec<String> = app["attachments"].as_array().map(|a| a.iter().map(js_str).collect()).unwrap_or_default();
        return Ok(out(
            format!("Disconnect **{name}**?"),
            vec![confirm(&format!("Disconnecting {name} will stop: {}.", if att.is_empty() { "nothing currently attached".to_string() } else { att.join(", ") }), "DELETE", &format!("/apps/{key}?confirm=true"), None)],
        ));
    }
    Ok(out("Usage: `/plugin [list | create <need> | edit <name> | remove <name>]`", vec![]))
}

/// Read-only git commands `/git` runs straight away (as arguments, no shell).
fn git_read(head: &str) -> bool {
    crate::re!(r"^(status|log|diff|show|branch|remote|rev-parse|blame|shortlog|describe|reflog|ls-files|grep|tag|stash list|config --get|config --list|help)$").is_match(head)
}
/// Words that make an otherwise read-only command change something (e.g. `branch -D`, `tag v1`, `remote add`).
fn git_writes(s: &str) -> bool {
    crate::re!(r"(^|\s)(-[dDmMcC]\b|--delete|--move|--copy|--set-upstream-to|add|rm|rename|remove|set-url|prune)(\s|$)").is_match(s)
}
fn git_args(s: &str) -> Vec<String> {
    crate::re!(r#""([^"]*)"|'([^']*)'|(\S+)"#).captures_iter(s).map(|m| m.get(1).or(m.get(2)).or(m.get(3)).unwrap().as_str().to_string()).collect()
}
const HELP_GIT: &str = "**/git** — the Git command line from chat:
- `/git status` · `/git log [n]` · `/git branch` · `/git diff [file]` · `/git show <commit>` · `/git blame <file>` — any read-only command runs at once
- `/git checkout <branch>` (`switch`, `checkout -c`) · `/git create <branch>` · `/git rename <old> <new>` · `/git delete <branch>`
- `/git commit [message]` · `/git push` · `/git pull` · `/git fetch` — with your GitHub sign-in or this computer's Git credentials
- `/git pr [base] [-- title]` — push this branch and open a pull request (AIOps' write-up when there is one)
- `/git ship [--commit] [--no-pr] [--push] [base]` — shows what it would do, then does it when you say OK: work waiting for review, a branch if you're on a protected one, the commit, the pull request
- `/git merge …`, `rebase`, `reset`, `stash`, `add`, `restore`, `tag`, `cherry-pick`, `revert` … — asks you first";

/// `/git ship`: what "commit this" or "open a pull request" in plain words means. Without --go it only says what it would
/// do, and offers that as a button: the changes waiting for review, a branch when the open one is protected, a commit of the
/// project folder, the push or the pull request. Work that needs your decision (a protected file, failing tests) is left out.
async fn ship(c: &Cmd<'_>, arg: &str) -> ApiResult<Out> {
    let (ctx, rt) = (c.ctx, c.rt);
    let (flags, message) = match arg.split_once("--message ") {
        Some((f, m)) => (f.to_string(), Some(m.trim().to_string()).filter(|m| !m.is_empty())),
        None => (arg.to_string(), None),
    };
    let has = |f: &str| flags.split_whitespace().any(|w| w == f);
    let (commit, push, go) = (has("--commit"), has("--push"), has("--go"));
    let pr = !has("--no-pr") && !push;
    let base = flags.split_whitespace().find(|w| !w.starts_with("--")).map(str::to_string);
    let status = crate::git::status(ctx, rt).await?;
    if !status.is_repo {
        return Ok(out("This project is not a Git repository.", vec![]));
    }
    if pr || push {
        // The configured URL, as /git pr reads it (not `remote get-url`, which applies url.*.insteadOf rewrites).
        let origin = Some(crate::git::git(rt, &["config", "--get", "remote.origin.url"]).await.stdout.trim().to_string()).filter(|o| !o.is_empty());
        if origin.is_none() {
            return Ok(out("This project has no `origin` remote, so there is nowhere to push. Add one in Source Control, on GitHub if you want a pull request.", vec![]));
        }
        if pr && origin.as_deref().and_then(crate::git::parse_github_remote).is_none() {
            return Ok(out("This project's `origin` isn't on GitHub, so KOY can't open a pull request for it.", vec![]));
        }
    }
    let branch = status.branch.clone().unwrap_or_default();
    let mine: Vec<String> = status.files.iter().map(|f| f.path.clone()).collect();
    // Finished work whose changes wait for review, oldest first: a cancelled task's are not wanted any more.
    let tasks = rt.store.read(|d| d.tasks.clone());
    let (mut apply, mut held): (Vec<&crate::types::Task>, Vec<(String, String)>) = (vec![], vec![]);
    for t in tasks.iter().filter(|t| ["done", "awaiting-approval"].contains(&t.status.as_str())) {
        let open: Vec<ChangeSet> = crate::changesets::all(rt, Some(&t.id)).into_iter().filter(|x| x.is_open()).collect();
        if open.is_empty() {
            continue;
        }
        match open.iter().find(|x| x.status == "policy-blocked" || x.test_warning.is_some()) {
            Some(b) => held.push((t.id.clone(), [b.blocked_reason.clone(), b.test_warning.clone()].into_iter().flatten().collect::<Vec<_>>().join(" "))),
            None => apply.push(t),
        }
    }
    let takes_work = commit || pr;
    if !takes_work {
        apply.clear();
    }
    let has_work = !apply.is_empty() || (commit && !mine.is_empty());
    let protected = crate::git::is_protected_branch(&branch) || base.as_deref() == Some(branch.as_str());
    let new_branch = if pr && protected {
        let slug = crate::tasks::slugify(&apply.first().map(|t| t.goal.clone()).unwrap_or_else(|| "changes".into()));
        let mut name = format!("koy/{slug}");
        let mut n = 2;
        while crate::git::git(rt, &["rev-parse", "--verify", "-q", &format!("refs/heads/{name}")]).await.code == 0 {
            name = format!("koy/{slug}-{n}");
            n += 1;
        }
        Some(name)
    } else {
        None
    };
    let held_notes: Vec<String> = held.iter().map(|(id, why)| format!("**{id}** isn't included and needs your decision: {why} See it with `/task diff {id}`.")).collect();
    let nothing = if commit && !pr && !push && !has_work {
        Some("Nothing to commit: the project folder is clean and no finished task is waiting for review.")
    } else if pr && protected && !has_work {
        Some("There's nothing to put in a pull request yet: no changes in the project folder, and no finished task waiting for review.")
    } else {
        None
    };
    if let Some(n) = nothing {
        return Ok(out(std::iter::once(n.to_string()).chain(held_notes).collect::<Vec<_>>().join("\n\n"), vec![]));
    }
    let names = |l: &[String]| {
        let shown: Vec<String> = l.iter().take(8).map(|p| format!("`{p}`")).collect();
        format!("{}{}", shown.join(", "), if l.len() > 8 { format!(" and {} more", l.len() - 8) } else { String::new() })
    };
    if !go {
        let mut steps: Vec<String> = vec![];
        if let Some(n) = &new_branch {
            steps.push(format!("You're on **{branch}**, which is protected or the base: create the branch **{n}** first."));
        }
        for t in &apply {
            let files: Vec<String> = crate::changesets::all(rt, Some(&t.id)).into_iter().filter(|x| x.is_open()).flat_map(|x| x.files).map(|f| f.path).collect();
            steps.push(format!("Apply **{}** ({}) and commit it: {}.", t.id, take(&t.goal.replace('\n', " "), 60), names(&files)));
        }
        if commit && !mine.is_empty() {
            steps.push(format!("Commit everything changed in the project folder, with `git add -A`: {}.", names(&mine)));
        }
        if pr {
            steps.push(format!("Push **{}** and open a pull request{}. It won't be merged.", new_branch.as_deref().unwrap_or(&branch), base.as_ref().map(|b| format!(" into **{b}**")).unwrap_or_default()));
        } else if push {
            steps.push(format!("Push **{branch}** to origin."));
        }
        if steps.is_empty() {
            steps.push(format!("Push **{branch}** to origin."));
        }
        let mut text = format!("This will:\n{}", steps.iter().enumerate().map(|(i, s)| format!("{}. {s}", i + 1)).collect::<Vec<_>>().join("\n"));
        if !commit && pr && !mine.is_empty() {
            text.push_str(&format!("\n\nYour own edits in the project folder aren't included: {}. Say \"commit and open a PR\" to include them.", names(&mine)));
        }
        if !takes_work {
            let waiting: Vec<String> = tasks.iter().filter(|t| ["done", "awaiting-approval"].contains(&t.status.as_str()) && crate::changesets::all(rt, Some(&t.id)).iter().any(|x| x.is_open())).map(|t| t.id.clone()).collect();
            if !waiting.is_empty() {
                text.push_str(&format!("\n\nWork waiting for review isn't pushed: {}.", waiting.join(", ")));
            }
        }
        if !held_notes.is_empty() {
            text.push_str(&format!("\n\n{}", held_notes.join("\n")));
        }
        if crate::git::is_protected_branch(&branch) && !pr {
            text.push_str(&format!("\n\nThis goes straight on **{branch}**."));
        }
        text.push_str("\n\nReply OK to do it.");
        let mut cmd = vec!["/git ship".to_string()];
        for (on, f) in [(commit, "--commit"), (has("--no-pr"), "--no-pr"), (push, "--push")] {
            if on {
                cmd.push(f.to_string());
            }
        }
        cmd.extend(base.clone());
        cmd.push("--go".into());
        if let Some(m) = &message {
            cmd.push(format!("--message {m}"));
        }
        let label = if pr { "Open the pull request" } else if commit && push { "Commit and push" } else if commit { "Commit" } else { "Push" };
        return Ok(out(text, vec![suggest(&cmd.join(" "), label)]));
    }
    // Step by step; a step that fails ends it, and says what already happened (nothing is undone).
    let mut done: Vec<String> = vec![];
    let stopped = |done: &[String], why: String| {
        Ok(out(format!("{}Stopped: {why}{}", done.iter().map(|d| format!("✓ {d}\n")).collect::<String>(), if done.is_empty() { "" } else { "\nWhat's done above stays done." }), vec![refresh(&["git", "tasks", "files"])]))
    };
    if let Some(n) = &new_branch {
        if let Err(e) = crate::git::create(rt, n, None).await {
            return stopped(&done, e.message);
        }
        done.push(format!("Created **{n}**"));
    }
    for t in &apply {
        match task(c, &format!("apply {}", t.id)).await {
            Ok(r) if r.effects.iter().any(|e| e["type"] == "confirm") => return stopped(&done, r.reply),
            Ok(_) => done.push(format!("Applied {}", t.id)),
            Err(e) => return stopped(&done, e.message),
        }
    }
    if commit && crate::git::status(ctx, rt).await.is_ok_and(|s| s.dirty) {
        let msg = message.unwrap_or_else(|| "KOY: commit from chat".to_string());
        match crate::git::commit(rt, &msg).await {
            Ok(h) => done.push(format!("Committed {}", take(&h.unwrap_or_default(), 7))),
            Err(e) => return stopped(&done, e.message),
        }
    }
    let last = if pr {
        match crate::pulls::open_pull_request(ctx, rt, base, None, None).await {
            Ok(r) if r["opened"] == "browser" => format!("Pushed **{}**. [Open the pull request on GitHub]({}) and click **Create pull request**{}", js_str(&r["head"]), js_str(&r["url"]), r["reason"].as_str().map(|x| format!(": {x}.")).unwrap_or_else(|| ".".into())),
            Ok(r) => format!("{}: [pull request #{}]({}), **{}** → **{}**. KOY never merges it; review and merge on GitHub.", if r["opened"] == "existing" { "Already open" } else { "Opened" }, r["number"], js_str(&r["url"]), js_str(&r["head"]), js_str(&r["base"])),
            Err(e) => return stopped(&done, e.message),
        }
    } else if push {
        match crate::git::sync(ctx, rt).await {
            Ok(_) => format!("Pushed **{}** to origin.", crate::git::current_branch(rt).await.unwrap_or_default()),
            Err(e) => return stopped(&done, e.message),
        }
    } else {
        "Your commits are local: push when you're ready.".to_string()
    };
    Ok(out(format!("{}{last}", done.iter().map(|d| format!("✓ {d}\n")).collect::<String>()), vec![refresh(&["git", "tasks", "files"])]))
}

/// `/git …` — the whole Git command line from chat. Read-only commands run at once; anything else that changes the
/// repository asks you first. Credential dumps never run.
async fn git(c: &Cmd<'_>, rest: &str) -> ApiResult<Out> {
    let (ctx, rt) = (c.ctx, c.rt);
    let (sub, arg) = split(if rest.is_empty() { "status" } else { rest });
    match sub.as_str() {
        "status" if arg.is_empty() => {
            let s = crate::git::status(ctx, rt).await?;
            if !s.is_repo {
                return Ok(out("This project is not a Git repository.", vec![]));
            }
            let auth = match s.remote_auth.as_deref() {
                Some("github") => Some("GitHub sign-in"),
                Some("git") => Some("this computer's Git credentials"),
                _ => None,
            };
            let up = s.upstream.as_ref().map(|u| format!(" → {u}{}", if s.ahead > 0 || s.behind > 0 { format!(" (↑{} ↓{})", s.ahead, s.behind) } else { String::new() })).unwrap_or_default();
            let files = if s.dirty {
                format!("{} changed file(s):\n{}", s.files.len(), s.files.iter().map(|f| format!("- {} {} (+{} −{})", f.status, f.path, f.additions, f.deletions)).collect::<Vec<_>>().join("\n"))
            } else {
                "working tree clean".into()
            };
            return Ok(out(format!("On **{}**{up} — {files}.{}", s.branch.unwrap_or_default(), auth.map(|a| format!("\n_Push / pull use {a}._")).unwrap_or_default()), vec![]));
        }
        "branch" if arg.is_empty() => {
            let bs = crate::git::branches(ctx, rt).await;
            let s = bs.iter().map(|b| format!("{} {}{}{}", if b.current { "●" } else { "○" }, b.name, if b.protected { " (protected)" } else { "" }, if b.remote { " (remote)" } else { "" })).collect::<Vec<_>>().join("\n");
            return Ok(out(if s.is_empty() { "No branches.".into() } else { s }, vec![]));
        }
        "checkout" | "switch" => {
            let name = crate::re!(r"^-c\s+").replace(&arg, "").into_owned();
            if !name.is_empty() && !name.starts_with('-') {
                if crate::re!(r"^-c\s+").is_match(&arg) {
                    crate::git::create(rt, &name, None).await?;
                    return Ok(out(format!("Created and switched to **{name}**."), vec![refresh(&["git"])]));
                }
                return match crate::git::checkout(ctx, rt, &name, None, false).await {
                    Ok(r) => Ok(out(
                        format!("Switched to **{}**.{}", js_str(&r["branch"]), r["notice"].as_str().map(|n| format!(" {n}")).unwrap_or_default()),
                        vec![refresh(&["git"])],
                    )),
                    Err(e) if e.code == "DIRTY_TREE" => Ok(out("You have uncommitted changes — choose Stash & switch, Discard & switch, or Cancel.", vec![json!({ "type": "open-branch-switch", "target": name })])),
                    Err(e) => Err(e),
                };
            }
        }
        "create" => {
            crate::git::create(rt, &arg, None).await?;
            return Ok(out(format!("Created and switched to **{arg}**."), vec![refresh(&["git"])]));
        }
        "rename" => {
            let mut w = arg.split_whitespace();
            let (Some(f), Some(t)) = (w.next(), w.next()) else { return Ok(out("Usage: `/git rename <branch> <new name>`", vec![])) };
            crate::git::rename(rt, f, t).await?;
            return Ok(out(format!("Renamed **{f}** → **{t}**."), vec![refresh(&["git"])]));
        }
        "delete" => {
            if crate::git::is_protected_branch(&arg) {
                return Ok(out(format!("⚠ \"{arg}\" is protected and can't be deleted."), vec![]));
            }
            if Some(arg.as_str()) == crate::git::current_branch(rt).await.as_deref() {
                return Ok(out(format!("⚠ \"{arg}\" is the current branch — switch to another branch first."), vec![]));
            }
            return Ok(out(format!("Delete branch **{arg}**?"), vec![confirm(&format!("Delete branch \"{arg}\"? This can't be undone."), "DELETE", &format!("/git/branches/{}", enc(&arg)), None)]));
        }
        "commit" => {
            let m = crate::re!(r#"^(?:-a\s+)?(?:-m\s+)?(?:"([^"]*)"|'([^']*)'|([\s\S]*))$"#).captures(&arg);
            let msg = m.and_then(|m| m.get(1).or(m.get(2)).or(m.get(3)).map(|x| x.as_str().trim().to_string())).filter(|s| !s.is_empty()).unwrap_or_else(|| "KOY: commit from chat".into());
            let r = crate::git::commit(rt, &msg).await?;
            return Ok(out(format!("Committed {}.", take(&r.unwrap_or_default(), 7)), vec![refresh(&["git"])]));
        }
        "push" => {
            if crate::re!(r"--force\b|-f\b").is_match(&arg) {
                return Ok(out("⚠ KOY never force-pushes. Run it in a terminal if you really mean to rewrite the remote branch.", vec![]));
            }
            crate::git::sync(ctx, rt).await?;
            return Ok(out(format!("Pushed **{}** to origin.", crate::git::current_branch(rt).await.unwrap_or_default()), vec![refresh(&["git"])]));
        }
        "ship" => return ship(c, &arg).await,
        "pr" => {
            // `/git pr [base] [-- title]`: push this branch and open a pull request.
            let mut parts = crate::re!(r"\s+--\s+").splitn(&arg, 2);
            let base = parts.next().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
            let title = parts.next().map(str::to_string);
            let r = crate::pulls::open_pull_request(ctx, rt, base, title, None).await?;
            return Ok(if r["opened"] == "browser" {
                out(
                    format!(
                        "Pushed **{}**. [Open the pull request on GitHub]({}) ({} → {}) and click **Create pull request** — {}",
                        js_str(&r["head"]),
                        js_str(&r["url"]),
                        js_str(&r["head"]),
                        js_str(&r["base"]),
                        r["reason"].as_str().map(|x| format!("{x}.")).unwrap_or_else(|| "sign in to GitHub in KOY to open it in one step.".into())
                    ),
                    vec![],
                )
            } else {
                out(
                    format!(
                        "{}: [pull request #{}]({}) — **{}** → **{}**. KOY never merges it; review and merge on GitHub.",
                        if r["opened"] == "existing" { "Already open" } else { "Opened" },
                        r["number"],
                        js_str(&r["url"]),
                        js_str(&r["head"]),
                        js_str(&r["base"])
                    ),
                    vec![refresh(&["git"])],
                )
            });
        }
        "pull" => {
            let r = crate::git::pull(ctx, rt).await?;
            let o = js_str(&r["output"]);
            let t = crate::util::tail(&o, 3000);
            return Ok(out(format!("Pulled (fast-forward).\n```\n{}\n```", if t.is_empty() { "Already up to date." } else { t }), vec![refresh(&["git", "files"])]));
        }
        "fetch" => {
            let r = crate::git::fetch(ctx, rt).await?;
            return Ok(out(format!("Fetched.\n```\n{}\n```", crate::util::tail(&js_str(&r["output"]), 3000)), vec![refresh(&["git"])]));
        }
        "log" if arg.is_empty() || crate::re!(r"^-?\d+$").is_match(&arg) => {
            let n = arg.replace('-', "").parse::<usize>().ok().filter(|n| *n > 0).unwrap_or(10).min(50);
            let l = crate::git::log(rt, n).await;
            return Ok(out(if l.is_empty() { "No commits yet.".into() } else { l.iter().map(|x| format!("- {x}")).collect::<Vec<_>>().join("\n") }, vec![]));
        }
        "" | "help" => return Ok(out(HELP_GIT, vec![])),
        _ => {}
    }
    // Everything else: the git command line itself.
    let args = git_args(rest);
    let line = format!("git {}", args.iter().map(|a| if crate::re!(r#"[\s"']"#).is_match(a) { format!("\"{}\"", a.replace('"', "\\\"")) } else { a.clone() }).collect::<Vec<_>>().join(" "));
    let why = crate::tools::denied_reason(&line);
    if why.is_some() || crate::re!(r"(?i)^(credential|config\b.*\b(credential|token|password|url\..*insteadof))").is_match(&args.join(" ")) {
        return Ok(out(format!("⚠ `{line}` isn't run from chat ({}).", why.unwrap_or("credential access")), vec![]));
    }
    if args.first().is_some_and(|a| a == "clone" || a == "init") {
        return Ok(out(format!("Use Explorer → **Clone from GitHub…** or **Open folder…** for `git {}`.", args[0]), vec![]));
    }
    let head_n = if args.first().is_some_and(|a| a == "stash" || a == "config") { 2 } else { 1 };
    let head = args.iter().take(head_n).cloned().collect::<Vec<_>>().join(" ");
    let tag_write = args.first().is_some_and(|a| a == "tag") && args.len() > 1 && !crate::re!(r"^(-l|--list|-n)").is_match(&args[1]);
    if git_read(&head) && !git_writes(&args[1..].join(" ")) && !tag_write {
        let r = crate::git::read_only(rt, &args).await?;
        let tr = crate::tools::ToolResult { stdout: r.stdout, stderr: r.stderr, code: r.code, needs_confirmation: false };
        return Ok(out(command_reply(&line, &tr, &format!("**{}**", rt.name())), vec![]));
    }
    // Changes the repository: you confirm it first (destructive ones say so).
    let danger = crate::re!(r"\b(reset\s+--hard|clean\b.*-[a-z]*f|checkout\s+--\s|restore\b|stash\s+(drop|clear)|branch\s+-D|rebase|filter-branch|update-ref\s+-d)\b").is_match(&line);
    Ok(out(
        format!("`{line}` changes the repository — confirm to run it in **{}**.{}", rt.name(), if danger { " ⚠ It can discard work that is not committed." } else { "" }),
        vec![confirm(&format!("Run `{line}` in {}?{}", rt.root_str(), if danger { "\n\nThis can discard uncommitted work." } else { "" }), "POST", &format!("/chat/sessions/{}/run", c.sid), Some(json!({ "command": line })))],
    ))
}

fn need_shell(c: &Cmd<'_>) -> Option<Out> {
    let key = crate::connections::shell_key(c.ctx);
    if crate::connections::is_connected(c.ctx, key) {
        return None;
    }
    let label = if key == "powershell" { "PowerShell" } else { "Terminal" };
    Some(out(format!("⚠ Connect **{label}** in Connections → App connectors to run commands or edit files from Chat."), vec![json!({ "type": "open-app-connect", "appKey": key })]))
}

/// `/run <command>` runs in the open project folder. Safe-list commands run straight away; anything else asks first; the
/// deny-list never runs. "the tests" / "lint" / "build" become this project's own command. `/run @t-3 <command>` runs
/// inside a task's worktree.
async fn run_cmd(c: &Cmd<'_>, rest: &str) -> ApiResult<Out> {
    let (ctx, rt) = (c.ctx, c.rt);
    if let Some(b) = need_shell(c) {
        return Ok(b);
    }
    if rest.is_empty() {
        return Ok(out("Usage: `/run <command>` — e.g. `/run npm test`, `/run the tests`, or `/run @t-3 npm test` inside a task worktree", vec![]));
    }
    if let Some(m) = crate::re!(r"^@(t-\d+)\s+([\s\S]+)$").captures(rest) {
        let t = crate::tasks::find(rt, &m[1]);
        let Some(t) = t.filter(|t| t.worktree.is_some()) else { return Ok(out(format!("⚠ {} has no worktree (it isn't running).", &m[1]), vec![])) };
        let r = crate::tools::shell(ctx, rt, &t, &m[2], "chat", c.meta).await?;
        return Ok(out(command_reply(&m[2], &r, &format!("**{}**'s worktree", t.id)), vec![]));
    }
    let allowed = rt.store.read(|d| d.allowed_runs.clone().unwrap_or_default());
    if rest == "allowed" {
        return Ok(out(
            if allowed.is_empty() {
                "No commands are always allowed in this project.".into()
            } else {
                format!("Always allowed in **{}**:\n{}\n\nStop one with `/run forget <command>`.", rt.name(), allowed.iter().map(|x| format!("- `{x}`")).collect::<Vec<_>>().join("\n"))
            },
            vec![],
        ));
    }
    if let Some(f) = crate::re!(r"^forget\s+([\s\S]+)$").captures(rest) {
        let cmd = f[1].trim().to_string();
        let removed = rt.store.write(|d| {
            let list = d.allowed_runs.get_or_insert_with(Vec::new);
            let before = list.len();
            list.retain(|x| x != &cmd);
            before != list.len()
        });
        return Ok(out(if removed { format!("`{cmd}` asks for confirmation again.") } else { format!("`{cmd}` wasn't always allowed.") }, vec![]));
    }
    let command = crate::chat_context::project_run_command(rt, rest).unwrap_or_else(|| rest.to_string());
    let always = allowed.contains(&command);
    let r = crate::tools::in_project(ctx, rt, &command, "chat", always, &crate::tools::package_scripts(&rt.root()), c.meta).await?;
    if r.needs_confirmation {
        let mut eff = confirm(&format!("Run `{command}` in {}?", rt.root_str()), "POST", &format!("/chat/sessions/{}/run", c.sid), Some(json!({ "command": command })));
        eff["remember"] = json!({ "label": "Always allow this exact command in this project", "field": "always" });
        return Ok(out(format!("`{command}` isn't on the safe list (tests, lint, build, git status …). Confirm to run it in **{}**.", rt.name()), vec![eff]));
    }
    Ok(out(command_reply(&command, &r, &format!("**{}**", rt.name())), vec![refresh(&["git", "files"])]))
}

/// Parse `--flag value` / `--flag "quoted value"` options; the rest is free text.
pub fn parse_flags(input: &str) -> (std::collections::BTreeMap<String, String>, String) {
    let mut flags = std::collections::BTreeMap::new();
    let mut text = vec![];
    let tokens = git_args(input);
    let mut i = 0;
    while i < tokens.len() {
        let t = &tokens[i];
        if crate::re!(r"^--[a-z][\w-]*$").is_match(t) {
            match tokens.get(i + 1) {
                Some(next) if !crate::re!(r"^--[a-z]").is_match(next) => {
                    flags.insert(t[2..].to_string(), next.clone());
                    i += 1;
                }
                _ => {
                    flags.insert(t[2..].to_string(), "true".to_string());
                }
            }
        } else {
            text.push(t.clone());
        }
        i += 1;
    }
    (flags, text.join(" "))
}

/// `/troubleshoot [<issue> | security]` — the agents collect, analyze and fix a GitHub issue, a scan's problems or the
/// project's known vulnerabilities.
async fn troubleshoot(c: &Cmd<'_>, rest: &str) -> ApiResult<Out> {
    let (ctx, rt) = (c.ctx, c.rt);
    let (mut flags, text) = parse_flags(rest);
    let n = flags.get("issue").cloned().unwrap_or(text).trim().trim_start_matches('#').to_string();
    if crate::re!(r"(?i)^(security|vulns?|vulnerabilities|audit)$").is_match(&n) {
        flags.insert("security".into(), "1".into());
        let run = crate::loops::start(ctx, rt, "troubleshoot", "Fix known vulnerabilities", flags, Some(c.sid.to_string()), c.meta).await?;
        let src = if crate::github::signed_in(ctx) { " (npm audit and Dependabot alerts)" } else { " (npm audit; sign in to GitHub to include Dependabot alerts)" };
        return Ok(out(format!("Started **{}** — checking for known vulnerabilities{src}. Fixable ones go to the agents; low or unfixable ones are waived.", run.id), vec![refresh(&["tasks", "agents"])]));
    }
    // No issue: scan this project (its checks and risks) — no GitHub needed.
    if n.is_empty() {
        let run = crate::loops::start(ctx, rt, "troubleshoot", "", flags, Some(c.sid.to_string()), c.meta).await?;
        return Ok(out(format!("Started **{}** — scanning this project (tests, lint, typecheck, build, risks). The Troubleshooter takes over if anything is wrong.", run.id), vec![refresh(&["tasks", "agents"])]));
    }
    if !n.chars().all(|c| c.is_ascii_digit()) {
        return Ok(out("Usage: `/troubleshoot` (scan this project) or `/troubleshoot <issue number>` — e.g. `/troubleshoot 12` (see `/issues`)", vec![]));
    }
    // The loop starts by reading the issue and its CI logs: without GitHub it could only fail later.
    if !crate::github::signed_in(ctx) {
        return Ok(out(
            "⚠ `/troubleshoot <issue>` reads the issue and its CI logs from GitHub — sign in to GitHub first (Connections → GitHub), then run it again. `/troubleshoot` on its own scans this project without GitHub.",
            vec![json!({ "type": "navigate", "to": "connections" })],
        ));
    }
    flags.insert("issue".into(), n.clone());
    let run = crate::loops::start(ctx, rt, "troubleshoot", "", flags, Some(c.sid.to_string()), c.meta).await?;
    Ok(out(format!("Started **{}** (`/troubleshoot {n}`). Progress appears here; tasks show in Tasks.", run.id), vec![refresh(&["tasks", "agents"])]))
}

/// `/audit [quick|standard] [path…] [--in-repo] [--budget n]` — CyberSecurity's security audit. It costs agent runs and
/// tokens, so it shows the estimate and starts only once you confirm. `/audit list`, `/audit cancel <id>`.
async fn audit(c: &Cmd<'_>, rest: &str) -> ApiResult<Out> {
    use crate::security::audit::Profile;
    let (ctx, rt) = (c.ctx, c.rt);
    let (sub, arg) = split(rest);
    if sub == "list" || sub == "status" {
        let runs = crate::security::audit_run::list(ctx, rt);
        if runs.is_empty() {
            return Ok(out("No security audit yet — `/audit` starts a quick one (it shows the cost first).", vec![]));
        }
        let lines: Vec<String> = runs.iter().take(8).map(|r| format!("- **{}** ({}) {} — {} · `{}`", js_str(&r["id"]), js_str(&r["profile"]), js_str(&r["status"]), js_str(&r["tally"]), js_str(&r["outputDir"]))).collect();
        return Ok(out(format!("Security audits:\n{}", lines.join("\n")), vec![]));
    }
    if sub == "cancel" {
        let id = arg.trim();
        let r = crate::security::audit_run::cancel(ctx, rt, id).await?;
        return Ok(out(format!("**{}** stopped — {}. What it finished is in its report.", js_str(&r["id"]), js_str(&r["status"])), vec![refresh(&["tasks"])]));
    }
    let (flags, text) = parse_flags(rest);
    let mut words: Vec<String> = text.split_whitespace().map(str::to_string).collect();
    let profile = match words.first().and_then(|w| Profile::parse(w).filter(|_| ["quick", "standard"].contains(&w.to_lowercase().as_str()))) {
        Some(p) => {
            words.remove(0);
            p
        }
        None => Profile::Quick,
    };
    // `--in-repo src` reads as the flag and a path.
    let in_repo = flags.get("in-repo").map(|v| {
        if !["true", "false", "on", "off", "yes", "no"].contains(&v.as_str()) {
            words.push(v.clone());
        }
        !["false", "off", "no"].contains(&v.as_str())
    }).unwrap_or(false);
    let mut paths: Vec<String> = words;
    paths.extend(c.mentions.iter().cloned());
    let budget = flags.get("budget").and_then(|b| b.parse::<u32>().ok()).filter(|b| *b >= 1);
    let e = crate::security::audit_run::estimate(ctx, rt, profile, &paths)?;
    let mut body = json!({ "profile": profile.name(), "paths": crate::security::audit_run::scope(rt, &paths)?, "inRepo": in_repo, "sessionId": c.sid, "confirm": true });
    if let Some(b) = budget {
        body["budget"] = json!(b);
    }
    let other = if profile == Profile::Quick { "standard" } else { "quick" };
    let rest_paths = if paths.is_empty() { String::new() } else { format!(" {}", paths.join(" ")) };
    Ok(out(
        format!(
            "**Security audit ({})** — {}\n\nNothing runs until you confirm. Output: KOY's data folder{} — REPORT.md, FINDINGS-DETAIL.md, NEEDS-VALIDATION.md, findings.json and the coverage ledger.",
            profile.name(),
            e["text"].as_str().unwrap_or(""),
            if in_repo { " and docs/security/run-<N>/ (it must be git-ignored)" } else { ", outside the repository" }
        ),
        vec![confirm(&format!("Start the security audit?\n\n{}", e["text"].as_str().unwrap_or("")), "POST", "/security/audits", Some(body)), suggest(&format!("/audit {other}{rest_paths}"), &format!("{} audit instead", if other == "quick" { "Quick" } else { "Standard" }))],
    ))
}

/// `/improve [--auto-merge off] [--github off]` — the self-improvement loop.
async fn improve(c: &Cmd<'_>, rest: &str) -> ApiResult<Out> {
    let ctx = c.ctx;
    let (flags, _) = parse_flags(rest);
    let auto_off = flags.get("auto-merge").is_some_and(|v| v == "off");
    let run = crate::loops::start(ctx, c.rt, "improve", "", flags, Some(c.sid.to_string()), c.meta).await?;
    let usage = if crate::settings::get(ctx).telemetry_consent == Some(true) { "your usage" } else { "no usage (sharing is off in Settings → Privacy)" };
    let web = if crate::connections::is_connected(ctx, "browser") { "the Researcher reads the web through your browser" } else { "the Researcher works offline (connect Connections → Browser for the web)" };
    Ok(out(
        format!(
            "Started **{}** — collecting signals ({usage}, GitHub issues, vulnerabilities); {web}. Explore's Product Owner ranks docs/BACKLOG.md and its Business Analyst specifies features with mockups for you to approve; low-risk fixes {}.",
            run.id,
            if auto_off { "wait for your approval" } else { "are committed once their checks pass" }
        ),
        vec![refresh(&["tasks", "agents"])],
    ))
}

/// `/issues` — open `koy-troubleshoot` issues for this project, each with a Troubleshoot button.
async fn issues(c: &Cmd<'_>, rest: &str) -> ApiResult<Out> {
    let repo = if rest.trim().is_empty() { crate::issues::repo_for(c.ctx, Some(c.rt)).await } else { rest.trim().to_string() };
    let list = crate::github::request(c.ctx, "GET", &format!("/repos/{repo}/issues?state=open&labels=koy-troubleshoot&per_page=15"), None, false).await?;
    let items: Vec<Value> = list.as_array().cloned().unwrap_or_default().into_iter().filter(|i| i["pull_request"].is_null()).collect();
    if items.is_empty() {
        return Ok(out(format!("No open `koy-troubleshoot` issues in **{repo}**."), vec![]));
    }
    let lines: Vec<String> = items
        .iter()
        .map(|i| format!("- #{} {} ({})", i["number"], js_str(&i["title"]), i["labels"].as_array().map(|l| l.iter().map(|x| js_str(&x["name"])).collect::<Vec<_>>().join(", ")).unwrap_or_default()))
        .collect();
    Ok(out(format!("Open issues in **{repo}**:\n{}", lines.join("\n")), items.iter().take(4).map(|i| suggest(&format!("/troubleshoot {}", i["number"]), &format!("Troubleshoot #{}", i["number"]))).collect()))
}

/// `/loop list | status [id] | continue <id> [notes] | cancel <id>`
async fn loop_cmd(c: &Cmd<'_>, rest: &str) -> ApiResult<Out> {
    let (ctx, rt) = (c.ctx, c.rt);
    let (sub, arg) = split(rest);
    let runs = crate::loops::list(rt);
    let fmt = |r: &LoopRun| {
        let steps: Vec<String> = r
            .steps
            .iter()
            .map(|s| {
                let icon = match s.status.as_str() {
                    "pending" => "○",
                    "running" => "◐",
                    "waiting" => "⏸",
                    "done" => "●",
                    "failed" => "✖",
                    _ => "–",
                };
                format!("  {icon} {}{}{}", s.label, if s.round > 1 { format!(" (round {})", s.round) } else { String::new() }, s.task_id.as_ref().map(|t| format!(" · {t}")).unwrap_or_default())
            })
            .collect();
        format!("**{}** `{}` · {} — {}\n{}", r.id, r.command, r.status, r.message, steps.join("\n"))
    };
    if sub.is_empty() || sub == "list" {
        return Ok(out(if runs.is_empty() { "No loop runs yet — start one with `/troubleshoot <issue number>`.".to_string() } else { runs.iter().take(10).map(fmt).collect::<Vec<_>>().join("\n\n") }, vec![]));
    }
    let mut words = arg.split_whitespace();
    let id = words.next();
    let note = words.collect::<Vec<_>>().join(" ");
    let target = match id {
        Some(id) => runs.iter().find(|r| r.id.to_lowercase() == id.to_lowercase()),
        None => runs.iter().find(|r| ["running", "awaiting-input"].contains(&r.status.as_str())),
    };
    let Some(target) = target.cloned() else { return Ok(out(format!("No loop run \"{}\" — see `/loop list`.", id.unwrap_or("")), vec![])) };
    match sub.as_str() {
        "status" => Ok(out(fmt(&target), vec![])),
        "continue" => Ok(out(format!("Continuing **{}**.", crate::loops::continue_run(ctx, rt, &target.id, &note).await?.id), vec![])),
        "cancel" => Ok(out(format!("Cancelled **{}**.", crate::loops::cancel(ctx, rt, &target.id).await?.id), vec![])),
        _ => Ok(out("Usage: `/loop list | status [id] | continue <id> [notes] | cancel <id>`", vec![])),
    }
}

/// `/pipeline` — the project's pipelines (koy.yaml) · `/pipeline <name> [--only step] [--from step]` runs one.
async fn pipeline(c: &Cmd<'_>, rest: &str) -> ApiResult<Out> {
    let (ctx, rt) = (c.ctx, c.rt);
    let (flags, text) = parse_flags(rest);
    let name = text.trim().to_string();
    if name.is_empty() {
        let ps = crate::pipelines::list(ctx, rt);
        if ps.is_empty() {
            return Ok(out("This project has no pipelines. Add them to `koy.yaml`:\n```yaml\npipelines:\n  release:\n    description: Beta first, then production\n    steps:\n      - { id: checks, name: Tests, run: npm test, agent: quality }\n```", vec![]));
        }
        let text = ps
            .iter()
            .map(|p| {
                format!(
                    "**{}**{}{}\n{}",
                    p.name,
                    if p.description.is_empty() { String::new() } else { format!(" — {}", p.description) },
                    if p.approved { "" } else { " _(not approved yet)_" },
                    p.steps.iter().enumerate().map(|(i, s)| format!("  {}. {} — `{}`", i + 1, s.name, s.run)).collect::<Vec<_>>().join("\n")
                )
            })
            .collect::<Vec<_>>()
            .join("\n\n");
        return Ok(out(text, ps.iter().map(|p| suggest(&format!("/pipeline {}", p.name), &format!("Run {}", p.name))).collect()));
    }
    let p = crate::pipelines::get(ctx, rt, &name)?;
    let approve = flags.get("approve").is_some_and(|v| v == "true");
    if !p.approved && !approve {
        let mut body = json!({ "only": flags.get("only"), "from": flags.get("from"), "sessionId": c.sid, "approve": true });
        if body["only"].is_null() {
            body.as_object_mut().unwrap().remove("only");
        }
        if body["from"].is_null() {
            body.as_object_mut().unwrap().remove("from");
        }
        return Ok(out(
            format!(
                "**{name}** runs these commands in **{}**, each as a task:\n{}\n\nApprove once (and again whenever koy.yaml changes them).",
                rt.name(),
                p.steps.iter().enumerate().map(|(i, s)| format!("{}. {} — `{}`", i + 1, s.name, s.run)).collect::<Vec<_>>().join("\n")
            ),
            vec![confirm(&format!("Run the \"{name}\" pipeline? It runs:\n{}", p.steps.iter().map(|s| format!("• {}", s.run)).collect::<Vec<_>>().join("\n")), "POST", &format!("/pipelines/{}/run", enc(&name)), Some(body))],
        ));
    }
    let run = crate::pipelines::start(ctx, rt, &name, approve, flags.get("only").cloned(), flags.get("from").cloned(), Some(c.sid.to_string()), c.meta)?;
    Ok(out(format!("Started **{}** — progress appears here; each step is a task in Tasks.", run.id), vec![refresh(&["tasks"])]))
}

/// `/aiops` — GitHub Actions for this branch's commit · `/aiops watch [ref]` — watch a commit.
async fn aiops(c: &Cmd<'_>, rest: &str) -> ApiResult<Out> {
    let (ctx, rt) = (c.ctx, c.rt);
    let (sub, arg) = split(rest);
    if sub == "watch" {
        let label = if arg.is_empty() { crate::git::current_branch(rt).await.unwrap_or_else(|| "HEAD".into()) } else { arg.clone() };
        let t = crate::aiops::watch(ctx, rt, crate::aiops::WatchOpts {
            r#ref: Some(if arg.is_empty() { "HEAD".into() } else { arg.clone() }),
            sha: None,
            label: Some(label),
            timeout_min: None,
            session_id: Some(c.sid.to_string()),
            parent_id: None,
        }, c.meta)
        .await?;
        return Ok(out(format!("AIOps is watching **{}** on GitHub — {}. It reports here when the workflows finish.", if arg.is_empty() { "HEAD" } else { &arg }, t.id), vec![refresh(&["tasks"])]));
    }
    let sha = crate::aiops::sha(rt, "HEAD").await?;
    let runs = crate::aiops::runs(ctx, rt, Some(&sha), None).await?;
    let watching: Vec<Task> = rt.store.read(|d| d.tasks.iter().filter(|t| t.role == "aiops" && t.status == "running" && t.goal.starts_with("Watch GitHub")).cloned().collect());
    let mut lines = vec![format!("**GitHub Actions for {} @ {}**", crate::git::current_branch(rt).await.unwrap_or_else(|| "HEAD".into()), take(&sha, 7))];
    if runs.is_empty() {
        lines.push("- no workflow runs for this commit (not pushed yet?)".into());
    }
    for r in &runs {
        let done = r.status == "completed";
        let ok = ["success", "skipped", "neutral"].contains(&r.conclusion.as_deref().unwrap_or(""));
        lines.push(format!("- {} [{}]({}) — {}", if done { if ok { "✓" } else { "✖" } } else { "◐" }, r.name, r.url, if done { r.conclusion.clone().unwrap_or_default() } else { r.status.clone() }));
    }
    if !watching.is_empty() {
        lines.push(String::new());
        lines.push(format!("Watching: {}", watching.iter().map(|t| format!("{} {}", t.id, t.goal.trim_start_matches("Watch GitHub for "))).collect::<Vec<_>>().join(" · ")));
    }
    Ok(out(lines.join("\n"), vec![suggest("/aiops watch", "Watch this commit")]))
}

/// `/jira` — status · `/jira pull` (tickets → draft tasks, then sync) · `/jira sync` (statuses both ways).
async fn jira(c: &Cmd<'_>, rest: &str) -> ApiResult<Out> {
    let (ctx, rt) = (c.ctx, c.rt);
    let s = crate::jira::status(ctx);
    if s["connected"] != true {
        return Ok(out("Jira is not connected — Connections → App connectors → **Jira** → Connect (opens the Atlassian sign-in page).", vec![json!({ "type": "navigate", "to": "connections" })]));
    }
    let sub = rest.trim().to_lowercase();
    let ids = || rt.store.read(|d| d.jira_links.as_ref().map(|l| l.keys().cloned().collect::<Vec<_>>()).unwrap_or_default());
    if sub == "pull" || sub == "sync" {
        let r = if sub == "pull" { crate::jira::pull(ctx, rt).await? } else { json!({ "created": [], "linked": ids().len() }) };
        for id in ids() {
            crate::jira::sync_task(ctx, rt, &id).await;
        }
        let created = r["created"].as_array().cloned().unwrap_or_default();
        let linked = r["linked"].as_u64().unwrap_or(0);
        let first = if created.is_empty() {
            "No new tickets.".to_string()
        } else {
            format!("Pulled {} ticket{} as draft tasks:\n{}", created.len(), crate::util::plural(created.len()), created.iter().map(|c| format!("- **{}** → {}", js_str(&c["key"]), js_str(&c["taskId"]))).collect::<Vec<_>>().join("\n"))
        };
        return Ok(out(
            format!("{first}\n{linked} linked ticket{} in sync with Jira. Launch a draft (or move its ticket to In Progress in Jira) to start it.", crate::util::plural(linked as usize)),
            vec![refresh(&["tasks"])],
        ));
    }
    let links: Vec<(String, JiraLink)> = rt.store.read(|d| d.jira_links.clone().unwrap_or_default().into_iter().collect());
    let mut lines = vec![format!(
        "Jira: **{}**{} · tickets: `{}`",
        js_str(&s["site"]["name"]),
        s["account"].as_str().map(|a| format!(" as {a}")).unwrap_or_default(),
        js_str(&s["jql"])
    )];
    for (id, l) in links.iter().rev().take(15).rev() {
        let st = rt.store.read(|d| d.task(id).map(|t| t.status.clone())).unwrap_or_else(|| "removed".into());
        lines.push(format!("- **{}** ↔ {id} ({st})", l.key));
    }
    lines.push("Use `/jira pull` for new tickets, `/jira sync` to sync statuses now.".into());
    Ok(out(lines.join("\n"), vec![]))
}

/// `/feedback <text>` — to KOY's feedback service (signed in with KOY ID): an item on the KOY products board.
async fn feedback(c: &Cmd<'_>, rest: &str) -> ApiResult<Out> {
    if rest.is_empty() {
        return Ok(out("Usage: `/feedback <text>` — it goes to the KOY team (only your text, the KOY IDE version and your OS — never code or prompts), and you get a thank-you email", vec![]));
    }
    let r = crate::feedback::submit(c.ctx, rest, None, Some(&c.rt.root_str())).await?;
    Ok(out(format!("Thank you! Your feedback reached the KOY team (reference **{}**).", js_str(&r["ref"])), vec![]))
}

fn llm_provider(c: &Cmd<'_>, rest: &str) -> ApiResult<Out> {
    let ctx = c.ctx;
    let (sub, arg) = split(if rest.is_empty() { "status" } else { rest });
    match sub.as_str() {
        "status" => {
            let s = crate::models::list_providers(ctx)
                .iter()
                .map(|p| format!("- **{}** — {}{}", p.name, p.status, if p.kind == "cloud" { format!(" · transfer {}", if p.data_transfer_allowed == Some(true) { "allowed" } else { "blocked" }) } else { " · local".into() }))
                .collect::<Vec<_>>()
                .join("\n");
            Ok(out(if s.is_empty() { "No providers connected.".into() } else { s }, vec![]))
        }
        "add" => {
            let t = arg.to_lowercase();
            if PROVIDER_TYPES.contains(&t.as_str()) {
                Ok(out(
                    format!("Opening the add-provider form for {t} — its API key goes in the terminal next (`afliz secret set provider:{t}`), never in chat."),
                    vec![json!({ "type": "open-add-provider", "providerType": t })],
                ))
            } else {
                Ok(out(format!("Provider types: {}", PROVIDER_TYPES.join(", ")), vec![]))
            }
        }
        "remove" => {
            let Some(p) = crate::models::find_provider(ctx, &arg) else { return Ok(out(format!("No provider matches \"{arg}\"."), vec![])) };
            let w = crate::models::removal_warning_for(ctx, &p.id)?;
            let msg = w.as_ref().and_then(|w| w["message"].as_str().map(str::to_string)).unwrap_or_else(|| format!("Remove {}?", p.name));
            Ok(out(format!("Remove **{}**?", p.name), vec![confirm(&msg, "DELETE", &format!("/providers/{}?confirm=true", p.id), None)]))
        }
        _ => Ok(out("Usage: `/llmprovider [status | add <type> | remove <name>]`", vec![])),
    }
}

fn policy(c: &Cmd<'_>, rest: &str) -> ApiResult<Out> {
    let ctx = c.ctx;
    let (sub, arg) = split(if rest.is_empty() { "status" } else { rest });
    if sub == "status" {
        let s = crate::models::list_providers(ctx)
            .iter()
            .filter(|p| p.kind == "cloud")
            .map(|p| format!("- **{}**: {}", p.name, if p.data_transfer_allowed == Some(true) { "allowed" } else { "blocked" }))
            .collect::<Vec<_>>()
            .join("\n");
        return Ok(out(if s.is_empty() { "No cloud providers connected.".into() } else { s }, vec![]));
    }
    let Some(p) = crate::models::find_provider(ctx, &arg) else { return Ok(out(format!("No provider matches \"{arg}\"."), vec![])) };
    match sub.as_str() {
        "block" => {
            crate::models::set_data_transfer(ctx, &p.id, false, None, c.meta)?;
            Ok(out(format!("Blocked data transfer to **{}** — no request will reach it.", p.name), vec![refresh(&["providers"])]))
        }
        "allow" => Ok(out(
            format!("Allow workspace data to **{}**?", p.name),
            vec![confirm(&format!("Allow KOY to send workspace data (code, file contents, prompts) to {}?", p.name), "PUT", &format!("/providers/{}/data-transfer", p.id), Some(json!({ "allowed": true, "confirm": true })))],
        )),
        _ => Ok(out("Usage: `/policy [status | allow <provider> | block <provider>]`", vec![])),
    }
}

async fn mail(c: &Cmd<'_>, rest: &str) -> ApiResult<Out> {
    let ctx = c.ctx;
    let (sub, arg) = split(if rest.is_empty() { "status" } else { rest });
    let st = crate::mail::status(ctx);
    let client = js_str(&st["client"]);
    let usage = "Usage: `/mail [status | inbox [n] | read <n> | send <to> | <subject> | <body>]`";
    if st["connected"] != true && sub != "status" {
        return Ok(out(format!("⚠ Connect **{client}** in Connections → App connectors to use mail from chat."), vec![json!({ "type": "open-app-connect", "appKey": "mail" })]));
    }
    match sub.as_str() {
        "status" => Ok(out(
            format!(
                "Mail goes through **{client}** on this machine — {}. {}; {}.",
                if st["connected"] == true { "connected" } else { "not connected" },
                if st["canRead"] == true { "Can read the inbox" } else { "Cannot read mail here" },
                if st["canSendDirectly"] == true { "sends directly after you confirm" } else { "opens a compose window for you to send" }
            ),
            vec![],
        )),
        "inbox" => {
            let n = arg.parse::<usize>().ok().filter(|n| *n > 0).unwrap_or(10).clamp(1, 50);
            let list = crate::mail::inbox(ctx, n).await?;
            c.rt.last_inbox.lock().insert(c.sid.to_string(), list.iter().map(|m| js_str(&m["id"])).collect());
            if list.is_empty() {
                return Ok(out("The inbox is empty.", vec![]));
            }
            let lines: Vec<String> = list
                .iter()
                .enumerate()
                .map(|(i, m)| {
                    let subj = js_str(&m["subject"]);
                    let date = m["date"].as_str().map(|d| format!(" · {}", take(d, 16).replace('T', " "))).unwrap_or_default();
                    let snip = js_str(&m["snippet"]);
                    format!(
                        "{}. {}**{}** — {}{date}{}",
                        i + 1,
                        if m["unread"] == true { "**●** " } else { "" },
                        if subj.is_empty() { "(no subject)".into() } else { subj },
                        js_str(&m["from"]),
                        if snip.is_empty() { String::new() } else { format!("\n   {}", take(&snip, 120)) }
                    )
                })
                .collect();
            Ok(out(lines.join("\n") + "\n\nOpen one with `/mail read <number>`.", vec![]))
        }
        "read" => {
            let ids = c.rt.last_inbox.lock().get(c.sid).cloned().unwrap_or_default();
            let id = match arg.parse::<usize>() {
                Ok(i) if i >= 1 => ids.get(i - 1).cloned(),
                _ if !arg.is_empty() => Some(arg.clone()),
                _ => None,
            };
            let Some(id) = id else {
                return Ok(out(if ids.is_empty() { "List the inbox first with `/mail inbox`.".to_string() } else { format!("Pick 1–{} from the last `/mail inbox`.", ids.len()) }, vec![]));
            };
            let m = crate::mail::read(ctx, &id).await?;
            let body = js_str(&m["body"]);
            let body = if body.chars().count() > 4000 { format!("{}\n…(truncated)", take(&body, 4000)) } else { body };
            let subj = js_str(&m["subject"]);
            Ok(out(
                format!("**{}**\nFrom: {}\nTo: {}{}\n\n{body}", if subj.is_empty() { "(no subject)".into() } else { subj }, js_str(&m["from"]), js_str(&m["to"]), m["date"].as_str().map(|d| format!("\nDate: {d}")).unwrap_or_default()),
                vec![],
            ))
        }
        "send" => {
            let parts: Vec<String> = arg.split('|').map(|x| x.trim().to_string()).collect();
            let (to, subject) = (parts.first().cloned().unwrap_or_default(), parts.get(1).cloned().unwrap_or_default());
            let body = parts.get(2..).map(|p| p.join(" | ")).unwrap_or_default();
            if to.is_empty() || subject.is_empty() {
                return Ok(out(usage, vec![]));
            }
            if !crate::re!(r"^[^\s@,;]+@[^\s@,;]+\.[^\s@,;]+(\s*[,;]\s*[^\s@,;]+@[^\s@,;]+\.[^\s@,;]+)*$").is_match(&to) {
                return Ok(out(format!("⚠ \"{to}\" is not a valid email address (separate several with commas)."), vec![]));
            }
            // Never sent from chat directly: the client shows this exact message and sends only after the user confirms.
            Ok(out(
                format!("Ready to send with **{client}** — confirm to send:\n**To:** {to}\n**Subject:** {subject}\n\n{body}"),
                vec![confirm(&format!("Send this email with {client}?\n\nTo: {to}\nSubject: {subject}\n\n{}", take(&body, 600)), "POST", "/mail/send", Some(json!({ "to": to, "subject": subject, "body": body, "confirm": true })))],
            ))
        }
        _ => Ok(out(usage, vec![])),
    }
}

/// `/robot` (KOY Pro): the robots in robot.yaml, or open the robot builder for a goal.
fn robot(c: &Cmd<'_>, rest: &str) -> ApiResult<Out> {
    if crate::account::require(c.ctx, "robotics").is_err() {
        return Ok(out(
            "Robotics is part of KOY Pro: build robots in 3D, try them as virtual robots and save them to `robot.yaml`.",
            vec![json!({ "type": "open-upgrade", "feature": "robotics" })],
        ));
    }
    let (sub, arg) = rest.split_once(char::is_whitespace).map(|(a, b)| (a.to_lowercase(), b.trim().to_string())).unwrap_or((rest.trim().to_lowercase(), String::new()));
    match sub.as_str() {
        "" | "status" => Ok(out(crate::robotics::summary(&c.rt.root()), vec![json!({ "type": "open-robotics", "view": "status" })])),
        "build" => Ok(out(
            if arg.is_empty() { "Describe what the robot is for in the robot builder, or drag parts onto it.".to_string() } else { format!("Building a robot for “{arg}” in the robot builder.") },
            vec![json!({ "type": "open-robotics", "view": "builder", "goal": arg })],
        )),
        "world" | "virtual" => Ok(out("Opening the 3D world: add a virtual robot from the bar at the top, then click it to fit sensors.", vec![json!({ "type": "open-robotics", "view": "world" })])),
        "check" => Ok(out("Opening the 2D check of the same bay.", vec![json!({ "type": "open-robotics", "view": "check" })])),
        other => Ok(out(format!("Unknown `/robot {other}`. Try `/robot`, `/robot build <what it is for>`, `/robot world` or `/robot check`."), vec![])),
    }
}

/// `/report github` — the weekly GitHub report: build it now, send it, or set who gets it every week.
async fn github_report(c: &Cmd<'_>, rest: &str) -> ApiResult<Out> {
    let (ctx, rt) = (c.ctx, c.rt);
    let (sub, arg) = split(rest);
    let usage = "Usage: `/report github` (build it now) · `/report github send [to]` · `/report github weekly <to> [schedule]` · `/report github off`";
    let client = js_str(&crate::mail::status(ctx)["client"]);
    let cfg = crate::github_report::config(rt).unwrap_or_default();
    let when = |s: &str| if s == crate::github_report::DEFAULT_SCHEDULE { "every Monday at 08:00".to_string() } else { format!("on schedule `{s}`") };
    match sub.as_str() {
        "" => {
            let b = crate::github_report::build_now(ctx, rt, chrono::Local::now()).await?;
            let mut reply = crate::github_report::render_text(&b.weekly);
            reply += &format!("\n\nThe full report (charts and links) is saved at `{}`.", b.path.display());
            reply += &if cfg.enabled { format!("\nIt goes to {} {}.", cfg.to, when(&cfg.schedule)) } else { "\nSend it every week with `/report github weekly <email>`.".to_string() };
            let mut effects = vec![];
            if !cfg.to.is_empty() {
                effects.push(confirm(&format!("Send this report to {} with {client}?", cfg.to), "POST", "/github/report/send", Some(json!({ "confirm": true }))));
            }
            Ok(out(reply, effects))
        }
        "send" => {
            let to = if arg.is_empty() { cfg.to.clone() } else { arg.clone() };
            if !crate::github_report::valid_recipients(&to) {
                return Ok(out(if to.is_empty() { format!("Who should get it? {usage}") } else { format!("⚠ \"{to}\" is not a valid email address (separate several with commas).") }, vec![]));
            }
            Ok(out(
                format!("Ready to build last week's GitHub report and send it to **{to}** with **{client}** — confirm to send."),
                vec![confirm(&format!("Send last week's GitHub report to {to} with {client}?"), "POST", "/github/report/send", Some(json!({ "to": to, "confirm": true })))],
            ))
        }
        "weekly" => {
            let (to, schedule) = match crate::re!(r"^(\S+(?:\s*[,;]\s*\S+)*?)(?:\s+'([^']+)'|\s+\x22([^\x22]+)\x22)?$").captures(&arg) {
                Some(m) => (m[1].to_string(), m.get(2).or(m.get(3)).map(|x| x.as_str().to_string())),
                None => (String::new(), None),
            };
            if !crate::github_report::valid_recipients(&to) {
                return Ok(out(format!("Who should get it every week? {usage}"), vec![]));
            }
            if let Some(s) = &schedule {
                if let Err(e) = crate::cron::parse_cron(s) {
                    return Ok(out(format!("⚠ Schedule `{s}`: {e}"), vec![]));
                }
            }
            let sched = schedule.clone().unwrap_or_else(|| crate::github_report::DEFAULT_SCHEDULE.into());
            let mut body = json!({ "to": to, "enabled": true, "confirm": true, "schedule": sched });
            if schedule.is_none() && !cfg.schedule.is_empty() {
                body["schedule"] = json!(cfg.schedule);
            }
            let s = js_str(&body["schedule"]);
            Ok(out(
                format!("The weekly GitHub report will go to **{to}** {} with **{client}**, covering the week before. Confirm to turn it on.", when(&s)),
                vec![confirm(&format!("Send the GitHub report to {to} {} with {client}?", when(&s)), "PUT", "/github/report/settings", Some(body))],
            ))
        }
        "off" | "stop" => {
            crate::github_report::set_config(rt, None, None, false)?;
            Ok(out("The weekly GitHub report is off. Nothing more will be sent.", vec![]))
        }
        "status" => Ok(out(
            if cfg.enabled {
                format!("The weekly GitHub report goes to {} {}.{}", cfg.to, when(&cfg.schedule), cfg.last_result.map(|r| format!(" Last: {r}.")).unwrap_or_default())
            } else {
                format!("The weekly GitHub report is off. {usage}")
            },
            vec![],
        )),
        _ => Ok(out(usage, vec![])),
    }
}
