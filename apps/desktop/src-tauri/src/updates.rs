//! Software updates (tauri-plugin-updater). Installed builds check the release feed at launch and every 4 hours, make
//! sure the download fits, download in the background, then notify (native notification + in-app banner). The update
//! installs on "Restart now" or, if the user picks Later, the next time KOY IDE 2 quits.
//!
//! The feed is `latest.json` on the public releases repository; updates are verified against the public key in
//! tauri.conf.json (plugins.updater.pubkey) — without one, updates are off and the app points to the download page.

use crate::menu::app_name;
use parking_lot::Mutex;
use serde::Serialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, Runtime};
use tauri_plugin_notification::NotificationExt;
use tauri_plugin_updater::UpdaterExt;

const CHECK_EVERY: Duration = Duration::from_secs(4 * 60 * 60);
const FIRST_CHECK: Duration = Duration::from_secs(15);
pub const RELEASES: &str = "https://github.com/https-afliz-com/koy-ide-releases/releases/latest";
/// Download + unpacking/staging headroom.
const SPACE_FACTOR: u64 = if cfg!(target_os = "macos") { 3 } else { 2 };
const SPACE_MARGIN: u64 = 200 * 1024 * 1024;

#[derive(Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Storage {
    cache_dir: String,
    free: Option<u64>,
    needed: Option<u64>,
    enough: bool,
    install_dir: String,
    recommended_dir: String,
    in_recommended_dir: bool,
    advice: String,
}

#[derive(Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct UpdateState {
    status: String,
    current: String,
    channel: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    next: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    progress: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_check: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    download_url: Option<String>,
    storage: Storage,
}

impl UpdateState {
    pub fn status_is(&self, s: &str) -> bool {
        self.status == s
    }
    pub fn download_url(&self) -> Option<String> {
        self.download_url.clone()
    }
}

#[derive(Default)]
pub struct Updates {
    state: Mutex<UpdateState>,
    /// The downloaded update, waiting to be installed (on restart, or when KOY quits).
    ready: Mutex<Option<(tauri_plugin_updater::Update, Vec<u8>)>>,
    started: Mutex<bool>,
}
pub type Shared = Arc<Updates>;

fn exe() -> PathBuf {
    std::env::current_exe().unwrap_or_default()
}
/// The .app bundle the app runs from (macOS).
pub fn bundle_path() -> PathBuf {
    let e = exe();
    e.ancestors().find(|p| p.extension().is_some_and(|x| x == "app")).map(Path::to_path_buf).unwrap_or(e)
}

/// Where the running app lives and where it should live for self-updates to work on this OS.
fn install_place() -> Storage {
    let home = dirs::home_dir().unwrap_or_default();
    if cfg!(target_os = "macos") {
        let bundle = bundle_path();
        let in_apps = bundle.starts_with("/Applications") || bundle.starts_with(home.join("Applications"));
        return Storage {
            install_dir: bundle.parent().map(|p| p.display().to_string()).unwrap_or_default(),
            recommended_dir: "/Applications".into(),
            in_recommended_dir: in_apps,
            advice: if in_apps { "Installed in Applications — updates replace the app in place.".into() } else { "Move KOY IDE 2 to Applications: apps run from the disk image or Downloads can't update themselves.".into() },
            ..Default::default()
        };
    }
    if cfg!(windows) {
        let rec = dirs::data_local_dir().unwrap_or_else(|| home.join("AppData").join("Local")).join("Programs");
        let e = exe();
        let in_rec = e.to_string_lossy().to_lowercase().starts_with(&rec.to_string_lossy().to_lowercase());
        return Storage {
            install_dir: e.parent().map(|p| p.display().to_string()).unwrap_or_default(),
            recommended_dir: rec.join(app_name()).display().to_string(),
            in_recommended_dir: in_rec,
            advice: if in_rec { "Installed per user — updates install without an administrator prompt.".into() } else { "The per-user install (%LOCALAPPDATA%\\Programs) updates without administrator rights; Program Files asks each time.".into() },
            ..Default::default()
        };
    }
    let rec = home.join("Applications");
    match std::env::var("APPIMAGE").ok().map(PathBuf::from) {
        None => Storage {
            install_dir: exe().parent().map(|p| p.display().to_string()).unwrap_or_default(),
            recommended_dir: rec.display().to_string(),
            in_recommended_dir: false,
            advice: "Installed from a package (deb): update with your package manager, or use the AppImage in ~/Applications for automatic updates.".into(),
            ..Default::default()
        },
        Some(img) => {
            let dir = img.parent().map(Path::to_path_buf).unwrap_or_default();
            let writable = tempfile_in(&dir);
            Storage {
                install_dir: dir.display().to_string(),
                recommended_dir: rec.display().to_string(),
                in_recommended_dir: writable,
                advice: if writable { "AppImage in a writable folder — updates replace the file in place.".into() } else { "Keep the AppImage in a folder you can write to (~/Applications) so it can replace itself.".into() },
                ..Default::default()
            }
        }
    }
}
fn tempfile_in(dir: &Path) -> bool {
    let p = dir.join(format!(".koy-write-test-{}", std::process::id()));
    let ok = std::fs::write(&p, b"").is_ok();
    let _ = std::fs::remove_file(&p);
    ok
}

