//! The signals /improve starts from — what KOY's agents need to decide what to improve next:
//!  - USAGE (Explore › Analytics): how KOY is used, from its own task, loop and pipeline records. Only with the user's
//!    consent (Settings → Privacy); never includes goals, prompts or code — only agents, outcomes, counts and durations.
//!  - GITHUB (AIOps › GitHub Agent): the project's open issues and pull requests, its vulnerabilities, and its code
//!    scanning and secret scanning alerts. All of it is on GitHub Free; the scanning alerts only for public repositories.

use crate::context::Ctx;
use crate::project::Rt;
use crate::redact::redact_secrets;
use crate::types::*;
use crate::util::{js_str, parse_ms, take};
use regex::Regex;
use std::sync::LazyLock;

const DAY: i64 = 86_400_000;
fn pct(n: usize, d: usize) -> String {
    if d == 0 { "—".into() } else { format!("{}%", ((n as f64 / d as f64) * 100.0).round()) }
}
fn mins(ms: i64) -> String {
    if ms < 60_000 { format!("{}s", (ms as f64 / 1000.0).round()) } else { format!("{:.1}m", ms as f64 / 60_000.0) }
}

/// Usage from KOY's own records over the last `days` days: per agent, failures, retries, declines, durations, loops, pipelines.
pub fn usage_signals(d: &ProjectData, days: i64, now: i64) -> (Vec<String>, usize) {
    let since = now - days * DAY;
    let after = |s: &str| parse_ms(s).is_some_and(|t| t >= since);
    let tasks: Vec<&Task> = d.tasks.iter().filter(|t| after(&t.created_at)).collect();
    let mut lines = vec![];
    let mut by_role: Vec<(String, Vec<&Task>)> = vec![];
    for t in &tasks {
        match by_role.iter_mut().find(|(r, _)| *r == t.role) {
            Some((_, v)) => v.push(t),
            None => by_role.push((t.role.clone(), vec![t])),
        }
    }
    by_role.sort_by(|a, b| b.1.len().cmp(&a.1.len()));
    for (role, ts) in &by_role {
        let done = ts.iter().filter(|t| t.status == "done").count();
        let failed = ts.iter().filter(|t| t.status == "failed").count();
        let declined = ts.iter().filter(|t| t.status == "cancelled" && t.next_action.starts_with("Declined")).count();
        let retried = ts.iter().filter(|t| t.attempt.unwrap_or(1) > 1).count();
        let mut took: Vec<i64> = ts
            .iter()
            .filter(|t| t.started_at.is_some() && ["done", "failed"].contains(&t.status.as_str()))
            .filter_map(|t| Some(parse_ms(&t.updated_at)? - parse_ms(t.started_at.as_ref()?)?))
            .filter(|ms| *ms >= 0)
            .collect();
        took.sort();
        let dur = if took.is_empty() {
            String::new()
        } else {
            let p50 = took[took.len() / 2];
            let p90 = took[((took.len() as f64 * 0.9).floor() as usize).min(took.len() - 1)];
            format!(" · duration p50 {}, p90 {}", mins(p50), mins(p90))
        };
        lines.push(format!("- agent {role}: {} tasks · done {} · failed {} · declined {declined} · retried {retried}{dur}", ts.len(), pct(done, ts.len()), pct(failed, ts.len())));
    }
    // Why tasks fail: the system's reason (not the goal), grouped — numbers and paths kept short.
    let mut reasons: Vec<(String, usize)> = vec![];
    for t in tasks.iter().filter(|x| x.status == "failed") {
        let r = redact_secrets(&t.next_action);
        let r = crate::re!(r"\b[TL]-\d+\b").replace_all(&r, "<id>");
        let r = take(&crate::re!(r"\d+").replace_all(&r, "N"), 120).to_string();
        match reasons.iter_mut().find(|(k, _)| *k == r) {
            Some(x) => x.1 += 1,
            None => reasons.push((r, 1)),
        }
    }
    reasons.sort_by(|a, b| b.1.cmp(&a.1));
    if !reasons.is_empty() {
        lines.push("- most common failure reasons:".into());
        lines.extend(reasons.iter().take(8).map(|(r, n)| format!("  - {n}× {r}")));
    }
    let runs: Vec<&LoopRun> = d.loop_runs.iter().flatten().filter(|r| after(&r.created_at)).collect();
    let mut loops: Vec<&str> = vec![];
    for r in &runs {
        if !loops.contains(&r.loop_key.as_str()) {
            loops.push(&r.loop_key);
        }
    }
    for l in loops {
        let rs: Vec<&&LoopRun> = runs.iter().filter(|r| r.loop_key == l).collect();
        let c = |s: &str| rs.iter().filter(|r| r.status == s).count();
        lines.push(format!("- loop /{l}: {} runs · done {} · failed {} · cancelled {}", rs.len(), pct(c("done"), rs.len()), c("failed"), c("cancelled")));
    }
    let pipes: Vec<&PipelineRun> = d.pipeline_runs.iter().flatten().filter(|r| after(&r.started_at)).collect();
    let mut names: Vec<&str> = vec![];
    for r in &pipes {
        if !names.contains(&r.pipeline.as_str()) {
            names.push(&r.pipeline);
        }
    }
    for n in names {
        let rs: Vec<&&PipelineRun> = pipes.iter().filter(|r| r.pipeline == n).collect();
        lines.push(format!("- pipeline {n}: {} runs · failed {}", rs.len(), rs.iter().filter(|r| r.status == "failed").count()));
    }
    (lines, tasks.len())
}

