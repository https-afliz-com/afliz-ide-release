//! Terminals in the app: your login shell — Terminal on macOS and Linux, PowerShell on Windows — in the project folder
//! (or your home folder). macOS and Linux get a real terminal (a pseudo-terminal through the system's `script` tool);
//! on Windows PowerShell runs without one. The last 200 KB of each are kept so a reload shows them again. They are
//! yours: no agent reads or types into them.

use crate::errors::{not_found, ApiResult};
use parking_lot::Mutex;
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{broadcast, mpsc};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalInfo {
    pub id: String,
    pub title: String,
    pub cwd: String,
    pub shell: String,
    pub pty: bool,
    pub alive: bool,
    pub exit_code: Option<i32>,
    pub created_at: String,
}

#[derive(Debug, Clone)]
pub enum TermOut {
    Data(String),
    Exit(i32),
}

struct Term {
    info: Mutex<TerminalInfo>,
    buffer: Mutex<String>,
    input: mpsc::UnboundedSender<Vec<u8>>,
    out: broadcast::Sender<TermOut>,
    pid: Option<u32>,
}

const KEEP: usize = 200_000;

pub struct Terminals {
    platform: &'static str,
    terms: Mutex<BTreeMap<String, Arc<Term>>>,
    /// `afliz` (the KOY CLI) on the terminals' PATH, talking to this gateway — for `afliz secret set …` and the rest.
    cli: Mutex<Option<(PathBuf, String, String)>>,
    order: Mutex<Vec<String>>,
}

impl Terminals {
    pub fn new(platform: &'static str) -> Self {
        Self { platform, terms: Mutex::new(BTreeMap::new()), cli: Mutex::new(None), order: Mutex::new(vec![]) }
    }

