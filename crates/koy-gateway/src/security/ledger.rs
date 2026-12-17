//! The coverage ledger: its coverage IDs and its validator — KOY's port of `validate-coverage-ledger.cjs` from
//! cloudflare/security-audit-skill (MIT, Copyright (c) 2025-2026 Cloudflare, Inc.; commit c1c8a8c; licence in
//! THIRD_PARTY_NOTICES.md).
//!
//! Ported: the required fields, canonical references and the coverage ID they derive (RFC 3986 percent-encoding,
//! joined with `::`), the state table (who owns a unit and what evidence each status carries), checks and their
//! owners, reviewed paths as the union of the checks' paths, archived attempts (fresh owners, increasing waves, no
//! reused evidence), unique and sorted IDs, one coverage ID per semantic tuple, and the size limits. Not ported: the
//! NFC check on canonical references (no normalization crate in KOY's dependencies; KOY derives the references it
//! writes itself) and the JSON-text preflight (serde_json's own limits and `findings::data_limit_errors` apply).

use super::findings::{escape_unsafe, has_visible_prose, is_safe_relative_source_path};
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};

pub const UNITS: usize = 10_000;
pub const COLLECTION_ITEMS: usize = 1000;
const MAX_TEXT: usize = 4096;
const ERRORS: usize = 100;
pub const REF_FIELDS: &[&str] = &["surface", "boundary", "subsystem", "attack_class"];
pub const REQUIRED: &[&str] = &[
    "coverage_id", "canonical_refs", "surface", "boundary", "subsystem", "attack_class", "starting_paths", "ordinary_attack_class_block", "selected_companion_blocks", "excluded_blocks",
    "prior_status", "attempts", "wave", "status", "agent_id", "reviewed_paths", "local_checks", "result_fingerprints", "unresolved",
];
pub const STATUSES: &[&str] = &["planned", "not_applicable", "out_of_scope", "in_progress", "covered", "candidate", "blocked", "deferred"];
pub const PRIOR_STATUSES: &[&str] = &[
    "new", "prior_confirmed_same_source", "prior_confirmed_changed_source", "prior_needs_validation", "prior_deferred", "prior_blocked", "prior_out_of_scope", "prior_covered_same_source",
    "prior_covered_changed_source", "prior_rejected_claim_changed", "none",
];
/// The quick profile's single, coarsened subsystem.
pub const QUICK_SUBSYSTEM: &str = "profile/quick/all-in-scope-subsystems";

pub fn is_safe_agent_id(v: &str) -> bool {
    crate::re!(r"^[a-z0-9][a-z0-9_-]{0,63}$").is_match(v) && !crate::re!(r"^(?:con|prn|aux|nul|com[1-9]|lpt[1-9])$").is_match(v)
}
fn is_fingerprint(v: &str) -> bool {
    crate::re!(r"^[A-Za-z0-9][A-Za-z0-9._:/@+-]*$").is_match(v)
}
pub fn is_visible_text(v: &Value, max: usize) -> bool {
    v.as_str().is_some_and(|s| !s.is_empty() && s.chars().count() <= max && s.trim() == s && has_visible_prose(s))
}
fn is_canonical_ref(v: &Value) -> bool {
    is_visible_text(v, 1024) && !crate::re!(r"[\p{Cc}\p{Cf}\p{Zl}\p{Zp}\p{Default_Ignorable_Code_Point}]").is_match(v.as_str().unwrap_or(""))
}

