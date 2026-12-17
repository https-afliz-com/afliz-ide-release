//! Open projects (one per window) and everything scoped to one: its saved state, git queue, runner and timers.

use crate::context::Ctx;
use crate::errors::{bad_request, not_found, ApiResult};
use crate::events::{on_events, EventMeta};
use crate::store::JsonStore;
use crate::types::*;
use crate::util::{now_iso, sha1_hex, sha256_hex, take};
use parking_lot::Mutex;
use serde_json::json;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

pub struct ProjectRt {
    pub id: String,
    pub project: Project,
    pub store: JsonStore<ProjectData>,
    /// Every git call on this repository runs one at a time, so a status refresh can never race a commit.
    pub git_lock: tokio::sync::Mutex<()>,
    pub git_creds: Mutex<Option<(i64, Option<String>)>>,
    /// Timers by key (retries, approvals) — replaced when scheduled again.
    pub timers: Mutex<HashMap<String, CancellationToken>>,
    /// Running agent loops by task.
    pub runners: Mutex<HashMap<String, (u64, CancellationToken)>>,
    /// Tasks whose worktree is still being prepared (the scheduler must not start them yet).
    pub preparing: Mutex<HashSet<String>>,
    /// Pipeline processes by run.
    pub pipeline_procs: Mutex<HashMap<String, CancellationToken>>,
    /// Chat sessions that already got the "big build" tip.
    pub tipped: Mutex<HashSet<String>>,
    /// Files attached to recent chat messages, for the follow-up questions (never written to disk).
    pub chat_files: Mutex<crate::chat_files::Cache>,
    /// The last `/mail inbox` listing per chat session.
    pub last_inbox: Mutex<HashMap<String, Vec<String>>>,
    pub monitor: crate::monitor::MonitorState,
    /// Stops the project's background loops when it unloads.
    pub stop: CancellationToken,
}
pub type Rt = Arc<ProjectRt>;

impl ProjectRt {
    pub fn root(&self) -> PathBuf {
        PathBuf::from(&self.project.path)
    }
    pub fn root_str(&self) -> String {
        self.project.path.clone()
    }
    pub fn name(&self) -> &str {
        &self.project.name
    }
}

/// Where a project's tasks, chat sessions and change sets live: in KOY's data folder on this device (keyed by the
/// project's real path), not inside the project. State saved by older builds in `<project>/.koy/state.json` moves over.
pub fn project_state_file(data_dir: &Path, project_path: &Path) -> PathBuf {
    let real = crate::util::real_path(project_path);
    let file = data_dir.join("projects").join(take(&sha256_hex(real.to_string_lossy().as_bytes()), 24)).join("state.json");
    let legacy = project_path.join(".koy").join("state.json");
    if !file.exists() && legacy.exists() {
        let _ = std::fs::create_dir_all(file.parent().unwrap());
        let _ = std::fs::copy(&legacy, &file);
        let _ = std::fs::rename(&legacy, format!("{}.moved-to-device", legacy.display()));
    }
    let _ = std::fs::create_dir_all(file.parent().unwrap());
    let _ = std::fs::write(file.parent().unwrap().join("project.txt"), format!("{}\n", real.display()));
    file
}

fn open_runtime(ctx: &Ctx, project: Project) -> Rt {
    let store = JsonStore::open(&project_state_file(&ctx.cfg.data_dir, Path::new(&project.path)), ProjectData::default);
    // Chat sessions saved by older builds may reference renamed model IDs.
    store.write_quiet(|d| {
        for s in d.sessions.iter_mut() {
            s.model_id = crate::seed::canonical_model_id(s.model_id.as_deref());
        }
    });
    let rt = Arc::new(ProjectRt {
        id: project.id.clone(),
        project,
        store,
        git_lock: tokio::sync::Mutex::new(()),
        git_creds: Mutex::new(None),
        timers: Mutex::new(HashMap::new()),
        runners: Mutex::new(HashMap::new()),
        preparing: Mutex::new(HashSet::new()),
        pipeline_procs: Mutex::new(HashMap::new()),
        tipped: Mutex::new(HashSet::new()),
        chat_files: Mutex::new(Default::default()),
        last_inbox: Mutex::new(HashMap::new()),
        monitor: Default::default(),
        stop: CancellationToken::new(),
    });
    crate::git::exclude_koy_dir(&rt);
    crate::tasks::recover_on_startup(ctx, &rt);
    import_headless_tasks(ctx, &rt);
    crate::tasks::start_housekeeping(ctx, &rt);
    crate::loops::init(ctx, &rt);
    crate::security::audit_run::init(ctx, &rt);
    crate::pipelines::init(ctx, &rt);
    crate::monitor::init(ctx, &rt);
    // Every time the project opens, the agents refresh what they know about it.
    let conv = crate::chat_context::project_conventions(&rt.root());
    let mut top: Vec<String> = std::fs::read_dir(rt.root())
        .map(|r| {
            r.flatten()
                .filter(|d| {
                    let n = d.file_name().to_string_lossy().into_owned();
                    !n.starts_with('.') && n != "node_modules"
                })
                .map(|d| format!("{}{}", d.file_name().to_string_lossy(), if d.path().is_dir() { "/" } else { "" }))
                .collect()
        })
        .unwrap_or_default();
    top.sort();
    top.truncate(20);
    let mut facts = conv.lines.clone();
    if !top.is_empty() {
        facts.push(format!("Top-level: {}", top.join(", ")));
    }
    crate::memory::learn_project(ctx, &crate::memory::project_key(&rt.root_str()), &facts);
    rt.store.save();
    rt
}

