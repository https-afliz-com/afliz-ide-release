//! The project's requirements, in two documents Explore writes and maintains: docs/PRD.md (product) and docs/TRD.md
//! (technical). KOY keeps the TRD's tech stack and change log current on every approved change, in the same commit.

pub const PRD_SECTIONS: &[&str] = &["Overview and goals", "Users and personas", "Features and scope", "User stories and acceptance criteria", "Workflow logic", "Business requirements", "Success metrics", "Out of scope"];
pub const TRD_SECTIONS: &[&str] = &["Architecture", "Tech stack", "Technical specs", "Integrations", "Non-functional requirements", "Security requirements", "Testing strategy", "Deployment and operations", "Change log"];
const AUTO_START: &str = "<!-- koy:auto tech-stack -->";
const AUTO_END: &str = "<!-- /koy:auto -->";
const LOG_START: &str = "<!-- koy:auto change-log -->";
const MAX_LOG: usize = 60;
const TODO: &str = "_To be documented — ask Explore._";

/// A new PRD: every section; the overview starts from the README's summary.
pub fn new_prd(project: &str, summary: &str) -> String {
    let mut out = vec![format!("# {project} — product requirements (PRD)"), String::new(), "_Maintained by Explore (KOY IDE 2). Technical requirements: [TRD.md](TRD.md)._".into(), String::new()];
    for s in PRD_SECTIONS {
        out.push(format!("## {s}"));
        out.push(String::new());
        out.push(if *s == "Overview and goals" && !summary.trim().is_empty() { summary.trim().to_string() } else { TODO.into() });
        out.push(String::new());
    }
    out.join("\n")
}

/// A new TRD: every section, the detected tech stack, an empty change log.
pub fn new_trd(project: &str, stack: &[String]) -> String {
    let mut out = vec![
        format!("# {project} — technical requirements (TRD)"),
        String::new(),
        "_Maintained by Explore (KOY IDE 2); the tech stack and the change log are kept current by KOY. Product requirements: [PRD.md](PRD.md)._".into(),
        String::new(),
    ];
    for s in TRD_SECTIONS {
        out.push(format!("## {s}"));
        out.push(String::new());
        match *s {
            "Tech stack" => {
                out.push(AUTO_START.into());
                out.extend(stack.iter().map(|l| format!("- {l}")));
                out.push(AUTO_END.into());
            }
            "Change log" => out.push(LOG_START.into()),
            "Testing strategy" => {
                out.push("- Unit tests: Implement, next to the code it writes.".into());
                out.push("- System tests (test/system/) and system integration tests (test/integration/): Quality.".into());
            }
            _ => out.push(TODO.into()),
        }
        out.push(String::new());
    }
    out.join("\n")
}

pub struct Entry {
    pub date: String,
    pub task: String,
    pub agent: String,
    pub goal: String,
    pub files: Vec<String>,
}

/// Bring the TRD up to date after a change: refresh the detected tech stack, add a change-log entry (newest first).
pub fn update_trd(doc: Option<&str>, project: &str, stack: &[String], e: &Entry) -> String {
    let mut d = doc.map(str::to_string).unwrap_or_else(|| new_trd(project, stack));
    // Tech stack: replace the automatic block (add it under the heading when Explore wrote the section by hand).
    let mut block = vec![AUTO_START.to_string()];
    block.extend(stack.iter().map(|l| format!("- {l}")));
    block.push(AUTO_END.into());
    let block = block.join("\n");
    match (d.find(AUTO_START), d.find(AUTO_END)) {
        (Some(s), Some(en)) if en > s => d = format!("{}{}{}", &d[..s], block, &d[en + AUTO_END.len()..]),
        _ => d = insert_under(&d, "Tech stack", &block),
    }
    // Change log: one line per change, newest first, bounded.
    let goal = crate::util::take(&crate::util::squash_ws(&e.goal), 160).to_string();
    let files = if e.files.is_empty() {
        String::new()
    } else {
        format!(
            " — {}{}",
            e.files.iter().take(6).map(|f| format!("`{f}`")).collect::<Vec<_>>().join(", "),
            if e.files.len() > 6 { format!(" +{}", e.files.len() - 6) } else { String::new() }
        )
    };
    let line = format!("- {} · {} ({}): {goal}{files}", e.date, e.task, e.agent);
    if !d.contains(LOG_START) {
        d = insert_under(&d, "Change log", LOG_START);
    }
    let at = d.find(LOG_START).unwrap() + LOG_START.len();
    let (before, after) = (d[..at].to_string(), d[at..].to_string());
    let lines: Vec<&str> = after.split('\n').collect();
    let mut i = 0;
    while i < lines.len() && (lines[i].is_empty() || lines[i].starts_with("- ")) {
        i += 1;
    }
    let marker = format!(" · {} (", e.task);
    let old: Vec<&str> = lines[..i].iter().filter(|l| l.starts_with("- ") && !l.contains(&marker)).copied().collect();
    let mut log = vec![line.as_str()];
    log.extend(old);
    log.truncate(MAX_LOG);
    let rest = lines[i..].join("\n");
    let rest = format!("\n{}", crate::re!(r"^\n*").replace(&rest, ""));
    let out = format!("{before}\n{}\n{rest}", log.join("\n"));
    let out = crate::re!(r"\n{3,}").replace_all(&out, "\n\n").into_owned();
    crate::re!(r"\n*$").replace(&out, "\n").into_owned()
}