/// RFC 3986 percent-encoding of a canonical reference: only `A-Z a-z 0-9 - . _ ~` stay as they are.
pub fn encode_ref(s: &str) -> String {
    let mut out = String::new();
    for b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(*b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}
/// The coverage ID a unit's canonical references derive: surface::boundary::subsystem::attack_class[::lifecycle].
pub fn coverage_id(refs: &Map<String, Value>) -> Option<String> {
    let mut fields: Vec<&str> = REF_FIELDS.to_vec();
    if refs.contains_key("lifecycle") {
        fields.push("lifecycle");
    }
    if refs.len() != fields.len() || fields.iter().any(|f| !refs.get(*f).is_some_and(is_canonical_ref)) {
        return None;
    }
    Some(fields.iter().map(|f| encode_ref(refs[*f].as_str().unwrap())).collect::<Vec<_>>().join("::"))
}

fn q(v: &Value) -> String {
    escape_unsafe(&match v {
        Value::String(s) => serde_json::to_string(&crate::util::take(s, 256)).unwrap_or_default(),
        Value::Null | Value::Bool(_) | Value::Number(_) => v.to_string(),
        Value::Array(_) => "\"<array>\"".into(),
        Value::Object(_) => "\"<object>\"".into(),
    })
}

struct E(Vec<String>);
impl E {
    fn push(&mut self, m: String) {
        if self.0.len() < ERRORS {
            self.0.push(escape_unsafe(&m));
        }
    }
}

fn strings(v: Option<&Value>, at: &str, e: &mut E, allow_empty: bool, path: bool, fingerprint: bool) {
    let Some(a) = v.and_then(Value::as_array) else {
        e.push(format!("{at}: expected array"));
        return;
    };
    if !allow_empty && a.is_empty() {
        e.push(format!("{at}: must not be empty"));
    }
    if a.len() > COLLECTION_ITEMS {
        e.push(format!("{at}: exceeds {COLLECTION_ITEMS} entries"));
    }
    let mut seen = HashSet::new();
    for (i, x) in a.iter().take(COLLECTION_ITEMS).enumerate() {
        let ok = if path { x.as_str().is_some_and(is_safe_relative_source_path) } else { is_visible_text(x, MAX_TEXT) };
        if !ok {
            e.push(format!("{at}[{i}]: invalid {}", if path { "repository-relative path" } else { "text" }));
        } else if fingerprint && !x.as_str().is_some_and(is_fingerprint) {
            e.push(format!("{at}[{i}]: invalid fingerprint"));
        }
        if let Some(s) = x.as_str() {
            if !seen.insert(s.to_string()) {
                e.push(format!("{at}[{i}]: duplicate entry"));
            }
        }
    }
}

fn owned_artifact(v: &str, agent: &str) -> bool {
    let prefix = format!("agents/{agent}/artifacts/");
    is_safe_agent_id(agent) && is_safe_relative_source_path(v) && v.starts_with(&prefix) && v.len() > prefix.len()
}

fn checks(v: Option<&Value>, at: &str, e: &mut E) {
    let Some(a) = v.and_then(Value::as_array) else {
        e.push(format!("{at}: expected array"));
        return;
    };
    if a.len() > COLLECTION_ITEMS {
        e.push(format!("{at}: exceeds {COLLECTION_ITEMS} entries"));
    }
    for (i, c) in a.iter().take(COLLECTION_ITEMS).enumerate() {
        let base = format!("{at}[{i}]");
        let Some(o) = c.as_object() else {
            e.push(format!("{base}: expected object"));
            continue;
        };
        for f in ["agent_id", "reviewed_paths", "invariant", "method", "result", "artifact"] {
            if !o.contains_key(f) {
                e.push(format!("{base}: missing required field \"{f}\""));
            }
        }
        let agent = o.get("agent_id").and_then(Value::as_str).unwrap_or("");
        if !is_safe_agent_id(agent) {
            e.push(format!("{base}.agent_id: expected a canonical lowercase agent ID"));
        }
        strings(o.get("reviewed_paths"), &format!("{base}.reviewed_paths"), e, false, true, false);
        if !o.get("invariant").is_some_and(|x| is_visible_text(x, MAX_TEXT)) {
            e.push(format!("{base}.invariant: invalid text"));
        }
        let method = o.get("method").and_then(Value::as_str);
        if method != Some("source") && method != Some("local") {
            e.push(format!("{base}.method: expected \"source\" or \"local\""));
        }
        if !o.get("result").is_some_and(|x| is_visible_text(x, MAX_TEXT)) {
            e.push(format!("{base}.result: invalid text"));
        }
        match (method, o.get("artifact")) {
            (Some("source"), Some(a)) if !a.is_null() => e.push(format!("{base}.artifact: source-only check must use null")),
            (Some("local"), a) if !a.and_then(Value::as_str).is_some_and(|p| owned_artifact(p, agent)) => {
                e.push(format!("{base}.artifact: local check requires an artifact owned by agent {}", q(&Value::String(if is_safe_agent_id(agent) { agent.into() } else { "<agent-id>".into() }))))
            }
            _ => {}
        }
    }
}

/// Every reviewed path has a check that owns it, and every owned path is in the unit's reviewed paths.
fn path_ownership(u: &Map<String, Value>, base: &str, e: &mut E) {
    let (Some(paths), Some(cs)) = (u.get("reviewed_paths").and_then(Value::as_array), u.get("local_checks").and_then(Value::as_array)) else { return };
    let owned: HashSet<&str> = cs.iter().filter_map(|c| c.get("reviewed_paths").and_then(Value::as_array)).flatten().filter_map(Value::as_str).collect();
    let all: HashSet<&str> = paths.iter().filter_map(Value::as_str).collect();
    for p in &all {
        if !owned.contains(p) {
            e.push(format!("{base}.reviewed_paths: {} has no check owner", q(&Value::String(p.to_string()))));
        }
    }
    for p in &owned {
        if !all.contains(p) {
            e.push(format!("{base}.local_checks: owned path {} is absent from aggregate reviewed_paths", q(&Value::String(p.to_string()))));
        }
    }
}

fn len(u: &Map<String, Value>, f: &str) -> Option<usize> {
    u.get(f).and_then(Value::as_array).map(Vec::len)
}
fn state(u: &Map<String, Value>, base: &str, e: &mut E) {
    let status = u.get("status").and_then(Value::as_str).unwrap_or("");
    let empty = |f: &str, e: &mut E| {
        if len(u, f).is_some_and(|n| n > 0) {
            e.push(format!("{base}.{f}: unit with status \"{status}\" must keep this array empty"));
        }
    };
    let nonempty = |f: &str, e: &mut E| {
        if len(u, f).is_none_or(|n| n == 0) {
            e.push(format!("{base}.{f}: unit with status \"{status}\" requires entries"));
        }
    };
    let agent = u.get("agent_id");
    let owner = |e: &mut E| {
        if !agent.and_then(Value::as_str).is_some_and(is_safe_agent_id) {
            e.push(format!("{base}.agent_id: unit with status \"{status}\" requires a canonical lowercase agent ID"));
        }
    };
    if status != "candidate" {
        empty("result_fingerprints", e);
    }
    match status {
        "planned" => {
            if !agent.is_some_and(Value::is_null) {
                e.push(format!("{base}.agent_id: planned unit must be unassigned"));
            }
            empty("reviewed_paths", e);
            empty("local_checks", e);
            empty("unresolved", e);
        }
        "not_applicable" | "out_of_scope" | "deferred" => {
            if !agent.is_some_and(Value::is_null) {
                e.push(format!("{base}.agent_id: unit with status \"{status}\" must be unassigned"));
            }
            empty("reviewed_paths", e);
            empty("local_checks", e);
            nonempty("unresolved", e);
        }
        "in_progress" => {
            owner(e);
            empty("reviewed_paths", e);
            empty("local_checks", e);
            empty("unresolved", e);
        }
        "blocked" => {
            owner(e);
            nonempty("reviewed_paths", e);
            nonempty("local_checks", e);
            nonempty("unresolved", e);
        }
        "covered" => {
            owner(e);
            nonempty("reviewed_paths", e);
            nonempty("local_checks", e);
            empty("unresolved", e);
        }
        "candidate" => {
            owner(e);
            nonempty("reviewed_paths", e);
            nonempty("local_checks", e);
            nonempty("result_fingerprints", e);
        }
        _ => {}
    }
}

fn attempts(u: &Map<String, Value>, base: &str, e: &mut E) {
    let Some(a) = u.get("attempts").and_then(Value::as_array) else {
        e.push(format!("{base}.attempts: expected array"));
        return;
    };
    let wave = u.get("wave").and_then(Value::as_u64);
    let (mut owners, mut artifacts, mut prev) = (HashSet::<String>::new(), HashSet::<String>::new(), 0u64);
    for (i, at) in a.iter().take(COLLECTION_ITEMS).enumerate() {
        let ab = format!("{base}.attempts[{i}]");
        let Some(o) = at.as_object() else {
            e.push(format!("{ab}: expected object"));
            continue;
        };
        for f in ["wave", "status", "agent_id", "reviewed_paths", "local_checks", "result_fingerprints", "unresolved", "reassignment_reason"] {
            if !o.contains_key(f) {
                e.push(format!("{ab}: missing required field \"{f}\""));
            }
        }
        match o.get("wave").and_then(Value::as_u64).filter(|w| *w >= 1) {
            None => e.push(format!("{ab}.wave: expected a positive integer")),
            Some(w) => {
                if w <= prev {
                    e.push(format!("{ab}.wave: archived attempt waves must be strictly increasing"));
                }
                if wave.is_some_and(|cur| w >= cur) {
                    e.push(format!("{ab}.wave: archived attempt wave must precede current wave {}", wave.unwrap()));
                }
                prev = w;
            }
        }
        if !matches!(o.get("status").and_then(Value::as_str), Some("covered" | "candidate" | "blocked")) {
            e.push(format!("{ab}.status: expected \"covered\", \"candidate\", or \"blocked\""));
        }
        let agent = o.get("agent_id").and_then(Value::as_str).unwrap_or("");
        let fresh = if !is_safe_agent_id(agent) {
            e.push(format!("{ab}.agent_id: archived attempt requires a canonical lowercase agent ID"));
            false
        } else if owners.contains(agent) {
            e.push(format!("{ab}.agent_id: assignment owner must be fresh for each attempt"));
            false
        } else {
            true
        };
        strings(o.get("reviewed_paths"), &format!("{ab}.reviewed_paths"), e, true, true, false);
        checks(o.get("local_checks"), &format!("{ab}.local_checks"), e);
        path_ownership(o, &ab, e);
        strings(o.get("result_fingerprints"), &format!("{ab}.result_fingerprints"), e, true, false, true);
        strings(o.get("unresolved"), &format!("{ab}.unresolved"), e, true, false, false);
        if !o.get("reassignment_reason").is_some_and(|x| is_visible_text(x, MAX_TEXT)) {
            e.push(format!("{ab}.reassignment_reason: invalid text"));
        }
        state(o, &ab, e);
        for (j, c) in o.get("local_checks").and_then(Value::as_array).into_iter().flatten().enumerate() {
            if c.get("agent_id").and_then(Value::as_str).is_some_and(|x| owners.contains(x)) {
                e.push(format!("{ab}.local_checks[{j}].agent_id: prior assignment owner evidence must remain in its earlier attempt"));
            }
            if let Some(art) = c.get("artifact").and_then(Value::as_str) {
                if artifacts.contains(art) {
                    e.push(format!("{ab}.local_checks[{j}].artifact: artifact from an earlier attempt cannot be reused"));
                }
                if c.get("method").and_then(Value::as_str) == Some("local") {
                    artifacts.insert(art.to_string());
                }
            }
        }
        if fresh {
            owners.insert(agent.to_string());
        }
    }
    if u.get("agent_id").and_then(Value::as_str).is_some_and(|x| owners.contains(x)) {
        e.push(format!("{base}.agent_id: current assignment owner must be fresh after reassignment"));
    }
    for (j, c) in u.get("local_checks").and_then(Value::as_array).into_iter().flatten().enumerate() {
        if c.get("agent_id").and_then(Value::as_str).is_some_and(|x| owners.contains(x)) {
            e.push(format!("{base}.local_checks[{j}].agent_id: prior assignment owner evidence must remain in its archived attempt"));
        }
        if c.get("artifact").and_then(Value::as_str).is_some_and(|x| artifacts.contains(x)) {
            e.push(format!("{base}.local_checks[{j}].artifact: artifact from an archived attempt cannot be reused"));
        }
    }
}

fn unit_errors(v: &Value, i: usize) -> Vec<String> {
    let base = format!("$[{i}]");
    let Some(u) = v.as_object() else { return vec![format!("{base}: expected object")] };
    let mut e = E(vec![]);
    for f in REQUIRED {
        if !u.contains_key(*f) {
            e.push(format!("{base}: missing required field \"{f}\""));
        }
    }
    for f in REF_FIELDS {
        if !u.get(*f).is_some_and(|x| is_visible_text(x, MAX_TEXT)) {
            e.push(format!("{base}.{f}: invalid text"));
        }
    }
    if u.get("lifecycle").is_some_and(|x| !is_visible_text(x, MAX_TEXT)) {
        e.push(format!("{base}.lifecycle: invalid text"));
    }
    let mut expected = None;
    match u.get("canonical_refs").and_then(Value::as_object) {
        None => e.push(format!("{base}.canonical_refs: expected object")),
        Some(r) => {
            let mut fields: Vec<&str> = REF_FIELDS.to_vec();
            if r.contains_key("lifecycle") {
                fields.push("lifecycle");
            }
            for f in &fields {
                match r.get(*f) {
                    None => e.push(format!("{base}.canonical_refs: missing required field \"{f}\"")),
                    Some(x) if !is_canonical_ref(x) => e.push(format!("{base}.canonical_refs.{f}: invalid canonical reference")),
                    _ => {}
                }
            }
            if r.keys().any(|k| !fields.contains(&k.as_str())) {
                e.push(format!("{base}.canonical_refs: contains unexpected fields"));
            }
            if u.contains_key("lifecycle") != r.contains_key("lifecycle") {
                e.push(format!("{base}: lifecycle and canonical_refs.lifecycle must appear together"));
            }
            expected = coverage_id(r);
        }
    }
    match u.get("coverage_id") {
        Some(id) if is_visible_text(id, 65_536) => {
            if let Some(x) = &expected {
                if id.as_str() != Some(x.as_str()) {
                    e.push(format!("{base}.coverage_id: expected canonical ID {}", q(&Value::String(x.clone()))));
                }
            }
        }
        _ => e.push(format!("{base}.coverage_id: invalid text")),
    }
    strings(u.get("starting_paths"), &format!("{base}.starting_paths"), &mut e, false, true, false);
    if let Some(b) = u.get("ordinary_attack_class_block") {
        if !b.is_null() && !is_visible_text(b, MAX_TEXT) {
            e.push(format!("{base}.ordinary_attack_class_block: expected null or non-empty text"));
        }
    }
    strings(u.get("selected_companion_blocks"), &format!("{base}.selected_companion_blocks"), &mut e, true, false, false);
    match u.get("excluded_blocks").and_then(Value::as_array) {
        None => e.push(format!("{base}.excluded_blocks: expected array")),
        Some(a) => {
            let selected: HashSet<&str> = u.get("selected_companion_blocks").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).collect();
            let mut seen = HashSet::new();
            for (j, x) in a.iter().take(COLLECTION_ITEMS).enumerate() {
                let Some(o) = x.as_object() else {
                    e.push(format!("{base}.excluded_blocks[{j}]: expected object"));
                    continue;
                };
                if !o.get("block").is_some_and(|b| is_visible_text(b, MAX_TEXT)) {
                    e.push(format!("{base}.excluded_blocks[{j}].block: invalid text"));
                }
                if !o.get("reason").is_some_and(|b| is_visible_text(b, MAX_TEXT)) {
                    e.push(format!("{base}.excluded_blocks[{j}].reason: invalid text"));
                }
                if let Some(b) = o.get("block").and_then(Value::as_str) {
                    if !seen.insert(b) {
                        e.push(format!("{base}.excluded_blocks[{j}].block: duplicate entry"));
                    }
                    if selected.contains(b) {
                        e.push(format!("{base}.excluded_blocks[{j}].block: block is also selected"));
                    }
                }
            }
        }
    }
    if !u.get("prior_status").and_then(Value::as_str).is_some_and(|s| PRIOR_STATUSES.contains(&s)) {
        e.push(format!("{base}.prior_status: invalid value {}", q(u.get("prior_status").unwrap_or(&Value::Null))));
    }
    if !u.get("status").and_then(Value::as_str).is_some_and(|s| STATUSES.contains(&s)) {
        e.push(format!("{base}.status: invalid value {}", q(u.get("status").unwrap_or(&Value::Null))));
    }
    if !u.get("wave").and_then(Value::as_u64).is_some_and(|w| w >= 1) {
        e.push(format!("{base}.wave: expected a positive integer"));
    }
    if u.get("agent_id").is_some_and(|a| !a.is_null() && !a.as_str().is_some_and(is_safe_agent_id)) {
        e.push(format!("{base}.agent_id: expected null or a safe agent ID"));
    }
    attempts(u, &base, &mut e);
    strings(u.get("reviewed_paths"), &format!("{base}.reviewed_paths"), &mut e, true, true, false);
    checks(u.get("local_checks"), &format!("{base}.local_checks"), &mut e);
    path_ownership(u, &base, &mut e);
    strings(u.get("result_fingerprints"), &format!("{base}.result_fingerprints"), &mut e, true, false, true);
    strings(u.get("unresolved"), &format!("{base}.unresolved"), &mut e, true, false, false);
    state(u, &base, &mut e);
    e.0
}