/// Tasks the KOY CLI ran on its own (when the app wasn't open: ~/.koy/headless) for this project come into the app.
fn import_headless_tasks(ctx: &Ctx, rt: &Rt) {
    let dir = crate::util::home_dir().join(".koy").join("headless");
    if crate::util::real_path(&ctx.cfg.data_dir) == crate::util::real_path(&dir) || ctx.sandbox() {
        return;
    }
    let real = crate::util::real_path(&rt.root());
    let file = dir.join("projects").join(take(&sha256_hex(real.to_string_lossy().as_bytes()), 24)).join("state.json");
    let Some(other) = std::fs::read_to_string(&file).ok().and_then(|s| serde_json::from_str::<ProjectData>(&s).ok()) else { return };
    rt.store.write(|d| {
        let done: HashSet<String> = d.imported_headless.clone().unwrap_or_default().into_iter().collect();
        let fresh: Vec<Task> = other.tasks.iter().filter(|t| !done.contains(&t.id) && ["done", "failed", "cancelled"].contains(&t.status.as_str())).cloned().collect();
        if fresh.is_empty() {
            return;
        }
        let mut seq = d.task_seq.unwrap_or_else(|| crate::tasks::max_task_number(&d.tasks));
        let mut ids: BTreeMap<String, String> = BTreeMap::new();
        for t in &fresh {
            seq += 1;
            ids.insert(t.id.clone(), format!("t-{seq}"));
        }
        d.task_seq = Some(seq);
        let mut done = done;
        for t in fresh {
            let id = ids[&t.id].clone();
            let mut nt = t.clone();
            nt.id = id.clone();
            nt.parent_id = t.parent_id.as_ref().and_then(|p| ids.get(p).cloned());
            nt.depends_on = t.depends_on.iter().map(|x| ids.get(x).cloned().unwrap_or_else(|| x.clone())).collect();
            nt.file_path = format!(".koy/tasks/{id}.md");
            nt.worktree = None;
            nt.notes = format!("{}\n(From the KOY CLI, where it was {}.)\n", t.notes, t.id);
            nt.evidence.task_id = id.clone();
            d.tasks.push(nt);
            for e in other.events.iter().filter(|x| x.task_id == t.id) {
                d.seq += 1;
                d.events.push(TaskEvent { id: format!("ev-{}", d.seq), task_id: id.clone(), ..e.clone() });
            }
            d.seq += 1;
            d.events.push(TaskEvent { id: format!("ev-{}", d.seq), task_id: id.clone(), kind: "task.imported".into(), timestamp: now_iso(), actor: "system".into(), text: format!("Run with the KOY CLI ({} there)", t.id), payload_ref: None });
            done.insert(t.id.clone());
        }
        d.imported_headless = Some(done.into_iter().collect());
    });
}

