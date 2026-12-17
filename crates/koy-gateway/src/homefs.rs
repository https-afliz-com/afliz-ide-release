//! The File System connector: agents create, read, update and delete files in your home folder — outside the project
//! too — with the permissions you granted. Never: hidden files and folders, ~/Library (keychains, app data), or files
//! that look like keys and credentials. A file an agent replaces or deletes goes to the system Trash first.

use std::path::{Component, Path, PathBuf};

pub const HOME_MAX_READ: usize = 200_000;

fn secret_name(n: &str) -> bool {
    crate::re!(r"(?i)(^id_(rsa|dsa|ecdsa|ed25519)(\.pub)?$)|\.(pem|key|p12|pfx|keychain(-db)?|kdbx|gpg|asc)$|^(credentials|secrets?)(\.\w+)?$|^\.?env(\..*)?$").is_match(n)
}

/// Lexically normalize (resolve `.` and `..`) without touching the disk.
fn normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// A path the user wrote (~/x, x relative to home, or absolute) → the absolute path, if agents may use it.
pub fn home_path(raw: &str, home: &Path) -> Result<PathBuf, String> {
    let p = raw.trim();
    if p.is_empty() {
        return Err("path is required".into());
    }
    let rel = if let Some(r) = p.strip_prefix('~') { r.trim_start_matches(['/', '\\']).to_string() } else { p.to_string() };
    let abs = normalize(&home.join(rel));
    let Ok(rel) = abs.strip_prefix(home) else { return Err(format!("{p} is outside your home folder")) };
    let parts: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    if parts.iter().any(|x| x.starts_with('.')) {
        return Err(format!("{p}: hidden files and folders are off limits"));
    }
    if parts.first().is_some_and(|f| f == "Library" || f == "AppData") {
        return Err(format!("{p}: app data and keychains are off limits"));
    }
    if parts.last().is_some_and(|l| secret_name(l)) {
        return Err(format!("{p} looks like a key or credentials file — off limits"));
    }
    Ok(abs)
}
fn show(abs: &Path, home: &Path) -> String {
    format!("~/{}", crate::util::slash(abs.strip_prefix(home).unwrap_or(abs)))
}

pub fn home_list(raw: &str, home: &Path) -> Result<String, String> {
    let abs = home_path(if raw.is_empty() { "~" } else { raw }, home)?;
    if !abs.is_dir() {
        return Err(format!("{raw} is not a folder"));
    }
    let mut items: Vec<String> = std::fs::read_dir(&abs)
        .map_err(|e| e.to_string())?
        .flatten()
        .filter(|d| {
            let n = d.file_name().to_string_lossy().into_owned();
            !n.starts_with('.') && !(abs == home && (n == "Library" || n == "AppData")) && !secret_name(&n)
        })
        .take(300)
        .map(|d| format!("{}{}", d.file_name().to_string_lossy(), if d.path().is_dir() { "/" } else { "" }))
        .collect();
    items.sort();
    Ok(if items.is_empty() { format!("{} is empty", show(&abs, home)) } else { format!("{}:\n{}", show(&abs, home), items.join("\n")) })
}
pub fn home_read(raw: &str, home: &Path) -> Result<String, String> {
    let abs = home_path(raw, home)?;
    if !abs.is_file() {
        return Err(format!("{raw} is not a file"));
    }
    let buf = std::fs::read(&abs).map_err(|e| e.to_string())?;
    if buf[..buf.len().min(8000)].contains(&0) {
        return Err(format!("{raw} is a binary file"));
    }
    let text = String::from_utf8_lossy(&buf).into_owned();
    let n = text.chars().count();
    Ok(if n > HOME_MAX_READ { format!("{}\n…(truncated, {n} chars)", crate::util::take(&text, HOME_MAX_READ)) } else { text })
}

/// Put a file or folder in the system Trash (macOS ~/.Trash, Linux freedesktop Trash, Windows Recycle Bin).
pub fn move_to_trash(abs: &Path, home: &Path, platform: &str) -> Result<&'static str, String> {
    let stamp = crate::re!(r"[:.]").replace_all(&crate::util::now_iso(), "-").into_owned();
    if platform == "win32" {
        let kind = if abs.is_dir() { "DeleteDirectory" } else { "DeleteFile" };
        let p = abs.to_string_lossy().replace('\'', "''");
        std::process::Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", &format!("Add-Type -AssemblyName Microsoft.VisualBasic; [Microsoft.VisualBasic.FileIO.FileSystem]::{kind}('{p}','OnlyErrorDialogs','SendToRecycleBin')")])
            .output()
            .map_err(|e| e.to_string())?;
        return Ok("the Recycle Bin");
    }
    let dir = if platform == "darwin" { home.join(".Trash") } else { home.join(".local/share/Trash/files") };
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let base = abs.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
    let name = if dir.join(&base).exists() { format!("{base} {stamp}") } else { base };
    if std::fs::rename(abs, dir.join(&name)).is_err() {
        copy_all(abs, &dir.join(&name)).map_err(|e| e.to_string())?;
        if abs.is_dir() {
            let _ = std::fs::remove_dir_all(abs);
        } else {
            let _ = std::fs::remove_file(abs);
        }
    }
    if platform != "darwin" {
        let info = home.join(".local/share/Trash/info");
        let _ = std::fs::create_dir_all(&info);
        let _ = std::fs::write(info.join(format!("{name}.trashinfo")), format!("[Trash Info]\nPath={}\nDeletionDate={}\n", abs.display(), crate::util::take(&crate::util::now_iso(), 19)));
    }
    Ok("the Trash")
}
pub fn copy_all(from: &Path, to: &Path) -> std::io::Result<()> {
    if from.is_dir() {
        std::fs::create_dir_all(to)?;
        for e in std::fs::read_dir(from)?.flatten() {
            copy_all(&e.path(), &to.join(e.file_name()))?;
        }
        Ok(())
    } else {
        std::fs::copy(from, to).map(|_| ())
    }
}

