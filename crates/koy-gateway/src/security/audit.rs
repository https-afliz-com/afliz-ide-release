//! "Security audit": the full-audit mode of cloudflare/security-audit-skill (MIT, Copyright (c) 2025-2026 Cloudflare,
//! Inc.; commit c1c8a8c; licence in THIRD_PARTY_NOTICES.md), run by KOY's own sub-agents. This file is the planner:
//! a state machine with no I/O, so its phase order, budget gates and profiles are tested with mocked agents
//! (`audit_run.rs` drives it with real KOY tasks).
//!
//! 1. Reconnaissance: four read-only CyberSecurity agents in parallel (product and stack; principals and controls;
//!    entry surfaces and sinks; local execution and deployment visibility). KOY merges what they return into
//!    `architecture.md` and a deterministic coverage ledger (coverage IDs from canonical references).
//! 2. Hunting waves: isolated CyberSecurity hunters, in parallel, each owning a few related ledger units and given
//!    only its units' attack-class blocks, verbatim. Then a coverage critic: `quick` has one wave and one final critic;
//!    `standard` repeats waves until a post-wave critic and a distinct final-clean critic find nothing.
//! 3. A fresh verifier per candidate tries to refute it (it never hunted it).
//! 4. findings.json, checked by KOY's port of the findings validator; the ledger by the ledger validator.
//! 5. Independent record verification: `quick` merges it into 3; `standard` gives each confirmed and needs-validation
//!    record another fresh verifier, and a material replacement a third.
//! 6. REPORT.md, FINDINGS-DETAIL.md and NEEDS-VALIDATION.md, derived from the final records (never the other way).
//!
//! Budgets: the cost shown before the run is its budget (agent invocations and tokens, each agent capped). Before
//! reconnaissance KOY reserves the four recon calls, the critic calls and a verifier; before every wave it reserves
//! the critics and 30 % of the balance for validation. What the budget can't reach is `deferred` with the skill's
//! reason, and a run that couldn't validate every candidate ends `incomplete` with the reason — never silently.
//!
//! Execution: KOY has no OS-enforced sandbox, so no agent runs the target's code (CyberSecurity's source-only shell)
//! and no check is `local`. What only running the code could settle is `needs_validation`.

