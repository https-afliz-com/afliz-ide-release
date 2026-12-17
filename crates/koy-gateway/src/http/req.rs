//! One API request as the handlers see it: the context, the envelope metadata, the open project (scoped routes), the
//! path / query parameters and the JSON body — with the checks the request schemas make (messages as zod words them).

use crate::context::Ctx;
use crate::errors::{validation, ApiResult, HttpError};
use crate::events::EventMeta;
use crate::project::Rt;
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;

pub struct Req {
    pub ctx: Ctx,
    pub meta: EventMeta,
    pub rt: Option<Rt>,
    pub params: HashMap<String, String>,
    pub query: HashMap<String, String>,
    pub body: Value,
}

fn kind(v: Option<&Value>) -> &'static str {
    match v {
        Some(Value::Null) => "null",
        Some(Value::Bool(_)) => "boolean",
        Some(Value::Number(_)) => "number",
        Some(Value::String(_)) => "string",
        Some(Value::Array(_)) => "array",
        Some(Value::Object(_)) => "object",
        None => "undefined",
    }
}
fn expected(key: &str, what: &str, got: Option<&Value>) -> HttpError {
    validation(format!("{key}: Invalid input: expected {what}, received {}", kind(got)))
}

impl Req {
    /// The open project (scoped routes always have one).
    pub fn rt(&self) -> ApiResult<Rt> {
        self.rt.clone().ok_or_else(|| crate::errors::bad_request("PROJECT_REQUIRED", "Header x-koy-project-id is required for this operation"))
    }
    pub fn p(&self, k: &str) -> String {
        self.params.get(k).cloned().unwrap_or_default()
    }
    pub fn q(&self, k: &str) -> Option<String> {
        self.query.get(k).cloned()
    }
    pub fn actor(&self) -> String {
        self.meta.actor_id.clone().unwrap_or_else(|| "user".into())
    }
    /// The whole body as a typed request (type errors → 400 VALIDATION_ERROR).
    pub fn de<T: DeserializeOwned>(&self) -> ApiResult<T> {
        serde_json::from_value(self.body.clone()).map_err(|e| validation(format!("body: {e}")))
    }
    fn get(&self, k: &str) -> Option<&Value> {
        self.body.get(k)
    }

