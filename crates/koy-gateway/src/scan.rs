//! `/troubleshoot` with no issue: scan the open project for trouble, the way a developer would before a release —
//! the Troubleshooter starts from what this finds.
//!  - Checks: the project's own test / lint / typecheck / build commands (the safe list; output scrubbed of secrets).
//!  - Risks: merge-conflict markers, links that lead out of the project, secret files committed to Git, very large files.

use crate::context::Ctx;
use crate::events::EventMeta;
use crate::project::Rt;
use crate::redact::redact_secrets;
use serde::Serialize;
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::time::Instant;

#[derive(Debug, Clone, Serialize)]
pub struct Check {
    pub command: String,
    pub ok: bool,
    pub seconds: f64,
}
pub struct ScanResult {
    pub problems: Vec<String>,
    pub checks: Vec<Check>,
    pub report: String,
}

const SKIP: &[&str] = &[".git", "node_modules", ".koy", "dist", "build", "out", "release", ".sandbox", "coverage", ".next", "target", "vendor"];
const BIG: u64 = 5 * 1024 * 1024;

fn secs(t0: Instant) -> f64 {
    (t0.elapsed().as_millis() as f64 / 100.0).round() / 10.0
}

pub async fn scan_project(ctx: &Ctx, rt: &Rt) -> ScanResult {
    let root = rt.root();
    let mut problems = vec![];
    let mut checks = vec![];
    let mut details = vec![];
    let conv = crate::chat_context::project_conventions(&root);
    let scripts = crate::tools::package_scripts(&root);
    let mut commands: Vec<String> = vec![];
    for l in &conv.lines {
        if let Some(rest) = l.strip_prefix("Other checks: ") {
            for c in rest.split(", ") {
                if !crate::re!(r"\b(bench|perf)\b").is_match(c) && !commands.iter().any(|x| x == c) {
                    commands.push(c.to_string());
                }
            }
        }
    }
    if let Some(t) = conv.test_command.filter(|t| !commands.contains(t)) {
        commands.push(t);
    }
    for command in commands {
        let t0 = Instant::now();
        let (code, out) = match crate::tools::in_project(ctx, rt, &command, "troubleshoot", false, &scripts, &EventMeta::default()).await {
            Ok(r) => (r.code, format!("{}\n{}", r.stdout, r.stderr)),
            Err(e) => (-1, e.message),
        };
        let ok = code == 0;
        checks.push(Check { command: command.clone(), ok, seconds: secs(t0) });
        if !ok {
            problems.push(format!("`{command}` fails (exit {code})"));
            // The lines around the first error are what the Troubleshooter needs.
            let red = redact_secrets(&out);
            let lines: Vec<&str> = red.split('\n').collect();
            let i = lines.iter().position(|l| crate::re!(r"(?i)error|fail|✖|not ok|exception|cannot|unexpected").is_match(l)).unwrap_or(0);
            let seg = lines[i.saturating_sub(5)..(i + 25).min(lines.len())].join("\n");
            details.push(format!("### `{command}` (exit {code})\n```\n{}\n```", crate::util::take(&seg, 2500)));
        }
    }

    // Files tracked by Git (falls back to a walk when the folder isn't a repository).
    let r = crate::git::run("git", &["ls-files", "-z"], &root, 60_000, &[]).await;
    let tracked: Option<Vec<String>> = (r.code == 0).then(|| r.stdout.split('\0').filter(|s| !s.is_empty()).map(str::to_string).collect());
    let mut conflicts = vec![];
    let mut big = vec![];
    let mut secrets = vec![];
    let mut links: Vec<String> = vec![];
    let readlink = |p: &Path| std::fs::read_link(p).map(|l| l.to_string_lossy().into_owned()).unwrap_or_else(|_| "?".into());
    let mut visit = |rel: &str| {
        let abs = root.join(rel);
        let Ok(st) = std::fs::symlink_metadata(&abs) else { return };
        if st.file_type().is_symlink() {
            if !crate::files::inside_root(&root, &abs) {
                links.push(format!("{rel} → {}", readlink(&abs)));
            }
            return;
        }
        if !st.is_file() {
            return;
        }
        if st.len() > BIG {
            big.push(format!("{rel} ({} MB)", (st.len() as f64 / 1048576.0).round()));
        }
        if tracked.is_some() && crate::chat_context::is_secret_path(ctx, rt, rel) {
            secrets.push(rel.to_string());
        }
        if st.len() < 512 * 1024 {
            if let Ok(text) = std::fs::read_to_string(&abs) {
                if crate::re!(r"(?m)^<{7} |^>{7} ").is_match(&text) && crate::re!(r"(?m)^={7}$").is_match(&text) {
                    conflicts.push(rel.to_string());
                }
            }
        }
    };
    if let Some(t) = &tracked {
        for rel in t.iter().take(20_000) {
            visit(rel);
        }
    } else {
        fn walk(root: &Path, rel: &str, depth: u32, visit: &mut dyn FnMut(&str)) {
            if depth > 8 {
                return;
            }
            let Ok(entries) = std::fs::read_dir(root.join(rel)) else { return };
            for d in entries.flatten() {
                let name = d.file_name().to_string_lossy().into_owned();
                if SKIP.contains(&name.as_str()) {
                    continue;
                }
                let p = if rel.is_empty() { name } else { format!("{rel}/{name}") };
                if d.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                    walk(root, &p, depth + 1, visit);
                } else {
                    visit(&p);
                }
            }
        }
        walk(&root, "", 0, &mut visit);
    }
    // Links can also hide in untracked folders the agents read.
    fn walk_links(root: &Path, rel: &str, depth: u32, links: &mut Vec<String>) {
        if depth > 6 {
            return;
        }
        let Ok(entries) = std::fs::read_dir(root.join(rel)) else { return };
        for d in entries.flatten() {
            let name = d.file_name().to_string_lossy().into_owned();
            if SKIP.contains(&name.as_str()) {
                continue;
            }
            let p = if rel.is_empty() { name } else { format!("{rel}/{name}") };
            let Ok(ft) = d.file_type() else { continue };
            if ft.is_symlink() {
                let abs = root.join(&p);
                if !crate::files::inside_root(root, &abs) && !links.iter().any(|l| l.starts_with(&format!("{p} →"))) {
                    links.push(format!("{p} → {}", std::fs::read_link(&abs).map(|l| l.to_string_lossy().into_owned()).unwrap_or_else(|_| "?".into())));
                }
            } else if ft.is_dir() {
                walk_links(root, &p, depth + 1, links);
            }
        }
    }
    walk_links(&root, "", 0, &mut links);

    if !conflicts.is_empty() {
        problems.push(format!("Merge-conflict markers in {}", conflicts.join(", ")));
    }
    if !links.is_empty() {
        problems.push(format!("Links that lead out of the project (KOY refuses to follow them): {}", links.join(", ")));
    }
    if !secrets.is_empty() {
        problems.push(format!("Secret-looking files committed to Git: {} — remove them from the repository and rotate what they contain", secrets.join(", ")));
    }
    if !big.is_empty() {
        problems.push(format!("Very large files in the repository: {}", big.join(", ")));
    }
    let mut report = vec![
        format!("PROJECT SCAN — {}", if problems.is_empty() { "no problems found".to_string() } else { format!("{} problem{}", problems.len(), crate::util::plural(problems.len())) }),
        format!(
            "Checks: {}",
            if checks.is_empty() { "none found (no test / lint / typecheck / build commands)".to_string() } else { checks.iter().map(|c| format!("{} {} ({}s)", c.command, if c.ok { "✓" } else { "✖" }, c.seconds)).collect::<Vec<_>>().join(" · ") }
        ),
    ];
    if !problems.is_empty() {
        report.push("Problems:".into());
        report.extend(problems.iter().map(|p| format!("- {p}")));
    }
    report.extend(details);
    ScanResult { problems, checks, report: report.join("\n") }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Vulnerability {
    pub pkg: String,
    pub severity: String,
    pub fixed_in: Option<String>,
    /// The versions package-lock.json really installs (a range in package.json says nothing about them).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub locked: Option<String>,
    /// It only reaches the project through other packages: an "overrides" entry, not an upgrade in package.json.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub through: Vec<String>,
    pub source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub alert: Option<i64>,
    pub summary: String,
}
impl Vulnerability {
    /// "dompurify 3.4.16 → 3.4.17 (override)"
    pub fn target(&self) -> String {
        format!(
            "{}{} → {}{}",
            self.pkg,
            self.locked.as_ref().map(|l| format!(" {l}")).unwrap_or_default(),
            self.fixed_in.as_deref().unwrap_or("?"),
            if self.through.is_empty() { "" } else { " (override)" }
        )
    }
}
pub struct SecurityScan {
    pub fix: Vec<Vulnerability>,
    pub waive: Vec<Vulnerability>,
    pub report: String,
    /// `npm audit` couldn't be run or read: "no vulnerabilities found" would be a guess.
    pub audit_error: Option<String>,
}