/// A new project folder for something that doesn't exist yet (Chat with no folder open): a folder named after the
/// request in `parent_dir` (default ~/KOY Projects; never overwriting), a Git repository with a README, a first commit.
pub fn create_project_folder(description: &str, name: Option<&str>, parent_dir: Option<&str>) -> ApiResult<(PathBuf, Option<String>)> {
    // Named after what comes before a list or the first sentence ("Build a counter library: 1. … 2. …" → counter-library).
    let src = name.unwrap_or(description);
    let head = crate::fre!(r":\s|(?<=[.!?])\s|\s1[.)]\s|\n").split(src).next().and_then(|r| r.ok()).unwrap_or(src).to_string();
    let base = crate::re!(r"\b(please|build|create|make|write|a|an|the|new|app|for|me|with|that|and)\b").replace_all(&head.to_lowercase(), " ").into_owned();
    let base = crate::re!(r"[^a-z0-9]+").replace_all(&base, "-").into_owned();
    let base = base.trim_matches('-').split('-').take(4).collect::<Vec<_>>().join("-");
    let base = if base.is_empty() { "new-project".to_string() } else { base };
    let parent = parent_dir.map(PathBuf::from).unwrap_or_else(|| crate::util::home_dir().join("KOY Projects"));
    std::fs::create_dir_all(&parent).map_err(|e| bad_request("PROJECTS_DIR_UNAVAILABLE", format!("Can't create projects in {}: {e} — choose another place (Change…)", parent.display())))?;
    let mut dir = parent.join(&base);
    let mut n = 2;
    while dir.exists() {
        dir = parent.join(format!("{base}-{n}"));
        n += 1;
    }
    std::fs::create_dir(&dir)?;
    let title = dir.file_name().unwrap().to_string_lossy().replace('-', " ");
    let title = crate::re!(r"\b\w").replace_all(&title, |c: &regex::Captures| c[0].to_uppercase()).into_owned();
    std::fs::write(dir.join("README.md"), format!("# {title}\n\n{}\n\n_Started from KOY IDE 2 chat._\n", description.trim()))?;
    std::fs::write(dir.join(".gitignore"), "node_modules/\ndist/\n.env\n")?;
    let warning = init_git(&dir, &format!("Start {title}"));
    Ok((dir, warning))
}

/// Git for a new project, tolerant of the machines it runs on: old Git (no `init -b`), no Git name / email (a local one
/// is set), and Git missing or blocked. The folder is created either way; what went wrong comes back as a warning.
pub fn init_git(dir: &Path, message: &str) -> Option<String> {
    let run = |args: &[&str]| -> Result<(), String> {
        let o = std::process::Command::new("git").args(args).current_dir(dir).output().map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                "Git is not installed (or not on PATH)".to_string()
            } else if e.kind() == std::io::ErrorKind::PermissionDenied {
                "starting Git was blocked by the system (security software?)".to_string()
            } else {
                e.to_string()
            }
        })?;
        if o.status.success() {
            Ok(())
        } else {
            Err(String::from_utf8_lossy(&o.stderr).trim().lines().last().unwrap_or("git failed").to_string())
        }
    };
    if let Err(e) = run(&["init", "-q", "-b", "main"]).or_else(|_| run(&["init", "-q"]).and_then(|_| run(&["symbolic-ref", "HEAD", "refs/heads/main"]))) {
        return Some(format!("The project was created without Git — {e}. Agents need Git to work in isolated copies: install Git (git-scm.com) or allow it, then run \"git init\" in {}.", dir.display()));
    }
    let r = run(&["add", "-A"]).and_then(|_| {
        if run(&["config", "user.email"]).is_err() {
            run(&["config", "user.name", "KOY IDE 2"])?;
            run(&["config", "user.email", "koy@localhost"])?;
        }
        run(&["commit", "-q", "-m", message])
    });
    r.err().map(|e| format!("Git was set up, but the first commit failed — {e}. Commit the files yourself before starting agent tasks."))
}

/// Open projects, keyed by id. A new window = a new project id.
#[derive(Default)]
pub struct Registry {
    open: Mutex<BTreeMap<String, Rt>>,
    order: Mutex<Vec<String>>,
    /// Closed in its window but still working: kept running until its tasks and loops finish, then unloaded.
    detached: Mutex<HashSet<String>>,
}

impl Registry {
    pub fn watch(ctx: &Ctx) {
        let ctx2 = ctx.clone();
        on_events(ctx.bus.subscribe(), move |e| {
            if let Some(pid) = &e.project_id {
                if (e.kind.starts_with("task.") || e.kind.starts_with("loop.")) && ctx2.projects.detached.lock().contains(pid) {
                    ctx2.projects.unload_if_idle(&ctx2, pid);
                }
            }
        });
    }
    /// Agents still at work in this project (tasks queued or running, loops in progress).
    pub fn busy(rt: &Rt) -> bool {
        rt.store.read(|d| d.tasks.iter().any(|t| ["queued", "running"].contains(&t.status.as_str())) || d.loop_runs().iter().any(|r| ["running", "awaiting-input"].contains(&r.status.as_str())))
    }
    fn unload(&self, rt: &Rt) {
        rt.stop.cancel();
        rt.store.flush();
        self.open.lock().remove(&rt.id);
        self.order.lock().retain(|x| x != &rt.id);
    }
    fn unload_if_idle(&self, _ctx: &Ctx, id: &str) {
        let Some(rt) = self.open.lock().get(id).cloned() else { return };
        if Self::busy(&rt) {
            return;
        }
        self.detached.lock().remove(id);
        self.unload(&rt);
    }