/// Paths a fix may never change without the user: release, signing, CI, secrets, trust, sandbox, auth, the desktop shell.
pub static PROTECTED_PATHS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
        r"^scripts/(release|signing|production-build)",
        r"^\.github/",
        r"^koy\.yaml$",
        r"^apps/desktop/src/main/",
        r"^apps/desktop/src-tauri/",
        r"(^|/)(secrets|trust|sandbox[^/]*|auth[^/]*)\.([cm]?[jt]sx?|rs)$",
        r"(?i)^apps/desktop/.*preload",
        r"(^|/)\.env",
    ]
    .iter()
    .map(|r| Regex::new(r).unwrap())
    .collect()
});

pub struct Risk {
    pub ok: bool,
    pub reason: String,
}
/// May /improve commit this change without the user? Only a small change (≤ 3 files, ≤ 60 changed lines) outside the
/// protected paths, with no new dependencies (a package.json change may only change existing versions).
pub fn low_risk(files: &[ChangeFile]) -> Risk {
    let no = |r: String| Risk { ok: false, reason: r };
    if files.is_empty() {
        return no("no changes".into());
    }
    if files.len() > 3 {
        return no(format!("{} files changed (at most 3)", files.len()));
    }
    if let Some(p) = files.iter().find(|f| PROTECTED_PATHS.iter().any(|re| re.is_match(&f.path))) {
        return no(format!("{} is protected", p.path));
    }
    let is_change = |l: &str| (l.starts_with('+') && !l.starts_with("+++ ")) || (l.starts_with('-') && !l.starts_with("--- "));
    let changed = files.iter().flat_map(|f| f.patch.split('\n')).filter(|l| is_change(l)).count();
    if changed > 60 {
        return no(format!("{changed} changed lines (at most 60)"));
    }
    for f in files.iter().filter(|x| crate::re!(r"(^|/)package\.json$").is_match(&x.path)) {
        let name = |l: &str| crate::re!(r#"^[+-]\s*"([^"]+)":\s*""#).captures(l).map(|c| c[1].to_string());
        let lines: Vec<&str> = f.patch.split('\n').collect();
        let added: Vec<String> = lines.iter().filter(|l| l.starts_with('+') && !l.starts_with("++")).filter_map(|l| name(l)).collect();
        let removed: Vec<String> = lines.iter().filter(|l| l.starts_with('-') && !l.starts_with("--")).filter_map(|l| name(l)).collect();
        let fresh: Vec<&String> = added.iter().filter(|n| !removed.contains(n)).collect();
        if !fresh.is_empty() {
            return no(format!("adds {} to {}", fresh.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", "), f.path));
        }
        let ver = |l: &str| l.split(':').nth(1).and_then(|v| crate::re!(r#""[\^~]?(\d+)"#).captures(v).map(|c| c[1].to_string()));
        let mut pairs: Vec<(String, Option<String>, Option<String>)> = vec![];
        for l in lines.iter().filter(|l| crate::re!(r#"^[+-]\s*"[^"]+":\s*"[\^~]?\d"#).is_match(l)) {
            let n = name(l).unwrap_or_default();
            let i = match pairs.iter().position(|p| p.0 == n) {
                Some(i) => i,
                None => {
                    pairs.push((n, None, None));
                    pairs.len() - 1
                }
            };
            if l.starts_with('+') {
                pairs[i].2 = ver(l);
            } else {
                pairs[i].1 = ver(l);
            }
        }
        if let Some(b) = pairs.iter().find(|(_, from, to)| from.is_some() && to.is_some() && from != to) {
            return no(format!("major upgrade of {}", b.0));
        }
    }
    Risk { ok: true, reason: format!("{} file(s), {changed} changed lines, nothing protected", files.len()) }
}

pub struct Usage {
    pub report: String,
    pub count: usize,
    pub consent: bool,
}
/// Explore › Analytics' input: usage from this computer — only with consent (Settings → Privacy).
pub fn collect_usage(ctx: &Ctx, rt: &Rt) -> Usage {
    if crate::settings::get(ctx).telemetry_consent != Some(true) {
        return Usage { report: "USAGE\n- not collected: usage sharing is off (Settings → Privacy → Share usage events)".into(), count: 0, consent: false };
    }
    let (lines, count) = rt.store.read(|d| usage_signals(d, 30, crate::util::now_ms()));
    // Clicks in the app: pulled for the Analytics agent, then deleted from this device (they have been read).
    let (s, n) = ctx.analytics.drain();
    let list = |k: &str, quote: bool| s[k].as_array().map(|a| a.iter().map(|v| if quote { format!("\"{}\" {}", js_str(&v["key"]), v["count"]) } else { format!("{} {}", js_str(&v["key"]), v["count"]) }).collect::<Vec<_>>().join(", ")).unwrap_or_default();
    let days = s["days"].as_u64().unwrap_or(0);
    let clicks = if n > 0 {
        vec![format!("CLICKS ({n} over {days} day{}, pulled and cleared)", if days == 1 { "" } else { "s" }), format!("- views: {}", list("views", false)), format!("- controls: {}", list("targets", true))]
    } else {
        vec!["CLICKS".into(), "- none recorded since the last pull".into()]
    };
    let ins = ctx.analytics.insights();
    let insights: Vec<String> = ins[ins.len().saturating_sub(5)..].iter().map(|i| format!("- {}", take(i.text.split('\n').next().unwrap_or(""), 200))).collect();
    let mut report = vec![format!("USAGE (this computer, last 30 days — {count} tasks)")];
    if lines.is_empty() {
        report.push("- no tasks yet".into());
    } else {
        report.extend(lines);
    }
    report.push(String::new());
    report.extend(clicks);
    if !insights.is_empty() {
        report.push(String::new());
        report.push("EARLIER INSIGHTS".into());
        report.extend(insights);
    }
    Usage { report: report.join("\n"), count: count + n, consent: true }
}

pub struct GitHubSignals {
    pub report: String,
    pub issues: usize,
    pub pulls: usize,
    pub vulnerabilities: usize,
    pub scanning: usize,
}
/// A pull request with no update in this many days is stale.
const STALE_DAYS: i64 = 14;

/// Open pull requests, oldest update first, each marked draft or stale. Returns the lines and the count.
pub fn pull_lines(repo: &str, list: &[serde_json::Value], now: i64) -> (Vec<String>, usize) {
    let mut rows: Vec<(i64, String)> = list
        .iter()
        .map(|p| {
            let updated = parse_ms(&js_str(&p["updated_at"])).unwrap_or(now);
            let days = (now - updated).max(0) / DAY;
            let mut tags = vec![];
            if p["draft"].as_bool() == Some(true) {
                tags.push("draft".to_string());
            }
            if days >= STALE_DAYS {
                tags.push(format!("stale: no update for {days} days"));
            }
            let tags = if tags.is_empty() { String::new() } else { format!(" ({})", tags.join(", ")) };
            let author = js_str(&p["user"]["login"]);
            (updated, format!("- #{} {} · by {author}{tags}", p["number"], take(&redact_secrets(&js_str(&p["title"])), 140)))
        })
        .collect();
    rows.sort_by_key(|r| r.0);
    let stale = list.iter().filter(|p| (now - parse_ms(&js_str(&p["updated_at"])).unwrap_or(now)) / DAY >= STALE_DAYS).count();
    let mut lines = vec![format!("OPEN PULL REQUESTS ({repo}, {}, {stale} stale)", list.len())];
    lines.extend(rows.into_iter().map(|r| r.1));
    (lines, list.len())
}

/// Open code scanning alerts: rule, severity and where.
pub fn code_scanning_lines(list: &[serde_json::Value]) -> Vec<String> {
    let mut lines = vec![format!("CODE SCANNING ALERTS ({})", list.len())];
    for a in list {
        let sev = a["rule"]["security_severity_level"].as_str().or(a["rule"]["severity"].as_str()).unwrap_or("unknown");
        let loc = &a["most_recent_instance"]["location"];
        let at = match loc["path"].as_str() {
            Some(path) => format!(" · {path}:{}", loc["start_line"].as_i64().unwrap_or(0)),
            None => String::new(),
        };
        let what = a["rule"]["description"].as_str().or(a["rule"]["id"].as_str()).unwrap_or("?");
        lines.push(format!("- #{} {sev} · {}{at} ({})", a["number"], take(&redact_secrets(what), 140), js_str(&a["tool"]["name"])));
    }
    lines
}

/// Open secret scanning alerts: the kind of secret and when, never the secret itself.
pub fn secret_scanning_lines(list: &[serde_json::Value]) -> Vec<String> {
    let mut lines = vec![format!("SECRET SCANNING ALERTS ({})", list.len())];
    for a in list {
        let kind = a["secret_type_display_name"].as_str().or(a["secret_type"].as_str()).unwrap_or("secret");
        let validity = a["validity"].as_str().filter(|v| *v != "unknown").map(|v| format!(" · {v}")).unwrap_or_default();
        let bypassed = if a["push_protection_bypassed"].as_bool() == Some(true) { " · pushed past push protection" } else { "" };
        lines.push(format!("- #{} {kind} · found {}{validity}{bypassed} — rotate it, then close the alert", a["number"], take(&js_str(&a["created_at"]), 10)));
    }
    lines
}

/// What to say when GitHub refuses a scanning endpoint: on GitHub Free it exists only for public repositories, and
/// only when the feature is turned on — a plan limit, not a failure.
fn scanning_unavailable(title: &str, e: &crate::errors::HttpError) -> Vec<String> {
    let why = if e.code == "GITHUB_FORBIDDEN" {
        "not available for this repository: on GitHub Free it is for public repositories only, and it has to be turned on (Settings → Code security)".to_string()
    } else {
        format!("couldn't read them: {}", e.message)
    };
    vec![title.to_string(), format!("- {why}")]
}

/// AIOps › GitHub Agent's input: the project's open issues and pull requests, its vulnerabilities (npm audit;
/// Dependabot when signed in) and its code scanning and secret scanning alerts (when signed in).
pub async fn collect_github(ctx: &Ctx, rt: &Rt) -> GitHubSignals {
    let mut parts: Vec<String> = vec![];
    let mut issues = 0;
    let repo = crate::scan::signed_in_repo(ctx, rt).await;
    if let Some(repo) = &repo {
        match crate::github::request(ctx, "GET", &format!("/repos/{repo}/issues?state=open&per_page=40&sort=reactions-+1"), None, false).await {
            Ok(list) => {
                let list: Vec<serde_json::Value> = list.as_array().cloned().unwrap_or_default().into_iter().filter(|i| i["pull_request"].is_null()).collect();
                issues = list.len();
                parts.push(format!("OPEN GITHUB ISSUES ({repo}, {})", list.len()));
                for i in &list {
                    let labels = i["labels"].as_array().map(|l| l.iter().map(|x| js_str(&x["name"])).collect::<Vec<_>>().join(", ")).unwrap_or_default();
                    let reactions = i["reactions"]["total_count"].as_i64().filter(|n| *n > 0).map(|n| format!(" · {n} reactions")).unwrap_or_default();
                    let comments = i["comments"].as_i64().filter(|n| *n > 0).map(|n| format!(" · {n} comments")).unwrap_or_default();
                    parts.push(format!("- #{} {} [{labels}]{reactions}{comments}", i["number"], take(&redact_secrets(&js_str(&i["title"])), 140)));
                }
            }
            Err(e) => parts.extend(["OPEN GITHUB ISSUES".to_string(), format!("- couldn't read them: {}", e.message)]),
        }
    } else {
        parts.extend(["OPEN GITHUB ISSUES".to_string(), "- not read: sign in to GitHub (Connections → GitHub)".to_string()]);
    }
    let (mut pulls, mut scanning) = (0, 0);
    if let Some(repo) = &repo {
        parts.push(String::new());
        match crate::github::request(ctx, "GET", &format!("/repos/{repo}/pulls?state=open&per_page=30&sort=updated&direction=asc"), None, false).await {
            Ok(list) => {
                let (lines, n) = pull_lines(repo, list.as_array().map(Vec::as_slice).unwrap_or_default(), crate::util::now_ms());
                pulls = n;
                parts.extend(lines);
            }
            Err(e) => parts.extend(["OPEN PULL REQUESTS".to_string(), format!("- couldn't read them: {}", e.message)]),
        }
    }
    let scan_repo = repo.clone();
    let sec = crate::scan::scan_vulnerabilities(ctx, rt, crate::scan::dependabot(ctx, repo)).await;
    let vulnerabilities = sec.fix.len() + sec.waive.len();
    parts.extend([String::new(), "VULNERABILITIES".into(), sec.report]);
    if let Some(repo) = &scan_repo {
        parts.push(String::new());
        match crate::github::request(ctx, "GET", &format!("/repos/{repo}/code-scanning/alerts?state=open&per_page=30"), None, false).await {
            Ok(list) => {
                let list = list.as_array().cloned().unwrap_or_default();
                scanning += list.len();
                parts.extend(code_scanning_lines(&list));
            }
            Err(e) => parts.extend(scanning_unavailable("CODE SCANNING ALERTS", &e)),
        }
        parts.push(String::new());
        match crate::github::request(ctx, "GET", &format!("/repos/{repo}/secret-scanning/alerts?state=open&per_page=30&hide_secret=true"), None, false).await {
            Ok(list) => {
                let list = list.as_array().cloned().unwrap_or_default();
                scanning += list.len();
                parts.extend(secret_scanning_lines(&list));
            }
            Err(e) => parts.extend(scanning_unavailable("SECRET SCANNING ALERTS", &e)),
        }
    }
    GitHubSignals { report: take(&parts.join("\n"), 12_000).to_string(), issues, pulls, vulnerabilities, scanning }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn f(path: &str, patch: &str) -> ChangeFile {
        ChangeFile { path: path.into(), patch: patch.into(), ..Default::default() }
    }
    #[test]
    fn low_risk_rules() {
        assert!(low_risk(&[f("src/a.js", "+x\n-y")]).ok);
        assert!(!low_risk(&[f(".github/workflows/ci.yml", "+x")]).ok);
        assert!(!low_risk(&[f("package.json", "+  \"left-pad\": \"^1.0.0\"")]).ok);
        assert!(!low_risk(&[f("package.json", "-  \"x\": \"^1.0.0\"\n+  \"x\": \"^2.0.0\"")]).ok);
        assert!(low_risk(&[f("package.json", "-  \"x\": \"^1.0.0\"\n+  \"x\": \"^1.2.0\"")]).ok);
    }
    #[test]
    fn low_risk_like_the_ts_suite() {
        let patch = |n: usize| (0..n).map(|i| format!("+line {i}")).collect::<Vec<_>>().join("\n");
        assert!(low_risk(&[f("apps/frontend/src/views/Tasks.tsx", "-a\n+b")]).ok);
        assert!(low_risk(&[f("package.json", "-    \"vite\": \"^5.4.1\",\n+    \"vite\": \"^5.4.9\",")]).ok);
        assert!(!low_risk(&[]).ok);
        for p in ["scripts/release-flow.mjs", ".github/workflows/ci.yml", "crates/koy-gateway/src/secrets.rs", "apps/desktop/src-tauri/src/main.rs", "apps/desktop/src/main/index.ts"] {
            assert!(low_risk(&[f(p, "+x")]).reason.contains("protected"), "{p}");
        }
        assert!(low_risk(&[f("a.ts", &patch(61))]).reason.contains("61 changed lines"));
        assert!(low_risk(&["a", "b", "c", "d"].map(|p| f(&format!("{p}.ts"), "+x"))).reason.contains("4 files"));
        assert!(low_risk(&[f("package.json", "+    \"left-pad\": \"^1.3.0\",")]).reason.contains("adds left-pad"));
        assert!(low_risk(&[f("package.json", "-    \"electron\": \"^32.1.0\",\n+    \"electron\": \"^33.0.0\",")]).reason.contains("major upgrade of electron"));
    }
    #[test]
    fn pull_requests_mark_drafts_and_stale_oldest_first() {
        let now = crate::util::now_ms();
        let iso = |days: i64| crate::util::iso_ms(now - days * DAY);
        let pr = |n: i64, title: &str, days: i64, draft: bool| serde_json::json!({ "number": n, "title": title, "updated_at": iso(days), "draft": draft, "user": { "login": "anh" } });
        let (lines, n) = pull_lines("o/r", &[pr(1, "Fresh fix", 1, false), pr(2, "Old idea", 30, true), pr(3, "Token ghp_0123456789abcdefghijABCDEFGHIJ012345", 14, false)], now);
        assert_eq!(n, 3);
        assert_eq!(lines[0], "OPEN PULL REQUESTS (o/r, 3, 2 stale)");
        assert_eq!(lines[1], "- #2 Old idea · by anh (draft, stale: no update for 30 days)");
        assert!(lines[2].starts_with("- #3 Token ") && lines[2].ends_with("(stale: no update for 14 days)"), "{}", lines[2]);
        assert!(!lines[2].contains("ghp_0123456789"), "{}", lines[2]);
        assert_eq!(lines[3], "- #1 Fresh fix · by anh");
    }
    #[test]
    fn scanning_alerts_never_show_the_secret() {
        let code = code_scanning_lines(&[serde_json::json!({ "number": 4, "rule": { "id": "js/xss", "description": "Reflected XSS", "severity": "error", "security_severity_level": "high" }, "tool": { "name": "CodeQL" }, "most_recent_instance": { "location": { "path": "src/a.ts", "start_line": 12 } } })]);
        assert_eq!(code, vec!["CODE SCANNING ALERTS (1)".to_string(), "- #4 high · Reflected XSS · src/a.ts:12 (CodeQL)".to_string()]);
        let secret = secret_scanning_lines(&[serde_json::json!({ "number": 7, "secret_type": "github_personal_access_token", "secret_type_display_name": "GitHub Personal Access Token", "secret": "ghp_THE_ACTUAL_SECRET", "created_at": "2026-11-30T10:00:00Z", "validity": "active", "push_protection_bypassed": true })]);
        assert_eq!(secret[1], "- #7 GitHub Personal Access Token · found 2026-11-30 · active · pushed past push protection — rotate it, then close the alert");
        assert!(!secret.join("\n").contains("THE_ACTUAL_SECRET"));
    }
    #[test]
    fn scanning_refused_is_a_plan_limit_not_an_error() {
        let refused = crate::errors::HttpError::new(409, "GITHUB_FORBIDDEN", "GitHub refused GET /repos/o/r/code-scanning/alerts (403)");
        assert!(scanning_unavailable("CODE SCANNING ALERTS", &refused)[1].contains("on GitHub Free it is for public repositories only"));
        let failed = crate::errors::HttpError::new(409, "GITHUB_API_FAILED", "GitHub responded 500: boom");
        assert_eq!(scanning_unavailable("SECRET SCANNING ALERTS", &failed)[1], "- couldn't read them: GitHub responded 500: boom");
    }
    #[test]
    fn usage_never_shows_goals() {
        let now = crate::util::now_ms();
        let iso = |ms: i64| crate::util::iso_ms(ms);
        let task = |role: &str, status: &str, next: &str| Task { id: "T-1".into(), goal: "secret goal text".into(), role: role.into(), status: status.into(), next_action: next.into(), created_at: iso(now), updated_at: iso(now), ..Default::default() };
        let mut d = ProjectData::default();
        d.tasks = vec![
            Task { started_at: Some(iso(now - 60_000)), ..task("implement", "done", "") },
            task("implement", "failed", "Model timed out after 120s on T-12"),
            task("implement", "failed", "Model timed out after 90s on T-40"),
            task("implement", "cancelled", "Declined — no further action without a new task."),
            Task { attempt: Some(2), ..task("quality", "done", "") },
            Task { created_at: iso(now - 40 * 86_400_000), ..task("explore", "done", "") },
        ];
        d.loop_runs = Some(vec![LoopRun { loop_key: "troubleshoot".into(), status: "failed".into(), created_at: iso(now), ..Default::default() }]);
        let (lines, count) = usage_signals(&d, 30, now);
        assert_eq!(count, 5);
        let text = lines.join("\n");
        assert!(text.contains("agent implement: 4 tasks · done 25% · failed 50% · declined 1 · retried 0 · duration p50 1.0m"), "{text}");
        assert!(text.contains("agent quality: 1 tasks · done 100% · failed 0% · declined 0 · retried 1"), "{text}");
        assert!(text.contains("2× Model timed out after Ns on <id>"), "{text}");
        assert!(text.contains("loop /troubleshoot: 1 runs · done 0% · failed 1"), "{text}");
        assert!(!text.contains("secret goal") && !text.contains("explore"));
    }
}
