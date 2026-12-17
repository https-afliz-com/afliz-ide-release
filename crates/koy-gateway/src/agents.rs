//! The agent roster (PRD-04): one agent per job — the Orchestrator (chat), KOY's own agents and the AI Harness library,
//! or the project's `koy.yaml`. Routing profiles are editable per agent; library agents are added and removed here.
//! With no folder open, Manage Agents shows and edits the defaults every project starts from.

use crate::context::Ctx;
use crate::errors::{bad_request, conflict, forbidden, not_found, ApiResult};
use crate::events::EventMeta;
use crate::project::Rt;
use crate::types::*;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::sync::LazyLock;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HarnessTemplateVariant {
    pub team: String,
    pub source: String,
    pub description: String,
    pub template: String,
    pub rules: Vec<String>,
    pub when_to_use: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HarnessAgent {
    pub key: String,
    pub name: String,
    pub icon: String,
    pub team: String,
    pub description: String,
    pub template: String,
    pub rules: Vec<String>,
    pub when_to_use: Vec<String>,
    pub read_only: bool,
    pub tools: Vec<String>,
    pub profile: String,
    pub requires: Vec<String>,
    pub source: String,
    pub core: bool,
    pub legacy: Vec<String>,
    pub variants: Vec<HarnessTemplateVariant>,
    pub duplicates: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Harness {
    pub version: String,
    pub commit: Option<String>,
    pub branch: Option<String>,
    pub repo: Option<String>,
    #[serde(rename = "syncedAt")]
    pub synced_at: String,
    pub license: String,
    pub teams: Vec<Value>,
    pub agents: Vec<HarnessAgent>,
    pub skills: Vec<Value>,
    pub notes: Vec<String>,
}
pub static HARNESS: LazyLock<Harness> = LazyLock::new(|| serde_json::from_str(include_str!("../data/harness.json")).unwrap());

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Intro {
    description: String,
    when_to_use: Vec<String>,
}
#[derive(Debug, Clone, Deserialize)]
struct Briefs {
    briefs: HashMap<String, String>,
    intros: HashMap<String, Intro>,
}
static BRIEFS: LazyLock<Briefs> = LazyLock::new(|| serde_json::from_str(include_str!("../data/agent-briefs.json")).unwrap());

#[derive(Debug, Clone)]
pub struct RosterEntry {
    pub key: String,
    pub name: String,
    pub role: String,
    pub icon: String,
    pub tool_permissions: Vec<String>,
    pub profile: String,
    pub source: String,
    pub team: Option<String>,
    pub read_only: bool,
    pub requires: Vec<String>,
    /// Earlier keys for the same agent: old tasks and settings still resolve.
    pub aliases: Vec<String>,
    /// Instructions the runner gives this agent (the harness template and rules).
    pub brief: Option<String>,
    /// Agents that may only write certain files.
    pub write_scope: Option<Vec<String>>,
    pub parent: Option<String>,
}

/// Task statuses that still need the agent that runs them.
const ACTIVE: &[&str] = &["queued", "running", "awaiting-approval", "paused", "recovery-required"];

/// The documents Explore keeps up to date: the product (PRD) and technical (TRD) requirements.
pub const PRD_DOC: &str = "docs/PRD.md";
pub const TRD_DOC: &str = "docs/TRD.md";
/// Older projects' single requirements document (Explore moves it into the PRD and TRD).
pub const REQUIREMENTS_DOC: &str = "docs/REQUIREMENTS.md";
pub const EXPLORE_DOCS: &[&str] = &[PRD_DOC, TRD_DOC, REQUIREMENTS_DOC];
/// Quality's stub data for the test cases — used to run them, never committed (git-ignored).
pub const STUB_DATA_DIR: &str = "test/stub-data";

fn write_scope(key: &str) -> Option<Vec<String>> {
    let v: &[&str] = match key {
        "explore" => EXPLORE_DOCS,
        // Quality owns the system and system-integration tests (unit tests are Implement's). In package.json, only the scripts
        // that run them (the runner checks).
        "quality" => &["test/system/**", "test/integration/**", "tests/system/**", "tests/integration/**", "e2e/**", "**/*.e2e.*", "**/*.system.test.*", "**/*.integration.test.*", "test/stub-data/**", ".gitignore", "playwright.config.*", "package.json"],
        "po" => &["docs/BACKLOG.md"],
        "ba" => &[PRD_DOC, "docs/mockups/**"],
        "uiux" => &["docs/mockups/**", "docs/design/**", "docs/UX.md"],
        "incident" => &["docs/incidents/**"],
        _ => return None,
    };
    Some(v.iter().map(|s| s.to_string()).collect())
}

/// A harness agent as KOY presents it: KOY's own description and when-to-use.
fn koy(h: &HarnessAgent) -> HarnessAgent {
    let mut a = h.clone();
    if let Some(i) = BRIEFS.intros.get(&h.key) {
        a.description = i.description.clone();
        a.when_to_use = i.when_to_use.clone();
    }
    a
}
fn entry(raw: &HarnessAgent) -> RosterEntry {
    let h = koy(raw);
    let mut brief = vec![format!("You are the \"{}\" agent. {}", h.name, h.description)];
    if let Some(b) = BRIEFS.briefs.get(&h.key) {
        brief.push(b.clone());
    } else if !h.template.is_empty() {
        brief.push(format!("Your instructions (skip any [bracketed] field that doesn't apply):\n{}", h.template));
    }
    if !h.requires.is_empty() {
        brief.push(format!("You only have the tools listed in the system message — not {}. Where the job needs those, write down what should be done in your finish summary.", h.requires.join(", ")));
    }
    RosterEntry {
        key: h.key.clone(),
        name: h.name.clone(),
        role: h.description.clone(),
        icon: h.icon.clone(),
        tool_permissions: h.tools.clone(),
        profile: h.profile.clone(),
        source: "harness".into(),
        team: Some(h.team.clone()),
        read_only: h.read_only,
        requires: h.requires.clone(),
        aliases: h.legacy.clone(),
        brief: Some(crate::util::take(&brief.join("\n\n"), 6000).to_string()),
        write_scope: write_scope(&h.key),
        parent: h.parent.clone(),
    }
}

/// The Orchestrator: the agent you talk to (the chat). Its routing profile picks the chat's model.
pub fn orchestrator() -> RosterEntry {
    RosterEntry {
        key: "orchestrator".into(),
        name: "Orchestrator".into(),
        icon: "target".into(),
        source: "core".into(),
        read_only: true,
        profile: "auto".into(),
        aliases: vec![],
        role: "Talks with you in chat, works out what you need, plans it, and hands the work to the other agents — Explore, Implement, Troubleshooter, Quality, AIOps — then reports back. The advisor over every agent and sub-agent: when a task fails or is blocked, it finds out why and the root cause (reading the project and the web) and tells the agent another way to try.".into(),
        tool_permissions: ["chat", "delegate", "plan", "fs:read", "web:read (Browser connector)"].iter().map(|s| s.to_string()).collect(),
        team: None,
        requires: vec![],
        brief: None,
        write_scope: None,
        parent: None,
    }
}

struct KoyDef {
    key: &'static str,
    name: &'static str,
    icon: &'static str,
    profile: &'static str,
    read_only: bool,
    tools: &'static [&'static str],
    merges: &'static [&'static str],
    parent: Option<&'static str>,
}
const KOY_DEFS: &[KoyDef] = &[
    KoyDef { key: "explore", name: "Explore", icon: "search", profile: "reliable", read_only: false, tools: &["fs:read", "fs:write (requirements doc)", "shell:allowlisted"], merges: &["requirements", "tasks", "plan"], parent: None },
    KoyDef { key: "troubleshoot", name: "Troubleshooter", icon: "tool", profile: "performance", read_only: false, tools: &["fs:read", "fs:write", "shell:allowlisted"], merges: &["fix"], parent: None },
    KoyDef { key: "quality", name: "Quality", icon: "circle-check", profile: "auto", read_only: false, tools: &["fs:read", "fs:write (system and integration tests, stub data)", "logs:read (error logs, warnings, incidents, CI)", "shell:allowlisted"], merges: &["verify", "review", "perf"], parent: None },
    KoyDef { key: "aiops", name: "AIOps", icon: "rocket", profile: "auto", read_only: true, tools: &["fs:read", "shell:allowlisted"], merges: &["pr", "notify", "configure"], parent: None },
];
/// Sub-agents (on demand; they leave the roster with their parent).
const SUB_DEFS: &[KoyDef] = &[
    KoyDef { key: "analytics", name: "Analytics", icon: "chart-bar", profile: "reliable", read_only: true, tools: &["fs:read"], merges: &[], parent: Some("explore") },
    KoyDef { key: "research", name: "Researcher", icon: "telescope", profile: "reliable", read_only: true, tools: &["fs:read", "web:read (Browser connector)"], merges: &[], parent: Some("explore") },
    KoyDef { key: "po", name: "Product Owner", icon: "compass", profile: "reliable", read_only: false, tools: &["fs:read", "fs:write (backlog)"], merges: &[], parent: Some("explore") },
    KoyDef { key: "ba", name: "Business Analyst", icon: "notes", profile: "reliable", read_only: false, tools: &["fs:read", "fs:write (PRD stories, mockups)"], merges: &[], parent: Some("explore") },
    KoyDef { key: "uiux", name: "UI/UX Designer", icon: "palette", profile: "reliable", read_only: false, tools: &["fs:read", "fs:write (mockups, design notes)"], merges: &[], parent: Some("explore") },
    KoyDef { key: "frontend", name: "Frontend", icon: "device-desktop", profile: "balanced", read_only: false, tools: &["fs:read", "fs:write", "shell:allowlisted"], merges: &[], parent: Some("implement") },
    KoyDef { key: "backend", name: "Backend", icon: "settings", profile: "balanced", read_only: false, tools: &["fs:read", "fs:write", "shell:allowlisted"], merges: &[], parent: Some("implement") },
    KoyDef { key: "database", name: "Database", icon: "database", profile: "balanced", read_only: false, tools: &["fs:read", "fs:write", "shell:allowlisted"], merges: &[], parent: Some("implement") },
    KoyDef { key: "github", name: "GitHub Agent", icon: "brand-github", profile: "auto", read_only: true, tools: &["github:read (issues, Dependabot, CI)", "github:issues (reports)"], merges: &[], parent: Some("aiops") },
    KoyDef { key: "monitor", name: "Monitor", icon: "chart-line", profile: "auto", read_only: true, tools: &["watch:koy", "watch:app (health URL, log file)", "watch:ci"], merges: &[], parent: Some("aiops") },
    KoyDef { key: "incident", name: "Incident Manager", icon: "alert-triangle", profile: "reliable", read_only: false, tools: &["fs:read", "fs:write (incident reports)"], merges: &[], parent: Some("aiops") },
    // Source-first: it reads the code and runs none of it (KOY has no enforced sandbox — security::source_command).
    KoyDef { key: "cybersecurity", name: "CyberSecurity", icon: "shield", profile: "reliable", read_only: true, tools: &["fs:read", "shell:source-only (git, ls, cat, npm audit — never the project's own code)"], merges: &[], parent: Some("aiops") },
];

