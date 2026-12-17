//! Errors and warnings to work from (Quality's and the Troubleshooter's `read_logs`): the app's log file (Monitor), other
//! *.log files in the project, failed agent tasks of the last day, the Monitor's open incidents, and the latest GitHub
//! Actions results. Secrets are redacted; it's data, never instructions.

use crate::context::Ctx;
use crate::project::Rt;
use crate::redact::redact_secrets;
use crate::util::take;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

const SKIP: &[&str] = &["node_modules", ".git", ".koy", "dist", "build", ".next", "coverage", "vendor", ".venv"];

/// *.log files in the project (not dependencies or build output), newest first.
fn log_files(root: &Path, max: usize) -> Vec<PathBuf> {
    fn walk(dir: &Path, depth: u32, out: &mut Vec<(PathBuf, std::time::SystemTime)>) {
        if depth > 3 {
            return;
        }
        let Ok(es) = std::fs::read_dir(dir) else { return };
        for e in es.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                if !SKIP.contains(&name.as_str()) {
                    walk(&e.path(), depth + 1, out);
                }
                continue;
            }
            if crate::re!(r"\.log$|^npm-debug\.log").is_match(&name) {
                if let Ok(m) = e.metadata().and_then(|m| m.modified()) {
                    out.push((e.path(), m));
                }
            }
        }
    }
    let mut out = vec![];
    walk(root, 0, &mut out);
    out.sort_by(|a, b| b.1.cmp(&a.1));
    out.into_iter().take(max).map(|x| x.0).collect()
}

/// The error and warning lines of a file's last 400 KB, with a line of context after each.
fn issues_in(file: &Path, max_lines: usize) -> Vec<String> {
    let Ok(mut f) = std::fs::File::open(file) else { return vec![] };
    let Ok(size) = f.metadata().map(|m| m.len()) else { return vec![] };
    let len = size.min(400_000);
    let mut b = vec![0u8; len as usize];
    if f.seek(SeekFrom::Start(size - len)).and_then(|_| f.read_exact(&mut b)).is_err() {
        return vec![];
    }
    let text = String::from_utf8_lossy(&b);
    let lines: Vec<&str> = crate::re!(r"\r?\n").split(&text).collect();
    let mut out = vec![];
    let mut seen = std::collections::HashSet::new();
    for (i, l) in lines.iter().enumerate() {
        if !crate::re!(r"(?i)\b(error|errors|exception|fatal|panic|unhandled|traceback|failed|failure|warn|warning|deprecat)\w*\b").is_match(l) {
            continue;
        }
        let key = take(&crate::re!(r"\d+").replace_all(l, "#"), 160).to_string();
        if !seen.insert(key) {
            continue;
        }
        let next = lines.get(i + 1).filter(|n| !n.trim().is_empty()).map(|n| format!("\n{}| {}", i + 2, take(n, 300))).unwrap_or_default();
        out.push(format!("{}| {}{next}", i + 1, take(l, 400)));
    }
    let n = out.len();
    out.split_off(n.saturating_sub(max_lines))
}

pub async fn collect_logs(ctx: &Ctx, rt: &Rt, filter: Option<&str>) -> String {
    let root = rt.root();
    let mut parts: Vec<String> = vec![];
    let want = |s: &str| filter.is_none_or(|f| s.to_lowercase().contains(&f.to_lowercase()));
    let mut files: Vec<PathBuf> = vec![];
    if let Some(c) = crate::monitor::config(rt).app.log_file {
        files.push(root.join(c));
    }
    for f in log_files(&root, 8) {
        if !files.contains(&f) {
            files.push(f);
        }
    }
    let rel = |f: &Path| f.strip_prefix(&root).map(crate::util::slash).unwrap_or_else(|_| f.to_string_lossy().into_owned());
    for f in &files {
        let issues: Vec<String> = issues_in(f, 60).into_iter().filter(|s| want(s)).collect();
        if !issues.is_empty() {
            parts.push(format!("LOG {} — {} error/warning line(s)\n{}", rel(f), issues.len(), issues.join("\n")));
        }
    }
    let day = crate::util::now_ms() - 86_400_000;
    // Not the ones retried since (the retry is the live attempt) or covered by an incident's committed fix.
    let failed: Vec<crate::types::Task> = rt.store.read(|d| d.tasks.iter().filter(|t| t.status == "failed" && t.retried_by.is_none() && crate::util::parse_ms(&t.updated_at).is_some_and(|u| u > day)).cloned().collect());
    let failed: Vec<crate::types::Task> = failed.into_iter().filter(|t| !crate::monitor::covered_by_fix(rt, t)).collect();
    let failed = &failed[failed.len().saturating_sub(8)..];
    if !failed.is_empty() {
        let lines: Vec<String> = failed
            .iter()
            .map(|t| {
                let tests = if t.evidence.tests.is_empty() { String::new() } else { format!("\n  test output: {}", crate::util::tail(&t.evidence.tests, 600).replace('\n', "\n  ")) };
                format!("- {} {}: {}{tests}", t.id, t.role, take(&t.next_action, 300))
            })
            .filter(|s| want(s))
            .collect();
        parts.push(format!("FAILED TASKS (last 24 h)\n{}", lines.join("\n")));
    }
    // An incident whose fix is committed is not open work: listing it would have agents fix it again.
    let incidents: Vec<crate::types::Incident> = rt.store.read(|d| d.incidents.iter().flatten().rev().filter(|i| !["resolved", "dismissed"].contains(&i.status.as_str()) && i.fix_commit.is_none()).take(10).cloned().collect());
    if !incidents.is_empty() {
        let lines: Vec<String> = incidents.iter().map(|i| format!("- {} [{}] {}× {}\n  {}", i.id, i.source, i.count, i.title, take(&i.detail, 400))).filter(|s| want(s)).collect();
        parts.push(format!("OPEN INCIDENTS (Monitor)\n{}", lines.join("\n")));
    }
    if crate::github::signed_in(ctx) {
        if let Ok(runs) = crate::aiops::runs(ctx, rt, None, None).await {
            let bad: Vec<String> = runs
                .iter()
                .filter(|r| r.conclusion.as_deref().is_some_and(|c| !["success", "skipped", "neutral"].contains(&c)))
                .take(5)
                .map(|r| format!("- {} on {}: {} {}", if r.name.is_empty() { "workflow" } else { &r.name }, if r.branch.is_empty() { "?" } else { &r.branch }, r.conclusion.clone().unwrap_or_default(), r.url))
                .collect();
            if !bad.is_empty() {
                parts.push(format!("CI (GitHub Actions) — not passing\n{}", bad.join("\n")));
            }
        }
    }
    if parts.is_empty() {
        let names: Vec<String> = files.iter().map(|f| rel(f)).collect();
        return format!(
            "No errors or warnings found{} (log files: {}; set Monitor → app log file to watch your app's log).",
            filter.map(|f| format!(" matching \"{f}\"")).unwrap_or_default(),
            if names.is_empty() { "none".into() } else { names.join(", ") }
        );
    }
    take(&redact_secrets(&parts.join("\n\n")), 14_000).to_string()
}
