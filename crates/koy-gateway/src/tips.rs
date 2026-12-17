//! Tips for building something big: local models handle one file and one function well; a project with several
//! modules, a parser or a CLI plus tests usually needs a cloud model. Chat says so once per conversation.

use crate::types::ChatAction;

/// 0–1: how much a request looks like a multi-part build (files named, heavy components, length, listed parts).
pub fn build_complexity(text: &str) -> f64 {
    if !crate::re!(r"(?i)\b(build|create|make|write|implement|develop|scaffold|set up|generate)\b").is_match(text) {
        return 0.0;
    }
    let mut files: Vec<&str> = crate::re!(r"[\w./-]+\.(?:[cm]?[jt]sx?|py|go|rs|java|kt|swift|rb|php|cs)\b").find_iter(text).map(|m| m.as_str()).collect();
    files.sort();
    files.dedup();
    let parts = crate::re!(r"[;:]|\band\b|,").find_iter(text).count();
    let mut score: f64 = 0.0;
    if files.len() >= 3 {
        score += 0.45;
    } else if files.len() == 2 {
        score += 0.25;
    }
    if crate::re!(r"(?i)\b(engine|parser|compiler|interpreter|lexer|framework|server|api|backend|frontend|full[- ]stack|database|auth(entication)?|app|application|game|cli|library|sdk|plugin system|multi[- ]?(file|module))\b").is_match(text) {
        score += 0.25;
    }
    let n = text.chars().count();
    if n > 300 {
        score += 0.2;
    } else if n > 160 {
        score += 0.1;
    }
    if parts >= 6 {
        score += 0.15;
    }
    if crate::re!(r"(?i)\b(complex|complete|full|production|end[- ]to[- ]end|whole)\b").is_match(text) {
        score += 0.15;
    }
    score.min(1.0)
}

/// The tip, or None when the request is small or a cloud model is already usable.
pub fn complex_build_tip(text: &str, has_cloud: bool) -> Option<(String, Vec<ChatAction>)> {
    if has_cloud || build_complexity(text) < 0.5 {
        return None;
    }
    Some((
        [
            "> **Tip — this looks like a multi-part build.** Only local models are set up, and they do best with one file at a time.",
            "> - Add a cloud model key (Anthropic, OpenAI, DeepSeek …) and set **Implement** to *Performance* in Manage Agents — it builds and fixes much more reliably.",
            "> - Or split the work: one `/task` per file, naming its functions and behaviour, then a Verify step that runs the tests.",
            "> - Use **Run plan** when I offer one, so each step gets the results of the one before.",
        ]
        .join("\n"),
        vec![
            ChatAction { command: "/llmprovider add anthropic".into(), label: "Add a cloud API key (Anthropic)".into() },
            ChatAction { command: "/llmprovider add openai".into(), label: "Add a cloud API key (OpenAI)".into() },
        ],
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    const COMPLEX: &str = "Build an expression engine: src/lexer.js tokenizes numbers, src/parser.js is a recursive-descent parser, src/evaluate.js exports evaluate(expression, variables), src/cli.js prints the result; add test/evaluate.test.js with node:test covering precedence, variables and errors.";
    #[test]
    fn spots_multi_part_builds() {
        assert!(build_complexity(COMPLEX) >= 0.5);
        assert!(build_complexity("add a subtract(a, b) function to src/math.js") < 0.5);
        assert_eq!(build_complexity("what does src/parser.js do?"), 0.0);
    }
    #[test]
    fn suggests_a_cloud_key_only_without_one() {
        let (text, actions) = complex_build_tip(COMPLEX, false).unwrap();
        assert!(text.contains("multi-part build"));
        assert_eq!((actions[0].command.as_str(), actions[0].label.as_str()), ("/llmprovider add anthropic", "Add a cloud API key (Anthropic)"));
        assert!(complex_build_tip(COMPLEX, true).is_none());
    }
}