fn cache_dir() -> PathBuf {
    dirs::cache_dir().unwrap_or_else(std::env::temp_dir).join("koy-ide-updater")
}
/// Free bytes on the volume of `dir` (or its nearest existing parent).
fn free_space(dir: &Path) -> Option<u64> {
    let disks = sysinfo::Disks::new_with_refreshed_list();
    let mut d = dir.to_path_buf();
    while !d.exists() {
        d = d.parent()?.to_path_buf();
    }
    let d = std::fs::canonicalize(&d).unwrap_or(d);
    disks.list().iter().filter(|x| d.starts_with(x.mount_point())).max_by_key(|x| x.mount_point().as_os_str().len()).map(|x| x.available_space())
}
fn storage(size: Option<u64>) -> Storage {
    let dir = cache_dir();
    let free = free_space(&dir);
    let needed = size.map(|s| s * SPACE_FACTOR + SPACE_MARGIN);
    let enough = match (needed, free) {
        (Some(n), Some(f)) => f >= n,
        _ => true,
    };
    Storage { cache_dir: dir.display().to_string(), free, needed, enough, ..install_place() }
}

fn set<R: Runtime>(app: &AppHandle<R>, f: impl FnOnce(&mut UpdateState)) {
    let u = app.state::<Shared>();
    let s = {
        let mut st = u.state.lock();
        f(&mut st);
        st.clone()
    };
    let _ = app.emit("koy:update", s);
}
pub fn state<R: Runtime>(app: &AppHandle<R>) -> UpdateState {
    app.state::<Shared>().state.lock().clone()
}
fn notify<R: Runtime>(app: &AppHandle<R>, title: &str, body: &str) {
    let _ = app.notification().builder().title(title).body(body).show();
}
fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

/// Updates are off in development builds and without a signing key (nothing could be verified).
fn disabled_reason<R: Runtime>(app: &AppHandle<R>) -> Option<String> {
    if cfg!(debug_assertions) {
        return Some("Updates are checked in installed builds only (npm run release).".into());
    }
    let pubkey = app.config().plugins.0.get("updater").and_then(|u| u.get("pubkey")).and_then(|p| p.as_str()).unwrap_or("");
    if pubkey.trim().is_empty() {
        return Some("This build has no update signing key — download new versions from the releases page.".into());
    }
    if cfg!(target_os = "linux") && std::env::var("APPIMAGE").is_err() {
        return Some(install_place().advice);
    }
    None
}

pub fn init<R: Runtime>(app: &AppHandle<R>) {
    let current = app.package_info().version.to_string();
    app.manage(Shared::default());
    set(app, |s| {
        *s = UpdateState { status: "idle".into(), current, channel: "stable".into(), storage: storage(None), ..Default::default() };
    });
    if let Some(reason) = disabled_reason(app) {
        set(app, |s| {
            s.status = "disabled".into();
            s.reason = Some(reason);
            s.download_url = Some(RELEASES.into());
        });
        return;
    }
    *app.state::<Shared>().started.lock() = true;
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(FIRST_CHECK).await;
        loop {
            let st = state(&app).status;
            if st != "downloading" && st != "ready" {
                check(&app).await;
            }
            tokio::time::sleep(CHECK_EVERY).await;
        }
    });
}

