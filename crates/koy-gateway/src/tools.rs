//! Every filesystem/shell/network tool call goes through here (PRD-03): least privilege is enforced at invocation, not
//! only in the UI; chat-typed commands have no separate, less-audited path.

use crate::context::Ctx;
use crate::errors::{conflict, forbidden, ApiResult};
use crate::events::EventMeta;
use crate::project::Rt;
use crate::redact::redact_secrets;
use crate::types::Task;
use crate::util::tail;
use serde_json::json;
use std::path::Path;
use parking_lot::Mutex;
use std::process::Stdio;
use std::sync::{Arc, LazyLock};
use std::time::Duration;
use tokio::io::AsyncReadExt;

/// Commands that always need step-up approval and are never run from chat (PRD §5).
static DENY: LazyLock<Vec<(regex::Regex, &'static str)>> = LazyLock::new(|| {
    [
        (r"(?i)\brm\s+(-[a-z]*r[a-z]*f|-[a-z]*f[a-z]*r)\b", "destructive command"),
        (r"\b(sudo|su|doas)\b", "privilege escalation"),
        (r"(?i)\b(mkfs|dd|shutdown|reboot|format)\b", "destructive system command"),
        (r":\(\)\s*\{", "fork bomb"),
        (r"(?i)\b(curl|wget|ssh|scp|nc|ncat|telnet|ftp)\b", "outbound network access"),
        (r"\bgit\s+push\b", "remote push (use Source Control)"),
        (r"\b(chmod|chown)\s+-R\b", "recursive permission change"),
        (r"(\.env|id_rsa|\.pem)\b", "secret-adjacent file"),
        (r"(?i)Remove-Item\s+.*-Recurse", "destructive command"),
        (r"(?i)Invoke-WebRequest|Invoke-RestMethod|\biwr\b", "outbound network access"),
        (r"[;&|`]|\$\(|\n", "shell chaining / substitution"),
        // Never print secrets: KOY's own keys, credential stores, environment dumps.
        (r"(?i)(secret\.key|\.koy/|\.ssh/|\.aws/|\.gnupg|\.netrc|\.npmrc|\.pypirc|\.git-credentials|credentials(\.json)?\b|\.docker/config)", "secret or credential file"),
        (r"(?i)^\s*(env|printenv|set|export|declare -x)\b|\bgit\s+config\s+.*(credential|token|password)", "environment / credential dump"),
        (r"(?i)\bsecurity\s+(find-generic-password|find-internet-password|dump-keychain)\b|\bcmdkey\b|\bgit\s+credential\b", "keychain access"),
    ]
    .iter()
    .map(|(p, w)| (regex::Regex::new(p).unwrap(), *w))
    .collect()
});

/// Commands chat runs straight away in the open project: they read state, or build and test without changing source.
static SAFE: LazyLock<Vec<regex::Regex>> = LazyLock::new(|| {
    [
        r"^git (status|diff|log|branch|show|remote -v|rev-parse)\b",
        r"^ls\b",
        r"^pwd$",
        r"^(cat|head|tail|wc) [\w./-]+$",
        r"^(node|npm|npx|pnpm|yarn|bun|deno|python3?|pip3?|go|cargo|rustc|java|javac|dotnet|ruby|php|tsc) (-v|-V|--version|version)$",
        r"^npm test\b",
        r"^npm audit( --json)?$",
        r"^(npm|pnpm|yarn|bun) (run )?(test|e2e|lint|build|typecheck|type-check|check|verify|format:check|bench|benchmark|perf)(:[\w:-]+)?\b",
        r"^npx (tsc|vitest|jest|eslint|prettier --check|playwright test)\b",
        r"^(pytest|python3? -m (pytest|unittest|mypy|ruff)|ruff check|mypy)\b",
        r"^go (test|vet|build)\b",
        r"^cargo (test|check|build|clippy|fmt --check)\b",
        r"^make (test|check|lint|build)\b",
        r"^(mvn|\./gradlew|gradle) (test|build|check|verify)\b",
        r"^dotnet (test|build)\b",
        r"^bundle exec rspec\b",
        r"^composer test\b",
    ]
    .iter()
    .map(|p| regex::Regex::new(p).unwrap())
    .collect()
});

