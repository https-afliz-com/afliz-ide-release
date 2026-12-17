//! `afliz` inside KOY IDE 2's terminals, with no Node.js needed: the commands the app itself asks you to run
//! (`afliz secret set <slot>`) and the everyday ones, against the running gateway (KOY_URL / KOY_TOKEN, which every
//! KOY terminal has, or the running app's gateway.json). The full CLI (packages/cli) covers everything else.

use serde_json::{json, Value};
use std::path::PathBuf;
use std::time::Duration;

const HELP: &str = "afliz — KOY IDE 2 from the command line (built into the app)

Usage: afliz <command> [arguments] [options]

  secret set <slot>        Enter a secret, hidden, kept in the system keychain. Slots: provider:<id>, github:token,
                           github:oauth-secret, jira:client-secret, app:<app>:<field>, pipeline:<project>:<name>
  secret delete <slot>     Remove one
  secret <NAME>            Set a pipeline secret for this project (e.g. RELEASES_TOKEN)
  status                   Gateway, project and tasks
  chat \"<message>\"         Send a message (or a /command) to the Orchestrator
  task \"<goal>\"            Create an agent task (--agent <key>)
  tasks                    List tasks (--status, --agent, --q)
  show <task-id>           A task's status, result and evidence
  approve <task-id>        Apply & commit its staged change, then approve it
  troubleshoot [<issue>|security]   Scan this project, fix a GitHub issue, or handle vulnerabilities
  scan                     Checks, security and performance (--no-security, --no-perf)
  pipelines                The project's pipelines (koy.yaml)
  pipeline <name>          Run one (--only <step>, --from <step>, --yes to approve its commands)

Options: --project <dir> (default: this folder) · --trust · --json · --url <url> --token <t>
";

struct Args {
    pos: Vec<String>,
    flags: std::collections::HashMap<String, String>,
}
fn parse(argv: &[String]) -> Args {
    const BOOL: &[&str] = &["trust", "json", "yes", "help", "version", "no-security", "no-perf", "wait", "quiet"];
    let mut a = Args { pos: vec![], flags: Default::default() };
    let mut i = 0;
    while i < argv.len() {
        let x = &argv[i];
        if let Some(k) = x.strip_prefix("--") {
            match argv.get(i + 1) {
                Some(v) if !v.starts_with("--") && !BOOL.contains(&k) => {
                    a.flags.insert(k.into(), v.clone());
                    i += 1;
                }
                _ => {
                    a.flags.insert(k.into(), "true".into());
                }
            }
        } else {
            a.pos.push(x.clone());
        }
        i += 1;
    }
    a
}

struct Client {
    url: String,
    token: String,
    project: Option<String>,
    http: reqwest::Client,
}
#[derive(Debug)]
struct CliError(String, i32, Option<String>);
type R<T> = Result<T, CliError>;
fn err(m: impl Into<String>, code: i32) -> CliError {
    CliError(m.into(), code, None)
}

impl Client {
    async fn req(&self, method: &str, path: &str, body: Option<Value>) -> R<Value> {
        let m = reqwest::Method::from_bytes(method.as_bytes()).unwrap();
        let mut rq = self.http.request(m, format!("{}/api/v1{path}", self.url.trim_end_matches('/'))).bearer_auth(&self.token).header("x-koy-client", "cli");
        if let Some(p) = &self.project {
            rq = rq.header("x-koy-project-id", p);
        }
        if let Some(b) = body {
            rq = rq.json(&b);
        }
        let r = rq.send().await.map_err(|e| err(format!("Can't reach KOY at {}: {e}", self.url), 1))?;
        let status = r.status();
        let text = r.text().await.unwrap_or_default();
        let v: Value = serde_json::from_str(&text).unwrap_or(Value::String(text));
        if !status.is_success() {
            let msg = v["error"]["message"].as_str().map(str::to_string).unwrap_or_else(|| format!("{method} {path} → HTTP {status}"));
            return Err(CliError(msg, 1, v["error"]["code"].as_str().map(str::to_string)));
        }
        Ok(v)
    }
    async fn open_project(&mut self, a: &Args) -> R<Value> {
        let dir = a.flags.get("project").map(PathBuf::from).unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
        let dir = crate::util::real_path(&dir);
        let r = self.req("POST", "/projects/open", Some(json!({ "path": dir.to_string_lossy(), "isNew": true }))).await?;
        self.project = r["project"]["id"].as_str().map(str::to_string);
        if r["trustRequired"] == true {
            if a.flags.get("trust").is_none() {
                return Err(err(format!("Workspace Trust needed: agents may only work in {} after you trust it (pass --trust)", dir.display()), 1));
            }
            self.req("POST", "/trust/accept", Some(json!({ "mode": "trust-defaults" }))).await?;
        }
        Ok(r["project"].clone())
    }
    async fn chat(&self, text: &str) -> R<(String, Vec<Value>, Vec<String>)> {
        let sessions = self.req("GET", "/chat/sessions", None).await?;
        let sid = sessions[0]["id"].as_str().unwrap_or("").to_string();
        let r = self.req("POST", &format!("/chat/sessions/{sid}/messages"), Some(json!({ "text": text }))).await?;
        let last = r["session"]["messages"].as_array().and_then(|m| m.last()).cloned().unwrap_or_default();
        let reply = last["text"].as_str().unwrap_or("").to_string();
        let mut ids: Vec<String> = vec![];
        for c in crate::re!(r"(?m)(?:Created \*\*|^\d+\. \*\*|^\*\*)(t-\d+)\*\*").captures_iter(&reply) {
            if !ids.contains(&c[1].to_string()) {
                ids.push(c[1].to_string());
            }
        }
        Ok((reply, last["actions"].as_array().cloned().unwrap_or_default(), ids))
    }
}