/// Explore's document with every required section present (missing ones are added, empty, in the standard order).
pub fn ensure_sections(doc: &str, kind: &str, project: &str) -> String {
    let mut d = if doc.trim().is_empty() { if kind == "prd" { new_prd(project, "") } else { new_trd(project, &[]) } } else { doc.to_string() };
    for s in if kind == "prd" { PRD_SECTIONS } else { TRD_SECTIONS } {
        let re = regex::Regex::new(&format!(r"(?mi)^## {}\s*$", regex::escape(s))).unwrap();
        if re.is_match(&d) {
            continue;
        }
        d = format!("{}\n## {s}\n\n{}\n", crate::re!(r"\n*$").replace(&d, "\n"), if *s == "Change log" { LOG_START } else { TODO });
    }
    d
}

/// Put `text` right under "## <section>" (adding the section at the end if it's missing).
fn insert_under(doc: &str, section: &str, text: &str) -> String {
    let re = regex::Regex::new(&format!(r"(?m)^## {}\s*$", regex::escape(section))).unwrap();
    match re.find(doc) {
        None => format!("{}\n## {section}\n\n{text}\n", crate::re!(r"\n*$").replace(doc, "\n")),
        Some(m) => {
            let rest = crate::re!(r"^\n+").replace(&doc[m.end()..], "\n").into_owned();
            format!("{}\n\n{text}\n{rest}", &doc[..m.end()])
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keeps_a_change_log() {
        let e = Entry { date: "2026-01-01".into(), task: "t-1".into(), agent: "Implement".into(), goal: "Add x".into(), files: vec!["src/x.js".into()] };
        let d = update_trd(None, "demo", &["Node.js".into()], &e);
        assert!(d.contains("- 2026-01-01 · t-1 (Implement): Add x — `src/x.js`"));
        let e2 = Entry { task: "t-2".into(), ..e };
        let d2 = update_trd(Some(&d), "demo", &["Node.js".into()], &e2);
        assert!(d2.find("t-2").unwrap() < d2.find("t-1").unwrap());
        assert!(ensure_sections("# x\n", "prd", "demo").contains("## Out of scope"));
    }
    fn entry(task: &str, goal: &str, files: &[&str]) -> Entry {
        Entry { date: "2026-10-09".into(), task: task.into(), agent: "Implement".into(), goal: goal.into(), files: files.iter().map(|s| s.to_string()).collect() }
    }
    #[test]
    fn new_documents_have_every_section() {
        let prd = new_prd("demo", "A todo CLI.");
        for s in PRD_SECTIONS {
            assert!(prd.contains(&format!("## {s}")));
        }
        assert!(prd.contains("## Overview and goals\n\nA todo CLI."));
        let trd = update_trd(None, "demo", &["Node.js (ESM)".into(), "Tests: node --test".into()], &entry("t-1", "Add a TodoStore", &["src/store.js"]));
        for s in TRD_SECTIONS {
            assert!(trd.contains(&format!("## {s}")));
        }
        assert!(trd.contains("- Node.js (ESM)"));
        assert!(trd.contains("- 2026-10-09 · t-1 (Implement): Add a TodoStore — `src/store.js`"));
        assert!(trd.contains("System tests (test/system/) and system integration tests (test/integration/): Quality."));
    }
    #[test]
    fn updates_keep_explores_writing() {
        let mut d = new_trd("demo", &["Node.js".into()]).replace("## Architecture\n\n_To be documented — ask Explore._", "## Architecture\n\nA CLI over a JSON store.");
        d = update_trd(Some(&d), "demo", &["Node.js".into()], &entry("t-1", "first", &["a.js"]));
        d = update_trd(Some(&d), "demo", &["Node.js".into(), "TypeScript".into()], &entry("t-2", "second", &["b.ts"]));
        assert!(d.contains("A CLI over a JSON store."));
        assert!(d.contains("- TypeScript"));
        assert!(d.find("t-2 (").unwrap() < d.find("t-1 (").unwrap());
        d = update_trd(Some(&d), "demo", &["Node.js".into()], &entry("t-2", "second, retried", &["b.ts"]));
        assert_eq!(d.matches(" · t-2 (").count(), 1);
        assert_eq!(d.matches("koy:auto tech-stack").count(), 1);
    }
    #[test]
    fn adds_automatic_parts_to_a_hand_written_trd() {
        let d = update_trd(Some("# Tech\n\n## Tech stack\n\nReact app.\n"), "demo", &["React".into()], &entry("t-3", "x", &[]));
        assert!(d.contains("React app.") && d.contains("## Change log") && d.contains("- React"));
    }
    #[test]
    fn ensure_sections_keeps_what_was_written() {
        let d = ensure_sections("# X\n\n## Business requirements\n\nBR-1: sums numbers.\n", "prd", "X");
        assert!(d.contains("BR-1: sums numbers."));
        for s in PRD_SECTIONS {
            assert!(d.contains(&format!("## {s}")));
        }
        assert_eq!(ensure_sections(&d, "prd", "X"), d);
        for s in TRD_SECTIONS {
            assert!(ensure_sections("", "trd", "X").contains(&format!("## {s}")));
        }
    }
}