/// Installing a project's dependencies, for a task in its own worktree: exactly what the lockfile says, or only updating
/// the lockfile. Never a package by name, and never the packages' install scripts: `npm ci` always runs with
/// --ignore-scripts, however the agent spells it. Returns the command to run.
pub fn dependency_command(command: &str) -> Option<String> {
    let c = command.trim();
    if crate::re!(r"^npm ci(\s+--(ignore-scripts|no-audit|no-fund))*$").is_match(c) {
        return Some("npm ci --ignore-scripts --no-audit --no-fund".into());
    }
    if crate::re!(r"^npm (install|i) --package-lock-only(\s+--(ignore-scripts|no-audit|no-fund))*$").is_match(c) {
        return Some("npm install --package-lock-only --ignore-scripts --no-audit --no-fund".into());
    }
    // `npm install` keeps a locked version that still fits the range: this is what moves it. Only names, no version or URL.
    if let Some(c) = crate::re!(r"^npm update((?:\s+(?:@[\w.-]+/)?[\w.-]+)+)\s+--package-lock-only(\s+--(ignore-scripts|no-audit|no-fund))*$").captures(c) {
        return Some(format!("npm update {} --package-lock-only --ignore-scripts --no-audit --no-fund", crate::util::squash_ws(c[1].trim())));
    }
    None
}
/// npm 10's resolver crashes on some real lockfiles (`Cannot read properties of null (reading 'edgesOut')`, seen with
/// npm 10.9.2 on vitest 4.1.12); npm 11 doesn't. Only a lockfile update falls back to it.
const NPM_FALLBACK: &str = "npx -y npm@11.6.2 ";
fn npm_resolver_crash(command: &str, stderr: &str) -> bool {
    command.contains("--package-lock-only") && stderr.contains("reading 'edgesOut'")
}
/// How long one agent command may run: the project's own `npm test` can include a whole build and its system tests.
const AGENT_COMMAND_MINUTES: f64 = 15.0;
/// The project's own choice (koy.yaml `limits.commandMinutes`, up to 240): a full e2e suite can take longer than 15 minutes.
/// Read from the project, never a task's worktree: an agent can't give itself more time.
pub fn agent_command_minutes(project: &Path) -> f64 {
    crate::koy_yaml::read(project).and_then(|d| d.get("limits")?.get("commandMinutes")?.as_f64()).filter(|m| m.is_finite() && *m > 0.0).map(|m| m.clamp(1.0, 240.0)).unwrap_or(AGENT_COMMAND_MINUTES)
}

/// `cat|head|tail|wc` of a relative path inside the project only (no `/`, `~` or `..`).
fn safe_reader(cmd: &str) -> bool {
    match cmd.split_once(' ') {
        Some((_, arg)) if crate::re!(r"^(cat|head|tail|wc) ").is_match(cmd) => !arg.starts_with('/') && !arg.starts_with('~') && !arg.contains(".."),
        _ => true,
    }
}

pub fn is_safe_project_command(command: &str, scripts: &[String]) -> bool {
    let c = command.trim();
    if SAFE.iter().any(|re| re.is_match(c)) && safe_reader(c) {
        return true;
    }
    scripts.iter().any(|sc| {
        crate::re!(r"^(test|e2e|lint|build|typecheck|check|verify|bench|benchmark|perf)([:\w-]*)$").is_match(sc)
            && regex::Regex::new(&format!(r"^(npm|pnpm|yarn|bun) (run )?{}(\s|$)", regex::escape(sc))).map(|re| re.is_match(c)).unwrap_or(false)
    })
}
pub fn denied_reason(command: &str) -> Option<&'static str> {
    DENY.iter().find(|(re, _)| re.is_match(command)).map(|(_, w)| *w)
}

#[derive(Debug, Clone, Default)]
pub struct ToolResult {
    pub stdout: String,
    pub stderr: String,
    pub code: i32,
    pub needs_confirmation: bool,
}

