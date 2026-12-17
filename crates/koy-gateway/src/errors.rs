//! API errors: every failure the gateway reports is `{ error: { code, message, details? } }` with an HTTP status.

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};

#[derive(Debug, Clone)]
pub struct HttpError {
    pub status: u16,
    pub code: String,
    pub message: String,
    pub details: Option<Value>,
}

pub type ApiResult<T> = Result<T, HttpError>;

impl HttpError {
    pub fn new(status: u16, code: impl Into<String>, message: impl Into<String>) -> Self {
        Self { status, code: code.into(), message: message.into(), details: None }
    }
    pub fn details(mut self, details: Value) -> Self {
        self.details = Some(details);
        self
    }
    pub fn body(&self) -> Value {
        let mut e = json!({ "code": self.code, "message": self.message });
        if let Some(d) = &self.details {
            e["details"] = d.clone();
        }
        json!({ "error": e })
    }
}

impl std::fmt::Display for HttpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for HttpError {}

pub fn not_found(what: &str, id: &str) -> HttpError {
    HttpError::new(404, "NOT_FOUND", format!("{what} \"{id}\" was not found"))
}
pub fn bad_request(code: &str, message: impl Into<String>) -> HttpError {
    HttpError::new(400, code, message)
}
pub fn conflict(code: &str, message: impl Into<String>) -> HttpError {
    HttpError::new(409, code, message)
}
pub fn forbidden(code: &str, message: impl Into<String>) -> HttpError {
    HttpError::new(403, code, message)
}
pub fn internal(message: impl Into<String>) -> HttpError {
    HttpError::new(500, "INTERNAL", message)
}
pub fn validation(message: impl Into<String>) -> HttpError {
    HttpError::new(400, "VALIDATION_ERROR", message)
}

impl From<anyhow::Error> for HttpError {
    fn from(e: anyhow::Error) -> Self {
        match e.downcast::<HttpError>() {
            Ok(h) => h,
            Err(e) => internal(e.to_string()),
        }
    }
}
impl From<std::io::Error> for HttpError {
    fn from(e: std::io::Error) -> Self {
        internal(e.to_string())
    }
}

impl IntoResponse for HttpError {
    fn into_response(self) -> Response {
        if self.status >= 500 {
            eprintln!("[unhandled] {}", crate::redact::redact_secrets(&self.message));
        }
        let status = StatusCode::from_u16(self.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        (status, axum::Json(self.body())).into_response()
    }
}
