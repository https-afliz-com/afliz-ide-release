//! The Orchestrator's requirements skill: notice when a request is too vague to build, ask a few short questions, and
//! turn what the user wants into a precise spec the agents' models follow. Deterministic (no model needed).

fn file_re() -> &'static fancy_regex::Regex {
    crate::fre!(r#"(?:^|[\s`'"(])((?:[\w.-]+/)*[\w.-]+\.(?:[cm]?[jt]sx?|py|go|rs|java|kt|swift|rb|php|cs|json|ya?ml|md|css|html|sql|sh))(?=$|[\s`'",;:)])"#)
}
fn files_in(t: &str) -> Vec<String> {
    file_re().captures_iter(t).flatten().map(|c| c[1].to_string()).collect()
}
fn funcs_in(t: &str) -> Vec<(String, String)> {
    crate::re!(r"\b([A-Za-z_$][\w$]*)\(([^()]{0,80})\)").captures_iter(t).map(|c| (c[1].to_string(), c[2].to_string())).collect()
}
fn build_re() -> &'static regex::Regex {
    crate::re!(r"(?i)\b(build|create|make|write|implement|add|develop|scaffold|set up|generate|refactor|rewrite|change|update|fix)\b")
}

pub struct Question {
    pub question: String,
    pub options: Vec<String>,
}
pub struct Clarity {
    pub clear: bool,
    pub missing: Vec<String>,
    pub questions: Vec<Question>,
}

/// Is the request specific enough to hand to an agent? If not, what to ask (at most three questions).
pub fn clarity(text: &str, empty_project: bool) -> Clarity {
    let t = text.trim();
    let clear = Clarity { clear: true, missing: vec![], questions: vec![] };
    if !build_re().is_match(t) || t.starts_with('/') {
        return clear;
    }
    if split_requirements(t).is_some() {
        return clear; // a numbered list is specific enough
    }
    let files = files_in(t).len();
    let funcs = funcs_in(t).len();
    let behaviour = crate::re!(r"(?i)\b(returns?|throws?|prints?|shows?|outputs?|should|must|so that|when|if|validates?|accepts?|rejects?)\b|\b=\b").is_match(t);
    let words = t.split_whitespace().count();
    let mut missing: Vec<String> = vec![];
    let mut questions = vec![];
    if files == 0 && funcs == 0 && words < 25 {
        missing.push("where it goes".into());
    }
    if !behaviour && words < 30 {
        missing.push("what it should do".into());
    }
    if crate::re!(r"(?i)\b(something|stuff|things?|better|nicer|improve|clean ?up|optimi[sz]e|an? app|a website|a tool|a game|it|this|that)\b").is_match(t) && words < 12 && files == 0 {
        missing.push("what exactly".into());
    }
    if missing.iter().any(|m| m == "what exactly" || m == "what it should do") {
        questions.push(Question { question: "What should it do, exactly? (inputs, outputs, an example)".into(), options: vec![] });
    }
    if missing.iter().any(|m| m == "where it goes") {
        questions.push(Question {
            question: if empty_project { "Which language and file layout?".into() } else { "Which files should it go in?".into() },
            options: if empty_project {
                vec!["JavaScript (ESM) with node:test".into(), "TypeScript with vitest".into(), "Python with pytest".into()]
            } else {
                vec!["Pick the right place for me".into(), "A new file in src/".into()]
            },
        });
    }
    if !crate::re!(r"(?i)\btests?\b").is_match(t) && !missing.is_empty() {
        questions.push(Question { question: "Should it come with tests?".into(), options: vec!["Yes, with tests".into(), "No tests needed".into()] });
    }
    questions.truncate(3);
    Clarity { clear: missing.is_empty(), missing, questions }
}

/// Split a request into its parts (sentences, ";"-separated or ":"-introduced lists).
fn parts(t: &str) -> Vec<String> {
    let s = crate::util::squash_ws(t);
    let re = crate::fre!(r"(?<=[.!?])\s+(?=[A-Z\w])|;\s*|:\s+(?=(?:[\w.-]+/)*[\w.-]+\.\w+\b)");
    re.split(&s)
        .flatten()
        .map(|x| crate::re!(r"(?i)^(and|also|then)\s+").replace(x.trim(), "").into_owned())
        .filter(|x| x.chars().count() > 2)
        .collect()
}