fn semantic_key(u: &Value) -> Option<String> {
    let f = |k: &str| u.get(k).filter(|x| is_visible_text(x, MAX_TEXT)).cloned();
    let fields: Option<Vec<Value>> = REF_FIELDS.iter().map(|k| f(k)).collect();
    let life = match u.get("lifecycle") {
        None => Value::Null,
        Some(_) => f("lifecycle")?,
    };
    let mut v = fields?;
    v.push(life);
    Some(Value::Array(v).to_string())
}

/// Every problem with a coverage ledger (empty = valid).
pub fn validate(ledger: &Value) -> Vec<String> {
    let Some(units) = ledger.as_array() else { return vec!["$: expected a top-level array".into()] };
    if units.len() > UNITS {
        return vec![format!("$: exceeds {UNITS} coverage units")];
    }
    let limits = super::findings::data_limit_errors(ledger, "$");
    if !limits.is_empty() {
        return limits;
    }
    let mut e = E(vec![]);
    let (mut ids, mut semantics): (HashMap<String, (usize, Option<String>)>, HashMap<String, (String, usize)>) = (HashMap::new(), HashMap::new());
    let mut previous: Option<String> = None;
    for (i, u) in units.iter().enumerate() {
        if e.0.len() >= ERRORS {
            break;
        }
        for m in unit_errors(u, i) {
            e.push(m);
        }
        let Some(id) = u.get("coverage_id").and_then(Value::as_str) else { continue };
        let key = semantic_key(u);
        match ids.get(id) {
            Some((j, k)) => {
                let what = if key.is_some() && k.is_some() && k != &key { "canonical identity collision with different semantic fields" } else { "duplicate coverage ID" };
                e.push(format!("$[{i}].coverage_id: {what} at $[{j}]"));
            }
            None => {
                ids.insert(id.to_string(), (i, key.clone()));
            }
        }
        if let Some(k) = key {
            match semantics.get(&k) {
                Some((other, j)) if other != id => e.push(format!("$[{i}].canonical_refs: semantic tuple already uses coverage ID {} at $[{j}]", q(&Value::String(other.clone())))),
                Some(_) => {}
                None => {
                    semantics.insert(k, (id.to_string(), i));
                }
            }
        }
        if previous.as_deref().is_some_and(|p| p > id) {
            e.push(format!("$[{i}].coverage_id: units must be sorted lexicographically"));
        }
        previous = Some(id.to_string());
    }
    e.0
}

