//! What the chat model knows about the open project, and the read-only tools it can use to look further.
//!
//! Every free-text message gets a snapshot of the project (files, stack, Git state, README, the file open in the
//! editor). The model can ask for more with tool calls on their own line — `[[read path]]`, `[[list dir]]`,
//! `[[search text]]`, `[[run /git status]]` — and gets the results back in the next turn. Nothing here writes.

use crate::context::Ctx;
use crate::project::Rt;
use crate::redact::redact_secrets;
use crate::util::take;
use std::collections::{BTreeMap, HashSet};
use std::path::Path;

/// Folders never worth showing a model: dependencies, build output, caches, VCS internals.
const SKIP_DIRS: &[&str] = &[
    ".git", "node_modules", ".koy", "dist", "build", "out", "release", ".next", ".nuxt", ".turbo", ".cache", "coverage", "target", "vendor", "__pycache__", ".venv", "venv", ".idea", ".vscode", ".gradle", "Pods",
    "DerivedData", ".sandbox", "test-results", "playwright-report",
];
const MAX_FILES: usize = 5000;
const MAX_TEXT_FILE: u64 = 1_000_000;
const JUNK_FILES: &[&str] = &[".DS_Store", "Thumbs.db", "desktop.ini"];

pub fn is_secret_path(ctx: &Ctx, rt: &Rt, rel: &str) -> bool {
    let name = rel.rsplit('/').next().unwrap_or(rel);
    if crate::trust::secret_kind(name).is_some() {
        return true;
    }
    crate::trust::get(ctx, rt).map(|t| t.excluded_paths).unwrap_or_default().iter().any(|x| rel == x || rel.starts_with(&format!("{}/", x.trim_end_matches('/'))))
}

/// Project files (repo-relative, `/`-separated), skipping dependencies, build output and secret-like files.
pub fn project_files(ctx: &Ctx, rt: &Rt, under: &str) -> (Vec<String>, bool) {
    let mut files = vec![];
    let mut truncated = false;
    let excluded = crate::trust::get(ctx, rt).map(|t| t.excluded_paths).unwrap_or_default();
    let secret = |rel: &str| {
        let name = rel.rsplit('/').next().unwrap_or(rel);
        crate::trust::secret_kind(name).is_some() || excluded.iter().any(|x| rel == x || rel.starts_with(&format!("{}/", x.trim_end_matches('/'))))
    };
    fn walk(root: &Path, rel: &str, files: &mut Vec<String>, truncated: &mut bool, secret: &dyn Fn(&str) -> bool) {
        let Ok(abs) = crate::files::resolve(root, rel) else { return };
        let Ok(rd) = std::fs::read_dir(abs) else { return };
        let mut entries: Vec<_> = rd.flatten().collect();
        entries.sort_by(|a, b| crate::files::locale_cmp(&a.file_name().to_string_lossy(), &b.file_name().to_string_lossy()));
        for d in entries {
            if files.len() >= MAX_FILES {
                *truncated = true;
                return;
            }
            let name = d.file_name().to_string_lossy().into_owned();
            let p = if rel == "." { name.clone() } else { format!("{rel}/{name}") };
            let ft = d.file_type();
            if ft.as_ref().is_ok_and(|t| t.is_dir()) {
                if !SKIP_DIRS.contains(&name.as_str()) {
                    walk(root, &p, files, truncated, secret);
                }
            } else if ft.as_ref().is_ok_and(|t| t.is_file()) && !JUNK_FILES.contains(&name.as_str()) && !secret(&p) {
                files.push(p);
            }
        }
    }
    let start = crate::re!(r"^\./?|/$").replace_all(under, "").into_owned();
    walk(&rt.root(), if start.is_empty() { "." } else { &start }, &mut files, &mut truncated, &secret);
    (files, truncated)
}

/// All files when there are few; otherwise top-level files plus folders (two levels) with file counts.
fn render_tree(files: &[String]) -> String {
    if files.len() <= 200 {
        return files.join("\n");
    }
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut top: Vec<&str> = vec![];
    for f in files {
        let parts: Vec<&str> = f.split('/').collect();
        if parts.len() == 1 {
            top.push(f);
            continue;
        }
        *counts.entry(format!("{}/", parts[0])).or_default() += 1;
        if parts.len() > 2 {
            *counts.entry(format!("{}/{}/", parts[0], parts[1])).or_default() += 1;
        } else {
            top.push(f);
        }
    }
    let dirs: Vec<String> = counts.iter().take(150).map(|(d, n)| format!("{d} ({n} files)")).collect();
    let mut out = dirs;
    out.extend(top.iter().take(120).map(|s| s.to_string()));
    out.join("\n") + "\n(large project: folders are summarized — use [[list <folder>]] to see inside)"
}

