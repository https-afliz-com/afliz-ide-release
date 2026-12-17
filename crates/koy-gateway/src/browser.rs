//! The Browser connector: agents with `web:read` read public web pages and search the web through the browser installed
//! on this computer — Chrome, Edge, Brave or Chromium — headless with a fresh, empty profile each time. Only http(s)
//! pages on the public internet: nothing on this computer or the local network. Pages are untrusted text.

use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::io::AsyncReadExt;

fn candidates(platform: &str) -> Vec<PathBuf> {
    match platform {
        "darwin" => [
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
            "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
            "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
            "/Applications/Chromium.app/Contents/MacOS/Chromium",
        ]
        .iter()
        .map(PathBuf::from)
        .collect(),
        "win32" => ["PROGRAMFILES", "PROGRAMFILES(X86)", "LOCALAPPDATA"]
            .iter()
            .filter_map(|v| std::env::var(v).ok())
            .flat_map(|base| {
                let b = PathBuf::from(base);
                vec![b.join("Google/Chrome/Application/chrome.exe"), b.join("Microsoft/Edge/Application/msedge.exe"), b.join("BraveSoftware/Brave-Browser/Application/brave.exe")]
            })
            .collect(),
        _ => ["/usr/bin/google-chrome", "/usr/bin/google-chrome-stable", "/usr/bin/microsoft-edge", "/usr/bin/brave-browser", "/usr/bin/chromium", "/usr/bin/chromium-browser", "/snap/bin/chromium"]
            .iter()
            .map(PathBuf::from)
            .collect(),
    }
}

/// The browser program to use: the one set in Connections → Browser, else the first installed one.
pub fn find_browser(platform: &str, override_path: Option<&str>) -> Option<String> {
    if let Some(o) = override_path.filter(|o| !o.is_empty()) {
        return Path::new(o).exists().then(|| o.to_string());
    }
    candidates(platform).into_iter().find(|p| p.exists()).map(|p| p.to_string_lossy().into_owned())
}

/// Its name and version (the connector's check).
pub async fn browser_version(bin: &str) -> Result<String, String> {
    let mut c = tokio::process::Command::new(bin);
    c.arg("--version").kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_secs(15), c.output()).await.map_err(|_| "timed out".to_string())?.map_err(|e| e.to_string())?;
    let v = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if v.is_empty() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(err.lines().next().map(|l| crate::util::take(l, 200).to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| {
            format!("{} didn't report a version", Path::new(bin).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default())
        }));
    }
    Ok(v)
}

fn is_private(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            let o = v.octets();
            o[0] == 0 || o[0] == 10 || o[0] == 127 || (o[0] == 169 && o[1] == 254) || (o[0] == 172 && (16..=31).contains(&o[1])) || (o[0] == 192 && o[1] == 168) || (o[0] == 100 && (64..=127).contains(&o[1]))
        }
        IpAddr::V6(v) => {
            if let Some(m) = v.to_ipv4_mapped() {
                return is_private(&IpAddr::V4(m));
            }
            let s = v.segments();
            v.is_loopback() || v.is_unspecified() || (s[0] & 0xfe00) == 0xfc00 || (s[0] & 0xffc0) == 0xfe80
        }
    }
}

/// Only public http(s) pages: no files, no localhost, nothing on the local network (checked after DNS too).
pub async fn check_url(raw: &str) -> Result<url::Url, String> {
    check_url_with(raw, |host| async move { tokio::net::lookup_host((host.as_str(), 80)).await.map(|a| a.map(|x| x.ip()).collect()).map_err(|_| format!("can't find {host}")) }).await
}
/// `check_url` with the DNS lookup given (tests).
pub async fn check_url_with<F, Fut>(raw: &str, lookup: F) -> Result<url::Url, String>
where
    F: FnOnce(String) -> Fut,
    Fut: std::future::Future<Output = Result<Vec<IpAddr>, String>>,
{
    let u = url::Url::parse(raw).map_err(|_| format!("\"{}\" isn't a web address", crate::util::take(raw, 80)))?;
    if !matches!(u.scheme(), "http" | "https") {
        return Err("only http and https pages".into());
    }
    let host = u.host_str().unwrap_or("").trim_start_matches('[').trim_end_matches(']').to_string();
    if crate::re!(r"(?i)^(localhost|.*\.local|.*\.localhost|.*\.internal)$").is_match(&host) {
        return Err(format!("{host} is on this computer or your network"));
    }
    let ips: Vec<IpAddr> = match host.parse::<IpAddr>() {
        Ok(ip) => vec![ip],
        Err(_) => lookup(host.clone()).await?,
    };
    if ips.iter().any(is_private) {
        return Err(format!("{host} is on this computer or your network"));
    }
    Ok(u)
}