/// Ports of the validate-coverage-ledger.test.cjs cases that apply (the CLI cases have no counterpart here).
#[cfg(test)]
pub mod tests {
    use super::*;
    use serde_json::json;

    pub fn unit(surface: &str, status: &str) -> Value {
        let refs = json!({ "surface": surface, "boundary": "src/authz.ts#requireOwner", "subsystem": "packages/api", "attack_class": "ATTACK-CLASSES.md#Access control" });
        let id = coverage_id(refs.as_object().unwrap()).unwrap();
        let mut u = json!({
            "coverage_id": id, "canonical_refs": refs, "surface": surface, "boundary": "requireOwner", "subsystem": "api", "attack_class": "Access control",
            "starting_paths": ["src/router.ts"], "ordinary_attack_class_block": "ATTACK-CLASSES.md#Access control", "selected_companion_blocks": [], "excluded_blocks": [],
            "prior_status": "none", "attempts": [], "wave": 1, "status": status, "agent_id": null, "reviewed_paths": [], "local_checks": [], "result_fingerprints": [], "unresolved": []
        });
        let check = json!({ "agent_id": "hunter-1", "reviewed_paths": ["src/router.ts"], "invariant": "Only the owner updates a user.", "method": "source", "result": "requireOwner runs first.", "artifact": null });
        match status {
            "in_progress" => u["agent_id"] = json!("hunter-1"),
            "covered" | "candidate" | "blocked" => {
                u["agent_id"] = json!("hunter-1");
                u["reviewed_paths"] = json!(["src/router.ts"]);
                u["local_checks"] = json!([check]);
                if status == "candidate" {
                    u["result_fingerprints"] = json!(["src-router-owner"]);
                }
                if status == "blocked" {
                    u["unresolved"] = json!(["The proxy rule is not in the repository."]);
                }
            }
            "deferred" | "out_of_scope" | "not_applicable" => u["unresolved"] = json!(["budget_cannot_reserve_critics_and_validation"]),
            _ => {}
        }
        u
    }
    fn errs(units: Vec<Value>) -> Vec<String> {
        let mut u = units;
        u.sort_by(|a, b| a["coverage_id"].as_str().cmp(&b["coverage_id"].as_str()));
        validate(&Value::Array(u))
    }
    fn reject(mut u: Value, f: impl FnOnce(&mut Value), what: &str) {
        f(&mut u);
        let e = errs(vec![u]);
        assert!(e.iter().any(|x| x.contains(what)), "expected {what:?} in {e:?}");
    }

