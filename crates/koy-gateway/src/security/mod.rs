//! CyberSecurity's method: a source-first security review whose results are structured records.
//!
//! Adapted from cloudflare/security-audit-skill (MIT, Copyright (c) 2025-2026 Cloudflare, Inc.; commit c1c8a8c; the
//! licence is in THIRD_PARTY_NOTICES.md). Its guidance mode is the agent's brief (data/agent-briefs.json), its attack
//! classes ship in data/security/*.md, and `findings` is its findings validator, ported to Rust.
//!
//! - The project's stack picks which attack-class companions go into the agent's context (`stack::detect`), condensed;
//!   the agent reads a companion in full with `read_file koy:security/<FILE>.md`.
//! - The agent finishes with `records` in the report-schema shape: `confirmed` (with severity and the fix),
//!   `needs_validation` (no severity; the exact missing fact) or `rejected`. KOY sorts and validates them, checks that
//!   every cited file and line exists, and sends the agent back what is wrong (twice) before it keeps what is valid.
//! - Confirmed records become the task's findings — one line each, with the fix — which is what the Troubleshooter
//!   after it reads. needs_validation and rejected records stay with the task (its evidence) and never reach a fixer.
//!
//! Execution: KOY has no OS-enforced sandbox — a task's Git worktree keeps its files apart, nothing more (no network,
//! environment, filesystem or resource isolation). So the reviewer never runs the project's code; `source_command`
//! is all it may run, and what only running the code could prove is `needs_validation` with a safe plan.

pub mod audit;
pub mod audit_run;
pub mod findings;
pub mod ledger;
pub mod stack;

use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;

/// The agent that reviews with this method.
pub const REVIEWER: &str = "cybersecurity";
pub fn reviews(role: &str) -> bool {
    role == REVIEWER
}

pub struct Companion {
    pub key: &'static str,
    pub title: &'static str,
    text: &'static str,
}
macro_rules! companion {
    ($key:literal, $title:literal) => {
        Companion { key: $key, title: $title, text: include_str!(concat!("../../data/security/", $key, ".md")) }
    };
}
pub const COMPANIONS: &[Companion] = &[
    companion!("ATTACK-CLASSES", "Core attack classes"),
    companion!("AI-AND-LLM", "AI, LLM and agents"),
    companion!("WEB-PROTOCOL-AND-AUTH", "HTTP protocol and authentication"),
    companion!("CLIENT-SIDE", "Client side and browser"),
    companion!("DESKTOP-MOBILE-AND-LOCAL-IPC", "Desktop, mobile and local IPC"),
    companion!("SUPPLY-CHAIN-AND-RELEASE", "Supply chain and release"),
    companion!("CLOUD-AND-DEPLOYMENT", "Cloud and deployment"),
    companion!("DATA-ISOLATION-AND-LIFECYCLE", "Data isolation and lifecycle"),
    companion!("PROTOCOLS-RPC-AND-MESSAGING", "Protocols, RPC and messaging"),
    companion!("MEMORY-SAFETY-AND-BINARY", "Memory safety and binaries"),
    companion!("RESOURCE-EXHAUSTION-AND-AVAILABILITY", "Resource exhaustion and availability"),
];
pub fn companion(key: &str) -> Option<&'static Companion> {
    COMPANIONS.iter().find(|c| c.key == key)
}
impl Companion {
    /// The text an agent reads: without the attribution comment at the top.
    pub fn body(&self) -> &'static str {
        without_comment(self.text)
    }
    /// Condensed for an everyday review: the domain's core discipline (Cloudflare's wording) and its class names.
    pub fn digest(&self) -> String {
        let body = self.body();
        let mut out = vec![format!("{} (read_file koy:security/{}.md for all of it):", self.title.to_uppercase(), self.key)];
        if let Some(i) = body.find("## Core discipline") {
            if let Some(block) = body[i..].split("```").nth(1) {
                out.extend(block.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string));
            }
        }
        let classes: Vec<&str> = body.lines().filter_map(|l| l.trim().strip_prefix("**").and_then(|r| r.strip_suffix("**"))).collect();
        if !classes.is_empty() {
            out.push(format!("- Classes: {}.", classes.join("; ")));
        }
        out.join("\n")
    }
}