/// The spec the agents get: GOAL, DELIVERABLES, FUNCTIONS, BEHAVIOUR / ACCEPTANCE, TESTS, PROJECT RULES and what's out
/// of scope — built from the request (nothing invented). None for requests too short to need one.
pub fn refine_request(text: &str, conventions: &[String]) -> Option<String> {
    let t = crate::util::squash_ws(text.trim());
    if t.chars().count() < 25 || t.starts_with('/') {
        return None;
    }
    let ps = parts(&t);
    let goal = crate::re!(r"[.:]+$").replace(ps.first().map(String::as_str).unwrap_or(&t), "").into_owned();
    let mut files: Vec<String> = vec![];
    for f in files_in(&t) {
        if !files.contains(&f) {
            files.push(f);
        }
    }
    // A file is a deliverable when a part of the request is about it (it leads the part, or is created / added).
    let leads = |x: &str, f: &str| match x.find(f) {
        Some(i) => x[..i].chars().count() <= 12 || crate::re!(r"(?i)\b(create|add|write|new|in|to)\s+\S*$").is_match(&x[..i]),
        None => false,
    };
    let owned: Vec<&String> = files.iter().filter(|f| ps.iter().any(|x| leads(x, f))).collect();
    let deliverables: Vec<String> = owned
        .iter()
        .map(|f| {
            let p = ps.iter().find(|x| leads(x, f) && x.replacen(f.as_str(), "", 1).trim().chars().count() > 3);
            let what = p.map(|x| crate::re!(r"^[\s,:—-]+|[\s,.]+$").replace_all(&x.replacen(f.as_str(), "", 1), "").into_owned()).unwrap_or_default();
            format!("- {f}{}", if what.is_empty() { String::new() } else { format!(" — {what}") })
        })
        .collect();
    let mut funcs: Vec<String> = vec![];
    for (n, a) in funcs_in(&t) {
        let f = format!("{n}({})", a.trim());
        if !crate::re!(r"^(if|for|while|e\.g|i\.e)\(").is_match(&f) && !funcs.contains(&f) {
            funcs.push(f);
        }
    }
    let tests: Vec<&String> = ps.iter().filter(|x| crate::re!(r"(?i)\btests?\b|\bcover(s|ing)?\b|\bspec\b").is_match(x)).collect();
    let behaviour: Vec<&String> = ps
        .iter()
        .filter(|x| !tests.contains(x))
        .filter(|x| crate::re!(r"(?i)\b(returns?|throws?|prints?|shows?|outputs?|should|must|so that|validates?|rejects?|supports?|handles?|rounded|sorted|saves?|saved|stored|persist(s|ed)?|loads?)\b|\b=\b").is_match(x) && !files.iter().any(|f| *x == f))
        .collect();
    let rules: Vec<&String> = conventions.iter().filter(|c| crate::re!(r"^(Modules|Tests|Run the tests|No dependencies|Dependencies)").is_match(c)).collect();
    let mut out = vec!["REFINED SPEC (the Orchestrator's reading of the request — build exactly this):".to_string(), format!("GOAL: {goal}")];
    if !deliverables.is_empty() {
        out.push("DELIVERABLES (create or change every one):".into());
        out.extend(deliverables);
    }
    if !funcs.is_empty() {
        out.push("FUNCTIONS (exact names and parameters):".into());
        out.extend(funcs.iter().map(|f| format!("- {f}")));
    }
    if !behaviour.is_empty() {
        out.push("BEHAVIOUR / ACCEPTANCE (each must be true when done):".into());
        out.extend(behaviour.iter().map(|b| format!("- {}", crate::re!(r"[.]+$").replace(b, ""))));
    }
    out.push("TESTS:".into());
    if tests.is_empty() {
        out.push("- Add tests that import the new code and check the behaviour above, then run them".into());
    } else {
        out.extend(tests.iter().map(|x| format!("- {}", crate::re!(r"[.]+$").replace(x, ""))));
    }
    if !rules.is_empty() {
        out.push("PROJECT RULES:".into());
        out.extend(rules.iter().map(|r| format!("- {r}")));
    }
    out.push("OUT OF SCOPE: anything not listed above — no extra features, no refactors of unrelated code.".into());
    Some(out.join("\n"))
}