fn head(text: &str, lines: usize, chars: usize) -> String {
    let t: String = take(&text.split('\n').take(lines).collect::<Vec<_>>().join("\n"), chars).to_string();
    if t.chars().count() < text.chars().count() { format!("{t}\n…") } else { t }
}
fn read_if(rt: &Rt, rel: &str) -> Option<String> {
    crate::files::read(&rt.root(), rel).ok()
}

/// The instruction files a project keeps for coding agents (AGENTS.md, CLAUDE.md, Copilot's), the start of each —
/// given to the Orchestrator and to every agent's brief.
pub fn project_instructions(root: &Path) -> Vec<(&'static str, String)> {
    ["AGENTS.md", "CLAUDE.md", ".github/copilot-instructions.md"]
        .into_iter()
        .filter_map(|f| crate::files::read(root, f).ok().filter(|b| !b.trim().is_empty()).map(|b| (f, head(&b, 60, 3000))))
        .collect()
}

/// Language / framework hints from the manifest files at the root.
fn stack(rt: &Rt, files: &HashSet<&str>) -> Vec<String> {
    let mut out = vec![];
    if let Some(pkg) = read_if(rt, "package.json") {
        match serde_json::from_str::<serde_json::Value>(&pkg) {
            Ok(j) => {
                out.push(format!(
                    "package.json: {}{}{}",
                    j["name"].as_str().unwrap_or("(no name)"),
                    j["version"].as_str().map(|v| format!("@{v}")).unwrap_or_default(),
                    j["description"].as_str().map(|d| format!(" — {d}")).unwrap_or_default()
                ));
                if !j["workspaces"].is_null() {
                    out.push(format!("  workspaces: {}", j["workspaces"]));
                }
                if let Some(s) = j["scripts"].as_object().filter(|s| !s.is_empty()) {
                    out.push("  scripts:".into());
                    for (k, v) in s.iter().take(20) {
                        out.push(format!("    {k}: {}", take(&crate::util::js_str(v), 140)));
                    }
                }
                let deps: Vec<String> = ["dependencies", "devDependencies"].iter().flat_map(|k| j[*k].as_object().map(|o| o.keys().cloned().collect::<Vec<_>>()).unwrap_or_default()).collect();
                if !deps.is_empty() {
                    out.push(format!("  dependencies: {}{}", deps.iter().take(40).cloned().collect::<Vec<_>>().join(", "), if deps.len() > 40 { ", …" } else { "" }));
                }
            }
            Err(_) => out.push("package.json (not valid JSON)".into()),
        }
    }
    for f in ["pyproject.toml", "requirements.txt", "go.mod", "Cargo.toml", "pom.xml", "build.gradle", "build.gradle.kts", "Gemfile", "composer.json", "pubspec.yaml", "Package.swift", "CMakeLists.txt", "Makefile", "Dockerfile", "docker-compose.yml"] {
        if !files.contains(f) {
            continue;
        }
        if let Some(b) = read_if(rt, f) {
            out.push(format!("{f}:\n{}", head(&b, 25, 1500)));
        }
    }
    out
}

fn numbered(text: &str, from: usize, max_lines: usize, max_chars: usize) -> String {
    let lines: Vec<&str> = text.split('\n').collect();
    let end = lines.len().min(from - 1 + max_lines);
    let mut out = String::new();
    let mut i = from - 1;
    while i < end {
        let l = format!("{}| {}\n", i + 1, lines[i]);
        if out.chars().count() + l.chars().count() > max_chars {
            break;
        }
        out.push_str(&l);
        i += 1;
    }
    if i < lines.len() {
        out.push_str(&format!("… ({} lines in total — read more with [[read path {}-{}]])", lines.len(), i + 1, lines.len().min(i + max_lines)));
    }
    out
}