    #[test]
    fn coverage_ids_percent_encode_each_reference() {
        let refs = json!({ "surface": "src/router.ts#POST /users/:id", "boundary": "src/authz.ts#requireOwner", "subsystem": "packages/api", "attack_class": "ATTACK-CLASSES.md#Access control" });
        assert_eq!(coverage_id(refs.as_object().unwrap()).unwrap(), "src%2Frouter.ts%23POST%20%2Fusers%2F%3Aid::src%2Fauthz.ts%23requireOwner::packages%2Fapi::ATTACK-CLASSES.md%23Access%20control");
        assert_eq!(encode_ref("café~"), "caf%C3%A9~");
        assert!(coverage_id(json!({ "surface": "a" }).as_object().unwrap()).is_none());
        assert!(coverage_id(json!({ "surface": " a", "boundary": "b", "subsystem": "c", "attack_class": "d" }).as_object().unwrap()).is_none());
    }

    #[test]
    fn accepts_every_state_of_the_state_table() {
        let all: Vec<Value> = ["planned", "in_progress", "covered", "candidate", "blocked", "deferred", "out_of_scope", "not_applicable"].iter().enumerate().map(|(i, s)| unit(&format!("src/r{i}.ts#GET /"), s)).collect();
        assert_eq!(errs(all), Vec::<String>::new());
        assert_eq!(validate(&json!([])), Vec::<String>::new());
    }