/// The lowest version an npm advisory's range leaves behind ("<4.6.6" → 4.6.6, "<=3.4.16" and "=6.4.4" → the next patch,
/// which as a `^` lower bound also takes any later fix). None when the range has no upper end: nothing is patched yet.
fn patched_version(range: &str) -> Option<(u64, u64, u64)> {
    let mut best: Option<(u64, u64, u64)> = None;
    for set in range.split("||") {
        let last = crate::re!(r"(>=|<=|>|<|=)?\s*v?(\d+)\.(\d+)\.(\d+)").captures_iter(set).last()?;
        let (a, b, c) = (last[2].parse().ok()?, last[3].parse().ok()?, last[4].parse().ok()?);
        let v = match last.get(1).map(|m| m.as_str()) {
            Some(">=") | Some(">") => return None,
            Some("<") => (a, b, c),
            _ => (a, b, c + 1),
        };
        best = best.max(Some(v));
    }
    best
}
/// The versions of a package the lockfile pins, wherever it sits in the tree.
fn locked_versions(lock: Option<&serde_json::Value>, pkg: &str) -> Option<String> {
    let suffix = format!("node_modules/{pkg}");
    let mut out: Vec<String> = lock?["packages"].as_object()?.iter().filter(|(k, _)| k.ends_with(&suffix) && (k.len() == suffix.len() || k[..k.len() - suffix.len()].ends_with('/'))).filter_map(|(_, v)| v["version"].as_str().map(str::to_string)).collect();
    out.sort();
    out.dedup();
    (!out.is_empty()).then(|| out.join(", "))
}
/// What `npm audit --json` reports, read for what to do about it. A package that is only listed because of another
/// (`via` names a package, no advisory of its own) isn't a second thing to fix. And `fixAvailable` isn't the fix: it is what
/// `npm audit fix` would change, often a downgrade of the package that brings this one in. The advisory says which
/// version is safe, and that is what an upgrade or an override moves to.
pub fn audit_vulnerabilities(audit: &serde_json::Value, lock: Option<&serde_json::Value>) -> Option<Vec<Vulnerability>> {
    let all = audit["vulnerabilities"].as_object()?;
    let mut out = vec![];
    for (name, v) in all {
        let via = v["via"].as_array().cloned().unwrap_or_default();
        let advisories: Vec<&serde_json::Value> = via.iter().filter(|x| x.is_object()).collect();
        if advisories.is_empty() && via.iter().all(|x| x.as_str().is_some_and(|n| all.contains_key(n))) {
            continue;
        }
        let ranges: Vec<Option<(u64, u64, u64)>> = advisories.iter().map(|a| patched_version(a["range"].as_str().unwrap_or(""))).collect();
        let patched = if !ranges.is_empty() && ranges.iter().all(Option::is_some) { ranges.into_iter().flatten().max() } else { None };
        let fix = &v["fixAvailable"];
        let fixed_in = match patched {
            Some((a, b, c)) => Some(format!("{a}.{b}.{c}")),
            None if fix == true => Some("latest".to_string()),
            None if fix["name"].as_str() == Some(name) => fix["version"].as_str().map(str::to_string),
            None => None,
        };
        let summary = via.iter().filter_map(|x| x.as_str().map(str::to_string).or_else(|| x["title"].as_str().map(str::to_string))).filter(|s| !s.is_empty()).take(2).collect::<Vec<_>>().join("; ");
        let through = if v["isDirect"] == true { vec![] } else { v["effects"].as_array().map(|e| e.iter().filter_map(|x| x.as_str().map(str::to_string)).collect::<Vec<_>>()).filter(|e| !e.is_empty()).unwrap_or_else(|| vec!["another package".to_string()]) };
        out.push(Vulnerability { pkg: name.clone(), severity: v["severity"].as_str().unwrap_or("unknown").into(), fixed_in, locked: locked_versions(lock, name), through, source: "npm audit".into(), alert: None, summary });
    }
    Some(out)
}
fn read_lock(dir: &Path) -> Option<serde_json::Value> {
    serde_json::from_str(&std::fs::read_to_string(dir.join("package-lock.json")).ok()?).ok()
}
/// Low severity and unpatched findings are waived, the rest must be fixed.
fn must_fix(v: &Vulnerability) -> bool {
    v.fixed_in.is_some() && !crate::re!(r"(?i)^(low|info)").is_match(&v.severity)
}
/// `npm audit` in a folder: the lockfile is what it reads, so this works with or without installed packages. Err when it
/// can't be run or read (no network, the registry refuses): that proves nothing either way.
pub async fn run_audit(ctx: &Ctx, dir: &Path) -> Result<Vec<Vulnerability>, String> {
    // Not the small output cap of a chat command: cut JSON doesn't parse.
    let (out, err, _, timed_out) = crate::tools::run_shell(ctx.cfg.platform, "npm audit --json", dir, std::time::Duration::from_secs(120), 8_000_000, 2000, &[]).await;
    if timed_out {
        return Err("npm audit took more than 2 minutes".into());
    }
    let j: serde_json::Value = serde_json::from_str(&out).unwrap_or_default();
    audit_vulnerabilities(&j, read_lock(dir).as_ref()).ok_or_else(|| {
        let why = j["error"]["summary"].as_str().or(j["message"].as_str()).map(str::to_string).unwrap_or_else(|| redact_secrets(err.trim()));
        crate::util::take(if why.is_empty() { "no readable output" } else { &why }, 300).to_string()
    })
}
/// The proof a security fix is done, from the task's own folder: what npm audit still wants fixed. Ok(None): nothing to
/// read (no lockfile: not an npm project).
pub async fn audit_still_open(ctx: &Ctx, dir: &Path) -> Result<Option<Vec<Vulnerability>>, String> {
    if !dir.join("package-lock.json").exists() {
        return Ok(None);
    }
    Ok(Some(run_audit(ctx, dir).await?.into_iter().filter(must_fix).collect()))
}

