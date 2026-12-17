//! Explorer file-tree CRUD, confined to the project root (also after following symlinks).

use crate::errors::{bad_request, conflict, not_found, ApiResult};
use crate::types::FileNode;
use std::path::{Path, PathBuf};

/// Is `abs` inside `root` — also after following symlinks? A link in the project that points outside it must not let the
/// Explorer, chat or an agent read or write there. For a path that doesn't exist yet, its nearest existing parent counts.
pub fn inside_root(root: &Path, abs: &Path) -> bool {
    let within = |r: &Path, p: &Path| p == r || p.starts_with(r);
    if !within(root, abs) {
        return false;
    }
    let Ok(real_root) = std::fs::canonicalize(root) else { return true };
    let mut probe = abs.to_path_buf();
    while !probe.exists() {
        match probe.parent() {
            Some(p) if p != probe => probe = p.to_path_buf(),
            _ => break,
        }
    }
    std::fs::canonicalize(&probe).map(|p| within(&real_root, &p)).unwrap_or(false)
}

pub fn resolve(root: &Path, rel: &str) -> ApiResult<PathBuf> {
    let abs = crate::project::normalize(&root.join(rel));
    if !inside_root(root, &abs) {
        return Err(bad_request("PATH_OUTSIDE_PROJECT", "Path escapes the project root"));
    }
    Ok(abs)
}

pub fn tree(root: &Path, rel: &str, depth: i32) -> ApiResult<Vec<FileNode>> {
    let abs = resolve(root, rel)?;
    if !abs.exists() || depth < 0 {
        return Ok(vec![]);
    }
    let mut entries: Vec<(String, bool)> = std::fs::read_dir(&abs)
        .map_err(|e| crate::errors::internal(e.to_string()))?
        .flatten()
        .map(|d| (d.file_name().to_string_lossy().into_owned(), d.file_type().map(|t| t.is_dir()).unwrap_or(false)))
        .filter(|(n, _)| n != ".git" && n != "node_modules")
        .collect();
    entries.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| locale_cmp(&a.0, &b.0)));
    let mut out = vec![];
    for (name, dir) in entries {
        let p = if rel == "." || rel.is_empty() { name.clone() } else { format!("{}/{}", rel.trim_end_matches('/'), name) };
        if dir {
            let children = tree(root, &p, depth - 1)?;
            out.push(FileNode { name, path: p, kind: "folder".into(), children: Some(children) });
        } else {
            out.push(FileNode { name, path: p, kind: "file".into(), children: None });
        }
    }
    Ok(out)
}

/// `a.localeCompare(b)` approximation: case-insensitive first, then case.
pub fn locale_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    a.to_lowercase().cmp(&b.to_lowercase()).then_with(|| b.cmp(a))
}

pub fn flat(root: &Path) -> Vec<String> {
    fn walk(nodes: &[FileNode], out: &mut Vec<String>) {
        for n in nodes {
            if n.kind == "file" {
                out.push(n.path.clone());
            } else {
                walk(n.children.as_deref().unwrap_or(&[]), out);
            }
        }
    }
    let mut out = vec![];
    walk(&tree(root, ".", 8).unwrap_or_default(), &mut out);
    out
}

pub fn create(root: &Path, rel: &str, kind: &str) -> ApiResult<()> {
    let abs = resolve(root, rel)?;
    if abs.exists() {
        return Err(conflict("ALREADY_EXISTS", format!("{rel} already exists")));
    }
    if kind == "folder" {
        std::fs::create_dir_all(&abs)?;
    } else {
        if let Some(p) = abs.parent() {
            std::fs::create_dir_all(p)?;
        }
        std::fs::write(&abs, "")?;
    }
    Ok(())
}
pub fn rename(root: &Path, rel: &str, new_rel: &str) -> ApiResult<()> {
    let a = resolve(root, rel)?;
    let b = resolve(root, new_rel)?;
    if !a.exists() {
        return Err(not_found("Path", rel));
    }
    if b.exists() {
        return Err(conflict("ALREADY_EXISTS", format!("{new_rel} already exists")));
    }
    if let Some(p) = b.parent() {
        std::fs::create_dir_all(p)?;
    }
    std::fs::rename(a, b)?;
    Ok(())
}
pub fn remove(root: &Path, rel: &str) -> ApiResult<()> {
    let abs = resolve(root, rel)?;
    if abs == crate::project::normalize(root) {
        return Err(bad_request("CANNOT_DELETE_ROOT", "Cannot delete the project root"));
    }
    if !abs.exists() {
        return Err(not_found("Path", rel));
    }
    if abs.is_dir() {
        std::fs::remove_dir_all(abs)?;
    } else {
        std::fs::remove_file(abs)?;
    }
    Ok(())
}
pub fn read(root: &Path, rel: &str) -> ApiResult<String> {
    let abs = resolve(root, rel)?;
    if !abs.exists() || abs.is_dir() {
        return Err(not_found("File", rel));
    }
    let b = std::fs::read(abs)?;
    Ok(String::from_utf8_lossy(&b).into_owned())
}
/// Images the Explorer shows as pictures (WebKit renders all of these), by extension → MIME type.
pub fn image_mime(rel: &str) -> Option<&'static str> {
    let ext = rel.rsplit('.').next()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        "avif" => "image/avif",
        "tif" | "tiff" => "image/tiff",
        "heic" => "image/heic",
        _ => return None,
    })
}
/// Not text: a NUL byte in the first 8 KB, or bytes that aren't UTF-8 (what git and editors check).
pub fn is_binary(b: &[u8]) -> bool {
    b[..b.len().min(8192)].contains(&0) || std::str::from_utf8(b).is_err()
}
/// The largest image the Explorer sends to the viewer.
const MAX_IMAGE: usize = 25 * 1024 * 1024;