/// The project snapshot that goes into the chat model's system prompt.
pub async fn project_overview(ctx: &Ctx, rt: &Rt, active_file: Option<&str>, open_files: &[String]) -> String {
    let (files, truncated) = project_files(ctx, rt, ".");
    let set: HashSet<&str> = files.iter().map(String::as_str).collect();
    let mut parts = vec![format!("Name: {}", rt.name()), format!("Path: {}", rt.root_str())];
    if let Ok(st) = crate::git::status(ctx, rt).await {
        if st.is_repo {
            let changed: Vec<_> = st.files.iter().filter(|f| !f.path.split('/').any(|seg| SKIP_DIRS.contains(&seg))).collect();
            parts.push(format!(
                "Git: branch {}{}, {}",
                st.branch.clone().unwrap_or_else(|| "(detached)".into()),
                st.upstream.as_ref().map(|u| format!(", tracking {u} (ahead {}, behind {})", st.ahead, st.behind)).unwrap_or_default(),
                if changed.is_empty() { "clean working tree".to_string() } else { format!("{} changed file(s)", changed.len()) }
            ));
            if !changed.is_empty() {
                parts.push(changed.iter().take(20).map(|f| format!("  {} {}", f.status, f.path)).collect::<Vec<_>>().join("\n") + if changed.len() > 20 { "\n  …" } else { "" });
            }
            let log = crate::git::log(rt, 5).await;
            if !log.is_empty() {
                parts.push(format!("Recent commits:\n{}", log.iter().map(|l| format!("  {l}")).collect::<Vec<_>>().join("\n")));
            }
        } else {
            parts.push("Git: not a repository".into());
        }
    }
    let st = stack(rt, &set);
    if !st.is_empty() {
        parts.push(format!("Stack:\n{}", st.join("\n")));
    }
    let tree = render_tree(&files);
    parts.push(format!("Files ({}{}, excluding dependencies, build output and secret files):\n{}", files.len(), if truncated { "+" } else { "" }, if tree.is_empty() { "(empty folder)".into() } else { tree }));
    if let Some(readme) = files.iter().find(|f| crate::re!(r"(?i)^readme(\.md|\.txt|\.rst)?$").is_match(f)) {
        if let Some(b) = read_if(rt, readme).filter(|b| !b.is_empty()) {
            parts.push(format!("{readme} (start):\n{}", head(&b, 60, 3000)));
        }
    }
    for (f, b) in project_instructions(&rt.root()) {
        parts.push(format!("{f} (project instructions):\n{b}"));
    }
    if !open_files.is_empty() {
        parts.push(format!("Open in the editor: {}", open_files.iter().take(15).cloned().collect::<Vec<_>>().join(", ")));
    }
    if let Some(af) = active_file.filter(|a| !is_secret_path(ctx, rt, a)) {
        if let Some(active) = read_if(rt, af) {
            parts.push(format!("The user is looking at {af}:\n{}", numbered(&active, 1, 300, 10_000)));
        }
    }
    parts.join("\n\n")
}

pub const TOOL_HELP: &str = "TOOLS — you can look at the project yourself. Put each call on its own line, then stop and wait; the results come back in the next message:
[[read path/to/file]]            whole file (or [[read path/to/file 120-200]] for lines 120–200)
[[list path/to/folder]]          what's in a folder ([[list .]] for the root)
[[search some text]]             find text in project files (case-insensitive)
[[run /git status]]              read-only commands: /git status, /git branch, /task list
[[assign <agent> <goal>]]        hand work to one of your agents (e.g. [[assign implement add input validation to src/api.ts]]): the user gets an \"Assign to …\" button
[[change <path> <what to change>]]  a quick change to one file: the user gets a button, and the diff comes back in chat to apply
[[ask <question> | <answer> | <answer>]]  ask the user when the request is unclear (quick answers become buttons)
[[suggest /skill <agent> <what it should do from now on>]]  teach one of your agents a skill for this project, when the user wants an agent to work differently from now on (e.g. [[suggest /skill quality always run the e2e tests too]])
[[suggest /command …]]           anything else that changes the project (/task <description>, /git ship --commit, /run <command>): the user gets a one-click button — never claim you ran it
Secrets (API keys, tokens, passwords) are never pasted in chat or typed into KOY: to set one, offer [[suggest /secret <slot>]] (provider:<id>, github:token, jira:client-secret, app:<app>:<field>) — it runs `afliz secret set <slot>` in KOY's terminal, which keeps it in the system keychain. If the user pastes one, tell them to rotate it.
Read files before answering questions about them; never invent file contents or paths. Use at most a few calls per turn.";

#[derive(Debug, Clone)]
pub struct ToolCall {
    pub tool: String,
    pub arg: String,
    pub raw: String,
}

/// [[assign]] and [[change]] carry a whole spec: it may span lines and contain brackets; the rest are one line.
pub fn call_re() -> &'static fancy_regex::Regex {
    crate::fre!(r"\[\[(?:(read|list|search|run|suggest|ask)(?:\s+([^\]\n]*?))?|(assign|change)\s+((?:(?!\]\])[\s\S]){1,6000}?))\s*\]\]")
}
/// Calls that don't need results back (buttons and questions for the user).
pub const PASSIVE: &[&str] = &["suggest", "assign", "change", "ask"];

