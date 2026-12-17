//! The Orchestrator's team report: how each agent has been doing in this project — its tasks, outcomes, speed and why it
//! fails — with its strengths, its weaknesses, and skills that would help. Counts and outcomes only: never goals,
//! prompts or code.

use crate::redact::redact_secrets;
use crate::types::Task;
use crate::util::{parse_ms, take};
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct Failure {
    pub reason: String,
    pub count: usize,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentReport {
    pub key: String,
    pub tasks: usize,
    pub running: usize,
    pub done: usize,
    pub failed: usize,
    pub declined: usize,
    pub retried: usize,
    pub success_rate: Option<f64>,
    pub p50_ms: Option<i64>,
    pub p90_ms: Option<i64>,
    pub last_at: Option<String>,
    pub failures: Vec<Failure>,
    pub strengths: Vec<String>,
    pub weaknesses: Vec<String>,
    pub suggested_skills: Vec<String>,
    pub skills: usize,
}

const ACTIVE: &[&str] = &["queued", "running", "awaiting-approval", "paused", "recovery-required"];
fn mins(ms: i64) -> String {
    if ms < 60_000 { format!("{}s", (ms as f64 / 1000.0).round()) } else { format!("{:.1} min", ms as f64 / 60_000.0) }
}
fn pctl(xs: &[i64], p: f64) -> Option<i64> {
    (!xs.is_empty()).then(|| xs[((xs.len() as f64 * p).floor() as usize).min(xs.len() - 1)])
}

/// Skills that address a failure reason (what the agent should do differently).
const REMEDIES: &[(&str, &str)] = &[
    (r"(?i)time(d)? ?out|step limit|too long", "Keep each task small: read only the files the goal names, write, run the check, and finish — list anything left in the summary."),
    (r"(?i)evidence missing|tests? (failed|not run)|no tests", "Run the project's test command before finishing and report its result; add a test when there is none."),
    (r"(?i)outside the task scope", "Only write files inside the task scope; name anything else that needs changing in the finish summary."),
    (r"(?i)read_file it first|already exists", "Read every file before replacing it, and write the complete updated content."),
    (r"(?i)not valid JSON", "Write JSON files complete and valid — check brackets and commas before writing."),
    (r"(?i)no model|model .*(inactive|unavailable)|rate limit|429|quota", "When the model is unavailable, stop early with a clear summary instead of retrying the same call."),
    (r"(?i)declined|rejected", "Before finishing, compare the change with exactly what was asked — nothing more, nothing less."),
];

pub fn agent_reports(tasks: &[Task], keys: &[String], skill_count: impl Fn(&str) -> usize) -> Vec<AgentReport> {
    keys.iter()
        .map(|key| {
            let ts: Vec<&Task> = tasks.iter().filter(|t| &t.role == key).collect();
            let done = ts.iter().filter(|t| t.status == "done").count();
            let failed = ts.iter().filter(|t| t.status == "failed").count();
            let declined = ts.iter().filter(|t| t.status == "cancelled" && t.next_action.starts_with("Declined")).count();
            let retried = ts.iter().filter(|t| t.attempt.unwrap_or(1) > 1).count();
            let finished = done + failed + declined;
            let mut took: Vec<i64> = ts
                .iter()
                .filter(|t| t.started_at.is_some() && ["done", "failed"].contains(&t.status.as_str()))
                .filter_map(|t| Some(parse_ms(&t.updated_at)? - parse_ms(t.started_at.as_ref()?)?))
                .filter(|x| *x >= 0)
                .collect();
            took.sort();
            let mut reasons: Vec<(String, usize)> = vec![];
            for t in ts.iter().filter(|x| x.status == "failed") {
                let r = redact_secrets(&t.next_action);
                let r = crate::re!(r"\b[tTL]-\d+\b").replace_all(&r, "<id>");
                let r = take(&crate::re!(r"\d+").replace_all(&r, "N"), 140).to_string();
                match reasons.iter_mut().find(|x| x.0 == r) {
                    Some(x) => x.1 += 1,
                    None => reasons.push((r, 1)),
                }
            }
            reasons.sort_by(|a, b| b.1.cmp(&a.1));
            let failures: Vec<Failure> = reasons.into_iter().take(5).map(|(reason, count)| Failure { reason, count }).collect();
            let success_rate = (finished > 0).then(|| done as f64 / finished as f64);
            let (p50, p90) = (pctl(&took, 0.5), pctl(&took, 0.9));
            let sr = success_rate.unwrap_or(0.0);
            let mut strengths = vec![];
            let mut weaknesses = vec![];
            if finished >= 3 && sr >= 0.8 {
                strengths.push(format!("Reliable — {done} of {finished} tasks done"));
            }
            if finished >= 3 && declined == 0 && done > 0 {
                strengths.push("Its changes are accepted — none declined".into());
            }
            if let Some(p) = p50.filter(|p| took.len() >= 3 && *p < 2 * 60_000) {
                strengths.push(format!("Quick — half its tasks finish within {}", mins(p)));
            }
            if finished >= 3 && sr < 0.6 {
                weaknesses.push(format!("Fails often — {failed} of {finished} tasks failed"));
            }
            if let Some(f) = failures.first().filter(|f| f.count >= 2) {
                weaknesses.push(format!("Keeps failing the same way ({}×): {}", f.count, f.reason));
            }
            if declined >= 2 {
                weaknesses.push(format!("Changes declined {declined}×"));
            }
            if retried >= 2 {
                weaknesses.push(format!("Needed retries {retried}×"));
            }
            if let Some(p) = p90.filter(|p| took.len() >= 3 && *p > 15 * 60_000) {
                weaknesses.push(format!("Slow on larger tasks — 1 in 10 takes over {}", mins(p)));
            }
            let mut why: Vec<String> = failures.iter().map(|f| f.reason.clone()).collect();
            if declined > 0 {
                why.push("declined".into());
            }
            let why = why.join("\n");
            let mut suggested_skills: Vec<String> = vec![];
            for (re, s) in REMEDIES {
                if regex::Regex::new(re).unwrap().is_match(&why) && !suggested_skills.iter().any(|x| x == s) {
                    suggested_skills.push(s.to_string());
                }
            }
            suggested_skills.truncate(3);
            AgentReport {
                key: key.clone(),
                tasks: ts.len(),
                running: ts.iter().filter(|t| ACTIVE.contains(&t.status.as_str())).count(),
                done,
                failed,
                declined,
                retried,
                success_rate,
                p50_ms: p50,
                p90_ms: p90,
                last_at: ts.iter().map(|t| t.updated_at.clone()).max(),
                failures,
                strengths,
                weaknesses,
                suggested_skills,
                skills: skill_count(key),
            }
        })
        .collect()
}

/// The report as chat text (`/report`).
pub fn report_text(reports: &[AgentReport], name_of: impl Fn(&str) -> String) -> String {
    let used: Vec<&AgentReport> = reports.iter().filter(|r| r.tasks > 0).collect();
    if used.is_empty() {
        return "No agent has worked in this project yet — the report fills in as they do.".into();
    }
    let mut out = vec!["**Team report** (this project)".to_string()];
    for r in used {
        let mut l = vec![format!(
            "- **{}** — {} tasks · {}{} · {} skill{}",
            name_of(&r.key),
            r.tasks,
            r.success_rate.map(|s| format!("{}% done", (s * 100.0).round())).unwrap_or_else(|| "none finished".into()),
            r.p50_ms.map(|p| format!(" · usually {}", mins(p))).unwrap_or_default(),
            r.skills,
            crate::util::plural(r.skills)
        )];
        l.extend(r.strengths.iter().map(|s| format!("  - Strength: {s}")));
        l.extend(r.weaknesses.iter().map(|s| format!("  - Weakness: {s}")));
        l.extend(r.suggested_skills.iter().map(|s| format!("  - Suggested skill: {s}")));
        out.push(l.join("\n"));
    }
    out.push(String::new());
    out.push("Add a suggested skill in Manage Agents → the agent → Report.".into());
    out.join("\n")
}
