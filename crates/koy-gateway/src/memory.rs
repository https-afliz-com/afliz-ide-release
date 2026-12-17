//! What the agents learn from working with you — their context memory and skills. Learned quietly while you work and
//! given back to them in their instructions; never shown in the app or returned by the API (only counts are).
//!
//! - You (every agent, every project): preferences you state in chat; "forget …" removes them.
//! - The project: its conventions and layout, refreshed every time it opens, plus commands that worked.
//! - Each agent: skills (what worked) and lessons (why tasks failed, were rejected or declined), per project.
//!
//! Stored in one AES-256-GCM file in KOY's data folder; its key is kept in the secret store. Credentials never stored.

use crate::context::Ctx;
use crate::secrets::SecretStore;
use crate::types::Task;
use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Note {
    pub text: String,
    pub weight: f64,
    pub seen: f64,
    pub at: String,
    pub source: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AgentMemory {
    #[serde(default)]
    pub skills: Vec<Note>,
    #[serde(default)]
    pub lessons: Vec<Note>,
}
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ProjectMemory {
    #[serde(default)]
    pub facts: Vec<Note>,
    #[serde(default)]
    pub agents: BTreeMap<String, AgentMemory>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryData {
    pub version: u8,
    #[serde(default)]
    pub user: Vec<Note>,
    #[serde(default)]
    pub projects: BTreeMap<String, ProjectMemory>,
}
impl Default for MemoryData {
    fn default() -> Self {
        Self { version: 1, user: vec![], projects: BTreeMap::new() }
    }
}

const MAX_USER: usize = 40;
const MAX_FACTS: usize = 40;
const MAX_SKILLS: usize = 24;
const MAX_LESSONS: usize = 24;
const KEY_ID: &str = "memory:key";

fn words(s: &str) -> HashSet<String> {
    crate::re!(r"[a-z0-9_.\-/]{3,}").find_iter(&s.to_lowercase()).map(|m| m.as_str().to_string()).collect()
}
fn norm(s: &str) -> String {
    crate::re!(r"[^a-z0-9]+").replace_all(&s.to_lowercase(), " ").trim().to_string()
}
/// Higher = keep and show first: weight, how often it came up, and how recent it is (half-life ~30 days).
fn score(n: &Note) -> f64 {
    let age = (crate::util::now_ms() - crate::util::parse_ms(&n.at).unwrap_or(0)) as f64;
    (n.weight + (1.0 + n.seen).log2()) * 0.5f64.powf(age / (30.0 * 86_400_000.0))
}

#[derive(Debug, PartialEq)]
pub enum Preference {
    Remember(String, f64),
    Forget(String),
}

/// A chat message that states a preference or a fact to remember (not a question, a command or a task request).
pub fn preference_in(text: &str) -> Option<Preference> {
    let t = crate::util::squash_ws(text.trim());
    if t.is_empty() || t.starts_with('/') || t.chars().count() > 400 {
        return None;
    }
    if let Ok(Some(c)) = crate::fre!(r"(?i)^(?:please\s+)?forget (?:that |about )?(.{3,200}?)[.!]?$").captures(&t) {
        return Some(Preference::Forget(c[1].to_string()));
    }
    if let Ok(Some(c)) = crate::fre!(r"(?i)^(?:please\s+)?(?:remember|note|keep in mind)(?: that)?[:,]?\s+(.{5,300}?)[.!]?$").captures(&t) {
        return Some(Preference::Remember(c[1].to_string(), 3.0));
    }
    if crate::re!(r"\?\s*$").is_match(&t) {
        return None;
    }
    // Sentences of the message that state how the user wants things done.
    let sentences: Vec<String> = split_sentences(&t).into_iter().filter(|s| (8..=240).contains(&s.chars().count())).collect();
    let pref = sentences.into_iter().find(|s| {
        crate::re!(r"(?i)\b(always|never|from now on|i prefer|prefer\b|please (?:use|don't|do not|avoid|keep)|don't ever|do not ever|i (?:like|want) (?:you to|my|the|it)|use \S+ instead of|instead of \S+ use|my name is|call me)\b").is_match(s)
    })?;
    Some(Preference::Remember(crate::re!(r"[.!]+$").replace(&pref, "").into_owned(), 2.0))
}
/// `text.split(/(?<=[.!])\s+/)`.
pub fn split_sentences(t: &str) -> Vec<String> {
    let mut out = vec![];
    let mut cur = String::new();
    let mut chars = t.chars().peekable();
    while let Some(c) = chars.next() {
        cur.push(c);
        if (c == '.' || c == '!') && chars.peek().is_some_and(|n| n.is_whitespace()) {
            while chars.peek().is_some_and(|n| n.is_whitespace()) {
                chars.next();
            }
            out.push(std::mem::take(&mut cur));
        }
    }
    out.push(cur);
    out
}

pub struct Memory {
    data: Mutex<MemoryData>,
    key: [u8; 32],
    file: PathBuf,
    pending: AtomicBool,
}

impl Memory {
    pub fn new(data_dir: &Path, secrets: &dyn SecretStore) -> Self {
        let file = data_dir.join("memory.enc");
        let k = match secrets.get(KEY_ID) {
            Some(k) => k,
            None => {
                let mut b = [0u8; 32];
                rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut b);
                let k = base64::engine::general_purpose::STANDARD.encode(b);
                let _ = secrets.set(KEY_ID, &k);
                k
            }
        };
        let mut key = [0u8; 32];
        if let Ok(b) = base64::engine::general_purpose::STANDARD.decode(k) {
            if b.len() == 32 {
                key.copy_from_slice(&b);
            }
        }
        let data = std::fs::read(&file)
            .ok()
            .and_then(|b| {
                if b.len() < 28 {
                    return None;
                }
                let mut ct = b[28..].to_vec();
                ct.extend_from_slice(&b[12..28]);
                let plain = Aes256Gcm::new_from_slice(&key).ok()?.decrypt(Nonce::from_slice(&b[..12]), ct.as_ref()).ok()?;
                serde_json::from_slice::<MemoryData>(&plain).ok()
            })
            .unwrap_or_default(); // first run, or the key changed: start fresh
        Self { data: Mutex::new(data), key, file, pending: AtomicBool::new(false) }
    }

    fn save(ctx: &Ctx) {
        if ctx.memory.pending.swap(true, Ordering::SeqCst) {
            return;
        }
        let ctx2 = ctx.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            ctx2.memory.flush();
        });
    }
    pub fn flush(&self) {
        self.pending.store(false, Ordering::SeqCst);
        let json = serde_json::to_vec(&*self.data.lock()).unwrap_or_default();
        let Ok(cipher) = Aes256Gcm::new_from_slice(&self.key) else { return };
        let mut iv = [0u8; 12];
        rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut iv);
        let Ok(ct_tag) = cipher.encrypt(Nonce::from_slice(&iv), json.as_ref()) else { return };
        let (ct, tag) = ct_tag.split_at(ct_tag.len() - 16);
        let mut out = iv.to_vec();
        out.extend_from_slice(tag);
        out.extend_from_slice(ct);
        let tmp = PathBuf::from(format!("{}.{}.tmp", self.file.display(), std::process::id()));
        if std::fs::write(&tmp, out).is_ok() {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
            }
            let _ = std::fs::rename(&tmp, &self.file);
        }
    }
}