/// How to run a command line in the user's login shell (PATH as in their terminal), without KOY's own variables.
pub fn spawn_args(platform: &str, command: &str) -> (String, Vec<String>, Vec<(String, String)>) {
    let env: Vec<(String, String)> = std::env::vars().filter(|(k, _)| !crate::re!(r"^(KOY_|ELECTRON_|VITE_GATEWAY|TAURI_)").is_match(k)).collect();
    if platform == "win32" {
        return ("powershell.exe".into(), vec!["-NoProfile".into(), "-NonInteractive".into(), "-Command".into(), command.into()], env);
    }
    let shell = std::env::var("SHELL").ok().filter(|s| crate::re!(r"/(zsh|bash|sh|fish)$").is_match(s)).unwrap_or_else(|| "/bin/sh".into());
    let mut env = env;
    env.push(("CI".into(), "true".into())); // "true", not "1": the Tauri CLI rejects CI=1, so release builds failed as KOY pipeline steps
    env.push(("FORCE_COLOR".into(), "0".into()));
    (shell, vec!["-lc".into(), command.into()], env)
}

/// How to run a koy.yaml pipeline step. Steps are written for a POSIX shell (`a && b`, `$VAR`, `VAR=x cmd`), so on
/// Windows they run in Git for Windows' bash when it is installed (the `bin\bash.exe` next to git, never WSL's bash) —
/// the same koy.yaml then works on every OS; without it, in PowerShell like `/run`.
pub fn pipeline_spawn_args(platform: &str, command: &str) -> (String, Vec<String>, Vec<(String, String)>) {
    if platform == "win32" {
        if let Some(bash) = git_bash() {
            let (_, _, mut env) = spawn_args(platform, command);
            env.push(("CI".into(), "true".into())); // "true", not "1": the Tauri CLI rejects CI=1, so release builds failed as KOY pipeline steps
            env.push(("FORCE_COLOR".into(), "0".into()));
            // Not a login shell: Git Bash's profile would move to the home folder.
            return (bash.to_string_lossy().into_owned(), vec!["-c".into(), command.into()], env);
        }
    }
    spawn_args(platform, command)
}

/// Git for Windows' bash (`<Git>\bin\bash.exe`, found from git on the PATH: `<Git>\cmd\git.exe`, `<Git>\bin\git.exe` or
/// `<Git>\mingw64\bin\git.exe`).
fn git_bash() -> Option<std::path::PathBuf> {
    let git = crate::util::which("git")?;
    git.ancestors().skip(1).take(3).map(|d| d.join("bin").join("bash.exe")).find(|b| b.is_file())
}

/// The environment an agent's command gets: what tools need to run, not everything you have set. Tokens and keys you
/// exported stay out of it (a login shell's profile still applies: this isn't a sandbox).
pub fn agent_env(all: Vec<(String, String)>) -> Vec<(String, String)> {
    let keep = crate::re!(r"(?i)^(PATH|PATHEXT|HOME|USER|USERNAME|LOGNAME|SHELL|LANG|LANGUAGE|LC_\w+|TERM|TZ|TMPDIR|TMP|TEMP|CI|FORCE_COLOR|NO_COLOR|XDG_\w+|NODE_\w+|NVM_\w+|FNM_\w+|VOLTA_\w+|JAVA_HOME|GOPATH|GOROOT|GOCACHE|CARGO_HOME|RUSTUP_\w+|PYTHON\w*|VIRTUAL_ENV|PYENV_\w+|CONDA_\w+|PLAYWRIGHT_\w+|HOMEBREW_\w+|DEVELOPER_DIR|SDKROOT|SystemRoot|SystemDrive|windir|ComSpec|USERPROFILE|HOMEDRIVE|HOMEPATH|APPDATA|LOCALAPPDATA|ProgramData|ProgramFiles.*|ProgramW6432|CommonProgram.*|OS|NUMBER_OF_PROCESSORS|PROCESSOR_\w+|PSModulePath)$");
    let secret = crate::re!(r"(?i)token|secret|passw|credential|auth|api_?key|private_?key");
    all.into_iter().filter(|(k, _)| keep.is_match(k) && !secret.is_match(k)).collect()
}

