//! The findings validator: KOY's port of `validate-findings.cjs` from cloudflare/security-audit-skill (MIT, Copyright
//! (c) 2025-2026 Cloudflare, Inc.; commit c1c8a8c; licence in THIRD_PARTY_NOTICES.md).
//!
//! It interprets the JSON Schema keywords `report-schema.json` uses (the schema ships unchanged in
//! `data/security/report-schema.json`) and adds the checks that are clearer in code: unique and sorted fingerprints, the
//! entrypoint → propagation → sink order of a trace, safe repository-relative paths, the fields each verdict may and may
//! not have, and an overall severity no higher than the demonstrated impact. Messages name the JSON path, so a model can
//! fix its records; anything copied from the input into a message is quoted with control and format characters escaped.
//!
//! What the Node CLI does with files (no-follow, non-blocking open, UTF-8 check) is `validate_text`'s job here: a size
//! limit, then serde_json, which refuses invalid UTF-8 and lone surrogates.

use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

pub const INPUT_BYTES: usize = 5 * 1024 * 1024;
pub const NESTING_DEPTH: usize = 64;
pub const ARRAY_ITEMS: usize = 1000;
pub const CANONICAL_KEY_BYTES: usize = 1024 * 1024;
pub const UNIQUE_SET_BYTES: usize = 5 * 1024 * 1024;
pub const VALIDATION_ERRORS: usize = 100;
const MAX_DIAGNOSTIC_STRING: usize = 256;

pub static SCHEMA: LazyLock<Value> = LazyLock::new(|| serde_json::from_str(include_str!("../../data/security/report-schema.json")).expect("report-schema.json"));

const SUPPORTED_TYPES: &[&str] = &["object", "array", "string", "integer", "number", "boolean", "null"];
const SUPPORTED_KEYWORDS: &[&str] = &["$comment", "additionalProperties", "const", "description", "enum", "items", "minimum", "minItems", "minLength", "oneOf", "pattern", "properties", "required", "type", "uniqueItems", "visibleContent"];

fn severity_rank(s: &str) -> Option<u8> {
    ["informational", "low", "medium", "high", "critical"].iter().position(|x| *x == s).map(|i| i as u8)
}

/// A character that shows: not white space, a control, a format character or a default-ignorable code point.
fn visible(s: &str) -> bool {
    crate::re!(r"[^\p{White_Space}\p{Cc}\p{Cf}\p{Default_Ignorable_Code_Point}]").is_match(s)
}
pub fn has_visible_prose(s: &str) -> bool {
    visible(s)
}
fn path_forbidden(s: &str) -> bool {
    crate::re!(r"[\p{Cc}\p{Cf}\p{Zl}\p{Zp}\p{Default_Ignorable_Code_Point}]").is_match(s)
}
fn windows_reserved(segment: &str) -> bool {
    crate::re!(r"(?i)^(?:con|prn|aux|nul|clock\$|conin\$|conout\$|com[1-9\x{b9}\x{b2}\x{b3}]|lpt[1-9\x{b9}\x{b2}\x{b3}])(?:\.|$)").is_match(segment)
}

/// Control, format, separator and default-ignorable characters as `\uXXXX` / `\u{X}`: a message can't drive a terminal.
pub fn escape_unsafe(s: &str) -> String {
    let re = crate::re!(r"[\p{Cc}\p{Cf}\p{Zl}\p{Zp}\p{Default_Ignorable_Code_Point}]");
    re.replace_all(s, |c: &regex::Captures| {
        let cp = c[0].chars().next().unwrap() as u32;
        if cp <= 0xffff { format!("\\u{cp:04x}") } else { format!("\\u{{{cp:x}}}") }
    })
    .into_owned()
}