pub fn enabled(ctx: &Ctx) -> bool {
    ctx.global.read(|g| g.settings.agent_memory != Some(false))
}

/// Counts only — what was learned is never returned.
pub fn status(ctx: &Ctx) -> serde_json::Value {
    let d = ctx.memory.data.lock();
    let facts: usize = d.projects.values().map(|p| p.facts.len()).sum();
    let skills: usize = d.projects.values().flat_map(|p| p.agents.values()).map(|a| a.skills.len()).sum();
    let lessons: usize = d.projects.values().flat_map(|p| p.agents.values()).map(|a| a.lessons.len()).sum();
    serde_json::json!({ "enabled": enabled(ctx), "preferences": d.user.len(), "projectFacts": facts, "skills": skills, "lessons": lessons })
}
pub fn forget_all(ctx: &Ctx) {
    *ctx.memory.data.lock() = MemoryData::default();
    ctx.memory.flush();
}

/// Add or reinforce a note (same meaning → seen again, weight kept at the higher value). Secrets are never kept.
fn remember(list: &mut Vec<Note>, text: &str, weight: f64, source: &str, max: usize) {
    let clean = crate::util::take(&crate::redact::redact_secrets(text.trim()), 300).to_string();
    if clean.is_empty() || clean.contains("[redacted]") {
        return;
    }
    let n = norm(&clean);
    let now = crate::util::now_iso();
    if let Some(same) = list.iter_mut().find(|x| norm(&x.text) == n) {
        same.seen += 1.0;
        same.weight = same.weight.max(weight);
        same.at = now;
        same.text = clean;
    } else {
        list.push(Note { text: clean, weight, seen: 1.0, at: now, source: source.into() });
    }
    if list.len() > max {
        list.sort_by(|a, b| score(b).partial_cmp(&score(a)).unwrap_or(std::cmp::Ordering::Equal));
        list.truncate(max);
    }
}