use super::findings::{is_safe_relative_source_path, validate_findings};
use super::ledger::{self, coverage_id, QUICK_SUBSYSTEM};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Profile {
    Quick,
    Standard,
}
impl Profile {
    pub fn parse(s: &str) -> Option<Profile> {
        match s.trim().to_lowercase().as_str() {
            "quick" | "" => Some(Profile::Quick),
            "standard" => Some(Profile::Standard),
            _ => None,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Profile::Quick => "quick",
            Profile::Standard => "standard",
        }
    }
    /// Critic calls reserved before a wave: quick's one final critic; standard's post-wave and final-clean critics.
    fn critics(self) -> u32 {
        match self {
            Profile::Quick => 1,
            Profile::Standard => 2,
        }
    }
    /// Verifier calls per candidate: quick merges candidate validation and record verification.
    fn verifier_calls(self) -> u32 {
        match self {
            Profile::Quick => 1,
            Profile::Standard => 2,
        }
    }
    fn units_per_hunter(self) -> usize {
        match self {
            Profile::Quick => 3,
            Profile::Standard => 2,
        }
    }
    fn max_hunters_per_wave(self) -> usize {
        match self {
            Profile::Quick => 4,
            Profile::Standard => 10,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Recon,
    Hunter,
    Critic,
    FinalCritic,
    Verifier,
    FinalVerifier,
}
impl Role {
    /// Tokens one invocation may use (its task's token limit): the estimate is these, and so is the budget.
    pub fn cap(self) -> u64 {
        match self {
            Role::Recon => 20_000,
            Role::Hunter => 45_000,
            Role::Critic | Role::FinalCritic => 20_000,
            Role::Verifier => 30_000,
            Role::FinalVerifier => 25_000,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Role::Recon => "Reconnaissance",
            Role::Hunter => "Hunter",
            Role::Critic => "Coverage critic",
            Role::FinalCritic => "Final-clean critic",
            Role::Verifier => "Verifier",
            Role::FinalVerifier => "Record verifier",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Recon,
    Hunt,
    Critic,
    FinalCritic,
    Verify,
    FinalVerify,
    Report,
    Done,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Budget {
    pub agents: u32,
    pub tokens: u64,
}

/// One agent invocation (a KOY task once launched).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Agent {
    pub id: String,
    pub role: Role,
    pub wave: u32,
    #[serde(default)]
    pub recon: Option<String>,
    #[serde(default)]
    pub units: Vec<String>,
    #[serde(default)]
    pub fingerprint: Option<String>,
    #[serde(default)]
    pub task_id: Option<String>,
    /// launched | done | failed
    pub state: String,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub tokens: u64,
    /// What its task is told (built when it launched).
    #[serde(default)]
    pub brief: String,
    /// The result KOY accepted at its finish, until its task completes.
    #[serde(default)]
    pub pending: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Candidate {
    pub fingerprint: String,
    /// The hunter's (or a prior run's) record, verdict-shaped.
    pub proposed: Value,
    #[serde(default)]
    pub units: Vec<String>,
    /// The prior run it was carried from (unchanged source).
    #[serde(default)]
    pub carried: Option<String>,
    /// The independently decided record.
    #[serde(default)]
    pub decided: Option<Value>,
    /// pending | validated | verified | unvalidated | removed
    pub state: String,
    #[serde(default)]
    pub reason: Option<String>,
    /// A material Phase 5 replacement waiting for a fresh verifier.
    #[serde(default)]
    pub replacement: Option<Value>,
    #[serde(default)]
    pub verifiers: Vec<String>,
}

/// What a finished agent delivered.
pub enum Outcome {
    /// Its structured result, as `check` accepted it.
    Result(Value),
    /// It failed, was cancelled, or its result never held.
    Failed(String),
}

/// An agent to start now.
#[derive(Debug, Clone)]
pub struct Launch {
    pub agent_id: String,
    pub role: Role,
    pub goal: String,
    /// The phase's method and contract, and this agent's own inputs (its units, its candidate).
    pub brief: String,
    pub token_cap: u64,
}

/// A prior run of the same repository, for re-runs.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Prior {
    pub id: String,
    pub ledger: Vec<Value>,
    pub findings: Vec<Value>,
    /// sha256 of every file each record and unit cited, when that run ended.
    #[serde(default)]
    pub digests: BTreeMap<String, String>,
    #[serde(default)]
    pub profile: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Audit {
    pub id: String,
    pub run: u32,
    pub profile: Profile,
    pub scope_paths: Vec<String>,
    pub repo: String,
    pub source_ref: String,
    pub dirty: bool,
    pub phase: Phase,
    /// in_progress | complete | incomplete | cancelled
    pub status: String,
    #[serde(default)]
    pub incomplete_reason: Option<String>,
    pub budget: Budget,
    pub spent: Budget,
    #[serde(default)]
    pub used_tokens: u64,
    pub wave: u32,
    #[serde(default)]
    pub agents: Vec<Agent>,
    #[serde(default)]
    pub recon: BTreeMap<String, Value>,
    #[serde(default)]
    pub ledger: Vec<Value>,
    #[serde(default)]
    pub candidates: Vec<Candidate>,
    #[serde(default)]
    pub architecture: String,
    /// The companions the stack calls for, and why.
    #[serde(default)]
    pub companions: Vec<(String, String)>,
    #[serde(default)]
    pub prior: Vec<Prior>,
    /// Carried same-source confirmed root causes (fingerprint, title, root cause): hunters don't re-report them.
    #[serde(default)]
    pub exclusions: Vec<Value>,
    /// Prior rejected claims whose source didn't change.
    #[serde(default)]
    pub rejected_claims: Vec<Value>,
    #[serde(default)]
    pub hardening: Vec<String>,
    /// What each critic concluded.
    #[serde(default)]
    pub critics: Vec<String>,
    #[serde(default)]
    pub clean: bool,
    #[serde(default)]
    pub final_clean_spent: bool,
    #[serde(default)]
    pub notes: Vec<String>,
    /// sha256 of every file the final records and the ledger cite, for the next run's "unchanged source".
    #[serde(default)]
    pub digests: BTreeMap<String, String>,
}

pub const MAX_WAVES: u32 = 4;
const RECON: &[(&str, &str)] = &[
    ("1a", "Product, stack, and local operation"),
    ("1b", "Principals, authority, and controls"),
    ("1c", "Entry surfaces, copies, and sinks"),
    ("1d", "Local execution and deployment visibility"),
];
const CORE_CLASSES: &[&str] = &["Injection", "Access control", "Resource and file handling", "Cryptography and secrets"];

// ── estimate ─────────────────────────────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Estimate {
    pub profile: Profile,
    pub scope_paths: Vec<String>,
    pub files: usize,
    pub subsystems: usize,
    pub companions: Vec<String>,
    pub units: usize,
    pub hunters: u32,
    pub waves: u32,
    pub candidates: u32,
    pub recon: u32,
    pub critics: u32,
    pub verifiers: u32,
    pub agents: u32,
    pub tokens: u64,
}

const SKIP: &[&str] = &[".git", "node_modules", ".koy", "dist", "build", "out", "release", "target", "vendor", ".venv", "venv", "coverage", ".next", ".sandbox", "docs/security"];
fn source_file(name: &str) -> bool {
    crate::re!(r"(?i)\.(m?[jt]sx?|cjs|py|go|rs|java|kt|rb|php|cs|c|cc|cpp|h|hpp|swift|vue|svelte|html|sql|sh|ya?ml|toml|tf|proto)$").is_match(name) || name.starts_with("Dockerfile")
}
/// Source files in scope, and the subsystems they fall in (apps/x, packages/x, crates/x, services/x, else the top folder).
pub fn source_layout(root: &Path, scope: &[String]) -> (usize, BTreeSet<String>) {
    let (mut files, mut subs) = (0usize, BTreeSet::new());
    fn walk(root: &Path, rel: &str, depth: usize, scope: &[String], files: &mut usize, subs: &mut BTreeSet<String>) {
        if depth > 10 || *files > 20_000 {
            return;
        }
        let Ok(rd) = std::fs::read_dir(root.join(rel)) else { return };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let p = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
            if SKIP.contains(&name.as_str()) || SKIP.contains(&p.as_str()) {
                continue;
            }
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                walk(root, &p, depth + 1, scope, files, subs);
            } else if source_file(&name) && (scope.is_empty() || crate::runner::in_scope(&p, scope)) {
                *files += 1;
                let parts: Vec<&str> = p.split('/').collect();
                let sub = match parts.as_slice() {
                    [top, second, _, ..] if ["apps", "packages", "crates", "services", "libs"].contains(top) => format!("{top}/{second}"),
                    [top, _, ..] => top.to_string(),
                    _ => ".".to_string(),
                };
                subs.insert(sub);
            }
        }
    }
    walk(root, "", 0, scope, &mut files, &mut subs);
    (files, subs)
}

/// What an audit of this project will cost, from the project's layout and stack (cheap file checks).
pub fn estimate(root: &Path, profile: Profile, scope: &[String]) -> Estimate {
    let (files, subs) = source_layout(root, scope);
    let companions: Vec<String> = super::stack::detect(root).into_iter().map(|p| p.key.to_string()).collect();
    let classes = CORE_CLASSES.len() + companions.len();
    let s = subs.len().clamp(1, 12);
    let (units, hunters, waves, candidates, critics, verifiers);
    match profile {
        Profile::Quick => {
            units = classes;
            hunters = (units.div_ceil(profile.units_per_hunter())).min(profile.max_hunters_per_wave()) as u32;
            waves = 1;
            candidates = (hunters * 3).div_ceil(4).max(1);
            critics = 1;
            verifiers = candidates;
        }
        Profile::Standard => {
            units = (s * classes).div_ceil(2).min(48);
            let first = (units.div_ceil(profile.units_per_hunter())).min(profile.max_hunters_per_wave()) as u32;
            let second = (first * 3).div_ceil(10);
            hunters = first + second;
            waves = 2;
            candidates = hunters.div_ceil(2).max(1);
            critics = waves + 1;
            verifiers = candidates * profile.verifier_calls();
        }
    }
    let recon = RECON.len() as u32;
    let agents = recon + hunters + critics + verifiers;
    let tokens = recon as u64 * Role::Recon.cap()
        + hunters as u64 * Role::Hunter.cap()
        + critics as u64 * Role::Critic.cap()
        + match profile {
            Profile::Quick => verifiers as u64 * Role::Verifier.cap(),
            Profile::Standard => candidates as u64 * (Role::Verifier.cap() + Role::FinalVerifier.cap()),
        };
    Estimate { profile, scope_paths: scope.to_vec(), files, subsystems: subs.len(), companions, units, hunters, waves, candidates, recon, critics, verifiers, agents, tokens }
}

// ── attack-class blocks ──────────────────────────────────────────────────────────────────────────────────────────

/// A block reference `FILE.md#Name`: the exact class as written in bold, or a section heading (before any
/// parenthetical) — its text, verbatim.
pub fn block(spec: &str) -> Option<String> {
    let (file, name) = spec.split_once('#')?;
    let c = super::companion(file.strip_suffix(".md")?)?;
    let body = c.body();
    let lines: Vec<&str> = body.lines().collect();
    let bold = |l: &str| l.trim().strip_prefix("**").and_then(|r| r.strip_suffix("**")).map(str::to_string);
    let heading = |l: &str| l.strip_prefix("## ").map(|h| h.split(" (").next().unwrap_or(h).trim().to_string());
    if let Some(i) = lines.iter().position(|l| bold(l).as_deref() == Some(name)) {
        let end = (i + 1..lines.len()).find(|j| bold(lines[*j]).is_some() || lines[*j].starts_with("## ") || lines[*j].starts_with("> ")).unwrap_or(lines.len());
        return Some(lines[i..end].join("\n").trim().to_string());
    }
    let i = lines.iter().position(|l| heading(l).as_deref() == Some(name))?;
    let end = (i + 1..lines.len()).find(|j| lines[*j].starts_with("## ")).unwrap_or(lines.len());
    Some(lines[i..end].join("\n").trim().to_string())
}
const COMPANION_SECTIONS: &[&str] = &["Core discipline", "Universal moves", "Validation rules"];
/// The attack classes a file defines (its bold class names).
pub fn class_names(file: &str) -> Vec<String> {
    let Some(c) = super::companion(file) else { return vec![] };
    c.body().lines().filter_map(|l| l.trim().strip_prefix("**").and_then(|r| r.strip_suffix("**")).map(str::to_string)).collect()
}

// ── the run ──────────────────────────────────────────────────────────────────────────────────────────────────────

fn s(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or("").to_string()
}
fn arr(v: &Value, k: &str) -> Vec<Value> {
    v.get(k).and_then(Value::as_array).cloned().unwrap_or_default()
}
fn strs(v: &Value, k: &str) -> Vec<String> {
    arr(v, k).iter().filter_map(|x| x.as_str().map(str::to_string)).collect()
}
fn verdict(r: &Value) -> &str {
    r.get("verdict").and_then(Value::as_str).unwrap_or("")
}
/// The files a record cites.
pub fn cited(r: &Value) -> Vec<String> {
    let mut out: Vec<String> = ["trace", "evidence"].iter().flat_map(|f| arr(r, f)).filter_map(|e| e.get("file").and_then(Value::as_str).map(str::to_string)).collect();
    out.sort();
    out.dedup();
    out
}

impl Audit {
    pub fn new(id: &str, run: u32, profile: Profile, scope: Vec<String>, repo: &str, source_ref: &str, dirty: bool, budget: Budget) -> Audit {
        Audit {
            id: id.into(), run, profile, scope_paths: scope, repo: repo.into(), source_ref: source_ref.into(), dirty, phase: Phase::Recon, status: "in_progress".into(), incomplete_reason: None,
            budget, spent: Budget::default(), used_tokens: 0, wave: 1, agents: vec![], recon: BTreeMap::new(), ledger: vec![], candidates: vec![], architecture: String::new(), companions: vec![],
            prior: vec![], exclusions: vec![], rejected_claims: vec![], hardening: vec![], critics: vec![], clean: false, final_clean_spent: false, notes: vec![], digests: BTreeMap::new(),
        }
    }
    fn remaining(&self) -> Budget {
        Budget { agents: self.budget.agents.saturating_sub(self.spent.agents), tokens: self.budget.tokens.saturating_sub(self.spent.tokens) }
    }
    fn affords(&self, roles: &[Role]) -> bool {
        let r = self.remaining();
        roles.len() as u32 <= r.agents && roles.iter().map(|x| x.cap()).sum::<u64>() <= r.tokens
    }
    fn incomplete(&mut self, reason: &str) {
        self.status = "incomplete".into();
        if self.incomplete_reason.is_none() {
            self.incomplete_reason = Some(reason.into());
        }
    }
    fn agent(&self, id: &str) -> Option<&Agent> {
        self.agents.iter().find(|a| a.id == id)
    }
    pub fn agent_mut(&mut self, id: &str) -> Option<&mut Agent> {
        self.agents.iter_mut().find(|a| a.id == id)
    }
    fn running(&self, role: Role) -> bool {
        self.agents.iter().any(|a| a.role == role && a.state == "launched")
    }
    fn unit_mut(&mut self, id: &str) -> Option<&mut Value> {
        self.ledger.iter_mut().find(|u| u["coverage_id"] == id)
    }
    fn unit(&self, id: &str) -> Option<&Value> {
        self.ledger.iter().find(|u| u["coverage_id"] == id)
    }

    /// The strict budget gate before reconnaissance: the four recon calls, the critics and one verifier.
    pub fn gate(&mut self) -> bool {
        let mut need = vec![Role::Recon; RECON.len()];
        need.extend(std::iter::repeat_n(Role::Critic, self.profile.critics() as usize));
        need.push(Role::Verifier);
        if self.affords(&need) {
            return true;
        }
        self.incomplete("budget_cannot_fund_reconnaissance_and_reserves");
        self.notes.push("The budget can't fund reconnaissance with its critic and verifier reserves: no audit pass ran.".into());
        self.phase = Phase::Report;
        false
    }

    fn launch(&mut self, id: String, role: Role, units: Vec<String>, fingerprint: Option<String>, recon: Option<String>, goal: String, brief: String) -> Launch {
        self.spent.agents += 1;
        self.spent.tokens += role.cap();
        self.agents.push(Agent { id: id.clone(), role, wave: self.wave, recon, units, fingerprint, task_id: None, state: "launched".into(), note: None, tokens: 0, brief: brief.clone(), pending: None });
        Launch { agent_id: id, role, goal, brief, token_cap: role.cap() }
    }

    /// Advance the run as far as it goes now: the agents to start, in order. Empty while agents are still out, and
    /// once the run is done.
    pub fn next(&mut self, root: &Path) -> Vec<Launch> {
        for _ in 0..32 {
            match self.phase {
                Phase::Recon => {
                    if !self.agents.iter().any(|a| a.role == Role::Recon) {
                        if !self.gate() {
                            continue;
                        }
                        let picks = super::stack::detect(root);
                        self.companions = picks.iter().map(|p| (p.key.to_string(), p.why.clone())).collect();
                        let mut out = vec![];
                        for (k, title) in RECON {
                            let brief = prompts::recon(self, k);
                            out.push(self.launch(format!("recon-{k}"), Role::Recon, vec![], None, Some(k.to_string()), format!("[{} · Reconnaissance {k}] {title}", self.id), brief));
                        }
                        return out;
                    }
                    if self.running(Role::Recon) {
                        return vec![];
                    }
                    self.synthesize(root);
                    self.phase = Phase::Hunt;
                }
                Phase::Hunt => {
                    if self.agents.iter().any(|a| a.role == Role::Hunter && a.wave == self.wave) {
                        if self.running(Role::Hunter) {
                            return vec![];
                        }
                        self.phase = Phase::Critic;
                        continue;
                    }
                    let out = self.wave_launches(root);
                    if out.is_empty() {
                        self.phase = Phase::Critic;
                        continue;
                    }
                    return out;
                }
                Phase::Critic | Phase::FinalCritic => {
                    let role = if self.phase == Phase::Critic { Role::Critic } else { Role::FinalCritic };
                    if let Some(a) = self.agents.iter().find(|a| a.role == role && a.wave == self.wave) {
                        if a.state == "launched" {
                            return vec![];
                        }
                        // Its result was applied when it arrived (`deliver` moves the phase on); a failed critic ends coverage here.
                        if a.state == "failed" {
                            self.critics.push(format!("{} (wave {}) returned no result: coverage stops at this wave", role.label(), self.wave));
                            self.defer_planned("critic_result_missing");
                            self.phase = Phase::Verify;
                        }
                        continue;
                    }
                    if !self.affords(&[role]) {
                        self.critics.push(format!("{} (wave {}) didn't run: the budget is spent", role.label(), self.wave));
                        self.defer_planned("critic_budget_exhausted");
                        self.incomplete("critic_budget_exhausted");
                        self.phase = Phase::Verify;
                        continue;
                    }
                    if role == Role::FinalCritic {
                        self.final_clean_spent = true;
                    }
                    let id = format!("{}-w{}", if role == Role::Critic { "critic" } else { "final-critic" }, self.wave);
                    let brief = prompts::critic(self, role);
                    let l = self.launch(id, role, vec![], None, None, format!("[{} · {} · wave {}] Find what the coverage missed", self.id, role.label(), self.wave), brief);
                    return vec![l];
                }
                Phase::Verify => {
                    if self.running(Role::Verifier) {
                        return vec![];
                    }
                    let out = self.verify_launches();
                    if !out.is_empty() {
                        return out;
                    }
                    // quick merges record verification into candidate validation.
                    self.phase = if self.profile == Profile::Standard { Phase::FinalVerify } else { Phase::Report };
                }
                Phase::FinalVerify => {
                    if self.running(Role::FinalVerifier) {
                        return vec![];
                    }
                    let out = self.final_launches();
                    if !out.is_empty() {
                        return out;
                    }
                    self.phase = Phase::Report;
                }
                Phase::Report => {
                    self.close();
                    self.phase = Phase::Done;
                    return vec![];
                }
                Phase::Done => return vec![],
            }
        }
        vec![]
    }

    // ── reconnaissance → architecture and ledger ──

    fn synthesize(&mut self, root: &Path) {
        let mut arch = vec![format!("# Architecture — {} ({})", self.repo, self.id), String::new()];
        for (k, title) in RECON {
            let text = self.recon.get(*k).map(|r| crate::util::take(&s(r, "summary"), 1_600).to_string()).filter(|t| !t.trim().is_empty());
            arch.push(format!("## {title} ({k})"));
            arch.push(text.unwrap_or_else(|| "_No result: this reconnaissance agent returned nothing usable._".into()));
            arch.push(String::new());
        }
        arch.push("## Companion selection".into());
        if self.companions.is_empty() {
            arch.push("Only the core attack classes: no stack-specific boundary was detected.".into());
        } else {
            arch.extend(self.companions.iter().map(|(k, why)| format!("- {k}.md — {why}")));
        }
        let mut proposals: Vec<Value> = self.recon.values().flat_map(|r| arr(r, "units")).collect();
        // Prior runs: their gaps and revalidation targets become current work; same-source confirmations are carried.
        let compatible = !self.prior.is_empty();
        let mut carried_units: Vec<Value> = vec![];
        let prior = self.prior.clone();
        let mut prior_notes = vec![];
        for p in &prior {
            let same = |files: &[String]| files.iter().all(|f| p.digests.get(f).is_some_and(|d| digest(root, f).as_deref() == Some(d.as_str())));
            for r in &p.findings {
                let fp = s(r, "fingerprint");
                let files = cited(r);
                let linked = p.ledger.iter().find(|u| strs(u, "result_fingerprints").contains(&fp)).cloned();
                match verdict(r) {
                    "confirmed" if same(&files) => {
                        self.exclusions.push(json!({ "fingerprint": fp, "title": s(r, "title"), "root_cause": s(r, "root_cause") }));
                        self.candidates.push(Candidate { fingerprint: fp.clone(), proposed: r.clone(), units: vec![], carried: Some(p.id.clone()), decided: None, state: "pending".into(), reason: None, replacement: None, verifiers: vec![] });
                        if let Some(u) = linked {
                            carried_units.push(with_prior(&u, "prior_confirmed_same_source", Some(&fp)));
                        }
                        prior_notes.push(format!("carried {fp} (confirmed, source unchanged) from {}", p.id));
                    }
                    "confirmed" => {
                        if let Some(u) = linked {
                            proposals.push(with_prior(&u, "prior_confirmed_changed_source", None));
                        }
                        prior_notes.push(format!("revalidate {fp} (confirmed in {}, source changed)", p.id));
                    }
                    "needs_validation" if files.iter().all(|f| root.join(f).is_file()) => {
                        self.candidates.push(Candidate { fingerprint: fp.clone(), proposed: r.clone(), units: vec![], carried: Some(p.id.clone()), decided: None, state: "pending".into(), reason: None, replacement: None, verifiers: vec![] });
                        if let Some(u) = linked {
                            carried_units.push(with_prior(&u, "prior_needs_validation", Some(&fp)));
                        }
                        prior_notes.push(format!("re-check {fp} (needs validation in {})", p.id));
                    }
                    "rejected" if same(&files) => self.rejected_claims.push(json!({ "fingerprint": fp, "title": s(r, "title"), "reason": s(r, "reason") })),
                    "rejected" => {
                        if let Some(u) = linked {
                            proposals.push(with_prior(&u, "prior_rejected_claim_changed", None));
                        }
                    }
                    _ => {}
                }
            }
            for u in &p.ledger {
                let st = match s(u, "status").as_str() {
                    "deferred" => "prior_deferred",
                    "blocked" => "prior_blocked",
                    "out_of_scope" => "prior_out_of_scope",
                    "covered" if same(&strs(u, "reviewed_paths")) => "prior_covered_same_source",
                    "covered" => "prior_covered_changed_source",
                    _ => continue,
                };
                proposals.push(with_prior(u, st, None));
            }
            if p.profile == "quick" {
                prior_notes.push(format!("{} was a quick run: only its recorded evidence and gaps count, never \"the rest is fine\"", p.id));
            }
        }
        // Carried units: seeded planned, owned by the verifier that re-checks their record.
        for u in carried_units {
            if let Some(n) = self.normalize(&u, root, false) {
                self.add_unit(n);
            }
        }
        for p in &proposals {
            match self.normalize(p, root, compatible) {
                Some(n) => self.add_unit(n),
                None => self.notes.push(format!("A proposed coverage unit didn't hold and was left out: {}", crate::util::take(&s(p, "surface"), 120))),
            }
        }
        for c in self.candidates.iter_mut() {
            c.units = self.ledger.iter().filter(|u| u.get("koy_carried").and_then(Value::as_str) == Some(c.fingerprint.as_str())).map(|u| s(u, "coverage_id")).collect();
        }
        arch.push(String::new());
        arch.push("## Prior coverage".into());
        if self.prior.is_empty() {
            arch.push("No prior run of this repository: this is its first coverage ledger.".into());
        } else {
            arch.push(format!("Read {} prior run(s): {}.", self.prior.len(), self.prior.iter().map(|p| p.id.clone()).collect::<Vec<_>>().join(", ")));
            arch.extend(prior_notes.into_iter().map(|n| format!("- {n}")));
        }
        self.architecture = cap_words(&arch.join("\n"), 1_000);
        self.sort_ledger();
    }

    /// A proposed unit as a ledger unit (coverage ID, blocks, scope), or None when it doesn't hold.
    fn normalize(&self, p: &Value, root: &Path, compatible_prior: bool) -> Option<Value> {
        let text = |k: &str| p.get(k).filter(|x| ledger::is_visible_text(x, 4096)).and_then(Value::as_str).map(str::to_string);
        let (mut surface, boundary, mut subsystem, attack) = (text("surface")?, text("boundary")?, text("subsystem")?, text("attack_class")?);
        let refs = p.get("canonical_refs").and_then(Value::as_object)?;
        let mut r = Map::new();
        for f in ledger::REF_FIELDS {
            r.insert(f.to_string(), refs.get(*f).cloned()?);
        }
        if self.profile == Profile::Quick {
            r.insert("subsystem".into(), json!(QUICK_SUBSYSTEM));
            subsystem = "all in-scope subsystems".into();
        }
        let id = coverage_id(&r)?;
        let paths: Vec<String> = strs(p, "starting_paths").into_iter().filter(|x| is_safe_relative_source_path(x) && root.join(x).exists()).collect();
        if paths.is_empty() {
            return None;
        }
        let known = |b: &str| block(b).is_some();
        let ordinary = p.get("ordinary_attack_class_block").and_then(Value::as_str).filter(|b| b.starts_with("ATTACK-CLASSES.md#") && known(b)).map(str::to_string);
        let mut selected: BTreeSet<String> = strs(p, "selected_companion_blocks").into_iter().filter(|b| known(b) && !b.starts_with("ATTACK-CLASSES.md#")).collect();
        // A companion class comes with its Core discipline, Universal moves and Validation rules.
        let files: BTreeSet<String> = selected.iter().filter_map(|b| b.split_once('#').map(|x| x.0.to_string())).collect();
        for f in files {
            for sec in COMPANION_SECTIONS {
                let b = format!("{f}#{sec}");
                if known(&b) {
                    selected.insert(b);
                }
            }
        }
        if ordinary.is_none() && selected.is_empty() {
            return None;
        }
        let excluded: Vec<Value> = arr(p, "excluded_blocks")
            .into_iter()
            .filter(|e| e.get("block").and_then(Value::as_str).is_some_and(|b| known(b) && !selected.contains(b)) && e.get("reason").is_some_and(|x| ledger::is_visible_text(x, 4096)))
            .fold(vec![], |mut acc: Vec<Value>, e| {
                if !acc.iter().any(|x| x["block"] == e["block"]) {
                    acc.push(json!({ "block": e["block"], "reason": e["reason"] }));
                }
                acc
            });
        let prior_status = p.get("prior_status").and_then(Value::as_str).filter(|x| ledger::PRIOR_STATUSES.contains(x)).unwrap_or(if compatible_prior { "new" } else { "none" });
        if surface.chars().count() > 300 {
            surface = crate::util::take(&surface, 300).to_string();
        }
        let in_scope = paths.iter().any(|x| self.in_scope(x));
        let mut u = json!({
            "coverage_id": id, "canonical_refs": r, "surface": surface, "boundary": boundary, "subsystem": subsystem, "attack_class": attack, "starting_paths": paths,
            "ordinary_attack_class_block": ordinary, "selected_companion_blocks": selected.into_iter().collect::<Vec<_>>(), "excluded_blocks": excluded,
            "prior_status": prior_status, "attempts": [], "wave": 1, "status": if in_scope { "planned" } else { "out_of_scope" }, "agent_id": null,
            "reviewed_paths": [], "local_checks": [], "result_fingerprints": [], "unresolved": if in_scope { json!([]) } else { json!([format!("outside the requested scope ({})", self.scope_paths.join(", "))]) },
            "koy_priority": { "lowest_trust": p.get("lowest_trust").and_then(Value::as_bool).unwrap_or(false), "protects": s(p, "protects") },
        });
        if let Some(fp) = p.get("koy_carried") {
            u["koy_carried"] = fp.clone();
        }
        Some(u)
    }
    /// A path is in scope when the scope is the whole repository, it lies inside a scope path, or a scope path lies inside it.
    pub fn in_scope(&self, path: &str) -> bool {
        self.scope_paths.is_empty()
            || crate::runner::in_scope(path, &self.scope_paths)
            || self.scope_paths.iter().any(|s| {
                let s = s.trim_end_matches("/**").trim_end_matches('/');
                s == path || s.starts_with(&format!("{path}/"))
            })
    }
    fn add_unit(&mut self, u: Value) {
        let id = s(&u, "coverage_id");
        let key = |x: &Value| json!([x["surface"], x["boundary"], x["subsystem"], x["attack_class"]]).to_string();
        if let Some(existing) = self.unit_mut(&id) {
            // The same unit seen twice: one unit, with both starting paths and blocks.
            for f in ["starting_paths", "selected_companion_blocks"] {
                let mut all: BTreeSet<String> = strs(existing, f).into_iter().collect();
                all.extend(strs(&u, f));
                existing[f] = json!(all.into_iter().collect::<Vec<_>>());
            }
            if existing["prior_status"] == "new" || existing["prior_status"] == "none" {
                existing["prior_status"] = u["prior_status"].clone();
            }
            if u.get("koy_carried").is_some() {
                existing["koy_carried"] = u["koy_carried"].clone();
            }
            let sel: BTreeSet<String> = strs(existing, "selected_companion_blocks").into_iter().collect();
            let ex: Vec<Value> = arr(existing, "excluded_blocks").into_iter().filter(|e| !sel.contains(&s(e, "block"))).collect();
            existing["excluded_blocks"] = json!(ex);
            return;
        }
        // One semantic tuple, another reference: the same thing named twice — the first one stands.
        if self.ledger.iter().any(|x| key(x) == key(&u)) {
            self.notes.push(format!("Left out a second reference for one coverage unit: {}", s(&u, "coverage_id")));
            return;
        }
        self.ledger.push(u);
    }
    fn sort_ledger(&mut self) {
        self.ledger.sort_by(|a, b| s(a, "coverage_id").cmp(&s(b, "coverage_id")));
    }

    // ── hunting ──

    fn priority(u: &Value) -> (u8, u8, u8, String) {
        let lowest = u.pointer("/koy_priority/lowest_trust").and_then(Value::as_bool).unwrap_or(false);
        let valuable = ["credentials", "cross_tenant_data", "code_execution", "release_authority"].contains(&u.pointer("/koy_priority/protects").and_then(Value::as_str).unwrap_or(""));
        let gap = ["prior_confirmed_changed_source", "prior_needs_validation", "prior_deferred", "prior_blocked", "prior_out_of_scope", "prior_covered_changed_source", "prior_rejected_claim_changed"].contains(&s(u, "prior_status").as_str());
        (u8::from(!lowest), u8::from(!valuable), u8::from(!gap), s(u, "coverage_id"))
    }

    /// Hunters the budget allows this wave, after reserving the critics and the validation share.
    pub fn hunters_allowed(&self) -> usize {
        let r = self.remaining();
        let critics = match self.profile {
            Profile::Quick => 1,
            Profile::Standard => 1 + u32::from(!self.final_clean_spent),
        };
        let balance_a = r.agents.saturating_sub(critics);
        let reserve_a = ((balance_a as f64) * 0.3).ceil().max(1.0) as u32;
        let by_agents = balance_a.saturating_sub(reserve_a) as u64;
        let balance_t = r.tokens.saturating_sub(critics as u64 * Role::Critic.cap());
        let reserve_t = (((balance_t as f64) * 0.3) / Role::Verifier.cap() as f64).ceil().max(1.0) as u64 * Role::Verifier.cap();
        let by_tokens = balance_t.saturating_sub(reserve_t) / Role::Hunter.cap();
        by_agents.min(by_tokens) as usize
    }

    fn wave_launches(&mut self, root: &Path) -> Vec<Launch> {
        let _ = root;
        let mut planned: Vec<Value> = self.ledger.iter().filter(|u| u["status"] == "planned" && u.get("koy_carried").is_none()).cloned().collect();
        if planned.is_empty() {
            return vec![];
        }
        planned.sort_by_key(Self::priority);
        // Closely related units — one boundary (and, in standard, one subsystem) — go to one hunter.
        let mut groups: Vec<(String, Vec<String>)> = vec![];
        for u in &planned {
            let key = format!("{}|{}", if self.profile == Profile::Standard { u.pointer("/canonical_refs/subsystem").and_then(Value::as_str).unwrap_or("") } else { "" }, u.pointer("/canonical_refs/boundary").and_then(Value::as_str).unwrap_or(""));
            match groups.iter_mut().find(|(k, g)| *k == key && g.len() < self.profile.units_per_hunter()) {
                Some((_, g)) => g.push(s(u, "coverage_id")),
                None => groups.push((key, vec![s(u, "coverage_id")])),
            }
        }
        let allowed = self.hunters_allowed().min(self.profile.max_hunters_per_wave());
        if allowed == 0 {
            self.defer_planned("budget_cannot_reserve_critics_and_validation");
            self.notes.push(format!("Wave {}: the budget can't reserve the critics and validation, so no hunter ran.", self.wave));
            return vec![];
        }
        let mut out = vec![];
        let wave = self.wave;
        // Every hunter's units are assigned first, so each brief names its peers' units.
        let mut assigned: Vec<(String, Vec<String>)> = vec![];
        for (n, (_, units)) in groups.into_iter().enumerate() {
            if n >= allowed {
                for id in &units {
                    self.set_deferred(id, "budget_cannot_reserve_critics_and_validation");
                }
                continue;
            }
            let agent = format!("hunter-w{wave}-{:02}", n + 1);
            for id in &units {
                if let Some(u) = self.unit_mut(id) {
                    u["status"] = json!("in_progress");
                    u["agent_id"] = json!(agent);
                    u["wave"] = json!(wave);
                }
            }
            assigned.push((agent, units));
        }
        for (agent, units) in assigned {
            let brief = prompts::hunter(self, &agent, &units);
            let class = self.unit(&units[0]).map(|u| s(u, "attack_class")).unwrap_or_default();
            let at = self.unit(&units[0]).map(|u| s(u, "surface")).unwrap_or_default();
            out.push(self.launch(agent.clone(), Role::Hunter, units, None, None, format!("[{} · Hunter {agent}] {} — {}", self.id, crate::util::take(&class, 80), crate::util::take(&at, 120)), brief));
        }
        out
    }
    fn set_deferred(&mut self, id: &str, reason: &str) {
        if let Some(u) = self.unit_mut(id) {
            u["status"] = json!("deferred");
            u["agent_id"] = Value::Null;
            u["reviewed_paths"] = json!([]);
            u["local_checks"] = json!([]);
            u["result_fingerprints"] = json!([]);
            u["unresolved"] = json!([reason]);
        }
    }
    fn defer_planned(&mut self, reason: &str) {
        let ids: Vec<String> = self.ledger.iter().filter(|u| u["status"] == "planned" && u.get("koy_carried").is_none()).map(|u| s(u, "coverage_id")).collect();
        for id in ids {
            self.set_deferred(&id, reason);
        }
    }
    fn reset_planned(&mut self, id: &str) {
        if let Some(u) = self.unit_mut(id) {
            u["status"] = json!("planned");
            u["agent_id"] = Value::Null;
            u["reviewed_paths"] = json!([]);
            u["local_checks"] = json!([]);
            u["result_fingerprints"] = json!([]);
            u["unresolved"] = json!([]);
        }
    }
    /// Keep a terminal attempt in `attempts`, then start the unit over in the next wave.
    fn archive(&mut self, id: &str, reason: &str) -> bool {
        let Some(u) = self.unit_mut(id) else { return false };
        if !matches!(u["status"].as_str(), Some("covered" | "candidate" | "blocked")) {
            return false;
        }
        let mut a = Map::new();
        for f in ["wave", "status", "agent_id", "reviewed_paths", "local_checks", "result_fingerprints", "unresolved"] {
            a.insert(f.into(), u[f].clone());
        }
        a.insert("reassignment_reason".into(), json!(reason));
        let next = u["wave"].as_u64().unwrap_or(1) + 1;
        u["attempts"].as_array_mut().unwrap().push(Value::Object(a));
        u["wave"] = json!(next);
        true
    }

    // ── results ──

    /// Apply what an agent delivered (its result already passed `check`).
    pub fn deliver(&mut self, agent_id: &str, outcome: Outcome, root: &Path) {
        let Some(a) = self.agent(agent_id).cloned() else { return };
        if a.state != "launched" {
            return;
        }
        let failed = matches!(outcome, Outcome::Failed(_));
        if let Some(x) = self.agent_mut(agent_id) {
            x.state = if failed { "failed".into() } else { "done".into() };
            if let Outcome::Failed(why) = &outcome {
                x.note = Some(why.clone());
            }
        }
        match (a.role, outcome) {
            (Role::Recon, Outcome::Result(v)) => {
                self.recon.insert(a.recon.clone().unwrap_or_default(), v);
            }
            (Role::Recon, Outcome::Failed(why)) => self.notes.push(format!("Reconnaissance {} returned nothing: {why}", a.recon.unwrap_or_default())),
            (Role::Hunter, Outcome::Result(v)) => self.apply_hunter(&a, &v, root),
            (Role::Hunter, Outcome::Failed(why)) => {
                for id in &a.units {
                    self.reset_planned(id);
                }
                self.notes.push(format!("{} returned no usable result ({why}): its units go back to planned", a.id));
            }
            (Role::Critic | Role::FinalCritic, Outcome::Result(v)) => self.apply_critic(&a, &v, root),
            (Role::Critic | Role::FinalCritic, Outcome::Failed(_)) => {}
            (Role::Verifier, Outcome::Result(v)) => self.apply_verifier(&a, &v),
            (Role::FinalVerifier, Outcome::Result(v)) => self.apply_final(&a, &v),
            (Role::Verifier | Role::FinalVerifier, Outcome::Failed(why)) => {
                let fp = a.fingerprint.clone().unwrap_or_default();
                let final_ = a.role == Role::FinalVerifier;
                if let Some(c) = self.candidates.iter_mut().find(|c| c.fingerprint == fp) {
                    // Discarded without repair; with no budget for a fresh verifier it stays unvalidated.
                    if final_ {
                        c.state = "removed".into();
                        c.reason = Some(format!("record verification returned no usable result ({why})"));
                    } else {
                        c.state = "unvalidated".into();
                        c.reason = Some(format!("the verifier returned no usable result ({why})"));
                    }
                }
                if final_ {
                    self.incomplete("record_verification_incomplete");
                } else {
                    self.incomplete("validation_budget_exhausted");
                }
                for id in self.candidates.iter().find(|c| c.fingerprint == fp).map(|c| c.units.clone()).unwrap_or_default() {
                    if self.unit(&id).is_some_and(|u| u["status"] == "in_progress") {
                        self.reset_planned(&id);
                    }
                }
            }
        }
    }

    fn apply_hunter(&mut self, a: &Agent, v: &Value, root: &Path) {
        for r in arr(v, "units") {
            let id = s(&r, "coverage_id");
            if !a.units.contains(&id) {
                continue;
            }
            let checks = arr(&r, "checks");
            let mut paths: BTreeSet<String> = BTreeSet::new();
            for c in &checks {
                paths.extend(strs(c, "reviewed_paths"));
            }
            let disposition = s(&r, "disposition");
            if let Some(u) = self.unit_mut(&id) {
                u["status"] = json!(disposition);
                u["reviewed_paths"] = json!(paths.into_iter().collect::<Vec<_>>());
                u["local_checks"] = json!(checks);
                u["result_fingerprints"] = if disposition == "candidate" { json!(strs(&r, "candidate_fingerprints")) } else { json!([]) };
                u["unresolved"] = json!(strs(&r, "unresolved"));
                let h = strs(v, "hardening");
                if !h.is_empty() {
                    u["koy_hardening"] = json!(h);
                }
            }
        }
        // An assigned unit the result left out goes back to planned.
        for id in &a.units {
            if self.unit(id).is_some_and(|u| u["status"] == "in_progress") {
                self.reset_planned(id);
            }
        }
        for h in strs(v, "hardening") {
            if !self.hardening.contains(&h) {
                self.hardening.push(h);
            }
        }
        let excluded: Vec<String> = self.exclusions.iter().chain(self.rejected_claims.iter()).map(|x| s(x, "fingerprint")).collect();
        for c in arr(v, "candidates") {
            let mut rec = c.clone();
            let Some(o) = rec.as_object_mut() else { continue };
            let pv = o.remove("proposed_verdict").unwrap_or(Value::Null);
            o.insert("verdict".into(), pv);
            let fp = s(&rec, "fingerprint");
            if excluded.contains(&fp) {
                self.notes.push(format!("{}: dropped {fp}, a carried or rejected claim", a.id));
                continue;
            }
            let units: Vec<String> = arr(v, "units").iter().filter(|u| strs(u, "candidate_fingerprints").contains(&fp)).map(|u| s(u, "coverage_id")).filter(|id| a.units.contains(id)).collect();
            match self.candidates.iter_mut().find(|x| x.fingerprint == fp) {
                Some(x) => {
                    // One root cause: the strongest complete trace stands.
                    if arr(&rec, "trace").len() > arr(&x.proposed, "trace").len() {
                        x.proposed = rec;
                    }
                    for u in units {
                        if !x.units.contains(&u) {
                            x.units.push(u);
                        }
                    }
                }
                None => self.candidates.push(Candidate { fingerprint: fp, proposed: rec, units, carried: None, decided: None, state: "pending".into(), reason: None, replacement: None, verifiers: vec![] }),
            }
        }
        // A different boundary the hunter came across: a unit of its own, for the next wave (quick: deferred).
        for x in arr(v, "uncovered") {
            if let Some(mut n) = self.normalize(&x, root, !self.prior.is_empty()) {
                n["wave"] = json!(self.wave + 1);
                self.pending_uncovered(n);
            }
        }
    }
    fn pending_uncovered(&mut self, mut n: Value) {
        let id = s(&n, "coverage_id");
        if self.unit(&id).is_some() {
            return;
        }
        if self.profile == Profile::Quick {
            n["status"] = json!("deferred");
            n["unresolved"] = json!(["quick_profile_single_wave"]);
        }
        self.add_unit(n);
        self.sort_ledger();
    }

    fn apply_critic(&mut self, a: &Agent, v: &Value, root: &Path) {
        let mut accepted = 0usize;
        for m in arr(v, "missing_units") {
            let Some(mut n) = self.normalize(&m, root, !self.prior.is_empty()) else { continue };
            if self.unit(&s(&n, "coverage_id")).is_some() {
                continue;
            }
            n["wave"] = json!(self.wave + 1);
            if self.profile == Profile::Quick && n["status"] == "planned" {
                n["status"] = json!("deferred");
                n["unresolved"] = json!(["quick_profile_final_critic"]);
            }
            if n["status"] == "planned" {
                accepted += 1;
            }
            self.add_unit(n);
        }
        let reason = s(v, "reason");
        let mut reassigned = 0usize;
        for id in strs(v, "reassign_ids") {
            let why = if reason.is_empty() { format!("{} reassigned it", a.id) } else { reason.clone() };
            if self.archive(&id, &why) {
                reassigned += 1;
                if self.profile == Profile::Quick {
                    self.set_deferred(&id, "quick_profile_final_critic");
                } else {
                    self.reset_planned(&id);
                }
            }
        }
        for fp in strs(v, "resolved_prior_leads") {
            self.notes.push(format!("{} resolved prior lead {fp}", a.id));
        }
        self.sort_ledger();
        let found = accepted + reassigned;
        self.critics.push(format!("{} (wave {}): {}", a.role.label(), a.wave, if found == 0 && arr(v, "missing_units").is_empty() { "no further coverage work".to_string() } else { format!("{} missing unit(s), {} reassignment(s)", arr(v, "missing_units").len(), reassigned) }));
        let planned = self.ledger.iter().any(|u| u["status"] == "planned" && u.get("koy_carried").is_none());
        match (self.profile, a.role) {
            (Profile::Quick, _) => self.phase = Phase::Verify,
            (Profile::Standard, Role::Critic) => {
                if found == 0 && !planned {
                    self.phase = Phase::FinalCritic;
                } else if self.wave >= MAX_WAVES {
                    self.defer_planned("wave_limit_reached");
                    self.phase = Phase::FinalCritic;
                } else {
                    self.wave += 1;
                    self.phase = Phase::Hunt;
                    // No hunter fits the budget: the final-clean critic records the gap.
                    if self.hunters_allowed() == 0 {
                        self.defer_planned("budget_cannot_reserve_critics_and_validation");
                        self.phase = Phase::FinalCritic;
                    }
                }
            }
            (Profile::Standard, _) => {
                if found == 0 && !planned {
                    self.clean = true;
                    self.phase = Phase::Verify;
                } else if self.wave < MAX_WAVES && self.hunters_allowed() > 0 && self.affords(&[Role::Hunter, Role::Critic, Role::FinalCritic, Role::Verifier]) {
                    self.wave += 1;
                    self.final_clean_spent = false;
                    self.phase = Phase::Hunt;
                } else {
                    self.defer_planned(if self.wave >= MAX_WAVES { "wave_limit_reached" } else { "budget_cannot_reserve_critics_and_validation" });
                    self.phase = Phase::Verify;
                }
            }
        }
    }

    // ── validation ──

    fn verify_launches(&mut self) -> Vec<Launch> {
        let mut pending: Vec<String> = self.candidates.iter().filter(|c| c.state == "pending").map(|c| c.fingerprint.clone()).collect();
        pending.sort();
        let mut out = vec![];
        for fp in pending {
            // A candidate needs its whole verification path: quick one verifier, standard two.
            let need: Vec<Role> = if self.profile == Profile::Quick { vec![Role::Verifier] } else { vec![Role::Verifier, Role::FinalVerifier] };
            if !self.affords(&need) {
                if let Some(c) = self.candidates.iter_mut().find(|c| c.fingerprint == fp) {
                    c.state = "unvalidated".into();
                    c.reason = Some("validation_budget_exhausted".into());
                }
                self.incomplete("validation_budget_exhausted");
                continue;
            }
            let n = self.agents.iter().filter(|a| a.role == Role::Verifier).count() + 1;
            let agent = format!("verifier-{n:02}");
            let units = self.candidates.iter().find(|c| c.fingerprint == fp).map(|c| c.units.clone()).unwrap_or_default();
            // A carried record's unit: its verifier owns it.
            for id in &units {
                if self.unit(id).is_some_and(|u| u["status"] == "planned") {
                    if let Some(u) = self.unit_mut(id) {
                        u["status"] = json!("in_progress");
                        u["agent_id"] = json!(agent);
                    }
                }
            }
            if let Some(c) = self.candidates.iter_mut().find(|c| c.fingerprint == fp) {
                c.state = "validating".into();
                c.verifiers.push(agent.clone());
            }
            let brief = prompts::verifier(self, &fp);
            let title = self.candidates.iter().find(|c| c.fingerprint == fp).map(|c| s(&c.proposed, "title")).unwrap_or_default();
            out.push(self.launch(agent.clone(), Role::Verifier, units, Some(fp.clone()), None, format!("[{} · Verifier {agent}] Try to refute: {}", self.id, crate::util::take(&title, 140)), brief));
        }
        out
    }

    fn link_check(&mut self, fp: &str, agent: &str, record: &Value, result: &str) {
        let units = self.candidates.iter().find(|c| c.fingerprint == fp).map(|c| c.units.clone()).unwrap_or_default();
        let paths = cited(record);
        for id in units {
            let Some(u) = self.unit_mut(&id) else { continue };
            if paths.is_empty() {
                continue;
            }
            let mut checks = arr(u, "local_checks");
            checks.push(json!({ "agent_id": agent, "reviewed_paths": paths, "invariant": format!("independent validation of {fp}"), "method": "source", "result": crate::util::take(result, 400), "artifact": null }));
            let mut all: BTreeSet<String> = strs(u, "reviewed_paths").into_iter().collect();
            all.extend(paths.iter().cloned());
            u["local_checks"] = json!(checks);
            u["reviewed_paths"] = json!(all.into_iter().collect::<Vec<_>>());
            if u["status"] == "in_progress" {
                u["status"] = json!("candidate");
            }
            if u["status"] == "candidate" {
                let mut f = strs(u, "result_fingerprints");
                if !f.contains(&fp.to_string()) {
                    f.push(fp.to_string());
                }
                u["result_fingerprints"] = json!(f);
            }
        }
    }

    fn apply_verifier(&mut self, a: &Agent, v: &Value) {
        let fp = a.fingerprint.clone().unwrap_or_default();
        let record = v["record"].clone();
        let decision = s(v, "decision");
        self.link_check(&fp, &a.id, &record, &format!("{decision}: {}", s(&record, "title")));
        if let Some(c) = self.candidates.iter_mut().find(|c| c.fingerprint == fp) {
            c.decided = Some(record);
            // quick: this verifier also did the record checks of Phase 5.
            c.state = if self.profile == Profile::Quick { "verified".into() } else { "validated".into() };
        }
    }

    fn final_launches(&mut self) -> Vec<Launch> {
        let mut out = vec![];
        let todo: Vec<String> = self
            .candidates
            .iter()
            .filter(|c| c.state == "validated" || c.state == "replace")
            .map(|c| c.fingerprint.clone())
            .collect();
        for fp in todo {
            let c = self.candidates.iter().find(|c| c.fingerprint == fp).cloned().unwrap();
            // A rejected record isn't verified again: it stays as the reason a future run won't repeat the claim.
            if c.state == "validated" && c.decided.as_ref().is_some_and(|d| verdict(d) == "rejected") {
                if let Some(x) = self.candidates.iter_mut().find(|x| x.fingerprint == fp) {
                    x.state = "verified".into();
                }
                continue;
            }
            // Two material replacements in a row: the record stays disputed.
            if !self.affords(&[Role::FinalVerifier]) || c.verifiers.len() >= 4 {
                if let Some(x) = self.candidates.iter_mut().find(|x| x.fingerprint == fp) {
                    x.state = "removed".into();
                    x.reason = Some(if c.state == "replace" { "material_replacement_not_independently_verified".into() } else { "final_verification_budget_exhausted".into() });
                }
                self.incomplete(if c.state == "replace" { "material_replacement_not_independently_verified" } else { "final_verification_budget_exhausted" });
                continue;
            }
            let n = self.agents.iter().filter(|a| a.role == Role::FinalVerifier).count() + 1;
            let agent = format!("record-verifier-{n:02}");
            if let Some(x) = self.candidates.iter_mut().find(|x| x.fingerprint == fp) {
                x.state = "verifying".into();
                x.verifiers.push(agent.clone());
            }
            let brief = prompts::final_verifier(self, &fp);
            out.push(self.launch(agent.clone(), Role::FinalVerifier, c.units.clone(), Some(fp.clone()), None, format!("[{} · Record verifier {agent}] {}", self.id, crate::util::take(&s(c.decided.as_ref().unwrap_or(&c.proposed), "title"), 140)), brief));
        }
        out
    }

    fn apply_final(&mut self, a: &Agent, v: &Value) {
        let fp = a.fingerprint.clone().unwrap_or_default();
        let Some(c) = self.candidates.iter().find(|c| c.fingerprint == fp).cloned() else { return };
        match s(v, "decision").as_str() {
            "verified" => {
                let x = self.candidates.iter_mut().find(|x| x.fingerprint == fp).unwrap();
                // A material replacement, now independently verified, is the record.
                if let Some(r) = x.replacement.take() {
                    x.decided = Some(r);
                }
                x.state = "verified".into();
            }
            _ => {
                let record = v["record"].clone();
                let material = material(c.decided.as_ref().unwrap_or(&Value::Null), &record) || c.replacement.is_some();
                let x = self.candidates.iter_mut().find(|x| x.fingerprint == fp).unwrap();
                if material {
                    x.replacement = Some(record);
                    x.state = "replace".into();
                    x.reason = Some(s(v, "reason"));
                } else {
                    x.decided = Some(record);
                    x.state = "verified".into();
                }
            }
        }
        let rec = self.candidates.iter().find(|c| c.fingerprint == fp).and_then(|c| c.replacement.clone().or(c.decided.clone())).unwrap_or(Value::Null);
        self.link_check(&fp, &a.id, &rec, &format!("record verification: {}", s(v, "decision")));
    }

    // ── the end ──

    fn close(&mut self) {
        // Nothing left half-way: untouched planned units are deferred with the phase that never reached them.
        let ids: Vec<String> = self.ledger.iter().filter(|u| u["status"] == "planned" || u["status"] == "in_progress").map(|u| s(u, "coverage_id")).collect();
        for id in ids {
            self.set_deferred(&id, "not_reached_before_the_run_ended");
        }
        for c in self.candidates.iter_mut().filter(|c| ["pending", "validating", "validated", "verifying", "replace"].contains(&c.state.as_str())) {
            c.state = "unvalidated".into();
            c.reason.get_or_insert_with(|| "validation_budget_exhausted".into());
        }
        if self.candidates.iter().any(|c| c.state == "unvalidated") {
            self.incomplete("validation_budget_exhausted");
        }
        if self.status == "in_progress" {
            self.status = "complete".into();
        }
    }

    /// The final records, sorted by fingerprint: every independently decided record that passed verification.
    pub fn findings(&self) -> Vec<Value> {
        let mut out: Vec<Value> = self.candidates.iter().filter(|c| c.state == "verified").filter_map(|c| c.decided.clone()).collect();
        out.sort_by(|a, b| s(a, "fingerprint").cmp(&s(b, "fingerprint")));
        out
    }
    /// Every file the final records and the ledger cite.
    pub fn cited_files(&self) -> BTreeSet<String> {
        let mut out: BTreeSet<String> = self.findings().iter().flat_map(cited).collect();
        for u in &self.ledger {
            out.extend(strs(u, "reviewed_paths"));
        }
        out
    }
    /// The ledger as written to coverage-ledger.json (KOY's bookkeeping fields kept; they're outside the semantic ones).
    pub fn ledger_doc(&self) -> Value {
        Value::Array(self.ledger.clone())
    }
}

/// A prior unit, as current work with its prior status.
fn with_prior(u: &Value, status: &str, carried: Option<&str>) -> Value {
    let mut n = u.clone();
    n["prior_status"] = json!(status);
    if let Some(fp) = carried {
        n["koy_carried"] = json!(fp);
    }
    n
}
/// sha256 of a project file (hex), for "is the source unchanged" across runs.
pub fn digest(root: &Path, rel: &str) -> Option<String> {
    use sha2::Digest;
    let b = std::fs::read(root.join(rel)).ok()?;
    Some(hex::encode(sha2::Sha256::digest(&b)))
}
/// Is a Phase 5 replacement material: a stronger verdict, or another root cause, trace, input or result, impact or severity?
pub fn material(old: &Value, new: &Value) -> bool {
    let rank = |r: &Value| match verdict(r) {
        "confirmed" => 2,
        "needs_validation" => 1,
        _ => 0,
    };
    rank(new) > rank(old)
        || ["root_cause", "claimed_root_cause", "trace"].iter().any(|k| old.get(*k) != new.get(*k))
        || old.pointer("/execution/payloads") != new.pointer("/execution/payloads")
        || old.pointer("/execution/observed_result") != new.pointer("/execution/observed_result")
        || old.get("severity") != new.get("severity")
}
fn cap_words(text: &str, max: usize) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    if words.len() <= max {
        return text.to_string();
    }
    // Cut at a line end near the limit.
    let mut n = 0;
    let mut out = vec![];
    for l in text.lines() {
        n += l.split_whitespace().count();
        if n > max {
            break;
        }
        out.push(l);
    }
    out.push("…(cut at the 1,000-word cap)");
    out.join("\n")
}

// ── checking what an agent returns ───────────────────────────────────────────────────────────────────────────────

/// What's wrong with an agent's structured result (empty: it holds). Paths must be safe and exist in `root`.
pub fn check(a: &Audit, agent_id: &str, v: &Value, root: &Path) -> Vec<String> {
    let Some(ag) = a.agent(agent_id) else { return vec!["this agent isn't part of the audit".into()] };
    if !v.is_object() {
        return vec!["result: expected an object — finish {\"summary\": \"…\", \"result\": {…}}".into()];
    }
    let mut e: Vec<String> = vec![];
    let exists = |p: &str| is_safe_relative_source_path(p) && root.join(p).exists();
    let check_unit = |u: &Value, at: &str, e: &mut Vec<String>| {
        for f in ["surface", "boundary", "subsystem", "attack_class"] {
            if !u.get(f).is_some_and(|x| ledger::is_visible_text(x, 4096)) {
                e.push(format!("{at}.{f}: a short label is required"));
            }
        }
        match u.get("canonical_refs").and_then(Value::as_object) {
            None => e.push(format!("{at}.canonical_refs: required (surface, boundary, subsystem, attack_class)")),
            Some(r) => {
                let mut m = Map::new();
                for f in ledger::REF_FIELDS {
                    if let Some(x) = r.get(*f) {
                        m.insert(f.to_string(), x.clone());
                    }
                }
                if coverage_id(&m).is_none() {
                    e.push(format!("{at}.canonical_refs: each of surface, boundary, subsystem and attack_class must be a stable source reference (e.g. src/router.ts#POST /users/:id)"));
                }
            }
        }
        let paths = strs(u, "starting_paths");
        if paths.is_empty() || paths.iter().any(|p| !exists(p)) {
            e.push(format!("{at}.starting_paths: repository-relative paths that exist are required"));
        }
        let ordinary = u.get("ordinary_attack_class_block").and_then(Value::as_str);
        if let Some(b) = ordinary {
            if block(b).is_none() || !b.starts_with("ATTACK-CLASSES.md#") {
                e.push(format!("{at}.ordinary_attack_class_block: {b:?} is not a class in ATTACK-CLASSES.md"));
            }
        }
        let selected = strs(u, "selected_companion_blocks");
        for b in &selected {
            if block(b).is_none() {
                e.push(format!("{at}.selected_companion_blocks: {b:?} is not a block in the guidance (FILE.md#exact class name)"));
            }
        }
        if ordinary.is_none() && selected.is_empty() {
            e.push(format!("{at}: an ordinary_attack_class_block or a selected companion block is required"));
        }
    };
    match ag.role {
        Role::Recon => {
            if !v.get("summary").is_some_and(|x| ledger::is_visible_text(x, 4096) || x.as_str().is_some_and(|t| !t.trim().is_empty())) {
                e.push("result.summary: your section of architecture.md (at most about 200 words) is required".into());
            }
            for (i, f) in arr(v, "facts").iter().enumerate() {
                if let Some(p) = f.get("file").and_then(Value::as_str) {
                    if !exists(p) {
                        e.push(format!("result.facts[{i}].file: {p} is not a file in the project"));
                    }
                }
            }
            for (i, u) in arr(v, "units").iter().enumerate() {
                check_unit(u, &format!("result.units[{i}]"), &mut e);
            }
        }
        Role::Hunter => {
            let assigned: BTreeSet<&String> = ag.units.iter().collect();
            let units = arr(v, "units");
            let mut seen: BTreeSet<String> = BTreeSet::new();
            let fps: BTreeSet<String> = arr(v, "candidates").iter().map(|c| s(c, "fingerprint")).collect();
            for (i, u) in units.iter().enumerate() {
                let at = format!("result.units[{i}]");
                let id = s(u, "coverage_id");
                if !assigned.contains(&id) {
                    e.push(format!("{at}.coverage_id: {id:?} isn't one of your assigned units"));
                    continue;
                }
                if !seen.insert(id.clone()) {
                    e.push(format!("{at}.coverage_id: {id:?} appears twice"));
                }
                let d = s(u, "disposition");
                let checks = arr(u, "checks");
                let paths = strs(u, "reviewed_paths");
                let unresolved = strs(u, "unresolved");
                let linked = strs(u, "candidate_fingerprints");
                if !["covered", "candidate", "blocked"].contains(&d.as_str()) {
                    e.push(format!("{at}.disposition: covered, candidate or blocked"));
                }
                if checks.is_empty() || paths.is_empty() {
                    e.push(format!("{at}: reviewed_paths and checks are required"));
                }
                let mut owned: BTreeSet<String> = BTreeSet::new();
                for (j, c) in checks.iter().enumerate() {
                    let cat = format!("{at}.checks[{j}]");
                    if s(c, "agent_id") != ag.id {
                        e.push(format!("{cat}.agent_id: must be your agent ID {:?}", ag.id));
                    }
                    if s(c, "method") != "source" || !c.get("artifact").is_some_and(Value::is_null) {
                        e.push(format!("{cat}: method must be \"source\" with artifact null — KOY has no sandbox, so no local check runs"));
                    }
                    for k in ["invariant", "result"] {
                        if !c.get(k).is_some_and(|x| ledger::is_visible_text(x, 4096)) {
                            e.push(format!("{cat}.{k}: required"));
                        }
                    }
                    let cp = strs(c, "reviewed_paths");
                    if cp.is_empty() {
                        e.push(format!("{cat}.reviewed_paths: required"));
                    }
                    for p in cp {
                        if !exists(&p) {
                            e.push(format!("{cat}.reviewed_paths: {p} is not in the project"));
                        }
                        owned.insert(p);
                    }
                }
                let all: BTreeSet<String> = paths.into_iter().collect();
                if all != owned {
                    e.push(format!("{at}.reviewed_paths: must be exactly the union of its checks' reviewed_paths"));
                }
                match d.as_str() {
                    "covered" if !unresolved.is_empty() || !linked.is_empty() => e.push(format!("{at}: a covered unit has no unresolved facts and no candidates")),
                    "candidate" if linked.is_empty() || linked.iter().any(|f| !fps.contains(f)) => e.push(format!("{at}.candidate_fingerprints: each must be the fingerprint of one of your candidates")),
                    "blocked" if unresolved.is_empty() || !linked.is_empty() => e.push(format!("{at}: a blocked unit names what is unresolved and links no candidate")),
                    _ => {}
                }
            }
            for id in &assigned {
                if !seen.contains(*id) {
                    e.push(format!("result.units: your assigned unit {id:?} is missing (every assigned unit appears exactly once)"));
                }
            }
            for (i, c) in arr(v, "candidates").iter().enumerate() {
                let pv = s(c, "proposed_verdict");
                if pv != "confirmed" && pv != "needs_validation" {
                    e.push(format!("result.candidates[{i}].proposed_verdict: confirmed or needs_validation"));
                    continue;
                }
                let mut rec = c.clone();
                rec.as_object_mut().unwrap().remove("proposed_verdict");
                rec["verdict"] = json!(pv);
                e.extend(super::problems(&[rec], root).into_iter().map(|x| x.replacen("$[0]", &format!("result.candidates[{i}]"), 1)));
            }
            for (i, u) in arr(v, "uncovered").iter().enumerate() {
                check_unit(u, &format!("result.uncovered[{i}]"), &mut e);
            }
        }
        Role::Critic | Role::FinalCritic => {
            for (i, u) in arr(v, "missing_units").iter().enumerate() {
                check_unit(u, &format!("result.missing_units[{i}]"), &mut e);
            }
            for id in strs(v, "reassign_ids") {
                if !a.unit(&id).is_some_and(|u| matches!(u["status"].as_str(), Some("covered" | "candidate" | "blocked"))) {
                    e.push(format!("result.reassign_ids: {id:?} is not a unit that closed with evidence"));
                }
            }
            if !v.get("stop").is_some_and(Value::is_boolean) {
                e.push("result.stop: true or false".into());
            }
        }
        Role::Verifier => {
            let d = s(v, "decision");
            if !["confirmed", "needs_validation", "rejected"].contains(&d.as_str()) {
                e.push("result.decision: confirmed, needs_validation or rejected".into());
            }
            let r = &v["record"];
            if verdict(r) != d {
                e.push("result.record.verdict: must equal the decision".into());
            }
            if s(r, "fingerprint") != ag.fingerprint.clone().unwrap_or_default() {
                e.push(format!("result.record.fingerprint: keep the candidate's fingerprint {:?}", ag.fingerprint.clone().unwrap_or_default()));
            }
            e.extend(super::problems(std::slice::from_ref(r), root).into_iter().map(|x| x.replacen("$[0]", "result.record", 1)));
        }
        Role::FinalVerifier => {
            match s(v, "decision").as_str() {
                "verified" => {
                    if s(v, "fingerprint") != ag.fingerprint.clone().unwrap_or_default() {
                        e.push("result.fingerprint: the record's fingerprint".into());
                    }
                }
                "replace" => {
                    if !v.get("reason").is_some_and(|x| ledger::is_visible_text(x, 4096)) {
                        e.push("result.reason: why the record is replaced".into());
                    }
                    let r = &v["record"];
                    if s(r, "fingerprint") != ag.fingerprint.clone().unwrap_or_default() {
                        e.push("result.record.fingerprint: keep the record's fingerprint".into());
                    }
                    e.extend(super::problems(std::slice::from_ref(r), root).into_iter().map(|x| x.replacen("$[0]", "result.record", 1)));
                }
                _ => e.push("result.decision: verified or replace".into()),
            }
        }
    }
    e.truncate(40);
    e
}

// ── prompts ──────────────────────────────────────────────────────────────────────────────────────────────────────

pub mod prompts {
    //! The phase prompts: Cloudflare's wording where it is precise, adapted to KOY (KOY is the parent; there is no
    //! sandbox, so no local check and no artifact promotion; results come back in the finish action's `result`).
    use super::*;