    pub fn all(&self) -> Vec<Rt> {
        let open = self.open.lock();
        self.order.lock().iter().filter_map(|id| open.get(id).cloned()).collect()
    }
    pub fn get(&self, id: &str) -> ApiResult<Rt> {
        self.open.lock().get(id).cloned().ok_or_else(|| not_found("Project", id))
    }
    pub fn recent(&self, ctx: &Ctx) -> Vec<serde_json::Value> {
        ctx.global
            .read(|g| g.recent.clone())
            .into_iter()
            .filter(|p| Path::new(p).exists())
            .map(|p| json!({ "path": p, "name": Path::new(&p).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default() }))
            .collect()
    }

    /// Tasks without a folder open: every open and recent project's tasks (not archived or in the Trash), newest first.
    /// Projects that aren't open are read from their saved state on this device — nothing is opened.
    pub fn tasks_everywhere(&self, ctx: &Ctx, limit: usize) -> Vec<(String, String, Option<String>, Vec<Task>)> {
        let pick = |ts: Vec<Task>| {
            let mut v: Vec<Task> = ts.into_iter().filter(|t| t.archived_at.is_none() && t.trashed_at.is_none()).collect();
            v.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
            v.truncate(limit);
            v
        };
        let mut out = vec![];
        let mut seen: HashSet<String> = HashSet::new();
        for rt in self.all() {
            seen.insert(rt.root_str());
            out.push((rt.root_str(), rt.project.name.clone(), Some(rt.id.clone()), pick(rt.store.read(|d| d.tasks.clone()))));
        }
        for r in self.recent(ctx) {
            let path = crate::util::js_str(&r["path"]);
            if seen.contains(&path) {
                continue;
            }
            let f = project_state_file(&ctx.cfg.data_dir, Path::new(&path));
            let tasks: Vec<Task> = std::fs::read_to_string(&f).ok().and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok()).and_then(|v| serde_json::from_value(v["tasks"].clone()).ok()).unwrap_or_default();
            out.push((path, crate::util::js_str(&r["name"]), None, pick(tasks)));
        }
        out
    }

    pub async fn open_folder(&self, ctx: &Ctx, p: &str, is_new: bool, meta: &EventMeta) -> ApiResult<(Project, bool)> {
        let home = crate::util::home_dir();
        let expanded = if p == "~" {
            home.clone()
        } else if let Some(rest) = p.strip_prefix("~/").or_else(|| p.strip_prefix("~\\")) {
            home.join(rest)
        } else {
            PathBuf::from(p)
        };
        let abs = if expanded.is_absolute() { expanded } else { std::env::current_dir().unwrap_or_default().join(expanded) };
        let abs = normalize(&abs);
        if !abs.is_dir() {
            return Err(bad_request("NOT_A_DIRECTORY", format!("{p} is not a folder")));
        }
        let abs_s = abs.to_string_lossy().into_owned();
        let id = take(&sha1_hex(abs_s.as_bytes()), 10).to_string();
        self.detached.lock().remove(&id); // reopened while its tasks were still running: it's the window's again
        let existing = self.open.lock().get(&id).cloned();
        let rt = match existing {
            Some(rt) => rt,
            None => {
                let project = Project {
                    id: id.clone(),
                    path: abs_s.clone(),
                    name: abs.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_else(|| abs_s.clone()),
                    is_git_repo: abs.join(".git").exists(),
                    opened_at: now_iso(),
                };
                let rt = open_runtime(ctx, project);
                self.open.lock().insert(id.clone(), rt.clone());
                self.order.lock().push(id.clone());
                rt
            }
        };
        ctx.global.write(|g| {
            g.recent.retain(|x| x != &abs_s);
            g.recent.insert(0, abs_s.clone());
            g.recent.truncate(10);
        });
        ctx.bus.emit("project.opened", json!({ "path": abs_s }), &meta.project(&id));
        let trust_required = is_new && crate::trust::get(ctx, &rt).and_then(|t| t.accepted_at).is_none();
        if trust_required {
            crate::trust::assess(ctx, &rt, &EventMeta::of_project(&id)).await;
        }
        Ok((rt.project.clone(), trust_required))
    }

    /// Close the folder in its window. Agents at work keep working: the project stays loaded until they finish.
    pub fn close(&self, ctx: &Ctx, id: &str) -> ApiResult<()> {
        let rt = self.get(id)?;
        rt.store.flush();
        let working = Self::busy(&rt);
        if working {
            self.detached.lock().insert(id.into());
        } else {
            self.unload(&rt);
        }
        ctx.bus.emit("project.closed", json!({ "path": rt.root_str(), "stillWorking": working }), &EventMeta::of_project(id));
        Ok(())
    }
}

