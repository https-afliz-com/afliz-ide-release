//! Deterministic stand-in for a model, used only in the sandbox and tests (`stub_llm`). It never calls a provider.
//! Chat gets an echo; the agent runner gets a fixed short script (look, change or read, run the checks it is told to,
//! finish) so the *real* runner code (tool dispatch, scope checks, change sets, evidence, approvals) runs end-to-end.

use crate::llm::{Completion, CompletionInput};
#[cfg(feature = "sandbox")]
use serde_json::{json, Value};

/// `text.split(/(?<=\s)/)`: pieces that each end with one whitespace character (the last may not).
pub fn split_keep_ws(text: &str) -> Vec<String> {
    let mut out = vec![];
    let mut cur = String::new();
    for c in text.chars() {
        cur.push(c);
        if c.is_whitespace() {
            out.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

#[cfg(feature = "sandbox")]
fn tokens(n: usize) -> u64 {
    (n as u64).div_ceil(4)
}

/// Put this in a task's goal and the stub model stops answering it in JSON (the task fails).
pub const STUB_BROKEN: &str = "[stub: model breaks]";

/// A stub file for a path the goal names: a comment in the file's own syntax (a test points at the code it tests).
#[cfg(feature = "sandbox")]
fn stub_file(file: &str, goal: &str, named: &[String]) -> String {
    let line = format!("KOY stub change: {goal}");
    if crate::re!(r"(?i)\.json$").is_match(file) {
        return "{}\n".into();
    }
    if crate::re!(r"(?i)\.(md|txt|py|sh|rb|ya?ml|toml)$").is_match(file) {
        return format!("# {line}\n");
    }
    if crate::re!(r"(?i)\.(html|vue|svelte)$").is_match(file) {
        return format!("<!-- {line} -->\n");
    }
    if crate::re!(r"(?i)\.(css|scss|less)$").is_match(file) {
        return format!("/* {line} */\n");
    }
    let is_test = |f: &str| crate::re!(r"(^|/)(test|tests|__tests__)/|\.(test|spec)\.").is_match(f);
    if is_test(file) {
        if let Some(code) = named.iter().find(|f| f.as_str() != file && !is_test(f)) {
            let rel = pathdiff(code, file);
            return format!("// {line}\n// tests import '{rel}'\n");
        }
    }
    format!("// {line}\n")
}
/// `code` relative to the folder of `from` (posix), starting with ./ or ../.
#[cfg(feature = "sandbox")]
fn pathdiff(code: &str, from: &str) -> String {
    let from_dir: Vec<&str> = from.split('/').collect::<Vec<_>>()[..from.split('/').count() - 1].to_vec();
    let to: Vec<&str> = code.split('/').collect();
    let common = from_dir.iter().zip(&to).take_while(|(a, b)| a == b).count();
    let ups = from_dir.len() - common;
    let rest = to[common..].join("/");
    if ups == 0 { format!("./{rest}") } else { format!("{}{rest}", "../".repeat(ups)) }
}

#[cfg(not(feature = "sandbox"))]
pub fn stub_complete(_model_name: &str, _input: &CompletionInput) -> Completion {
    panic!("Sandbox mode, the stub model and demo data are not part of production builds — use a development build for them")
}

#[cfg(feature = "sandbox")]
pub fn stub_complete(model_name: &str, input: &CompletionInput) -> Completion {
    use crate::requirements::split_requirements;
    let last = input.messages.last().map(|m| m.content.clone()).unwrap_or_default();
    if !input.json {
        // As the Orchestrator, a request to build something gets the full plan, so the sandbox can run the whole flow.
        let asked = input.messages.iter().rev().find(|m| m.role == "user" && !m.content.starts_with("TOOL RESULTS")).map(|m| m.content.clone()).unwrap_or_else(|| last.clone());
        if input.system.as_deref().is_some_and(|s| s.contains("You are the Orchestrator"))
            && crate::re!(r"(?i)^(add|build|create|implement|write|make)\b").is_match(asked.trim())
            && !last.starts_with("TOOL RESULTS")
        {
            let goal = crate::re!(r"[.!]+$").replace(&crate::util::squash_ws(asked.trim()), "").into_owned();
            // Numbered requirements: one task per requirement, as the requirements skill asks.
            if let Some(reqs) = split_requirements(&goal) {
                let mut lines = vec!["One task per requirement (sandbox stub model):".to_string()];
                for it in &reqs.items {
                    lines.push(format!("[[assign implement {}{}]]", if reqs.preamble.is_empty() { String::new() } else { format!("{} — ", reqs.preamble) }, it));
                }
                let text = lines.join("\n");
                let n = text.chars().count();
                return Completion { text, input_tokens: 0, output_tokens: tokens(n), images_dropped: false };
            }
            let text = [
                format!("Here's the plan for \"{goal}\" (sandbox stub model):"),
                "1. Explore the code and record the requirements. 2. Implement it with tests. 3. Quality checks it against the requirements.".to_string(),
                format!("[[assign explore find the code and tests involved in, and document the requirements for: {goal}]]"),
                format!("[[assign implement {goal}]]"),
                format!("[[assign quality write test cases for the requirements, run the tests and review: {goal}]]"),
            ]
            .join("\n");
            let n = text.chars().count();
            return Completion { text, input_tokens: 0, output_tokens: tokens(n), images_dropped: false };
        }
        // Files attached in chat: the stub says which ones reached it (as text, as images), for the tests.
        let (said, files) = last.split_once(crate::chat_files::BLOCK_HEAD).unwrap_or((&last, ""));
        let images = input.messages.last().map(|m| m.images.len()).unwrap_or(0);
        let lines: Vec<&str> = files.lines().collect();
        let seen: Vec<String> = lines
            .iter()
            .enumerate()
            .filter_map(|(i, l)| {
                let c = crate::re!(r"^--- (.+?) \((\w+)[^)]*\) ---$").captures(l)?;
                Some(if &c[2] == "text" { format!("{} (text: {})", &c[1], crate::util::take(lines.get(i + 1).unwrap_or(&"").trim(), 40)) } else { format!("{} ({})", &c[1], &c[2]) })
            })
            .collect();
        let note = if seen.is_empty() { String::new() } else { format!(" · files: {} · images shown: {images}", seen.join(", ")) };
        return Completion { text: format!("[stub reply from {model_name}] {}{note}", crate::util::take(said.trim(), 160)), input_tokens: 0, output_tokens: 0, images_dropped: false };
    }

    let brief = input.messages.first().map(|m| m.content.clone()).unwrap_or_default();
    let line = |re: &regex::Regex| re.captures(&brief).map(|c| c[1].to_string());
    let id = line(crate::re!(r"(?m)^TASK_ID: (.+)$")).unwrap_or_else(|| "task".into());
    let goal = line(crate::re!(r"(?m)^GOAL: (.+)$")).unwrap_or_else(|| "Task".into());
    // A model that has stopped answering in JSON (as a provider having a bad day does): the task fails, for the tests of
    // what happens next (the retry, the Monitor's incident). Only a goal that asks for it.
    if goal.contains(STUB_BROKEN) {
        return Completion { text: "Sorry, I cannot help with that right now.".into(), input_tokens: 1, output_tokens: 1, images_dropped: false };
    }
    // `[stub: mcp server/tool …]` in a goal: the agent calls each of those MCP tools once, then finishes (for the tests).
    if let Some(c) = crate::re!(r"\[stub: mcp ([^\]]+)\]").captures(&goal) {
        let step = input.messages.iter().filter(|m| m.role == "assistant").count();
        let action = match c[1].split_whitespace().nth(step) {
            Some(tool) => json!({ "thought": "Call the tool.", "tool": "mcp", "args": { "tool": tool, "arguments": { "text": "from the stub model" } } }),
            None => json!({ "thought": "That was all.", "tool": "finish", "args": { "summary": "Called the MCP tools" } }),
        };
        return Completion { text: action.to_string(), input_tokens: 1, output_tokens: 1, images_dropped: false };
    }
    // Write inside the task scope: the static prefix of the first writable glob (`src/**` → `src/`).
    let scopes: Vec<String> = line(crate::re!(r"(?m)^FILES YOU MAY WRITE: (.+)$")).map(|s| s.split(',').map(|x| x.trim().to_string()).collect()).unwrap_or_default();
    let scope = scopes.first().cloned().unwrap_or_default();
    let prefix = if scope.starts_with("none") {
        String::new()
    } else {
        let p = crate::re!(r"[*?].*$").replace(&scope, "");
        crate::re!(r"^\./?").replace(&p, "").into_owned()
    };
    let is_file = crate::re!(r"(?i)\.[a-z0-9]+$").is_match(&prefix);
    let dir = if prefix.is_empty() || prefix.ends_with('/') { prefix.clone() } else if is_file { String::new() } else { format!("{prefix}/") };
    let step = input.messages.iter().filter(|m| m.role == "assistant").count();
    let read_only = crate::re!(r"(?m)^FILES YOU MAY WRITE: none").is_match(&brief);
    let verify = crate::re!(r"(?m)^ROLE: .*(quality|verify|tester)").is_match(&brief);
    // The runner's rules: run the project's tests when told to, and a verify task ends with a verdict.
    let must_run = line(crate::re!(r"(?m)^RUN BEFORE FINISHING: (.+?) — "));
    let allowed: Vec<String> = line(crate::re!(r"(?m)^SHELL COMMANDS ALLOWED: (.+)$")).map(|s| s.split(", ").filter(|c| *c != "none").map(str::to_string).collect()).unwrap_or_default();
    // Quality, the Troubleshooter and AIOps run the project's checks.
    let checker = verify || crate::re!(r"(?m)^ROLE: (perf|troubleshoot|aiops)\b").is_match(&brief);
    let run_cmd = must_run.or_else(|| if checker { allowed.iter().find(|c| crate::re!(r"\btest\b").is_match(c)).or(allowed.first()).cloned() } else { None });
    let failed = crate::re!(r"^RESULT of run_command:\nexit [1-9]").is_match(&last);
    let verdict = |text: &str| if verify { format!("VERDICT: {} — {}", if failed { "FAIL" } else { "PASS" }, text) } else { text.to_string() };
    let files: Vec<String> = brief.find("PROJECT FILES").map(|i| brief[i..].split('\n').skip(1).map(str::to_string).collect()).unwrap_or_default();
    let pick_main = || files.iter().find(|f| crate::re!(r"^(README\.md|package\.json)$").is_match(f)).or_else(|| files.iter().find(|f| !f.is_empty())).cloned().unwrap_or_else(|| "README.md".into());
    let mut plan: Vec<Value> = vec![];
    // Implement creates the files its goal names that aren't there yet (the runner checks that it did).
    let named: Vec<String> = if !read_only && crate::re!(r"(?m)^ROLE: (implement|frontend|backend|database)\b").is_match(&brief) {
        crate::runner::named_files(&goal).into_iter().filter(|f| !files.contains(f) && crate::runner::in_scope(f, &scopes)).collect()
    } else {
        vec![]
    };
    // Scope is one file (e.g. from an @mention): read it, then append a line to it — a real edit, reviewable as a diff.
    if !read_only && is_file && !prefix.contains('*') {
        let comment = if crate::re!(r"\.(ts|tsx|js|jsx|mjs|java|go|rs|c|cpp|cs|swift|kt)$").is_match(&prefix) {
            "// "
        } else if crate::re!(r"\.(py|sh|rb|ya?ml|toml)$").is_match(&prefix) {
            "# "
        } else {
            ""
        };
        let read = input
            .messages
            .iter()
            .enumerate()
            .find(|(i, m)| *i > 0 && m.role == "user" && m.content.starts_with("RESULT of read_file:"))
            .map(|(_, m)| m.content.trim_start_matches("RESULT of read_file:\n").to_string())
            .unwrap_or_default();
        let original = if crate::re!(r"^(File not found|Error)\b").is_match(&read) { String::new() } else { read };
        let kept = crate::re!(r"\n*$").replace(&original, "\n").into_owned();
        plan.push(json!({ "thought": "Read the file first.", "tool": "read_file", "args": { "path": prefix } }));
        plan.push(json!({ "thought": "Make the change.", "tool": "write_file", "args": { "path": prefix, "content": format!("{kept}{comment}KOY stub change: {goal}\n") } }));
        for f in named.iter().filter(|f| **f != prefix) {
            plan.push(json!({ "thought": format!("Write {f}."), "tool": "write_file", "args": { "path": f, "content": stub_file(f, &goal, &named) } }));
        }
    } else if read_only {
        plan.push(json!({ "thought": "Look at the project first.", "tool": "list_files", "args": {} }));
        plan.push(json!({ "thought": "Read the main file.", "tool": "read_file", "args": { "path": pick_main() } }));
    } else {
        plan.push(json!({ "thought": "Look at the project first.", "tool": "list_files", "args": {} }));
        // Quality reviews before it writes its test cases: it reads the project first.
        if verify {
            plan.push(json!({ "thought": "Read what is being checked.", "tool": "read_file", "args": { "path": pick_main() } }));
        }
        if named.is_empty() {
            plan.push(json!({ "thought": "Write the result file.", "tool": "write_file",
                "args": { "path": format!("{dir}agent-output/{id}.md"), "content": format!("# {goal}\n\nWritten by KOY's agent runner (sandbox stub model) for task {id}.\n") } }));
        }
        for f in &named {
            plan.push(json!({ "thought": format!("Write {f}."), "tool": "write_file", "args": { "path": f, "content": stub_file(f, &goal, &named) } }));
        }
    }
    if let Some(c) = run_cmd {
        plan.push(json!({ "thought": "Run the checks.", "tool": "run_command", "args": { "command": c } }));
    }
    let done = if read_only {
        "Read the project".to_string()
    } else if is_file && !prefix.contains('*') {
        format!("Edited {prefix}")
    } else if !named.is_empty() {
        format!("Wrote {}", named.join(", "))
    } else {
        format!("Staged {dir}agent-output/{id}.md")
    };
    // A security audit's agent: the smallest result that holds for its phase (recon proposes one unit on the main file;
    // a hunter covers its units; a critic finds nothing more).
    if let Some(phase) = line(crate::re!(r"(?m)^AUDIT PHASE: ([\w -]+)$")) {
        let main = pick_main();
        let result = match phase.trim() {
            "recon 1c" => json!({ "summary": "The stub model read the main file.", "facts": [], "units": [{
                "surface": format!("{main} input"), "boundary": "input handling", "subsystem": "project", "attack_class": "Injection",
                "canonical_refs": { "surface": format!("{main}#input"), "boundary": format!("{main}#input handling"), "subsystem": ".", "attack_class": "ATTACK-CLASSES.md#Injection" },
                "starting_paths": [main], "ordinary_attack_class_block": "ATTACK-CLASSES.md#Injection", "selected_companion_blocks": [], "excluded_blocks": [], "lowest_trust": true, "protects": "other"
            }] }),
            p if p.starts_with("recon") => json!({ "summary": format!("Stub reconnaissance ({p})."), "facts": [], "units": [] }),
            "hunt" => {
                let agent = line(crate::re!(r"(?m)^You are hunter ([a-z0-9_-]+) in")).unwrap_or_default();
                let ids: Vec<String> = brief.split("ASSIGNED UNITS:\n").nth(1).unwrap_or("").lines().take_while(|l| l.starts_with("- ")).filter_map(|l| l[2..].split(" — ").next().map(str::to_string)).collect();
                json!({ "units": ids.iter().map(|id| json!({ "coverage_id": id, "disposition": "covered", "reviewed_paths": [main], "checks": [{ "agent_id": agent, "reviewed_paths": [main], "invariant": "Input reaches no dangerous sink.", "method": "source", "result": "The stub model found nothing.", "artifact": null }], "candidate_fingerprints": [], "unresolved": [] })).collect::<Vec<_>>(), "candidates": [], "hardening": [], "uncovered": [] })
            }
            _ => json!({ "missing_units": [], "reassign_ids": [], "resolved_prior_leads": [], "stop": true }),
        };
        plan.push(json!({ "thought": "Done.", "tool": "finish", "args": { "summary": format!("Stub audit {phase}"), "result": result } }));
    } else if crate::re!(r"(?m)^ROLE: cybersecurity$").is_match(&brief) {
        let main = pick_main();
        let at = json!([{ "kind": "entrypoint", "file": main, "line": 1, "scope": "file", "description": "The stub model read this file only." }]);
        let record = json!({
            "verdict": "needs_validation", "fingerprint": format!("stub-review-{}", crate::re!(r"[^A-Za-z0-9._-]+").replace_all(&main, "-")),
            "title": "Nothing confirmed from one file", "description": "The sandbox stub model reads one file; it can't trace a boundary through the project.",
            "claimed_root_cause": "No source path was traced.", "trace": at,
            "evidence": [{ "file": main, "line": 1, "description": "The file the stub model read." }],
            "blockers": ["The sandbox stub model doesn't trace the source; a real model does."],
            "validation_plan": { "local": "Run the security review with a real model." },
        });
        plan.push(json!({ "thought": "Done.", "tool": "finish", "args": { "summary": "Reviewed the project's main file", "records": [record] } }));
    } else {
        plan.push(json!({ "thought": "Done.", "tool": "finish", "args": { "summary": verdict(&done) } }));
    }
    let text = plan[step.min(plan.len() - 1)].to_string();
    let n = text.chars().count();
    Completion { text, input_tokens: tokens(brief.chars().count() + last.chars().count()), output_tokens: tokens(n), images_dropped: false }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "sandbox")]
    #[test]
    fn read_only_verify_reads_runs_and_gives_a_verdict() {
        use crate::llm::ChatTurn;
        let b = "TASK_ID: t-1\nGOAL: Check it\nROLE: verify\nFILES YOU MAY WRITE: none (read-only task)\nSHELL COMMANDS ALLOWED: npm test\n\nPROJECT FILES (2):\nREADME.md\nsrc/a.js";
        let turn = |after: Vec<ChatTurn>| -> serde_json::Value {
            let mut messages = vec![ChatTurn::user(b)];
            messages.extend(after);
            serde_json::from_str(&stub_complete("stub", &CompletionInput { json: true, messages, ..Default::default() }).text).unwrap()
        };
        let a = || ChatTurn::assistant("");
        let u = |c: &str| ChatTurn::user(c);
        assert_eq!(turn(vec![])["tool"], "list_files");
        let r = turn(vec![a(), u("")]);
        assert_eq!((r["tool"].as_str(), r["args"]["path"].as_str()), (Some("read_file"), Some("README.md")));
        let r = turn(vec![a(), u(""), a(), u("")]);
        assert_eq!((r["tool"].as_str(), r["args"]["command"].as_str()), (Some("run_command"), Some("npm test")));
        assert!(turn(vec![a(), a(), a(), u("RESULT of run_command:\nexit 0\nok")])["args"]["summary"].as_str().unwrap().starts_with("VERDICT: PASS"));
        assert!(turn(vec![a(), a(), a(), u("RESULT of run_command:\nexit 1\nnot ok")])["args"]["summary"].as_str().unwrap().starts_with("VERDICT: FAIL"));
    }
}