/// The repository's open Dependabot alerts as vulnerabilities (only when signed in to GitHub and the repo is known).
pub type Dependabot<'a> = Option<Pin<Box<dyn Future<Output = Vec<Vulnerability>> + Send + 'a>>>;
pub fn dependabot<'a>(ctx: &'a Ctx, repo: Option<String>) -> Dependabot<'a> {
    let repo = repo?;
    Some(Box::pin(async move {
        crate::issues::dependabot_alerts(ctx, &repo)
            .await
            .map(|l| l.into_iter().map(|a| Vulnerability { pkg: a.pkg, severity: a.severity, fixed_in: a.patched, locked: None, through: vec![], source: "Dependabot".into(), alert: Some(a.number), summary: a.summary }).collect())
            .unwrap_or_default()
    }))
}
/// The repository for Dependabot alerts, when signed in to GitHub.
pub async fn signed_in_repo(ctx: &Ctx, rt: &Rt) -> Option<String> {
    if !crate::github::signed_in(ctx) {
        return None;
    }
    let r = crate::issues::repo_for(ctx, Some(rt)).await;
    (!r.is_empty()).then_some(r)
}

/// `/troubleshoot security`: the project's known vulnerabilities — `npm audit` (when there is a lockfile) and the
/// repository's open Dependabot alerts (when signed in to GitHub). Fixable ones (a patched version exists, moderate or
/// worse) go to the agents; low-severity ones and those with no fix yet are waived.
pub async fn scan_vulnerabilities(ctx: &Ctx, rt: &Rt, deps: Dependabot<'_>) -> SecurityScan {
    let mut found: Vec<Vulnerability> = vec![];
    let mut audit_error = None;
    if rt.root().join("package-lock.json").exists() {
        match run_audit(ctx, &rt.root()).await {
            Ok(list) => found = list,
            Err(e) => audit_error = Some(e),
        }
    }
    if let Some(d) = deps {
        for v in d.await {
            if !found.iter().any(|f| f.pkg == v.pkg && f.source == "Dependabot") {
                found.push(v);
            }
        }
    }
    let lock = read_lock(&rt.root());
    for v in found.iter_mut().filter(|v| v.locked.is_none()) {
        v.locked = locked_versions(lock.as_ref(), &v.pkg);
    }
    let (fix, waive): (Vec<_>, Vec<_>) = found.iter().cloned().partition(must_fix);
    let line = |v: &Vulnerability| {
        format!(
            "- {} ({}, {}{}){}{}{}{}",
            v.pkg,
            v.severity,
            v.source,
            v.alert.map(|a| format!(" #{a}")).unwrap_or_default(),
            v.locked.as_ref().map(|l| format!(" locked {l}")).unwrap_or_default(),
            v.fixed_in.as_ref().map(|f| format!(" → {f}")).unwrap_or_else(|| " — no fix yet".into()),
            if v.through.is_empty() { String::new() } else { format!(" by an \"overrides\" entry (comes through {})", v.through.join(", ")) },
            if v.summary.is_empty() { String::new() } else { format!(": {}", crate::util::take(&v.summary, 120)) }
        )
    };
    let mut report = vec![format!(
        "SECURITY SCAN — {}",
        if found.is_empty() && audit_error.is_some() { "npm audit couldn't run".to_string() } else if found.is_empty() { "no known vulnerabilities".to_string() } else { format!("{} to fix, {} to waive", fix.len(), waive.len()) }
    )];
    if let Some(e) = &audit_error {
        report.push(format!("npm audit couldn't run, so this says nothing about its vulnerabilities: {e}"));
    }
    if !fix.is_empty() {
        report.push("To fix (the version \"locked\" is what package-lock.json installs; upgrade, or an \"overrides\" entry for a transitive dependency; keep the lockfile in step, then npm audit proves it):".into());
        report.extend(fix.iter().map(line));
    }
    if !waive.is_empty() {
        report.push("Waived (low severity, or no patched version yet):".into());
        report.extend(waive.iter().map(line));
    }
    SecurityScan { fix, waive, report: report.join("\n"), audit_error }
}