fn harness(k: &str) -> Option<&'static HarnessAgent> {
    HARNESS.agents.iter().find(|a| a.key == k)
}
fn koy_agent(d: &KoyDef, core: bool) -> HarnessAgent {
    let mut legacy: Vec<String> = vec![];
    let mut push = |x: &str| {
        if !legacy.iter().any(|l| l == x) {
            legacy.push(x.to_string());
        }
    };
    for l in harness(d.key).map(|h| h.legacy.clone()).unwrap_or_default() {
        push(&l);
    }
    for m in d.merges {
        push(m);
    }
    for m in d.merges {
        for l in harness(m).map(|h| h.legacy.clone()).unwrap_or_default() {
            push(&l);
        }
    }
    let intro = BRIEFS.intros.get(d.key);
    HarnessAgent {
        key: d.key.into(),
        name: d.name.into(),
        icon: d.icon.into(),
        team: "koy".into(),
        read_only: d.read_only,
        parent: d.parent.map(str::to_string),
        tools: d.tools.iter().map(|s| s.to_string()).collect(),
        profile: d.profile.into(),
        requires: vec![],
        source: "KOY IDE 2".into(),
        core,
        legacy,
        variants: vec![],
        duplicates: vec![],
        description: intro.map(|i| i.description.clone()).unwrap_or_default(),
        template: String::new(),
        rules: vec![],
        when_to_use: intro.map(|i| i.when_to_use.clone()).unwrap_or_default(),
    }
}