pub fn home_write(raw: &str, content: &str, home: &Path, platform: &str) -> Result<String, String> {
    let abs = home_path(raw, home)?;
    if abs.is_dir() {
        return Err(format!("{raw} is a folder"));
    }
    let mut note = String::new();
    if abs.exists() {
        // The old version goes to the Trash (a copy), so a replaced file can be put back.
        let tmp = std::env::temp_dir().join(format!("koy-replaced-{}-{}", crate::util::now_ms(), abs.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default()));
        std::fs::copy(&abs, &tmp).map_err(|e| e.to_string())?;
        let where_ = move_to_trash(&tmp, home, platform)?;
        note = format!(" (the previous version is in {where_})");
    }
    if let Some(p) = abs.parent() {
        std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
    }
    std::fs::write(&abs, content).map_err(|e| e.to_string())?;
    Ok(format!("Wrote {}{note}", show(&abs, home)))
}
pub fn home_delete(raw: &str, home: &Path, platform: &str) -> Result<String, String> {
    let abs = home_path(raw, home)?;
    if abs == home {
        return Err("the home folder itself can't be deleted".into());
    }
    if !abs.exists() {
        return Err(format!("{raw} doesn't exist"));
    }
    Ok(format!("Moved {} to {}", show(&abs, home), move_to_trash(&abs, home, platform)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn guards_the_home_folder() {
        let home = Path::new("/home/u");
        assert!(home_path("~/Documents/a.md", home).is_ok());
        assert!(home_path("../x", home).unwrap_err().contains("outside"));
        assert!(home_path("~/.ssh/id_rsa", home).unwrap_err().contains("hidden"));
        assert!(home_path("~/Library/x", home).unwrap_err().contains("app data"));
        assert!(home_path("~/keys/server.pem", home).unwrap_err().contains("key"));
    }
    #[test]
    fn the_file_system_connector() {
        let home = std::env::temp_dir().join(format!("koy-home-{}", crate::util::rand_hex(6)));
        std::fs::create_dir_all(home.join("Documents")).unwrap();
        std::fs::write(home.join("Documents/notes.md"), "v1\n").unwrap();
        std::fs::create_dir_all(home.join(".ssh")).unwrap();
        std::fs::write(home.join(".ssh/id_rsa"), "KEY").unwrap();
        std::fs::create_dir_all(home.join("Library")).unwrap();
        std::fs::write(home.join("Documents/server.pem"), "PEM").unwrap();
        let h = home.as_path();
        assert_eq!(home_path("~/Documents/notes.md", h).unwrap(), home.join("Documents/notes.md"));
        assert_eq!(home_path("Documents", h).unwrap(), home.join("Documents"));
        assert!(home_path("/etc/passwd", h).unwrap_err().contains("outside your home folder"));
        assert!(home_path("~/../other", h).unwrap_err().contains("outside your home folder"));
        assert!(home_path("~/Library/Keychains/login.keychain-db", h).unwrap_err().contains("off limits"));
        assert!(home_path("~/Documents/server.pem", h).unwrap_err().contains("key or credentials"));
        assert!(home_path("~/Documents/.env", h).unwrap_err().contains("hidden"));
        assert_eq!(home_list("~", h).unwrap(), "~/:\nDocuments/");
        assert_eq!(home_list("~/Documents", h).unwrap(), "~/Documents:\nnotes.md");
        // Reads, writes (the old version to the Trash) and deletes (to the Trash).
        assert_eq!(home_read("~/Documents/notes.md", h).unwrap(), "v1\n");
        assert_eq!(home_write("~/Documents/notes.md", "v2\n", h, "darwin").unwrap(), "Wrote ~/Documents/notes.md (the previous version is in the Trash)");
        assert_eq!(std::fs::read_to_string(home.join("Documents/notes.md")).unwrap(), "v2\n");
        assert!(std::fs::read_dir(home.join(".Trash")).unwrap().flatten().any(|f| f.file_name().to_string_lossy().ends_with("notes.md") && std::fs::read_to_string(f.path()).unwrap() == "v1\n"));
        assert_eq!(home_write("~/Projects/new/readme.txt", "hi", h, "darwin").unwrap(), "Wrote ~/Projects/new/readme.txt");
        assert_eq!(home_delete("~/Projects", h, "darwin").unwrap(), "Moved ~/Projects to the Trash");
        assert!(!home.join("Projects").exists());
        assert_eq!(std::fs::read_to_string(home.join(".Trash/Projects/new/readme.txt")).unwrap(), "hi");
        // Linux: the freedesktop Trash, with its info file.
        home_write("~/a.txt", "x", h, "linux").unwrap();
        home_delete("~/a.txt", h, "linux").unwrap();
        assert!(home.join(".local/share/Trash/files/a.txt").exists());
        assert!(crate::re!(r"^\[Trash Info\]\nPath=.*a\.txt").is_match(&std::fs::read_to_string(home.join(".local/share/Trash/info/a.txt.trashinfo")).unwrap()));
        assert!(home_delete("~", h, "darwin").unwrap_err().contains("home folder itself"));
        let _ = std::fs::remove_dir_all(&home);
    }
}