/// A data file's text without its leading `<!-- … -->` (the attribution, for the source tree, not for agents or the UI).
pub fn without_comment(text: &str) -> &str {
    match text.strip_prefix("<!--").and_then(|r| r.find("-->").map(|i| &r[i + 3..])) {
        Some(rest) => rest.trim_start(),
        None => text,
    }
}
/// KOY's built-in security-review skill (it replaces the AI Harness skill of that key).
pub fn review_skill() -> &'static str {
    without_comment(include_str!("../../data/security/security-review.md"))
}

/// KOY's condensed core classes (koy:security/ATTACK-CLASSES.md has them in full).
const CORE: &str = "CORE ATTACK CLASSES (read_file koy:security/ATTACK-CLASSES.md for all of it):
- Injection: untrusted input to a dangerous sink (SQL, HTML, shell, template, file path, redirect, deserialization); also second-order (stored safely, used unsafely later) and through field names, keys, headers and metadata.
- Access control: the right permission, for the right resource, by the right mechanism, on every path to the same state change (bulk, export and import too).
- Resource and file handling: path traversal (symlinks, encodings), SSRF (redirects, DNS rebinding, URL parser differentials), unsafe deserialization, archive extraction, temp files, TOCTOU.
- Cryptography and secrets: weak randomness for tokens, hardcoded or logged secrets, missing MAC checks, timing-unsafe comparison, a crypto failure that falls back to none.
- Business logic: skipped or replayed steps, check-then-act races, numeric edge cases, the posture when config or a dependency is missing.
- Feature abuse and data leakage: export/import, search as an oracle, enumeration through side effects, preview links, user-set URLs the server fetches.
- Chained trust: what component A guarantees against what B assumes; scope growth after delegation or refresh; restore and rollback re-checking ownership.
- Obvious things: secrets in the repository, debug gates, eval/exec with dynamic input, wildcard CORS with credentials, open redirects. A flag is not a finding: trace the impact first.";

