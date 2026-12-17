//! How KOY scores models for a task: catalog traits per family, measured latency / reliability, memory fit, profiles.

use crate::types::{Model, ModelStats};

/// What KOY knows about a task when picking a model for it.
#[derive(Debug, Clone, Default)]
pub struct TaskTraits {
    pub goal: Option<String>,
    pub role: Option<String>,
    pub role_name: Option<String>,
    pub scope_paths: Option<Vec<String>>,
    /// A model the user pinned.
    pub model_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Traits {
    pub quality: f64,
    pub speed: f64,
    pub cost_in: f64,
    pub cost_out: f64,
    pub local: bool,
    /// Parameters in billions (local models), used for memory fit.
    pub size_b: Option<f64>,
    pub family: String,
    pub measured: bool,
}

/// Rough difficulty from the goal text and the breadth of the scope.
pub fn complexity(t: &TaskTraits) -> &'static str {
    let goal = t.goal.as_deref().unwrap_or("");
    let scope = t.scope_paths.as_deref().unwrap_or(&[]);
    let broad = scope.iter().any(|p| p == "**" || p == "." || p.starts_with("**")) || scope.len() > 3;
    let complex = crate::re!(r"(?i)\b(refactor|architect|architecture|design|migrat|rewrite|security|concurren|performance|optimi[sz]e|optimi[sz]|algorithm|multi[- ]?file|across|integrat|protocol|database schema)");
    let simple = crate::re!(r"(?i)\b(typo|rename|comment|readme|docs?|documentation|format|lint|bump|version|log message|spelling|small|tiny|one[- ]line)");
    let len = goal.chars().count();
    if complex.is_match(goal) || len > 400 || broad {
        return "complex";
    }
    if simple.is_match(goal) && len < 160 {
        return "simple";
    }
    match t.role.as_deref() {
        Some("planner") | Some("plan") | Some("requirements") => "complex",
        _ => "normal",
    }
}

/// Parameters in billions from an Ollama/LM Studio style id (`qwen2.5-coder:7b`, `llama-3.1-70b-instruct`).
pub fn params_b(id: &str) -> Option<f64> {
    if let Some(c) = crate::re!(r"(?i)[:\-_/ ](\d+(?:\.\d+)?)b\b").captures(id) {
        return c[1].parse().ok();
    }
    crate::re!(r"(?i)(\d+(?:\.\d+)?)b(?:[-_:]|$)").captures(id).and_then(|c| c[1].parse().ok())
}

struct CloudTraits {
    quality: f64,
    speed: f64,
    cost_in: f64,
    cost_out: f64,
    family: &'static str,
}

fn cloud(id: &str) -> Option<CloudTraits> {
    let t = |q, s, i, o, f| Some(CloudTraits { quality: q, speed: s, cost_in: i, cost_out: o, family: f });
    if crate::re!(r"claude-(fable|mythos)").is_match(id) { return t(10.0, 3.0, 10.0, 50.0, "claude"); }
    if crate::re!(r"claude-opus").is_match(id) { return t(9.5, 4.5, 4.0, 20.0, "claude"); }
    if crate::re!(r"claude-sonnet").is_match(id) { return t(9.0, 6.5, 2.0, 10.0, "claude"); }
    if crate::re!(r"claude-haiku").is_match(id) { return t(7.0, 9.0, 1.0, 5.0, "claude"); }
    if crate::re!(r"gpt-\d.*(mini|nano)|o\d-mini").is_match(id) { return t(7.0, 9.0, 0.3, 1.2, "openai"); }
    if crate::re!(r"gpt-\d|^o\d").is_match(id) { return t(9.0, 6.0, 2.0, 10.0, "openai"); }
    if crate::re!(r"deepseek-(reasoner|r\d)").is_match(id) { return t(8.5, 3.5, 0.55, 2.19, "deepseek"); }
    if crate::re!(r"deepseek").is_match(id) { return t(8.0, 6.5, 0.27, 1.1, "deepseek"); }
    if crate::re!(r"gpt-oss-20b").is_match(id) { return t(7.0, 10.0, 0.075, 0.3, "openai-oss"); }
    if crate::re!(r"gpt-oss").is_match(id) { return t(8.0, 10.0, 0.15, 0.6, "openai-oss"); }
    if crate::re!(r"gemini.*lite").is_match(id) { return t(7.0, 9.0, 0.3, 2.5, "gemini"); }
    if crate::re!(r"gemini.*flash").is_match(id) { return t(8.0, 8.5, 1.5, 7.5, "gemini"); }
    if crate::re!(r"gemini").is_match(id) { return t(9.0, 6.0, 2.0, 10.0, "gemini"); }
    None
}

/// Afliz AI Router (auto): one candidate for all the router's models. Its traits are what the router does for each task
/// class (simple → its fastest model, no thinking; complex → its strongest), until KOY has measured that class (≥ 3
/// calls, `afliz_auto::stats_key`). Cost: a share of the plan's allowance, cheaper than a paid key.
pub fn auto_traits(c: &str, stats: Option<&ModelStats>) -> Traits {
    let (quality, speed) = match c {
        "simple" => (7.0, 8.5),
        "complex" => (9.0, 5.0),
        _ => (8.0, 7.0),
    };
    let mut t = Traits { quality, speed, cost_in: 0.5, cost_out: 2.0, local: false, size_b: None, family: "afliz".into(), measured: false };
    measure(&mut t, stats);
    t
}