/// HTML → readable text: scripts, styles and markup dropped, links kept as "text (url)".
pub fn html_to_text(html: &str, base: Option<&str>) -> String {
    let abs = |h: &str| base.and_then(|b| url::Url::parse(b).ok()).and_then(|b| b.join(h).ok()).map(|u| u.to_string()).unwrap_or_else(|| h.to_string());
    let mut s = html.to_string();
    for tag in ["script", "style", "noscript", "svg", "template"] {
        let re = regex::Regex::new(&format!(r"(?is)<{tag}[\s\S]*?</{tag}>")).unwrap();
        s = re.replace_all(&s, " ").into_owned();
    }
    s = crate::re!(r##"(?is)<a\b[^>]*href="([^"#][^"]*)"[^>]*>([\s\S]*?)</a>"##)
        .replace_all(&s, |c: &regex::Captures| {
            let txt = crate::re!(r"<[^>]+>").replace_all(&c[2], "").trim().to_string();
            if txt.is_empty() { String::new() } else { format!("{txt} ({})", abs(&c[1])) }
        })
        .into_owned();
    s = crate::re!(r"(?i)<(br|/p|/div|/li|/h[1-6]|/tr|/section|/article)\b[^>]*>").replace_all(&s, "\n").into_owned();
    s = crate::re!(r"(?i)<li\b[^>]*>").replace_all(&s, "\n- ").into_owned();
    s = crate::re!(r"(?i)<h([1-6])\b[^>]*>").replace_all(&s, |c: &regex::Captures| format!("\n{} ", "#".repeat(c[1].parse().unwrap_or(1)))).into_owned();
    s = crate::re!(r"<[^>]+>").replace_all(&s, " ").into_owned();
    s = s.replace("&nbsp;", " ").replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'").replace("&#x27;", "'");
    s = crate::re!(r"[ \t]+").replace_all(&s, " ").into_owned();
    s = crate::re!(r"\n\s*\n\s*\n+").replace_all(&s, "\n\n").into_owned();
    s.trim().to_string()
}

/// The page's DOM from the browser (stopped as soon as the document is complete, or at the time limit).
async fn dump_dom(bin: &str, url: &str, profile: &Path, ms: u64) -> Result<String, String> {
    let mut c = tokio::process::Command::new(bin);
    c.args([
        "--headless=new", "--disable-gpu", "--no-first-run", "--no-default-browser-check", "--disable-extensions", "--disable-sync", "--mute-audio",
        &format!("--user-data-dir={}", profile.display()), "--virtual-time-budget=5000", "--dump-dom", url,
    ])
    .stdin(std::process::Stdio::null())
    .stdout(std::process::Stdio::piped())
    .stderr(std::process::Stdio::null())
    .kill_on_drop(true);
    #[cfg(unix)]
    c.process_group(0);
    let mut child = c.spawn().map_err(|e| e.to_string())?;
    let pid = child.id();
    let mut out = child.stdout.take().unwrap();
    let mut html = String::new();
    let read = async {
        let mut buf = vec![0u8; 65536];
        loop {
            match out.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    html.push_str(&String::from_utf8_lossy(&buf[..n]));
                    if html.len() > 8 * 1024 * 1024 || crate::re!(r"(?i)</html>\s*$").is_match(&html) {
                        break;
                    }
                }
            }
        }
    };
    let _ = tokio::time::timeout(Duration::from_millis(ms), read).await;
    #[cfg(unix)]
    if let Some(p) = pid {
        unsafe {
            libc::kill(-(p as i32), libc::SIGKILL);
        }
    }
    let _ = child.kill().await;
    if html.is_empty() {
        return Err(format!("the browser returned nothing for {url} within {}s", ms / 1000));
    }
    Ok(html)
}

/// Read one page with the browser (headless, empty profile); its text, at most `max` characters.
pub async fn read_page(raw: &str, bin: &str, max: usize) -> Result<String, String> {
    let u = check_url(raw).await?;
    read_checked(u, bin, max).await
}
async fn read_checked(u: url::Url, bin: &str, max: usize) -> Result<String, String> {
    let profile = std::env::temp_dir().join(format!("koy-browser-{}", crate::util::rand_hex(6)));
    let _ = std::fs::create_dir_all(&profile);
    let r = dump_dom(bin, u.as_str(), &profile, 30_000).await;
    let _ = std::fs::remove_dir_all(&profile);
    let text = crate::redact::redact_secrets(&html_to_text(&r?, Some(u.as_str())));
    let n = text.chars().count();
    Ok(if n > max { format!("{}\n…(truncated, {n} chars)", crate::util::take(&text, max)) } else if text.is_empty() { "(empty page)".into() } else { text })
}