    const NO_SANDBOX: &str = "KOY has no OS-enforced sandbox, so nothing here runs the target's code: read the source only (your shell has git, ls, cat and npm audit). Do not contact deployed endpoints, provider APIs, registries, identity systems, message brokers, shared services, or other users. A fact that only running the code, or the deployment, could settle is a needs_validation blocker — name it exactly and give a safe plan.";

    const FINISH: &str = "Finish with finish {\"summary\": \"<one line>\", \"result\": <the JSON object below>}. KOY checks it and sends back what is wrong.";

    const CORE_METHOD: &str = "## Defensive vulnerability-finding method

Your goal is to find source-grounded security invariant failures and the smallest fix, not to expand harm beyond the boundary result. Stay within source review.

READ THE CODE AT DEPTH. Follow each assigned input through parsing, identity, authorization, normalization, state, derived copies, and the final sink. Read sibling, legacy, batch, retry, cancellation, migration, and error paths that produce the same effect. Compare sibling controls for equivalence, not only presence, and compare what one component guarantees with what the next component assumes.

WORK FROM A CONCRETE INVARIANT:
1. Name the lower-trust principal and starting capability.
2. Name the accepted value, action, state transition, or resource selector.
3. Locate the control that should reject, bind, isolate, limit, or revoke it.
4. Trace the exact source path after that decision.
5. Stop at the smallest affected record, wrong return value, process-integrity effect, or shared-resource effect the source establishes.
6. State a source-level change and regression case that enforce the invariant.

DEPTH BOUND: trace only paths that can reach your assigned boundary or whose guarantees that boundary relies on. Stop a line of investigation as soon as the invariant is settled either way, and record the result in your structured output — a covered, candidate, or blocked disposition, or an `uncovered` entry — instead of continuing to search.

TEST SAD PATHS AND DISAGREEMENTS. Check absent, empty, zero, negative, maximum, over-limit, duplicate, mixed encoding, stale, revoked, reordered, concurrent, partially migrated, failed dependency, and rollback state only where the interface accepts them. Compare canonicalization and units at every parser or policy handoff. For multi-step issues, treat each output as a prerequisite and do not assume a later boundary. If any prerequisite is not established, record a blocker.

When a proposed high or critical candidate reveals a reusable root cause, search paths owned by the assigned coverage IDs for lexical, structural, and logical variants. Consolidate the same root cause, but establish each variant's conditions and impact independently. Do not investigate peer-owned units. Return a variant with no current coverage unit as `uncovered`.

A deployment, browser, provider, broker, OS, proxy, package, secret, or identity fact outside source is not proof either way. If one such fact is decisive, return a needs_validation record with the exact missing observation and safe owner-observed check.";

