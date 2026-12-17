//! Global command bar (UI §2.3): file names (no content search in v1), branches, tasks.

use crate::context::Ctx;
use crate::project::Rt;
use serde_json::{json, Value};

pub async fn search(ctx: &Ctx, rt: Option<&Rt>, q: &str) -> Vec<Value> {
    let n = q.trim().to_lowercase();
    let Some(rt) = rt.filter(|_| !n.is_empty()) else { return vec![] };
    let hit = |s: &str| s.to_lowercase().contains(&n);
    let mut out = vec![];
    for p in crate::files::flat(&rt.root()).into_iter().filter(|p| hit(p)).take(8) {
        out.push(json!({ "type": "file", "label": p.rsplit('/').next().unwrap_or(&p), "detail": p, "ref": p }));
    }
    for b in crate::git::branches(ctx, rt).await.into_iter().filter(|b| hit(&b.name)).take(6) {
        out.push(json!({ "type": "branch", "label": b.name, "detail": if b.current { Some("current branch") } else { None }, "ref": b.name }));
    }
    for t in crate::tasks::list(ctx, rt, Some(q), None, None).into_iter().take(6) {
        out.push(json!({ "type": "task", "label": t.goal, "detail": format!("{} · {}", t.id, t.status), "ref": t.id }));
    }
    out
}