/// Lexically normalize (resolve `.` and `..`) without touching the disk (like path.resolve).
pub fn normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    fn git_out(dir: &Path, args: &[&str]) -> String {
        String::from_utf8_lossy(&std::process::Command::new("git").args(args).current_dir(dir).output().unwrap().stdout).trim().to_string()
    }
    #[test]
    fn new_projects_from_chat() {
        let _g = PATH_LOCK.lock();
        let parent = std::env::temp_dir().join(format!("koy-newproj-{}", crate::util::rand_hex(6)));
        let p = parent.to_str().unwrap();
        let (a, _) = create_project_folder("Build a counter library: 1. a Counter class 2. tests", None, Some(p)).unwrap();
        let (b, _) = create_project_folder("Build a counter library: 1. a Counter class 2. tests", None, Some(p)).unwrap();
        assert_eq!(a.file_name().unwrap(), "counter-library");
        assert_eq!(b.file_name().unwrap(), "counter-library-2");
        assert_eq!(create_project_folder("Please make me a weather dashboard with charts.", None, Some(p)).unwrap().0.file_name().unwrap(), "weather-dashboard-charts");
        assert_eq!(create_project_folder("!!!", None, Some(p)).unwrap().0.file_name().unwrap(), "new-project");
        assert_eq!(std::fs::read_to_string(a.join("README.md")).unwrap(), "# Counter Library\n\nBuild a counter library: 1. a Counter class 2. tests\n\n_Started from KOY IDE 2 chat._\n");
        assert_eq!(git_out(&a, &["log", "--format=%s"]), "Start Counter Library");
        assert_eq!(git_out(&a, &["status", "--short"]), "");
        let _ = std::fs::remove_dir_all(parent);
    }
    #[cfg(unix)]
    #[test]
    fn new_projects_without_git_or_with_old_git() {
        let parent = std::env::temp_dir().join(format!("koy-newproj-nogit-{}", crate::util::rand_hex(6)));
        std::fs::create_dir_all(&parent).unwrap();
        // No git at all: a folder anyway, and a warning.
        let empty = parent.join("no-git-bin");
        std::fs::create_dir_all(&empty).unwrap();
        let warn = with_path(&empty.to_string_lossy(), || init_git(&parent, "x"));
        assert!(warn.unwrap().contains("created without Git — Git is not installed"));
        // Git older than 2.28 has no "init -b".
        let real = String::from_utf8(std::process::Command::new("which").arg("git").output().unwrap().stdout).unwrap().trim().to_string();
        let bin = parent.join("old-git-bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("git"), format!("#!/bin/sh\nfor a in \"$@\"; do [ \"$a\" = \"-b\" ] && [ \"$1\" = \"init\" ] && {{ echo \"error: unknown switch\" >&2; exit 129; }}; done\nexec \"{real}\" \"$@\"\n")).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(bin.join("git"), std::fs::Permissions::from_mode(0o755)).unwrap();
        let dir = parent.join("old");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("README.md"), "x").unwrap();
        let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default());
        assert_eq!(with_path(&path, || init_git(&dir, "Start")), None);
        assert_eq!(git_out(&dir, &["branch", "--show-current"]), "main");
        let _ = std::fs::remove_dir_all(parent);
    }
    /// Tests that change PATH, and tests that need the real git from it, run one at a time (PATH is the process's).
    static PATH_LOCK: parking_lot::Mutex<()> = parking_lot::Mutex::new(());
    /// Run with this PATH.
    fn with_path<T>(path: &str, f: impl FnOnce() -> T) -> T {
        let _g = PATH_LOCK.lock();
        let old = std::env::var("PATH").unwrap_or_default();
        unsafe { std::env::set_var("PATH", path) };
        let r = f();
        unsafe { std::env::set_var("PATH", old) };
        r
    }
}
