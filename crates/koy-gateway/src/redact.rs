//! Secrets never leave KOY in plain text: command output, chat replies, GitHub issues and model context all pass
//! through here first. Known token formats (and any values registered at runtime, like the gateway token) are
//! replaced with "[redacted]".

use parking_lot::RwLock;
use std::collections::HashSet;
use std::sync::LazyLock;

static PATTERNS: LazyLock<Vec<regex::Regex>> = LazyLock::new(|| {
    [
        r"\bgh[pousr]_[A-Za-z0-9]{20,}\b",
        r"\bgithub_pat_[A-Za-z0-9_]{20,}\b",
        r"\bxox[abeposr]-[A-Za-z0-9-]{10,}\b",
        r"\bxapp-[A-Za-z0-9-]{10,}\b",
        r"\bsk-(?:ant-|proj-)?[A-Za-z0-9_-]{20,}\b",
        r"\bAIza[0-9A-Za-z_-]{30,}\b",
        r"\bya29\.[0-9A-Za-z_-]{20,}\b",
        r"\b1//[0-9A-Za-z_-]{30,}\b",
        r"\bGOCSPX-[A-Za-z0-9_-]{20,}\b",
        r"\bAKIA[0-9A-Z]{16}\b",
        r"\bglpat-[A-Za-z0-9_-]{20,}\b",
        r"\bnpm_[A-Za-z0-9]{30,}\b",
        r"-----BEGIN [A-Z ]*PRIVATE KEY-----[\s\S]*?-----END [A-Z ]*PRIVATE KEY-----",
    ]
    .iter()
    .map(|p| regex::Regex::new(p).unwrap())
    .collect()
});

/// Rules that keep their context (the key name, the URL host) and replace only the secret. Applied first.
static KEEPING: LazyLock<Vec<(fancy_regex::Regex, &'static str)>> = LazyLock::new(|| {
    vec![
        (fancy_regex::Regex::new(r"(https?://)[^\s/:@]+:[^\s/@]+@").unwrap(), "${1}[redacted]@"),
        (fancy_regex::Regex::new(r"(https?://)(?:oauth2|[A-Za-z0-9_-]{30,})@").unwrap(), "${1}[redacted]@"),
        (
            fancy_regex::Regex::new(r#"(?i)(\b(?:authorization|x-api-key|api[-_]?key|access[-_]?token|refresh[-_]?token|client[-_]?secret|password|passwd|secret)\b\s*[:=]\s*)(?:Bearer\s+)?["']?(?!\[redacted\])[^\s"',;@]{8,}"#).unwrap(),
            "${1}[redacted]",
        ),
    ]
});

static EXTRA: LazyLock<RwLock<HashSet<String>>> = LazyLock::new(|| RwLock::new(HashSet::new()));

/// Register a runtime secret (gateway token, a freshly issued OAuth token) so it is scrubbed wherever it appears.
pub fn register_secret(value: &str) {
    if value.chars().count() >= 8 {
        EXTRA.write().insert(value.to_string());
    }
}

pub fn redact_secrets(text: &str) -> String {
    let mut out = text.to_string();
    for v in EXTRA.read().iter() {
        if out.contains(v.as_str()) {
            out = out.replace(v.as_str(), "[redacted]");
        }
    }
    for (re, to) in KEEPING.iter() {
        if let Ok(r) = re.try_replacen(&out, 0, *to) {
            out = r.into_owned();
        }
    }
    for re in PATTERNS.iter() {
        out = re.replace_all(&out, "[redacted]").into_owned();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scrubs_tokens_and_keeps_context() {
        assert_eq!(redact_secrets("token ghp_abcdefghijklmnopqrstuvwxyz0123"), "token [redacted]");
        assert_eq!(redact_secrets("https://user:pass1234@github.com/x"), "https://[redacted]@github.com/x");
        assert_eq!(redact_secrets("api_key=abcdefgh12345"), "api_key=[redacted]");
        assert_eq!(redact_secrets("Authorization: Bearer abcdefghijkl"), "Authorization: [redacted]");
        register_secret("my-runtime-secret");
        assert_eq!(redact_secrets("x my-runtime-secret y"), "x [redacted] y");
    }
    #[test]
    fn redacts_formats_urls_and_key_values() {
        let t = [
            "gh: ghp_0123456789abcdefghijABCDEFGHIJ012345", "pat github_pat_11ABCDEFG0123456789_abcdefghijklmnop",
            "slack xoxb-1234567890-0987654321-abcdefghijkl", "openai sk-proj-abcdefghijklmnopqrstuvwxyz012345",
            "google AIzaSyA1234567890abcdefghijklmnopqrstu ya29.a0AfH6SMBabcdefghijklmnopqrstuv",
            "origin https://x-access-token:ghs_abcdefghijklmnopqrstuvwxyz0123@github.com/o/r.git (fetch)",
            "API_KEY=supersecretvalue123 password: hunter2hunter2", "Authorization: Bearer abcdefghijklmnopqrstuvwxyz",
        ]
        .join("\n");
        let r = redact_secrets(&t);
        for leak in ["ghp_0123", "github_pat_11", "xoxb-1234", "sk-proj-abc", "AIzaSyA", "ya29.a0", "ghs_abc", "supersecretvalue123", "hunter2hunter2", "abcdefghijklmnopqrstuvwxyz\n"] {
            assert!(!r.contains(leak), "{leak} leaked: {r}");
        }
        assert!(r.contains("origin https://[redacted]@github.com/o/r.git (fetch)"));
        assert!(r.contains("API_KEY=[redacted]"));
        register_secret("gateway-token-value-123");
        assert_eq!(redact_secrets("token gateway-token-value-123 here"), "token [redacted] here");
        assert_eq!(redact_secrets("plain text, no secrets: npm test passed"), "plain text, no secrets: npm test passed");
    }
}