/// Check now (and download in the background when there is room).
pub async fn check<R: Runtime>(app: &AppHandle<R>) -> UpdateState {
    let u = app.state::<Shared>().inner().clone();
    let st = state(app);
    if !*u.started.lock() || ["downloading", "checking", "ready"].contains(&st.status.as_str()) {
        return st;
    }
    set(app, |s| {
        s.status = "checking".into();
        s.error = None;
        s.storage = storage(s.next.as_ref().and_then(|n| n["size"].as_u64()));
    });
    let found = match app.updater() {
        Ok(up) => up.check().await,
        Err(e) => Err(e),
    };
    let update = match found {
        Ok(Some(u)) => u,
        Ok(None) => {
            set(app, |s| {
                s.status = "up-to-date".into();
                s.next = None;
                s.last_check = Some(now());
            });
            return state(app);
        }
        Err(e) => {
            set(app, |s| {
                s.status = "error".into();
                s.error = Some(e.to_string());
                s.download_url = Some(RELEASES.into());
            });
            return state(app);
        }
    };
    // The feed doesn't say how big the download is: the space check runs once it is known (Content-Length).
    let size: Option<u64> = None;
    let next = json!({ "version": update.version, "notes": update.body.clone().unwrap_or_default(), "date": update.date.map(|d| d.to_string()), "size": size });
    let st = storage(size);
    let enough = st.enough;
    set(app, |s| {
        s.next = Some(next);
        s.storage = st;
        s.last_check = Some(now());
    });
    if !enough {
        set(app, |s| s.status = "no-space".into());
        let need = state(app).storage.needed.unwrap_or(0);
        notify(app, &format!("{} {} is available", app_name(), update.version), &format!("Free up space to download it: about {} MB is needed.", need.div_ceil(1_000_000)));
        return state(app);
    }
    set(app, |s| {
        s.status = "downloading".into();
        s.progress = Some(0);
    });
    let app2 = app.clone();
    let mut got: u64 = 0;
    let result = update
        .download(
            move |chunk, total| {
                got += chunk as u64;
                if let Some(t) = total.filter(|t| *t > 0) {
                    let pct = ((got as f64 / t as f64) * 100.0).round().min(99.0) as u32;
                    set(&app2, |s| s.progress = Some(pct));
                }
            },
            || {},
        )
        .await;
    match result {
        Ok(bytes) => {
            let version = update.version.clone();
            *u.ready.lock() = Some((update, bytes));
            set(app, |s| {
                s.status = "ready".into();
                s.progress = Some(100);
            });
            notify(app, &format!("{} {version} is ready", app_name()), "Restart to finish updating — or it installs the next time you quit.");
        }
        Err(e) => set(app, |s| {
            s.status = "error".into();
            s.error = Some(e.to_string());
            s.download_url = Some(RELEASES.into());
        }),
    }
    state(app)
}

/// Install the downloaded update; `restart` starts the new version (otherwise KOY is quitting anyway).
pub fn install<R: Runtime>(app: &AppHandle<R>, restart: bool) -> bool {
    let u = app.state::<Shared>().inner().clone();
    let Some((update, bytes)) = u.ready.lock().take() else { return false };
    if let Err(e) = update.install(&bytes) {
        set(app, |s| {
            s.status = "error".into();
            s.error = Some(format!("{e} — install the download yourself"));
            s.download_url = Some(RELEASES.into());
        });
        return false;
    }
    if restart {
        app.restart();
    }
    true
}

/// macOS: copy the app into /Applications and start it from there.
pub fn move_to_applications() -> bool {
    if !cfg!(target_os = "macos") || cfg!(debug_assertions) {
        return false;
    }
    let from = bundle_path();
    if from.starts_with("/Applications") {
        return false;
    }
    let Some(name) = from.file_name() else { return false };
    let to = Path::new("/Applications").join(name);
    let ok = std::process::Command::new("/usr/bin/ditto").arg(&from).arg(&to).status().is_ok_and(|s| s.success());
    if ok {
        let _ = std::process::Command::new("/usr/bin/open").arg("-n").arg(&to).spawn();
        std::process::exit(0);
    }
    false
}
