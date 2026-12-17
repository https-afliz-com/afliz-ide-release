//! The real icons of the apps KOY connects to, read from this Mac: Mail, File System (Finder), Terminal and GitHub
//! (GitHub Desktop, when installed) show their own icon in Connections › Apps. macOS draws the icon
//! (`NSWorkspace.iconForFile`, through a small JavaScript for Automation script); KOY bundles none of them. Anything
//! else — the Browser, PowerShell, Jira, apps that aren't installed, Windows and Linux — keeps KOY's line icons.

use base64::Engine;
use serde_json::{Map, Value};
use std::sync::OnceLock;

/// KOY's app key → the bundle ids of the app on this Mac (the first one installed is used).
pub const BUNDLES: &[(&str, &[&str])] = &[
    ("mail", &["com.apple.mail"]),
    ("filesystem", &["com.apple.finder"]),
    ("terminal", &["com.apple.Terminal"]),
    ("github", &["com.github.GitHubClient"]),
];

const SCRIPT: &str = include_str!("../data/app-icons.js");
static CACHE: OnceLock<Value> = OnceLock::new();

pub fn args() -> Vec<String> {
    BUNDLES.iter().flat_map(|(k, bs)| bs.iter().map(move |b| format!("{k}={b}"))).collect()
}

/// `{ key: "data:image/png;base64,…" }`, read once per run.
pub async fn icons() -> Value {
    if let Some(v) = CACHE.get() {
        return v.clone();
    }
    let v = tokio::task::spawn_blocking(read).await.unwrap_or(Value::Object(Map::new()));
    CACHE.get_or_init(|| v).clone()
}

#[cfg(target_os = "macos")]
fn read() -> Value {
    let mut out = Map::new();
    let dir = std::env::temp_dir().join(format!("koy-app-icons-{}", std::process::id()));
    if std::fs::create_dir_all(&dir).is_err() {
        return Value::Object(out);
    }
    let script = dir.join("icons.js");
    if std::fs::write(&script, SCRIPT).is_err() {
        return Value::Object(out);
    }
    let Ok(run) = std::process::Command::new("/usr/bin/osascript").arg("-l").arg("JavaScript").arg(&script).arg(&dir).args(args()).output() else { return Value::Object(out) };
    let files: Map<String, Value> = serde_json::from_slice(String::from_utf8_lossy(&run.stdout).trim().as_bytes()).unwrap_or_default();
    for (k, f) in files {
        if let Some(png) = f.as_str().and_then(|f| std::fs::read(f).ok()).filter(|b| b.starts_with(b"\x89PNG")) {
            out.insert(k, Value::String(format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(png))));
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    Value::Object(out)
}

#[cfg(not(target_os = "macos"))]
fn read() -> Value {
    Value::Object(Map::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_app_with_a_mac_icon_is_a_koy_app() {
        for (k, _) in BUNDLES {
            assert!(crate::seed::APP_DEFS.iter().any(|d| d.key == *k), "{k} isn't one of KOY's apps");
        }
        assert_eq!(args().len(), BUNDLES.len());
    }
}
