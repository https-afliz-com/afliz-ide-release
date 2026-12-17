//! Credentials are encrypted at rest (PRD §5): in the operating system's keychain in the desktop app, or in an AES-GCM
//! file store (tests, the sandbox, the headless CLI without a keychain).

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine;
use parking_lot::Mutex;
use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub trait SecretStore: Send + Sync {
    fn set(&self, id: &str, secret: &str) -> anyhow::Result<()>;
    fn get(&self, id: &str) -> Option<String>;
    fn delete(&self, id: &str);
    fn has(&self, id: &str) -> bool {
        self.get(id).is_some()
    }
}

/// AES-256-GCM, one file: `{ id: base64(iv · tag · ciphertext) }` with the key in `secret.key` next to it.
pub struct FileSecretStore {
    key: [u8; 32],
    file: PathBuf,
    cache: Mutex<BTreeMap<String, String>>,
}

impl FileSecretStore {
    pub fn new(dir: &Path) -> anyhow::Result<Self> {
        std::fs::create_dir_all(dir)?;
        let key_file = dir.join("secret.key");
        if !key_file.exists() {
            let mut k = [0u8; 32];
            rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut k);
            write_private(&key_file, &k)?;
        }
        let raw = std::fs::read(&key_file)?;
        let mut key = [0u8; 32];
        if raw.len() != 32 {
            anyhow::bail!("{} is not a 32-byte key", key_file.display());
        }
        key.copy_from_slice(&raw);
        let file = dir.join("secrets.enc.json");
        let cache = std::fs::read_to_string(&file).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        Ok(Self { key, file, cache: Mutex::new(cache) })
    }
    fn persist(&self, c: &BTreeMap<String, String>) {
        if let Ok(j) = serde_json::to_vec(c) {
            let _ = write_private(&self.file, &j);
        }
    }
    pub fn ids(&self) -> Vec<String> {
        self.cache.lock().keys().cloned().collect()
    }
    /// The raw stored value (for a wrapper that decrypts it differently, e.g. Electron's safeStorage).
    pub fn raw(&self, id: &str) -> Option<String> {
        self.get(id)
    }
    /// Empty the file (after the secrets moved to the keychain).
    pub fn clear(&self) {
        let mut c = self.cache.lock();
        c.clear();
        self.persist(&c);
    }
}

fn write_private(p: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    o.open(p)?.write_all(bytes)
}

impl SecretStore for FileSecretStore {
    fn set(&self, id: &str, secret: &str) -> anyhow::Result<()> {
        let cipher = Aes256Gcm::new_from_slice(&self.key).map_err(|e| anyhow::anyhow!("{e}"))?;
        let mut iv = [0u8; 12];
        rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut iv);
        let ct_tag = cipher.encrypt(Nonce::from_slice(&iv), secret.as_bytes()).map_err(|e| anyhow::anyhow!("{e}"))?;
        let (ct, tag) = ct_tag.split_at(ct_tag.len() - 16);
        let mut out = Vec::with_capacity(12 + 16 + ct.len());
        out.extend_from_slice(&iv);
        out.extend_from_slice(tag);
        out.extend_from_slice(ct);
        let mut c = self.cache.lock();
        c.insert(id.to_string(), base64::engine::general_purpose::STANDARD.encode(out));
        self.persist(&c);
        Ok(())
    }
    fn get(&self, id: &str) -> Option<String> {
        let raw = self.cache.lock().get(id).cloned()?;
        let b = base64::engine::general_purpose::STANDARD.decode(raw).ok()?;
        if b.len() < 28 {
            return None;
        }
        let (iv, rest) = b.split_at(12);
        let (tag, ct) = rest.split_at(16);
        let mut ct_tag = ct.to_vec();
        ct_tag.extend_from_slice(tag);
        let cipher = Aes256Gcm::new_from_slice(&self.key).ok()?;
        let plain = cipher.decrypt(Nonce::from_slice(iv), ct_tag.as_ref()).ok()?;
        String::from_utf8(plain).ok()
    }
    fn delete(&self, id: &str) {
        let mut c = self.cache.lock();
        c.remove(id);
        self.persist(&c);
    }
    fn has(&self, id: &str) -> bool {
        self.cache.lock().contains_key(id)
    }
}

/// Secrets in the operating system's keychain — macOS Keychain, Windows Credential Manager (PasswordVault), Linux
/// Secret Service (secret-tool) — never in KOY's own files. Values go to the system tool on stdin, never on its command
/// line (where other processes could read them). Kept in memory once read.
pub struct KeychainSecretStore {
    service: String,
    cache: Mutex<HashMap<String, Option<String>>>,
}