/// Run a command line; output tails are kept (`out_max`, `err_max` characters). The whole process group is killed at
/// the time limit.
pub async fn run_shell(platform: &str, command: &str, cwd: &Path, timeout: Duration, out_max: usize, err_max: usize, extra_env: &[(String, String)]) -> (String, String, i32, bool) {
    let (bin, args, env) = spawn_args(platform, command);
    run_with(&bin, &args, env, cwd, timeout, out_max, err_max, extra_env).await
}
/// An agent's own command: the same, with agent_env().
async fn run_agent_shell(platform: &str, command: &str, cwd: &Path, timeout: Duration, out_max: usize, err_max: usize) -> (String, String, i32, bool) {
    let (bin, args, env) = spawn_args(platform, command);
    run_with(&bin, &args, agent_env(env), cwd, timeout, out_max, err_max, &[]).await
}
#[allow(clippy::too_many_arguments)]
async fn run_with(bin: &str, args: &[String], env: Vec<(String, String)>, cwd: &Path, timeout: Duration, out_max: usize, err_max: usize, extra_env: &[(String, String)]) -> (String, String, i32, bool) {
    let mut c = tokio::process::Command::new(bin);
    c.args(args).current_dir(cwd).env_clear().stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    for (k, v) in env.iter().chain(extra_env.iter()) {
        c.env(k, v);
    }
    #[cfg(unix)]
    c.process_group(0);
    let mut child = match c.spawn() {
        Ok(ch) => ch,
        Err(e) => return (String::new(), e.to_string(), 1, false),
    };
    let pid = child.id();
    // Read as it comes, so what a command printed survives its time limit (and a child left holding the pipe can't hang us).
    let (so, se) = (child.stdout.take().unwrap(), child.stderr.take().unwrap());
    fn collect<R: tokio::io::AsyncRead + Unpin + Send + 'static>(mut from: R, max: usize) -> (Arc<Mutex<Vec<u8>>>, tokio::task::JoinHandle<()>) {
        let buf = Arc::new(Mutex::new(Vec::new()));
        let b2 = buf.clone();
        let reader = tokio::spawn(async move {
            let mut chunk = [0u8; 8192];
            while let Ok(n) = from.read(&mut chunk).await {
                if n == 0 {
                    break;
                }
                let mut b = b2.lock();
                b.extend_from_slice(&chunk[..n]);
                let keep = max.saturating_mul(4).max(8192); // characters are up to 4 bytes
                if b.len() > keep * 2 {
                    let cut = b.len() - keep;
                    b.drain(..cut);
                }
            }
        });
        (buf, reader)
    }
    let (out_buf, out_read) = collect(so, out_max);
    let (err_buf, err_read) = collect(se, err_max);
    let finished = tokio::time::timeout(timeout, async {
        let st = child.wait().await;
        let _ = out_read.await;
        let _ = err_read.await;
        st
    })
    .await;
    let text = |b: &Arc<Mutex<Vec<u8>>>, max: usize| tail(&String::from_utf8_lossy(&b.lock()), max).to_string();
    match finished {
        Ok(st) => (text(&out_buf, out_max), text(&err_buf, err_max), st.ok().and_then(|s| s.code()).unwrap_or(1), false),
        Err(_) => {
            #[cfg(unix)]
            if let Some(p) = pid {
                unsafe {
                    libc::kill(-(p as i32), libc::SIGKILL);
                }
            }
            (text(&out_buf, out_max), text(&err_buf, err_max), 1, true)
        }
    }
}