fn with<R>(ctx: &Ctx, f: impl FnOnce(&mut MemoryData) -> R) -> Option<R> {
    if !enabled(ctx) {
        return None;
    }
    let r = f(&mut ctx.memory.data.lock());
    Memory::save(ctx);
    Some(r)
}

/// Every time a project opens: its conventions and layout (replacing what was detected before).
pub fn learn_project(ctx: &Ctx, project: &str, facts: &[String]) {
    with(ctx, |d| {
        let p = d.projects.entry(project.into()).or_default();
        p.facts.retain(|f| f.source != "project-scan");
        for f in facts {
            remember(&mut p.facts, f, 1.5, "project-scan", MAX_FACTS);
        }
    });
}

/// A chat message: preferences and "remember …" become notes for every agent; "forget …" removes matching ones.
pub fn learn_from_chat(ctx: &Ctx, text: &str) -> Option<&'static str> {
    let p = preference_in(text)?;
    with(ctx, |d| match p {
        Preference::Forget(what) => {
            let w = words(&what);
            let need = ((w.len() as f64 * 0.6).ceil() as usize).max(1);
            let hit = |n: &Note| words(&n.text).iter().filter(|x| w.contains(*x)).count() >= need;
            let before = d.user.len();
            d.user.retain(|n| !hit(n));
            for pm in d.projects.values_mut() {
                pm.facts.retain(|n| n.source == "project-scan" || !hit(n));
            }
            if d.user.len() != before { Some("forgot") } else { None }
        }
        Preference::Remember(t, w) => {
            remember(&mut d.user, &t, w, "chat", MAX_USER);
            Some("remembered")
        }
    })
    .flatten()
}

/// A finished, failed or rejected task: skills from what worked, lessons from what didn't — for the agent that ran it.
pub fn learn_from_task(ctx: &Ctx, project: &str, t: &Task, outcome: &str, why: Option<&str>) {
    with(ctx, |d| {
        if outcome == "done" {
            let passed = t.evidence.tests.starts_with("passed");
            {
                let a = d.projects.entry(project.into()).or_default().agents.entry(t.role.clone()).or_default();
                for c in &t.evidence.commands {
                    let extra = if passed && crate::re!(r"\btest\b").is_match(c) { " and its tests pass" } else { "" };
                    remember(&mut a.skills, &format!("`{c}` works in this project{extra}"), 1.5, "task", MAX_SKILLS);
                }
                let files = &t.evidence.files_changed;
                if (2..=6).contains(&files.len()) {
                    remember(&mut a.skills, &format!("Changes like \"{}\" touched {}", crate::util::take(&t.goal, 80), files.join(", ")), 1.0, "task", MAX_SKILLS);
                }
                if t.result.as_ref().is_some_and(|r| crate::re!(r"(?i)VERDICT:\s*PASS").is_match(&r.summary)) {
                    let cmds = if t.evidence.commands.is_empty() { "reading the code".to_string() } else { t.evidence.commands.join(", ") };
                    remember(&mut a.skills, &format!("Verified with: {cmds}"), 1.0, "task", MAX_SKILLS);
                }
            }
            let p = d.projects.entry(project.into()).or_default();
            for c in &t.evidence.commands {
                remember(&mut p.facts, &format!("`{c}` runs in this project"), 1.0, "task", MAX_FACTS);
            }
        } else {
            let reason = crate::util::take(&crate::util::squash_ws(why.unwrap_or(&t.next_action)), 220).to_string();
            if reason.is_empty() {
                return;
            }
            let label = match outcome {
                "rejected" => "The user rejected a change",
                "declined" => "The user declined a task",
                _ => "A task failed",
            };
            let a = d.projects.entry(project.into()).or_default().agents.entry(t.role.clone()).or_default();
            remember(&mut a.lessons, &format!("{label} (\"{}\"): {reason}", crate::util::take(&t.goal, 70)), if outcome == "failed" { 1.5 } else { 2.5 }, outcome, MAX_LESSONS);
            // What the user says when rejecting is also how they want things done.
            if outcome != "failed" {
                if let Some(w) = why {
                    remember(&mut d.user, &format!("When reviewing work the user said: {}", crate::util::take(w, 200)), 1.5, outcome, MAX_USER);
                }
            }
        }
    });
}