fn to_call(c: &fancy_regex::Captures) -> ToolCall {
    let tool = c.get(1).or(c.get(3)).map(|m| m.as_str().to_string()).unwrap_or_default();
    let arg = c.get(2).or(c.get(4)).map(|m| m.as_str()).unwrap_or("").trim();
    let arg = crate::re!(r#"^[`'"@]+|[`'"]+$"#).replace_all(arg, "").into_owned();
    ToolCall { tool, arg, raw: c.get(0).unwrap().as_str().to_string() }
}
pub fn parse_tool_calls(text: &str) -> Vec<ToolCall> {
    call_re().captures_iter(text).filter_map(|c| c.ok()).map(|c| to_call(&c)).collect()
}
pub fn strip_tool_calls(text: &str) -> String {
    let s = call_re().replace_all(text, "").into_owned();
    crate::re!(r"\n{3,}").replace_all(&s, "\n\n").trim().to_string()
}

/// The prose before the first tool call plus the calls themselves. When the turn asks for tools (anything but the passive
/// ones), whatever follows the block of calls is dropped: small models that keep going invent the results.
pub fn split_at_calls(text: &str) -> (String, Vec<ToolCall>) {
    let calls = parse_tool_calls(text);
    if !calls.iter().any(|c| !PASSIVE.contains(&c.tool.as_str())) {
        return (strip_tool_calls(text), calls);
    }
    let first = text.find(&calls[0].raw).unwrap_or(0);
    let mut block = vec![];
    let mut pos = first;
    loop {
        while pos < text.len() && text[pos..].starts_with(char::is_whitespace) {
            pos += text[pos..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
        }
        let Ok(Some(c)) = call_re().captures_from_pos(text, pos) else { break };
        let m = c.get(0).unwrap();
        if m.start() != pos {
            break;
        }
        block.push(to_call(&c));
        pos = m.end();
    }
    (text[..first].trim().to_string(), block)
}

/// Short label for the "looked at" line and the live status while tools run.
pub fn describe_call(c: &ToolCall) -> String {
    match c.tool.as_str() {
        "read" => format!("read `{}`", c.arg),
        "list" => format!("listed `{}`", if c.arg.is_empty() { "." } else { &c.arg }),
        "search" => format!("searched “{}”", c.arg),
        "run" => format!("ran `{}`", c.arg),
        _ => format!("suggested `{}`", c.arg),
    }
}

fn read_tool(ctx: &Ctx, rt: &Rt, arg: &str) -> String {
    let m = crate::re!(r"^(.+?)(?:[\s:#]+L?(\d+)(?:\s*[-–]\s*(\d+))?)?$").captures(arg);
    let rel = m.as_ref().and_then(|c| c.get(1)).map(|x| x.as_str()).unwrap_or(arg);
    let rel = rel.strip_prefix("./").unwrap_or(rel).to_string();
    if rel.is_empty() {
        return "Usage: [[read path/to/file]]".into();
    }
    if is_secret_path(ctx, rt, &rel) {
        return format!("{rel} is a secret-like file (or excluded by Workspace Trust) — not shared with the model.");
    }
    let Ok(abs) = crate::files::resolve(&rt.root(), &rel) else { return format!("{rel} is outside the project.") };
    if !abs.exists() {
        let name = Path::new(&rel).file_name().map(|f| f.to_string_lossy().to_lowercase()).unwrap_or_default();
        let near: Vec<String> = project_files(ctx, rt, ".").0.into_iter().filter(|f| f.to_lowercase().ends_with(&name)).take(5).collect();
        return format!("{rel} does not exist.{}", if near.is_empty() { String::new() } else { format!(" Did you mean: {}?", near.join(", ")) });
    }
    if abs.is_dir() {
        return list_tool(ctx, rt, &rel);
    }
    let size = abs.metadata().map(|m| m.len()).unwrap_or(0);
    if size > MAX_TEXT_FILE {
        return format!("{rel} is too large to read ({} MB).", (size as f64 / 1e6).round());
    }
    let Ok(buf) = std::fs::read(&abs) else { return format!("{rel} can't be read.") };
    if buf[..buf.len().min(8000)].contains(&0) {
        return format!("{rel} is a binary file.");
    }
    let from: usize = m.as_ref().and_then(|c| c.get(2)).and_then(|x| x.as_str().parse().ok()).map(|n: usize| n.max(1)).unwrap_or(1);
    let to: usize = m.as_ref().and_then(|c| c.get(3)).and_then(|x| x.as_str().parse().ok()).unwrap_or(from + 399);
    redact_secrets(&numbered(&String::from_utf8_lossy(&buf), from, (to as i64 - from as i64 + 1).max(1) as usize, 10_000))
}

fn list_tool(ctx: &Ctx, rt: &Rt, arg: &str) -> String {
    let rel = crate::re!(r"^\./?|/$").replace_all(arg, "").into_owned();
    let rel = if rel.is_empty() { ".".to_string() } else { rel };
    let Ok(abs) = crate::files::resolve(&rt.root(), &rel) else { return format!("{rel} is not a folder in this project.") };
    let Ok(rd) = std::fs::read_dir(&abs) else { return format!("{rel} is not a folder in this project.") };
    let mut entries: Vec<(String, bool)> = rd.flatten().map(|d| (d.file_name().to_string_lossy().into_owned(), d.file_type().map(|t| t.is_dir()).unwrap_or(false))).filter(|(n, _)| n != ".git" && n != ".koy").collect();
    entries.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| crate::files::locale_cmp(&a.0, &b.0)));
    let rows: Vec<String> = entries
        .iter()
        .map(|(name, dir)| {
            let p = if rel == "." { name.clone() } else { format!("{rel}/{name}") };
            if *dir {
                return format!("{name}/{}", if SKIP_DIRS.contains(&name.as_str()) { " (dependencies / build output)" } else { "" });
            }
            if is_secret_path(ctx, rt, &p) {
                return format!("{name} (secret — hidden)");
            }
            match abs.join(name).metadata() {
                Ok(m) => format!("{name} ({} bytes)", m.len()),
                Err(_) => name.clone(),
            }
        })
        .collect();
    if rows.is_empty() {
        return "(empty folder)".into();
    }
    rows.iter().take(300).cloned().collect::<Vec<_>>().join("\n") + &if rows.len() > 300 { format!("\n… {} more", rows.len() - 300) } else { String::new() }
}