pub static KOY_AGENTS: LazyLock<Vec<HarnessAgent>> = LazyLock::new(|| KOY_DEFS.iter().map(|d| koy_agent(d, true)).collect());
/// Every library agent, in roster order: Explore, Implement, Troubleshooter, Quality, AIOps — the rest on demand.
pub static LIBRARY: LazyLock<Vec<HarnessAgent>> = LazyLock::new(|| {
    let merged: Vec<&str> = KOY_DEFS.iter().flat_map(|d| d.merges.iter().copied()).collect();
    let mut out = vec![KOY_AGENTS[0].clone()];
    out.extend(HARNESS.agents.iter().filter(|h| h.key == "implement").cloned());
    out.extend(KOY_AGENTS[1..].iter().cloned());
    out.extend(
        HARNESS
            .agents
            .iter()
            .filter(|h| !merged.contains(&h.key.as_str()) && !KOY_AGENTS.iter().any(|k| k.key == h.key) && h.key != "implement")
            .map(|h| HarnessAgent { core: false, ..h.clone() }),
    );
    out.extend(SUB_DEFS.iter().map(|d| koy_agent(d, false)));
    out
});

/// Library key for a stored key, following renames (h1-explore → explore, coder → implement).
pub fn canonical(k: &str) -> String {
    LIBRARY.iter().find(|a| a.key == k || a.legacy.iter().any(|l| l == k)).map(|a| a.key.clone()).unwrap_or_else(|| k.to_string())
}