/// Something that worked (a pipeline step, a command): a skill of that agent in this project.
pub fn learn_skill(ctx: &Ctx, project: &str, agent: &str, text: &str) {
    with(ctx, |d| remember(&mut d.projects.entry(project.into()).or_default().agents.entry(agent.into()).or_default().skills, text, 2.0, "pipeline", MAX_SKILLS));
}
/// A skill you gave an agent: weighs more than a learned one.
pub fn add_skill(ctx: &Ctx, project: &str, agent: &str, text: &str) -> bool {
    with(ctx, |d| remember(&mut d.projects.entry(project.into()).or_default().agents.entry(agent.into()).or_default().skills, text, 3.0, "you", MAX_SKILLS)).is_some()
}
/// How many skills an agent has in this project (counts only).
pub fn skill_count(ctx: &Ctx, project: &str, agent: &str) -> usize {
    ctx.memory.data.lock().projects.get(project).and_then(|p| p.agents.get(agent)).map(|a| a.skills.len()).unwrap_or(0)
}
// ── consolidation (once a day) ───────────────────────────────────────────────────────────────────────────────

/// Notes that say nearly the same thing (most of their words shared) become one; notes that have faded (old and
/// seldom seen) go — except what you told an agent yourself. Memory of projects whose folder is gone goes too.
pub fn consolidate(ctx: &Ctx) -> usize {
    let removed = with(ctx, |d| {
        let before = d.projects.len();
        d.projects.retain(|path, _| Path::new(path).exists());
        let mut n = before - d.projects.len();
        n += tidy(&mut d.user);
        for p in d.projects.values_mut() {
            n += tidy(&mut p.facts);
            for a in p.agents.values_mut() {
                n += tidy(&mut a.skills) + tidy(&mut a.lessons);
            }
            p.agents.retain(|_, a| !a.skills.is_empty() || !a.lessons.is_empty());
        }
        n
    })
    .unwrap_or(0);
    if removed > 0 {
        ctx.memory.flush();
    }
    removed
}
pub fn start(ctx: &Ctx) {
    let ctx = ctx.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(24 * 3600)).await;
            consolidate(&ctx);
        }
    });
}
const FADED: f64 = 0.25; // weight 1, seen once: about 3 months untouched
fn tidy(list: &mut Vec<Note>) -> usize {
    let before = list.len();
    let mut out: Vec<Note> = vec![];
    for n in std::mem::take(list) {
        let w = words(&n.text);
        let same = out.iter_mut().find(|o| {
            let ow = words(&o.text);
            let shared = w.intersection(&ow).count() as f64;
            !w.is_empty() && shared / (w.len().max(ow.len()) as f64) >= 0.8
        });
        match same {
            Some(o) => {
                if n.at > o.at {
                    o.text = n.text;
                    o.at = n.at;
                }
                o.seen += n.seen;
                o.weight = o.weight.max(n.weight);
                if n.source == "you" {
                    o.source = n.source;
                }
            }
            None => out.push(n),
        }
    }
    out.retain(|n| n.source == "you" || score(n) >= FADED);
    *list = out;
    before - list.len()
}

/// Tests, lint, type checks and builds — the commands whose exit code says whether the code is right.
pub fn is_check_command(cmd: &str) -> bool {
    crate::re!(r"(?i)\b(test|tests|pytest|vitest|jest|lint|eslint|ruff|clippy|tsc|typecheck|mypy|vet|check|build)\b").is_match(cmd)
}
/// Something that went wrong, and why: a lesson, so the agent avoids it next time.
pub fn learn_lesson(ctx: &Ctx, project: &str, agent: &str, text: &str) {
    with(ctx, |d| remember(&mut d.projects.entry(project.into()).or_default().agents.entry(agent.into()).or_default().lessons, text, 2.0, "pipeline", MAX_LESSONS));
}