    const CANDIDATE_GATE: &str = "## Candidate gate

1. A candidate needs a complete repository-relative source trace and evidence for the claimed root cause, including the strongest source-visible control.
2. A proposed confirmed record needs a result the source alone establishes (KOY runs nothing), meaningful impact across a stated boundary, complete conditions, and no visible preventing layer. Its execution describes a safe local reproduction the owner can run; observed_result says what the source makes happen.
3. Do not strengthen a crash into code execution, ordinary work into shared availability, or a same-principal action into privilege gain.
4. If a required fact is not source-visible, use needs_validation. Name exact blockers; do not give it severity or speculative completion.
5. A missing best practice with no affected principal/resource is excluded or hardening, not a finding. A candidate disproved by source is not needs_validation.
6. Use the same source-derived fingerprint for the same root cause in every state. It must match ^[A-Za-z0-9][A-Za-z0-9._:/@+-]*$ and must not include a line, wave, agent, severity, or verdict.
7. Return an empty candidate array when nothing survives these gates.";

    const UNIT_SHAPE: &str = "{\"surface\": \"<label>\", \"boundary\": \"<label>\", \"subsystem\": \"<label>\", \"attack_class\": \"<label>\", \"canonical_refs\": {\"surface\": \"<path#route or exported scope>\", \"boundary\": \"<path#the control>\", \"subsystem\": \"<package path>\", \"attack_class\": \"<FILE.md#exact class>\"}, \"starting_paths\": [\"<repo/relative/path>\"], \"ordinary_attack_class_block\": \"ATTACK-CLASSES.md#<class>\" or null, \"selected_companion_blocks\": [\"<FILE.md#exact class>\"], \"excluded_blocks\": [{\"block\": \"<FILE.md#class>\", \"reason\": \"<source fact>\"}], \"lowest_trust\": true|false, \"protects\": \"credentials|cross_tenant_data|code_execution|release_authority|other\"}";

