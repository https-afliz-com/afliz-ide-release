//! Secrets an Electron build of KOY IDE stored with `safeStorage` (Chromium's OSCrypt) on top of the AES file store.
//! They are read once, moved into the system keychain, and never written this way again.
//!
//!   macOS    "v10" + AES-128-CBC, key = PBKDF2-SHA1(Keychain "KOY Safe Storage" password, "saltysalt", 1003)
//!   Linux    "v10" (password "peanuts") or "v11" (password from the Secret Service), PBKDF2 with 1 iteration
//!   Windows  "v10" + AES-256-GCM (nonce 12 · ciphertext · tag 16) with the DPAPI-protected key in "Local State"

use aes::cipher::{block_padding::Pkcs7, BlockDecryptMut, KeyIvInit};
use base64::Engine;
use koy_gateway::secrets::{FileSecretStore, SecretStore};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, OnceLock};

type Aes128CbcDec = cbc::Decryptor<aes::Aes128>;
const SALT: &[u8] = b"saltysalt";

fn cmd_out(c: &mut Command) -> Option<String> {
    let o = c.output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).trim().to_string()).filter(|s| !s.is_empty())
}
fn cbc_key(password: &str, iterations: u32) -> [u8; 16] {
    let mut k = [0u8; 16];
    pbkdf2::pbkdf2_hmac::<sha1::Sha1>(password.as_bytes(), SALT, iterations, &mut k);
    k
}
fn cbc_decrypt(key: &[u8; 16], data: &[u8]) -> Option<String> {
    let iv = [b' '; 16];
    let mut buf = data.to_vec();
    let out = Aes128CbcDec::new(key.into(), &iv.into()).decrypt_padded_mut::<Pkcs7>(&mut buf).ok()?;
    String::from_utf8(out.to_vec()).ok()
}

/// Decrypts what Electron's safeStorage wrote, for the user data folder it used.
pub struct Legacy {
    user_data: PathBuf,
    keys: OnceLock<Vec<Key>>,
}
enum Key {
    Cbc([u8; 16]),
    Gcm([u8; 32]),
}

impl Legacy {
    pub fn new(user_data: &Path) -> Self {
        Self { user_data: user_data.to_path_buf(), keys: OnceLock::new() }
    }
    fn keys(&self) -> &[Key] {
        self.keys.get_or_init(|| {
            let mut v = vec![];
            if cfg!(target_os = "macos") {
                if let Some(p) = cmd_out(Command::new("/usr/bin/security").args(["find-generic-password", "-w", "-s", "KOY Safe Storage"])) {
                    v.push(Key::Cbc(cbc_key(&p, 1003)));
                }
            } else if cfg!(target_os = "linux") {
                for app in ["KOY", "koy"] {
                    if let Some(p) = cmd_out(Command::new("secret-tool").args(["lookup", "application", app])) {
                        v.push(Key::Cbc(cbc_key(&p, 1)));
                    }
                }
                v.push(Key::Cbc(cbc_key("peanuts", 1)));
            } else if cfg!(windows) {
                if let Some(k) = windows_key(&self.user_data) {
                    v.push(Key::Gcm(k));
                }
            }
            v
        })
    }
    /// The plain value, when `stored` is a safeStorage blob (base64 of "v10…"/"v11…"); None otherwise.
    pub fn decrypt(&self, stored: &str) -> Option<String> {
        let raw = base64::engine::general_purpose::STANDARD.decode(stored.trim()).ok()?;
        if raw.len() < 4 || !(raw.starts_with(b"v10") || raw.starts_with(b"v11")) {
            return None;
        }
        let body = &raw[3..];
        for k in self.keys() {
            match k {
                Key::Cbc(key) => {
                    if let Some(s) = cbc_decrypt(key, body) {
                        return Some(s);
                    }
                }
                Key::Gcm(key) => {
                    use aes_gcm::aead::{Aead, KeyInit};
                    if body.len() < 12 + 16 {
                        continue;
                    }
                    let c = aes_gcm::Aes256Gcm::new(key.into());
                    if let Ok(p) = c.decrypt(aes_gcm::Nonce::from_slice(&body[..12]), &body[12..]) {
                        if let Ok(s) = String::from_utf8(p) {
                            return Some(s);
                        }
                    }
                }
            }
        }
        None
    }
}

/// Windows: the AES key Chromium keeps in "Local State", protected with DPAPI for this user.
fn windows_key(user_data: &Path) -> Option<[u8; 32]> {
    let state: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(user_data.join("Local State")).ok()?).ok()?;
    let enc = base64::engine::general_purpose::STANDARD.decode(state["os_crypt"]["encrypted_key"].as_str()?).ok()?;
    let blob = enc.strip_prefix(b"DPAPI")?;
    let b64 = base64::engine::general_purpose::STANDARD.encode(blob);
    let script = format!(
        "Add-Type -AssemblyName System.Security; [Convert]::ToBase64String([System.Security.Cryptography.ProtectedData]::Unprotect([Convert]::FromBase64String('{b64}'), $null, 'CurrentUser'))"
    );
    let out = cmd_out(Command::new("powershell.exe").args(["-NoProfile", "-NonInteractive", "-Command", &script]))?;
    let key = base64::engine::general_purpose::STANDARD.decode(out).ok()?;
    key.try_into().ok()
}

/// The file store as an Electron build left it: values safeStorage encrypted are decrypted on read; new values are
/// written plain into the (AES-GCM) file store.
pub struct LegacySecrets {
    pub file: Arc<FileSecretStore>,
    legacy: Legacy,
}
impl LegacySecrets {
    pub fn new(file: Arc<FileSecretStore>, electron_user_data: &Path) -> Self {
        Self { file, legacy: Legacy::new(electron_user_data) }
    }
}
impl SecretStore for LegacySecrets {
    fn set(&self, id: &str, secret: &str) -> anyhow::Result<()> {
        self.file.set(id, secret)
    }
    fn get(&self, id: &str) -> Option<String> {
        let v = self.file.get(id)?;
        Some(self.legacy.decrypt(&v).unwrap_or(v))
    }
    fn delete(&self, id: &str) {
        self.file.delete(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aes::cipher::BlockEncryptMut;
    type Enc = cbc::Encryptor<aes::Aes128>;
    #[test]
    fn reads_linux_v10() {
        let key = cbc_key("peanuts", 1);
        let iv = [b' '; 16];
        let mut buf = [0u8; 32];
        buf[..9].copy_from_slice(b"sk-secret");
        let ct = Enc::new(&key.into(), &iv.into()).encrypt_padded_mut::<Pkcs7>(&mut buf, 9).unwrap();
        let mut blob = b"v10".to_vec();
        blob.extend_from_slice(ct);
        let l = Legacy { user_data: PathBuf::new(), keys: OnceLock::from(vec![Key::Cbc(key)]) };
        assert_eq!(l.decrypt(&base64::engine::general_purpose::STANDARD.encode(blob)).as_deref(), Some("sk-secret"));
        assert_eq!(l.decrypt("plain-value"), None);
    }
}
