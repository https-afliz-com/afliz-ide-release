//! When a task fails, KOY tries again (up to MAX_RETRIES times, each attempt told why the last one failed) — unless a
//! retry can't help or would do harm: the reason won't change, attempts used up, overdue, already done by another task,
//! a duplicate is under way, or its change was already applied.

use crate::types::{ChangeSet, Task};
use crate::util::{now_ms, parse_ms};
use std::collections::HashSet;

pub const MAX_RETRIES: i64 = 2;
const OVERDUE_MS: i64 = 24 * 3_600_000;

#[derive(Debug, PartialEq)]
pub enum RetryDecision {
    Retry(i64),
    Skip(String),
}

fn norm(s: &str) -> String {
    let s = crate::re!(r"^\[[^\]]*\]\s*").replace(&s.to_lowercase(), "").into_owned();
    crate::re!(r"[^a-z0-9]+").replace_all(&s, " ").trim().to_string()
}

/// The first task of a retry chain (t-5 → retried as t-6 → t-7: all have root t-5).
pub fn chain_root(t: &Task, all: &[Task]) -> String {
    let mut cur = t.clone();
    let mut seen = HashSet::new();
    while let Some(prev_id) = cur.retry_of.clone() {
        if !seen.insert(cur.id.clone()) {
            break;
        }
        match all.iter().find(|x| x.id == prev_id) {
            Some(p) => cur = p.clone(),
            None => break,
        }
    }
    cur.id
}

fn waived(t: &Task) -> bool {
    t.result.as_ref().is_some_and(|r| crate::re!(r"(?im)^\s*WAIVE:").is_match(&r.summary))
}