    fn blocks_menu(a: &Audit) -> String {
        let mut out = vec![format!("ATTACK-CLASSES.md: {}", class_names("ATTACK-CLASSES").join(" · "))];
        for (k, why) in &a.companions {
            out.push(format!("{k}.md ({why}): {}", class_names(k).join(" · ")));
        }
        out.join("\n")
    }

    pub fn recon(a: &Audit, k: &str) -> String {
        let task = match k {
            "1a" => "Read the target. Do not use network access. Return:\n1. Product type, users, operators, and ordinary trust-sensitive actions.\n2. Languages, frameworks, build system, runtimes, and locally visible deployment models.\n3. Repository-relative entry points and subsystem boundaries.\n4. Exact build and test commands that could run offline with local dependencies, their expected write locations, and the target-controlled inputs they process. Do not run them.\n5. Comparable software or protocol visible from local documentation and dependencies. If no useful comparison is source-grounded, say so.\n6. Missing local toolchains or runtime facts that limit bounded execution.\nReturn only source facts with repository-relative file:line references.",
            "1b" => "Read all source that establishes identity, authorization, isolation, and privilege. Map:\n1. Each lower-trust principal and the actions it has by design.\n2. Authentication or peer identity at each entry surface.\n3. Per-resource authorization and tenant/owner scope.\n4. Process, browser, workload, CI, plugin, model/tool, device, or local-IPC authority.\n5. Privilege changes, confirmation, revocation, recovery, and fallback paths.\n6. Which controls are source-visible and which depend on an unobserved deployment fact.\nReturn trust boundaries and control locations with repository-relative file:line references. Do not infer live reachability. Propose one coverage unit per material combination of entry surface, trust boundary, subsystem and applicable attack class.",
            "1c" => "Inventory every source-visible place external or lower-trust input enters:\n- HTTP/browser, RPC/message/protocol, files/archive/document, CLI/env/config, plugins/dependencies/CI, cloud events/IAM selectors, model context/tool arguments, mobile/deep-link/webview, and local IPC.\nFor each surface, follow major transformations, stored or derived copies, and security-relevant sinks. Record source-visible limits and parallel paths to the same effect. Return repository-relative paths and line numbers. Be complete, but do not execute or send inputs. Propose one coverage unit per material combination of entry surface, trust boundary, subsystem and applicable attack class.",
            _ => "Read tests, build definitions, manifests, packaging, and maintained environment overlays. Return:\n1. Small offline tests or existing fixtures that could validate trust boundaries with dummy data — inside an OS-enforced sandbox, which KOY doesn't have: list them as the owner's validation options.\n2. Commands that would fetch dependencies, publish artifacts, contact paid/provider APIs, or affect shared state; mark them prohibited.\n3. Deployed controls and attachments that source cannot establish and therefore require needs_validation if decisive.\n4. The final active source path for each deployment mode only where the repository selects it deterministically.",
        };
        let scope = if a.scope_paths.is_empty() { "the whole repository".to_string() } else { a.scope_paths.join(", ") };
        [
            format!("AUDIT PHASE: recon {k}"),
            format!("You are reconnaissance agent {k} of security audit {} ({} profile) of this repository; scope: {scope}. You return structured facts to KOY, which writes architecture.md and the coverage ledger; you write no files.", a.id, a.profile.name()),
            NO_SANDBOX.into(),
            task.into(),
            format!("ATTACK-CLASS BLOCKS you may reference (FILE.md#exact name):\n{}", blocks_menu(a)),
            format!("{FINISH}\nresult: {{\"summary\": \"<your section of architecture.md, markdown, at most about 200 words>\", \"facts\": [{{\"fact\": \"…\", \"file\": \"<path>\", \"line\": 1}}], \"units\": [{UNIT_SHAPE}]}}\n{}", if k == "1b" || k == "1c" { "Units: every material combination you found (KOY derives the coverage IDs and adds each companion's Core discipline, Universal moves and Validation rules)." } else { "Units are optional for you: [] is fine." }),
        ]
        .join("\n\n")
    }

    fn unit_map(u: &Value) -> String {
        let blocks: Vec<String> = u.get("ordinary_attack_class_block").and_then(Value::as_str).map(str::to_string).into_iter().chain(strs(u, "selected_companion_blocks")).collect();
        format!(
            "- {} — {} at {} (subsystem {}); starting paths: {}; blocks: {}{}",
            s(u, "coverage_id"),
            s(u, "attack_class"),
            s(u, "surface"),
            s(u, "subsystem"),
            strs(u, "starting_paths").join(", "),
            blocks.join(", "),
            if arr(u, "excluded_blocks").is_empty() { String::new() } else { format!("; excluded: {}", arr(u, "excluded_blocks").iter().map(|e| format!("{} ({})", s(e, "block"), s(e, "reason"))).collect::<Vec<_>>().join("; ")) }
        )
    }

    pub fn hunter(a: &Audit, agent: &str, units: &[String]) -> String {
        let us: Vec<&Value> = units.iter().filter_map(|id| a.unit(id)).collect();
        let mut blocks: Vec<String> = vec![];
        for u in &us {
            for b in u.get("ordinary_attack_class_block").and_then(Value::as_str).map(str::to_string).into_iter().chain(strs(u, "selected_companion_blocks")) {
                if !blocks.contains(&b) {
                    blocks.push(b);
                }
            }
        }
        let texts: Vec<String> = blocks.iter().filter_map(|b| block(b).map(|t| format!("### {b}\n{t}"))).collect();
        let peers: Vec<String> = a.ledger.iter().filter(|u| u["status"] == "in_progress" && u["agent_id"] != agent).map(|u| s(u, "coverage_id")).collect();
        let exclusions: Vec<String> = a.exclusions.iter().chain(a.rejected_claims.iter()).map(|x| format!("- {} — {} ({})", s(x, "fingerprint"), s(x, "title"), if x.get("reason").is_some() { s(x, "reason") } else { s(x, "root_cause") })).collect();
        [
            "AUDIT PHASE: hunt".to_string(),
            format!("You are hunter {agent} in security audit {}. Your goal is to find source-grounded security invariant failures in your assigned units, and you must return exactly one JSON object matching the structured-result contract at the end of this prompt.", a.id),
            format!("ARCHITECTURE (architecture.md):\n{}", a.architecture),
            format!("ASSIGNED UNITS:\n{}", us.iter().map(|u| unit_map(u)).collect::<Vec<_>>().join("\n")),
            format!("SELECTED BLOCKS (verbatim):\n\n{}", texts.join("\n\n")),
            NO_SANDBOX.into(),
            CORE_METHOD.into(),
            CANDIDATE_GATE.into(),
            format!("DO NOT RE-REPORT (carried or rejected, source unchanged):\n{}\nPEER-OWNED UNITS (not yours): {}", if exclusions.is_empty() { "- none".to_string() } else { exclusions.join("\n") }, if peers.is_empty() { "none".to_string() } else { peers.join(", ") }),
            format!(
                "{FINISH}\nresult: {{\"units\": [{{\"coverage_id\": \"<one assigned ID>\", \"disposition\": \"covered|candidate|blocked\", \"reviewed_paths\": [\"<path>\"], \"checks\": [{{\"agent_id\": \"{agent}\", \"reviewed_paths\": [\"<path>\"], \"invariant\": \"<the control checked>\", \"method\": \"source\", \"result\": \"<what the source established>\", \"artifact\": null}}], \"candidate_fingerprints\": [], \"unresolved\": []}}], \"candidates\": [<each a record with \"proposed_verdict\" (confirmed or needs_validation) in place of \"verdict\" — the shapes are in your instructions; the schema: read_file koy:security/report-schema.json>], \"hardening\": [\"<concrete non-finding note>\"], \"uncovered\": [{UNIT_SHAPE}]}}\nEvery assigned unit appears exactly once. covered: paths and checks, nothing unresolved, no candidate. candidate: the same, plus the linked fingerprints. blocked: paths, checks and what is unresolved, no fingerprint. A unit's reviewed_paths is exactly the union of its checks' paths."
            ),
        ]
        .join("\n\n")
    }

    pub fn critic(a: &Audit, role: Role) -> String {
        let units: Vec<String> = a.ledger.iter().map(|u| format!("{} [{}{}]", unit_map(u).trim_start_matches("- "), s(u, "status"), if s(u, "agent_id").is_empty() { String::new() } else { format!(", {}", s(u, "agent_id")) })).collect();
        let cands: Vec<String> = a.candidates.iter().map(|c| format!("- {} ({}, {})", c.fingerprint, verdict(&c.proposed), c.state)).collect();
        [
            format!("AUDIT PHASE: {}", if role == Role::Critic { "critic" } else { "final-critic" }),
            format!("You are the {} for wave {} of security audit {}. You read source but do not write or run anything. You propose coverage, not findings.", role.label().to_lowercase(), a.wave, a.id),
            format!("ARCHITECTURE (architecture.md):\n{}", a.architecture),
            format!("COVERAGE LEDGER:\n{}", units.join("\n")),
            format!("CANDIDATES:\n{}", if cands.is_empty() { "- none".to_string() } else { cands.join("\n") }),
            "Check for unmapped entry points, unchecked parallel paths, missing lifecycle modes, selected companion classes without a unit, unjustified exclusions, units closed without paths/checks, and prior needs_validation or changed-source gaps that no unit addresses.".into(),
            NO_SANDBOX.into(),
            format!("{FINISH}\nresult: {{\"missing_units\": [{UNIT_SHAPE} plus \"reason\": \"<source-backed coverage gap>\"], \"reassign_ids\": [\"<an existing ID that did not close>\"], \"reason\": \"<why, for the reassignments>\", \"resolved_prior_leads\": [\"<fingerprint>\"], \"stop\": true|false}}\nstop is true only when you accept no missing_units and no reassign_ids."),
        ]
        .join("\n\n")
    }

    fn validation_blocks(a: &Audit, c: &Candidate) -> String {
        let mut out = vec![];
        for id in &c.units {
            if let Some(u) = a.unit(id) {
                for b in strs(u, "selected_companion_blocks").into_iter().filter(|b| b.ends_with("#Validation rules")) {
                    if let Some(t) = block(&b) {
                        if !out.contains(&t) {
                            out.push(t);
                        }
                    }
                }
            }
        }
        out.join("\n\n")
    }

    const QUICK_RECORD_CHECKS: &str = "This is a quick run: you are also its record verifier. Before you return, check — for a confirmed record — every trace/evidence path, line, scope and described operation; the real entry interface and input shape; every condition and preventing layer; the affected principal or resource and the demonstrated impact; likelihood, impact and overall severity (never above the impact); and that the remediation enforces the invariant without merely moving trust. For a needs_validation record: the source path supports only the claimed root cause; every blocker is decisive and not answerable from source; it names a boundary and a possible concrete result; the validation plan is exact (local: a bounded fixture; deployment: what the owner observes — never audit traffic to a deployment).";