    #[test]
    fn enforces_the_state_table() {
        reject(unit("s", "planned"), |u| u["agent_id"] = json!("hunter-1"), "planned unit must be unassigned");
        reject(unit("s", "deferred"), |u| u["unresolved"] = json!([]), "requires entries");
        reject(unit("s", "covered"), |u| u["unresolved"] = json!(["x"]), "must keep this array empty");
        reject(unit("s", "covered"), |u| u["result_fingerprints"] = json!(["fp"]), "must keep this array empty");
        reject(unit("s", "candidate"), |u| u["result_fingerprints"] = json!([]), "requires entries");
        reject(unit("s", "blocked"), |u| u["local_checks"] = json!([]), "requires entries");
        reject(unit("s", "in_progress"), |u| u["agent_id"] = json!(null), "requires a canonical lowercase agent ID");
        reject(unit("s", "covered"), |u| u["status"] = json!("done"), "status: invalid value");
        reject(unit("s", "covered"), |u| u["prior_status"] = json!("old"), "prior_status: invalid value");
        reject(unit("s", "covered"), |u| u["wave"] = json!(0), "wave: expected a positive integer");
    }

    #[test]
    fn checks_own_their_paths_and_artifacts() {
        reject(unit("s", "covered"), |u| u["reviewed_paths"] = json!(["src/router.ts", "src/other.ts"]), "has no check owner");
        reject(unit("s", "covered"), |u| u["local_checks"][0]["reviewed_paths"] = json!(["src/router.ts", "src/x.ts"]), "absent from aggregate reviewed_paths");
        reject(unit("s", "covered"), |u| u["local_checks"][0]["artifact"] = json!("agents/hunter-1/artifacts/a.txt"), "source-only check must use null");
        reject(unit("s", "covered"), |u| {
            u["local_checks"][0]["method"] = json!("local");
            u["local_checks"][0]["artifact"] = json!("agents/other/artifacts/a.txt");
        }, "requires an artifact owned by agent \"hunter-1\"");
        reject(unit("s", "covered"), |u| u["local_checks"][0]["agent_id"] = json!("Hunter"), "canonical lowercase agent ID");
        reject(unit("s", "covered"), |u| u["agent_id"] = json!("con"), "agent_id");
        reject(unit("s", "covered"), |u| u["reviewed_paths"] = json!(["../etc"]), "invalid repository-relative path");
    }