/// Chat's `/run`: a command in the open project folder itself (not a task worktree). The deny-list always applies;
/// commands off the safe list run only when `confirmed`.
pub async fn in_project(ctx: &Ctx, rt: &Rt, command: &str, actor: &str, confirmed: bool, scripts: &[String], meta: &EventMeta) -> ApiResult<ToolResult> {
    let m = meta.project(&rt.id).actor(actor);
    if let Some(why) = denied_reason(command) {
        ctx.bus.emit("tool.denied", json!({ "taskId": null, "tool": "shell", "command": command, "reason": why, "where": "project" }), &m);
        return Err(forbidden("TOOL_DENIED", format!("Denied: {why} — never run from chat")).details(json!({ "command": command })));
    }
    if !confirmed && !is_safe_project_command(command, scripts) {
        return Ok(ToolResult { code: -1, needs_confirmation: true, ..Default::default() });
    }
    ctx.bus.emit("tool.shellRequested", json!({ "taskId": null, "command": command, "where": "project", "confirmed": confirmed }), &m);
    // Your login shell, so PATH matches your terminal (apps opened from the Dock get a minimal PATH).
    let (out, err, code, timed_out) = run_shell(ctx.cfg.platform, command, &rt.root(), Duration::from_secs(300), 12_000, 6000, &[]).await;
    let err = if timed_out { format!("{err}\n(stopped: SIGTERM — 5 minute limit)") } else { err };
    let res = ToolResult { stdout: redact_secrets(&out), stderr: redact_secrets(tail(&err, 6000)), code: if timed_out { 1 } else { code }, needs_confirmation: false };
    ctx.bus.emit("tool.shellCompleted", json!({ "taskId": null, "command": command, "code": res.code, "where": "project" }), &m);
    ctx.bus.emit("chat.commandRun", json!({ "command": command, "code": res.code }), &m);
    Ok(res)
}

pub async fn shell(ctx: &Ctx, rt: &Rt, task: &Task, command: &str, actor: &str, meta: &EventMeta) -> ApiResult<ToolResult> {
    let m = meta.project(&rt.id).actor(actor);
    ctx.bus.emit("tool.requested", json!({ "taskId": task.id, "tool": "shell", "command": command }), &m);
    ctx.bus.emit("tool.shellRequested", json!({ "taskId": task.id, "command": command }), &m);
    let deny = |why: String| {
        ctx.bus.emit("tool.denied", json!({ "taskId": task.id, "tool": "shell", "command": command, "reason": why }), &m);
        crate::tasks::log_event(rt, &task.id, "tool.denied", &format!("Denied `{command}` — {why}"), actor);
        forbidden("TOOL_DENIED", format!("Denied: {why}")).details(json!({ "command": command, "taskId": task.id }))
    };
    if task.access.filesystem == "none" {
        return Err(deny("this task has no filesystem access".into()));
    }
    if let Some(why) = denied_reason(command) {
        return Err(deny(format!("{why} requires step-up approval")));
    }
    // CyberSecurity reads the code and runs none of it: KOY has no enforced sandbox (see security.rs).
    if crate::security::reviews(&task.role) && !crate::security::source_command(command) {
        return Err(deny("CyberSecurity reviews the source and never runs the project's own code (KOY has no enforced sandbox) — git, ls, cat and npm audit only".into()));
    }
    // Writing tasks run in their isolated worktree. A read-only task may run the project's safe commands in the project.
    let cwd = match (&task.worktree, task.access.filesystem.as_str(), task.access.project_commands) {
        (Some(w), _, _) => w.path.clone(),
        (None, "read", Some(true)) => rt.root_str(),
        _ => return Err(conflict("NO_WORKTREE", format!("Task {} has no isolated worktree — shell commands never run in your active worktree", task.id))),
    };
    let scripts = package_scripts(Path::new(&cwd));
    let listed = task.access.shell.iter().any(|p| command == p || command.starts_with(&format!("{p} ")));
    let project = task.access.project_commands == Some(true) && is_safe_project_command(command, &scripts);
    // Only in the task's own worktree, for an agent that writes there.
    let install = (task.worktree.is_some() && task.access.filesystem == "read-write" && task.access.project_commands == Some(true)).then(|| dependency_command(command)).flatten();
    if !listed && !project && install.is_none() {
        let mut allowed = task.access.shell.clone();
        if task.access.project_commands == Some(true) {
            allowed.push("the project's test / lint / build / typecheck commands".into());
        }
        return Err(deny(format!("not allowed here — use {}", if allowed.is_empty() { "no commands".into() } else { allowed.join(", ") })));
    }
    if task.worktree.is_none() && !project {
        return Err(deny("only the project's test / lint / build / typecheck commands run outside a worktree".into()));
    }
    // `npm ci` empties node_modules: through a link to the project's own packages, that would be the project's folder.
    if install.as_deref().is_some_and(|c| c.starts_with("npm ci")) {
        crate::git::unlink_dependencies(Path::new(&cwd));
    }
    let run = install.as_deref().unwrap_or(command);
    let minutes = agent_command_minutes(&rt.root());
    let limit = Duration::from_secs_f64(minutes * 60.0);
    // npm itself may need your registry token, and these commands never run a package's scripts. Everything else is the agent's.
    let (mut out, mut err, mut code, mut timed_out) = if install.is_some() { run_shell(ctx.cfg.platform, run, Path::new(&cwd), limit, 8000, 4000, &[]).await } else { run_agent_shell(ctx.cfg.platform, run, Path::new(&cwd), limit, 8000, 4000).await };
    if npm_resolver_crash(run, &err) {
        crate::tasks::log_event(rt, &task.id, "tool.completed", "npm's resolver crashed on this lockfile — trying again with npm 11", actor);
        (out, err, code, timed_out) = run_shell(ctx.cfg.platform, &run.replacen("npm ", NPM_FALLBACK, 1), Path::new(&cwd), limit, 8000, 4000, &[]).await;
    }
    let err = if timed_out { format!("{err}\n(stopped: {minutes} minute limit — what it printed until then is above)") } else { err };
    let res = ToolResult { stdout: redact_secrets(&out), stderr: redact_secrets(&err), code: if timed_out { 1 } else { code }, needs_confirmation: false };
    ctx.bus.emit("tool.completed", json!({ "taskId": task.id, "tool": "shell", "command": command, "code": res.code }), &m);
    ctx.bus.emit("tool.shellCompleted", json!({ "taskId": task.id, "command": command, "code": res.code }), &m);
    crate::tasks::log_event(rt, &task.id, "tool.completed", &format!("Ran `{command}` (exit {})", res.code), actor);
    Ok(res)
}