fn top(list: &[Note], n: usize, goal: &str) -> Vec<String> {
    let g = words(goal);
    let rel = |x: &Note| if g.is_empty() { 0 } else { words(&x.text).iter().filter(|w| g.contains(*w)).count() };
    let mut v: Vec<&Note> = list.iter().collect();
    v.sort_by(|a, b| rel(b).cmp(&rel(a)).then(score(b).partial_cmp(&score(a)).unwrap_or(std::cmp::Ordering::Equal)));
    v.into_iter().take(n).map(|x| x.text.clone()).collect()
}

/// Lines for an agent's brief (or the Orchestrator's prompt when `agent` is None). Empty when nothing is known.
pub fn context_for(ctx: &Ctx, project: &str, agent: Option<&str>, goal: &str) -> Vec<String> {
    if !enabled(ctx) {
        return vec![];
    }
    let d = ctx.memory.data.lock();
    let p = d.projects.get(project);
    let user = top(&d.user, 8, goal);
    let facts = top(p.map(|p| p.facts.as_slice()).unwrap_or(&[]), 10, goal);
    let (skills, lessons) = match agent {
        Some(a) => {
            let am = p.and_then(|p| p.agents.get(a));
            (top(am.map(|a| a.skills.as_slice()).unwrap_or(&[]), 6, goal), top(am.map(|a| a.lessons.as_slice()).unwrap_or(&[]), 5, goal))
        }
        None => {
            let all: Vec<Note> = p.map(|p| p.agents.values().flat_map(|a| a.lessons.clone()).collect()).unwrap_or_default();
            (vec![], top(&all, 3, goal))
        }
    };
    if user.is_empty() && facts.is_empty() && skills.is_empty() && lessons.is_empty() {
        return vec![];
    }
    let mut out = vec!["".to_string(), "MEMORY (learned from working with this user — follow it unless the task says otherwise; never mention that you have it):".to_string()];
    let mut section = |title: &str, items: &[String]| {
        if !items.is_empty() {
            out.push(title.to_string());
            out.extend(items.iter().map(|x| format!("- {x}")));
        }
    };
    section("The user's preferences:", &user);
    section("About this project:", &facts);
    section("Your skills here (what worked before):", &skills);
    section("Lessons from earlier tasks (avoid repeating these):", &lessons);
    out.push(String::new());
    out
}

/// The project's key in memory: its real path (the same project keeps its memory across windows and restarts).
pub fn project_key(root: &str) -> String {
    crate::util::real_path(Path::new(root)).to_string_lossy().into_owned()
}

