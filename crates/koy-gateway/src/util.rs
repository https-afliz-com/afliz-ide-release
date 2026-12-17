//! Small helpers shared by every module: times in the JS ISO format, character-safe string slicing, ids, regex macros.

use chrono::{DateTime, SecondsFormat, TimeZone, Utc};
use rand::RngCore;
use serde_json::Value;

/// A compiled `regex::Regex`, built once.
#[macro_export]
macro_rules! re {
    ($s:expr) => {{
        static RE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new($s).unwrap());
        &*RE
    }};
}

/// A compiled `fancy_regex::Regex` (look-around and back-references), built once.
#[macro_export]
macro_rules! fre {
    ($s:expr) => {{
        static RE: std::sync::LazyLock<fancy_regex::Regex> = std::sync::LazyLock::new(|| fancy_regex::Regex::new($s).unwrap());
        &*RE
    }};
}

/// `new Date().toISOString()`.
pub fn now_iso() -> String {
    iso(Utc::now())
}
pub fn iso(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::Millis, true)
}
pub fn iso_ms(ms: i64) -> String {
    iso(Utc.timestamp_millis_opt(ms).single().unwrap_or_else(Utc::now))
}
pub fn now_ms() -> i64 {
    Utc::now().timestamp_millis()
}
/// `Date.parse(s)` in milliseconds (NaN → None).
pub fn parse_ms(s: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(s).ok().map(|d| d.timestamp_millis())
}

/// The first `n` characters (JS `slice(0, n)` without splitting a character).
pub fn take(s: &str, n: usize) -> &str {
    match s.char_indices().nth(n) {
        Some((i, _)) => &s[..i],
        None => s,
    }
}
/// The last `n` characters (JS `slice(-n)`).
pub fn tail(s: &str, n: usize) -> &str {
    let count = s.chars().count();
    if count <= n {
        return s;
    }
    let skip = count - n;
    match s.char_indices().nth(skip) {
        Some((i, _)) => &s[i..],
        None => "",
    }
}
/// Characters `from..` (JS `slice(from)`).
pub fn skip(s: &str, from: usize) -> &str {
    match s.char_indices().nth(from) {
        Some((i, _)) => &s[i..],
        None => "",
    }
}
pub fn char_len(s: &str) -> usize {
    s.chars().count()
}

/// Random bytes as lowercase hex.
pub fn rand_hex(bytes: usize) -> String {
    let mut b = vec![0u8; bytes];
    rand::thread_rng().fill_bytes(&mut b);
    hex::encode(b)
}
/// Random bytes, base64url without padding (Node's `toString('base64url')`).
pub fn rand_b64url(bytes: usize) -> String {
    use base64::Engine;
    let mut b = vec![0u8; bytes];
    rand::thread_rng().fill_bytes(&mut b);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b)
}
pub fn uuid() -> String {
    uuid::Uuid::new_v4().to_string()
}

pub fn sha256_hex(s: &[u8]) -> String {
    use sha2::Digest;
    hex::encode(sha2::Sha256::digest(s))
}
pub fn sha1_hex(s: &[u8]) -> String {
    use sha1::Digest;
    hex::encode(sha1::Sha1::digest(s))
}

/// JS truthiness of a JSON value.
pub fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|f| f != 0.0 && !f.is_nan()).unwrap_or(false),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}
/// `String(v ?? '')` for JSON values.
pub fn js_str(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        other => other.to_string(),
    }
}
/// `v?.a?.b` with a dotted path.
pub fn at<'a>(v: &'a Value, path: &str) -> &'a Value {
    let mut cur = v;
    for k in path.split('.') {
        cur = match cur {
            Value::Object(m) => m.get(k).unwrap_or(&Value::Null),
            Value::Array(a) => k.parse::<usize>().ok().and_then(|i| a.get(i)).unwrap_or(&Value::Null),
            _ => &Value::Null,
        };
    }
    cur
}
pub fn at_str(v: &Value, path: &str) -> Option<String> {
    at(v, path).as_str().map(str::to_string)
}

/// Collapse runs of whitespace into one space (`s.replace(/\s+/g, ' ')`).
pub fn squash_ws(s: &str) -> String {
    crate::re!(r"\s+").replace_all(s, " ").into_owned()
}

/// `encodeURIComponent`.
pub fn enc(s: &str) -> String {
    const SET: &percent_encoding_set::AsciiSet = &percent_encoding_set::NON_ALPHANUMERIC
        .remove(b'-').remove(b'_').remove(b'.').remove(b'!').remove(b'~').remove(b'*').remove(b'\'').remove(b'(').remove(b')');
    percent_encoding_set::utf8_percent_encode(s, SET).to_string()
}

/// A tiny re-export of the percent-encoding machinery `url` depends on.
pub mod percent_encoding_set {
    pub use url::form_urlencoded;
    pub use percent_encoding::*;
}

