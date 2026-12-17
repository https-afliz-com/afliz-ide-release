//! Afliz signatures: documents signed with Afliz's private Ed25519 key (kept by Afliz) and checked here with the public
//! keys built into KOY. `afliz-business` unlocks Afliz's internal agents on a developer's computer; `license` is a paid
//! plan's licence. Format: base64url(JSON payload) "." base64url(Ed25519 signature of that first part).

use crate::config::{Config, KoyEnv};
use base64::Engine;
use ed25519_dalek::pkcs8::DecodePublicKey;
use ed25519_dalek::{Signature as EdSig, Verifier, VerifyingKey};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Debug, Clone, Deserialize)]
pub struct AflizKey {
    pub kinds: Vec<String>,
    pub pem: String,
}
pub static AFLIZ_KEYS: std::sync::LazyLock<Vec<AflizKey>> = std::sync::LazyLock::new(|| serde_json::from_str(include_str!("../data/afliz-keys.json")).unwrap());

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SignedDoc {
    pub v: i64,
    pub kind: String,
    pub sub: String,
    pub iat: i64,
    pub exp: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scopes: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub features: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    // Added by the account portal (PRD-003 §8); older licences have none of these.
    /// Where the plan comes from: org, partner, personal, trial or free.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// The organization that provides the seat: { id, name, role[, partner] }.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub org: Option<serde_json::Value>,
    /// The organization's app policy: { providers, byok, usageSharing, connections, subagents, minVersion }.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
    /// Why the licence is Free although the account has a paid seat: device-limit or device-signed-out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice: Option<String>,
}

pub type Verified = Result<SignedDoc, String>;

fn b64url(s: &str) -> Option<Vec<u8>> {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(s.trim_end_matches('=')).ok()
}

/// A valid signature from an Afliz key allowed to sign this kind of document (business signature or licence).
pub fn verify_doc(token: Option<&str>, keys: &[AflizKey], now_ms: i64) -> Verified {
    let t = token.unwrap_or("").trim();
    let mut parts = t.split('.');
    let (Some(body), Some(sig)) = (parts.next().filter(|b| !b.is_empty()), parts.next().filter(|s| !s.is_empty())) else { return Err("no signature".into()) };
    let doc: SignedDoc = match b64url(body).and_then(|b| serde_json::from_slice(&b).ok()) {
        Some(d) => d,
        None => return Err("unreadable".into()),
    };
    let sig_bytes = b64url(sig).unwrap_or_default();
    let signed = keys.iter().any(|k| {
        if !k.kinds.contains(&doc.kind) {
            return false;
        }
        let Ok(vk) = VerifyingKey::from_public_key_pem(&k.pem) else { return false };
        let Ok(s) = EdSig::from_slice(&sig_bytes) else { return false };
        vk.verify(body.as_bytes(), &s).is_ok()
    });
    if !signed {
        return Err("the signature is not Afliz's".into());
    }
    if doc.v != 1 {
        return Err("unknown version".into());
    }
    if doc.exp * 1000 < now_ms {
        return Err(format!("expired on {}", crate::util::take(&crate::util::iso_ms(doc.exp * 1000), 10)));
    }
    Ok(doc)
}

/// Where the Afliz developer signature is read from: AFLIZ_SIGNATURE, else ~/.afliz/signature.
pub fn signature_file() -> std::path::PathBuf {
    crate::util::home_dir().join(".afliz").join("signature")
}

pub struct Signature {
    pub keys: Vec<AflizKey>,
    cache: Mutex<Option<(i64, Verified)>>,
}

impl Signature {
    /// Development and tests may also trust a test key (KOY_TEST_PUBLIC_KEY); a production build trusts only Afliz's.
    pub fn new(cfg: &Config) -> Self {
        let mut keys = AFLIZ_KEYS.clone();
        if cfg.env != KoyEnv::Production {
            if let Ok(pem) = std::env::var("KOY_TEST_PUBLIC_KEY") {
                if !pem.is_empty() {
                    keys.push(AflizKey { kinds: vec!["afliz-business".into(), "license".into()], pem });
                }
            }
        }
        Self { keys, cache: Mutex::new(None) }
    }
    fn read() -> Option<String> {
        match std::env::var("AFLIZ_SIGNATURE") {
            Ok(v) => Some(v),
            Err(_) => std::fs::read_to_string(signature_file()).ok(),
        }
    }
    /// The developer signature (checked at most once a minute).
    pub fn current(&self) -> Verified {
        let now = crate::util::now_ms();
        if let Some((at, v)) = self.cache.lock().as_ref() {
            if now - at < 60_000 {
                return v.clone();
            }
        }
        let v = match verify_doc(Self::read().as_deref(), &self.keys, now) {
            Ok(d) if d.kind != "afliz-business" => Err("not an Afliz business signature".into()),
            other => other,
        };
        *self.cache.lock() = Some((now, v.clone()));
        v
    }
    pub fn has(&self, scope: &str) -> bool {
        self.current().is_ok_and(|d| d.scopes.unwrap_or_default().iter().any(|s| s == scope))
    }
    pub fn status(&self) -> Value {
        match self.current() {
            Ok(d) => json!({ "signed": true, "sub": d.sub, "scopes": d.scopes.unwrap_or_default(), "expires": crate::util::iso_ms(d.exp * 1000) }),
            Err(reason) => json!({ "signed": false, "reason": reason }),
        }
    }
    pub fn reset(&self) {
        *self.cache.lock() = None;
    }
}