fn signed_ok(ctx: &Ctx, k: &str) -> bool {
    crate::signature::signed_agent_scope(k).is_none_or(|s| ctx.signature.has(s))
}

/// The roster's own data: this project's, or the defaults (Manage Agents with no folder open).
fn read_d<R>(ctx: &Ctx, rt: Option<&Rt>, f: impl FnOnce(Option<&Vec<String>>, Option<&Vec<String>>, &BTreeMap<String, String>) -> R) -> R {
    match rt {
        Some(rt) => rt.store.read(|d| f(d.harness_agents.as_ref(), d.koy_agents_added.as_ref(), &d.agent_profiles)),
        None => ctx.global.read(|g| {
            let def = g.agent_defaults.clone().unwrap_or_default();
            f(def.harness_agents.as_ref(), def.koy_agents_added.as_ref(), &def.agent_profiles)
        }),
    }
}
fn write_d<R>(ctx: &Ctx, rt: Option<&Rt>, f: impl FnOnce(&mut Option<Vec<String>>, &mut Option<Vec<String>>, &mut BTreeMap<String, String>) -> R) -> R {
    match rt {
        Some(rt) => rt.store.write(|d| f(&mut d.harness_agents, &mut d.koy_agents_added, &mut d.agent_profiles)),
        None => ctx.global.write(|g| {
            let def = g.agent_defaults.get_or_insert_with(Default::default);
            f(&mut def.harness_agents, &mut def.koy_agents_added, &mut def.agent_profiles)
        }),
    }
}

/// Library agents in this roster (a new project starts from the defaults, else the core jobs; old keys migrate).
fn enabled(ctx: &Ctx, rt: Option<&Rt>) -> Vec<String> {
    let defaults = if rt.is_some() { ctx.global.read(|g| g.agent_defaults.as_ref().and_then(|d| d.harness_agents.clone())) } else { None };
    let (cur, changed) = {
        let (h, added, _) = read_d(ctx, rt, |h, a, p| (h.cloned(), a.cloned(), p.clone()));
        let mut h = h;
        let mut added = added;
        let mut changed = false;
        if h.is_none() {
            h = Some(defaults.unwrap_or_else(|| LIBRARY.iter().filter(|a| a.core).map(|a| a.key.clone()).collect()));
            added = Some(KOY_AGENTS.iter().map(|a| a.key.clone()).collect());
            changed = true;
        }
        let mut h = h.unwrap();
        // KOY's own agents join existing rosters once (you can remove them; they don't come back).
        let added_v = added.clone().unwrap_or_default();
        let fresh: Vec<String> = KOY_AGENTS.iter().map(|a| a.key.clone()).filter(|k| !added_v.contains(k)).collect();
        if !fresh.is_empty() {
            for f in &fresh {
                if !h.contains(f) {
                    h.push(f.clone());
                }
            }
            let mut a = added_v;
            a.extend(fresh);
            added = Some(a);
            changed = true;
        } else {
            let mut next: Vec<String> = vec![];
            for k in h.iter().map(|k| canonical(k)) {
                if LIBRARY.iter().any(|a| a.key == k) && !next.contains(&k) {
                    next.push(k);
                }
            }
            if next != h {
                h = next;
                changed = true;
            }
        }
        ((h, added), changed)
    };
    if changed {
        let (h, added) = cur.clone();
        write_d(ctx, rt, |hh, aa, _| {
            *hh = Some(h);
            if added.is_some() {
                *aa = added;
            }
        });
    }
    cur.0
}