/// The Orchestrator's instructions for this skill (part of its system prompt).
pub const REQUIREMENTS_SKILL: &str = "REQUIREMENTS SKILL — before handing work to an agent:
1. If the request is too vague to build (no clear behaviour, no idea where it goes, several possible meanings), ask first:
   up to 3 short questions, one per line: [[ask <question> | <quick answer 1> | <quick answer 2>]] (quick answers are optional).
   Do not assign anything in the same reply.
2. When it is clear, write each [[assign]] goal as a precise instruction a small model can follow: the exact files, function
   names with parameters, the behaviour and edge cases, and the tests to add — in the user's own terms, nothing invented.
3. Keep the user's file names, function names and numbers exactly as written. KOY also gives every agent your refined spec
   and the user's full message.
4. Numbered requirements (1, 2, 3 …): one [[assign]] per requirement — small tasks finish faster and are easier to check.
   Put them in the order that gives the best result, not necessarily the user's: foundations first (setup, data model,
   shared code), then core logic, the interface (UI / CLI), tests, docs and release; anything that uses what another
   requirement creates goes after it. Say the order you chose and why in one line. KOY runs them one after another.

PLANNING SKILL — you are also the planner (there is no separate Plan agent):
1. For work with more than one step, first write a short numbered plan (what, which files, which agent, how it is checked),
   then one [[assign]] per step in that order. Every agent receives your plan with its goal.
2. The usual order: explore (understand the code, update the PRD and TRD) → implement (code + tests) → quality (test cases
   for the requirements, review, performance) → aiops (pull request, CI/CD). Skip steps that add nothing; a failing check or
   an error goes to troubleshoot.
3. A one-file change the user can review at once: [[change <path> <what to change>]] instead of [[assign]].";

pub struct Requirements {
    pub preamble: String,
    pub items: Vec<String>,
}

/// Numbered requirements ("1. … 2. … 3. …", on separate lines or inline) → one item each, plus the text before the list.
/// None unless there are at least two.
pub fn split_requirements(text: &str) -> Option<Requirements> {
    let t = text.trim();
    // Markers 1., 2., 3. … in order (numbers must count up from 1, so "v2." inside a sentence doesn't split it).
    let mut marks: Vec<(usize, usize)> = vec![];
    let mut want = 1;
    for c in crate::re!(r"(^|[\s:;,])(\d{1,2})[.)]\s+").captures_iter(t) {
        if c[2].parse::<i32>().ok() != Some(want) {
            continue;
        }
        let m = c.get(0).unwrap();
        let lead = c.get(1).unwrap().len();
        marks.push((m.start() + lead, m.len() - lead));
        want += 1;
    }
    if marks.len() < 2 {
        return None;
    }
    let items: Vec<String> = marks
        .iter()
        .enumerate()
        .map(|(i, (at, len))| {
            let end = marks.get(i + 1).map(|m| m.0).unwrap_or(t.len());
            crate::re!(r"[\s;,]+$").replace(t[at + len..end].trim(), "").into_owned()
        })
        .filter(|x| x.chars().count() >= 3)
        .collect();
    if items.len() < 2 {
        return None;
    }
    Some(Requirements { preamble: crate::re!(r"[:\s]+$").replace(t[..marks[0].0].trim(), "").into_owned(), items })
}