pub fn search_url(query: &str) -> String {
    format!("https://hn.algolia.com/api/v1/search?tags=story&hitsPerPage=12&query={}", crate::util::enc(crate::util::take(query.trim(), 200)))
}
/// Search results as numbered lines: title — link (date, points, discussion).
pub fn format_hits(query: &str, j: &serde_json::Value) -> String {
    let q = crate::util::take(query.trim(), 200);
    let hits = j["hits"].as_array().cloned().unwrap_or_default();
    if hits.is_empty() {
        return format!("No results for \"{q}\". Try other words, or read_page a known source (release notes, docs, a changelog).");
    }
    hits.iter()
        .enumerate()
        .map(|(i, h)| {
            let id = crate::util::js_str(&h["objectID"]);
            format!(
                "{}. {} — {} ({}, {} points, discussion: https://news.ycombinator.com/item?id={id})",
                i + 1,
                crate::redact::redact_secrets(h["title"].as_str().unwrap_or("(untitled)")),
                h["url"].as_str().map(str::to_string).unwrap_or_else(|| format!("https://news.ycombinator.com/item?id={id}")),
                h["created_at"].as_str().map(|s| crate::util::take(s, 10).to_string()).unwrap_or_else(|| "?".into()),
                h["points"].as_i64().unwrap_or(0)
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}
/// Search: Hacker News stories and discussions (Algolia's public API, made for automated use) — titles, links, dates.
pub async fn search(query: &str) -> Result<String, String> {
    let r = crate::llm::HTTP.get(search_url(query)).timeout(Duration::from_secs(20)).send().await.map_err(|e| e.to_string())?;
    if !r.status().is_success() {
        return Err(format!("search failed ({})", r.status().as_u16()));
    }
    let j: serde_json::Value = r.json().await.map_err(|e| e.to_string())?;
    Ok(format_hits(query, &j))
}

#[cfg(test)]
mod tests {
    use super::*;
    async fn public(_: String) -> Result<Vec<IpAddr>, String> {
        Ok(vec!["93.184.216.34".parse().unwrap()])
    }
    #[tokio::test]
    async fn reads_only_public_pages() {
        assert!(check_url_with("file:///etc/passwd", public).await.unwrap_err().contains("only http and https"));
        assert!(check_url_with("http://localhost:4317/api", public).await.unwrap_err().contains("this computer or your network"));
        for u in ["http://127.0.0.1/", "http://[::1]/", "http://192.168.1.10/"] {
            assert!(check_url_with(u, public).await.unwrap_err().contains("this computer"), "{u}");
        }
        let lan = |_| async { Ok(vec!["10.0.0.5".parse().unwrap()]) };
        assert!(check_url_with("https://rebind.example/", lan).await.unwrap_err().contains("this computer or your network"));
        assert!(check_url_with("https://example.com/a?b=1", public).await.is_ok());
    }
    #[test]
    fn pages_become_text() {
        let t = html_to_text(r#"<html><head><style>p{}</style><script>evil()</script></head><body><h2>News</h2><p>Electron 33 &amp; Node 22</p><ul><li><a href="/r/33">Release notes</a></li></ul></body></html>"#, Some("https://example.com/x"));
        assert!(t.contains("## News") && t.contains("Electron 33 & Node 22") && t.contains("- Release notes (https://example.com/r/33)"), "{t}");
        assert!(!t.contains("evil") && !t.contains("p{}"));
    }
    #[test]
    fn searches_and_lists_titles_and_links() {
        assert!(regex::Regex::new(r"^https://hn\.algolia\.com/api/v1/search\?.*query=electron%2033").unwrap().is_match(&search_url("electron 33")));
        let j = serde_json::json!({ "hits": [{ "title": "Electron 33 released", "url": "https://www.electronjs.org/blog/electron-33-0", "objectID": "41", "points": 210, "created_at": "2026-09-01T00:00:00Z" }] });
        assert_eq!(format_hits("electron 33", &j), "1. Electron 33 released — https://www.electronjs.org/blog/electron-33-0 (2026-09-01, 210 points, discussion: https://news.ycombinator.com/item?id=41)");
        assert!(format_hits("nothing", &serde_json::json!({ "hits": [] })).contains("No results"));
    }
    #[cfg(unix)]
    #[tokio::test]
    async fn reads_a_page_headless_with_a_fresh_profile() {
        let dir = std::env::temp_dir().join(format!("koy-fake-browser-{}", crate::util::rand_hex(6)));
        std::fs::create_dir_all(&dir).unwrap();
        let bin = dir.join("chrome");
        std::fs::write(&bin, "#!/bin/sh\ncase \"$*\" in *--version*) echo \"Chromium 130.0\";; *) echo \"$*\" > \"$(dirname \"$0\")/args\"; echo \"<p>Hello from the web</p>\";; esac\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let u = check_url_with("https://example.com/", public).await.unwrap();
        assert_eq!(read_checked(u, bin.to_str().unwrap(), 10_000).await.unwrap(), "Hello from the web");
        let args = std::fs::read_to_string(dir.join("args")).unwrap();
        assert!(args.contains("--headless=new") && regex::Regex::new(r"--user-data-dir=\S*koy-browser-").unwrap().is_match(&args) && args.contains("--dump-dom https://example.com/"), "{args}");
        let _ = std::fs::remove_dir_all(dir);
    }
}