fn type_of(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn safe_quote(v: &Value) -> String {
    let s = match v {
        Value::String(s) => {
            let clipped: String = if s.chars().count() > MAX_DIAGNOSTIC_STRING { format!("{}...", crate::util::take(s, MAX_DIAGNOSTIC_STRING)) } else { s.clone() };
            serde_json::to_string(&clipped).unwrap_or_default()
        }
        Value::Null | Value::Bool(_) | Value::Number(_) => v.to_string(),
        other => format!("\"<{}>\"", type_of(other)),
    };
    escape_unsafe(&s)
}
fn quote(s: &str) -> String {
    safe_quote(&Value::String(s.to_string()))
}

fn property_path(base: &str, key: &str) -> String {
    if crate::re!(r"^[A-Za-z_][A-Za-z0-9_]*$").is_match(key) { format!("{base}.{key}") } else { format!("{base}[{}]", quote(key)) }
}

/// At most VALIDATION_ERRORS messages, each escaped.
#[derive(Default)]
struct Errors(Vec<String>);
impl Errors {
    fn push(&mut self, m: String) {
        if self.0.len() < VALIDATION_ERRORS {
            self.0.push(escape_unsafe(&m));
        }
    }
    fn extend(&mut self, ms: Vec<String>) {
        for m in ms {
            if self.0.len() < VALIDATION_ERRORS {
                self.0.push(m);
            }
        }
    }
    fn full(&self) -> bool {
        self.0.len() >= VALIDATION_ERRORS
    }
}

/// Order-independent encoding of a value (object keys sorted), bounded in size.
fn canonical_key(v: &Value) -> Result<(String, usize), String> {
    fn enc(v: &Value, out: &mut String) -> Result<(), String> {
        let add = |s: &str, out: &mut String| -> Result<(), String> {
            out.push_str(s);
            if out.len() > CANONICAL_KEY_BYTES {
                return Err(format!("canonical key exceeds {CANONICAL_KEY_BYTES} byte limit"));
            }
            Ok(())
        };
        match v {
            Value::Null => add("null", out),
            Value::Bool(b) => add(&format!("boolean:{b}"), out),
            Value::Number(n) => add(&format!("number:{}", n.as_f64().filter(|f| *f == 0.0).map(|_| "0".to_string()).unwrap_or_else(|| n.to_string())), out),
            Value::String(s) => add(&format!("string:{}", serde_json::to_string(s).unwrap_or_default()), out),
            Value::Array(a) => {
                add("array:[", out)?;
                for (i, x) in a.iter().enumerate() {
                    if i > 0 {
                        add(",", out)?;
                    }
                    enc(x, out)?;
                }
                add("]", out)
            }
            Value::Object(o) => {
                add("object:{", out)?;
                let mut keys: Vec<&String> = o.keys().collect();
                keys.sort();
                for (i, k) in keys.into_iter().enumerate() {
                    if i > 0 {
                        add(",", out)?;
                    }
                    add(&serde_json::to_string(k).unwrap_or_default(), out)?;
                    add(":", out)?;
                    enc(&o[k], out)?;
                }
                add("}", out)
            }
        }
    }
    let mut out = String::new();
    enc(v, &mut out)?;
    let n = out.len();
    Ok((out, n))
}

/// Nesting depth and array length, checked before anything walks the value.
pub fn data_limit_errors(v: &Value, location: &str) -> Vec<String> {
    let mut stack: Vec<(&Value, String, usize)> = vec![(v, location.to_string(), if v.is_object() || v.is_array() { 1 } else { 0 })];
    while let Some((cur, loc, depth)) = stack.pop() {
        if !(cur.is_object() || cur.is_array()) {
            continue;
        }
        if depth > NESTING_DEPTH {
            return vec![escape_unsafe(&format!("{loc}: exceeds {NESTING_DEPTH} level nesting depth limit"))];
        }
        match cur {
            Value::Array(a) => {
                if a.len() > ARRAY_ITEMS {
                    return vec![escape_unsafe(&format!("{loc}: exceeds {ARRAY_ITEMS} item array limit"))];
                }
                for (i, c) in a.iter().enumerate().rev() {
                    if c.is_object() || c.is_array() {
                        stack.push((c, format!("{loc}[{i}]"), depth + 1));
                    }
                }
            }
            Value::Object(o) => {
                for (k, c) in o.iter().rev() {
                    if c.is_object() || c.is_array() {
                        stack.push((c, property_path(&loc, k), depth + 1));
                    }
                }
            }
            _ => {}
        }
    }
    vec![]
}

/// The schema itself uses only the keywords this interpreter understands, each well-formed.
pub fn schema_errors(schema: &Value) -> Vec<String> {
    let mut errors = Errors::default();
    fn check(node: &Value, p: &str, e: &mut Errors) {
        let Some(o) = node.as_object() else {
            e.push(format!("{p}: schema must be an object"));
            return;
        };
        for k in o.keys() {
            if !SUPPORTED_KEYWORDS.contains(&k.as_str()) {
                e.push(format!("{p}: unsupported schema keyword {}", quote(k)));
            }
        }
        for k in ["$comment", "description"] {
            if o.get(k).is_some_and(|v| !v.is_string()) {
                e.push(format!("{p}.{k}: expected string"));
            }
        }
        if let Some(t) = o.get("type") {
            if !t.as_str().is_some_and(|t| SUPPORTED_TYPES.contains(&t)) {
                e.push(format!("{p}.type: unsupported type {}", safe_quote(t)));
            }
        }
        if let Some(props) = o.get("properties") {
            match props.as_object() {
                Some(m) => {
                    for (k, v) in m {
                        check(v, &property_path(&format!("{p}.properties"), k), e);
                    }
                }
                None => e.push(format!("{p}.properties: expected object")),
            }
        }
        if let Some(r) = o.get("required") {
            match r.as_array().filter(|a| a.iter().all(Value::is_string)) {
                None => e.push(format!("{p}.required: expected an array of strings")),
                Some(a) => {
                    if a.iter().collect::<HashSet<_>>().len() != a.len() {
                        e.push(format!("{p}.required: entries must be unique"));
                    }
                }
            }
        }
        if o.get("additionalProperties").is_some_and(|v| !v.is_boolean()) {
            e.push(format!("{p}.additionalProperties: only boolean values are supported"));
        }
        if let Some(en) = o.get("enum") {
            match en.as_array().filter(|a| !a.is_empty()) {
                None => e.push(format!("{p}.enum: expected a non-empty array")),
                Some(a) => {
                    let mut seen = HashSet::new();
                    for v in a {
                        match canonical_key(v) {
                            Err(m) => {
                                e.push(format!("{p}.enum: {m}"));
                                break;
                            }
                            Ok((k, _)) => {
                                if !seen.insert(k) {
                                    e.push(format!("{p}.enum: entries must be unique"));
                                    break;
                                }
                            }
                        }
                    }
                }
            }
        }
        if let Some(i) = o.get("items") {
            check(i, &format!("{p}.items"), e);
        }
        for k in ["minItems", "minLength"] {
            if o.get(k).is_some_and(|v| v.as_u64().is_none()) {
                e.push(format!("{p}.{k}: expected a non-negative integer"));
            }
        }
        if o.get("minimum").is_some_and(|v| !v.as_f64().is_some_and(f64::is_finite)) {
            e.push(format!("{p}.minimum: expected a finite number"));
        }
        if let Some(pat) = o.get("pattern") {
            match pat.as_str() {
                None => e.push(format!("{p}.pattern: expected string")),
                Some(s) => {
                    if regex::Regex::new(s).is_err() {
                        e.push(format!("{p}.pattern: invalid regular expression"));
                    }
                }
            }
        }
        if o.get("uniqueItems").is_some_and(|v| !v.is_boolean()) {
            e.push(format!("{p}.uniqueItems: expected boolean"));
        }
        if let Some(vc) = o.get("visibleContent") {
            match vc.as_bool() {
                None => e.push(format!("{p}.visibleContent: expected boolean")),
                Some(true) if o.get("type").and_then(Value::as_str) != Some("string") => e.push(format!("{p}.visibleContent: requires type \"string\"")),
                _ => {}
            }
        }
        if let Some(one) = o.get("oneOf") {
            match one.as_array().filter(|a| !a.is_empty()) {
                None => e.push(format!("{p}.oneOf: expected a non-empty array")),
                Some(a) => {
                    for (i, b) in a.iter().enumerate() {
                        check(b, &format!("{p}.oneOf[{i}]"), e);
                    }
                }
            }
        }
    }
    check(schema, "schema", &mut errors);
    errors.0
}

fn discriminator(schema: &Value) -> Option<(&String, &Value)> {
    schema.get("properties")?.as_object()?.iter().find_map(|(k, s)| s.get("const").map(|c| (k, c)))
}

static PATTERNS: LazyLock<parking_lot::Mutex<HashMap<String, Option<regex::Regex>>>> = LazyLock::new(Default::default);
fn pattern_matches(pattern: &str, s: &str) -> bool {
    let mut m = PATTERNS.lock();
    m.entry(pattern.to_string()).or_insert_with(|| regex::Regex::new(pattern).ok()).as_ref().is_some_and(|re| re.is_match(s))
}

fn validate(value: &Value, schema: &Value, p: &str, errors: &mut Errors) {
    if errors.full() {
        return;
    }
    let s = schema.as_object().cloned().unwrap_or_default();
    if let Some(branches) = s.get("oneOf").and_then(Value::as_array) {
        let results: Vec<Vec<String>> = branches.iter().map(|b| collect_unchecked(value, b, p)).collect();
        let passing = results.iter().filter(|r| r.is_empty()).count();
        if passing != 1 {
            errors.push(format!("{p}: must match exactly one schema in oneOf; matched {passing}"));
            if passing == 0 {
                if let Some(o) = value.as_object() {
                    let hits: Vec<usize> = branches.iter().enumerate().filter(|(_, b)| discriminator(b).is_some_and(|(k, c)| o.get(k) == Some(c))).map(|(i, _)| i).collect();
                    if hits.len() == 1 {
                        errors.extend(results[hits[0]].clone());
                    }
                }
            }
        }
    }
    if let Some(c) = s.get("const") {
        if value != c {
            errors.push(format!("{p}: must equal {}, got {}", safe_quote(c), safe_quote(value)));
        }
    }
    if let Some(en) = s.get("enum").and_then(Value::as_array) {
        if !en.contains(value) {
            errors.push(format!("{p}: invalid value {} (expected one of {})", safe_quote(value), en.iter().map(safe_quote).collect::<Vec<_>>().join(", ")));
        }
    }
    if let Some(t) = s.get("type").and_then(Value::as_str) {
        let ok = type_of(value) == t || (t == "integer" && value.as_f64().is_some_and(|f| f.fract() == 0.0));
        if !ok {
            errors.push(format!("{p}: expected {t}, got {}", type_of(value)));
            return;
        }
    }
    let props: Map<String, Value> = s.get("properties").and_then(Value::as_object).cloned().unwrap_or_default();
    if let Some(o) = value.as_object() {
        for req in s.get("required").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
            if !o.contains_key(req) {
                errors.push(format!("{p}: missing required field {}", quote(req)));
            }
        }
        for (k, v) in o {
            if let Some(sub) = props.get(k) {
                validate(v, sub, &property_path(p, k), errors);
            } else if s.get("additionalProperties") == Some(&Value::Bool(false)) {
                errors.push(format!("{p}: unexpected field {}", quote(k)));
            }
        }
    }
    if let Some(a) = value.as_array() {
        if let Some(min) = s.get("minItems").and_then(Value::as_u64) {
            if (a.len() as u64) < min {
                errors.push(format!("{p}: must have at least {min} item(s), got {}", a.len()));
            }
        }
        if s.get("uniqueItems") == Some(&Value::Bool(true)) {
            let mut seen = HashSet::new();
            let mut bytes = 0usize;
            for (i, x) in a.iter().enumerate() {
                let (k, n) = match canonical_key(x) {
                    Ok(k) => k,
                    Err(m) => {
                        errors.push(format!("{p}[{i}]: {m}"));
                        break;
                    }
                };
                if seen.contains(&k) {
                    errors.push(format!("{p}: items must be unique; duplicate at index {i}"));
                    continue;
                }
                bytes += n;
                if bytes > UNIQUE_SET_BYTES {
                    errors.push(format!("{p}: canonical uniqueness set exceeds {UNIQUE_SET_BYTES} byte limit"));
                    break;
                }
                seen.insert(k);
            }
        }
        if let Some(items) = s.get("items") {
            for (i, x) in a.iter().enumerate() {
                validate(x, items, &format!("{p}[{i}]"), errors);
            }
        }
    }
    if let Some(st) = value.as_str() {
        if let Some(min) = s.get("minLength").and_then(Value::as_u64) {
            if (st.chars().count() as u64) < min {
                errors.push(format!("{p}: must have at least {min} character(s)"));
            }
        }
        // Rust strings hold only Unicode scalar values: the cjs "valid Unicode scalar values" error can't arise here.
        if s.get("visibleContent") == Some(&Value::Bool(true)) && !visible(st) {
            errors.push(format!("{p}: must contain a visible character"));
        }
        if let Some(pat) = s.get("pattern").and_then(Value::as_str) {
            if !pattern_matches(pat, st) {
                errors.push(format!("{p}: must match pattern {}", serde_json::to_string(pat).unwrap_or_default()));
            }
        }
    }
    if let (Some(n), Some(min)) = (value.as_f64().filter(|_| value.is_number()), s.get("minimum").and_then(Value::as_f64)) {
        if n < min {
            errors.push(format!("{p}: must be at least {min}, got {n}"));
        }
    }
}

