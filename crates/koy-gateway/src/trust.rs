//! Workspace Trust assessment and acceptance (PRD-12, UX-11).

use crate::context::Ctx;
use crate::errors::{conflict, forbidden, ApiResult};
use crate::events::EventMeta;
use crate::project::Rt;
use crate::types::{SecretFinding, WorkspaceTrust};
use serde::Deserialize;
use serde_json::json;
use std::path::Path;

pub fn secret_kind(name: &str) -> Option<&'static str> {
    if crate::re!(r"^\.env(\..+)?$").is_match(name) {
        Some("environment file")
    } else if crate::re!(r"(?i)\.(pem|key|p12|pfx)$").is_match(name) {
        Some("private key / certificate")
    } else if crate::re!(r"^id_(rsa|ed25519|ecdsa)$").is_match(name) {
        Some("SSH private key")
    } else if crate::re!(r"(?i)^credentials(\.json)?$").is_match(name) {
        Some("credentials file")
    } else if crate::re!(r"(?i)^secrets?\.(json|ya?ml|toml)$").is_match(name) {
        Some("secrets file")
    } else if crate::re!(r"\.tfstate$").is_match(name) {
        Some("Terraform state")
    } else {
        None
    }
}

fn scan(root: &Path) -> Vec<SecretFinding> {
    let mut found = vec![];
    let mut seen = 0usize;
    fn walk(root: &Path, dir: &Path, depth: usize, seen: &mut usize, found: &mut Vec<SecretFinding>) {
        if depth > 4 || *seen > 4000 {
            return;
        }
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        let mut entries: Vec<_> = rd.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for d in entries {
            let name = d.file_name().to_string_lossy().into_owned();
            if [".git", "node_modules", ".koy"].contains(&name.as_str()) {
                continue;
            }
            *seen += 1;
            let abs = d.path();
            let is_dir = d.file_type().map(|t| t.is_dir()).unwrap_or(false);
            if is_dir {
                walk(root, &abs, depth + 1, seen, found);
            } else if let Some(kind) = secret_kind(&name) {
                found.push(SecretFinding { path: crate::util::slash(abs.strip_prefix(root).unwrap_or(&abs)), kind: kind.into() });
            }
        }
    }
    walk(root, root, 0, &mut seen, &mut found);
    found
}

pub fn get(ctx: &Ctx, rt: &Rt) -> Option<WorkspaceTrust> {
    ctx.global.read(|g| g.trust.get(&rt.root_str()).cloned())
}

pub async fn assess(ctx: &Ctx, rt: &Rt, meta: &EventMeta) -> WorkspaceTrust {
    let root = rt.root();
    let findings = tokio::task::spawn_blocking({
        let r = root.clone();
        move || scan(&r)
    })
    .await
    .unwrap_or_default();
    let is_repo = root.join(".git").exists();
    let docker = crate::git::run("docker", &["--version"], &root, 3000, &[]).await.code == 0;
    let prev = get(ctx, rt);
    let risk = if findings.len() >= 3 { "high" } else if !findings.is_empty() || !is_repo { "medium" } else { "low" };
    let t = WorkspaceTrust {
        workspace_id: rt.id.clone(),
        risk_level: risk.into(),
        allowed_paths: prev.as_ref().map(|p| p.allowed_paths.clone()).unwrap_or_else(|| vec![".".into()]),
        network_policy: prev.as_ref().map(|p| p.network_policy.clone()).unwrap_or_else(|| "denied".into()),
        network_allowlist: prev.as_ref().map(|p| p.network_allowlist.clone()).unwrap_or_default(),
        excluded_paths: prev.as_ref().map(|p| p.excluded_paths.clone()).unwrap_or_else(|| findings.iter().map(|f| f.path.clone()).collect()),
        secret_findings: findings.clone(),
        // What agents really run in: their worktree, in your login shell. No container (an older project's setting said so).
        sandbox_mode: if is_repo { "worktree".into() } else { "none".into() },
        sandbox_available: docker,
        mode: prev.as_ref().and_then(|p| p.mode.clone()),
        elevated_risk_acknowledged: prev.as_ref().is_some_and(|p| p.elevated_risk_acknowledged),
        accepted_at: prev.as_ref().and_then(|p| p.accepted_at.clone()),
    };
    ctx.global.write(|g| g.trust.insert(rt.root_str(), t.clone()));
    ctx.bus.emit("workspace.trustAssessed", json!({ "workspaceId": rt.id, "riskLevel": risk, "secrets": findings.len() }), &meta.project(&rt.id));
    t
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcceptTrust {
    pub mode: String,
    pub allowed_paths: Option<Vec<String>>,
    pub excluded_paths: Option<Vec<String>>,
    pub network_allowlist: Option<Vec<String>>,
    #[serde(default)]
    pub acknowledge_elevated_risk: bool,
}

pub async fn accept(ctx: &Ctx, rt: &Rt, req: AcceptTrust, meta: &EventMeta) -> ApiResult<WorkspaceTrust> {
    if !["trust-defaults", "configure-limits", "no-agent-access"].contains(&req.mode.as_str()) {
        return Err(crate::errors::validation("mode: Invalid option: expected one of \"trust-defaults\"|\"configure-limits\"|\"no-agent-access\""));
    }
    let mut t = assess(ctx, rt, meta).await;
    if req.mode != "no-agent-access" && t.risk_level == "high" && !req.acknowledge_elevated_risk {
        return Err(conflict("ELEVATED_RISK_ACK_REQUIRED", "This workspace contains several secret-like files. Acknowledge the elevated risk, exclude them, or open without agent access.")
            .details(json!({ "findings": t.secret_findings })));
    }
    t.mode = Some(req.mode.clone());
    t.accepted_at = Some(crate::util::now_iso());
    t.elevated_risk_acknowledged = req.acknowledge_elevated_risk;
    if let Some(a) = req.allowed_paths {
        t.allowed_paths = a;
    }
    if let Some(e) = req.excluded_paths {
        t.excluded_paths = e;
    }
    t.network_policy = if req.network_allowlist.as_ref().is_some_and(|l| !l.is_empty()) { "allowlist".into() } else { "denied".into() };
    if let Some(n) = req.network_allowlist {
        t.network_allowlist = n;
    }
    ctx.global.write(|g| g.trust.insert(rt.root_str(), t.clone()));
    ctx.bus.emit("workspace.trustAssessed", json!({ "workspaceId": rt.id, "accepted": true, "mode": req.mode }), &meta.project(&rt.id));
    Ok(t)
}

/// Fails unless the user has accepted a trust mode that grants agent access.
pub fn require_agent_access(ctx: &Ctx, rt: &Rt) -> ApiResult<WorkspaceTrust> {
    let t = get(ctx, rt).filter(|t| t.mode.is_some()).ok_or_else(|| forbidden("TRUST_REQUIRED", "Review Workspace Trust before running an agent task in this project"))?;
    if t.mode.as_deref() == Some("no-agent-access") {
        return Err(forbidden("AGENT_ACCESS_DISABLED", "This project was opened without agent access"));
    }
    Ok(t)
}