    /// Put `afliz` on every new terminal's PATH (a small launcher in bin_dir), connected to this gateway.
    pub fn use_cli(&self, bin_dir: &Path, launcher: &str, url: &str, token: &str) {
        let _ = std::fs::create_dir_all(bin_dir);
        let ok = if self.platform == "win32" {
            std::fs::write(bin_dir.join("afliz.cmd"), format!("@echo off\r\n{launcher} %*\r\n")).is_ok()
        } else {
            let f = bin_dir.join("afliz");
            let ok = std::fs::write(&f, format!("#!/bin/sh\nexec {launcher} \"$@\"\n")).is_ok();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755));
            }
            ok
        };
        *self.cli.lock() = if ok { Some((bin_dir.to_path_buf(), url.into(), token.into())) } else { None };
    }

    pub fn env(&self) -> Vec<(String, String)> {
        let Some((bin, url, token)) = self.cli.lock().clone() else { return vec![] };
        let sep = if self.platform == "win32" { ";" } else { ":" };
        vec![
            ("PATH".into(), format!("{}{sep}{}", bin.display(), std::env::var("PATH").unwrap_or_default())),
            ("KOY_URL".into(), url),
            ("KOY_TOKEN".into(), token),
        ]
    }

    fn command(&self, cols: u32, rows: u32) -> (String, Vec<String>, String, bool) {
        if self.platform == "win32" {
            return ("powershell.exe".into(), ["-NoLogo", "-NoExit", "-ExecutionPolicy", "Bypass", "-Command", "-"].iter().map(|s| s.to_string()).collect(), "PowerShell".into(), false);
        }
        let shell = std::env::var("SHELL").unwrap_or_else(|_| if self.platform == "darwin" { "/bin/zsh".into() } else { "/bin/bash".into() });
        // `script` gives the shell a pseudo-terminal; the size is set with stty before the login shell starts. Its input
        // comes through `cat`: macOS' script needs a pipe or a terminal.
        let q = |x: &str| format!("'{}'", x.replace('\'', "'\\''"));
        let start = format!("stty cols {cols} rows {rows} 2>/dev/null; exec {} -il", q(&shell));
        let name = shell.rsplit('/').next().unwrap_or(&shell).to_string();
        let script = if self.platform == "darwin" {
            format!("cat | /usr/bin/script -q /dev/null /bin/sh -c {}", q(&start))
        } else {
            format!("cat | script -qfec {} /dev/null", q(&format!("/bin/sh -c {}", q(&start))))
        };
        ("/bin/sh".into(), vec!["-c".into(), script], name, true)
    }

    pub fn list(&self) -> Vec<TerminalInfo> {
        let order = self.order.lock().clone();
        let terms = self.terms.lock();
        order.iter().filter_map(|id| terms.get(id)).map(|t| t.info.lock().clone()).collect()
    }

    pub fn create(&self, cwd: Option<String>, title: Option<String>, cols: Option<u32>, rows: Option<u32>) -> ApiResult<TerminalInfo> {
        let cols = cols.unwrap_or(120).clamp(20, 400);
        let rows = rows.unwrap_or(30).clamp(5, 200);
        let (cmd, args, shell, pty) = self.command(cols, rows);
        let cwd = cwd.filter(|c| !c.is_empty()).unwrap_or_else(|| crate::util::home_dir().to_string_lossy().into_owned());
        let mut c = tokio::process::Command::new(&cmd);
        c.args(&args)
            .current_dir(&cwd)
            .env("TERM", "xterm-256color")
            .env("COLORTERM", "truecolor")
            .env("COLUMNS", cols.to_string())
            .env("LINES", rows.to_string())
            .env("KOY_TERMINAL", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        for (k, v) in self.env() {
            c.env(k, v);
        }
        #[cfg(unix)]
        c.process_group(0);
        let n = self.terms.lock().len() + 1;
        let id = format!("term-{}", crate::util::rand_hex(3));
        let (out, _) = broadcast::channel(1024);
        let (tx, mut rx) = mpsc::unbounded_channel::<Vec<u8>>();
        let info = TerminalInfo {
            id: id.clone(),
            title: title.filter(|t| !t.is_empty()).unwrap_or_else(|| format!("{shell} {n}")),
            cwd: cwd.clone(),
            shell: shell.clone(),
            pty,
            alive: true,
            exit_code: None,
            created_at: crate::util::now_iso(),
        };
        let spawned = c.spawn();
        let pid = spawned.as_ref().ok().and_then(|ch| ch.id());
        let term = Arc::new(Term { info: Mutex::new(info), buffer: Mutex::new(String::new()), input: tx, out, pid });
        self.terms.lock().insert(id.clone(), term.clone());
        self.order.lock().push(id.clone());
        let push = {
            let term = term.clone();
            move |s: String| {
                {
                    let mut b = term.buffer.lock();
                    b.push_str(&s);
                    if b.len() > KEEP {
                        let cut = b.len() - KEEP;
                        let cut = (cut..b.len()).find(|i| b.is_char_boundary(*i)).unwrap_or(b.len());
                        b.drain(..cut);
                    }
                }
                let _ = term.out.send(TermOut::Data(s));
            }
        };
        match spawned {
            Err(e) => {
                push(format!("\r\n[KOY couldn't start {shell}: {e}]\r\n"));
                let mut i = term.info.lock();
                i.alive = false;
                i.exit_code = Some(-1);
            }
            Ok(mut child) => {
                let mut stdin = child.stdin.take();
                tokio::spawn(async move {
                    while let Some(d) = rx.recv().await {
                        if let Some(s) = stdin.as_mut() {
                            if s.write_all(&d).await.is_err() {
                                break;
                            }
                            let _ = s.flush().await;
                        }
                    }
                });
                for pipe in [child.stdout.take().map(|p| Box::new(p) as Box<dyn tokio::io::AsyncRead + Unpin + Send>), child.stderr.take().map(|p| Box::new(p) as Box<dyn tokio::io::AsyncRead + Unpin + Send>)].into_iter().flatten() {
                    let push = push.clone();
                    tokio::spawn(async move {
                        let mut pipe = pipe;
                        let mut buf = vec![0u8; 8192];
                        let mut pending: Vec<u8> = vec![];
                        loop {
                            match pipe.read(&mut buf).await {
                                Ok(0) | Err(_) => break,
                                Ok(n) => {
                                    pending.extend_from_slice(&buf[..n]);
                                    // Keep an incomplete UTF-8 sequence for the next read.
                                    let valid = match std::str::from_utf8(&pending) {
                                        Ok(_) => pending.len(),
                                        Err(e) if e.error_len().is_none() => e.valid_up_to(),
                                        Err(_) => pending.len(),
                                    };
                                    let chunk: Vec<u8> = pending.drain(..valid).collect();
                                    push(String::from_utf8_lossy(&chunk).into_owned());
                                }
                            }
                        }
                    });
                }
                let term2 = term.clone();
                tokio::spawn(async move {
                    let code = child.wait().await.ok().and_then(|s| s.code()).unwrap_or(0);
                    {
                        let mut i = term2.info.lock();
                        i.alive = false;
                        i.exit_code = Some(code);
                    }
                    let _ = term2.out.send(TermOut::Exit(code));
                });
            }
        }
        let info = term.info.lock().clone();
        Ok(info)
    }

    fn get(&self, id: &str) -> ApiResult<Arc<Term>> {
        self.terms.lock().get(id).cloned().ok_or_else(|| not_found("Terminal", id))
    }
    /// What you type (keystrokes, pasted text).
    pub fn write(&self, id: &str, data: &str) -> ApiResult<()> {
        let t = self.get(id)?;
        let (alive, pty) = { let i = t.info.lock(); (i.alive, i.pty) };
        if alive {
            // Enter is a bare \r. A pseudo-terminal turns it into a new line; without one (PowerShell on Windows) KOY does,
            // or a program reading a line (`afliz secret set`) waits for the \n forever.
            let data = if pty { data.to_string() } else { crate::re!(r"\r(?:\n)?").replace_all(data, "\r\n").into_owned() };
            let _ = t.input.send(data.into_bytes());
        }
        Ok(())
    }
    pub fn rename(&self, id: &str, title: &str) -> ApiResult<()> {
        let t = self.get(id)?;
        let mut i = t.info.lock();
        let tt = crate::util::take(title, 40);
        if !tt.is_empty() {
            i.title = tt.into();
        }
        Ok(())
    }
    pub fn close(&self, id: &str) -> ApiResult<()> {
        let t = self.get(id)?;
        // The whole group: the wrapper, cat, script and the shell (and what runs in it).
        if let Some(pid) = t.pid {
            #[cfg(unix)]
            unsafe {
                libc::kill(-(pid as i32), libc::SIGHUP);
            }
            #[cfg(not(unix))]
            let _ = std::process::Command::new("taskkill").args(["/PID", &pid.to_string(), "/T", "/F"]).output();
            let t2 = t.clone();
            tokio::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
                if t2.info.lock().alive {
                    #[cfg(unix)]
                    unsafe {
                        libc::kill(-(pid as i32), libc::SIGKILL);
                    }
                }
            });
        }
        self.terms.lock().remove(id);
        self.order.lock().retain(|x| x != id);
        Ok(())
    }
    /// The output so far, then everything new until the terminal exits.
    pub fn stream(&self, id: &str) -> ApiResult<(String, Option<i32>, broadcast::Receiver<TermOut>)> {
        let t = self.get(id)?;
        let rx = t.out.subscribe();
        let buf = t.buffer.lock().clone();
        let i = t.info.lock();
        Ok((buf, if i.alive { None } else { Some(i.exit_code.unwrap_or(0)) }, rx))
    }
    pub fn close_all(&self) {
        let ids: Vec<String> = self.terms.lock().keys().cloned().collect();
        for id in ids {
            let _ = self.close(&id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    #[tokio::test]
    async fn a_real_terminal() {
        let t = Terminals::new(crate::config::platform());
        let tmp = std::env::temp_dir().to_string_lossy().into_owned();
        let info = t.create(Some(tmp.clone()), None, Some(100), Some(30)).unwrap();
        assert!(info.pty && info.alive);
        let (_, _, mut rx) = t.stream(&info.id).unwrap();
        t.write(&info.id, "echo \"koy-$((6*7))\"; tty; stty size\r").unwrap();
        let mut out = String::new();
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(15);
        while !(out.contains("koy-42") && regex::Regex::new(r"\d+ \d+").unwrap().is_match(out.rsplit("koy-42").next().unwrap_or(""))) {
            match tokio::time::timeout_at(deadline, rx.recv()).await {
                Ok(Ok(TermOut::Data(d))) => out.push_str(&d),
                _ => break,
            }
        }
        assert!(out.contains("koy-42"), "{out}");
        assert!(regex::Regex::new(r"/dev/(ttys|pts/)\w+").unwrap().is_match(&out), "{out}"); // a real terminal, not a pipe
        assert!(out.contains("30 100"), "{out}"); // the size the panel asked for
        // A late viewer gets what was printed so far.
        assert!(t.stream(&info.id).unwrap().0.contains("koy-42"));
        assert_eq!(t.list().len(), 1);
        t.close(&info.id).unwrap();
        assert_eq!(t.list().len(), 0);
    }
}
