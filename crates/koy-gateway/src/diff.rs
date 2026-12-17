//! Minimal unified-diff builder (whole-file hunk) producing patches `git apply` accepts, and the reverse.

fn split(s: &str) -> (Vec<&str>, bool) {
    if s.is_empty() {
        return (vec![], true);
    }
    let nl = s.ends_with('\n');
    let mut lines: Vec<&str> = s.split('\n').collect();
    if nl {
        lines.pop();
    }
    (lines, nl)
}

pub fn build_patch(path: &str, old_text: Option<&str>, new_text: &str) -> String {
    let (o, onl) = split(old_text.unwrap_or(""));
    let (n, nnl) = split(new_text);
    let is_new = old_text.is_none_or(str::is_empty);
    let mut out = vec![format!("diff --git a/{path} b/{path}")];
    if is_new {
        out.push("new file mode 100644".into());
    }
    out.push(if is_new { "--- /dev/null".into() } else { format!("--- a/{path}") });
    out.push(format!("+++ b/{path}"));
    out.push(format!("@@ -{},{} +{},{} @@", if o.is_empty() { 0 } else { 1 }, o.len(), if n.is_empty() { 0 } else { 1 }, n.len()));
    out.extend(o.iter().map(|l| format!("-{l}")));
    if !o.is_empty() && !onl {
        out.push("\\ No newline at end of file".into());
    }
    out.extend(n.iter().map(|l| format!("+{l}")));
    if !n.is_empty() && !nnl {
        out.push("\\ No newline at end of file".into());
    }
    out.join("\n") + "\n"
}

pub fn count_patch(patch: &str) -> (i64, i64) {
    let (mut a, mut d) = (0, 0);
    for l in patch.split('\n') {
        if l.starts_with("+++") || l.starts_with("---") {
            continue;
        }
        if l.starts_with('+') {
            a += 1;
        } else if l.starts_with('-') {
            d += 1;
        }
    }
    (a, d)
}

/// The file as a unified diff leaves it: `old_text` with the patch's hunks applied (exact positions, no fuzz). None
/// when the patch doesn't fit `old_text` (the file changed since) or isn't a text diff.
pub fn apply_patch(old_text: Option<&str>, patch: &str) -> Option<String> {
    if crate::re!(r"(?m)^deleted file mode").is_match(patch) {
        return Some(String::new());
    }
    let src: Vec<&str> = match old_text {
        None | Some("") => vec![],
        Some(t) => t.strip_suffix('\n').unwrap_or(t).split('\n').collect(),
    };
    let mut out: Vec<String> = vec![];
    let mut pos = 0usize;
    let mut hunks = 0;
    let mut no_newline = false;
    let lines: Vec<&str> = patch.split('\n').collect();
    let mut i = 0usize;
    while i < lines.len() {
        let Some(h) = crate::re!(r"^@@ -(\d+)(?:,(\d+))? \+\d+(?:,\d+)? @@").captures(lines[i]) else {
            i += 1;
            continue;
        };
        hunks += 1;
        let n: usize = h[1].parse().ok()?;
        let start = n.saturating_sub(if h.get(2).map(|m| m.as_str()) == Some("0") { 0 } else { 1 });
        if start < pos || start > src.len() {
            return None;
        }
        out.extend(src[pos..start].iter().map(|s| s.to_string()));
        pos = start;
        i += 1;
        while i < lines.len() && !lines[i].starts_with("@@") {
            let l = lines[i];
            let body = l.get(1..).unwrap_or("");
            if l.starts_with('\\') {
                if i > 0 && (lines[i - 1].starts_with('+') || lines[i - 1].starts_with(' ')) {
                    no_newline = true;
                }
            } else if l.starts_with(' ') {
                if src.get(pos) != Some(&body) {
                    return None;
                }
                out.push(body.into());
                pos += 1;
            } else if l.starts_with('-') {
                if src.get(pos) != Some(&body) {
                    return None;
                }
                pos += 1;
            } else if l.starts_with('+') {
                out.push(body.into());
                no_newline = false;
            } else if l.is_empty() && i == lines.len() - 1 {
                break;
            } else if l.is_empty() {
                if src.get(pos) != Some(&"") {
                    return None;
                }
                out.push(String::new());
                pos += 1;
            } else {
                break;
            }
            i += 1;
        }
    }
    if hunks == 0 {
        return None;
    }
    out.extend(src[pos.min(src.len())..].iter().map(|s| s.to_string()));
    let mut s = out.join("\n");
    if !out.is_empty() && !no_newline {
        s.push('\n');
    }
    Some(s)
}