fn search_tool(ctx: &Ctx, rt: &Rt, arg: &str) -> String {
    let q = arg.trim();
    if q.chars().count() < 2 {
        return "Usage: [[search some text]] (at least 2 characters)".into();
    }
    let needle = q.to_lowercase();
    let mut hits: Vec<String> = vec![];
    let mut name_hits: Vec<String> = vec![];
    for f in project_files(ctx, rt, ".").0 {
        if f.to_lowercase().contains(&needle) {
            name_hits.push(f.clone());
        }
        if hits.len() >= 60 {
            continue;
        }
        let abs = rt.root().join(&f);
        if abs.metadata().map(|m| m.len()).unwrap_or(0) > MAX_TEXT_FILE {
            continue;
        }
        let Ok(buf) = std::fs::read(&abs) else { continue };
        if buf[..buf.len().min(8000)].contains(&0) {
            continue;
        }
        for (i, line) in String::from_utf8_lossy(&buf).split('\n').enumerate() {
            if hits.len() >= 60 {
                break;
            }
            if line.to_lowercase().contains(&needle) {
                hits.push(format!("{f}:{}: {}", i + 1, take(line.trim(), 200)));
            }
        }
    }
    let mut parts = vec![];
    if !name_hits.is_empty() {
        parts.push(format!("Files named like “{q}”:\n{}", name_hits.iter().take(20).cloned().collect::<Vec<_>>().join("\n")));
    }
    parts.push(if hits.is_empty() { format!("No file contains “{q}”.") } else { format!("Matches{}:\n{}", if hits.len() >= 60 { " (first 60)" } else { "" }, hits.join("\n")) });
    parts.join("\n\n")
}

/// Run one tool call. `run_command` executes a read-only chat command (git status, task list…).
pub async fn run_tool(ctx: &Ctx, rt: &Rt, c: &ToolCall, session_id: &str) -> String {
    match c.tool.as_str() {
        "read" => read_tool(ctx, rt, &c.arg),
        "list" => list_tool(ctx, rt, &c.arg),
        "search" => search_tool(ctx, rt, &c.arg),
        "run" => {
            let cmd = if c.arg.starts_with('/') { c.arg.clone() } else { format!("/{}", c.arg) };
            if !crate::re!(r"^/(git (status|branch)|task list)\s*$").is_match(&cmd) {
                return format!("{cmd} isn't one you can run yourself — offer it with [[suggest {cmd}]] instead.");
            }
            match crate::chat_commands::run_slash(ctx, rt, session_id, &cmd, &crate::events::EventMeta::default(), vec![]).await {
                Ok(o) => o.reply,
                Err(e) => format!("Error: {}", e.message),
            }
        }
        "suggest" | "assign" | "change" => "Shown to the user as a one-click button.".into(),
        "ask" => "Shown to the user as a question.".into(),
        _ => String::new(),
    }
}

