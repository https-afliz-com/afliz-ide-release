//! In-app feedback, in the community edition (afliz-ide-release): kept with the project in .koy/feedback.md — nothing is
//! sent anywhere. To tell the maintainers, open an issue on the public repository. Same interface as the official module.
use crate::context::Ctx;
use crate::errors::{bad_request, ApiResult};
use crate::events::EventMeta;
use crate::util::take;
use serde_json::{json, Value};
use std::io::Write;
use std::path::Path;

pub const ISSUES: &str = "https://github.com/https-afliz-com/afliz-ide-release/issues";

/// Keyword triage — always available.
pub fn classify(text: &str) -> &'static str {
    let t = text.to_lowercase();
    if crate::re!(r"\b(bug|crash(es|ed)?|error|exception|broken|fails?|failed|failing|freez(e|es)|hang(s)?|stuck|wrong|doesn'?t work|does not work|can'?t|cannot|unable|not working|regression|lost|corrupt)").is_match(&t) {
        return "bug";
    }
    if crate::re!(r"\b(please add|feature|would be (nice|great)|wish|could you|support for|allow (me|us) to|it would help|suggest(ion)?|request)\b").is_match(&t) {
        return "feature";
    }
    if crate::re!(r"\?\s*$|\b(how (do|can|to)|is there a way|where is|what is)\b").is_match(&t) {
        return "question";
    }
    if crate::re!(r"\b(love|great|awesome|thanks|thank you|nice work|amazing|excellent)\b").is_match(&t) {
        return "praise";
    }
    "other"
}

pub async fn submit(ctx: &Ctx, text: &str, _locale: Option<&str>, project_root: Option<&str>) -> ApiResult<Value> {
    let clean = take(crate::redact::redact_secrets(text).trim(), 4000).to_string();
    if clean.chars().count() < 3 {
        return Err(bad_request("FEEDBACK_EMPTY", "Write a few words of feedback first"));
    }
    let mut kept = false;
    if let Some(root) = project_root {
        let file = Path::new(root).join(".koy").join("feedback.md");
        let _ = std::fs::create_dir_all(file.parent().unwrap());
        let exists = file.exists();
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&file) {
            kept = write!(f, "{}\n- {} — {} ({})\n", if exists { "" } else { "# KOY feedback\n" }, crate::util::now_iso(), clean.replace('\n', " "), classify(&clean)).is_ok();
        }
    }
    ctx.bus.emit("feedback.submitted", json!({ "delivered": "project" }), &EventMeta::default());
    Ok(json!({ "delivered": "project", "kept": kept, "issuesUrl": ISSUES, "thanked": false }))
}