    // ── body fields ──────────────────────────────────────────────────────────────────────────────────────────────
    /// A required string with a length range (characters).
    pub fn s(&self, k: &str, min: usize, max: usize) -> ApiResult<String> {
        match self.get(k) {
            Some(Value::String(s)) => len_ok(k, s, min, max).map(|_| s.clone()),
            other => Err(expected(k, "string", other)),
        }
    }
    /// An optional string (missing → None; null is refused unless `nullable`).
    pub fn os(&self, k: &str, max: usize) -> ApiResult<Option<String>> {
        match self.get(k) {
            None => Ok(None),
            Some(Value::String(s)) => len_ok(k, s, 0, max).map(|_| Some(s.clone())),
            other => Err(expected(k, "string", other)),
        }
    }
    /// An optional, nullable string: missing → None, null → Some(None).
    pub fn ns(&self, k: &str, max: usize) -> ApiResult<Option<Option<String>>> {
        match self.get(k) {
            None => Ok(None),
            Some(Value::Null) => Ok(Some(None)),
            Some(Value::String(s)) => len_ok(k, s, 0, max).map(|_| Some(Some(s.clone()))),
            other => Err(expected(k, "string", other)),
        }
    }
    pub fn b(&self, k: &str) -> ApiResult<bool> {
        match self.get(k) {
            Some(Value::Bool(b)) => Ok(*b),
            other => Err(expected(k, "boolean", other)),
        }
    }
    pub fn ob(&self, k: &str) -> ApiResult<Option<bool>> {
        match self.get(k) {
            None => Ok(None),
            Some(Value::Bool(b)) => Ok(Some(*b)),
            other => Err(expected(k, "boolean", other)),
        }
    }
    pub fn on(&self, k: &str) -> ApiResult<Option<f64>> {
        match self.get(k) {
            None => Ok(None),
            Some(Value::Number(n)) => Ok(n.as_f64()),
            other => Err(expected(k, "number", other)),
        }
    }
    pub fn oarr(&self, k: &str) -> ApiResult<Option<Vec<String>>> {
        match self.get(k) {
            None => Ok(None),
            Some(Value::Array(a)) => a
                .iter()
                .enumerate()
                .map(|(i, v)| v.as_str().map(str::to_string).ok_or_else(|| expected(&format!("{k}.{i}"), "string", Some(v))))
                .collect::<ApiResult<Vec<_>>>()
                .map(Some),
            other => Err(expected(k, "array", other)),
        }
    }
    /// A string → string record (missing → empty).
    pub fn record(&self, k: &str) -> ApiResult<std::collections::BTreeMap<String, String>> {
        match self.get(k) {
            None => Ok(Default::default()),
            Some(Value::Object(o)) => o.iter().map(|(a, v)| v.as_str().map(|s| (a.clone(), s.to_string())).ok_or_else(|| expected(&format!("{k}.{a}"), "string", Some(v)))).collect(),
            other => Err(expected(k, "record", other)),
        }
    }
    pub fn one_of(&self, k: &str, options: &[&str]) -> ApiResult<String> {
        let v = self.s(k, 0, usize::MAX)?;
        if options.contains(&v.as_str()) {
            Ok(v)
        } else {
            Err(validation(format!("{k}: Invalid option: expected one of {}", options.iter().map(|o| format!("\"{o}\"")).collect::<Vec<_>>().join("|"))))
        }
    }

    // ── query fields ─────────────────────────────────────────────────────────────────────────────────────────────
    pub fn q_req(&self, k: &str, min: usize) -> ApiResult<String> {
        match self.query.get(k) {
            Some(s) => len_ok(k, s, min, usize::MAX).map(|_| s.clone()),
            None => Err(validation(format!("{k}: Invalid input: expected string, received undefined"))),
        }
    }
    /// An integer query value (coerced like z.coerce.number().int()), with its range and default.
    pub fn q_int(&self, k: &str, min: i64, max: i64, default: Option<i64>) -> ApiResult<Option<i64>> {
        let Some(s) = self.query.get(k) else { return Ok(default) };
        let n: f64 = s.trim().parse().map_err(|_| validation(format!("{k}: Invalid input: expected number, received NaN")))?;
        if n.fract() != 0.0 {
            return Err(validation(format!("{k}: Invalid input: expected int, received number")));
        }
        let n = n as i64;
        if n < min {
            return Err(validation(format!("{k}: Too small: expected number to be >={min}")));
        }
        if n > max {
            return Err(validation(format!("{k}: Too big: expected number to be <={max}")));
        }
        Ok(Some(n))
    }
    /// `?confirm=true|false`
    pub fn confirm_q(&self) -> ApiResult<bool> {
        match self.query.get("confirm").map(String::as_str) {
            None | Some("false") => Ok(false),
            Some("true") => Ok(true),
            Some(_) => Err(validation("confirm: Invalid option: expected one of \"true\"|\"false\"")),
        }
    }
}

fn len_ok(k: &str, s: &str, min: usize, max: usize) -> ApiResult<()> {
    let n = s.chars().count();
    if n < min {
        return Err(validation(format!("{k}: Too small: expected string to have >={min} characters")));
    }
    if n > max {
        return Err(validation(format!("{k}: Too big: expected string to have <={max} characters")));
    }
    Ok(())
}

/// Any serializable result as the JSON reply.
pub fn j<T: Serialize>(t: T) -> ApiResult<Value> {
    serde_json::to_value(t).map_err(|e| crate::errors::internal(e.to_string()))
}