/// The agents only the Afliz developer signature unlocks, and the scope each needs.
pub fn signed_agent_scope(key: &str) -> Option<&'static str> {
    match key {
        "research" => Some("research"),
        "analytics" => Some("analytics"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_unsigned_and_garbage() {
        assert_eq!(verify_doc(None, &AFLIZ_KEYS, 0).unwrap_err(), "no signature");
        assert_eq!(verify_doc(Some("x.y"), &AFLIZ_KEYS, 0).unwrap_err(), "unreadable");
        let body = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(br#"{"v":1,"kind":"license","sub":"a","iat":0,"exp":9999999999}"#);
        assert_eq!(verify_doc(Some(&format!("{body}.AAAA")), &AFLIZ_KEYS, 0).unwrap_err(), "the signature is not Afliz's");
    }
    use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
    use ed25519_dalek::pkcs8::EncodePublicKey;
    use ed25519_dalek::{Signer, SigningKey};
    fn pair() -> (SigningKey, String) {
        let mut seed = [0u8; 32];
        rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut seed);
        let k = SigningKey::from_bytes(&seed);
        let pem = k.verifying_key().to_public_key_pem(Default::default()).unwrap();
        (k, pem)
    }
    fn sign(doc: &SignedDoc, k: &SigningKey) -> String {
        let body = B64.encode(serde_json::to_vec(doc).unwrap());
        format!("{body}.{}", B64.encode(k.sign(body.as_bytes()).to_bytes()))
    }
    fn docs() -> (SignedDoc, SignedDoc) {
        let now = chrono::Utc::now().timestamp();
        let business = SignedDoc { v: 1, kind: "afliz-business".into(), sub: "dev".into(), iat: now, exp: now + 3600, scopes: Some(vec!["research".into()]), ..Default::default() };
        let licence = SignedDoc { v: 1, kind: "license".into(), sub: "u1".into(), iat: now, exp: now + 3600, plan: Some("pro".into()), features: Some(vec!["subagents".into()]), ..Default::default() };
        (business, licence)
    }
    #[test]
    fn each_key_signs_only_its_kinds() {
        let (dev, dev_pem) = pair();
        let (lic, lic_pem) = pair();
        let keys = vec![AflizKey { kinds: vec!["afliz-business".into(), "license".into()], pem: dev_pem }, AflizKey { kinds: vec!["license".into()], pem: lic_pem }];
        let (business, licence) = docs();
        let now = crate::util::now_ms();
        assert!(verify_doc(Some(&sign(&business, &dev)), &keys, now).is_ok());
        assert!(verify_doc(Some(&sign(&licence, &lic)), &keys, now).is_ok());
        assert!(verify_doc(Some(&sign(&licence, &dev)), &keys, now).is_ok());
        assert!(verify_doc(Some(&sign(&business, &lic)), &keys, now).unwrap_err().contains("not Afliz's"));
    }
    #[test]
    fn refuses_tampering_other_keys_and_expired() {
        let (lic, lic_pem) = pair();
        let keys = vec![AflizKey { kinds: vec!["license".into()], pem: lic_pem }];
        let (_, licence) = docs();
        let now = crate::util::now_ms();
        let t = sign(&licence, &lic);
        let sig = t.split('.').nth(1).unwrap();
        let more = SignedDoc { features: Some(vec!["subagents".into(), "access-tokens".into()]), ..licence.clone() };
        assert!(verify_doc(Some(&format!("{}.{sig}", B64.encode(serde_json::to_vec(&more).unwrap()))), &keys, now).is_err());
        assert!(verify_doc(Some(&sign(&licence, &pair().0)), &keys, now).is_err());
        let old = SignedDoc { exp: now / 1000 - 10, ..licence };
        assert!(verify_doc(Some(&sign(&old, &lic)), &keys, now).unwrap_err().contains("expired"));
        assert!(verify_doc(Some("garbage"), &keys, now).is_err());
    }
    #[test]
    fn reads_the_portal_fields_and_older_licences() {
        let (lic, lic_pem) = pair();
        let keys = vec![AflizKey { kinds: vec!["license".into()], pem: lic_pem }];
        let (_, licence) = docs();
        let now = crate::util::now_ms();
        assert!(verify_doc(Some(&sign(&licence, &lic)), &keys, now).unwrap().org.is_none());
        let portal = SignedDoc { source: Some("org".into()), org: Some(serde_json::json!({ "id": "o1", "name": "Acme", "role": "Member" })), locale: Some("vi".into()), notice: Some("device-limit".into()), ..licence };
        let d = verify_doc(Some(&sign(&portal, &lic)), &keys, now).unwrap();
        assert_eq!((d.source.as_deref(), d.org.unwrap()["name"].as_str(), d.locale.as_deref(), d.notice.as_deref()), (Some("org"), Some("Acme"), Some("vi"), Some("device-limit")));
    }
}