fn collect_unchecked(value: &Value, schema: &Value, p: &str) -> Vec<String> {
    let mut e = Errors::default();
    validate(value, schema, p, &mut e);
    e.0
}
/// A value against a schema, after the data limits.
pub fn collect(value: &Value, schema: &Value, p: &str) -> Vec<String> {
    let limits = data_limit_errors(value, p);
    if !limits.is_empty() {
        return limits;
    }
    collect_unchecked(value, schema, p)
}

/// A repository-relative path: no absolute or drive paths, no `.`/`..`/empty segments, no `\`, `:` or `~`, no
/// control or format characters, no segment ending in a space or dot, and no Windows device name.
pub fn is_safe_relative_source_path(v: &str) -> bool {
    if v.is_empty() || v.trim() != v || path_forbidden(v) || v.contains('\\') || v.contains(':') || v.starts_with('/') || v.starts_with('~') {
        return false;
    }
    v.split('/').all(|seg| !seg.is_empty() && seg != "." && seg != ".." && !seg.ends_with(' ') && !seg.ends_with('.') && !windows_reserved(seg))
}

fn has(o: &Map<String, Value>, k: &str) -> bool {
    o.contains_key(k)
}

pub fn semantic_errors(findings: &Value) -> Vec<String> {
    let mut e = Errors::default();
    let Some(list) = findings.as_array() else { return e.0 };
    let mut prints: HashMap<String, usize> = HashMap::new();
    let mut previous: Option<String> = None;
    for (i, f) in list.iter().enumerate() {
        if e.full() {
            break;
        }
        let Some(o) = f.as_object() else { continue };
        let base = format!("$[{i}]");
        if let Some(fp) = o.get("fingerprint").and_then(Value::as_str) {
            match prints.get(fp) {
                Some(j) => e.push(format!("{base}.fingerprint: duplicate of $[{j}].fingerprint")),
                None => {
                    prints.insert(fp.to_string(), i);
                }
            }
            // JavaScript compares strings by UTF-16 code units; for the schema's ASCII fingerprints that is byte order.
            if previous.as_deref().is_some_and(|prev| prev > fp) {
                e.push(format!("{base}.fingerprint: findings must be sorted lexicographically"));
            }
            previous = Some(fp.to_string());
        }
        for field in ["trace", "evidence"] {
            for (j, entry) in o.get(field).and_then(Value::as_array).into_iter().flatten().enumerate() {
                let Some(en) = entry.as_object() else { continue };
                if let Some(line) = en.get("line") {
                    if !line.as_f64().is_some_and(|l| l.fract() == 0.0 && l >= 1.0) {
                        e.push(format!("{base}.{field}[{j}].line: must be a positive integer"));
                    }
                }
                if let Some(file) = en.get("file") {
                    if !file.as_str().is_some_and(is_safe_relative_source_path) {
                        e.push(format!("{base}.{field}[{j}].file: must be a safe repository-relative source path"));
                    }
                }
            }
        }
        if let Some(changes) = o.get("remediation").and_then(|r| r.get("code_changes")).and_then(Value::as_array) {
            for (j, c) in changes.iter().enumerate() {
                if let Some(name) = c.get("file_name") {
                    if !name.as_str().is_some_and(is_safe_relative_source_path) {
                        e.push(format!("{base}.remediation.code_changes[{j}].file_name: must be a safe repository-relative source path"));
                    }
                }
            }
        }
        if let Some(trace) = o.get("trace").and_then(Value::as_array) {
            let kind = |x: &Value| x.get("kind").cloned().unwrap_or(Value::Null);
            if trace.len() == 1 {
                let k = kind(&trace[0]);
                if k != "entrypoint" && k != "sink" {
                    e.push(format!("{base}.trace[0].kind: a one-line trace must be \"entrypoint\" or \"sink\""));
                }
            } else if trace.len() > 1 {
                let last = trace.len() - 1;
                if kind(&trace[0]) != "entrypoint" {
                    e.push(format!("{base}.trace[0].kind: must be \"entrypoint\", got {}", safe_quote(&kind(&trace[0]))));
                }
                if kind(&trace[last]) != "sink" {
                    e.push(format!("{base}.trace[{last}].kind: must be \"sink\", got {}", safe_quote(&kind(&trace[last]))));
                }
                for (j, t) in trace.iter().enumerate().take(last).skip(1) {
                    if kind(t) != "propagation" {
                        e.push(format!("{base}.trace[{j}].kind: must be \"propagation\", got {}", safe_quote(&kind(t))));
                    }
                }
            }
        }
        let prose = |v: Option<&Value>| v.and_then(Value::as_str).is_some_and(visible);
        match o.get("verdict").and_then(Value::as_str) {
            Some("confirmed") => {
                for k in ["claimed_root_cause", "blockers", "validation_plan", "reason"] {
                    if has(o, k) {
                        e.push(format!("{base}: confirmed finding must not contain {}", quote(k)));
                    }
                }
                if !prose(o.get("execution").and_then(|x| x.get("observed_result"))) {
                    e.push(format!("{base}: confirmed finding requires a visible execution observed_result"));
                }
                if !prose(o.get("remediation").and_then(|x| x.get("strategy"))) {
                    e.push(format!("{base}: confirmed finding requires visible remediation"));
                }
                let sev = o.get("severity");
                let overall = sev.and_then(|s| s.get("overall_severity")).and_then(Value::as_str).and_then(severity_rank);
                let impact_s = sev.and_then(|s| s.get("impact")).and_then(|i| i.get("score")).and_then(Value::as_str);
                if let (Some(ov), Some(im)) = (overall, impact_s.and_then(severity_rank)) {
                    if ov > im {
                        e.push(format!("{base}.severity.overall_severity: cannot exceed demonstrated impact {}", quote(impact_s.unwrap())));
                    }
                }
            }
            Some("needs_validation") => {
                for k in ["severity", "execution", "remediation", "reason", "root_cause"] {
                    if has(o, k) {
                        e.push(format!("{base}: needs_validation finding must not contain {}", quote(k)));
                    }
                }
                let plan = o.get("validation_plan");
                if !prose(plan.and_then(|x| x.get("local"))) && !prose(plan.and_then(|x| x.get("deployment"))) {
                    e.push(format!("{base}.validation_plan: requires at least one visible local or deployment plan"));
                }
            }
            Some("rejected") => {
                for k in ["severity", "execution", "remediation", "blockers", "validation_plan", "root_cause"] {
                    if has(o, k) {
                        e.push(format!("{base}: rejected finding must not contain {}", quote(k)));
                    }
                }
            }
            _ => {}
        }
    }
    e.0
}