pub fn retry_decision(t: &Task, all: &[Task], changesets: &[ChangeSet]) -> RetryDecision {
    retry_decision_at(t, all, changesets, now_ms())
}
pub fn retry_decision_at(t: &Task, all: &[Task], changesets: &[ChangeSet], now: i64) -> RetryDecision {
    let attempt = t.attempt.unwrap_or(1) + 1;
    let permanent = crate::re!(r"(?i)no API key|POLICY_DENIED|policies don't allow|DATA_TRANSFER_BLOCKED|Data transfer .* blocked|MODEL_UNAVAILABLE|No usable model|No model resolved|budget|limit reached|outside the task scope|read-only|Declined|ELEVATED_ACCESS|Trust");
    // KOY's reason, without what the agent said quoted after it ("Step limit reached", any word a model chose).
    let reason = t.next_action.split(" (the agent said").next().unwrap_or("");
    if permanent.is_match(reason) {
        return RetryDecision::Skip("a retry would fail the same way".into());
    }
    // A security audit's agent: the audit counts its budget and decides what happens without its result.
    if t.loop_run_id.as_deref().is_some_and(crate::security::audit_run::is_audit_id) {
        return RetryDecision::Skip("the security audit goes on without it".into());
    }
    // A read-only review's blocking findings are its result: reading the same code again finds them again.
    if t.access.filesystem == "read" && reason.contains("unresolved blocking findings") {
        return RetryDecision::Skip("its blocking findings stand until they are fixed".into());
    }
    if attempt > MAX_RETRIES + 1 {
        return RetryDecision::Skip(format!("tried {} times", MAX_RETRIES + 1));
    }
    if now - parse_ms(&t.created_at).unwrap_or(0) > OVERDUE_MS {
        return RetryDecision::Skip("overdue (created more than a day ago)".into());
    }
    // Told why its last WAIVE failed, it concluded the same: a third attempt would only spend the budget again.
    if waived(t) && t.retry_of.as_ref().and_then(|p| all.iter().find(|x| &x.id == p)).is_some_and(waived) {
        return RetryDecision::Skip("it reached the same conclusion twice (WAIVE)".into());
    }
    let root = chain_root(t, all);
    let goal = norm(&t.goal);
    let others: Vec<&Task> = all.iter().filter(|x| x.id != t.id && chain_root(x, all) != root && x.role == t.role && norm(&x.goal) == goal).collect();
    if let Some(d) = others.iter().find(|x| x.status == "done") {
        return RetryDecision::Skip(format!("already done by {}", d.id));
    }
    if let Some(d) = others.iter().find(|x| ["queued", "running", "awaiting-approval", "paused", "recovery-required"].contains(&x.status.as_str())) {
        return RetryDecision::Skip(format!("a duplicate is already {} ({})", d.status, d.id));
    }
    let chain: Vec<String> = all.iter().filter(|x| chain_root(x, all) == root).map(|x| x.id.clone()).collect();
    if let Some(c) = changesets.iter().find(|c| chain.contains(&c.task_id) && ["approved", "committed"].contains(&c.status.as_str())) {
        return RetryDecision::Skip(format!("its change is already applied ({}) — retrying would apply it twice", c.id));
    }
    RetryDecision::Retry(attempt)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::iso_ms;
    const NOW: i64 = 1_791_460_800_000; // 2026-10-08T12:00:00Z
    fn task(f: impl FnOnce(&mut Task)) -> Task {
        let mut t = Task { id: "t-1".into(), goal: "Add multiply to src/math.js".into(), role: "implement".into(), status: "failed".into(), next_action: "Required evidence missing: tests".into(), created_at: iso_ms(NOW - 60_000), attempt: Some(1), ..Default::default() };
        f(&mut t);
        t
    }
    fn cs(task_id: &str, status: &str) -> ChangeSet {
        ChangeSet { id: format!("cs-{task_id}"), task_id: task_id.into(), status: status.into(), ..Default::default() }
    }
    fn skip(r: RetryDecision) -> String {
        match r {
            RetryDecision::Skip(s) => s,
            RetryDecision::Retry(a) => panic!("retried (attempt {a})"),
        }
    }
    #[test]
    fn only_the_reason_itself_can_rule_out_a_retry() {
        // What the agent said, quoted in the reason, isn't why it failed (t-14: "Step limit reached" ended the chain).
        let quoted = task(|t| t.next_action = "Missing files: the goal names src/a.js, but the agent finished without writing it. The retry must create src/a.js (the agent said: Step limit reached).".into());
        assert_eq!(retry_decision_at(&quoted, &[quoted.clone()], &[], NOW), RetryDecision::Retry(2));
        let said = task(|t| t.next_action = "Missing files: the goal names src/a.js (the agent said: the budget is read-only).".into());
        assert_eq!(retry_decision_at(&said, &[said.clone()], &[], NOW), RetryDecision::Retry(2));
        // KOY's own reasons still do.
        for why in ["Budget limit reached — resume, retry, or review the partial changes", "src/a.js is outside the task scope", "Model call failed: DeepSeek rate limit reached — try again shortly"] {
            let t = task(|t| t.next_action = why.into());
            assert_eq!(skip(retry_decision_at(&t, &[t.clone()], &[], NOW)), "a retry would fail the same way", "{why}");
        }
    }
    #[test]
    fn a_reviews_blocking_findings_are_not_reviewed_again() {
        let review = task(|t| {
            t.role = "cybersecurity".into();
            t.access.filesystem = "read".into();
            t.next_action = "Required evidence missing: unresolved blocking findings".into();
        });
        assert_eq!(skip(retry_decision_at(&review, &[review.clone()], &[], NOW)), "its blocking findings stand until they are fixed");
        // A builder that reported a blocker of its own may still fix it on a retry.
        let builder = task(|t| t.next_action = "Required evidence missing: unresolved blocking findings".into());
        assert_eq!(retry_decision_at(&builder, &[builder.clone()], &[], NOW), RetryDecision::Retry(2));
    }
    #[test]
    fn retries_a_plain_failure_twice() {
        assert_eq!(retry_decision_at(&task(|_| {}), &[task(|_| {})], &[], NOW), RetryDecision::Retry(2));
        let third = task(|t| t.attempt = Some(3));
        assert_eq!(skip(retry_decision_at(&third, &[third.clone()], &[], NOW)), "tried 3 times");
    }
    #[test]
    fn the_same_waive_twice_is_not_tried_a_third_time() {
        let result = |s: &str| Some(crate::types::TaskResult { summary: s.into(), findings: vec![] });
        let first = task(|t| {
            t.result = result("WAIVE: every package is already patched");
            t.retried_by = Some("t-2".into());
        });
        let second = task(|t| {
            t.id = "t-2".into();
            t.retry_of = Some("t-1".into());
            t.attempt = Some(2);
            t.result = result("WAIVE: npm test can't run here");
        });
        assert!(skip(retry_decision_at(&second, &[first.clone(), second.clone()], &[], NOW)).contains("same conclusion"));
        // One waive gets its retry; so does an attempt that failed after trying something else.
        assert_eq!(retry_decision_at(&first, &[first.clone()], &[], NOW), RetryDecision::Retry(2));
        let tried = task(|t| {
            t.id = "t-2".into();
            t.retry_of = Some("t-1".into());
            t.attempt = Some(2);
            t.result = result("Changed the override, tests still fail");
        });
        assert_eq!(retry_decision_at(&tried, &[first, tried.clone()], &[], NOW), RetryDecision::Retry(3));
    }
    #[test]
    fn never_retries_what_cant_change() {
        let t = task(|_| {});
        assert_eq!(skip(retry_decision_at(&task(|t| t.next_action = "Claude has no API key — add one".into()), &[], &[], NOW)), "a retry would fail the same way");
        assert!(skip(retry_decision_at(&task(|t| t.created_at = iso_ms(NOW - 2 * 86_400_000)), &[], &[], NOW)).contains("overdue"));
        let done = task(|t| {
            t.id = "t-9".into();
            t.status = "done".into();
        });
        assert_eq!(skip(retry_decision_at(&t, &[t.clone(), done], &[], NOW)), "already done by t-9");
        let running = task(|t| {
            t.id = "t-9".into();
            t.status = "running".into();
            t.goal = "add MULTIPLY to src/math.js".into();
        });
        assert_eq!(skip(retry_decision_at(&t, &[t.clone(), running], &[], NOW)), "a duplicate is already running (t-9)");
        assert!(skip(retry_decision_at(&t, &[t.clone()], &[cs("t-1", "committed")], NOW)).contains("already applied (cs-t-1)"));
        // Its own earlier attempts are not "duplicates".
        let second = task(|t| {
            t.id = "t-2".into();
            t.retry_of = Some("t-1".into());
            t.attempt = Some(2);
        });
        let first = task(|t| t.retried_by = Some("t-2".into()));
        assert_eq!(retry_decision_at(&second, &[first, second.clone()], &[], NOW), RetryDecision::Retry(3));
    }
}