/// Streaming filter: passes text through but holds back `[[tool …]]` calls (so the user sees prose, not tool syntax),
/// reporting each complete call through `on_call`.
pub struct ToolCallFilter {
    pending: String,
}
impl ToolCallFilter {
    pub fn new() -> Self {
        Self { pending: String::new() }
    }
    pub fn push(&mut self, t: &str, emit: &mut dyn FnMut(&str), on_call: &mut dyn FnMut(&str)) {
        self.pending.push_str(t);
        self.pump(false, emit, on_call);
    }
    pub fn flush(&mut self, emit: &mut dyn FnMut(&str), on_call: &mut dyn FnMut(&str)) {
        self.pump(true, emit, on_call);
    }
    fn pump(&mut self, last: bool, emit: &mut dyn FnMut(&str), on_call: &mut dyn FnMut(&str)) {
        loop {
            let Some(i) = self.pending.find("[[") else {
                let keep = if !last && self.pending.ends_with('[') { 1 } else { 0 };
                let cut = self.pending.len() - keep;
                if cut > 0 {
                    let out: String = self.pending.drain(..cut).collect();
                    emit(&out);
                }
                return;
            };
            if i > 0 {
                let out: String = self.pending.drain(..i).collect();
                emit(&out);
            }
            let end = self.pending.find("]]");
            let spec = crate::re!(r"^\[\[(assign|change)\s").is_match(&self.pending); // a spec may span lines
            let nl = if spec { None } else { self.pending.find('\n') };
            if let Some(e) = end.filter(|e| nl.is_none_or(|n| *e < n)) {
                let call: String = self.pending.drain(..e + 2).collect();
                if call_re().is_match(&call).unwrap_or(false) {
                    on_call(&call);
                } else {
                    emit(&call);
                }
                continue;
            }
            if last || nl.is_some() || self.pending.len() > if spec { 6000 } else { 300 } {
                let out: String = self.pending.drain(..2).collect();
                emit(&out);
                continue;
            }
            return; // wait for the rest of a possible call
        }
    }
}
impl Default for ToolCallFilter {
    fn default() -> Self {
        Self::new()
    }
}

/// "run the tests" / "run the build" / "run lint" → the command this project uses for it. None when the phrase isn't a
/// known task — the caller then lets the model work it out instead of running the words.
pub fn project_run_command(rt: &Rt, phrase: &str) -> Option<String> {
    let p = phrase.to_lowercase();
    let p = crate::re!(r"^(the|all|my|our)\s+").replace(&p, "").into_owned();
    let p = crate::re!(r"\s+(again|now|please)$").replace(&p, "").trim().to_string();
    let root = rt.root();
    let has = |f: &str| root.join(f).exists();
    let scripts: serde_json::Map<String, serde_json::Value> = read_if(rt, "package.json").and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok()).and_then(|j| j["scripts"].as_object().cloned()).unwrap_or_default();
    let pm = if has("pnpm-lock.yaml") { "pnpm" } else if has("yarn.lock") { "yarn" } else if has("bun.lockb") || has("bun.lock") { "bun" } else { "npm" };
    let script = |name: &str| scripts.contains_key(name).then(|| if name == "test" && pm == "npm" { "npm test".to_string() } else { format!("{pm} run {name}") });
    if scripts.contains_key(&p) {
        return script(&p);
    }
    let want = if crate::re!(r"^(unit |all |the )*(tests?|specs?|test suite)$").is_match(&p) {
        "test"
    } else if crate::re!(r"^(e2e|end[- ]to[- ]end)( tests?)?$").is_match(&p) {
        "test:e2e"
    } else if crate::re!(r"^(build|compile)( (it|the project|the app))?$").is_match(&p) {
        "build"
    } else if crate::re!(r"^(lint|linter|eslint)$").is_match(&p) {
        "lint"
    } else if crate::re!(r"^(type ?check|types|tsc)$").is_match(&p) {
        "typecheck"
    } else if crate::re!(r"^(dev|dev server|the app|app|start)$").is_match(&p) {
        "dev"
    } else {
        return None;
    };
    if let Some(s) = script(want).or_else(|| if want == "dev" { script("start") } else { None }) {
        return Some(s);
    }
    match want {
        "test" => {
            if has("go.mod") {
                Some("go test ./...".into())
            } else if has("Cargo.toml") {
                Some("cargo test".into())
            } else if has("pyproject.toml") || has("pytest.ini") || has("requirements.txt") {
                Some("pytest".into())
            } else if has("pom.xml") {
                Some("mvn test".into())
            } else if has("build.gradle") || has("build.gradle.kts") {
                Some("./gradlew test".into())
            } else {
                None
            }
        }
        "build" => {
            if has("go.mod") {
                Some("go build ./...".into())
            } else if has("Cargo.toml") {
                Some("cargo build".into())
            } else if has("pom.xml") {
                Some("mvn package".into())
            } else {
                None
            }
        }
        _ => None,
    }
}

pub struct Conventions {
    pub lines: Vec<String>,
    pub test_command: Option<String>,
}