const STAGES: &[(&str, &str)] = &[
    ("setup", r"(?i)\b(set ?up|install|config(ure|uration)?|scaffold|init(iali[sz]e)?|environment|dependenc(y|ies)|package\.json|tsconfig|move|rename|migrat(e|ion)|upgrade)\b"),
    ("data model", r"(?i)\b(schema|model|types?|interfaces?|database|table|entity|data structure|store|storage|state)\b"),
    ("core logic", r"(?i)\b(function|logic|algorithm|parser|lexer|engine|library|service|api|endpoint|backend|server|handler|retry|validation|module)\b"),
    ("interface", r"(?i)\b(ui|frontend|page|screen|view|button|layout|dialog|form|cli|command|menu|chat|panel)\b"),
    ("tests", r"(?i)\b(tests?|e2e|coverage|verify|check|spec)\b"),
    ("docs", r"(?i)\b(docs?|documentation|readme|guide|guideline|changelog|notes?)\b"),
    ("release", r"(?i)\b(deploy(ment)?|release|publish|ship|ci|pipeline|tag|version)\b"),
];
fn stage_of(t: &str) -> usize {
    STAGES.iter().position(|(_, re)| regex::Regex::new(re).unwrap().is_match(t)).unwrap_or(2)
}
/// Names a requirement creates ("add src/x.ts", "create a TodoStore class") — what others may use.
fn creates(t: &str) -> Vec<String> {
    crate::re!(r"(?i)\b(?:add|create|build|write|implement|introduce|define|make)\s+(?:an?\s+|the\s+|new\s+)?([\w./-]+(?:\(\))?)")
        .captures_iter(t)
        .map(|c| c[1].to_lowercase().trim_end_matches("()").to_string())
        .filter(|w| w.chars().count() > 2 && !crate::re!(r"^(a|an|the|new|it|tests?|support)$").is_match(w))
        .collect()
}

pub struct Ordered {
    pub order: Vec<usize>,
    pub items: Vec<String>,
    pub changed: bool,
    pub why: Vec<String>,
}