/// The file a whole-file patch (from build_patch) was made against: Ok(None) for a new file, Err(()) when the patch has
/// several hunks or doesn't start at the top (not a whole-file patch).
pub fn patch_base(patch: &str) -> Result<Option<String>, ()> {
    let lines: Vec<&str> = patch.split('\n').collect();
    let heads: Vec<usize> = lines.iter().enumerate().filter(|(_, l)| l.starts_with("@@")).map(|(i, _)| i).collect();
    if heads.len() != 1 {
        return Err(());
    }
    let h = crate::re!(r"^@@ -(\d+)(?:,(\d+))? ").captures(lines[heads[0]]).ok_or(())?;
    if h.get(2).map(|m| m.as_str()) == Some("0") {
        return Ok(None);
    }
    if &h[1] != "1" {
        return Err(());
    }
    let mut out: Vec<&str> = vec![];
    let mut nl = true;
    let mut last_old = false;
    for l in &lines[heads[0] + 1..] {
        if l.starts_with('\\') {
            if !out.is_empty() && last_old {
                nl = false;
            }
            continue;
        }
        if l.starts_with(' ') || l.starts_with('-') {
            out.push(&l[1..]);
            last_old = true;
        } else {
            last_old = false;
        }
    }
    let want: usize = h.get(2).map(|m| m.as_str().parse().unwrap_or(1)).unwrap_or(1);
    if out.len() != want {
        return Err(());
    }
    let mut s = out.join("\n");
    if !out.is_empty() && nl {
        s.push('\n');
    }
    Ok(Some(s))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn round_trips() {
        let p = build_patch("a.txt", Some("one\ntwo\n"), "one\nthree\n");
        assert_eq!(count_patch(&p), (2, 2));
        assert_eq!(apply_patch(Some("one\ntwo\n"), &p).as_deref(), Some("one\nthree\n"));
        assert_eq!(patch_base(&p), Ok(Some("one\ntwo\n".into())));
        let n = build_patch("b.txt", None, "x\n");
        assert!(n.contains("new file mode"));
        assert_eq!(apply_patch(None, &n).as_deref(), Some("x\n"));
        assert_eq!(patch_base(&n), Ok(None));
        assert_eq!(apply_patch(Some("changed\n"), &p), None);
        let nonl = build_patch("c.txt", Some("a"), "b");
        assert_eq!(apply_patch(Some("a"), &nonl).as_deref(), Some("b"));
    }
    #[test]
    fn apply_gives_back_the_new_content() {
        let x30 = "x\n".repeat(30);
        let changed = format!("{}y\n{}", "x\n".repeat(10), "x\n".repeat(19));
        let cases: Vec<(Option<&str>, &str)> = vec![(None, "a\nb\n"), (Some("a\nb\nc\n"), "a\nB\nc\nd\n"), (Some(&x30), &changed), (Some("one\ntwo\n"), "one\ntwo\nthree")];
        for (o, n) in cases {
            assert_eq!(apply_patch(o, &build_patch("f.txt", o, n)).as_deref(), Some(n));
        }
        assert_eq!(apply_patch(Some("a\nb\n"), &build_patch("f.txt", Some("a\nc\n"), "a\nd\n")), None);
    }
    #[test]
    fn reads_the_base_back_from_a_patch() {
        let five = "line one\nline two\nline three\nline four\nline five\n";
        assert_eq!(patch_base(&build_patch("a.js", Some(five), "x\n")), Ok(Some(five.to_string())));
        assert_eq!(patch_base(&build_patch("a.js", Some("no newline"), "x\n")), Ok(Some("no newline".to_string())));
        assert_eq!(patch_base(&build_patch("a.js", None, "x\n")), Ok(None));
    }
}
