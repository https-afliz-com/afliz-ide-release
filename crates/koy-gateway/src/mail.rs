//! The user's own mail app, driven locally — nothing is sent to KOY or any server of ours:
//!   macOS  Apple Mail via AppleScript (read inbox, send)
//!   Windows Outlook desktop via COM from PowerShell (read inbox, send)
//!   Linux  the default mail client via xdg-email (compose window only)
//!   file   a mailbox in the data folder: sandbox and tests only
//! Untrusted values (addresses, subject, body, ids) are passed as arguments / environment variables, never spliced into
//! script text.

use crate::config::MailDriverKind;
use crate::context::Ctx;
use crate::errors::{bad_request, conflict, not_found, ApiResult};
use crate::events::EventMeta;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use tokio::io::AsyncWriteExt;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Driver {
    Mac,
    Win,
    Linux,
    File,
}

pub struct MailService {
    driver: Driver,
    platform: &'static str,
    dir: PathBuf,
}

const US: char = '\u{1f}';
const RS: char = '\u{1e}';

async fn exec(cmd: &str, args: &[&str], input: Option<&str>, env: &[(&str, &str)], timeout_ms: u64) -> Result<String, String> {
    let mut c = tokio::process::Command::new(cmd);
    c.args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    for (k, v) in env {
        c.env(k, v);
    }
    let mut child = c.spawn().map_err(|e| e.to_string())?;
    if let Some(mut stdin) = child.stdin.take() {
        if let Some(i) = input {
            let _ = stdin.write_all(i.as_bytes()).await;
        }
    }
    let out = tokio::time::timeout(std::time::Duration::from_millis(timeout_ms), child.wait_with_output()).await.map_err(|_| format!("{cmd} timed out"))?.map_err(|e| e.to_string())?;
    if !out.status.success() {
        let e = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if e.is_empty() { format!("{cmd} exited {}", out.status.code().unwrap_or(1)) } else { e });
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

const AS_HEADER: &str = "set US to (ASCII character 31)\nset RS to (ASCII character 30)\n";
fn as_inbox() -> String {
    format!(
        r#"on run argv
  {AS_HEADER}
  set lim to (item 1 of argv) as integer
  tell application "Mail"
    set n to count of messages of inbox
    if n > lim then set n to lim
    if n = 0 then return ""
    set msgs to messages 1 thru n of inbox
    set out to ""
    repeat with m in msgs
      set c to ""
      try
        set c to content of m
        if (length of c) > 200 then set c to text 1 thru 200 of c
      end try
      set out to out & (message id of m) & US & (sender of m) & US & (subject of m) & US & ((date received of m) as «class isot» as string) & US & ((read status of m) as string) & US & c & RS
    end repeat
    return out
  end tell
end run"#
    )
}
fn as_read() -> String {
    format!(
        r#"on run argv
  {AS_HEADER}
  set mid to item 1 of argv
  tell application "Mail"
    set m to first message of inbox whose message id is mid
    set tos to ""
    repeat with r in to recipients of m
      set tos to tos & (address of r) & ", "
    end repeat
    return (message id of m) & US & (sender of m) & US & (subject of m) & US & ((date received of m) as «class isot» as string) & US & ((read status of m) as string) & US & tos & US & (content of m)
  end tell
end run"#
    )
}
const AS_SEND: &str = r#"on run argv
  set toList to item 1 of argv
  set subj to item 2 of argv
  set bodyText to item 3 of argv
  set fromAcct to item 4 of argv
  tell application "Mail"
    set m to make new outgoing message with properties {subject:subj, content:bodyText, visible:false}
    set AppleScript's text item delimiters to ","
    repeat with addr in text items of toList
      tell m to make new to recipient at end of to recipients with properties {address:(addr as string)}
    end repeat
    set AppleScript's text item delimiters to ""
    if fromAcct is not "" then set sender of m to fromAcct
    if (count of argv) > 4 then
      set attachPath to item 5 of argv
      if attachPath is not "" then
        tell content of m to make new attachment with properties {file name:((POSIX file attachPath) as alias)} at after last paragraph
        delay 1
      end if
    end if
    send m
  end tell
  return "sent"
end run"#;
const AS_ACCOUNTS: &str = r#"tell application "Mail" to get name of every account"#;

fn mac_error(e: String) -> String {
    if crate::re!(r"(?i)-1743|Not authorized").is_match(&e) {
        return "KOY is not allowed to control Mail — allow it in System Settings → Privacy & Security → Automation, then try again".into();
    }
    if crate::re!(r"(?i)-1728|Can.t get").is_match(&e) {
        return "That message is no longer in the inbox".into();
    }
    e
}
async fn apple_script(script: &str, args: &[&str], timeout_ms: u64) -> Result<String, String> {
    let mut a = vec!["-"];
    a.extend_from_slice(args);
    exec("osascript", &a, Some(script), &[], timeout_ms).await.map_err(mac_error)
}
fn summary(f: &[&str]) -> Value {
    let g = |i: usize| f.get(i).copied().unwrap_or("");
    json!({ "id": g(0), "from": g(1), "subject": g(2), "date": if g(3).is_empty() { Value::Null } else { json!(g(3)) }, "unread": g(4) == "false",
        "snippet": crate::util::squash_ws(g(5)).trim() })
}

const PS_PRELUDE: &str = "$ErrorActionPreference='Stop'; $o = New-Object -ComObject Outlook.Application; $ns = $o.GetNamespace('MAPI');";
async fn ps(script: &str, env: &[(&str, &str)]) -> Result<String, String> {
    exec("powershell.exe", &["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", &format!("{PS_PRELUDE} {script}")], None, env, 90_000)
        .await
        .map_err(|e| if crate::re!(r"(?i)80040154|Class not registered").is_match(&e) { "Outlook desktop is not installed".into() } else { e })
}

impl MailService {
    pub fn new(kind: MailDriverKind, platform: &'static str, data_dir: &Path) -> Self {
        let driver = match kind {
            MailDriverKind::File => Driver::File,
            MailDriverKind::Os => match platform {
                "darwin" => Driver::Mac,
                "win32" => Driver::Win,
                _ => Driver::Linux,
            },
        };
        Self { driver, platform, dir: data_dir.join("mail") }
    }
    pub fn client(&self) -> &'static str {
        match self.driver {
            Driver::Mac => "Apple Mail",
            Driver::Win => "Outlook",
            Driver::Linux => "default mail client",
            Driver::File => "Sandbox mailbox",
        }
    }
    fn can_read(&self) -> bool {
        self.driver != Driver::Linux
    }
    fn can_send_directly(&self) -> bool {
        self.driver != Driver::Linux
    }

    // ── the sandbox mailbox (KOY_MAIL_DRIVER=file) ──
    fn load(&self) -> Vec<Value> {
        let inbox = self.dir.join("inbox.json");
        if !inbox.exists() {
            let _ = std::fs::create_dir_all(&self.dir);
            let iso = |min: i64| crate::util::iso_ms(crate::util::now_ms() - min * 60_000);
            let demo = json!([
                { "id": "<sandbox-1@koy.local>", "from": "Ana Reviewer <ana@example.com>", "to": "you@example.com", "subject": "Review of the math module", "date": iso(5), "unread": true, "snippet": "", "body": "Hi! Could you add multiply() next to add() in src/math.js? Thanks, Ana" },
                { "id": "<sandbox-2@koy.local>", "from": "CI <ci@example.com>", "to": "you@example.com", "subject": "Build passed", "date": iso(60), "unread": false, "snippet": "", "body": "All checks passed on main." },
            ]);
            let _ = std::fs::write(&inbox, serde_json::to_string_pretty(&demo).unwrap());
        }
        std::fs::read_to_string(&inbox).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }

    async fn verify_driver(&self) -> Result<String, String> {
        match self.driver {
            Driver::File => Ok(format!("Sandbox mailbox · {} messages", self.load().len())),
            Driver::Mac => {
                let accounts = apple_script(AS_ACCOUNTS, &[], 90_000).await?; // first call shows macOS's Automation prompt
                let accounts = accounts.trim();
                if accounts.is_empty() {
                    return Err("Apple Mail has no accounts — add one in Mail → Settings → Accounts".into());
                }
                Ok(format!("Apple Mail · {accounts}"))
            }
            Driver::Win => {
                let r = ps("($ns.Accounts | ForEach-Object { $_.SmtpAddress }) -join ', '", &[]).await?;
                if r.trim().is_empty() {
                    return Err("Outlook has no accounts configured".into());
                }
                Ok(format!("Outlook · {}", r.trim()))
            }
            Driver::Linux => {
                exec("xdg-email", &["--version"], None, &[], 10_000).await.map_err(|_| "xdg-email not found — install xdg-utils".to_string())?;
                Ok("Default mail client (compose only)".into())
            }
        }
    }
    async fn inbox_driver(&self, limit: usize) -> Result<Vec<Value>, String> {
        match self.driver {
            Driver::File => Ok(self
                .load()
                .into_iter()
                .take(limit)
                .map(|mut m| {
                    let body = crate::util::js_str(&m["body"]);
                    let o = m.as_object_mut().unwrap();
                    o.remove("to");
                    o.remove("body");
                    o.insert("snippet".into(), json!(crate::util::take(&body, 200)));
                    m
                })
                .collect()),
            Driver::Mac => {
                let raw = apple_script(&as_inbox(), &[&limit.to_string()], 60_000).await?;
                Ok(raw.split(RS).filter(|r| !r.trim().is_empty()).map(|r| summary(&r.split(US).collect::<Vec<_>>())).collect())
            }
            Driver::Win => {
                let n = limit.to_string();
                let j = ps("$items = $ns.GetDefaultFolder(6).Items; $items.Sort('[ReceivedTime]', $true); $n = [int]$env:KOY_N; $i = 0; $out = @();
      foreach ($m in $items) { if ($i -ge $n) { break }; $b = [string]$m.Body;
        $out += [pscustomobject]@{ id = $m.EntryID; from = \"$($m.SenderName) <$($m.SenderEmailAddress)>\"; subject = [string]$m.Subject; date = $m.ReceivedTime.ToString('o'); unread = [bool]$m.UnRead; snippet = $b.Substring(0, [Math]::Min(200, $b.Length)) }; $i++ }
      ConvertTo-Json -InputObject @($out) -Compress", &[("KOY_N", &n)]).await?;
                let list: Vec<Value> = serde_json::from_str(if j.trim().is_empty() { "[]" } else { &j }).map_err(|e| e.to_string())?;
                Ok(list
                    .into_iter()
                    .map(|mut m| {
                        let s = crate::util::squash_ws(&crate::util::js_str(&m["snippet"])).trim().to_string();
                        m["snippet"] = json!(s);
                        m
                    })
                    .collect())
            }
            Driver::Linux => Err("Reading mail is not available on Linux — there is no standard way to script mail clients".into()),
        }
    }
    async fn read_driver(&self, id: &str) -> Result<Value, String> {
        match self.driver {
            Driver::File => {
                let mut m = self.load().into_iter().find(|m| m["id"] == id).ok_or("That message is no longer in the inbox")?;
                m["snippet"] = json!("");
                Ok(m)
            }
            Driver::Mac => {
                let out = apple_script(&as_read(), &[id], 60_000).await?;
                let f: Vec<&str> = out.split(US).collect();
                let mut m = summary(&f);
                m["to"] = json!(crate::re!(r",\s*$").replace(f.get(5).copied().unwrap_or(""), "").into_owned());
                m["body"] = json!(f.get(6..).map(|x| x.join(&US.to_string())).unwrap_or_default());
                m["snippet"] = json!("");
                Ok(m)
            }
            Driver::Win => {
                let j = ps("$m = $ns.GetItemFromID($env:KOY_ID); [pscustomobject]@{ id = $m.EntryID; from = \"$($m.SenderName) <$($m.SenderEmailAddress)>\"; to = [string]$m.To; subject = [string]$m.Subject; date = $m.ReceivedTime.ToString('o'); unread = [bool]$m.UnRead; snippet = ''; body = [string]$m.Body } | ConvertTo-Json -Compress", &[("KOY_ID", id)]).await?;
                serde_json::from_str(&j).map_err(|e| e.to_string())
            }
            Driver::Linux => Err("Reading mail is not available on Linux".into()),
        }
    }
    /// `html`: an HTML version of the message and the file it was saved to. Outlook sends it as the body; Apple Mail
    /// and the Linux compose window attach the file (their scripting can't set an HTML body reliably).
    async fn send_driver(&self, to: &[String], subject: &str, body: &str, from: Option<&str>, html: Option<(&str, &Path)>) -> Result<(bool, String), String> {
        match self.driver {
            Driver::File => {
                let outbox = self.dir.join("outbox.json");
                let mut out: Vec<Value> = std::fs::read_to_string(&outbox).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
                let mut m = json!({ "to": to, "subject": subject, "body": body, "from": from, "date": crate::util::now_iso() });
                if let Some((h, path)) = html {
                    m["html"] = json!(h);
                    m["attachment"] = json!(path.to_string_lossy());
                }
                out.push(m);
                let _ = std::fs::create_dir_all(&self.dir);
                std::fs::write(&outbox, serde_json::to_string_pretty(&out).unwrap()).map_err(|e| e.to_string())?;
                Ok((true, format!("Sent with the sandbox mailbox to {}", to.join(", "))))
            }
            Driver::Mac => {
                let attach = html.map(|(_, p)| p.to_string_lossy().into_owned()).unwrap_or_default();
                apple_script(AS_SEND, &[&to.join(","), subject, body, from.unwrap_or(""), &attach], 60_000).await?;
                Ok((true, format!("Sent with Apple Mail to {}", to.join(", "))))
            }
            Driver::Win => {
                match html {
                    Some((h, _)) => ps("$m = $o.CreateItem(0); $m.To = $env:KOY_TO; $m.Subject = $env:KOY_SUBJECT; $m.HTMLBody = $env:KOY_HTML; $m.Send()", &[("KOY_TO", &to.join("; ")), ("KOY_SUBJECT", subject), ("KOY_HTML", h)]).await?,
                    None => ps("$m = $o.CreateItem(0); $m.To = $env:KOY_TO; $m.Subject = $env:KOY_SUBJECT; $m.Body = $env:KOY_BODY; $m.Send()", &[("KOY_TO", &to.join("; ")), ("KOY_SUBJECT", subject), ("KOY_BODY", body)]).await?,
                };
                Ok((true, format!("Sent with Outlook to {}", to.join(", "))))
            }
            Driver::Linux => {
                let attach = html.map(|(_, p)| p.to_string_lossy().into_owned());
                let mut a = vec!["--subject", subject, "--body", body];
                if let Some(path) = &attach {
                    a.extend(["--attach", path.as_str()]);
                }
                a.extend(to.iter().map(String::as_str));
                exec("xdg-email", &a, None, &[], 30_000).await?;
                Ok((false, "Opened a compose window in your mail client — press Send there".into()))
            }
        }
    }
}

fn access(ctx: &Ctx) -> (bool, Vec<String>, Option<String>) {
    ctx.global.read(|g| match g.apps.get("mail") {
        Some(a) => (a.connected, a.granted_perms.clone(), a.config.as_ref().and_then(|c| c.get("from").cloned()).filter(|s| !s.is_empty())),
        None => (false, vec![], None),
    })
}

pub fn status(ctx: &Ctx) -> Value {
    let m = &ctx.mail;
    json!({ "platform": m.platform, "client": m.client(), "canRead": m.can_read(), "canSendDirectly": m.can_send_directly(), "connected": access(ctx).0 })
}
/// Used when connecting the Mail app: proves the client is installed, scriptable and has an account.
pub async fn verify(ctx: &Ctx) -> Result<String, String> {
    ctx.mail.verify_driver().await
}

fn need(ctx: &Ctx, perm: &str) -> ApiResult<()> {
    let (connected, perms, _) = access(ctx);
    let c = ctx.mail.client();
    if !connected {
        return Err(conflict("MAIL_NOT_CONNECTED", format!("Connect {c} in Connections → App connectors first")));
    }
    if !perms.iter().any(|p| p == perm) {
        return Err(conflict("MAIL_PERMISSION_MISSING", format!("{c} is connected without the \"{}\" permission", if perm == "read" { "Read inbox messages" } else { "Send email" })));
    }
    if perm == "read" && !ctx.mail.can_read() {
        return Err(conflict("MAIL_READ_UNSUPPORTED", "Reading mail is not available with this mail client"));
    }
    Ok(())
}

pub async fn inbox(ctx: &Ctx, limit: usize) -> ApiResult<Vec<Value>> {
    need(ctx, "read")?;
    ctx.mail.inbox_driver(limit.clamp(1, 50)).await.map_err(|e| conflict("MAIL_FAILED", e))
}
pub async fn read(ctx: &Ctx, id: &str) -> ApiResult<Value> {
    need(ctx, "read")?;
    ctx.mail.read_driver(id).await.map_err(|e| if e.contains("no longer in the inbox") { not_found("Message", id) } else { conflict("MAIL_FAILED", e) })
}
/// Always an explicit user action (the request must carry `confirm: true`).
pub async fn send(ctx: &Ctx, to: &str, subject: &str, body: &str, meta: &EventMeta) -> ApiResult<Value> {
    send_with(ctx, to, subject, body, None, meta).await
}
/// A message with an HTML version (`html`, saved at `file`): a report the user set up to receive.
pub async fn send_html(ctx: &Ctx, to: &str, subject: &str, body: &str, html: &str, file: &Path, meta: &EventMeta) -> ApiResult<Value> {
    send_with(ctx, to, subject, body, Some((html, file)), meta).await
}
async fn send_with(ctx: &Ctx, to: &str, subject: &str, body: &str, html: Option<(&str, &Path)>, meta: &EventMeta) -> ApiResult<Value> {
    need(ctx, "send")?;
    let to: Vec<String> = to.split([',', ';']).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
    let from = access(ctx).2;
    match ctx.mail.send_driver(&to, subject, body, from.as_deref(), html).await {
        Ok((sent, message)) => {
            ctx.bus.emit("mail.sent", json!({ "to": to.len(), "client": ctx.mail.client(), "sent": sent }), meta); // never the content
            Ok(json!({ "sent": sent, "message": message, "via": ctx.mail.client() }))
        }
        Err(e) => Err(conflict("MAIL_FAILED", e)),
    }
}
pub fn require_confirm(confirm: &Value) -> ApiResult<()> {
    if confirm != &Value::Bool(true) {
        return Err(bad_request("CONFIRMATION_REQUIRED", "Sending email needs an explicit confirmation"));
    }
    Ok(())
}