/// How code in this project is written, for agent briefs: module system, language, test framework and how to run the
/// checks. Small models otherwise default to CommonJS + Jest even in an ESM / node:test project.
pub fn project_conventions(root: &Path) -> Conventions {
    let has = |f: &str| root.join(f).exists();
    let mut lines = vec![];
    let mut test_command = None;
    if let Ok(raw) = std::fs::read_to_string(root.join("package.json")) {
        let pkg: serde_json::Value = serde_json::from_str(&raw).unwrap_or(serde_json::json!({}));
        let mut deps: BTreeMap<String, serde_json::Value> = BTreeMap::new();
        for k in ["dependencies", "devDependencies"] {
            if let Some(o) = pkg[k].as_object() {
                for (n, v) in o {
                    deps.insert(n.clone(), v.clone());
                }
            }
        }
        let scripts = pkg["scripts"].as_object().cloned().unwrap_or_default();
        let pm = if has("pnpm-lock.yaml") { "pnpm" } else if has("yarn.lock") { "yarn" } else if has("bun.lockb") || has("bun.lock") { "bun" } else { "npm" };
        let ts = has("tsconfig.json") || deps.contains_key("typescript");
        let name = pkg["name"].as_str().map(str::to_string).unwrap_or_else(|| root.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default());
        lines.push(format!("Node.js project \"{name}\" — {}.", if ts { "TypeScript" } else { "JavaScript" }));
        lines.push(if pkg["type"] == "module" {
            "Modules: ESM (\"type\": \"module\") — use import / export, never require() or module.exports. Relative imports need the file extension (import { x } from './x.js').".into()
        } else {
            "Modules: CommonJS — use require() / module.exports (no \"type\": \"module\" in package.json).".into()
        });
        let t = scripts.get("test").map(crate::util::js_str).unwrap_or_default();
        let framework = if deps.contains_key("vitest") || t.contains("vitest") {
            "vitest (import { test, expect } from 'vitest')".to_string()
        } else if deps.contains_key("jest") || t.contains("jest") {
            "jest (describe / it / expect globals)".to_string()
        } else if deps.contains_key("mocha") || t.contains("mocha") {
            "mocha (describe / it) with node:assert".to_string()
        } else if t.contains("node --test") || t.is_empty() {
            "node:test — import test from 'node:test'; import assert from 'node:assert/strict'; test('name', () => { assert.equal(a, b); }). No describe / it / expect.".to_string()
        } else {
            format!("the \"{t}\" command")
        };
        lines.push(format!("Tests: {framework}. Put tests in {} as *.test.{}.", if has("tests") && !has("test") { "tests/" } else { "test/" }, if ts { "ts" } else { "js" }));
        if !t.is_empty() {
            let c = if pm == "npm" { "npm test".to_string() } else { format!("{pm} test") };
            lines.push(format!("Run the tests with: {c}"));
            test_command = Some(c);
        }
        let other: Vec<String> = ["lint", "typecheck", "build", "bench", "perf"].iter().filter(|k| scripts.get(**k).is_some_and(crate::util::truthy)).map(|k| format!("{pm} run {k}")).collect();
        if !other.is_empty() {
            lines.push(format!("Other checks: {}", other.join(", ")));
        }
        if !deps.is_empty() {
            lines.push(format!("Dependencies: {} — add new ones only if the task needs them.", deps.keys().take(25).cloned().collect::<Vec<_>>().join(", ")));
        } else {
            lines.push("No dependencies: use only Node.js built-in modules.".into());
        }
    } else if has("pyproject.toml") || has("requirements.txt") {
        lines.push("Python project — tests with pytest in tests/.".into());
        test_command = if has("pyproject.toml") || has("pytest.ini") { Some("pytest".into()) } else { None };
    } else if has("go.mod") {
        lines.push("Go module — tests in *_test.go next to the code.".into());
        test_command = Some("go test ./...".into());
    } else if has("Cargo.toml") {
        lines.push("Rust crate — unit tests in #[cfg(test)] modules.".into());
        test_command = Some("cargo test".into());
    }
    Conventions { lines, test_command }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_and_splits_calls() {
        let (prose, calls) = split_at_calls("Let me look.\n[[read src/a.js]]\n[[list src]]\nmade up results");
        assert_eq!(prose, "Let me look.");
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].tool, "read");
        assert_eq!(calls[0].arg, "src/a.js");
        let (prose, calls) = split_at_calls("Plan:\n[[assign implement add list() returns []]]\nThen done.");
        assert_eq!(calls[0].tool, "assign");
        assert!(prose.contains("Then done."));
    }
    #[test]
    fn filter_holds_back_calls() {
        let mut f = ToolCallFilter::new();
        let mut out = String::new();
        let mut calls = vec![];
        for chunk in ["Hello [", "[read a.", "js]] world"] {
            f.push(chunk, &mut |t| out.push_str(t), &mut |c| calls.push(c.to_string()));
        }
        f.flush(&mut |t| out.push_str(t), &mut |c| calls.push(c.to_string()));
        assert_eq!(out, "Hello  world");
        assert_eq!(calls, vec!["[[read a.js]]"]);
    }
    #[test]
    fn reads_the_project_instructions() {
        let dir = std::env::temp_dir().join(format!("koy-instr-{}", crate::util::rand_hex(6)));
        std::fs::create_dir_all(dir.join(".github")).unwrap();
        std::fs::write(dir.join("AGENTS.md"), "Use pnpm, never npm.").unwrap();
        std::fs::write(dir.join("CLAUDE.md"), "  \n").unwrap();
        std::fs::write(dir.join(".github/copilot-instructions.md"), &"x\n".repeat(100)).unwrap();
        let got = project_instructions(&dir);
        assert_eq!(got.iter().map(|(f, _)| *f).collect::<Vec<_>>(), vec!["AGENTS.md", ".github/copilot-instructions.md"]);
        assert_eq!(got[0].1, "Use pnpm, never npm.");
        assert!(got[1].1.ends_with('…'));
        std::fs::remove_dir_all(&dir).ok();
    }
    #[test]
    fn follows_the_project_conventions() {
        let dir = std::env::temp_dir().join(format!("koy-conv-{}", crate::util::rand_hex(6)));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("package.json"), r#"{"name":"p","type":"module","scripts":{"test":"node --test","lint":"eslint ."}}"#).unwrap();
        let c = project_conventions(&dir);
        assert_eq!(c.test_command.as_deref(), Some("npm test"));
        let all = c.lines.join("\n");
        assert!(regex::Regex::new(r"ESM.*never require").unwrap().is_match(&all));
        assert!(regex::Regex::new(r"node:test.*No describe").unwrap().is_match(&all));
        assert!(c.lines.contains(&"Other checks: npm run lint".to_string()));
        assert!(all.contains("No dependencies"));
        let _ = std::fs::remove_dir_all(dir);
    }
    fn calls(v: &[(&str, &str, &str)]) -> Vec<(String, String, String)> {
        v.iter().map(|(a, b, c)| (a.to_string(), b.to_string(), c.to_string())).collect()
    }
    fn got(text: &str) -> Vec<(String, String, String)> {
        parse_tool_calls(text).into_iter().map(|c| (c.tool, c.arg, c.raw)).collect()
    }
    #[test]
    fn assign_spans_lines_and_brackets() {
        let spec = "implement In src/notes.js export createNotes(filePath).\n\n- list(): returns [] when the file is missing\n- search(q): case-insensitive\n\nCheck with: npm test";
        let text = format!("All set.\n\n[[assign {spec}]]");
        let raw = format!("[[assign {spec}]]");
        assert_eq!(got(&text), calls(&[("assign", spec, &raw)]));
        assert_eq!(strip_tool_calls(&text), "All set.");
        assert_eq!(split_at_calls(&text).0, "All set.");
        assert!(parse_tool_calls("[[read a.js\nmore]]").is_empty());
        let mut f = ToolCallFilter::new();
        let (mut out, mut seen) = (String::new(), vec![]);
        let chars: Vec<char> = text.chars().collect();
        for c in chars.chunks(7) {
            f.push(&c.iter().collect::<String>(), &mut |t| out.push_str(t), &mut |c| seen.push(c.to_string()));
        }
        f.flush(&mut |t| out.push_str(t), &mut |c| seen.push(c.to_string()));
        assert_eq!(out.trim(), "All set.");
        assert_eq!(seen, vec![raw]);
    }
    #[test]
    fn parses_calls_and_strips_them() {
        assert_eq!(got("a [[read src/a.ts 10-20]] b\n[[list]]\n[[search \"foo bar\"]]"), calls(&[("read", "src/a.ts 10-20", "[[read src/a.ts 10-20]]"), ("list", "", "[[list]]"), ("search", "foo bar", "[[search \"foo bar\"]]")]));
        assert_eq!(strip_tool_calls("Look.\n[[read a]]\n\n\nDone."), "Look.\n\nDone.");
    }
    #[test]
    fn drops_what_follows_a_tool_request() {
        let (prose, c) = split_at_calls("Let me check.\n[[read a.ts]]\n[[search foo]]\nHere is a.ts:\n```ts\nmade up\n```");
        assert_eq!(prose, "Let me check.");
        assert_eq!(c.iter().map(|c| c.raw.as_str()).collect::<Vec<_>>(), vec!["[[read a.ts]]", "[[search foo]]"]);
        let (prose, c) = split_at_calls("Done. [[suggest /git commit fix]] Then push.");
        assert!(regex::Regex::new(r"^Done\.\s+Then push\.$").unwrap().is_match(&prose), "{prose}");
        assert_eq!(c[0].arg, "/git commit fix");
    }
    #[test]
    fn stream_filter_keeps_other_brackets() {
        let mut f = ToolCallFilter::new();
        let mut out = String::new();
        for c in ["x = arr[", "[0]]; ", "see [", "[re", "ad src/a.ts]", "] ok [[not a call\nnext"] {
            f.push(c, &mut |t| out.push_str(t), &mut |_| {});
        }
        f.flush(&mut |t| out.push_str(t), &mut |_| {});
        assert_eq!(out, "x = arr[[0]]; see  ok [[not a call\nnext");
    }
}