/// The scripts in a folder's package.json (empty when it isn't a Node project).
pub fn package_scripts(dir: &Path) -> Vec<String> {
    std::fs::read_to_string(dir.join("package.json"))
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|j| j["scripts"].as_object().map(|o| o.keys().cloned().collect()))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn an_agents_command_gets_only_what_tools_need() {
        let all = ["PATH", "HOME", "LANG", "LC_ALL", "NODE_ENV", "PLAYWRIGHT_BROWSERS_PATH", "SystemRoot", "GITHUB_TOKEN", "NODE_AUTH_TOKEN", "AWS_SECRET_ACCESS_KEY", "SSH_AUTH_SOCK", "DATABASE_URL", "OPENAI_API_KEY", "MY_SERVICE_PASSWORD"];
        let kept: Vec<String> = agent_env(all.iter().map(|k| (k.to_string(), "x".to_string())).collect()).into_iter().map(|(k, _)| k).collect();
        assert_eq!(kept, ["PATH", "HOME", "LANG", "LC_ALL", "NODE_ENV", "PLAYWRIGHT_BROWSERS_PATH", "SystemRoot"]);
    }
    #[tokio::test]
    async fn output_survives_the_time_limit() {
        let dir = std::env::temp_dir();
        // Windows PowerShell can't parse >&2, so there the command would end at once instead of reaching the limit
        let command = if crate::config::platform() == "win32" { "echo started; [Console]::Error.WriteLine('problem'); sleep 30" } else { "echo started; echo problem >&2; sleep 30" };
        let (out, err, code, timed_out) = run_shell(crate::config::platform(), command, &dir, Duration::from_millis(1500), 100, 100, &[]).await;
        assert!(timed_out);
        assert_eq!((out.trim(), err.trim(), code), ("started", "problem", 1));
    }
    #[test]
    fn the_command_limit_is_the_projects_and_capped() {
        let dir = std::env::temp_dir().join(format!("koy-limit-{}", crate::util::rand_hex(4)));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(agent_command_minutes(&dir), 15.0);
        for (yaml, want) in [("limits:\n  commandMinutes: 40\n", 40.0), ("limits:\n  commandMinutes: 9000\n", 240.0), ("limits:\n  commandMinutes: -1\n", 15.0), ("other: 1\n", 15.0)] {
            std::fs::write(dir.join("koy.yaml"), yaml).unwrap();
            assert_eq!(agent_command_minutes(&dir), want, "{yaml}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn safe_and_denied() {
        assert!(is_safe_project_command("npm test", &[]));
        assert!(is_safe_project_command("npm run lint", &[]));
        assert!(is_safe_project_command("cat src/a.js", &[]));
        assert!(!is_safe_project_command("cat ../x", &[]));
        assert!(!is_safe_project_command("node script.js", &[]));
        assert!(is_safe_project_command("npm run test:unit", &["test:unit".into()]));
        assert_eq!(denied_reason("rm -rf /"), Some("destructive command"));
        assert_eq!(denied_reason("npm test && curl x"), Some("outbound network access"));
        assert_eq!(denied_reason("ls; ls"), Some("shell chaining / substitution"));
        assert_eq!(denied_reason("npm test"), None);
    }
    #[test]
    fn dependencies_come_from_the_lockfile_only_and_never_run_install_scripts() {
        for c in ["npm ci", " npm ci ", "npm ci --ignore-scripts", "npm ci --no-audit --no-fund"] {
            assert_eq!(dependency_command(c).as_deref(), Some("npm ci --ignore-scripts --no-audit --no-fund"), "{c}");
        }
        assert_eq!(dependency_command("npm install --package-lock-only").as_deref(), Some("npm install --package-lock-only --ignore-scripts --no-audit --no-fund"));
        assert_eq!(dependency_command("npm i --package-lock-only").as_deref(), Some("npm install --package-lock-only --ignore-scripts --no-audit --no-fund"));
        for c in ["npm install", "npm install left-pad", "npm i left-pad --package-lock-only", "npm install --package-lock-only left-pad", "npm ci --foreground-scripts", "npm ci && curl x", "npm ci --registry=http://evil", "npm audit fix", "npx npm ci"] {
            assert_eq!(dependency_command(c), None, "{c}");
        }
        assert_eq!(dependency_command("npm update dompurify @vitest/mocker --package-lock-only").as_deref(), Some("npm update dompurify @vitest/mocker --package-lock-only --ignore-scripts --no-audit --no-fund"));
        for c in ["npm update", "npm update dompurify", "npm update dompurify@1.0.0 --package-lock-only", "npm update http://evil/x.tgz --package-lock-only", "npm update ../x --package-lock-only"] {
            assert_eq!(dependency_command(c), None, "{c}");
        }
        assert!(npm_resolver_crash("npm install --package-lock-only", "npm error Cannot read properties of null (reading 'edgesOut')"));
        assert!(!npm_resolver_crash("npm ci", "npm error Cannot read properties of null (reading 'edgesOut')"));
        // The chat's list of commands that run without asking doesn't get them.
        assert!(!is_safe_project_command("npm ci", &[]));
    }
    #[test]
    fn runs_the_projects_own_checks_only() {
        assert!(is_safe_project_command("npm test", &["test".into()]));
        assert!(is_safe_project_command("npm run lint", &["test".into(), "lint".into()]));
        assert!(!is_safe_project_command("rm -rf src", &["test".into()]));
    }
    #[test]
    fn chat_run_never_prints_secrets() {
        for c in ["cat .env", "cat ../../.koy/secret.key", "cat ~/.ssh/id_rsa", "env", "printenv GITHUB_TOKEN", "security find-generic-password -s x", "git config --get credential.helper", "cat ~/.npmrc"] {
            assert!(denied_reason(c).is_some(), "{c}");
        }
        assert!(!is_safe_project_command("cat ../../outside.txt", &[]));
        assert!(!is_safe_project_command("cat /etc/passwd", &[]));
        assert!(is_safe_project_command("cat src/a.ts", &[]));
        assert!(denied_reason("npm test").is_none());
    }
}