#[derive(Debug, Clone, Serialize)]
pub struct PerfRun {
    pub command: String,
    pub ok: bool,
    pub seconds: f64,
    pub tail: String,
}
#[derive(Debug, Clone, Serialize)]
pub struct FullScan {
    pub ok: bool,
    pub problems: Vec<String>,
    pub checks: Vec<Check>,
    pub security: Option<serde_json::Value>,
    pub perf: Option<serde_json::Value>,
    pub report: String,
    #[serde(rename = "taskId")]
    pub task_id: Option<String>,
}

/// The full scan (`afliz scan`, POST /scan): no model involved. Checks, security and performance, recorded as a Quality
/// task with the whole report, so it shows in Tasks.
pub async fn full_scan(ctx: &Ctx, rt: &Rt, security: bool, perf: bool) -> FullScan {
    let t0 = Instant::now();
    let scan = scan_project(ctx, rt).await;
    let mut problems = scan.problems.clone();
    let mut sec_json = None;
    let mut sec_report = String::new();
    if security {
        let repo = signed_in_repo(ctx, rt).await;
        let s = scan_vulnerabilities(ctx, rt, dependabot(ctx, repo)).await;
        for v in s.fix.iter().filter(|x| ["critical", "high"].contains(&x.severity.as_str())) {
            problems.push(format!("{} vulnerability in {}{}", v.severity, v.pkg, v.fixed_in.as_ref().map(|f| format!(" (fixed in {f})")).unwrap_or_default()));
        }
        if let Some(e) = &s.audit_error {
            problems.push(format!("npm audit couldn't run: {e}"));
        }
        sec_json = Some(serde_json::json!({ "fix": s.fix, "waive": s.waive }));
        sec_report = s.report;
    }
    let mut perf_json = None;
    let mut perf_lines = vec![];
    if perf {
        let scripts = crate::tools::package_scripts(&rt.root());
        let mut runs: Vec<PerfRun> = vec![];
        for name in scripts.iter().filter(|k| crate::re!(r"^(perf|bench|benchmark)(:|$)").is_match(k)).take(4) {
            let command = format!("npm run {name}");
            let s0 = Instant::now();
            let (code, out) = match crate::tools::in_project(ctx, rt, &command, "quality", true, &scripts, &EventMeta::default()).await {
                Ok(r) => (r.code, redact_secrets(&format!("{}\n{}", r.stdout, r.stderr))),
                Err(e) => (-1, e.message),
            };
            let lines: Vec<&str> = out.trim().split('\n').collect();
            let tail = lines[lines.len().saturating_sub(25)..].join("\n");
            runs.push(PerfRun { command: command.clone(), ok: code == 0, seconds: secs(s0), tail: crate::util::tail(&tail, 3000).to_string() });
            if code != 0 {
                problems.push(format!("`{command}` fails (exit {code})"));
            }
        }
        let mut slowest = scan.checks.clone();
        slowest.sort_by(|a, b| b.seconds.partial_cmp(&a.seconds).unwrap_or(std::cmp::Ordering::Equal));
        perf_lines.extend(slowest.iter().map(|c| format!("- {}: {}s {}", c.command, c.seconds, if c.ok { "✓" } else { "✖" })));
        perf_lines.extend(runs.iter().map(|r| format!("- {}: {}s {}\n\n{}\n", r.command, r.seconds, if r.ok { "✓" } else { "✖" }, r.tail.split('\n').map(|l| format!("    {l}")).collect::<Vec<_>>().join("\n"))));
        if runs.is_empty() {
            perf_lines.push("- no perf / bench scripts in package.json".into());
        }
        perf_json = Some(serde_json::json!({ "slowest": slowest, "scripts": runs }));
    }
    let secs_total = t0.elapsed().as_secs_f64().round();
    let mut report = vec![
        format!("# Full scan — {} ({secs_total}s)", if problems.is_empty() { "no problems".to_string() } else { format!("{} problem{}", problems.len(), crate::util::plural(problems.len())) }),
        String::new(),
        "## Checks".into(),
        scan.report.clone(),
    ];
    if sec_json.is_some() {
        report.extend([String::new(), "## Security".into(), sec_report]);
    }
    if perf_json.is_some() {
        report.extend([String::new(), "## Performance".into()]);
        report.extend(perf_lines);
    }
    let report = report.join("\n");
    let goal = format!("Full scan — checks{}{}", if sec_json.is_some() { ", security" } else { "" }, if perf_json.is_some() { ", performance" } else { "" });
    let task_id = Some({
        crate::tasks::record_run(ctx, rt, crate::tasks::RunRecord {
            role: "quality".into(),
            goal,
            ok: problems.is_empty(),
            summary: crate::util::take(&report, 4000).to_string(),
            findings: problems.clone(),
            events: vec![("scan.done".into(), format!("{} problem(s) in {secs_total}s", problems.len()), None)],
            model_id: None,
            loop_run_id: None,
            started_at: None,
            parent_id: None,
            running: false,
        }, &EventMeta::default())
        .id
    });
    FullScan { ok: problems.is_empty(), problems, checks: scan.checks, security: sec_json, perf: perf_json, report, task_id }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// `npm audit --json` and package-lock.json as they were in run L-3 (2026-11-04), cut to what matters.
    fn l3() -> (serde_json::Value, serde_json::Value) {
        let audit = json!({ "vulnerabilities": {
            "@vitest/mocker": { "severity": "moderate", "isDirect": false, "effects": ["vitest"], "fixAvailable": true,
                "via": [{ "title": "Code injection", "range": ">=2.1.0-beta.7 <4.1.12" }, { "title": "Traversal", "range": ">=4.1.11 <4.1.12" }] },
            "dompurify": { "severity": "critical", "isDirect": false, "effects": ["monaco-editor"], "fixAvailable": { "name": "monaco-editor", "version": "0.55.1", "isSemVerMajor": true },
                "via": [{ "title": "SAFE_FOR_TEMPLATES bypass", "range": ">=3.4.4 <=3.4.16" }, { "title": "IN_PLACE hook", "range": "<=3.4.16" }] },
            "monaco-editor": { "severity": "critical", "isDirect": true, "effects": [], "fixAvailable": { "name": "monaco-editor", "version": "0.55.1", "isSemVerMajor": true }, "via": ["dompurify"] },
            "vite": { "severity": "moderate", "isDirect": true, "effects": [], "fixAvailable": true, "via": [{ "title": "server.fs.deny", "range": "=6.4.4" }] },
            "vitest": { "severity": "moderate", "isDirect": true, "effects": [], "fixAvailable": true, "via": ["@vitest/mocker"] },
            "zod": { "severity": "high", "isDirect": true, "effects": [], "fixAvailable": true, "via": [{ "title": "Memory", "range": "<4.6.6" }] },
        } });
        let lock = json!({ "packages": {
            "": { "name": "root" },
            "node_modules/dompurify": { "version": "3.4.16" },
            "node_modules/monaco-editor": { "version": "0.57.0" },
            "apps/frontend/node_modules/vite": { "version": "6.4.4" },
            "node_modules/vite": { "version": "7.0.0" },
            "node_modules/zod": { "version": "4.6.5" },
            "node_modules/not-zod": { "version": "9.9.9" },
        } });
        (audit, lock)
    }
    fn found(pkg: &str) -> Vulnerability {
        let (a, l) = l3();
        audit_vulnerabilities(&a, Some(&l)).unwrap().into_iter().find(|v| v.pkg == pkg).unwrap_or_else(|| panic!("{pkg} not listed"))
    }

    #[test]
    fn the_patched_version_of_the_package_itself_never_a_downgrade_of_another() {
        let d = found("dompurify");
        assert_eq!(d.fixed_in.as_deref(), Some("3.4.17"));
        assert_eq!(d.target(), "dompurify 3.4.16 → 3.4.17 (override)");
        assert_eq!(d.through, ["monaco-editor"]);
        assert_eq!(found("zod").target(), "zod 4.6.5 → 4.6.6"); // a direct dependency: upgraded, not overridden
        assert_eq!(found("@vitest/mocker").fixed_in.as_deref(), Some("4.1.12"));
        assert_eq!(found("vite").fixed_in.as_deref(), Some("6.4.5"));
    }
    #[test]
    fn a_package_only_listed_because_of_another_is_not_a_second_thing_to_fix() {
        let (a, l) = l3();
        let names: Vec<String> = audit_vulnerabilities(&a, Some(&l)).unwrap().into_iter().map(|v| v.pkg).collect();
        assert_eq!(names, ["@vitest/mocker", "dompurify", "vite", "zod"]);
    }
    #[test]
    fn what_is_locked_comes_from_the_lockfile_wherever_it_sits() {
        assert_eq!(found("vite").locked.as_deref(), Some("6.4.4, 7.0.0"));
        assert_eq!(found("zod").locked.as_deref(), Some("4.6.5")); // not node_modules/not-zod
        assert!(found("@vitest/mocker").locked.is_none());
    }
    #[test]
    fn advisory_ranges() {
        assert_eq!(patched_version("<4.6.6"), Some((4, 6, 6)));
        assert_eq!(patched_version(">=3.4.4 <=3.4.16"), Some((3, 4, 17)));
        assert_eq!(patched_version("=6.4.4"), Some((6, 4, 5)));
        assert_eq!(patched_version("1.0.0 - 1.2.3"), Some((1, 2, 4)));
        assert_eq!(patched_version("<1.2.3 || >=2.0.0 <2.1.0"), Some((2, 1, 0)));
        assert_eq!(patched_version(">=1.0.0"), None); // every version since: nothing is patched
        assert_eq!(patched_version("<1.2.3 || >=2.0.0"), None);
        assert_eq!(patched_version("*"), None);
    }
    #[test]
    fn no_fix_stays_no_fix_and_an_unreadable_audit_is_not_clean() {
        let a = json!({ "vulnerabilities": { "x": { "severity": "high", "isDirect": true, "effects": [], "fixAvailable": false, "via": [{ "title": "t", "range": ">=1.0.0" }] } } });
        assert!(audit_vulnerabilities(&a, None).unwrap()[0].fixed_in.is_none());
        // A transitive package with a known patch can be overridden, even when `npm audit fix` sees no way.
        let a = json!({ "vulnerabilities": { "x": { "severity": "high", "isDirect": false, "effects": ["y"], "fixAvailable": false, "via": [{ "title": "t", "range": "<2.0.0" }] }, "y": { "severity": "high", "isDirect": true, "effects": [], "fixAvailable": false, "via": ["x"] } } });
        assert_eq!(audit_vulnerabilities(&a, None).unwrap()[0].target(), "x → 2.0.0 (override)");
        assert!(audit_vulnerabilities(&json!({ "error": { "code": "ENOTFOUND" } }), None).is_none());
        assert!(audit_vulnerabilities(&json!({}), None).is_none());
    }
}