/// `new URLSearchParams(pairs).toString()`.
pub fn query(pairs: &[(&str, String)]) -> String {
    let mut s = url::form_urlencoded::Serializer::new(String::new());
    for (k, v) in pairs {
        s.append_pair(k, v);
    }
    s.finish()
}

/// Upper-case the first character.
pub fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

/// `n === 1 ? '' : 's'`.
pub fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

/// The home folder as Node's `os.homedir()` has it (the KOY CLI's `~/.koy` is the same folder): `USERPROFILE` first on
/// Windows.
pub fn home_dir() -> std::path::PathBuf {
    #[cfg(windows)]
    if let Some(p) = std::env::var_os("USERPROFILE").filter(|p| !p.is_empty()) {
        return std::path::PathBuf::from(p);
    }
    dirs::home_dir().unwrap_or_else(|| std::path::PathBuf::from("."))
}

/// `fs.realpathSync(p)`, or `p` itself when it can't be resolved. On Windows it is `C:\…` like Node's, not `\\?\C:\…`
/// (`std::fs::canonicalize`): project state is found by a hash of this path, and the KOY CLI and older builds hash Node's.
pub fn real_path(p: &std::path::Path) -> std::path::PathBuf {
    dunce::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

/// A path as a string with `/` separators.
pub fn slash(p: &std::path::Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn slicing_is_char_safe() {
        assert_eq!(take("héllo", 2), "hé");
        assert_eq!(tail("héllo", 3), "llo");
        assert_eq!(skip("héllo", 1), "éllo");
        assert_eq!(take("ab", 5), "ab");
    }
    #[test]
    fn encodes_like_js() {
        assert_eq!(enc("a b/c?d=é"), "a%20b%2Fc%3Fd%3D%C3%A9");
        assert_eq!(enc("x-y_z.~*'()!"), "x-y_z.~*'()!");
    }
}

/// PATH as the user's terminal has it, plus the usual per-user tool folders. Apps opened from the Dock or Start menu get
/// a minimal PATH, so programs like `npx`, `uvx` or `claude` would not be found. Read once from the login shell.
pub fn login_path() -> String {
    static P: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    P.get_or_init(|| {
        let sep = if cfg!(windows) { ';' } else { ':' };
        let mut dirs: Vec<String> = vec![];
        let mut push = |d: String| {
            if !d.is_empty() && !dirs.contains(&d) {
                dirs.push(d);
            }
        };
        #[cfg(unix)]
        if let Ok(shell) = std::env::var("SHELL") {
            if let Ok(mut child) = std::process::Command::new(shell).args(["-lc", "printf %s \"$PATH\""]).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null()).spawn() {
                let t0 = std::time::Instant::now();
                while t0.elapsed() < std::time::Duration::from_secs(3) {
                    if let Ok(Some(_)) = child.try_wait() {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(30));
                }
                if child.try_wait().ok().flatten().is_some() {
                    let mut s = String::new();
                    if let Some(mut o) = child.stdout.take() {
                        let _ = std::io::Read::read_to_string(&mut o, &mut s);
                    }
                    s.split(sep).for_each(|d| push(d.to_string()));
                } else {
                    let _ = child.kill();
                }
            }
        }
        std::env::var("PATH").unwrap_or_default().split(sep).for_each(|d| push(d.to_string()));
        let home = home_dir();
        let extra: Vec<std::path::PathBuf> = if cfg!(windows) {
            let appdata = std::env::var_os("APPDATA").map(std::path::PathBuf::from).unwrap_or_else(|| home.join("AppData/Roaming"));
            vec![appdata.join("npm"), home.join(".local/bin"), home.join(".bun/bin")]
        } else {
            vec![home.join(".local/bin"), home.join(".claude/local"), "/opt/homebrew/bin".into(), "/usr/local/bin".into(), home.join(".npm-global/bin"), home.join(".bun/bin"), home.join(".volta/bin"), home.join(".cargo/bin")]
        };
        extra.into_iter().for_each(|d| push(d.to_string_lossy().into_owned()));
        dirs.join(&sep.to_string())
    })
    .clone()
}

/// A program on the login PATH (with Windows' .exe/.cmd extensions), as a full path.
pub fn which(name: &str) -> Option<std::path::PathBuf> {
    let p = std::path::Path::new(name);
    if p.is_absolute() {
        return p.is_file().then(|| p.to_path_buf());
    }
    let sep = if cfg!(windows) { ';' } else { ':' };
    let exts: &[&str] = if cfg!(windows) && p.extension().is_none() { &["exe", "cmd", "bat"] } else { &[""] };
    for d in login_path().split(sep).filter(|d| !d.is_empty()) {
        for e in exts {
            let c = if e.is_empty() { std::path::Path::new(d).join(name) } else { std::path::Path::new(d).join(format!("{name}.{e}")) };
            if c.is_file() {
                return Some(c);
            }
        }
    }
    None
}