/// The KOY IDE 2 app running on this computer: it announces its gateway in its data folder while it runs.
fn running_app() -> Option<(String, String)> {
    let home = crate::util::home_dir();
    let base = if cfg!(target_os = "macos") {
        home.join("Library").join("Application Support")
    } else if cfg!(windows) {
        std::env::var("APPDATA").map(PathBuf::from).unwrap_or_else(|_| home.join("AppData").join("Roaming"))
    } else {
        std::env::var("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|_| home.join(".config"))
    };
    // KOY IDE 2 ("KOY IDE 2"), side-by-side editions ("KOY IDE …"), builds from before the rename ("KOY") and development runs ("@koy/desktop").
    let mut dirs = vec![base.join("KOY"), base.join("@koy").join("desktop")];
    if let Ok(rd) = std::fs::read_dir(&base) {
        dirs.extend(rd.flatten().map(|e| e.path()).filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("KOY IDE"))));
    }
    for dir in dirs {
        let Ok(raw) = std::fs::read_to_string(dir.join("koy").join("gateway.json")) else { continue };
        let Ok(g) = serde_json::from_str::<Value>(&raw) else { continue };
        #[cfg(unix)]
        if let Some(pid) = g["pid"].as_i64() {
            if unsafe { libc::kill(pid as i32, 0) } != 0 {
                continue; // the app quit without cleaning up
            }
        }
        if let (Some(u), Some(t)) = (g["url"].as_str(), g["token"].as_str()) {
            return Some((u.into(), t.into()));
        }
    }
    None
}

fn plain(s: &str) -> String {
    let s = crate::re!(r"\*\*([^*]+)\*\*").replace_all(s, "$1");
    let s = crate::re!(r"`([^`]+)`").replace_all(&s, "$1");
    crate::re!(r"(?m)^_([^_].*)_$").replace_all(&s, "$1").into_owned()
}
fn line(t: &Value) -> String {
    let s = |k: &str| t[k].as_str().unwrap_or("").to_string();
    format!("{:<6} {:<18} {:<13} {}", s("id"), s("status"), s("role"), s("goal"))
}
fn out(json_mode: bool, data: &Value, text: impl FnOnce() -> String) {
    if json_mode {
        println!("{}", serde_json::to_string_pretty(data).unwrap_or_default());
    } else {
        println!("{}", text());
    }
}
/// A value typed without echo (a terminal), or read from a pipe — never shown.
fn read_secret(prompt: &str) -> String {
    use std::io::IsTerminal;
    if !std::io::stdin().is_terminal() {
        // Piped in, or a terminal without a pseudo-terminal (KOY's PowerShell on Windows): the first line is the secret —
        // don't wait for the end of input, which never comes there. In KOY's terminal the app hides what you type after
        // this prompt.
        let koy_terminal = std::env::var_os("KOY_TERMINAL").is_some();
        if koy_terminal {
            eprint!("{prompt}");
        }
        let mut line = String::new();
        let _ = std::io::stdin().read_line(&mut line);
        if koy_terminal {
            eprintln!();
        }
        return line.trim().to_string();
    }
    rpassword::prompt_password(prompt).unwrap_or_default()
}