    pub fn verifier(a: &Audit, fp: &str) -> String {
        let c = a.candidates.iter().find(|c| c.fingerprint == fp).unwrap();
        let checks: Vec<String> = c.units.iter().filter_map(|id| a.unit(id)).flat_map(|u| arr(u, "local_checks")).map(|k| format!("- {}: {} — {}", s(&k, "agent_id"), s(&k, "invariant"), s(&k, "result"))).collect();
        let prior: Vec<String> = a.prior.iter().flat_map(|p| p.findings.iter().filter(|r| s(r, "fingerprint") == fp).map(|r| format!("{} in {}: {}", verdict(r), p.id, crate::util::take(&r.to_string(), 2_000)))).collect();
        [
            "AUDIT PHASE: verify".to_string(),
            format!("You are a verifier in security audit {}. You did not write this candidate. Try to refute it from repository source. {NO_SANDBOX}", a.id),
            format!("CANDIDATE {fp}{}:\n{}", if c.carried.is_some() { " (carried from a prior run: re-check it against the current source)" } else { "" }, serde_json::to_string_pretty(&c.proposed).unwrap_or_default()),
            format!("LINKED COVERAGE CHECKS:\n{}", if checks.is_empty() { "- none".into() } else { checks.join("\n") }),
            format!("PRIOR RECORDS WITH THIS FINGERPRINT:\n{}", if prior.is_empty() { "- none".into() } else { prior.join("\n") }),
            format!("ARCHITECTURE FACTS (architecture.md):\n{}", crate::util::take(&a.architecture, 4_000)),
            format!("VALIDATION RULES OF ITS COMPANIONS:\n{}", { let v = validation_blocks(a, c); if v.is_empty() { "- none".into() } else { v } }),
            "1. Verify every trace and evidence file, positive line number, scope, and description. Confirm the first entry is a real lower-trust entrypoint and the last is the claimed sink or boundary effect.\n2. Reconstruct the strongest source-visible validation, identity, authorization, normalization, lifecycle, framework, and containment controls on the path. Where the architecture summary names a comparable baseline, note whether it shares the pattern — as calibration, never as grounds to dismiss.\n3. For a proposed confirmed candidate, establish from source the minimum result. Verify inputs, interface shape, conditions, and affected principal/resource. Do not infer a stronger result.\n4. Verify that likelihood, impact, confidence, and the proposed source fix match only what the evidence establishes.\n5. For a proposed needs_validation candidate, decide whether the blocker is genuinely outside source observation. If source refutes the trace, reject it. If the missing fact remains decisive, keep needs_validation and make the local and owner-observed plans exact and non-destructive.\n6. Preserve the fingerprint for the same source-derived root cause across every state.\nPromote needs_validation to confirmed only after independently establishing the complete path and result. Demote to needs_validation when a specific deployment or runtime fact remains unknown. Use rejected when source, a visible control, missing meaningful impact, or an impossible prerequisite refutes the claim. needs_validation is never a parking place for a speculative idea.".into(),
            if a.profile == Profile::Quick { QUICK_RECORD_CHECKS.into() } else { String::new() },
            format!("{FINISH}\nresult: {{\"decision\": \"confirmed|needs_validation|rejected\", \"record\": {{<the record, exactly the decision's verdict branch of the schema (read_file koy:security/report-schema.json); a corrected record replaces the hunter's wording>}}}}"),
        ]
        .into_iter()
        .filter(|x| !x.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
    }

    pub fn final_verifier(a: &Audit, fp: &str) -> String {
        let c = a.candidates.iter().find(|c| c.fingerprint == fp).unwrap();
        let record = c.replacement.clone().or(c.decided.clone()).unwrap_or(Value::Null);
        let checks = if verdict(&record) == "confirmed" {
            "For this confirmed record, check: 1. every repository-relative trace/evidence path, line, scope, and described operation; 2. the real entry interface and exact input shape; 3. every condition, parser/policy step, source-visible preventing layer, and the stated result; 4. the affected principal/resource and demonstrated impact; 5. severity separation — realistic likelihood, demonstrated impact, overall no greater than impact; 6. the remediation strategy and any code_changes, including whether the fix enforces the invariant without merely moving trust."
        } else {
            "For this needs_validation record, check: 1. the source path is real and supports only the claimed_root_cause stated; 2. every listed blocker is decisive and not already answerable from source; 3. it names a boundary and a possible concrete result rather than a generic concern; 4. at least one validation-plan field is present and exact — local uses a bounded fixture, deployment asks an owner to observe a configuration, identity, route, policy, or runtime fact; never send audit traffic to a deployment; 5. the fingerprint matches prior/current records for the same root cause."
        };
        [
            "AUDIT PHASE: final-verify".to_string(),
            format!("You are a record verifier in security audit {}: fresh eyes on one final record. You check the structured record, not the hunter's write-up. {NO_SANDBOX}", a.id),
            format!("{}RECORD {fp}:\n{}", if c.replacement.is_some() { "A MATERIAL REPLACEMENT proposed by an earlier record verifier — verify it independently. " } else { "" }, serde_json::to_string_pretty(&record).unwrap_or_default()),
            checks.into(),
            format!("{FINISH}\nresult: {{\"decision\": \"verified\", \"fingerprint\": \"{fp}\"}} or {{\"decision\": \"replace\", \"reason\": \"<why>\", \"record\": {{<the corrected record, its verdict branch of the schema>}}}}"),
        ]
        .join("\n\n")
    }
}

// ── reports ──────────────────────────────────────────────────────────────────────────────────────────────────────

pub mod report {
    //! REPORT.md, FINDINGS-DETAIL.md and NEEDS-VALIDATION.md: derived from the final records and the ledger, so prose
    //! and JSON never disagree. Target-neutral, with no live-probe instructions.
    use super::*;

    fn sev(r: &Value) -> String {
        r.pointer("/severity/overall_severity").and_then(Value::as_str).unwrap_or("informational").to_string()
    }
    fn sev_rank(s: &str) -> usize {
        ["critical", "high", "medium", "low", "informational"].iter().position(|x| *x == s).unwrap_or(5)
    }
    fn place(e: &Value) -> String {
        format!("`{}:{}`", s(e, "file"), e.get("line").and_then(Value::as_u64).unwrap_or(0))
    }
    fn cell(t: &str) -> String {
        t.replace('|', "\\|").replace('\n', " ")
    }
    fn trace_line(r: &Value) -> String {
        arr(r, "trace").iter().map(place).collect::<Vec<_>>().join(" → ")
    }

    pub fn coverage_counts(a: &Audit) -> BTreeMap<String, usize> {
        let mut m = BTreeMap::new();
        for u in &a.ledger {
            *m.entry(s(u, "status")).or_insert(0) += 1;
        }
        m
    }

    pub fn report_md(a: &Audit, spent: Budget) -> String {
        let f = a.findings();
        let mut confirmed: Vec<&Value> = f.iter().filter(|r| verdict(r) == "confirmed").collect();
        confirmed.sort_by_key(|r| (sev_rank(&sev(r)), s(r, "fingerprint")));
        let nv: Vec<&Value> = f.iter().filter(|r| verdict(r) == "needs_validation").collect();
        let counts = coverage_counts(a);
        let partial = a.profile == Profile::Quick || !a.scope_paths.is_empty() || a.status != "complete";
        let mut o = vec![format!("# Security audit {} — {}", a.id, a.repo), String::new(), "## Run".into()];
        o.push(format!("- Profile: **{}**{}", a.profile.name(), if a.profile == Profile::Quick { " (one hunting wave, one final critic, one verifier per candidate)" } else { "" }));
        o.push(format!("- Scope: {}", if a.scope_paths.is_empty() { "the whole repository".into() } else { a.scope_paths.iter().map(|p| format!("`{p}`")).collect::<Vec<_>>().join(", ") }));
        o.push(format!("- Budget: {} of {} agent invocations, {} of {} tokens reserved ({} used)", spent.agents, a.budget.agents, spent.tokens, a.budget.tokens, a.used_tokens));
        o.push(format!("- Source: `{}`{}", a.source_ref, if a.dirty { " with uncommitted changes in the worktree (they were reviewed as they are)" } else { "" }));
        o.push("- Execution: source and local only. KOY has no OS-enforced sandbox, so no target code ran, no check executed anything, and no deployed or shared system was contacted.".into());
        o.push(format!("- Prior runs: {}", if a.prior.is_empty() { "none — this is the repository's first coverage ledger".into() } else { a.prior.iter().map(|p| p.id.clone()).collect::<Vec<_>>().join(", ") }));
        let carried: Vec<String> = a.candidates.iter().filter(|c| c.carried.is_some()).map(|c| format!("`{}`", c.fingerprint)).collect();
        if !carried.is_empty() {
            o.push(format!("- Carried from prior runs and verified again: {}", carried.join(", ")));
        }
        let revalidated: Vec<String> = a.ledger.iter().filter(|u| u["prior_status"] == "prior_confirmed_changed_source").map(|u| format!("`{}`", s(u, "coverage_id"))).collect();
        if !revalidated.is_empty() {
            o.push(format!("- Changed-source revalidation: {}", revalidated.join(", ")));
        }
        o.push(format!("- Status: **{}**{}", a.status, a.incomplete_reason.as_ref().map(|r| format!(" — `{r}`")).unwrap_or_default()));
        if partial {
            let kinds: Vec<&str> = [(a.profile == Profile::Quick).then_some("a quick run"), (!a.scope_paths.is_empty()).then_some("a scoped run"), (a.status != "complete").then_some("an incomplete run")].into_iter().flatten().collect();
            o.push(String::new());
            o.push(format!("> This is a partial pass ({}). It doesn't establish that the rest of the repository is secure.", kinds.join(", ")));
        }
        let unvalidated: Vec<&Candidate> = a.candidates.iter().filter(|c| c.state == "unvalidated" || c.state == "removed").collect();
        if !unvalidated.is_empty() {
            o.push(String::new());
            o.push("**Candidate validation is incomplete.** These candidates were not independently decided and are not findings:".into());
            o.extend(unvalidated.iter().map(|c| format!("- `{}` ({}) — units {}", c.fingerprint, c.reason.clone().unwrap_or_default(), if c.units.is_empty() { "none".into() } else { c.units.join(", ") })));
        }
        let skipped: Vec<&String> = a.critics.iter().filter(|c| c.contains("didn't run") || c.contains("no result")).collect();
        if !skipped.is_empty() {
            o.push(String::new());
            o.extend(skipped.iter().map(|c| format!("- {c} — no clean-coverage claim is made.")));
        }
        o.extend([String::new(), "## Security posture".into()]);
        let by: BTreeMap<usize, (String, usize)> = confirmed.iter().fold(BTreeMap::new(), |mut m, r| {
            let k = sev(r);
            m.entry(sev_rank(&k)).or_insert((k, 0)).1 += 1;
            m
        });
        o.push(if confirmed.is_empty() {
            format!("No confirmed vulnerability in what this run covered{}.", if nv.is_empty() { String::new() } else { format!("; {} lead{} need{} validation", nv.len(), if nv.len() == 1 { "" } else { "s" }, if nv.len() == 1 { "s" } else { "" }) })
        } else {
            format!("{} confirmed: {}{}.", confirmed.len(), by.values().map(|(k, n)| format!("{n} {k}")).collect::<Vec<_>>().join(", "), if nv.is_empty() { String::new() } else { format!("; {} lead{} need validation", nv.len(), if nv.len() == 1 { "" } else { "s" }) })
        });
        o.extend([String::new(), "## Confirmed findings".into()]);
        if confirmed.is_empty() {
            o.push("None.".into());
        } else {
            o.push("| Severity | Title | Boundary | Observed result |".into());
            o.push("|---|---|---|---|".into());
            o.extend(confirmed.iter().map(|r| format!("| {} | {} | {} | {} |", sev(r), cell(&s(r, "title")), cell(&s(r, "intended_behavior")), cell(&r.pointer("/execution/observed_result").and_then(Value::as_str).unwrap_or("")))));
            for r in &confirmed {
                o.extend([String::new(), format!("### {} — {} (`{}`)", sev(r), s(r, "title"), s(r, "fingerprint"))]);
                o.push(format!("- Location: {}", arr(r, "trace").last().map(place).unwrap_or_default()));
                o.push(format!("- Lower-trust principal: {}", r.pointer("/execution/attacker_perspective").and_then(Value::as_str).unwrap_or("")));
                o.push(format!("- Reproduction (local, target-neutral): {}", strs(&r["execution"], "instructions").join(" ")));
                let cond = arr(r, "conditions");
                o.push(format!("- Conditions: {}", if cond.is_empty() { "none".into() } else { cond.iter().map(|c| format!("{} ({})", s(c, "description"), s(c, "kind"))).collect::<Vec<_>>().join("; ") }));
                o.push(format!("- Result: {}", r.pointer("/execution/observed_result").and_then(Value::as_str).unwrap_or("")));
                o.push(format!("- Impact: {}", r.pointer("/severity/impact/reason").and_then(Value::as_str).unwrap_or("")));
                o.push(format!("- Priority: likelihood {} — {}", r.pointer("/severity/likelihood/score").and_then(Value::as_str).unwrap_or(""), r.pointer("/severity/likelihood/reason").and_then(Value::as_str).unwrap_or("")));
                o.push(format!("- Smallest fix: {}", r.pointer("/remediation/strategy").and_then(Value::as_str).unwrap_or("")));
            }
        }
        o.extend([String::new(), "## NEEDS VALIDATION".into()]);
        if nv.is_empty() {
            o.push("None.".into());
        } else {
            o.push("No severity: these are source-grounded leads whose decisive fact is outside the source. See NEEDS-VALIDATION.md.".into());
            o.push(String::new());
            o.push("| Title | Trace | Blocker | Local next step | Owner check |".into());
            o.push("|---|---|---|---|---|".into());
            o.extend(nv.iter().map(|r| format!("| {} | {} | {} | {} | {} |", cell(&s(r, "title")), cell(&trace_line(r)), cell(&strs(r, "blockers").join("; ")), cell(r.pointer("/validation_plan/local").and_then(Value::as_str).unwrap_or("—")), cell(r.pointer("/validation_plan/deployment").and_then(Value::as_str).unwrap_or("—")))));
        }
        o.extend([String::new(), "## Hardening notes and positive patterns".into()]);
        if a.hardening.is_empty() {
            o.push("- No hardening notes.".into());
        } else {
            o.extend(a.hardening.iter().take(30).map(|h| format!("- {h}")));
        }
        let positive: Vec<String> = a.ledger.iter().filter(|u| u["status"] == "covered").flat_map(|u| arr(u, "local_checks")).map(|c| format!("- {} — {}", s(&c, "invariant"), s(&c, "result"))).take(15).collect();
        o.extend(positive);
        o.extend([String::new(), "## Coverage".into()]);
        o.push(format!("{} unit(s): {}.", a.ledger.len(), ["covered", "candidate", "blocked", "deferred", "out_of_scope", "not_applicable"].iter().map(|k| format!("{} {}", counts.get(*k).copied().unwrap_or(0), k.replace('_', " "))).collect::<Vec<_>>().join(", ")));
        let reasons: BTreeMap<String, usize> = a.ledger.iter().filter(|u| ["deferred", "out_of_scope"].contains(&s(u, "status").as_str())).flat_map(|u| strs(u, "unresolved")).fold(BTreeMap::new(), |mut m, r| {
            *m.entry(r).or_insert(0) += 1;
            m
        });
        o.extend(reasons.iter().map(|(r, n)| format!("- {n} deferred or out of scope: {r}")));
        o.push(format!("- Critics: {}", if a.critics.is_empty() { "none ran".into() } else { a.critics.join("; ") }));
        o.push(format!("- Final coverage: {}", if a.clean { "the final-clean critic found no further work" } else if a.profile == Profile::Quick { "quick profile — one critic pass, its discoveries deferred" } else { "no clean final critic pass" }));
        o.join("\n") + "\n"
    }

    pub fn detail_md(a: &Audit) -> String {
        let f = a.findings();
        let mut c: Vec<&Value> = f.iter().filter(|r| verdict(r) == "confirmed" && sev_rank(&sev(r)) <= 2).collect();
        c.sort_by_key(|r| (sev_rank(&sev(r)), s(r, "fingerprint")));
        let mut o = vec![format!("# Findings in detail — {} ({})", a.repo, a.id), String::new(), "Confirmed medium, high and critical findings: the complete source path and a target-neutral local reproduction.".into()];
        if c.is_empty() {
            o.extend([String::new(), "None.".into()]);
        }
        for r in c {
            o.extend([String::new(), format!("## {} — {} (`{}`)", sev(r), s(r, "title"), s(r, "fingerprint")), String::new(), s(r, "description"), String::new(), "**Trace**".into()]);
            o.extend(arr(r, "trace").iter().map(|t| format!("1. {} {} `{}` — {}", s(t, "kind"), place(t), s(t, "scope"), s(t, "description"))));
            o.push("\n**Evidence**".into());
            o.extend(arr(r, "evidence").iter().map(|e| format!("- {} — {}", place(e), s(e, "description"))));
            o.push(format!("\n**Principal**: {}", r.pointer("/execution/attacker_perspective").and_then(Value::as_str).unwrap_or("")));
            o.push(format!("**Root cause**: {}", s(r, "root_cause")));
            o.push(format!("**Invariant**: {}", s(r, "intended_behavior")));
            o.push("\n**Input**".into());
            o.extend(strs(&r["execution"], "payloads").iter().map(|p| format!("```\n{p}\n```")));
            o.push("**Instructions (local, bounded)**".into());
            o.extend(strs(&r["execution"], "instructions").iter().enumerate().map(|(i, x)| format!("{}. {x}", i + 1)));
            o.push(format!("\n**Result**: {}", r.pointer("/execution/observed_result").and_then(Value::as_str).unwrap_or("")));
            let cond = arr(r, "conditions");
            o.push(format!("**Conditions and containment**: {}", if cond.is_empty() { "none".into() } else { cond.iter().map(|c| format!("{} ({})", s(c, "description"), s(c, "kind"))).collect::<Vec<_>>().join("; ") }));
            o.push(format!("**Remediation and regression case**: {}", r.pointer("/remediation/strategy").and_then(Value::as_str).unwrap_or("")));
            for ch in arr(&r["remediation"], "code_changes") {
                o.push(format!("\n`{}`:\n```\n{}\n```", s(&ch, "file_name"), s(&ch, "fixed_code")));
            }
        }
        o.join("\n") + "\n"
    }