/// Every problem with a findings document (empty = valid): the schema, then the finding rules.
pub fn validate_document(findings: &Value, schema: &Value) -> Vec<String> {
    let s = schema_errors(schema);
    if !s.is_empty() {
        return s;
    }
    let limits = data_limit_errors(findings, "$");
    if !limits.is_empty() {
        return limits;
    }
    let mut e = Errors(collect_unchecked(findings, schema, "$"));
    if !e.full() {
        e.extend(semantic_errors(findings));
    }
    e.0
}
/// Against KOY's report schema.
pub fn validate_findings(findings: &Value) -> Vec<String> {
    validate_document(findings, &SCHEMA)
}
/// findings.json as text: within the byte limit, valid JSON (serde_json refuses invalid UTF-8 and lone surrogates).
pub fn validate_text(text: &[u8]) -> Result<Value, Vec<String>> {
    if text.len() > INPUT_BYTES {
        return Err(vec![format!("input exceeds {INPUT_BYTES} byte limit")]);
    }
    let Ok(s) = std::str::from_utf8(text) else { return Err(vec!["input is not valid UTF-8".into()]) };
    let v: Value = serde_json::from_str(s).map_err(|_| vec!["invalid JSON syntax".to_string()])?;
    let e = validate_findings(&v);
    if e.is_empty() { Ok(v) } else { Err(e) }
}