/// The record shapes, for the finish action (the schema is koy:security/report-schema.json).
const RECORDS: &str = "FINISH WITH RECORDS: finish {\"summary\": \"<what you reviewed>\", \"records\": [...]} — one record per candidate; [] when nothing qualifies. KOY checks every record against the report schema and that each file and line exists, and sends back what is wrong.
- confirmed: {\"verdict\":\"confirmed\",\"fingerprint\":\"<stable-id, e.g. src-auth-session-fixation>\",\"title\",\"description\",\"root_cause\",\"intended_behavior\",\"trace\":[{\"kind\":\"entrypoint|propagation|sink\",\"file\",\"line\",\"scope\":\"<function>\",\"description\"}],\"evidence\":[{\"file\",\"line\",\"description\"}],\"conditions\":[{\"kind\":\"authentication_level|authorization_role|user_interaction|system_configuration|network_routing|environmental_dependency|data_state|timing_dependency|third_party_dependency\",\"description\"}],\"execution\":{\"attacker_perspective\",\"payloads\":[\"...\"],\"instructions\":[\"...\"],\"observed_result\":\"<what the source makes happen>\"},\"remediation\":{\"strategy\":\"<the fix>. Regression test: <the test>\",\"code_changes\":[{\"file_name\",\"fixed_code\"}]},\"severity\":{\"likelihood\":{\"score\",\"reason\"},\"impact\":{\"score\",\"reason\"},\"overall_severity\":\"critical|high|medium|low|informational\"},\"confidence\":{\"score\":\"low|medium|high\",\"reason\"}}
- needs_validation: {\"verdict\":\"needs_validation\",\"fingerprint\",\"title\",\"description\",\"claimed_root_cause\",\"trace\",\"evidence\",\"blockers\":[\"<the exact missing fact>\"],\"validation_plan\":{\"local\":\"<safe local check>\",\"deployment\":\"<what the owner checks>\"}} — no severity, execution or remediation.
- rejected: {\"verdict\":\"rejected\",\"fingerprint\",\"title\",\"description\",\"claimed_root_cause\",\"trace\",\"evidence\",\"reason\":\"<why it does not hold>\"}
A trace runs entrypoint → propagation… → sink; paths are relative to the project root; every listed field is required.";

/// How much of the companions an everyday review gets (characters); the rest is named, to read on demand.
const COMPANION_BUDGET: usize = 5_000;

/// What the reviewer gets beyond its brief: the core classes, the companions this project's stack calls for (as many
/// condensed as fit the budget, the others named), and the record shapes.
pub fn guidance(root: &Path) -> String {
    let picks = stack::detect(root);
    let mut out = vec!["SECURITY REVIEW GUIDANCE (the attack classes for this project; read the code against them):".to_string()];
    out.push(if picks.is_empty() { "Stack: nothing specific detected — the core classes apply.".to_string() } else { format!("Stack: {}.", picks.iter().map(|p| format!("{} ({})", p.key, p.why)).collect::<Vec<_>>().join("; ")) });
    out.push(CORE.to_string());
    let (mut used, mut later) = (0usize, vec![]);
    for p in &picks {
        let Some(c) = companion(p.key) else { continue };
        let d = c.digest();
        if used + d.len() <= COMPANION_BUDGET {
            used += d.len();
            out.push(d);
        } else {
            later.push(format!("koy:security/{}.md", c.key));
        }
    }
    if !later.is_empty() {
        out.push(format!("ALSO RELEVANT (read_file when the change touches it): {}.", later.join(", ")));
    }
    out.push(RECORDS.to_string());
    out.join("\n\n")
}

/// `read_file koy:security/<FILE>`: the full guidance and the schema (None: not one of them).
pub fn read_guidance(path: &str) -> Option<Result<String, String>> {
    let name = path.strip_prefix("koy:security/")?;
    if name == "report-schema.json" {
        return Some(Ok(include_str!("../../data/security/report-schema.json").to_string()));
    }
    let key = name.strip_suffix(".md").unwrap_or(name);
    Some(companion(key).map(|c| c.body().to_string()).ok_or_else(|| format!("no such guidance: {name} — the files are {}", COMPANIONS.iter().map(|c| format!("koy:security/{}.md", c.key)).collect::<Vec<_>>().join(", "))))
}

/// Commands that read the source and run none of the project's code: Git's read-only commands, listing, the readers
/// (inside the project), and npm audit (it reads package-lock.json; no script runs).
pub fn source_command(command: &str) -> bool {
    let c = command.trim();
    crate::re!(r"^(git (status|diff|log|show|branch|rev-parse|remote -v)\b|ls\b|pwd$|npm audit( --json)?$)").is_match(c) || (crate::re!(r"^(cat|head|tail|wc) [\w./-]+$").is_match(c) && !c.contains("..") && !c.split(' ').nth(1).is_some_and(|a| a.starts_with('/') || a.starts_with('~')))
}
/// What the reviewer is told it may run.
pub const SOURCE_COMMANDS: &[&str] = &["git status", "git diff", "git log", "git show", "ls", "cat <file>", "head <file>", "npm audit"];

/// Records sorted by fingerprint (KOY's job, not the model's); anything without a string fingerprint goes last.
pub fn sorted(mut records: Vec<Value>) -> Vec<Value> {
    records.sort_by(|a, b| {
        let k = |v: &Value| v.get("fingerprint").and_then(Value::as_str).map(str::to_string);
        match (k(a), k(b)) {
            (Some(x), Some(y)) => x.cmp(&y),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => std::cmp::Ordering::Equal,
        }
    });
    records
}

/// Every cited file exists in the project and has the cited line: a record is grounded in the source it names.
pub fn source_errors(records: &[Value], root: &Path) -> Vec<String> {
    let mut lines: HashMap<String, Option<usize>> = HashMap::new();
    let mut out = vec![];
    for (i, r) in records.iter().enumerate() {
        for field in ["trace", "evidence"] {
            for (j, e) in r.get(field).and_then(Value::as_array).into_iter().flatten().enumerate() {
                let (Some(file), Some(line)) = (e.get("file").and_then(Value::as_str), e.get("line").and_then(Value::as_u64)) else { continue };
                if !findings::is_safe_relative_source_path(file) {
                    continue; // the validator reports it
                }
                let n = *lines.entry(file.to_string()).or_insert_with(|| std::fs::read(root.join(file)).ok().map(|b| String::from_utf8_lossy(&b).lines().count().max(1)));
                match n {
                    None => out.push(findings::escape_unsafe(&format!("$[{i}].{field}[{j}].file: {file} is not a file in the project"))),
                    Some(n) if line as usize > n => out.push(findings::escape_unsafe(&format!("$[{i}].{field}[{j}].line: {file} has {n} lines, not {line}"))),
                    _ => {}
                }
            }
        }
        if out.len() >= findings::VALIDATION_ERRORS {
            out.truncate(findings::VALIDATION_ERRORS);
            break;
        }
    }
    out
}

/// What is wrong with a reviewer's records (empty: they stand as they are).
pub fn problems(records: &[Value], root: &Path) -> Vec<String> {
    let mut e = findings::validate_findings(&Value::Array(records.to_vec()));
    if e.is_empty() {
        e = source_errors(records, root);
    }
    e
}

/// After the reviewer has been told: the records that stand on their own (valid, grounded, the first of a fingerprint),
/// and how many were left out.
pub fn keep_valid(records: Vec<Value>, root: &Path) -> (Vec<Value>, usize) {
    let total = records.len();
    let mut kept: Vec<Value> = vec![];
    for r in records {
        let fp = r.get("fingerprint").cloned();
        if kept.iter().any(|k| k.get("fingerprint") == fp.as_ref()) {
            continue;
        }
        if problems(std::slice::from_ref(&r), root).is_empty() {
            kept.push(r);
        }
    }
    let dropped = total - kept.len();
    (kept, dropped)
}

fn verdict(r: &Value) -> &str {
    r.get("verdict").and_then(Value::as_str).unwrap_or("")
}
pub fn severity(r: &Value) -> &str {
    r.pointer("/severity/overall_severity").and_then(Value::as_str).unwrap_or("informational")
}
fn rank(s: &str) -> usize {
    ["critical", "high", "medium", "low", "informational"].iter().position(|x| *x == s).unwrap_or(5)
}
/// Where a record points: its sink (the trace's last step), else its first evidence.
pub fn location(r: &Value) -> String {
    let at = r.get("trace").and_then(Value::as_array).and_then(|t| t.last()).or_else(|| r.get("evidence").and_then(Value::as_array).and_then(|e| e.first()));
    at.map(|a| format!("{}:{}", a.get("file").and_then(Value::as_str).unwrap_or("?"), a.get("line").and_then(Value::as_u64).unwrap_or(0))).unwrap_or_default()
}
fn text<'a>(r: &'a Value, k: &str) -> &'a str {
    r.get(k).and_then(Value::as_str).unwrap_or("")
}

/// The hand-off to the Troubleshooter: one line per confirmed record, most severe first — SEVERITY · FILE:LINE · TITLE —
/// FIX: <the smallest fix and its regression test>. (CRITICAL leads the line: a critical finding is a blocking one.)
pub fn handoff(records: &[Value]) -> Vec<String> {
    let mut c: Vec<&Value> = records.iter().filter(|r| verdict(r) == "confirmed").collect();
    c.sort_by_key(|r| rank(severity(r)));
    c.into_iter()
        .map(|r| format!("{} · {} · {} — FIX: {}", severity(r).to_uppercase(), location(r), text(r, "title"), r.pointer("/remediation/strategy").and_then(Value::as_str).unwrap_or("").replace('\n', " ")))
        .collect()
}

/// "Security review: 1 high and 1 medium confirmed · 2 need validation · 1 rejected."
pub fn tally(records: &[Value]) -> String {
    let mut by: Vec<(usize, &str, usize)> = vec![];
    for r in records.iter().filter(|r| verdict(r) == "confirmed") {
        let s = severity(r);
        match by.iter_mut().find(|x| x.1 == s) {
            Some(x) => x.2 += 1,
            None => by.push((rank(s), s, 1)),
        }
    }
    by.sort();
    let confirmed = if by.is_empty() {
        "nothing confirmed".to_string()
    } else {
        let parts: Vec<String> = by.iter().map(|(_, s, n)| format!("{n} {s}")).collect();
        let joined = match parts.len() {
            1 => parts[0].clone(),
            _ => format!("{} and {}", parts[..parts.len() - 1].join(", "), parts[parts.len() - 1]),
        };
        format!("{joined} confirmed")
    };
    let nv = records.iter().filter(|r| verdict(r) == "needs_validation").count();
    let rj = records.iter().filter(|r| verdict(r) == "rejected").count();
    let mut out = vec![confirmed];
    if nv > 0 {
        out.push(format!("{nv} need{} validation", if nv == 1 { "s" } else { "" }));
    }
    if rj > 0 {
        out.push(format!("{rj} rejected"));
    }
    format!("Security review: {}.", out.join(" · "))
}

/// What the finish action carries for a reviewer: `records`, or record objects put in `findings` (accepted too).
pub fn records_from(args: &serde_json::Map<String, Value>) -> Option<Vec<Value>> {
    if let Some(r) = args.get("records").and_then(Value::as_array) {
        return Some(r.clone());
    }
    let f = args.get("findings").and_then(Value::as_array)?;
    (!f.is_empty() && f.iter().all(|x| x.get("verdict").is_some())).then(|| f.clone())
}

/// What the reviewer is told when its records don't hold (at most 12 of the problems).
pub fn refusal(errors: &[String]) -> String {
    let more = if errors.len() > 12 { format!("\n…and {} more", errors.len() - 12) } else { String::new() };
    format!(
        "NOT FINISHED: KOY checked your records against the report schema and the source, and {} wrong:\n{}{more}\nFix them and finish again with every record (a candidate you can't support is needs_validation or rejected, not confirmed).",
        if errors.len() == 1 { "this is" } else { "these are" },
        errors.iter().take(12).map(|e| format!("- {e}")).collect::<Vec<_>>().join("\n")
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn rec(verdict: &str, fp: &str, sev: Option<&str>, file: &str, line: u64) -> Value {
        let t = json!([{ "kind": "entrypoint", "file": file, "line": line, "scope": "f", "description": "Input arrives." }]);
        let e = json!([{ "file": file, "line": line, "description": "No check." }]);
        match verdict {
            "confirmed" => json!({
                "verdict": "confirmed", "fingerprint": fp, "title": format!("Title {fp}"), "description": "d", "root_cause": "r", "intended_behavior": "i", "trace": t, "evidence": e, "conditions": [],
                "execution": { "attacker_perspective": "a", "payloads": ["p"], "instructions": ["s"], "observed_result": "o" },
                "remediation": { "strategy": format!("Check it in {file}. Regression test: a test for {fp}") },
                "severity": { "likelihood": { "score": "high", "reason": "r" }, "impact": { "score": sev.unwrap(), "reason": "r" }, "overall_severity": sev.unwrap() },
                "confidence": { "score": "high", "reason": "r" }
            }),
            "needs_validation" => json!({ "verdict": "needs_validation", "fingerprint": fp, "title": "nv", "description": "d", "claimed_root_cause": "c", "trace": t, "evidence": e, "blockers": ["Whether the proxy strips the header is not in the repository."], "validation_plan": { "deployment": "The owner checks the proxy config." } }),
            _ => json!({ "verdict": "rejected", "fingerprint": fp, "title": "rj", "description": "d", "claimed_root_cause": "c", "trace": t, "evidence": e, "reason": "The wrapper checks it." }),
        }
    }
    fn project() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("src")).unwrap();
        std::fs::write(d.path().join("src/a.js"), "one\ntwo\nthree\n").unwrap();
        d
    }

    #[test]
    fn every_companion_ships_with_its_attribution_and_a_digest() {
        for c in COMPANIONS {
            assert!(c.text.starts_with("<!-- Adapted from cloudflare/security-audit-skill (MIT)"), "{}", c.key);
            assert!(!c.body().contains("cloudflare/security-audit-skill"), "{}: the comment stays out of the agent's context", c.key);
            assert!(!c.body().contains("subagent_type"), "{}", c.key);
            if c.key != "ATTACK-CLASSES" {
                let d = c.digest();
                assert!(d.contains("Core discipline") || d.lines().count() > 3, "{}: {d}", c.key);
                assert!(d.contains("- Classes: "), "{}", c.key);
                assert!(d.len() < 2_600, "{} digest is {} chars", c.key, d.len());
            }
        }
        assert!(read_guidance("koy:security/AI-AND-LLM.md").unwrap().unwrap().starts_with("# AI, LLM, and Agent Hunting"));
        assert!(read_guidance("koy:security/report-schema.json").unwrap().unwrap().contains("\"needs_validation\""));
        assert!(read_guidance("koy:security/nope.md").unwrap().is_err());
        assert!(read_guidance("src/app.ts").is_none());
    }

    #[test]
    fn guidance_carries_only_the_companions_the_stack_selects_within_its_budget() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("package.json"), r#"{"dependencies":{"openai":"4","express":"4"}}"#).unwrap();
        let g = guidance(d.path());
        assert!(g.contains("AI, LLM AND AGENTS (read_file koy:security/AI-AND-LLM.md"));
        assert!(g.contains("HTTP PROTOCOL AND AUTHENTICATION"));
        assert!(!g.contains("MEMORY SAFETY") && !g.contains("DESKTOP, MOBILE"));
        assert!(g.contains("Stack: AI-AND-LLM (package.json: openai); WEB-PROTOCOL-AND-AUTH (package.json: express); SUPPLY-CHAIN-AND-RELEASE (package.json)."), "{g}");
        assert!(g.contains("FINISH WITH RECORDS"));
        // A project with every stack: the first ones condensed, the rest named.
        let all = tempfile::tempdir().unwrap();
        std::fs::write(all.path().join("package.json"), r#"{"dependencies":{"openai":"4","express":"4","react":"18","electron":"30","pg":"8","kafkajs":"2"}}"#).unwrap();
        std::fs::write(all.path().join("Dockerfile"), "FROM x").unwrap();
        std::fs::write(all.path().join("CMakeLists.txt"), "").unwrap();
        let g = guidance(all.path());
        assert!(g.contains("ALSO RELEVANT (read_file when the change touches it): "), "{g}");
        let companions: usize = g.split("\n\n").filter(|b| b.contains("(read_file koy:security/") && !b.starts_with("CORE")).map(str::len).sum();
        assert!(companions <= COMPANION_BUDGET, "{companions}");
        assert!(g.len() < 12_000, "{}", g.len());
        // Nothing detected: the core classes and the record shapes.
        let none = guidance(tempfile::tempdir().unwrap().path());
        assert!(none.contains("nothing specific detected") && none.contains("CORE ATTACK CLASSES") && !none.contains("ALSO RELEVANT"));
    }

    #[test]
    fn the_reviewer_runs_source_commands_only() {
        for ok in ["git diff", "git log -5", "git show HEAD", "ls src", "cat src/a.js", "npm audit", "npm audit --json", "wc src/a.js"] {
            assert!(source_command(ok), "{ok}");
        }
        for no in ["npm test", "npm run build", "cargo test", "npx vitest", "node src/a.js", "make test", "cat ../secret", "cat /etc/passwd", "npm audit fix", "python3 -m pytest", "git push"] {
            assert!(!source_command(no), "{no}");
        }
    }

    #[test]
    fn records_are_sorted_validated_and_grounded_in_the_source() {
        let d = project();
        let recs = sorted(vec![rec("rejected", "z-rj", None, "src/a.js", 1), rec("confirmed", "a-c", Some("high"), "src/a.js", 2)]);
        assert_eq!(recs[0]["fingerprint"], "a-c");
        assert_eq!(problems(&recs, d.path()), Vec::<String>::new());
        // A file that isn't there, a line past the end.
        let bad = vec![rec("confirmed", "a", Some("low"), "src/missing.js", 1), rec("rejected", "b", None, "src/a.js", 9)];
        let e = problems(&bad, d.path());
        assert!(e[0].contains("src/missing.js is not a file in the project"), "{e:?}");
        assert!(e.iter().any(|x| x.contains("src/a.js has 3 lines, not 9")), "{e:?}");
        // Schema problems come first, by path.
        let mut nv = rec("needs_validation", "c", None, "src/a.js", 1);
        nv["severity"] = json!({ "overall_severity": "high" });
        assert!(problems(&[nv.clone()], d.path()).iter().any(|x| x.contains("needs_validation finding must not contain \"severity\"")));
        let refused = refusal(&problems(&[nv.clone()], d.path()));
        assert!(refused.starts_with("NOT FINISHED: KOY checked your records"));
        // What stands after the reviewer was told: the valid ones, the first of a fingerprint.
        let (kept, dropped) = keep_valid(vec![rec("confirmed", "a", Some("medium"), "src/a.js", 1), nv, rec("rejected", "a", None, "src/a.js", 1), rec("rejected", "d", None, "src/a.js", 3)], d.path());
        assert_eq!(kept.iter().map(|r| r["fingerprint"].as_str().unwrap()).collect::<Vec<_>>(), ["a", "d"]);
        assert_eq!(dropped, 2);
    }

    #[test]
    fn confirmed_records_with_their_fix_are_the_troubleshooters_hand_off() {
        let recs = vec![
            rec("confirmed", "b", Some("medium"), "src/a.js", 2),
            rec("needs_validation", "c", None, "src/a.js", 1),
            rec("confirmed", "a", Some("critical"), "src/a.js", 3),
            rec("rejected", "d", None, "src/a.js", 1),
        ];
        let lines = handoff(&recs);
        assert_eq!(lines, [
            "CRITICAL · src/a.js:3 · Title a — FIX: Check it in src/a.js. Regression test: a test for a",
            "MEDIUM · src/a.js:2 · Title b — FIX: Check it in src/a.js. Regression test: a test for b",
        ]);
        // A critical one is a blocking finding for the completion gate (tasks::validate_evidence).
        assert!(crate::tasks::validate_evidence(&crate::types::EvidenceBundle { findings: lines, ..Default::default() }).contains(&"unresolved blocking findings".to_string()));
        assert_eq!(tally(&recs), "Security review: 1 critical and 1 medium confirmed · 1 needs validation · 1 rejected.");
        assert_eq!(tally(&[]), "Security review: nothing confirmed.");
        let mut args = serde_json::Map::new();
        args.insert("findings".into(), json!([recs[0].clone()]));
        assert_eq!(records_from(&args).unwrap().len(), 1);
        args.insert("findings".into(), json!(["HIGH · a line"]));
        assert!(records_from(&args).is_none());
    }
}
