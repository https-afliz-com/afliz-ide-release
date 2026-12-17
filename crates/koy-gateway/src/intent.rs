//! Free-form text → a task spec, and plain-language chat → a command (deterministic, so a small model can't trigger
//! actions by hallucination).

use serde_json::Value;

#[derive(Debug, Clone)]
pub struct TaskSpec {
    pub goal: String,
    pub acceptance_criteria: Option<String>,
    pub scope_paths: Vec<String>,
    pub role: String,
    pub profile: String,
    pub approval_policy: String,
}

const ROLES: &[&str] = &["explore", "implement", "troubleshoot", "quality", "aiops", "plan", "verify", "review", "planner", "coder", "tester", "security"];
/// Where a task may also write besides the files it names (an "add a function to src/math.js" task also needs its test).
pub const DEFAULT_SCOPE: &[&str] = &["src/**", "lib/**", "bin/**", "public/**", "migrations/**", "db/**", "test/**", "tests/**", "package.json", ".gitignore", "README.md"];
/// "Node.js", "express.js": the name of a framework, not a file in the project.
pub fn is_framework_name(p: &str) -> bool {
    crate::re!(r"(?i)^(?:node|next|nuxt|vue|react|express|three|chart|d3|socket\.io|angular|ember|backbone|moment|alpine|p5|tensorflow)\.js$").is_match(p)
}
pub fn widen_scope(named: &[String]) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for p in named.iter().cloned().chain(DEFAULT_SCOPE.iter().map(|s| s.to_string())) {
        if !out.contains(&p) {
            out.push(p);
        }
    }
    out
}

/// A task's scope when none is given: the files its goal names, plus code and tests (writing the unit tests is part of
/// building something — the same scope a task from chat gets).
pub fn scope_for_goal(goal: &str) -> Vec<String> {
    widen_scope(&paths_in(goal))
}