/// A file for the Explorer: text as text; an image as base64 for the viewer (SVG also as its source); any other binary
/// file only as its size — never mangled into text the editor could save back over it.
pub fn open(root: &Path, rel: &str) -> ApiResult<serde_json::Value> {
    use base64::Engine;
    let abs = resolve(root, rel)?;
    if !abs.exists() || abs.is_dir() {
        return Err(not_found("File", rel));
    }
    let b = std::fs::read(abs)?;
    let size = b.len();
    let binary = is_binary(&b);
    let mime = image_mime(rel);
    let mut out = serde_json::json!({ "path": rel, "content": if binary { String::new() } else { String::from_utf8_lossy(&b).into_owned() }, "binary": binary, "size": size });
    if let Some(m) = mime {
        out["mime"] = m.into();
        if size <= MAX_IMAGE {
            out["data"] = base64::engine::general_purpose::STANDARD.encode(&b).into();
        }
    }
    Ok(out)
}

pub fn write(root: &Path, rel: &str, content: &str) -> ApiResult<()> {
    let abs = resolve(root, rel)?;
    // Never write text over an image or another binary file (the editor can't show them, so it can't edit them).
    if abs.is_file() && std::fs::read(&abs).map(|b| is_binary(&b)).unwrap_or(false) {
        return Err(conflict("BINARY_FILE", format!("{rel} is a binary file — KOY won't overwrite it with text")));
    }
    if let Some(p) = abs.parent() {
        std::fs::create_dir_all(p)?;
    }
    std::fs::write(abs, content)?;
    Ok(())
}

/// Rank file paths for a query: name prefix > name contains > path contains > in-order letters (fuzzy).
pub fn find_files(paths: &[String], q: &str, limit: usize) -> Vec<String> {
    let n = q.trim().to_lowercase();
    let n = n.strip_prefix('@').unwrap_or(&n).to_string();
    if n.is_empty() {
        return paths.iter().take(limit).cloned().collect();
    }
    let nc: Vec<char> = n.chars().collect();
    let fuzzy = |s: &str| {
        let mut i = 0;
        for ch in s.chars() {
            if i < nc.len() && ch == nc[i] {
                i += 1;
            }
        }
        i == nc.len()
    };
    let mut scored: Vec<(&String, i32)> = paths
        .iter()
        .map(|p| {
            let l = p.to_lowercase();
            let base = l.rsplit('/').next().unwrap_or(&l);
            let s = if base.starts_with(&n) { 0 } else if base.contains(&n) { 1 } else if l.contains(&n) { 2 } else if fuzzy(&l) { 3 } else { 9 };
            (p, s)
        })
        .filter(|(_, s)| *s < 9)
        .collect();
    scored.sort_by(|a, b| a.1.cmp(&b.1).then(a.0.len().cmp(&b.0.len())));
    scored.into_iter().take(limit).map(|(p, _)| p.clone()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    #[test]
    fn symlinks_never_lead_out() {
        let tmp = std::env::temp_dir().join(format!("koy-links-{}", crate::util::rand_hex(6)));
        let (outside, root) = (tmp.join("outside"), tmp.join("root"));
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("id_rsa"), "PRIVATE KEY").unwrap();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/a.ts"), "x").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("keys")).unwrap();
        std::os::unix::fs::symlink(outside.join("id_rsa"), root.join("key.txt")).unwrap();
        std::os::unix::fs::symlink(root.join("src"), root.join("lib")).unwrap();
        for p in ["keys/id_rsa", "key.txt", "keys/new-file.txt"] {
            assert!(resolve(&root, p).unwrap_err().message.contains("escapes"), "{p}");
        }
        assert_eq!(resolve(&root, "lib/a.ts").unwrap(), root.join("lib/a.ts"));
        assert_eq!(resolve(&root, "src/new.ts").unwrap(), root.join("src/new.ts"));
        assert!(!inside_root(&root, &root.join("..").join("x")));
        let _ = std::fs::remove_dir_all(tmp);
    }
}
