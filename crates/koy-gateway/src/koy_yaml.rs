//! The project's koy.yaml: read as data, and edited in place — only the block that changes is rewritten, so comments
//! and the other keys stay as the user wrote them.

use crate::errors::{bad_request, ApiResult};
use serde_yaml::{Mapping, Value};
use std::path::{Path, PathBuf};

pub fn file(root: &Path) -> PathBuf {
    root.join("koy.yaml")
}
/// koy.yaml as data (None when it is missing or can't be read).
pub fn read(root: &Path) -> Option<Value> {
    serde_yaml::from_str(&std::fs::read_to_string(file(root)).ok()?).ok()
}
/// koy.yaml as text, checked: an edit never overwrites a file it can't read.
fn text(root: &Path) -> ApiResult<String> {
    let t = std::fs::read_to_string(file(root)).unwrap_or_default();
    if !t.trim().is_empty() {
        if let Err(e) = serde_yaml::from_str::<Value>(&t) {
            return Err(bad_request("KOY_YAML_INVALID", format!("koy.yaml can't be read: {e}")));
        }
    }
    Ok(t)
}

fn indent_of(l: &str) -> usize {
    l.len() - l.trim_start_matches(' ').len()
}
fn is_content(l: &str) -> bool {
    let t = l.trim();
    !t.is_empty() && !t.starts_with('#')
}
fn key_of(l: &str) -> Option<String> {
    let t = l.trim_start();
    let c = crate::re!(r#"^(?:"([^"]+)"|'([^']+)'|([^\s:#'"][^:#]*?))\s*:(\s|$)"#).captures(t)?;
    Some(c.get(1).or(c.get(2)).or(c.get(3))?.as_str().to_string())
}
/// The lines [start, end) of the block of `key` among the lines in [from, to) at exactly `indent`.
fn block(lines: &[&str], from: usize, to: usize, indent: usize, key: &str) -> Option<(usize, usize)> {
    let start = (from..to).find(|&i| is_content(lines[i]) && indent_of(lines[i]) == indent && key_of(lines[i]).as_deref() == Some(key))?;
    let mut end = start + 1;
    let mut last = start + 1;
    while end < to {
        let l = lines[end];
        if is_content(l) {
            if indent_of(l) <= indent && !l.trim_start().starts_with("- ") || indent_of(l) < indent {
                break;
            }
            last = end + 1;
        }
        end += 1;
    }
    // Trailing blank lines and comments belong to whatever follows.
    Some((start, last))
}
fn render(key: &str, v: &Value, indent: usize) -> String {
    let mut m = Mapping::new();
    m.insert(Value::String(key.into()), v.clone());
    let s = serde_yaml::to_string(&m).unwrap_or_default();
    let pad = " ".repeat(indent);
    s.trim_end().split('\n').map(|l| format!("{pad}{l}")).collect::<Vec<_>>().join("\n")
}

/// Set (or with None, remove) `path` — one or two keys deep — keeping the rest of the file as it is.
pub fn edit(root: &Path, path: &[&str], value: Option<&Value>) -> ApiResult<()> {
    let t = text(root)?;
    let out = edit_text(&t, path, value);
    std::fs::write(file(root), out).map_err(|e| crate::errors::internal(e.to_string()))
}

pub fn edit_text(t: &str, path: &[&str], value: Option<&Value>) -> String {
    let lines: Vec<&str> = t.split('\n').collect();
    let n = lines.len();
    let splice = |s: usize, e: usize, with: Option<String>| {
        let mut out: Vec<String> = lines[..s].iter().map(|l| l.to_string()).collect();
        out.extend(with);
        out.extend(lines[e..].iter().map(|l| l.to_string()));
        let mut r = out.join("\n");
        if !r.ends_with('\n') {
            r.push('\n');
        }
        r
    };
    let append = |block: String| {
        let base = t.trim_end_matches('\n');
        if base.trim().is_empty() { format!("{block}\n") } else { format!("{base}\n{block}\n") }
    };
    match path {
        [key] => match (block(&lines, 0, n, 0, key), value) {
            (Some((s, e)), v) => splice(s, e, v.map(|v| render(key, v, 0))),
            (None, Some(v)) => append(render(key, v, 0)),
            (None, None) => t.to_string(),
        },
        [key, child] => {
            let Some((s, e)) = block(&lines, 0, n, 0, key) else {
                return match value {
                    Some(v) => {
                        let mut m = Mapping::new();
                        m.insert(Value::String(child.to_string()), v.clone());
                        append(render(key, &Value::Mapping(m), 0))
                    }
                    None => t.to_string(),
                };
            };
            // A block mapping: edit the child in place. Anything else (`key: {}` …): rewrite the whole block.
            let first = (s + 1..e).find(|&i| is_content(lines[i]));
            let block_style = lines[s].trim_end().ends_with(':') || crate::re!(r":\s+#").is_match(lines[s]);
            match first.filter(|_| block_style) {
                Some(f) if key_of(lines[f]).is_some() => {
                    let ci = indent_of(lines[f]);
                    match (block(&lines, s + 1, e, ci, child), value) {
                        (Some((cs, ce)), v) => splice(cs, ce, v.map(|v| render(child, v, ci))),
                        (None, Some(v)) => splice(e, e, Some(render(child, v, ci))),
                        (None, None) => t.to_string(),
                    }
                }
                _ => {
                    let cur: Value = serde_yaml::from_str(&lines[s..e].join("\n")).unwrap_or(Value::Null);
                    let mut m = cur.get(*key).and_then(|v| v.as_mapping().cloned()).unwrap_or_default();
                    match value {
                        Some(v) => {
                            m.insert(Value::String(child.to_string()), v.clone());
                        }
                        None => {
                            m.remove(*child);
                        }
                    }
                    splice(s, e, Some(render(key, &Value::Mapping(m), 0)))
                }
            }
        }
        _ => t.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keeps_comments() {
        let t = "# my project\nname: x # keep\npipelines:\n  # the release\n  release:\n    steps:\n      - run: a\n  other:\n    steps:\n    - run: b\nmonitor:\n  enabled: false\n";
        let v: Value = serde_yaml::from_str("steps:\n- run: c").unwrap();
        let o = edit_text(t, &["pipelines", "release"], Some(&v));
        assert!(o.contains("# my project") && o.contains("# keep") && o.contains("# the release"));
        let d: Value = serde_yaml::from_str(&o).unwrap();
        assert_eq!(d["pipelines"]["release"]["steps"][0]["run"], "c");
        assert_eq!(d["pipelines"]["other"]["steps"][0]["run"], "b");
        let o2 = edit_text(&o, &["pipelines", "other"], None);
        let d2: Value = serde_yaml::from_str(&o2).unwrap();
        assert!(d2["pipelines"].get("other").is_none());
        let m: Value = serde_yaml::from_str("enabled: true").unwrap();
        let o3 = edit_text(&o2, &["monitor"], Some(&m));
        let d3: Value = serde_yaml::from_str(&o3).unwrap();
        assert_eq!(d3["monitor"]["enabled"], true);
        assert_eq!(d3["name"], "x");
        let o4 = edit_text("", &["pipelines", "x"], Some(&v));
        assert_eq!(serde_yaml::from_str::<Value>(&o4).unwrap()["pipelines"]["x"]["steps"][0]["run"], "c");
        let o5 = edit_text("pipelines: {}\n", &["pipelines", "x"], Some(&v));
        assert_eq!(serde_yaml::from_str::<Value>(&o5).unwrap()["pipelines"]["x"]["steps"][0]["run"], "c");
    }
}