pub fn traits(m: &Model, stats: Option<&ModelStats>) -> Traits {
    if m.id == crate::afliz_auto::MODEL_ID {
        return auto_traits("normal", stats);
    }
    let id = m.remote().to_lowercase();
    let mut t = if m.kind == "local" {
        let size = params_b(&id).unwrap_or(7.0);
        // Bigger local models are better and slower; coder-tuned ones are better at code.
        let coder = if crate::re!(r"coder|code").is_match(&id) { 0.8 } else { 0.0 };
        let quality = (1.5 + (size + 1.0).log2() * 1.6 + coder).min(9.0);
        let speed = (9.5 - (size + 1.0).log2() * 1.6).clamp(1.5, 9.0);
        let family = crate::re!(r"[:\-.\d]").split(&id).next().filter(|s| !s.is_empty()).unwrap_or(&id).to_string();
        Traits { quality, speed, cost_in: 0.0, cost_out: 0.0, local: true, size_b: Some(size), family, measured: false }
    } else {
        match cloud(&id) {
            Some(c) => Traits { quality: c.quality, speed: c.speed, cost_in: c.cost_in, cost_out: c.cost_out, local: false, size_b: None, family: c.family.into(), measured: false },
            None => Traits {
                quality: 7.5, speed: 6.0, cost_in: 3.0, cost_out: 15.0, local: false, size_b: None,
                family: id.split('-').next().unwrap_or(&id).to_string(), measured: false,
            },
        }
    };
    measure(&mut t, stats);
    t
}

/// Real measurements (≥ 3 calls) override the speed guess and penalise unreliable models.
fn measure(t: &mut Traits, stats: Option<&ModelStats>) {
    if let Some(s) = stats.filter(|s| s.calls >= 3.0) {
        let tps = s.out_tokens / (s.total_ms / 1000.0).max(0.001);
        if tps > 0.0 {
            t.speed = ((tps + 1.0).log2() * 1.6).clamp(1.0, 10.0);
        }
        let fail_rate = s.failures / s.calls;
        t.quality *= 1.0 - fail_rate.min(0.5);
        t.measured = true;
    }
}

/// Will a local model of this size run in this machine's memory (4-bit weights ≈ 0.6 GB per billion params, + headroom)?
pub fn fits_memory(size_b: Option<f64>, memory_bytes: u64) -> bool {
    match size_b {
        None => true,
        Some(b) => b * 0.6e9 + 1.5e9 <= memory_bytes as f64 * 0.8,
    }
}

/// Score one candidate for a profile. Higher is better.
pub fn score(profile: &str, t: &Traits, c: &str, review_bias: Option<&str>) -> f64 {
    let cost = (t.cost_in + t.cost_out * 3.0) / 4.0; // $/1M, output-weighted
    let cost_penalty = (cost * 0.12).min(2.5);
    match profile {
        // Performance: the strongest model; speed a little, cost barely.
        "performance" => t.quality + t.speed * 0.15 - cost_penalty * 0.1,
        // Reliable: the lowest cost that still does the job — free local models first, then the cheapest capable cloud model.
        "reliable" => t.quality * 0.5 + t.speed * 0.2 - cost_penalty * 1.6 + if t.local { 1.5 } else { 0.0 } - if t.quality < 3.0 { 4.0 } else { 0.0 },
        "fast" => t.speed + t.quality * 0.35 - cost_penalty * 0.5 - if t.quality < 3.0 { 5.0 } else { 0.0 },
        "balanced" => {
            let wq = match c {
                "complex" => 0.8,
                "normal" => 0.62,
                _ => 0.45,
            };
            wq * t.quality + (1.0 - wq) * t.speed - cost_penalty
        }
        "private-local" => t.quality * 0.75 + t.speed * 0.25,
        "review-only" => t.quality + if review_bias.is_some_and(|b| t.family != b) { 1.0 } else { 0.0 } - cost_penalty * 0.3,
        _ => t.quality,
    }
}

fn num(n: f64) -> String {
    if n.fract() == 0.0 { format!("{}", n as i64) } else { format!("{n}") }
}
pub fn fmt_cost(t: &Traits) -> String {
    if t.family == "afliz" {
        return "included in your plan".into();
    }
    if t.local { "$0 · local compute".into() } else { format!("${} / ${} per 1M tok", num(t.cost_in), num(t.cost_out)) }
}
/// Rough wall time for a ~400-token answer.
pub fn fmt_latency(t: &Traits) -> String {
    let tps = 2f64.powf(t.speed / 1.6) - 1.0;
    format!("~{}s", ((400.0 / tps.max(1.0)).round() as i64).max(1))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_parameter_counts() {
        assert_eq!(params_b("qwen2.5-coder:7b"), Some(7.0));
        assert_eq!(params_b("llama-3.1-70b-instruct"), Some(70.0));
        assert_eq!(params_b("qwen2.5-coder:1.5b"), Some(1.5));
        assert_eq!(params_b("gpt-5.5"), None);
    }
    #[test]
    fn judges_complexity() {
        let t = |g: &str| TaskTraits { goal: Some(g.into()), ..Default::default() };
        assert_eq!(complexity(&t("Refactor the parser")), "complex");
        assert_eq!(complexity(&t("Fix a typo in the README")), "simple");
        assert_eq!(complexity(&t("Add a greeting")), "normal");
    }
}