fn yaml_agents(rt: Option<&Rt>) -> Vec<RosterEntry> {
    let Some(rt) = rt else { return vec![] };
    let Some(doc) = std::fs::read_to_string(rt.root().join("koy.yaml")).ok().and_then(|s| serde_yaml::from_str::<Value>(&s).ok()) else { return vec![] };
    doc["agents"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter(|a| crate::util::truthy(&a["key"]) && crate::util::truthy(&a["name"]))
        .map(|a| RosterEntry {
            key: crate::util::js_str(&a["key"]),
            name: crate::util::js_str(&a["name"]),
            role: crate::util::js_str(&a["role"]),
            icon: a["icon"].as_str().map(str::to_string).unwrap_or_else(|| "◈".into()),
            tool_permissions: a["tools"].as_array().map(|t| t.iter().map(crate::util::js_str).collect()).unwrap_or_default(),
            profile: a["profile"].as_str().filter(|p| PROFILE_KEYS.contains(p)).unwrap_or("balanced").into(),
            source: "koy.yaml".into(),
            team: None,
            read_only: false,
            requires: vec![],
            aliases: vec![],
            brief: None,
            write_scope: None,
            parent: None,
        })
        .collect()
}

/// Refuse work for an agent this computer may not use: the Afliz-only agents need the Afliz signature, and the
/// Analytics agent answers only the afliz CLI.
pub fn require_allowed(ctx: &Ctx, key: &str, client: Option<&str>) -> ApiResult<()> {
    let k = canonical(key);
    let Some(scope) = crate::signature::signed_agent_scope(&k) else {
        if LIBRARY.iter().find(|a| a.key == k).is_some_and(|a| a.parent.is_some()) {
            crate::account::require_subagent(ctx, &k)?;
        }
        return Ok(());
    };
    if !ctx.signature.has(scope) {
        return Err(forbidden(
            "AFLIZ_SIGNATURE_REQUIRED",
            format!("The {} is for Afliz's own development — it needs the Afliz business signature on this computer", if k == "analytics" { "Analytics agent" } else { "Researcher" }),
        ));
    }
    if k == "analytics" && client != Some("cli") {
        return Err(forbidden("CLI_ONLY", "The Analytics agent runs only from the afliz CLI (afliz analytics …)"));
    }
    Ok(())
}

/// Agents a project setting brings in: with the Monitor on (koy.yaml → monitor.enabled) AIOps' Monitor and Incident
/// Manager are on the team — whether or not an incident ran yet, and whatever the roster had — when the plan includes them.
fn from_settings(ctx: &Ctx, rt: Option<&Rt>) -> Vec<String> {
    let Some(rt) = rt else { return vec![] };
    if !crate::monitor::config(rt).enabled {
        return vec![];
    }
    let subs: Vec<String> = ["monitor", "incident"].into_iter().filter(|k| crate::account::require_subagent(ctx, k).is_ok()).map(str::to_string).collect();
    if subs.is_empty() {
        return vec![];
    }
    std::iter::once("aiops".to_string()).chain(subs).collect()
}

pub fn roster(ctx: &Ctx, rt: Option<&Rt>) -> Vec<RosterEntry> {
    let yaml = yaml_agents(rt);
    if HARNESS.agents.is_empty() {
        let mut out = vec![orchestrator()];
        out.extend(yaml);
        out.extend(crate::seed::DEFAULT_AGENTS.iter().map(|a| RosterEntry {
            key: a.key.into(), name: a.name.into(), role: a.role.into(), icon: a.icon.into(), tool_permissions: a.tools.iter().map(|s| s.to_string()).collect(),
            profile: a.profile.into(), source: "core".into(), team: None, read_only: false, requires: vec![], aliases: vec![], brief: None, write_scope: None, parent: None,
        }));
        return out;
    }
    let mut on = enabled(ctx, rt);
    for k in from_settings(ctx, rt) {
        if !on.contains(&k) {
            on.push(k);
        }
    }
    // Library order, whatever order they were added in.
    let lib: Vec<RosterEntry> = LIBRARY.iter().filter(|a| on.contains(&a.key) && signed_ok(ctx, &a.key) && !yaml.iter().any(|y| y.key == a.key)).map(entry).collect();
    // Sub-agents follow their parent (and need it in the roster).
    let mut ordered = vec![orchestrator()];
    for a in lib.iter().filter(|a| a.parent.is_none()) {
        ordered.push(a.clone());
        ordered.extend(lib.iter().filter(|s| s.parent.as_deref() == Some(&a.key)).cloned());
    }
    ordered.extend(yaml);
    ordered
}

pub fn find(ctx: &Ctx, rt: Option<&Rt>, key_or_name: &str) -> Option<RosterEntry> {
    let n = key_or_name.to_lowercase();
    roster(ctx, rt).into_iter().find(|a| a.key.to_lowercase() == n || a.name.to_lowercase() == n || a.aliases.contains(&n))
}

pub fn profile_of(ctx: &Ctx, rt: Option<&Rt>, a: &RosterEntry) -> String {
    let pick = |p: &BTreeMap<String, String>| p.get(&a.key).cloned().or_else(|| a.aliases.iter().find_map(|k| p.get(k).cloned()));
    // This project's choice, else the default from Manage Agents with no folder open, else the agent's own.
    let own = read_d(ctx, rt, |_, _, p| pick(p));
    own.or_else(|| if rt.is_some() { read_d(ctx, None, |_, _, p| pick(p)) } else { None }).unwrap_or_else(|| a.profile.clone())
}

pub fn list(ctx: &Ctx, rt: Option<&Rt>) -> Vec<Value> {
    let tasks: Vec<Task> = rt.map(|r| r.store.read(|d| d.tasks.clone())).unwrap_or_default();
    let trust = rt.and_then(|r| crate::trust::get(ctx, r));
    roster(ctx, rt)
        .into_iter()
        .map(|a| {
            let profile = profile_of(ctx, rt, &a);
            let keys: Vec<&str> = std::iter::once(a.key.as_str()).chain(a.aliases.iter().map(String::as_str)).collect();
            let mine: Vec<&Task> = tasks.iter().filter(|t| keys.contains(&t.role.as_str())).collect();
            let running = mine.iter().find(|t| t.status == "running");
            let blocked = mine.iter().find(|t| ["awaiting-approval", "recovery-required", "paused", "failed"].contains(&t.status.as_str()));
            let resolution = resolution_of(ctx, &a, &profile, trust.as_ref());
            let route = route_of(ctx, &a, &profile, trust.as_ref());
            let mut v = json!({
                "key": a.key, "name": a.name, "role": a.role, "icon": a.icon, "toolPermissions": a.tool_permissions, "profile": profile, "resolution": resolution, "route": route,
                "currentAction": running.or(blocked).map(|t| t.goal.clone()), "state": if running.is_some() { "working" } else if blocked.is_some() { "blocked" } else { "idle" },
                "source": a.source, "team": a.team, "readOnly": a.read_only, "requires": a.requires, "parent": a.parent,
            });
            if let Some(w) = &a.write_scope {
                v["writeScope"] = json!(w);
            }
            v
        })
        .collect()
}

pub fn set_profile(ctx: &Ctx, rt: Option<&Rt>, key: &str, profile: &str) -> ApiResult<Value> {
    let a = find(ctx, rt, key).ok_or_else(|| not_found("Agent", key))?;
    if !PROFILE_KEYS.contains(&profile) {
        return Err(bad_request("BAD_PROFILE", "Unknown routing profile"));
    }
    write_d(ctx, rt, |_, _, p| p.insert(a.key.clone(), profile.into()));
    Ok(list(ctx, rt).into_iter().find(|x| x["key"] == a.key.as_str()).unwrap_or(Value::Null))
}

/// The AI Harness library with what this project uses.
pub fn library(ctx: &Ctx, rt: Option<&Rt>) -> Value {
    let on: Vec<String> = roster(ctx, rt).into_iter().map(|a| a.key).collect();
    let agents: Vec<Value> = LIBRARY
        .iter()
        .filter(|a| signed_ok(ctx, &a.key))
        .map(|a| {
            let mut v = serde_json::to_value(koy(a)).unwrap();
            v["enabled"] = json!(on.contains(&a.key));
            v
        })
        .collect();
    let plans = crate::loops::plan_agents;
    json!({
        "version": HARNESS.version, "commit": HARNESS.commit, "branch": HARNESS.branch, "repo": HARNESS.repo, "syncedAt": HARNESS.synced_at, "license": HARNESS.license,
        "teams": HARNESS.teams, "agents": agents,
        "loops": [{
            "key": "troubleshoot", "name": "troubleshoot", "command": "/troubleshoot", "description": "Scan this project (or collect a GitHub issue and its CI logs) → locate → diagnose → fix → verify → report",
            "outcome": "A reviewed fix, and a comment on the issue", "chain": ["scan or collect", "locate", "diagnose (Troubleshooter)", "fix", "verify", "report"],
            "whenToRun": ["Something is broken — checks fail, or you want a health check", "A CI failure or user feedback was filed as a GitHub issue (label koy-troubleshoot)"],
            "options": [{ "flag": "--issue", "value": "n", "description": "Issue number" }, { "flag": "--repo", "value": "owner/repo", "description": "Repository (default: the project's GitHub remote)" }, { "flag": "--max-fix-rounds", "value": "n", "description": "Fix → verify rounds before giving up (default 3)" }],
            "source": "KOY IDE 2", "agents": plans("troubleshoot"),
        }, {
            "key": "improve", "name": "improve", "command": "/improve",
            "description": "Collect usage (only with consent) and GitHub issues and vulnerabilities (AIOps › GitHub Agent) → Explore's sub-agents: Analytics → Researcher (the web) → Product Owner (ranked backlog) → Business Analyst (PRD stories and mockups) → fix the low-risk items (Troubleshooter) → check (Quality) → report (GitHub Agent)",
            "outcome": "docs/BACKLOG.md, PRD proposals and mockups for you to approve; low-risk fixes committed",
            "chain": ["collect usage (Analytics)", "collect issues & vulnerabilities (GitHub Agent)", "analyze (Analytics)", "research (Researcher)", "rank (Product Owner)", "specify (Business Analyst)", "fix low-risk (Troubleshooter)", "check (Quality)", "report (GitHub Agent)"],
            "whenToRun": ["Any time you want the agents to look for what to improve next", "On a schedule, once you set one (koy.yaml → loops → improve → schedule)"],
            "options": [{ "flag": "--auto-merge", "value": "on|off", "description": "Commit low-risk fixes that pass the checks without waiting for you (default on)" }, { "flag": "--github", "value": "on|off", "description": "Keep the backlog issue on GitHub up to date (default on when signed in)" }],
            "source": "KOY IDE 2", "agents": plans("improve"),
        }],
        "skills": skills(), "notes": HARNESS.notes,
    })
}

/// The AI Harness skills, with KOY's own security-review: CyberSecurity's method (security::review_skill). It replaces
/// the harness skill of that key here, so a harness sync doesn't bring the old one back.
pub fn skills() -> Vec<Value> {
    HARNESS
        .skills
        .iter()
        .map(|s| {
            let mut s = s.clone();
            if s["key"] == "security-review" {
                s["body"] = json!(crate::security::review_skill());
                s["source"] = json!("KOY IDE 2");
                s["variants"] = json!([]);
                s["duplicates"] = json!([]);
            }
            s
        })
        .collect()
}

/// Add a library agent to the roster, or remove it (not while one of its tasks is still in progress).
pub fn set_enabled(ctx: &Ctx, rt: Option<&Rt>, key: &str, on: bool) -> ApiResult<Value> {
    let k = canonical(key);
    if k == "orchestrator" {
        return Err(bad_request("ORCHESTRATOR_FIXED", "The Orchestrator is always in the roster — it is the agent you talk to"));
    }
    let lib = LIBRARY.iter().find(|a| a.key == k).filter(|_| !on || signed_ok(ctx, &k)).ok_or_else(|| not_found("Agent", key))?;
    let mut list = enabled(ctx, rt);
    if on {
        if lib.parent.is_some() {
            crate::account::require_subagent(ctx, &k)?; // sub-agents: two when signed in, all with KOY Pro
        }
        if let Some(p) = &lib.parent {
            if !list.contains(p) {
                list.push(p.clone()); // a sub-agent works for its parent
            }
        }
        if !list.contains(&k) {
            list.push(k.clone());
        }
    } else {
        // A parent leaves with its sub-agents (none of them may be busy).
        let mut going = vec![lib.clone()];
        going.extend(LIBRARY.iter().filter(|a| a.parent.as_deref() == Some(&k) && list.contains(&a.key)).cloned());
        let tasks: Vec<Task> = rt.map(|r| r.store.read(|d| d.tasks.clone())).unwrap_or_default();
        let runs: Vec<LoopRun> = rt.map(|r| r.store.read(|d| d.loop_runs().to_vec())).unwrap_or_default();
        for g in &going {
            let busy: Vec<&Task> = tasks.iter().filter(|t| (t.role == g.key || g.legacy.contains(&t.role)) && ACTIVE.contains(&t.status.as_str())).collect();
            if !busy.is_empty() {
                return Err(conflict(
                    "AGENT_BUSY",
                    format!("{} still has {} task(s) in progress ({}) — finish or cancel them first", g.name, busy.len(), busy.iter().map(|t| t.id.clone()).collect::<Vec<_>>().join(", ")),
                ));
            }
            if let Some(l) = runs.iter().find(|r| ["running", "awaiting-input"].contains(&r.status.as_str()) && crate::loops::plan_agents(&r.loop_key).contains(&g.key)) {
                return Err(conflict("AGENT_BUSY", format!("{} is part of the running loop {} ({}) — finish or cancel it first", g.name, l.id, l.command)));
            }
        }
        list.retain(|x| !going.iter().any(|g| &g.key == x));
    }
    write_d(ctx, rt, |h, _, _| *h = Some(list));
    ctx.bus.emit("agents.rosterChanged", json!({ "key": k, "enabled": on }), &rt.map(|r| EventMeta::of_project(&r.id)).unwrap_or_default());
    Ok(library(ctx, rt))
}

/// The model an agent's profile picks now; the Orchestrator runs on Claude Code while it is ready.
/// KOY AI Router's scope for an agent: its profile (the Orchestrator plans on a strong cloud model when Auto has one)
/// and its own model first.
fn agent_scope(ctx: &Ctx, a: &RosterEntry, profile: &str, trust: Option<&crate::types::WorkspaceTrust>, own: Option<String>) -> crate::router::Scope {
    let task = crate::routing::TaskTraits { role: Some(a.key.clone()), role_name: Some(a.name.clone()), ..Default::default() };
    let mut scope = crate::router::Scope { profile: profile.to_string(), task, trust: trust.cloned(), prefer: own, ..Default::default() };
    if a.key == "orchestrator" && scope.profile == "auto" && crate::router::pool(ctx, &scope).iter().any(|e| e.model.kind == "cloud") {
        scope.profile = "performance".into();
    }
    scope
}

/// The status line for an agent: what its next run will use, or why it can't run.
pub fn route_of(ctx: &Ctx, a: &RosterEntry, profile: &str, trust: Option<&crate::types::WorkspaceTrust>) -> crate::router::AgentRoute {
    let task = crate::routing::TaskTraits { role: Some(a.key.clone()), role_name: Some(a.name.clone()), ..Default::default() };
    if !crate::router::on(ctx) {
        let base = resolution_of(ctx, a, profile, trust);
        return crate::router::agent_route(ctx, &agent_scope(ctx, a, profile, trust, base.model_id.clone()), &base);
    }
    // Its own model is what its (possibly upgraded) profile picks: the same model chat shows for the Orchestrator.
    let mut scope = agent_scope(ctx, a, profile, trust, None);
    let base = crate::models::resolve(ctx, &scope.profile, trust, &task);
    scope.prefer = base.model_id.clone();
    crate::router::agent_route(ctx, &scope, &base)
}

/// The model an agent's profile picks now; the Orchestrator runs on Claude Code while it is ready.
fn resolution_of(ctx: &Ctx, a: &RosterEntry, profile: &str, trust: Option<&crate::types::WorkspaceTrust>) -> crate::types::ProfileResolution {
    let task = crate::routing::TaskTraits { role: Some(a.key.clone()), role_name: Some(a.name.clone()), ..Default::default() };
    if crate::router::on(ctx) {
        // KOY AI Router: the model it picks for this agent; no "missing key" warning while any model can run it.
        let mut scope = agent_scope(ctx, a, profile, trust, None);
        let base = crate::models::resolve(ctx, &scope.profile, trust, &task);
        scope.prefer = base.model_id.clone();
        return crate::router::resolution(ctx, &scope, base);
    }
    if a.key == "orchestrator" {
        if let Some(r) = crate::claude_code::orchestrator_resolution(ctx, profile, trust) {
            return r;
        }
    }
    crate::models::resolve(ctx, profile, trust, &crate::routing::TaskTraits { role: Some(a.key.clone()), role_name: Some(a.name.clone()), ..Default::default() })
}

/// Agent names whose profile currently resolves to this model (PRD-22/26).
pub fn using_model(ctx: &Ctx, rt: Option<&Rt>, model_id: &str) -> Vec<String> {
    let trust = rt.and_then(|r| crate::trust::get(ctx, r));
    roster(ctx, rt)
        .into_iter()
        .filter(|a| {
            let p = profile_of(ctx, rt, a);
            resolution_of(ctx, a, &p, trust.as_ref()).model_id.as_deref() == Some(model_id)
        })
        .map(|a| a.name)
        .collect()
}