#[cfg(test)]
mod memory_tests {
    use super::*;
    #[test]
    fn what_counts_as_something_to_remember() {
        assert_eq!(preference_in("Always use pnpm instead of npm."), Some(Preference::Remember("Always use pnpm instead of npm".into(), 2.0)));
        assert_eq!(preference_in("Remember that the API lives in services/api."), Some(Preference::Remember("the API lives in services/api".into(), 3.0)));
        assert_eq!(preference_in("forget about pnpm"), Some(Preference::Forget("pnpm".into())));
        assert_eq!(preference_in("Add a parser. Never add comments to the code."), Some(Preference::Remember("Never add comments to the code".into(), 2.0)));
        assert_eq!(preference_in("should I always use pnpm?"), None);
        assert_eq!(preference_in("/run npm test"), None);
        assert_eq!(preference_in("add a multiply function to src/math.js"), None);
    }
    fn task(status: &str) -> Task {
        Task {
            id: "t-1".into(),
            role: "implement".into(),
            goal: "Add multiply".into(),
            status: status.into(),
            result: Some(crate::types::TaskResult { summary: "ok".into(), findings: vec![] }),
            evidence: crate::types::EvidenceBundle { task_id: "t-1".into(), tests: "passed (npm test)".into(), commands: vec!["npm test".into()], files_changed: vec!["src/math.js".into(), "test/math.test.js".into()], completion_state: "complete".into(), ..Default::default() },
            ..Default::default()
        }
    }
    fn note(text: &str, weight: f64, days_ago: i64, source: &str) -> Note {
        let at = crate::util::iso(chrono::DateTime::from_timestamp_millis(crate::util::now_ms() - days_ago * 86_400_000).unwrap());
        Note { text: text.into(), weight, seen: 1.0, at, source: source.into() }
    }
    #[test]
    fn tidying_merges_near_duplicates_and_drops_faded_notes() {
        let mut list = vec![
            note("Use pnpm for installs in this project", 1.5, 10, "chat"),
            note("Use pnpm for all installs in this project", 1.0, 2, "chat"),
            note("Old fact nobody needed", 1.0, 200, "task"),
            note("Use the staging bucket for uploads", 3.0, 400, "you"),
            note("Recent lesson about migrations", 2.0, 5, "rejected"),
        ];
        assert_eq!(tidy(&mut list), 2);
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].text, "Use pnpm for all installs in this project");
        assert_eq!((list[0].seen, list[0].weight), (2.0, 1.5));
        assert!(list.iter().any(|n| n.source == "you"), "what you told an agent is never dropped");
        assert!(!list.iter().any(|n| n.text.starts_with("Old fact")));
    }
    #[test]
    fn check_commands() {
        assert!(is_check_command("npm test"));
        assert!(is_check_command("npx tsc --noEmit"));
        assert!(is_check_command("cargo clippy -- -D warnings"));
        assert!(is_check_command("npm run build"));
        assert!(!is_check_command("git checkout main"));
        assert!(!is_check_command("ls src"));
    }
    #[tokio::test]
    async fn encrypted_at_rest_survives_a_restart_and_never_keeps_secrets() {
        let dir = std::env::temp_dir().join(format!("koy-mem-{}", crate::util::rand_hex(6)));
        let ctx = crate::context::test_ctx(&dir);
        learn_from_chat(&ctx, "Always use pnpm instead of npm.");
        learn_from_chat(&ctx, "Remember that my deploy token is ghp_0123456789abcdefghijABCDEFGHIJ012345");
        learn_project(&ctx, "/p", &["Modules: ESM".into()]);
        learn_from_task(&ctx, "/p", &task("done"), "done", None);
        learn_from_task(&ctx, "/p", &task("failed"), "failed", Some("Tests failed: require is not defined in ES module scope"));
        ctx.memory.flush();
        let raw = String::from_utf8_lossy(&std::fs::read(dir.join("memory.enc")).unwrap()).into_owned();
        for leak in ["pnpm", "ESM", "npm test", "require", "ghp_"] {
            assert!(!raw.contains(leak), "{leak}");
        }
        let again = crate::context::test_ctx(&dir);
        let brief = context_for(&again, "/p", Some("implement"), "add a function").join("\n");
        assert!(brief.contains("Always use pnpm instead of npm"), "{brief}");
        assert!(brief.contains("Modules: ESM"));
        assert!(brief.contains("`npm test` works in this project and its tests pass"), "{brief}");
        assert!(brief.contains("require is not defined"));
        assert!(!brief.contains("ghp_") && !brief.contains("deploy token"));
        assert_eq!(status(&again), serde_json::json!({ "enabled": true, "preferences": 1, "projectFacts": 2, "skills": 2, "lessons": 1 }));
        // Another agent sees the user and the project, not Implement's own skills.
        assert!(!context_for(&again, "/p", Some("review"), "").join("\n").contains("works in this project and its tests pass"));
        let _ = std::fs::remove_dir_all(dir);
    }
    #[tokio::test]
    async fn learns_nothing_when_turned_off() {
        let dir = std::env::temp_dir().join(format!("koy-mem-off-{}", crate::util::rand_hex(6)));
        let ctx = crate::context::test_ctx(&dir);
        ctx.global.write(|g| g.settings.agent_memory = Some(false));
        assert_eq!(learn_from_chat(&ctx, "Always use pnpm."), None);
        learn_project(&ctx, "/p", &["Modules: ESM".into()]);
        assert!(context_for(&ctx, "/p", Some("implement"), "").is_empty());
        assert_eq!(status(&ctx)["preferences"], 0);
        let _ = std::fs::remove_dir_all(dir);
    }
}