fn run(cmd: &str, args: &[&str], input: Option<&str>) -> anyhow::Result<String> {
    let mut c = Command::new(cmd);
    c.args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000);
    }
    let mut child = c.spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        if let Some(i) = input {
            stdin.write_all(i.as_bytes())?;
        }
    }
    let out = child.wait_with_output()?;
    if !out.status.success() {
        anyhow::bail!("{} failed: {}", cmd, String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

const PS_VAULT: &str = "[void][Windows.Security.Credentials.PasswordVault,Windows.Security.Credentials,ContentType=WindowsRuntime]; $v = New-Object Windows.Security.Credentials.PasswordVault;";

impl KeychainSecretStore {
    pub fn new(service: &str) -> Self {
        Self { service: service.to_string(), cache: Mutex::new(HashMap::new()) }
    }
    pub fn available() -> bool {
        if cfg!(target_os = "macos") {
            return Path::new("/usr/bin/security").exists();
        }
        if cfg!(windows) {
            return true; // PasswordVault ships with Windows 8+
        }
        Command::new("secret-tool").arg("--version").stdout(Stdio::null()).stderr(Stdio::null()).status().map(|s| s.success()).unwrap_or(false)
    }
    fn ps(&self, script: &str, input: &str) -> anyhow::Result<String> {
        let full = format!("{PS_VAULT} $in = [Console]::In.ReadToEnd().Split([char]0); {script}");
        run("powershell.exe", &["-NoProfile", "-NonInteractive", "-Command", &full], Some(input))
    }
    /// Drop the in-memory copy (changed elsewhere in the keychain).
    pub fn forget(&self, id: &str) {
        self.cache.lock().remove(id);
    }
}

impl SecretStore for KeychainSecretStore {
    fn set(&self, id: &str, secret: &str) -> anyhow::Result<()> {
        if cfg!(target_os = "macos") {
            let q = |s: &str| format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""));
            run("/usr/bin/security", &["-i"], Some(&format!("add-generic-password -U -s {} -a {} -w {}\n", q(&self.service), q(id), q(secret))))?;
        } else if cfg!(windows) {
            self.ps(
                "try { $v.Remove($v.Retrieve($in[0], $in[1])) } catch {}; $v.Add((New-Object Windows.Security.Credentials.PasswordCredential($in[0], $in[1], $in[2])))",
                &[self.service.as_str(), id, secret].join("\0"),
            )?;
        } else {
            run("secret-tool", &["store", &format!("--label={}: {}", self.service, id), "service", &self.service, "account", id], Some(secret))?;
        }
        self.cache.lock().insert(id.to_string(), Some(secret.to_string()));
        Ok(())
    }
    fn get(&self, id: &str) -> Option<String> {
        if let Some(v) = self.cache.lock().get(id) {
            return v.clone();
        }
        let v = if cfg!(target_os = "macos") {
            run("/usr/bin/security", &["find-generic-password", "-s", &self.service, "-a", id, "-w"], None).ok().map(|s| s.strip_suffix('\n').unwrap_or(&s).to_string())
        } else if cfg!(windows) {
            self.ps("$c = $v.Retrieve($in[0], $in[1]); $c.RetrievePassword(); [Console]::Out.Write($c.Password)", &[self.service.as_str(), id].join("\0"))
                .ok()
                .filter(|s| !s.is_empty())
        } else {
            run("secret-tool", &["lookup", "service", &self.service, "account", id], None).ok().filter(|s| !s.is_empty())
        };
        self.cache.lock().insert(id.to_string(), v.clone());
        v
    }
    fn delete(&self, id: &str) {
        let _ = if cfg!(target_os = "macos") {
            run("/usr/bin/security", &["delete-generic-password", "-s", &self.service, "-a", id], None)
        } else if cfg!(windows) {
            self.ps("$v.Remove($v.Retrieve($in[0], $in[1]))", &[self.service.as_str(), id].join("\0"))
        } else {
            run("secret-tool", &["clear", "service", &self.service, "account", id], None)
        };
        self.cache.lock().insert(id.to_string(), None);
    }
}

/// Move every secret KOY kept in its own files into the keychain, then empty those files. Returns how many moved.
pub fn move_to_keychain(ids: &[String], from: &dyn SecretStore, to: &dyn SecretStore, clear: impl FnOnce()) -> anyhow::Result<usize> {
    let mut n = 0;
    for id in ids {
        if let Some(v) = from.get(id) {
            to.set(id, &v)?;
            n += 1;
        }
    }
    clear();
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn file_store_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let s = FileSecretStore::new(dir.path()).unwrap();
        s.set("provider:x", "sk-123").unwrap();
        assert_eq!(s.get("provider:x").as_deref(), Some("sk-123"));
        let again = FileSecretStore::new(dir.path()).unwrap();
        assert_eq!(again.get("provider:x").as_deref(), Some("sk-123"));
        again.delete("provider:x");
        assert!(!again.has("provider:x"));
    }
}