/// The Orchestrator's ordering skill: foundations first, then core logic, the interface, tests, docs and release — and
/// anything that uses what another requirement creates goes after it. Stable: equal items keep the user's order.
pub fn order_requirements(items: &[String]) -> Ordered {
    let stage: Vec<usize> = items.iter().map(|i| stage_of(i)).collect();
    let mut idx: Vec<usize> = (0..items.len()).collect();
    idx.sort_by(|a, b| stage[*a].cmp(&stage[*b]).then(a.cmp(b)));
    let made: Vec<Vec<String>> = items.iter().map(|i| creates(i)).collect();
    for _ in 0..items.len() {
        let mut moved = false;
        let mut p = 0;
        while p < idx.len() {
            let mut q = p + 1;
            while q < idx.len() {
                let (a, b) = (idx[p], idx[q]);
                let al = items[a].to_lowercase();
                let bl = items[b].to_lowercase();
                if made[b].iter().any(|n| al.contains(n)) && !made[a].iter().any(|n| bl.contains(n)) {
                    let v = idx.remove(q);
                    idx.insert(p, v);
                    moved = true;
                }
                q += 1;
            }
            p += 1;
        }
        if !moved {
            break;
        }
    }
    let changed = idx.iter().enumerate().any(|(i, v)| *v != i);
    let why = if changed {
        idx.iter()
            .enumerate()
            .filter(|(pos, v)| **v != *pos)
            .map(|(pos, v)| {
                let others = made[*v].iter().any(|n| idx[pos + 1..].iter().any(|o| items[*o].to_lowercase().contains(n)));
                format!("{}. → step {} ({}{})", v + 1, pos + 1, STAGES.get(stage[*v]).map(|s| s.0).unwrap_or("work"), if others { ", others build on it" } else { "" })
            })
            .collect()
    } else {
        vec![]
    };
    Ordered { items: idx.iter().map(|i| items[*i].clone()).collect(), order: idx, changed, why }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn splits_numbered() {
        let r = split_requirements("In src/api.ts: 1. add a parser 2. add tests for it 3. update the README").unwrap();
        assert_eq!(r.preamble, "In src/api.ts");
        assert_eq!(r.items, vec!["add a parser", "add tests for it", "update the README"]);
        assert!(split_requirements("version 2. is out").is_none());
    }
    #[test]
    fn orders_foundations_first() {
        let items: Vec<String> = ["write the README", "add a TodoStore class", "set up package.json"].iter().map(|s| s.to_string()).collect();
        let o = order_requirements(&items);
        assert_eq!(o.items[0], "set up package.json");
        assert!(o.changed);
    }
    #[test]
    fn judges_clarity() {
        assert!(!clarity("build an app", false).clear);
        assert!(clarity("Add multiply(a, b) to src/math.js that returns a*b", false).clear);
    }
    const COMPLEX: &str = "Build an expression engine: src/lexer.js tokenizes numbers (with decimals), identifiers, + - * / ^ and parentheses; src/parser.js is a recursive-descent parser with correct precedence, right-associative ^ and unary minus; src/evaluate.js exports evaluate(expression, variables) supporting variables and the functions min, max and sqrt, throwing a SyntaxError that includes the position for bad input and an Error on division by zero; src/cli.js prints evaluate(process.argv[2]). Add test/evaluate.test.js with node:test covering precedence (2+3*4=14), associativity (2^3^2=512), unary minus (-2^2=-4), variables, functions and both errors.";
    #[test]
    fn asks_only_when_too_vague() {
        let v = clarity("make an app", false);
        assert!(!v.clear);
        assert!(!v.questions.is_empty() && v.questions.len() <= 3);
        assert!(clarity("build a todo app", true).questions.iter().any(|q| q.options.iter().any(|o| o == "JavaScript (ESM) with node:test")));
        assert!(clarity("Add a multiply(a, b) function to src/math.js that returns a * b, with tests", false).clear);
        assert!(clarity(COMPLEX, false).clear);
        assert!(clarity("what does this project do?", false).clear);
        assert!(clarity("/git status", false).clear);
        assert!(clarity("1. add a button 2. make it blue", false).clear);
    }
    #[test]
    fn refines_into_a_precise_spec() {
        let rules: Vec<String> = ["Modules: ESM (\"type\": \"module\") — use import / export", "Tests: node:test", "Run the tests with: npm test", "Node.js project \"x\""].iter().map(|s| s.to_string()).collect();
        let spec = refine_request(COMPLEX, &rules).unwrap();
        assert!(spec.starts_with("REFINED SPEC"));
        assert!(spec.contains("GOAL: Build an expression engine"));
        for f in ["src/lexer.js", "src/parser.js", "src/evaluate.js", "src/cli.js", "test/evaluate.test.js"] {
            assert!(spec.lines().any(|l| l.starts_with(&format!("- {f}"))), "{f}");
        }
        assert!(spec.contains("- src/lexer.js — tokenizes numbers (with decimals)"));
        assert!(spec.contains("- evaluate(expression, variables)"));
        assert!(regex::Regex::new(r"BEHAVIOUR[\s\S]*2\+3\*4=14").unwrap().is_match(&spec));
        assert!(spec.contains("PROJECT RULES:\n- Modules: ESM"));
        assert!(!spec.contains("Node.js project \"x\""));
        assert!(spec.contains("OUT OF SCOPE"));
        assert!(refine_request("fix it", &[]).is_none());
    }
    #[test]
    fn splits_lines_or_inline() {
        let r = split_requirements("1. Retry failed tasks\n2. Split requirements\n3. Close fixed issues").unwrap();
        assert_eq!((r.preamble.as_str(), r.items), ("", vec!["Retry failed tasks".to_string(), "Split requirements".into(), "Close fixed issues".into()]));
        let r = split_requirements("In src/api.ts: 1) add validation 2) return 400 on bad input").unwrap();
        assert_eq!((r.preamble.as_str(), r.items), ("In src/api.ts", vec!["add validation".to_string(), "return 400 on bad input".into()]));
        assert!(split_requirements("Upgrade to v2. Then run it 2.5 times").is_none());
    }
    #[test]
    fn orders_for_the_best_result() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let o = order_requirements(&s(&["add tests for the TodoStore", "add a CLI that uses TodoStore", "create a TodoStore class in src/store.js", "update the README"]));
        assert_eq!(o.order, vec![2, 1, 0, 3]);
        assert!(o.changed);
        assert_eq!(o.why[0], "3. → step 1 (data model, others build on it)");
        assert!(!order_requirements(&s(&["Apply retry when a task fails", "Break requirements into smaller tasks", "Close fixed issues after CI passes"])).changed);
        assert_eq!(order_requirements(&s(&["add the deployment guideline", "publish the release", "set up the SDK package"])).items, s(&["set up the SDK package", "add the deployment guideline", "publish the release"]));
    }
}