/// Ports of validate-findings.test.cjs (the CLI-only cases — FIFOs, symlinks, the Node heap — have no counterpart here).
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn source(kind: &str, file: &str, line: i64) -> Value {
        json!({ "kind": kind, "file": file, "line": line, "scope": "handle", "description": "Attacker data reaches the operation." })
    }
    fn evidence() -> Value {
        json!({ "file": "src/handler.c", "line": 10, "description": "The source performs the operation without the required check." })
    }
    pub fn confirmed() -> Value {
        json!({
            "verdict": "confirmed", "fingerprint": "src-handler-missing-check", "title": "Missing ownership check",
            "description": "An attacker can reach an operation without the intended ownership check.",
            "root_cause": "handle omits the ownership check before changing the object.", "intended_behavior": "Only the object's owner can change it.",
            "trace": [source("entrypoint", "src/handler.c", 10), source("propagation", "src/model.c", 20), source("sink", "src/store.c", 30)],
            "evidence": [evidence()], "conditions": [],
            "execution": { "attacker_perspective": "An unprivileged remote user with their own account.", "payloads": ["An object identifier owned by another user."], "instructions": ["Submit the identifier through the public operation."], "observed_result": "The other user's object changes." },
            "remediation": { "strategy": "Check ownership before the state change." },
            "severity": { "likelihood": { "score": "medium", "reason": "The operation is directly reachable." }, "impact": { "score": "medium", "reason": "The attacker changes one protected object." }, "overall_severity": "medium" },
            "confidence": { "score": "high", "reason": "The source path and result were reproduced." }
        })
    }
    pub fn needs_validation() -> Value {
        json!({
            "verdict": "needs_validation", "fingerprint": "src-parser-size-hypothesis", "title": "Unchecked parsed size",
            "description": "A parsed size may reach an allocation without a limit.", "claimed_root_cause": "parse_size may pass an unbounded value to allocate.",
            "trace": [source("entrypoint", "src/handler.c", 10)], "evidence": [evidence()],
            "blockers": ["The generated parser source is absent from this checkout."],
            "validation_plan": { "local": "Generate the parser and submit the smallest input that exceeds the documented limit.", "deployment": "In an approved test deployment, confirm the request reaches the generated parser and record the bounded observable result." }
        })
    }
    pub fn rejected() -> Value {
        json!({
            "verdict": "rejected", "fingerprint": "src-router-auth-bypass", "title": "Authorization bypass in router",
            "description": "The candidate claimed a route bypassed authorization.", "claimed_root_cause": "dispatch was claimed to skip the authorization wrapper.",
            "trace": [source("sink", "src/handler.c", 10)], "evidence": [evidence()], "reason": "All routes pass through the authorization wrapper before dispatch."
        })
    }
    fn errors_for(v: Value) -> Vec<String> {
        validate_findings(&v)
    }
    fn reject(factory: fn() -> Value, mutate: impl Fn(&mut Value)) {
        let mut v = factory();
        mutate(&mut v);
        let e = errors_for(json!([v.clone()]));
        assert!(!e.is_empty(), "accepted {v}");
    }

    #[test]
    fn the_schema_is_a_top_level_array_with_three_branches_and_supported_keywords() {
        assert_eq!(SCHEMA["type"], "array");
        let verdicts: Vec<&Value> = SCHEMA["items"]["oneOf"].as_array().unwrap().iter().map(|b| &b["properties"]["verdict"]["const"]).collect();
        assert_eq!(verdicts, [&json!("confirmed"), &json!("needs_validation"), &json!("rejected")]);
        assert_eq!(schema_errors(&SCHEMA), Vec::<String>::new());
        let c = &SCHEMA["items"]["oneOf"][0]["properties"];
        assert_eq!(c["title"]["visibleContent"], true);
        assert!(c["execution"]["properties"]["payloads"]["items"].get("minLength").is_none());
    }

    #[test]
    fn accepts_empty_output_and_each_complete_branch() {
        assert!(errors_for(json!([])).is_empty());
        assert_eq!(errors_for(json!([confirmed(), needs_validation(), rejected()])), Vec::<String>::new());
        let mut local = needs_validation();
        local["validation_plan"].as_object_mut().unwrap().remove("deployment");
        assert!(errors_for(json!([local])).is_empty());
        let mut deployment = needs_validation();
        deployment["validation_plan"].as_object_mut().unwrap().remove("local");
        assert!(errors_for(json!([deployment])).is_empty());
    }

    #[test]
    fn accepts_a_producer_shaped_document_with_exact_payloads_and_a_one_line_trace() {
        let mut c = confirmed();
        c["conditions"] = json!([{ "kind": "authentication_level", "description": "The attacker needs a normal account." }]);
        c["execution"]["payloads"] = json!(["", " \t\r\n", "\u{0}\u{1f}\u{7f}", "\u{34f}", "\u{fe0f}", "[{,}]\\\""]);
        c["remediation"]["code_changes"] = json!([{ "file_name": "src/handler.c", "fixed_code": "" }]);
        c["trace"] = json!([source("entrypoint", "src/handler.c", 10)]);
        let mut b = needs_validation();
        b["validation_plan"].as_object_mut().unwrap().remove("deployment");
        assert_eq!(errors_for(json!([c, b, rejected()])), Vec::<String>::new());
    }

    #[test]
    fn rejects_empty_required_content() {
        reject(confirmed, |f| f["title"] = json!(""));
        reject(confirmed, |f| f["title"] = json!("   "));
        reject(confirmed, |f| f["evidence"] = json!([]));
        reject(confirmed, |f| f["execution"]["payloads"] = json!([]));
        reject(confirmed, |f| f["execution"]["instructions"] = json!([]));
        reject(confirmed, |f| f["execution"]["observed_result"] = json!(""));
        reject(confirmed, |f| f["remediation"]["strategy"] = json!(""));
        reject(needs_validation, |f| f["blockers"] = json!([]));
        reject(needs_validation, |f| f["validation_plan"] = json!({}));
        reject(needs_validation, |f| f["validation_plan"] = json!({ "local": " " }));
        reject(rejected, |f| f["claimed_root_cause"] = json!(""));
    }

    #[test]
    fn rejects_whitespace_control_format_or_default_ignorable_prose() {
        for invisible in ["\u{0}\t\r\n\u{1f}\u{7f}\u{200b}", "\u{34f}", "\u{fe0f}"] {
            let s = json!(invisible);
            reject(confirmed, |f| f["title"] = s.clone());
            reject(confirmed, |f| f["trace"][0]["scope"] = s.clone());
            reject(confirmed, |f| f["evidence"][0]["description"] = s.clone());
            reject(confirmed, |f| f["execution"]["instructions"] = json!([s.clone()]));
            reject(confirmed, |f| f["remediation"]["strategy"] = s.clone());
            reject(confirmed, |f| f["severity"]["impact"]["reason"] = s.clone());
            reject(confirmed, |f| f["confidence"]["reason"] = s.clone());
            reject(needs_validation, |f| f["blockers"] = json!([s.clone()]));
            reject(needs_validation, |f| f["validation_plan"] = json!({ "local": s.clone() }));
            reject(rejected, |f| f["reason"] = s.clone());
        }
    }

    #[test]
    fn lone_surrogates_and_invalid_utf8_never_reach_the_validator() {
        assert_eq!(validate_text(br#"[{"title": "\ud800"}]"#).unwrap_err(), vec!["invalid JSON syntax".to_string()]);
        let mut bytes = serde_json::to_vec(&json!([confirmed()])).unwrap();
        let at = bytes.windows(7).position(|w| w == b"Missing").unwrap();
        bytes[at] = 0x80;
        assert_eq!(validate_text(&bytes).unwrap_err(), vec!["input is not valid UTF-8".to_string()]);
        assert!(validate_text(&vec![b' '; INPUT_BYTES + 1]).unwrap_err()[0].contains("byte limit"));
        assert!(validate_text(b"[]").is_ok());
    }

    #[test]
    fn quotes_input_derived_controls_in_messages() {
        let payload = "\u{1b}\u{7}\u{85}\u{202e}\u{34f}\u{fe0f}";
        let mut f = confirmed();
        f["trace"][0]["kind"] = json!(format!("invalid-{payload}"));
        f["execution"][format!("extra-{payload}")] = json!("value");
        let out = errors_for(json!([f])).join("\n");
        for esc in ["\\u001b", "\\u0007", "\\u0085", "\\u202e", "\\u034f", "\\ufe0f"] {
            assert!(out.contains(esc), "missing {esc} in {out}");
        }
        for raw in ['\u{1b}', '\u{7}', '\u{85}', '\u{202e}', '\u{34f}', '\u{fe0f}'] {
            assert!(!out.contains(raw));
        }
    }

    #[test]
    fn rejects_line_zero_and_extra_fields() {
        reject(confirmed, |f| f["trace"][0]["line"] = json!(0));
        reject(rejected, |f| f["evidence"][0]["line"] = json!(0));
        reject(confirmed, |f| f["constructor"] = json!("not allowed"));
    }

    #[test]
    fn one_of_requires_exactly_one_passing_branch() {
        assert!(collect(&json!("value"), &json!({ "oneOf": [{ "type": "string" }, { "minLength": 1 }] }), "$test").iter().any(|e| e.contains("matched 2")));
        assert!(collect(&json!(7), &json!({ "oneOf": [{ "type": "string" }, { "minimum": 10 }] }), "$test").iter().any(|e| e.contains("matched 0")));
        // The branch its verdict names explains what's wrong.
        let mut f = confirmed();
        f.as_object_mut().unwrap().remove("severity");
        assert!(errors_for(json!([f])).iter().any(|e| e.contains("missing required field \"severity\"")));
    }

    #[test]
    fn rejects_duplicate_fingerprints_and_entries_and_requires_sorted_fingerprints() {
        let first = confirmed();
        let mut second = rejected();
        second["fingerprint"] = first["fingerprint"].clone();
        assert!(errors_for(json!([first, second])).iter().any(|e| e.contains("duplicate of")));
        reject(needs_validation, |f| {
            let b = f["blockers"][0].clone();
            f["blockers"] = json!([b.clone(), b]);
        });
        assert!(errors_for(json!([rejected(), confirmed()])).iter().any(|e| e.contains("sorted lexicographically")));
    }

    #[test]
    fn canonical_uniqueness_ignores_key_order_and_is_bounded() {
        let entries: Vec<Value> = (0..ARRAY_ITEMS).map(|id| json!({ "id": id, "label": id.to_string() })).collect();
        assert!(collect(&json!(entries), &json!({ "type": "array", "uniqueItems": true }), "$data").is_empty());
        let mut dup = entries[..ARRAY_ITEMS - 1].to_vec();
        dup.push(serde_json::from_str(r#"{"label":"0","id":0}"#).unwrap());
        assert!(collect(&json!(dup), &json!({ "type": "array", "uniqueItems": true }), "$data").iter().any(|e| e.contains(&format!("duplicate at index {}", ARRAY_ITEMS - 1))));
        let big = "x".repeat(CANONICAL_KEY_BYTES + 1);
        assert!(collect(&json!([big]), &json!({ "type": "array", "uniqueItems": true }), "$data").iter().any(|e| e.contains("canonical key exceeds")));
        let each = UNIQUE_SET_BYTES / 6;
        let large: Vec<String> = (0..6).map(|i| format!("{i}{}", "x".repeat(each))).collect();
        assert!(collect(&json!(large), &json!({ "type": "array", "uniqueItems": true }), "$data").iter().any(|e| e.contains("canonical uniqueness set exceeds")));
    }

    #[test]
    fn rejects_severity_above_demonstrated_impact() {
        reject(confirmed, |f| {
            f["severity"]["overall_severity"] = json!("high");
            f["severity"]["impact"]["score"] = json!("medium");
        });
    }

    #[test]
    fn rejects_unsafe_source_paths_and_accepts_unicode_ones() {
        let bad = [
            "/etc/passwd", "../src/file.c", "src/../file.c", "src//file.c", "C:\\src\\file.c", "src/file:name.c", "src/file\nname.c", "src/file\u{1}name.c",
            "src/file\u{85}name.c", "src/file\u{2028}name.c", "src/file\u{202e}name.c", "src/file\u{2066}name.c", "src/file\u{200d}name.c", "src/file\u{34f}name.c",
            "src/file\u{fe0f}name.c", "CON", "src/con.txt", "src/PRN", "src/AUX.c", "src/NUL", "src/COM1.log", "src/lpt9", "src/CONIN$", "src/CONOUT$.txt",
            "src/CLOCK$.txt", "src/COM\u{b9}.log", "src/LPT\u{b2}.log", "src /file.c", "src./file.c", "src/file.c ", "src/file.c.", "src/cloc\u{212a}$.txt", "~home/file.c", "src\\file.c",
        ];
        for p in bad {
            assert!(!is_safe_relative_source_path(p), "{p:?}");
            reject(confirmed, |f| f["trace"][0]["file"] = json!(p));
        }
        reject(rejected, |f| f["evidence"][0]["file"] = json!("NUL.txt"));
        reject(confirmed, |f| f["remediation"]["code_changes"] = json!([{ "file_name": "src/file:name.c", "fixed_code": "replacement" }]));
        let mut f = confirmed();
        f["title"] = json!("Finding \u{1f600} cafe\u{301}");
        f["trace"][0]["file"] = json!("src/日本語/cafe\u{301}-\u{1f600}.ts");
        f["evidence"][0]["file"] = json!("src/mañana/файл.ts");
        f["remediation"]["code_changes"] = json!([{ "file_name": "src/修正/éxito.ts", "fixed_code": "replacement" }]);
        assert_eq!(errors_for(json!([f])), Vec::<String>::new());
    }

    #[test]
    fn bounds_nesting_depth_array_length_and_the_error_count() {
        let mut deep = json!(0);
        for _ in 0..=NESTING_DEPTH {
            deep = json!([deep]);
        }
        assert!(validate_findings(&deep)[0].contains(&format!("{NESTING_DEPTH} level nesting depth limit")));
        assert!(validate_findings(&json!(vec![Value::Null; ARRAY_ITEMS + 1]))[0].contains(&format!("{ARRAY_ITEMS} item array limit")));
        assert_eq!(validate_findings(&json!(vec![Value::Null; ARRAY_ITEMS])).len(), VALIDATION_ERRORS);
    }

    #[test]
    fn checks_pattern_and_branch_invariants() {
        reject(rejected, |f| f["fingerprint"] = json!("not stable"));
        reject(needs_validation, |f| f["severity"] = json!({ "impact": { "score": "low" }, "overall_severity": "low" }));
    }

    #[test]
    fn rejects_unsupported_and_malformed_schema_keywords() {
        assert!(schema_errors(&json!({ "type": "string", "format": "uuid" })).iter().any(|e| e.contains("format")));
        assert!(schema_errors(&json!({ "type": "string", "pattern": "[" })).iter().any(|e| e.contains("regular expression")));
        assert!(schema_errors(&json!({ "type": "string", "visibleContent": "yes" })).iter().any(|e| e.contains("expected boolean")));
        assert!(schema_errors(&json!({ "type": "array", "visibleContent": true })).iter().any(|e| e.contains("requires type")));
        assert!(!validate_document(&json!([]), &json!({ "type": "array", "maxItems": 1 })).is_empty());
    }
}