    pub fn needs_validation_md(a: &Audit) -> String {
        let f = a.findings();
        let nv: Vec<&Value> = f.iter().filter(|r| verdict(r) == "needs_validation").collect();
        let mut o = vec![format!("# Needs validation — {} ({})", a.repo, a.id), String::new(), "Prioritized leads without severity: each names the fact the source can't settle and how to settle it safely. None of this is guidance to test a live system.".into()];
        if nv.is_empty() {
            o.extend([String::new(), "None.".into()]);
        }
        for r in nv {
            o.extend([String::new(), format!("## {} (`{}`)", s(r, "title"), s(r, "fingerprint")), String::new(), s(r, "description"), String::new(), format!("**Claimed root cause**: {}", s(r, "claimed_root_cause")), "**Trace**".into()]);
            o.extend(arr(r, "trace").iter().map(|t| format!("1. {} {} `{}` — {}", s(t, "kind"), place(t), s(t, "scope"), s(t, "description"))));
            o.push("**Evidence**".into());
            o.extend(arr(r, "evidence").iter().map(|e| format!("- {} — {}", place(e), s(e, "description"))));
            o.push("**Blockers**".into());
            o.extend(strs(r, "blockers").iter().map(|b| format!("- {b}")));
            if let Some(l) = r.pointer("/validation_plan/local").and_then(Value::as_str) {
                o.push(format!("**Local check**: {l}"));
            }
            if let Some(d) = r.pointer("/validation_plan/deployment").and_then(Value::as_str) {
                o.push(format!("**Owner check**: {d}"));
            }
        }
        o.join("\n") + "\n"
    }
}

/// Every output file, validated: findings.json and the ledger must pass their validators (a run that can't is
/// incomplete, with the reason).
pub fn outputs(a: &mut Audit, metadata: Value) -> Vec<(String, String)> {
    let findings = Value::Array(a.findings());
    let fe = validate_findings(&findings);
    if !fe.is_empty() {
        a.incomplete("findings_validation_failed");
        a.notes.push(format!("findings.json didn't validate: {}", fe.join("; ")));
    }
    let ledger = a.ledger_doc();
    let le = ledger::validate(&ledger);
    if !le.is_empty() {
        a.incomplete("coverage_ledger_validation_failed");
        a.notes.push(format!("coverage-ledger.json didn't validate: {}", le.iter().take(5).cloned().collect::<Vec<_>>().join("; ")));
    }
    let spent = a.spent;
    let mut meta = metadata;
    meta["run_status"] = json!(a.status);
    if let Some(r) = &a.incomplete_reason {
        meta["incomplete_reason"] = json!(r);
    }
    vec![
        ("run-metadata.json".into(), serde_json::to_string_pretty(&meta).unwrap_or_default() + "\n"),
        ("architecture.md".into(), a.architecture.clone() + "\n"),
        ("coverage-ledger.json".into(), serde_json::to_string_pretty(&ledger).unwrap_or_default() + "\n"),
        ("findings.json".into(), serde_json::to_string_pretty(&findings).unwrap_or_default() + "\n"),
        ("REPORT.md".into(), report::report_md(a, spent)),
        ("FINDINGS-DETAIL.md".into(), report::detail_md(a)),
        ("NEEDS-VALIDATION.md".into(), report::needs_validation_md(a)),
    ]
}

/// The tally for chat and the audit list.
pub fn tally(a: &Audit) -> String {
    super::tally(&a.findings()).replacen("Security review:", "Security audit:", 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        let w = |p: &str, c: &str| {
            let f = d.path().join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, c).unwrap();
        };
        w("package.json", r#"{"name":"x","dependencies":{"express":"^4"}}"#);
        w("src/server.js", &(1..=12).map(|i| format!("line {i}")).collect::<Vec<_>>().join("\n"));
        w("src/auth.js", &(1..=8).map(|i| format!("auth {i}")).collect::<Vec<_>>().join("\n"));
        w("src/admin.js", "a\nb\nc\n");
        d
    }
    fn proposal(surface: &str, boundary: &str, block: &str, companion: Option<&str>, path: &str) -> Value {
        let class = block.split('#').nth(1).unwrap();
        json!({
            "surface": surface, "boundary": boundary, "subsystem": "app", "attack_class": class,
            "canonical_refs": { "surface": format!("{path}#{surface}"), "boundary": format!("{path}#{boundary}"), "subsystem": "src", "attack_class": block },
            "starting_paths": [path], "ordinary_attack_class_block": if block.starts_with("ATTACK-CLASSES") { json!(block) } else { Value::Null },
            "selected_companion_blocks": companion.map(|c| vec![c.to_string()]).unwrap_or_default(), "excluded_blocks": [], "lowest_trust": surface.starts_with("GET"), "protects": "credentials"
        })
    }
    fn recon(k: &str, extra: Vec<Value>) -> Value {
        let units = if k == "1c" {
            let mut u = vec![
                proposal("GET /files", "sendFile root", "ATTACK-CLASSES.md#Resource and file handling", None, "src/server.js"),
                proposal("POST /login", "checkPassword", "ATTACK-CLASSES.md#Access control", Some("WEB-PROTOCOL-AND-AUTH.md#Session fixation and invalidation"), "src/auth.js"),
                proposal("POST /admin/reset", "requireAdmin", "ATTACK-CLASSES.md#Access control", None, "src/admin.js"),
            ];
            u.extend(extra);
            u
        } else {
            vec![]
        };
        json!({ "summary": format!("Section {k}: an Express server with a login and an admin route."), "facts": [{ "fact": "The server", "file": "src/server.js", "line": 1 }], "units": units })
    }
    fn place(kind: &str, line: u64) -> Value {
        json!({ "kind": kind, "file": "src/server.js", "line": line, "scope": "GET /files", "description": "The name reaches sendFile." })
    }
    fn record(verdict: &str, fp: &str) -> Value {
        let ev = json!([{ "file": "src/server.js", "line": 3, "description": "No check." }]);
        match verdict {
            "confirmed" => json!({
                "verdict": "confirmed", "fingerprint": fp, "title": format!("Finding {fp}"), "description": "Any caller reads files outside uploads.", "root_cause": "No path check.", "intended_behavior": "Only uploads are served.",
                "trace": [place("entrypoint", 2), place("sink", 3)], "evidence": ev, "conditions": [],
                "execution": { "attacker_perspective": "An unauthenticated caller.", "payloads": ["../package.json"], "instructions": ["GET /files?name=../package.json on a local copy"], "observed_result": "package.json is returned." },
                "remediation": { "strategy": "Resolve inside uploads. Regression test: a traversal answers 404." },
                "severity": { "likelihood": { "score": "high", "reason": "One request." }, "impact": { "score": "high", "reason": "Arbitrary read." }, "overall_severity": "high" },
                "confidence": { "score": "high", "reason": "Direct path." }
            }),
            "needs_validation" => json!({ "verdict": "needs_validation", "fingerprint": fp, "title": format!("Lead {fp}"), "description": "The admin route may be open.", "claimed_root_cause": "No middleware.", "trace": [place("entrypoint", 4)], "evidence": ev, "blockers": ["Whether the proxy blocks /admin isn't in the repository."], "validation_plan": { "deployment": "The owner checks the proxy rules." } }),
            _ => json!({ "verdict": "rejected", "fingerprint": fp, "title": format!("Claim {fp}"), "description": "d", "claimed_root_cause": "c", "trace": [place("sink", 5)], "evidence": ev, "reason": "The wrapper checks it." }),
        }
    }
    /// A hunter covering its units; the first unit is a candidate when `cand` is set.
    fn hunt(a: &Audit, ag: &Agent, cand: Option<(&str, &str)>) -> Value {
        let units: Vec<Value> = ag
            .units
            .iter()
            .enumerate()
            .map(|(i, id)| {
                let paths = a.unit(id).map(|u| strs(u, "starting_paths")).unwrap_or_default();
                let c = cand.filter(|_| i == 0);
                json!({
                    "coverage_id": id, "disposition": if c.is_some() { "candidate" } else { "covered" }, "reviewed_paths": paths,
                    "checks": [{ "agent_id": ag.id, "reviewed_paths": paths, "invariant": "The control holds.", "method": "source", "result": "Checked in source.", "artifact": null }],
                    "candidate_fingerprints": c.map(|(fp, _)| vec![fp]).unwrap_or_default(), "unresolved": []
                })
            })
            .collect();
        let candidates: Vec<Value> = cand
            .map(|(fp, v)| {
                let mut r = record(v, fp);
                let o = r.as_object_mut().unwrap();
                o.remove("verdict");
                o.insert("proposed_verdict".into(), json!(v));
                vec![r]
            })
            .unwrap_or_default();
        json!({ "units": units, "candidates": candidates, "hardening": ["Set a body size limit."], "uncovered": [] })
    }
    fn none() -> Value {
        json!({ "missing_units": [], "reassign_ids": [], "resolved_prior_leads": [], "stop": true })
    }

    /// Drive the planner: every agent it launches gets `script`'s outcome (each checked against its contract first).
    fn drive(a: &mut Audit, root: &Path, mut script: impl FnMut(&Audit, &Agent) -> Option<Value>) -> Vec<(Role, String)> {
        let mut log = vec![];
        for _ in 0..50 {
            let launched = a.next(root);
            log.extend(launched.iter().map(|l| (l.role, l.agent_id.clone())));
            let out: Vec<Agent> = a.agents.iter().filter(|x| x.state == "launched").cloned().collect();
            if out.is_empty() {
                break;
            }
            for ag in out {
                match script(a, &ag) {
                    Some(v) => {
                        let errs = check(a, &ag.id, &v, root);
                        assert!(errs.is_empty(), "{}: {errs:?}", ag.id);
                        a.deliver(&ag.id, Outcome::Result(v), root);
                    }
                    None => a.deliver(&ag.id, Outcome::Failed("no result".into()), root),
                }
            }
        }
        log
    }
    fn roles(log: &[(Role, String)]) -> Vec<Role> {
        log.iter().map(|x| x.0).collect()
    }
    fn big() -> Budget {
        Budget { agents: 60, tokens: 3_000_000 }
    }

    #[test]
    fn quick_runs_recon_one_wave_one_critic_and_one_verifier_per_candidate() {
        let d = project();
        let mut a = Audit::new("SA-1", 1, Profile::Quick, vec![], "acme/app", "abc123", false, big());
        let log = drive(&mut a, d.path(), |a, ag| {
            Some(match ag.role {
                Role::Recon => recon(ag.recon.as_deref().unwrap(), vec![]),
                Role::Hunter => {
                    // The file-handling unit holds a confirmed candidate, the admin one a lead.
                    let first = &ag.units[0];
                    let u = a.unit(first).unwrap();
                    if s(u, "surface") == "GET /files" { hunt(a, ag, Some(("src-server-files-traversal", "confirmed"))) } else if s(u, "surface").contains("admin") { hunt(a, ag, Some(("src-admin-reset-open", "needs_validation"))) } else { hunt(a, ag, None) }
                }
                Role::Critic => none(),
                Role::Verifier => {
                    let fp = ag.fingerprint.clone().unwrap();
                    let v = if fp.contains("traversal") { "confirmed" } else { "needs_validation" };
                    json!({ "decision": v, "record": record(v, &fp) })
                }
                _ => panic!("quick has no {:?}", ag.role),
            })
        });
        let r = roles(&log);
        // Phase order: the four recon agents together, then the wave, one critic, then the verifiers.
        assert_eq!(&r[..4], &[Role::Recon; 4]);
        let first_hunter = r.iter().position(|x| *x == Role::Hunter).unwrap();
        let critic = r.iter().position(|x| *x == Role::Critic).unwrap();
        assert!(first_hunter == 4 && critic > first_hunter && r[first_hunter..critic].iter().all(|x| *x == Role::Hunter));
        assert_eq!(r[critic + 1..], [Role::Verifier, Role::Verifier]);
        assert!(!r.contains(&Role::FinalCritic) && !r.contains(&Role::FinalVerifier));
        // Hunters own related units: one boundary each in quick.
        assert_eq!(r.iter().filter(|x| **x == Role::Hunter).count(), 3);
        assert_eq!(a.status, "complete");
        assert_eq!(a.phase, Phase::Done);
        let f = a.findings();
        assert_eq!(f.iter().map(|x| s(x, "fingerprint")).collect::<Vec<_>>(), ["src-admin-reset-open", "src-server-files-traversal"]);
        assert_eq!(validate_findings(&Value::Array(f)), Vec::<String>::new());
        // The quick ledger has one coarsened subsystem, and it validates.
        assert!(a.ledger.iter().all(|u| u.pointer("/canonical_refs/subsystem") == Some(&json!(QUICK_SUBSYSTEM))));
        assert_eq!(ledger::validate(&a.ledger_doc()), Vec::<String>::new());
        assert!(a.spent.agents <= a.budget.agents && a.spent.tokens <= a.budget.tokens);
        // A companion class brings its Core discipline, Universal moves and Validation rules.
        let login = a.ledger.iter().find(|u| u["surface"] == "POST /login").unwrap();
        assert_eq!(strs(login, "selected_companion_blocks"), ["WEB-PROTOCOL-AND-AUTH.md#Core discipline", "WEB-PROTOCOL-AND-AUTH.md#Session fixation and invalidation", "WEB-PROTOCOL-AND-AUTH.md#Universal moves", "WEB-PROTOCOL-AND-AUTH.md#Validation rules"]);
        // Every verifier is fresh: it never hunted its candidate, and its check sits beside the hunter's.
        let unit = a.ledger.iter().find(|u| u["surface"] == "GET /files").unwrap();
        let owners: Vec<String> = arr(unit, "local_checks").iter().map(|c| s(c, "agent_id")).collect();
        assert!(owners[0].starts_with("hunter-w1-") && owners[1].starts_with("verifier-"), "{owners:?}");
    }

    #[test]
    fn standard_repeats_waves_until_a_post_wave_and_a_final_clean_critic_find_nothing() {
        let d = project();
        let mut a = Audit::new("SA-2", 2, Profile::Standard, vec![], "acme/app", "abc123", false, big());
        let mut critic_calls = 0;
        let mut replaced = false;
        let log = drive(&mut a, d.path(), |a, ag| {
            Some(match ag.role {
                Role::Recon => recon(ag.recon.as_deref().unwrap(), vec![]),
                Role::Hunter if ag.wave == 1 && a.unit(&ag.units[0]).is_some_and(|u| s(u, "surface") == "GET /files") => hunt(a, ag, Some(("src-server-files-traversal", "confirmed"))),
                Role::Hunter => hunt(a, ag, None),
                Role::Critic => {
                    critic_calls += 1;
                    // The first post-wave critic finds an unmapped route; the second finds nothing.
                    if critic_calls == 1 {
                        let mut m = proposal("GET /export", "exportAll", "ATTACK-CLASSES.md#Feature abuse and data leakage", None, "src/server.js");
                        m["reason"] = json!("The export route has no unit.");
                        json!({ "missing_units": [m], "reassign_ids": [], "reason": "", "resolved_prior_leads": [], "stop": false })
                    } else {
                        none()
                    }
                }
                Role::FinalCritic => none(),
                Role::Verifier => json!({ "decision": "confirmed", "record": record("confirmed", ag.fingerprint.as_deref().unwrap()) }),
                Role::FinalVerifier => {
                    let fp = ag.fingerprint.clone().unwrap();
                    if !replaced {
                        // A material replacement (another severity): a third, fresh verifier must verify it.
                        replaced = true;
                        let mut r = record("confirmed", &fp);
                        r["severity"]["overall_severity"] = json!("medium");
                        r["severity"]["impact"]["score"] = json!("medium");
                        json!({ "decision": "replace", "reason": "Only one directory is reachable.", "record": r })
                    } else {
                        json!({ "decision": "verified", "fingerprint": fp })
                    }
                }
            })
        });
        let r = roles(&log);
        let pos = |role: Role, n: usize| r.iter().enumerate().filter(|(_, x)| **x == role).nth(n).map(|(i, _)| i).unwrap();
        // recon → wave 1 → critic → wave 2 (the missing unit) → critic → final-clean critic → verify → record verification ×2.
        assert!(pos(Role::Critic, 0) < pos(Role::Hunter, 3) && pos(Role::Hunter, 3) < pos(Role::Critic, 1), "{r:?}");
        assert!(pos(Role::Critic, 1) < pos(Role::FinalCritic, 0) && pos(Role::FinalCritic, 0) < pos(Role::Verifier, 0));
        assert_eq!(r.iter().filter(|x| **x == Role::FinalVerifier).count(), 2);
        assert!(a.clean, "the final-clean critic found nothing");
        assert_eq!(a.status, "complete");
        assert_eq!(a.findings()[0]["severity"]["overall_severity"], "medium", "the independently verified replacement is the record");
        assert!(a.ledger.iter().any(|u| u["surface"] == "GET /export" && u["wave"] == 2 && u["status"] == "covered"));
        assert_eq!(ledger::validate(&a.ledger_doc()), Vec::<String>::new());
    }

    #[test]
    fn the_budget_gate_runs_nothing_when_recon_and_the_reserves_dont_fit() {
        let d = project();
        let mut a = Audit::new("SA-3", 3, Profile::Quick, vec![], "acme/app", "abc", false, Budget { agents: 5, tokens: 1_000_000 });
        let log = drive(&mut a, d.path(), |_, _| panic!("no agent may run"));
        assert!(log.is_empty());
        assert_eq!(a.status, "incomplete");
        assert_eq!(a.incomplete_reason.as_deref(), Some("budget_cannot_fund_reconnaissance_and_reserves"));
        assert!(report::report_md(&a, a.spent).contains("budget_cannot_fund_reconnaissance_and_reserves"));
        // 4 recon + 1 critic + 1 verifier is the floor for quick; standard reserves two critics.
        assert!(Audit::new("x", 1, Profile::Quick, vec![], "r", "s", false, Budget { agents: 6, tokens: 4 * 20_000 + 20_000 + 30_000 }).gate());
        assert!(!Audit::new("x", 1, Profile::Standard, vec![], "r", "s", false, Budget { agents: 6, tokens: 1_000_000 }).gate());
    }

    #[test]
    fn units_past_the_hunting_allowance_are_deferred_with_the_reason() {
        let d = project();
        // Recon (4) + critic (1) leave 5: 30 % of them is the validation reserve, so 3 hunters for 4 boundaries.
        let mut a = Audit::new("SA-4", 4, Profile::Quick, vec![], "acme/app", "abc", false, Budget { agents: 10, tokens: 1_000_000 });
        let extra = vec![proposal("GET /health", "none", "ATTACK-CLASSES.md#Obvious things", None, "src/server.js")];
        drive(&mut a, d.path(), |a, ag| {
            Some(match ag.role {
                Role::Recon => recon(ag.recon.as_deref().unwrap(), extra.clone()),
                Role::Hunter => hunt(a, ag, None),
                _ => none(),
            })
        });
        assert_eq!(a.agents.iter().filter(|x| x.role == Role::Hunter).count(), 3);
        let deferred: Vec<&Value> = a.ledger.iter().filter(|u| u["status"] == "deferred").collect();
        assert_eq!(deferred.len(), 1);
        assert_eq!(strs(deferred[0], "unresolved"), ["budget_cannot_reserve_critics_and_validation"]);
        assert!(a.spent.agents <= a.budget.agents);
    }

    #[test]
    fn candidates_the_budget_cant_validate_end_the_run_incomplete_and_are_not_findings() {
        let d = project();
        let mut a = Audit::new("SA-5", 5, Profile::Quick, vec![], "acme/app", "abc", false, Budget { agents: 10, tokens: 1_000_000 });
        drive(&mut a, d.path(), |a, ag| {
            Some(match ag.role {
                Role::Recon => recon(ag.recon.as_deref().unwrap(), vec![]),
                // Every hunter proposes a candidate: more than the validation reserve.
                Role::Hunter => hunt(a, ag, Some((&format!("fp-{}", ag.id), "confirmed"))),
                Role::Critic => none(),
                Role::Verifier => json!({ "decision": "confirmed", "record": record("confirmed", ag.fingerprint.as_deref().unwrap()) }),
                _ => unreachable!(),
            })
        });
        assert_eq!(a.status, "incomplete");
        assert_eq!(a.incomplete_reason.as_deref(), Some("validation_budget_exhausted"));
        let unvalidated: Vec<&Candidate> = a.candidates.iter().filter(|c| c.state == "unvalidated").collect();
        assert!(!unvalidated.is_empty());
        let f: Vec<String> = a.findings().iter().map(|x| s(x, "fingerprint")).collect();
        assert!(unvalidated.iter().all(|c| !f.contains(&c.fingerprint)));
        // Validated in fingerprint order while the budget lasted.
        let mut all: Vec<String> = a.candidates.iter().map(|c| c.fingerprint.clone()).collect();
        all.sort();
        assert_eq!(f, all[..f.len()]);
        let md = report::report_md(&a, a.spent);
        assert!(md.contains("**Candidate validation is incomplete.**") && md.contains(&format!("`{}`", unvalidated[0].fingerprint)));
        assert!(a.spent.agents <= a.budget.agents, "never over a strict budget");
    }

    #[test]
    fn results_are_checked_against_their_phase_contract() {
        let d = project();
        let mut a = Audit::new("SA-6", 6, Profile::Quick, vec![], "acme/app", "abc", false, big());
        let _ = a.next(d.path());
        for k in ["1a", "1b", "1c", "1d"] {
            let v = recon(k, vec![]);
            assert_eq!(check(&a, &format!("recon-{k}"), &v, d.path()), Vec::<String>::new());
            a.deliver(&format!("recon-{k}"), Outcome::Result(v), d.path());
        }
        let _ = a.next(d.path());
        let h = a.agents.iter().find(|x| x.role == Role::Hunter).cloned().unwrap();
        let ok = hunt(&a, &h, Some(("fp-1", "confirmed")));
        assert_eq!(check(&a, &h.id, &ok, d.path()), Vec::<String>::new());
        let mut missing = ok.clone();
        missing["units"] = json!([]);
        assert!(check(&a, &h.id, &missing, d.path()).iter().any(|e| e.contains("is missing (every assigned unit appears exactly once)")));
        let mut local = ok.clone();
        local["units"][0]["checks"][0]["method"] = json!("local");
        assert!(check(&a, &h.id, &local, d.path()).iter().any(|e| e.contains("KOY has no sandbox")));
        let mut other = ok.clone();
        other["units"][0]["checks"][0]["agent_id"] = json!("someone-else");
        assert!(check(&a, &h.id, &other, d.path()).iter().any(|e| e.contains("must be your agent ID")));
        let mut bad = ok.clone();
        bad["candidates"][0]["severity"]["overall_severity"] = json!("critical");
        assert!(check(&a, &h.id, &bad, d.path()).iter().any(|e| e.contains("cannot exceed demonstrated impact")));
        let mut ghost = ok.clone();
        ghost["candidates"][0]["trace"][1]["line"] = json!(400);
        assert!(check(&a, &h.id, &ghost, d.path()).iter().any(|e| e.contains("has 12 lines, not 400")));
        assert!(check(&a, &h.id, &json!([]), d.path())[0].contains("expected an object"));
    }

    #[test]
    fn a_rerun_carries_unchanged_confirmed_records_and_revalidates_changed_ones() {
        let d = project();
        let mut first = Audit::new("SA-7", 7, Profile::Quick, vec![], "acme/app", "abc", false, big());
        drive(&mut first, d.path(), |a, ag| {
            Some(match ag.role {
                Role::Recon => recon(ag.recon.as_deref().unwrap(), vec![]),
                Role::Hunter if a.unit(&ag.units[0]).is_some_and(|u| s(u, "surface") == "GET /files") => hunt(a, ag, Some(("src-server-files-traversal", "confirmed"))),
                Role::Hunter => hunt(a, ag, None),
                Role::Critic => none(),
                _ => json!({ "decision": "confirmed", "record": record("confirmed", ag.fingerprint.as_deref().unwrap()) }),
            })
        });
        let digests: BTreeMap<String, String> = first.cited_files().into_iter().filter_map(|f| digest(d.path(), &f).map(|x| (f, x))).collect();
        let prior = Prior { id: first.id.clone(), ledger: first.ledger.clone(), findings: first.findings(), digests, profile: "quick".into() };
        // Unchanged source: carried — excluded from the hunt, re-verified, its unit owned by that verifier.
        let mut again = Audit::new("SA-8", 8, Profile::Quick, vec![], "acme/app", "def", false, big());
        again.prior = vec![prior.clone()];
        let mut hunted_carried = false;
        drive(&mut again, d.path(), |a, ag| {
            Some(match ag.role {
                Role::Recon => recon(ag.recon.as_deref().unwrap(), vec![]),
                Role::Hunter => {
                    hunted_carried |= ag.brief.contains("src-server-files-traversal — Finding") && ag.units.iter().any(|u| a.unit(u).is_some_and(|x| x.get("koy_carried").is_some()));
                    assert!(ag.brief.contains("DO NOT RE-REPORT") && ag.brief.contains("src-server-files-traversal"));
                    hunt(a, ag, None)
                }
                Role::Critic => none(),
                _ => json!({ "decision": "confirmed", "record": record("confirmed", ag.fingerprint.as_deref().unwrap()) }),
            })
        });
        assert!(!hunted_carried);
        let carried = again.ledger.iter().find(|u| u["prior_status"] == "prior_confirmed_same_source").unwrap();
        assert_eq!(carried["status"], "candidate");
        assert!(s(carried, "agent_id").starts_with("verifier-"));
        assert_eq!(again.findings().len(), 1);
        assert!(again.architecture.contains("carried src-server-files-traversal"));
        // Changed source: a revalidation unit, and no exclusion.
        std::fs::write(d.path().join("src/server.js"), (1..=12).map(|i| format!("changed {i}")).collect::<Vec<_>>().join("\n")).unwrap();
        let mut third = Audit::new("SA-9", 9, Profile::Quick, vec![], "acme/app", "ghi", false, big());
        third.prior = vec![prior];
        let _ = third.next(d.path());
        for k in ["1a", "1b", "1c", "1d"] {
            third.deliver(&format!("recon-{k}"), Outcome::Result(recon(k, vec![])), d.path());
        }
        let _ = third.next(d.path());
        assert!(third.exclusions.is_empty());
        assert!(third.ledger.iter().any(|u| u["prior_status"] == "prior_confirmed_changed_source" && u["status"] == "in_progress"));
    }

    #[test]
    fn a_scoped_run_keeps_what_is_outside_as_out_of_scope() {
        let d = project();
        let mut a = Audit::new("SA-10", 10, Profile::Quick, vec!["src/auth.js".into()], "acme/app", "abc", false, big());
        drive(&mut a, d.path(), |a, ag| {
            Some(match ag.role {
                Role::Recon => recon(ag.recon.as_deref().unwrap(), vec![]),
                Role::Hunter => hunt(a, ag, None),
                _ => none(),
            })
        });
        let st: BTreeMap<String, String> = a.ledger.iter().map(|u| (s(u, "surface"), s(u, "status"))).collect();
        assert_eq!(st["POST /login"], "covered");
        assert_eq!(st["GET /files"], "out_of_scope");
        let md = report::report_md(&a, a.spent);
        assert!(md.contains("> This is a partial pass (a quick run, a scoped run)."));
    }

    #[test]
    fn the_reports_come_from_the_final_records() {
        let d = project();
        let mut a = Audit::new("SA-11", 11, Profile::Quick, vec![], "acme/app", "abc123", true, big());
        drive(&mut a, d.path(), |a, ag| {
            Some(match ag.role {
                Role::Recon => recon(ag.recon.as_deref().unwrap(), vec![]),
                Role::Hunter => {
                    let u = a.unit(&ag.units[0]).unwrap();
                    match s(u, "surface").as_str() {
                        "GET /files" => hunt(a, ag, Some(("src-server-files-traversal", "confirmed"))),
                        "POST /admin/reset" => hunt(a, ag, Some(("src-admin-reset-open", "needs_validation"))),
                        _ => hunt(a, ag, None),
                    }
                }
                Role::Critic => none(),
                _ => {
                    let fp = ag.fingerprint.clone().unwrap();
                    let v = if fp.contains("admin") { "needs_validation" } else { "confirmed" };
                    json!({ "decision": v, "record": record(v, &fp) })
                }
            })
        });
        let md = report::report_md(&a, a.spent);
        for want in [
            "# Security audit SA-11 — acme/app",
            "- Profile: **quick**",
            "with uncommitted changes in the worktree",
            "KOY has no OS-enforced sandbox, so no target code ran",
            "- Prior runs: none — this is the repository's first coverage ledger",
            "> This is a partial pass (a quick run).",
            "1 confirmed: 1 high; 1 lead need validation.",
            "| high | Finding src-server-files-traversal | Only uploads are served. | package.json is returned. |",
            "- Smallest fix: Resolve inside uploads. Regression test: a traversal answers 404.",
            "| Lead src-admin-reset-open | `src/server.js:4` | Whether the proxy blocks /admin isn't in the repository. | — | The owner checks the proxy rules. |",
            "- Set a body size limit.",
            "3 unit(s): 1 covered, 2 candidate, 0 blocked, 0 deferred",
        ] {
            assert!(md.contains(want), "missing {want:?} in\n{md}");
        }
        assert!(!md.contains("rejected"), "rejected records are not findings");
        let detail = report::detail_md(&a);
        assert!(detail.contains("## high — Finding src-server-files-traversal") && detail.contains("1. entrypoint `src/server.js:2`") && detail.contains("```\n../package.json\n```"));
        assert!(!detail.contains("Lead src-admin-reset-open"), "only confirmed medium and above");
        let nv = report::needs_validation_md(&a);
        assert!(nv.contains("## Lead src-admin-reset-open") && nv.contains("**Owner check**: The owner checks the proxy rules.") && !nv.contains("overall_severity") && !nv.contains("| high"));
        let files = outputs(&mut a, json!({ "run_id": "SA-11" }));
        let names: Vec<&str> = files.iter().map(|f| f.0.as_str()).collect();
        assert_eq!(names, ["run-metadata.json", "architecture.md", "coverage-ledger.json", "findings.json", "REPORT.md", "FINDINGS-DETAIL.md", "NEEDS-VALIDATION.md"]);
        assert_eq!(serde_json::from_str::<Value>(&files[0].1).unwrap()["run_status"], "complete");
        assert_eq!(validate_findings(&serde_json::from_str(&files[3].1).unwrap()), Vec::<String>::new());
        assert_eq!(ledger::validate(&serde_json::from_str(&files[2].1).unwrap()), Vec::<String>::new());
    }

    #[test]
    fn the_estimate_counts_agents_and_tokens_from_the_layout() {
        let d = project();
        let q = estimate(d.path(), Profile::Quick, &[]);
        // express → WEB-PROTOCOL-AND-AUTH; package.json → SUPPLY-CHAIN: 4 core classes + 2.
        assert_eq!((q.units, q.hunters, q.recon, q.critics, q.verifiers), (6, 2, 4, 1, 2));
        assert_eq!(q.agents, 9);
        assert_eq!(q.tokens, 4 * 20_000 + 2 * 45_000 + 20_000 + 2 * 30_000);
        let s = estimate(d.path(), Profile::Standard, &[]);
        assert!(s.agents > q.agents && s.tokens > q.tokens && s.waves == 2 && s.critics == 3);
        // The estimate is a budget the gate accepts.
        assert!(Audit::new("x", 1, Profile::Quick, vec![], "r", "s", false, Budget { agents: q.agents, tokens: q.tokens }).gate());
        assert!(Audit::new("x", 1, Profile::Standard, vec![], "r", "s", false, Budget { agents: s.agents, tokens: s.tokens }).gate());
    }

    #[test]
    fn blocks_are_copied_verbatim_by_class_name_or_section() {
        let b = block("ATTACK-CLASSES.md#Injection").unwrap();
        assert!(b.starts_with("**Injection**") && b.contains("Look for injection into secondary systems") && !b.contains("**Access control**"));
        let c = block("AI-AND-LLM.md#Core discipline").unwrap();
        assert!(c.contains("Prompt injection alone is not a finding.") && !c.contains("## Context"));
        assert!(block("WEB-PROTOCOL-AND-AUTH.md#Validation rules").unwrap().starts_with("## Validation rules"));
        assert!(block("WEB-PROTOCOL-AND-AUTH.md#Nope").is_none() && block("NOPE.md#Injection").is_none());
        assert!(class_names("ATTACK-CLASSES").contains(&"Obvious things".to_string()));
    }
}