/// Run `afliz <args>`; returns the exit code.
pub async fn afliz(argv: Vec<String>) -> i32 {
    match run(argv).await {
        Ok(code) => code,
        Err(CliError(m, code, _)) => {
            eprintln!("afliz: {m}");
            code
        }
    }
}

async fn run(argv: Vec<String>) -> R<i32> {
    let a = parse(&argv);
    let json_mode = a.flags.contains_key("json");
    if a.flags.contains_key("version") {
        println!("{} (KOY IDE 2)", option_env!("CARGO_PKG_VERSION").unwrap_or("dev"));
        return Ok(0);
    }
    let Some(cmd) = a.pos.first().cloned() else {
        print!("{HELP}");
        return Ok(0);
    };
    if cmd == "help" || a.flags.contains_key("help") {
        print!("{HELP}");
        return Ok(0);
    }
    let rest: Vec<String> = a.pos[1..].to_vec();
    let (url, token) = match (a.flags.get("url").cloned().or_else(|| std::env::var("KOY_URL").ok()), a.flags.get("token").cloned().or_else(|| std::env::var("KOY_TOKEN").ok())) {
        (Some(u), Some(t)) => (u, t),
        (Some(_), None) => return Err(err("--url needs a token: --token <t> or KOY_TOKEN", 2)),
        _ => running_app().ok_or_else(|| err("KOY IDE 2 isn't running — open it (or start `koy-gateway` and set KOY_URL and KOY_TOKEN)", 1))?,
    };
    let mut c = Client { url, token, project: None, http: reqwest::Client::builder().timeout(Duration::from_secs(600)).build().unwrap() };
    match cmd.as_str() {
        "secret" => {
            let sub = rest.first().cloned().unwrap_or_default();
            if (sub == "set" || sub == "delete") && rest.len() > 1 {
                let slot = &rest[1];
                let value = if sub == "delete" { String::new() } else { read_secret(&format!("{slot} (input hidden; paste and press Enter): ")) };
                if sub == "set" && value.is_empty() {
                    return Err(err("Nothing entered — the secret is unchanged", 2));
                }
                let r = c.req("PUT", &format!("/secrets/{}", crate::util::enc(slot)), Some(json!({ "value": value }))).await?;
                out(json_mode, &r, || r["message"].as_str().unwrap_or("").to_string());
                return Ok(0);
            }
            if crate::re!(r"^[A-Z][A-Z0-9_]{1,63}$").is_match(&sub) {
                c.open_project(&a).await?;
                let value = read_secret(&format!("{sub}: "));
                c.req("PUT", &format!("/pipeline-secrets/{sub}"), Some(json!({ "value": value }))).await?;
                println!("{}", if value.trim().is_empty() { format!("{sub} removed.") } else { format!("{sub} saved — encrypted, given only to the pipeline steps that ask for it.") });
                return Ok(0);
            }
            Err(err("Usage: afliz secret set <slot>  (e.g. provider:deepseek, github:token) · afliz secret <NAME> for a pipeline secret", 2))
        }
        "status" => {
            let h = c.req("GET", "/health", None).await?;
            let p = c.open_project(&a).await;
            let tasks = if p.is_ok() { c.req("GET", "/tasks?view=compact", None).await? } else { json!([]) };
            let ts = tasks.as_array().cloned().unwrap_or_default();
            let count = |s: &[&str]| ts.iter().filter(|t| s.contains(&t["status"].as_str().unwrap_or(""))).count();
            let data = json!({ "gateway": h, "project": p.as_ref().ok(), "tasks": ts.len() });
            out(json_mode, &data, || {
                format!(
                    "KOY {} ({})\n{}\ntasks: {} — {} active, {} to review, {} done, {} failed",
                    h["version"].as_str().unwrap_or(""),
                    h["env"].as_str().unwrap_or(""),
                    match &p {
                        Ok(p) => format!("project: {}", p["path"].as_str().unwrap_or("")),
                        Err(e) => format!("project: {}", e.0),
                    },
                    ts.len(),
                    count(&["queued", "running", "paused", "recovery-required"]),
                    count(&["awaiting-approval"]),
                    count(&["done"]),
                    count(&["failed", "cancelled"])
                )
            });
            Ok(0)
        }
        "chat" | "task" | "troubleshoot" => {
            c.open_project(&a).await?;
            let text = rest.join(" ").trim().to_string();
            let msg = match cmd.as_str() {
                "chat" if text.is_empty() => return Err(err("Usage: afliz chat \"<message>\"", 2)),
                "chat" => text,
                "task" if text.is_empty() => return Err(err("Usage: afliz task \"<goal>\" [--agent <key>]", 2)),
                "task" => format!("/task {}{text}", a.flags.get("agent").map(|g| format!("--agent {g} ")).unwrap_or_default()),
                _ => format!("/troubleshoot {text}").trim().to_string(),
            };
            let (reply, actions, ids) = c.chat(&msg).await?;
            let data = json!({ "reply": reply, "actions": actions, "tasks": ids });
            out(json_mode, &data, || {
                let mut l = vec![plain(&reply)];
                if !actions.is_empty() {
                    l.push(String::new());
                    l.push("Actions (in the app's chat):".into());
                    l.extend(actions.iter().map(|x| format!("  • {}", x["label"].as_str().unwrap_or(""))));
                }
                l.join("\n")
            });
            Ok(if cmd == "task" && ids.is_empty() { 1 } else { 0 })
        }
        "tasks" => {
            c.open_project(&a).await?;
            let mut q = vec![("view", "compact".to_string())];
            for k in ["status", "agent", "q"] {
                if let Some(v) = a.flags.get(k) {
                    q.push((k, v.clone()));
                }
            }
            let list = c.req("GET", &format!("/tasks?{}", crate::util::query(&q)), None).await?;
            let ts = list.as_array().cloned().unwrap_or_default();
            out(json_mode, &list, || if ts.is_empty() { "No tasks match.".into() } else { ts.iter().map(line).collect::<Vec<_>>().join("\n") });
            Ok(0)
        }
        "show" => {
            c.open_project(&a).await?;
            let t = c.req("GET", &format!("/tasks/{}", rest.first().cloned().unwrap_or_default()), None).await?;
            out(json_mode, &t, || {
                let mut l = vec![line(&t), format!("next: {}", t["nextAction"].as_str().unwrap_or("")), format!("tests: {}", t["evidence"]["tests"].as_str().unwrap_or(""))];
                if let Some(f) = t["evidence"]["filesChanged"].as_array().filter(|f| !f.is_empty()) {
                    l.push(format!("files: {}", f.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(", ")));
                }
                if let Some(s) = t["result"]["summary"].as_str().filter(|s| !s.is_empty()) {
                    l.push(String::new());
                    l.push(s.into());
                }
                l.join("\n")
            });
            Ok(0)
        }
        "approve" => {
            c.open_project(&a).await?;
            let id = rest.first().cloned().unwrap_or_default();
            let sets = c.req("GET", &format!("/changesets?taskId={}", crate::util::enc(&id)), None).await?;
            for cs in sets.as_array().cloned().unwrap_or_default().iter().filter(|c| ["pending", "partially-reviewed", "policy-blocked"].contains(&c["status"].as_str().unwrap_or(""))) {
                if let Some(w) = cs["testWarning"].as_str() {
                    return Err(err(format!("{id}: {w}"), 1));
                }
                let csid = cs["id"].as_str().unwrap_or("");
                for f in cs["files"].as_array().cloned().unwrap_or_default() {
                    c.req("POST", &format!("/changesets/{csid}/review-file"), Some(json!({ "path": f["path"] }))).await?;
                }
                c.req("POST", &format!("/changesets/{csid}/approve"), Some(json!({ "stepUp": cs["status"] == "policy-blocked" }))).await?;
            }
            let t = c.req("GET", &format!("/tasks/{id}"), None).await?;
            // Approving code never runs an MCP call the agent proposed: those are decided one by one.
            let calls = t["mcpCalls"].as_array().is_some_and(|l| l.iter().any(|c| c["state"] == "pending" || c["state"] == "running"));
            let t = if t["status"] == "awaiting-approval" && !calls { c.req("POST", &format!("/tasks/{id}/approve"), None).await? } else { t };
            out(json_mode, &t, || format!("{}\n{}", line(&t), if calls { "Changes applied. The MCP calls it proposed still wait for you: run or decline each in KOY IDE 2 (Tasks), or with the SDK." } else { "Applied and approved." }));
            Ok(0)
        }
        "scan" => {
            c.open_project(&a).await?;
            eprintln!("afliz: scanning — checks, security and performance (this runs the project's tests and build)…");
            let r = c.req("POST", "/scan", Some(json!({ "security": !a.flags.contains_key("no-security"), "perf": !a.flags.contains_key("no-perf") }))).await?;
            out(json_mode, &r, || format!("{}{}", plain(r["report"].as_str().unwrap_or("")), r["taskId"].as_str().map(|t| format!("\n\nSaved as task {t}.")).unwrap_or_default()));
            Ok(if r["ok"] == true { 0 } else { 1 })
        }
        "pipelines" => {
            c.open_project(&a).await?;
            let ps = c.req("GET", "/pipelines", None).await?;
            let list = ps.as_array().cloned().unwrap_or_default();
            out(json_mode, &ps, || {
                if list.is_empty() {
                    return "No pipelines — add them under \"pipelines:\" in koy.yaml.".into();
                }
                list.iter()
                    .map(|p| {
                        let steps = p["steps"].as_array().cloned().unwrap_or_default();
                        format!(
                            "{}{}{}\n{}",
                            p["name"].as_str().unwrap_or(""),
                            p["description"].as_str().filter(|d| !d.is_empty()).map(|d| format!(" — {d}")).unwrap_or_default(),
                            if p["approved"] == true { "" } else { " (not approved yet: run it with --yes)" },
                            steps.iter().enumerate().map(|(i, s)| format!("  {}. {:<10} {} — {}", i + 1, s["id"].as_str().unwrap_or(""), s["name"].as_str().unwrap_or(""), s["run"].as_str().unwrap_or(""))).collect::<Vec<_>>().join("\n")
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n\n")
            });
            Ok(0)
        }
        "pipeline" | "smoke" => {
            c.open_project(&a).await?;
            let name = if cmd == "smoke" { "smoke".to_string() } else { rest.first().cloned().ok_or_else(|| err("Usage: afliz pipeline <name> [--only <step>] [--from <step>] [--yes]", 2))? };
            let mut body = json!({ "approve": a.flags.contains_key("yes") });
            for k in ["only", "from"] {
                if let Some(v) = a.flags.get(k) {
                    body[k] = json!(v);
                }
            }
            let run = match c.req("POST", &format!("/pipelines/{}/run", crate::util::enc(&name)), Some(body)).await {
                Ok(r) => r,
                Err(CliError(m, _, Some(code))) if code == "PIPELINE_APPROVAL_REQUIRED" => {
                    eprintln!("{m}\n\nRun it again with --yes to approve these commands.");
                    return Ok(3);
                }
                Err(e) => return Err(e),
            };
            let id = run["id"].as_str().unwrap_or("").to_string();
            let mut seen: std::collections::HashMap<String, String> = Default::default();
            loop {
                let r = c.req("GET", &format!("/pipeline-runs/{id}"), None).await?;
                if !json_mode {
                    for s in r["steps"].as_array().cloned().unwrap_or_default() {
                        let (sid, st) = (s["id"].as_str().unwrap_or("").to_string(), s["status"].as_str().unwrap_or("").to_string());
                        if st == "pending" || st == "skipped" || seen.get(&sid) == Some(&st) {
                            continue;
                        }
                        let icon = match st.as_str() {
                            "running" => "▶",
                            "done" => "✓",
                            _ => "✖",
                        };
                        println!("{icon} {}{}", s["name"].as_str().unwrap_or(""), s["taskId"].as_str().map(|t| format!(" ({t})")).unwrap_or_default());
                        if st == "failed" {
                            if let Some(t) = s["tail"].as_str() {
                                let ls: Vec<&str> = t.split('\n').collect();
                                println!("{}", ls[ls.len().saturating_sub(12)..].join("\n"));
                            }
                        }
                        seen.insert(sid, st);
                    }
                }
                if r["status"] != "running" {
                    out(json_mode, &r, || format!("{} {name} {}: {}", if r["status"] == "done" { "✓" } else { "✖" }, r["status"].as_str().unwrap_or(""), r["message"].as_str().unwrap_or("")));
                    return Ok(if r["status"] == "done" { 0 } else { 1 });
                }
                tokio::time::sleep(Duration::from_millis(1500)).await;
            }
        }
        other => Err(err(format!("\"{other}\" needs the full afliz CLI (npm install -g @koy/cli, or the afliz release download). Built-in commands:\n\n{HELP}"), 2)),
    }
}