fn paths_in(text: &str) -> Vec<String> {
    let re = crate::fre!(r#"(?:^|[\s`'"(])((?:[\w.-]+/)+[\w.*-]+(?:\.\w+)?|[\w-]+\.(?:ts|tsx|js|jsx|mjs|py|go|rs|java|kt|md|json|ya?ml|css|html|sql|sh))(?=$|[\s`'",;:)])"#);
    let mut out: Vec<String> = vec![];
    for c in re.captures_iter(text).flatten() {
        let p = c[1].trim_end_matches('.').to_string(); // the full stop that ends a sentence
        if !p.is_empty() && !is_framework_name(&p) && !p.starts_with("http:") && !p.starts_with("https:") && !out.contains(&p) {
            out.push(p);
        }
    }
    out
}

/// Deterministic extraction — always available, and the fallback when no model answers.
pub fn parse_task_description(text: &str) -> TaskSpec {
    let mut goal = crate::util::squash_ws(text.trim());
    let mut acceptance = None;
    if let Some(c) = crate::re!(r"(?i)\s*(?:[,;.]\s*)?(?:acceptance(?: criteria)?\s*:|done when|so that|it should|must)\s+(.+)$").captures(&goal) {
        let m = c.get(0).unwrap();
        if goal[..m.start()].chars().count() > 8 {
            acceptance = Some(crate::re!(r"[.\s]+$").replace(&c[1], "").into_owned());
            goal = goal[..m.start()].trim().to_string();
        }
    }
    let paths = paths_in(text);
    let scope_paths = widen_scope(&paths);
    let l = text.to_lowercase();
    // Building or changing code (with its tests) is Implement's job; a request that is only about tests is Quality's.
    let builds = crate::re!(r"\b(add|write|implement|build|create|make|generate|scaffold|refactor|change|update|fix)\b").is_match(&l);
    let role = if crate::re!(r"\b(pull request|\bpr\b|deploy|deployment|pipeline|ci/cd|ci|release notes?|monitoring|rollout|config|configuration|configure|setup|environment variables?)\b").is_match(&l) && !builds {
        "aiops"
    } else if reports_bug(&l) {
        "troubleshoot"
    } else if crate::re!(r"\bunit tests?\b").is_match(&l) {
        "implement"
    } else if crate::re!(r"\b(system|integration|end[- ]to[- ]end|e2e|acceptance) tests?\b").is_match(&l) {
        "quality"
    } else if (crate::re!(r"\b(test|tests|coverage|spec|review|audit|security|vulnerab|performance|slow|benchmark)\b").is_match(&l) && !builds) || crate::re!(r"^\s*(please\s+)?(write|add|create) (more )?(tests?|test cases)\b").is_match(&l) {
        "quality"
    } else if crate::re!(r"\b(requirements?|plan|break down|breakdown|design doc|roadmap|find|where is|explore|research|look for)\b").is_match(&l)
        && !crate::re!(r"\b(add|fix|change|implement|build|update|write)\b").is_match(&l)
        && !paths.iter().any(|p| !crate::re!(r"(?i)requirements\.md$").is_match(p))
    {
        "explore"
    } else {
        "implement"
    };
    // How to run it, not what the code is: "a private array" or "fast lookup" describe the code.
    let profile = if crate::re!(r"\b(privately|offline|on[- ]device|locally|local (model|llm)s?|keep (it|this|the code|everything) (private|local)|(don'?t|do not|never) send (it |this |the code )?(to the cloud|anywhere|out)|no cloud)\b").is_match(&l) {
        "private-local"
    } else if crate::re!(r"\b(asap|quickly|as (soon|fast) as possible|quick fix|fast model)\b").is_match(&l) {
        "fast"
    } else {
        "auto"
    };
    let approval = if crate::re!(r"\b(approve every|review every|each change)\b").is_match(&l) {
        "every-change"
    } else if crate::re!(r"\b(final review only|just do it|no approvals?)\b").is_match(&l) {
        "final-only"
    } else {
        "on-risk"
    };
    let g = crate::re!(r"[.\s]+$").replace(&goal, "").into_owned();
    TaskSpec {
        goal: if g.is_empty() { text.trim().to_string() } else { g },
        acceptance_criteria: acceptance,
        scope_paths,
        role: role.into(),
        profile: profile.into(),
        approval_policy: approval.into(),
    }
}

/// Something behaves wrongly now and should be fixed: "fix the failing test", "a user reported: …",
/// "greet('') returns "Hello, !" — it should return "Hello, there!"", "the export is broken".
pub fn reports_bug(text: &str) -> bool {
    let l = text.to_lowercase();
    (crate::re!(r"\b(error|bug|broken|failing|fails|crash|exception|troubleshoot)\b").is_match(&l) && crate::re!(r"\b(fix|why|debug|solve|repair)\b").is_match(&l))
        || crate::re!(r"\b(users?|customers?|someone|testers?|qa|they)\s+(?:has\s+|have\s+)?reported\b|\breported (?:a\s+)?(?:bug|issue|problem)\b").is_match(&l)
        || crate::re!(r"\b(returns?|prints?|shows?|outputs?|gives?|displays?)\b.{1,80}?(?:[—–;,]|\bbut\b)\s*(?:it\s+|this\s+|that\s+)?should\s+(?:return|print|show|output|give|display)\b").is_match(&l)
        || crate::re!(r"\b(?:does ?n[o']t|is ?n[o']t|is not|not) work(?:ing)?\b|\bis broken\b|\bcrash(?:es|ed)\b").is_match(&l)
}

/// A plan step whose goal is fixing a bug, an error or a failing check. Stricter than `reports_bug`: a model's long
/// goal mentions "the greet fix" or "report any failure to troubleshoot" in passing.
pub fn fixes_bug(goal: &str) -> bool {
    starts_fix(goal)
        || crate::re!(r"(?i)\b(fix|repair|solve|debug)\s+(?:the\s+|a\s+|this\s+)?(?:reported\s+)?(bug|crash|error|failure|failing|regression|issue)").is_match(goal)
        || crate::re!(r"(?i)\breported (?:a\s+)?(?:bug|issue|problem)\b|\b(users?|customers?|someone)\s+(?:has\s+|have\s+)?reported\b").is_match(goal)
        || crate::re!(r"(?i)\b(returns?|prints?|shows?|outputs?|gives?|displays?)\b.{1,80}?(?:[—–;,]|\bbut\b)\s*(?:it\s+|this\s+|that\s+)?should\s+(?:return|print|show|output|give|display)\b").is_match(goal)
}

fn starts_fix(goal: &str) -> bool {
    crate::re!(r"(?i)^\s*(fix|debug|repair|resolve)\b").is_match(goal)
}

const BUILDERS: &[&str] = &["implement", "frontend", "backend", "database"];

/// Corrects who does what in the Orchestrator's plan (docs/AGENTS.md), whatever the model wrote: a bug fix goes to
/// troubleshoot, unit tests to the implement family, quality after the code it tests, aiops last, and a bug the user
/// reported that no step covers gets a troubleshoot step. `request` is the user's message ("" to add nothing).
pub fn correct_plan(steps: Vec<(String, String)>, request: &str, has: impl Fn(&str) -> bool) -> Vec<(String, String)> {
    let builds = |k: &str| BUILDERS.contains(&k);
    let mut out: Vec<(String, String)> = vec![];
    for (i, (k, g)) in steps.iter().enumerate() {
        // Quality may mention the fixes it checks; it hands a step over only when the step is the fix.
        let k = if has("troubleshoot") && ((builds(k) && fixes_bug(g)) || (k == "quality" && starts_fix(g))) {
            "troubleshoot".to_string()
        } else if k == "quality" && crate::re!(r"(?i)\bunit tests?\b").is_match(g) && !crate::re!(r"(?i)\b(system|integration|end[- ]to[- ]end|e2e|acceptance) tests?\b").is_match(g) {
            // The builder before it (or after it, or Implement) writes them.
            steps[..i].iter().rev().chain(steps[i + 1..].iter()).map(|x| x.0.clone()).find(|x| builds(x)).unwrap_or_else(|| if has("implement") { "implement".into() } else { k.clone() })
        } else {
            k.clone()
        };
        out.push((k, g.clone()));
    }
    if !request.is_empty() && has("troubleshoot") && !out.iter().any(|s| s.0 == "troubleshoot") {
        if let Some(line) = request.lines().map(str::trim).find(|l| reports_bug(l)) {
            let line = crate::re!(r"(?i)^(?:\d+[.)]\s*|[-*]\s*)?(?:also,?\s*)?").replace(line, "");
            let at = out.iter().rposition(|s| s.0 != "aiops" && s.0 != "cybersecurity").map(|i| i + 1).unwrap_or(0);
            out.insert(at, ("troubleshoot".into(), format!("Fix the reported bug: {}", line.trim()).replace("||", "|")));
        }
    }
    // Quality after the last code step; aiops last.
    if let Some(last) = out.iter().rposition(|s| builds(&s.0)) {
        let early: Vec<_> = (0..last).filter(|i| out[*i].0 == "quality").collect();
        if !early.is_empty() {
            let moved: Vec<_> = early.iter().rev().map(|i| out.remove(*i)).collect();
            let at = out.iter().rposition(|s| builds(&s.0)).unwrap() + 1;
            for s in moved {
                out.insert(at, s);
            }
        }
    }
    let (ship, mut rest): (Vec<_>, Vec<_>) = out.into_iter().partition(|s| s.0 == "aiops");
    rest.extend(ship);
    rest
}

/// Accept a model's JSON spec only if every field is valid; anything off falls back to the parser's value.
pub fn merge_spec(base: TaskSpec, raw: &Value) -> TaskSpec {
    let Some(r) = raw.as_object() else { return base };
    let s = |k: &str| r.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    let scope: Vec<String> = r
        .get("scopePaths")
        .and_then(Value::as_array)
        .map(|a| a.iter().map(crate::util::js_str).map(|x| x.trim().to_string()).filter(|x| !x.is_empty() && !x.starts_with('/') && !x.contains("..")).collect())
        .unwrap_or_default();
    let role = r.get("role").map(crate::util::js_str).filter(|x| ROLES.contains(&x.as_str()));
    let profile = r.get("profile").and_then(Value::as_str).filter(|p| crate::types::PROFILE_KEYS.contains(p)).map(str::to_string);
    let approval = r.get("approvalPolicy").and_then(Value::as_str).filter(|p| crate::types::APPROVAL_POLICIES.contains(p)).map(str::to_string);
    TaskSpec {
        goal: s("goal").map(|g| crate::util::take(&g, 500).to_string()).unwrap_or(base.goal),
        acceptance_criteria: s("acceptanceCriteria").map(|g| crate::util::take(&g, 500).to_string()).or(base.acceptance_criteria),
        scope_paths: if scope.is_empty() { base.scope_paths } else { widen_scope(&scope.into_iter().take(8).collect::<Vec<_>>()) },
        role: role.unwrap_or(base.role),
        profile: profile.unwrap_or(base.profile),
        approval_policy: approval.unwrap_or(base.approval_policy),
    }
}

pub const TASK_SPEC_PROMPT: &str = "Turn the user's request into a KOY task spec. Reply with ONE JSON object only:
{\"goal\": \"<imperative one-line goal>\", \"acceptanceCriteria\": \"<how to tell it is done, or empty>\",
 \"scopePaths\": [\"<repo-relative globs the task may change, e.g. src/**>\"], \"role\": \"implement|verify|plan|review|explore\",
 \"profile\": \"auto|fast|balanced|private-local|review-only\", \"approvalPolicy\": \"every-change|on-risk|final-only\"}
Use \"auto\" profile and \"on-risk\" approval unless the request says otherwise.";

/// What a plain chat message is asking KOY to do, if anything.
#[derive(Debug, Clone)]
pub struct Intent {
    pub command: String,
    pub safe: bool,
    pub label: String,
}

/// Commands that only read: run straight away when a plain message asks for them. Everything else is suggested.
pub fn safe_command(c: &str) -> bool {
    // `/git ship` without --go only shows what it would do.
    crate::re!(r"^/(git (status|branch)|task list|mail (status|inbox|read \d+)|llmprovider status|policy status|plugin list)\b").is_match(c) || (crate::re!(r"^/git ship\b").is_match(c) && !crate::re!(r"\s--go\b").is_match(c))
}

/// Plain-language → command, for clear requests only. None for ordinary questions, which go to the model.
pub fn detect_intent(text: &str) -> Option<Intent> {
    let t = text.trim();
    let l = crate::re!(r"[?!.]+$").replace(&t.to_lowercase(), "").into_owned();
    let hit = |command: String, label: String| Some(Intent { safe: safe_command(&command), command, label });
    if let Some(c) = crate::re!(r"(?i)^(?:please\s+)?(?:create|add|make|open|log|start)\s+(?:a\s+|an\s+)?(?:new\s+)?task\s*(?:to|for|that|:)?\s+(.{4,})$").captures(t) {
        return hit(format!("/task {}", c[1].trim()), "Create this task".into());
    }
    if crate::re!(r"^(?:what(?:'s| is)|show(?: me)?|check)\s+(?:the\s+)?(?:git\s+)?status$|^git status$").is_match(&l) {
        return hit("/git status".into(), "Git status".into());
    }
    if crate::re!(r"^(?:which|what|show(?: me)?|list)\s+(?:the\s+)?branch(?:es)?(?:\s+am i on)?$|^(?:what|which) branch am i on$").is_match(&l) {
        return hit("/git branch".into(), "Branches".into());
    }
    if let Some(c) = crate::re!(r"(?i)^(?:switch|checkout|change)\s+(?:to\s+)?(?:the\s+)?(?:branch\s+)?([\w./-]+)(?:\s+branch)?$").captures(t) {
        return hit(format!("/git checkout {}", &c[1]), format!("Switch to {}", &c[1]));
    }
    // Commit, push and pull requests: the command shows what it would do, with a button to do it.
    let said = crate::re!(r"[?!.]+$").replace(t, "").into_owned();
    if let Some(c) = crate::re!(r"(?i)^(?:(?:please|pls|can you|could you)\s+)?(?:(commit)(?:\s+(?:this|it|that|everything|my changes|the changes|all changes|all))?\s*,?\s*(?:and|then|&|và)?\s*(?:then\s+)?)?(?:push(?:\s+(?:this|it))?\s*,?\s*(?:and|then|&|và)\s*)?(?:create|open|make|raise|submit|send|tạo|mở)\s+(?:me\s+)?(?:(?:a|an|the|new|một)\s+)*(?:pr|pull request)(?:\s+(?:to|into|against|for|on|vào|lên)\s+([\w./-]+))?$").captures(&said) {
        let base = c.get(2).map(|m| m.as_str()).filter(|b| !["this", "it", "these", "me", "review"].contains(&b.to_lowercase().as_str()));
        let command = format!("/git ship{}{}", if c.get(1).is_some() { " --commit" } else { "" }, base.map(|b| format!(" {b}")).unwrap_or_default());
        return hit(command, "Open a pull request".into());
    }
    if crate::re!(r"(?i)^(?:(?:please|pls)\s+)?commit(?:\s+(?:this|it|that|everything|my changes|the changes|all changes|all))?\s*,?\s*(?:and|then|&|và)\s*push(?:\s+(?:this|it|to github|to origin))*$").is_match(&said) {
        return hit("/git ship --commit --push".into(), "Commit and push".into());
    }
    if crate::re!(r"(?i)^(?:(?:please|pls)\s+)?push(?:\s+(?:this|it|my changes|the changes|the branch|to github|to origin))*$").is_match(&said) {
        return hit("/git ship --push".into(), "Push".into());
    }
    if let Some(c) = crate::re!(r#"(?i)^commit(?:\s+(?:my\s+|all\s+)?changes)?(?:\s+(?:with\s+message|saying|as)\s+["“]?(.+?)["”]?)?$"#).captures(t) {
        return hit(format!("/git ship --commit --no-pr{}", c.get(1).map(|m| format!(" --message {}", m.as_str())).unwrap_or_default()), "Commit".into());
    }
    if crate::re!(r"^(?:show|list|what are)\s+(?:my\s+|the\s+)?tasks$|^tasks$").is_match(&l) {
        return hit("/task list".into(), "List tasks".into());
    }
    if crate::re!(r"^(?:check|show|read|open|what'?s in)\s+(?:my\s+)?(?:inbox|mail|email|emails)$").is_match(&l) {
        return hit("/mail inbox".into(), "Inbox".into());
    }
    if let Some(c) = crate::re!(r"(?i)^(?:read|open)\s+(?:email|mail|message)\s+(?:#|number\s+)?(\d+)$").captures(t) {
        return hit(format!("/mail read {}", &c[1]), format!("Read message {}", &c[1]));
    }
    if let Some(c) = crate::re!(r"(?i)^(?:send|email|mail)\s+(?:an?\s+)?(?:email\s+)?to\s+(\S+@\S+)\s+(?:about|subject|re:?)\s+(.+?)(?:\s*[:,-]\s+|\s+saying\s+)(.+)$").captures(t) {
        return hit(format!("/mail send {} | {} | {}", &c[1], &c[2], &c[3]), "Prepare email".into());
    }
    if let Some(c) = crate::re!(r#"(?i)^run\s+[`'"]?([^`'"]+?)[`'"]?(?:\s+in the (?:task|worktree))?$"#).captures(t) {
        return hit(format!("/run {}", &c[1]), format!("Run {}", &c[1]));
    }
    if crate::re!(r"^(?:which|what)\s+(?:llm\s+|model\s+)?providers?|^provider status$").is_match(&l) {
        return hit("/llmprovider status".into(), "Providers".into());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scopes_from_a_real_plan_goal() {
        // The goal of a real backend step: a framework isn't a file, and a sentence's full stop isn't part of a path.
        let s = scope_for_goal("Create a Node.js + Express app with src/server.js. Move the CSS to public/styles.css. Do not change docs/mockups/index.html.");
        for bad in ["Node.js", "src/server.js.", "public/styles.css.", "docs/mockups/index.html."] {
            assert!(!s.iter().any(|p| p == bad), "{bad} in {s:?}");
        }
        for good in ["src/server.js", "public/styles.css", "docs/mockups/index.html"] {
            assert!(s.iter().any(|p| p == good), "{good} not in {s:?}");
        }
        // What a web app's steps need to write, wherever the goal didn't name it (t-14, t-16, t-25 were refused these).
        for f in ["public/app.js", "migrations/0001_init.up.sql", "db/schema.sql", ".gitignore"] {
            assert!(crate::runner::in_scope(f, &s), "{f} refused by {s:?}");
        }
        for f in [".env", "secrets/key.pem", ".github/workflows/ci.yml"] {
            assert!(!crate::runner::in_scope(f, &s), "{f} allowed by {s:?}");
        }
    }
    #[test]
    fn parses_descriptions() {
        let s = parse_task_description("Add a multiply() function to src/math.js so that it returns a*b");
        assert_eq!(s.goal, "Add a multiply() function to src/math.js");
        assert_eq!(s.acceptance_criteria.as_deref(), Some("it returns a*b"));
        assert_eq!(s.role, "implement");
        assert_eq!(s.scope_paths[0], "src/math.js");
        assert_eq!(parse_task_description("Write system tests for the CLI").role, "quality");
        assert_eq!(parse_task_description("Do it locally please, add x").profile, "private-local");
    }
    #[test]
    fn commit_push_and_pull_request_requests_become_a_preview() {
        let cmd = |t: &str| detect_intent(t).map(|i| (i.command, i.safe));
        for (said, want) in [
            ("commit", "/git ship --commit --no-pr"),
            ("commit my changes", "/git ship --commit --no-pr"),
            ("commit with message fix the login", "/git ship --commit --no-pr --message fix the login"),
            ("push", "/git ship --push"),
            ("Push this to GitHub.", "/git ship --push"),
            ("commit and push", "/git ship --commit --push"),
            ("create a PR", "/git ship"),
            ("Please open a pull request.", "/git ship"),
            ("can you make a new PR for this?", "/git ship"),
            ("raise a pull request to develop", "/git ship develop"),
            ("commit and open a PR", "/git ship --commit"),
            ("commit this, then create a pull request into release/v2", "/git ship --commit release/v2"),
            ("tạo PR", "/git ship"),
            ("commit và tạo pull request", "/git ship --commit"),
        ] {
            // Only a preview: running it changes nothing, so it runs at once.
            assert_eq!(cmd(said), Some((want.to_string(), true)), "{said}");
        }
        for not_git in ["what is a pull request?", "write the text for a pull request", "fix the bug in the commit parser", "push notifications don't work"] {
            assert_eq!(cmd(not_git), None, "{not_git}");
        }
    }
    #[test]
    fn detects_intents() {
        assert_eq!(detect_intent("what's the git status?").unwrap().command, "/git status");
        assert!(detect_intent("what's the git status?").unwrap().safe);
        assert_eq!(detect_intent("run the tests").unwrap().command, "/run the tests");
        assert!(detect_intent("how does the parser work?").is_none());
    }
    #[test]
    fn who_writes_which_tests() {
        assert_eq!(parse_task_description("add unit tests for src/math.js").role, "implement");
        assert_eq!(parse_task_description("write system tests for the checkout workflow").role, "quality");
        assert_eq!(parse_task_description("add integration tests between the API and the store").role, "quality");
        assert_eq!(parse_task_description("end-to-end tests for login").role, "quality");
        assert_eq!(parse_task_description("create a store closing over a private array and a local id counter, with a fast lookup").profile, "auto");
        assert_eq!(parse_task_description("add a parser — run it locally, keep the code private").profile, "private-local");
        assert_eq!(parse_task_description("fix the typo asap").profile, "fast");
    }
    #[test]
    fn detects_reported_bugs() {
        assert!(reports_bug("Also, a user reported: greet('') returns \"Hello, !\" — it should return \"Hello, there!\"."));
        assert!(reports_bug("greet('') returns 'Hello, !' — should return 'Hello, there!'"));
        assert!(reports_bug("fix the failing login test"));
        assert!(reports_bug("the export button doesn't work"));
        assert!(!reports_bug("1. src/stats.js exports mean(xs) and median(xs); both throw a RangeError for an empty list."));
        assert!(!reports_bug("2. src/cli.js: `node src/cli.js stats 1 2 3` prints `mean=2 median=2`; with no numbers it prints an error and exits with code 1."));
        assert!(!reports_bug("add sum() that returns the total; it should ignore NaN"));
        assert_eq!(parse_task_description("greet('') returns 'Hello, !' — it should return 'Hello, there!'").role, "troubleshoot");
    }
    #[test]
    fn corrects_who_does_what() {
        let all = |_: &str| true;
        let p = |v: &[(&str, &str)]| v.iter().map(|(k, g)| (k.to_string(), g.to_string())).collect::<Vec<_>>();
        let keys = |v: &[(String, String)]| v.iter().map(|s| s.0.as_str()).collect::<Vec<_>>().join(" ");
        let req = "Add src/stats.js with mean and median.\nAlso, a user reported: greet('') returns \"Hello, !\" — it should return \"Hello, there!\".";
        // DeepSeek's plan: the fix to Backend, the unit tests to Quality.
        let got = correct_plan(p(&[("backend", "Implement src/stats.js"), ("backend", "Fix greet('') to return 'Hello, there!'"), ("quality", "Write unit tests for stats and greet")]), req, all);
        assert_eq!(keys(&got), "backend troubleshoot backend");
        // Quality before the code, aiops first: reordered; the uncovered bug gets its own step.
        let got = correct_plan(p(&[("aiops", "Open a pull request"), ("quality", "Write system tests for the stats CLI"), ("backend", "Implement src/stats.js")]), req, all);
        assert_eq!(keys(&got), "backend quality troubleshoot aiops");
        assert!(got[2].1.starts_with("Fix the reported bug: a user reported: greet('')"));
        // No troubleshoot on the roster: nothing goes to it.
        let got = correct_plan(p(&[("backend", "Fix greet"), ("quality", "Write system tests")]), req, |k| k != "troubleshoot");
        assert_eq!(keys(&got), "backend quality");
        // DeepSeek's Quality step mentions the fix and the Troubleshooter: it stays Quality, and the bug gets its step.
        let q = "add an integration test test/cli.test.js that runs the CLI. Then run npm test and review the full change (src/greet.js fix, src/stats.js, src/cli.js) for correctness; report any failure to troubleshoot rather than fixing product code yourself.";
        let got = correct_plan(p(&[("implement", "create src/stats.js. Do not fix src/greet.js, that is being handled separately."), ("implement", "create src/cli.js"), ("quality", q)]), req, all);
        assert_eq!(keys(&got), "implement implement quality troubleshoot");
        // A correct plan stays as it is.
        let ok = p(&[("ba", "stories"), ("backend", "build it with unit tests"), ("quality", "system tests"), ("troubleshoot", "fix greet"), ("aiops", "PR")]);
        assert_eq!(correct_plan(ok.clone(), req, all), ok);
    }
    #[test]
    fn tasks_may_write_tests_and_the_manifest() {
        let s = parse_task_description("add subtract to src/math.js");
        assert_eq!(s.scope_paths[0], "src/math.js");
        for p in ["test/**", "tests/**", "package.json", "src/**"] {
            assert!(s.scope_paths.iter().any(|x| x == p), "{p}");
        }
        let m = merge_spec(s, &serde_json::json!({ "scopePaths": ["lib/x.js"] }));
        assert!(m.scope_paths.iter().any(|x| x == "lib/x.js") && m.scope_paths.iter().any(|x| x == "test/**"));
        assert!(parse_task_description("make it faster").scope_paths.iter().any(|x| x == "src/**"));
    }
}