    #[test]
    fn canonical_identity_order_and_uniqueness() {
        reject(unit("s", "planned"), |u| u["coverage_id"] = json!("other"), "expected canonical ID");
        reject(unit("s", "planned"), |u| u["canonical_refs"]["extra"] = json!("x"), "contains unexpected fields");
        reject(unit("s", "planned"), |u| u["lifecycle"] = json!("restore"), "lifecycle and canonical_refs.lifecycle must appear together");
        let (a, b) = (unit("src/a.ts#GET /", "planned"), unit("src/b.ts#GET /", "planned"));
        let (first, second) = if a["coverage_id"].as_str() < b["coverage_id"].as_str() { (a, b) } else { (b, a) };
        assert!(validate(&json!([second.clone(), first.clone()])).iter().any(|e| e.contains("sorted lexicographically")));
        assert!(validate(&json!([first.clone(), first.clone()])).iter().any(|e| e.contains("duplicate coverage ID")));
        // One semantic tuple, two references.
        let mut twin = first.clone();
        twin["canonical_refs"]["surface"] = json!("src/a.ts#GET /alias");
        twin["coverage_id"] = json!(coverage_id(twin["canonical_refs"].as_object().unwrap()).unwrap());
        let mut both = vec![first, twin];
        both.sort_by(|a, b| a["coverage_id"].as_str().cmp(&b["coverage_id"].as_str()));
        assert!(validate(&Value::Array(both)).iter().any(|e| e.contains("semantic tuple already uses coverage ID")));
        reject(unit("s", "planned"), |u| u["excluded_blocks"] = json!([{ "block": "AI-AND-LLM.md#Core discipline", "reason": "no model" }, { "block": "AI-AND-LLM.md#Core discipline", "reason": "again" }]), "duplicate entry");
        reject(unit("s", "planned"), |u| {
            u["selected_companion_blocks"] = json!(["AI-AND-LLM.md#Core discipline"]);
            u["excluded_blocks"] = json!([{ "block": "AI-AND-LLM.md#Core discipline", "reason": "no model" }]);
        }, "block is also selected");
    }

    #[test]
    fn archived_attempts_keep_fresh_owners_and_increasing_waves() {
        let covered = unit("s", "covered");
        let mut archive = covered.as_object().unwrap().iter().filter(|(k, _)| ["wave", "status", "agent_id", "reviewed_paths", "local_checks", "result_fingerprints", "unresolved"].contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect::<Map<_, _>>();
        archive.insert("reassignment_reason".into(), json!("The critic found an unchecked batch path."));
        let mut u = unit("s", "planned");
        u["wave"] = json!(2);
        u["attempts"] = json!([Value::Object(archive.clone())]);
        assert_eq!(errs(vec![u.clone()]), Vec::<String>::new());
        // The next owner must be fresh, and the archived owner's evidence stays archived.
        let mut again = unit("s", "covered");
        again["wave"] = json!(2);
        again["attempts"] = json!([Value::Object(archive.clone())]);
        assert!(errs(vec![again.clone()]).iter().any(|e| e.contains("current assignment owner must be fresh")));
        reject(u.clone(), |u| u["wave"] = json!(1), "must precede current wave");
        reject(u.clone(), |u| u["attempts"][0]["status"] = json!("planned"), "expected \"covered\", \"candidate\", or \"blocked\"");
        reject(u, |u| u["attempts"][0]["reassignment_reason"] = json!(" "), "reassignment_reason: invalid text");
    }

    #[test]
    fn missing_fields_and_limits() {
        reject(unit("s", "planned"), |u| {
            u.as_object_mut().unwrap().remove("attempts");
        }, "missing required field \"attempts\"");
        assert_eq!(validate(&json!({})), vec!["$: expected a top-level array".to_string()]);
        let many: Vec<Value> = (0..=COLLECTION_ITEMS).map(|i| json!(format!("src/f{i}.ts"))).collect();
        reject(unit("s", "planned"), |u| u["starting_paths"] = json!(many), "item array limit");
    }
}
