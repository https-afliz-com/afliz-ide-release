//! KOY IDE 2 desktop shell (Tauri). Runs the KOY gateway in-process, opens one window per project, and gives the pages
//! `window.koy` (gateway address and token, folder picker, windows, browser sign-in, updates, menu commands).
//!
//! Data stays where the Electron builds kept it, so an update keeps every project, setting and sign-in:
//!   installed   <appData>/KOY/koy            development   <appData>/@koy/desktop/koy
//!   KOY_DATA_DIR (tests, sandbox, smoke runs) — everything, including the webview's own storage, under that folder.

#![cfg_attr(all(not(debug_assertions), target_os = "windows"), windows_subsystem = "windows")]

mod bridge;
mod legacy;
mod menu;
mod updates;

use koy_gateway::secrets::{FileSecretStore, KeychainSecretStore, SecretStore};
use koy_gateway::{KoyEnv, Overrides, RunningServer};
use menu::app_name;
use parking_lot::Mutex;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tauri::webview::NewWindowResponse;
use tauri::window::Color;
use tauri::{AppHandle, Emitter, EventTarget, Manager, RunEvent, Runtime, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;

const PLATFORM: &str = if cfg!(target_os = "macos") {
    "darwin"
} else if cfg!(windows) {
    "win32"
} else {
    "linux"
};
const CHANGELOG: &str = include_str!("../../../../CHANGELOG.md");

struct Shell {
    gateway: Mutex<Option<RunningServer>>,
    url: String,
    token: String,
    user_data: PathBuf,
    isolated: Option<PathBuf>,
    version: String,
    /// Set on the first launch after an update until What's New was shown (once, not for every window).
    whats_new: Mutex<Option<String>>,
    windows: AtomicU32,
}
type ShellState = Arc<Shell>;

/// Installed builds are production; development builds default to development and may opt into the sandbox.
fn koy_env() -> KoyEnv {
    if !cfg!(debug_assertions) {
        return KoyEnv::Production;
    }
    if cfg!(feature = "sandbox") && std::env::var("KOY_ENV").as_deref() == Ok("sandbox") {
        KoyEnv::Sandbox
    } else {
        KoyEnv::Development
    }
}
/// The folder that holds everything for test, sandbox and smoke runs (None: the normal profile).
fn isolated_dir(env: KoyEnv) -> Option<PathBuf> {
    let from_env = std::env::var("KOY_DATA_DIR").ok().filter(|s| !s.is_empty()).map(|p| std::path::absolute(p).unwrap_or_default());
    match env {
        KoyEnv::Sandbox => Some(from_env.unwrap_or_else(|| std::env::current_dir().unwrap_or_default().join(".sandbox").join("data"))),
        _ => from_env,
    }
}
/// The app's profile folder (koy-version.json, gateway.json, and the data in `koy/`): `<appData>/KOY IDE 2` — its own,
/// so KOY IDE 1.x (Electron, `<appData>/KOY`) keeps working beside it. Builds from before the rename ("KOY IDE") used
/// `KOY`; a side-by-side test edition (--name) has a folder named after it. Isolated runs: `<KOY_DATA_DIR>/desktop`.
fn user_data(isolated: Option<&Path>) -> PathBuf {
    if let Some(d) = isolated {
        return d.join("desktop");
    }
    let app_data = dirs::config_dir().unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join(".config"));
    if cfg!(debug_assertions) {
        app_data.join("@koy").join("desktop")
    } else if app_name() == "KOY IDE" {
        app_data.join("KOY")
    } else {
        let d = app_data.join(app_name());
        if app_name() == "KOY IDE 2" {
            match copy_from_1x(&app_data.join("KOY"), &d) {
                Ok(true) => eprintln!("[koy] copied your projects, settings, sign-in and keys from KOY IDE 1.x"),
                Ok(false) => {}
                Err(e) => eprintln!("[koy] couldn't copy KOY IDE 1.x's data (it stays where it was): {e}"),
            }
        }
        d
    }
}

/// The first start of KOY IDE 2 on a computer that has KOY IDE 1.x: copy 1.x's data (`koy/`: projects, settings, the
/// sign-in, the encrypted keys) and `Local State` (the Windows key 1.x's keys were encrypted with). A copy — 1.x is left
/// as it was and keeps working. Not 1.x's `gateway.json` (it describes 1.x's own running gateway). Ok(true) = copied.
fn copy_from_1x(old: &Path, new: &Path) -> std::io::Result<bool> {
    if new.exists() || !old.join("koy").is_dir() {
        return Ok(false);
    }
    // Into a temporary folder first: a copy cut short never looks like a finished profile.
    let tmp = new.with_extension("copying");
    let _ = std::fs::remove_dir_all(&tmp);
    koy_gateway::homefs::copy_all(&old.join("koy"), &tmp.join("koy"))?;
    let _ = std::fs::remove_file(tmp.join("koy").join("gateway.json"));
    for f in ["Local State", "koy-version.json"] {
        if old.join(f).is_file() {
            std::fs::copy(old.join(f), tmp.join(f))?;
        }
    }
    std::fs::rename(&tmp, new)?;
    Ok(true)
}
fn gateway_file(sh: &Shell) -> PathBuf {
    sh.user_data.join("koy").join("gateway.json")
}

/// Secrets live in the system keychain, never in KOY's files (a test or sandbox run with its own data folder keeps a
/// throwaway file store so it never touches your keychain). Anything stored the old way moves over once.
fn secrets(data_dir: &Path, user_data: &Path, isolated: bool) -> anyhow::Result<Arc<dyn SecretStore>> {
    let file = Arc::new(FileSecretStore::new(data_dir)?);
    let old: Arc<dyn SecretStore> = Arc::new(legacy::LegacySecrets::new(file.clone(), user_data));
    if isolated || !KeychainSecretStore::available() {
        return Ok(old);
    }
    let service = if cfg!(debug_assertions) { format!("{} (development)", app_name()) } else { app_name().to_string() };
    let kc = KeychainSecretStore::new(&service);
    match koy_gateway::secrets::move_to_keychain(&file.ids(), old.as_ref(), &kc, || file.clear()) {
        Ok(n) => {
            if n > 0 {
                eprintln!("[koy] moved {n} secret(s) into the system keychain");
            }
            Ok(Arc::new(kc))
        }
        Err(e) => {
            eprintln!("[koy] keychain unavailable, secrets stay encrypted on disk: {e}");
            Ok(old)
        }
    }
}

/// The `afliz` the app's terminals run: the gateway binary shipped next to the app, or this app's own `--afliz` mode.
fn cli_for_terminals() {
    if std::env::var("KOY_CLI_PATH").is_ok() || std::env::var("KOY_GATEWAY_BIN").is_ok() {
        return;
    }
    let Ok(exe) = std::env::current_exe() else { return };
    let side = exe.with_file_name(if cfg!(windows) { "koy-gateway.exe" } else { "koy-gateway" });
    if side.exists() {
        std::env::set_var("KOY_GATEWAY_BIN", side);
    }
}

fn dev_url<R: Runtime>(app: &AppHandle<R>) -> Option<String> {
    if !cfg!(debug_assertions) {
        return None;
    }
    app.config().build.dev_url.as_ref().map(|u| u.to_string().trim_end_matches('/').to_string())
}
/// KOY's own pages (and, in development, the Vite dev server).
fn is_own(url: &url::Url, dev: Option<&str>) -> bool {
    url.scheme() == "tauri" || url.host_str() == Some("tauri.localhost") || dev.is_some_and(|d| url.as_str().starts_with(d)) || url.scheme() == "about"
}

fn create_window<R: Runtime>(app: &AppHandle<R>, open_folder: Option<&str>) -> tauri::Result<WebviewWindow<R>> {
    let sh = app.state::<ShellState>().inner().clone();
    let n = sh.windows.fetch_add(1, Ordering::SeqCst) + 1;
    let dev = dev_url(app);
    let script = bridge::script(&sh.url, &sh.token, PLATFORM, open_folder, dev.as_deref());
    let (nav_app, nav_dev) = (app.clone(), dev.clone());
    let new_app = app.clone();
    let mut b = WebviewWindowBuilder::new(app, format!("w{n}"), WebviewUrl::App("index.html".into()))
        .title(app_name())
        .inner_size(1440.0, 900.0)
        .min_inner_size(960.0, 600.0)
        .background_color(Color(0x11, 0x12, 0x17, 0xff))
        .initialization_script(script)
        .on_page_load(|w, p| {
            if cfg!(debug_assertions) {
                eprintln!("[koy] {} {:?}: {}", w.label(), p.event(), p.url());
            }
        })
        // HTML drag and drop inside the app (rail order, files) instead of the OS file-drop handler.
        .disable_drag_drop_handler()
        // External links open in the system browser, never inside the app.
        .on_navigation(move |url| {
            if is_own(url, nav_dev.as_deref()) {
                return true;
            }
            if matches!(url.scheme(), "http" | "https" | "mailto") {
                let _ = nav_app.opener().open_url(url.as_str(), None::<&str>);
            }
            false
        })
        .on_new_window(move |url, _| {
            if matches!(url.scheme(), "http" | "https" | "mailto") {
                let _ = new_app.opener().open_url(url.as_str(), None::<&str>);
            }
            NewWindowResponse::Deny
        });
    #[cfg(target_os = "macos")]
    {
        b = b.title_bar_style(tauri::TitleBarStyle::Overlay).hidden_title(true);
    }
    // Windows: no system title bar either. The top bar is the title bar (it moves the window, a double click maximizes)
    // and draws its own minimize, maximize and close buttons (bridge.rs `win`); the shadow keeps the resize edges.
    #[cfg(target_os = "windows")]
    {
        b = b.decorations(false).shadow(true);
    }
    if let Some(d) = &sh.isolated {
        b = b.data_directory(d.join("webview"));
    }
    // Installed builds have no developer tools: they would expose the gateway token and every API response.
    b.build()
}

/// Bring a window to the front (after the browser sign-in).
fn focus<R: Runtime>(w: &WebviewWindow<R>) {
    let _ = w.unminimize();
    let _ = w.show();
    let _ = w.set_focus();
}
/// The window to bring forward: the focused one, else the first window, else any.
fn main_window<R: Runtime>(app: &AppHandle<R>) -> Option<WebviewWindow<R>> {
    let windows = app.webview_windows();
    windows.values().find(|w| w.is_focused().unwrap_or(false)).or_else(|| windows.get("w1")).or_else(|| windows.values().next()).cloned()
}

// ── commands (window.koy) ────────────────────────────────────────────────────────────────────────────────────────
#[tauri::command]
async fn pick_folder<R: Runtime>(window: WebviewWindow<R>) -> Option<String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    window.dialog().file().set_parent(&window).set_title("Open folder").pick_folder(move |p| {
        let _ = tx.send(p.and_then(|p| p.into_path().ok()).map(|p| p.display().to_string()));
    });
    rx.await.ok().flatten()
}
#[tauri::command]
fn open_window<R: Runtime>(app: AppHandle<R>, folder: String) -> Result<(), String> {
    create_window(&app, Some(&folder)).map(|_| ()).map_err(|e| e.to_string())
}
/// GitHub and KOY ID sign-in open in the user's default browser (Google / Apple sign-in refuse embedded windows, the
/// browser already has the user's sessions, and RFC 8252 wants native apps to sign in there). Only GitHub sign-in pages,
/// KOY's own setup page, KOY ID's sign-in page (id.afliz.com, or KOY_ID_ISSUER) and KOY's account pages may be opened
/// this way.
#[tauri::command]
fn open_sign_in<R: Runtime>(app: AppHandle<R>, url: String) -> Result<(), String> {
    let sh = app.state::<ShellState>();
    let u = url::Url::parse(&url).map_err(|e| e.to_string())?;
    let github = u.scheme() == "https" && u.host_str() == Some("github.com") && (u.path() == "/login" || u.path().starts_with("/login/"));
    let koy_setup = url.starts_with(&format!("{}/oauth/github/manifest?", sh.url));
    let issuer = std::env::var("KOY_ID_ISSUER").ok().filter(|v| !v.trim().is_empty()).unwrap_or_else(|| "https://id.afliz.com/realms/koy".into());
    let koy_id = url.starts_with(&format!("{}/protocol/openid-connect/auth?", issuer.trim().trim_end_matches('/')));
    let portal = std::env::var("KOY_PORTAL_URL").ok().filter(|v| !v.trim().is_empty()).unwrap_or_else(|| "https://portal.afliz.com".into());
    let portal = url.starts_with(&format!("{}/", portal.trim().trim_end_matches('/')));
    let account = u.scheme() == "https" && u.host_str() == Some("koyide-6137b.web.app") && u.path() == "/upgrade.html";
    if !github && !koy_setup && !koy_id && !portal && !account {
        return Err("Only sign-in and account pages can be opened".into());
    }
    app.opener().open_url(u.as_str(), None::<&str>).map_err(|e| e.to_string())
}
#[tauri::command]
fn focus_window<R: Runtime>(window: WebviewWindow<R>) {
    focus(&window);
}
#[tauri::command]
fn app_info<R: Runtime>(app: AppHandle<R>) -> Value {
    let sh = app.state::<ShellState>();
    if cfg!(debug_assertions) {
        eprintln!("[koy] window.koy.appInfo() called");
    }
    json!({ "version": sh.version, "updatedFrom": *sh.whats_new.lock(), "changelog": CHANGELOG })
}
#[tauri::command]
fn whats_new_shown<R: Runtime>(app: AppHandle<R>) {
    *app.state::<ShellState>().whats_new.lock() = None;
}
#[tauri::command]
fn update_state<R: Runtime>(app: AppHandle<R>) -> updates::UpdateState {
    updates::state(&app)
}
#[tauri::command]
async fn update_check<R: Runtime>(app: AppHandle<R>) -> updates::UpdateState {
    let a = app.clone();
    // Answer with "checking" at once; the download goes on in the background and reports through koy:update.
    tauri::async_runtime::spawn(async move { updates::check(&a).await });
    tokio::time::sleep(Duration::from_millis(50)).await;
    updates::state(&app)
}
#[tauri::command]
fn update_install<R: Runtime>(app: AppHandle<R>) -> bool {
    if updates::state(&app).status_is("ready") {
        let a = app.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(Duration::from_millis(100)).await;
            close_gateway(&a);
            updates::install(&a, true);
        });
        return true;
    }
    false
}
#[tauri::command]
fn update_download_page<R: Runtime>(app: AppHandle<R>) {
    let url = updates::state(&app).download_url().unwrap_or_else(|| updates::RELEASES.to_string());
    let _ = app.opener().open_url(url, None::<&str>);
}
#[tauri::command]
fn move_to_applications() -> bool {
    updates::move_to_applications()
}
/// Kept for older pages: there is one channel, the stable releases.
#[tauri::command]
fn update_channel<R: Runtime>(app: AppHandle<R>, channel: String) -> updates::UpdateState {
    let _ = channel;
    updates::state(&app)
}

/// Stop the gateway (state flushed), never waiting more than 3 s: open streams or a model download must not keep KOY
/// IDE from exiting.
fn close_gateway<R: Runtime>(app: &AppHandle<R>) {
    let sh = app.state::<ShellState>().inner().clone();
    let _ = std::fs::remove_file(gateway_file(&sh));
    let Some(gw) = sh.gateway.lock().take() else { return };
    tauri::async_runtime::block_on(async move {
        let _ = tokio::time::timeout(Duration::from_secs(3), gw.close()).await;
    });
}

fn setup<R: Runtime>(app: &mut tauri::App<R>) -> Result<(), Box<dyn std::error::Error>> {
    let handle = app.handle().clone();
    menu::set_app_name(&app.package_info().name);
    let env = koy_env();
    let isolated = isolated_dir(env);
    let user_data = user_data(isolated.as_deref());
    let data_dir = isolated.clone().unwrap_or_else(|| user_data.join("koy"));
    let _ = std::fs::create_dir_all(&data_dir);
    let store = secrets(&data_dir, &user_data, isolated.is_some())?;
    cli_for_terminals();
    let version = app.package_info().version.to_string();
    let token = {
        use rand::RngCore;
        let mut b = [0u8; 24];
        rand::thread_rng().fill_bytes(&mut b);
        hex::encode(b)
    };
    let mut cors: Vec<String> = ["tauri://localhost", "http://tauri.localhost", "https://tauri.localhost"].iter().map(|s| s.to_string()).collect();
    if let Some(d) = dev_url(&handle) {
        cors.push(d.clone());
        cors.push(d.replace("localhost", "127.0.0.1"));
    }
    // Tests may drive the same UI from a page on this computer (the smoke test of a packaged build): KOY_CORS_ORIGINS,
    // loopback origins only.
    cors.extend(
        std::env::var("KOY_CORS_ORIGINS")
            .unwrap_or_default()
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| s.starts_with("http://127.0.0.1:") || s.starts_with("http://localhost:")),
    );
    let overrides = Overrides { env: Some(env), port: Some(0), data_dir: Some(data_dir.clone()), token: Some(token.clone()), version: Some(version.clone()), cors_origins: Some(cors), ..Default::default() };
    let gw = tauri::async_runtime::block_on(koy_gateway::start_server(overrides, Some(store)))?;
    // Signed in to KOY ID in the browser: the browser goes on to the account pages, and KOY comes to the front.
    let h = handle.clone();
    koy_gateway::account::on_signed_in(&gw.ctx, move || {
        if let Some(w) = main_window(&h) {
            focus(&w);
        }
    });

    // Version + changelog; `updatedFrom` is set on the first launch after an update (Help → What's New opens by itself).
    let seen_file = user_data.join("koy-version.json");
    let last_seen = std::fs::read_to_string(&seen_file).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()).and_then(|v| v["version"].as_str().map(str::to_string));
    let updated_from = last_seen.filter(|v| v != &version);
    let _ = std::fs::create_dir_all(&user_data);
    let _ = std::fs::write(&seen_file, json!({ "version": version }).to_string());

    let sh = Arc::new(Shell {
        url: gw.url.clone(),
        token: gw.token.clone(),
        gateway: Mutex::new(Some(gw)),
        user_data,
        isolated,
        version: version.clone(),
        whats_new: Mutex::new(updated_from),
        windows: AtomicU32::new(0),
    });
    app.manage(sh.clone());

    // The KOY CLI finds this running app here and works through it — its tasks, pipelines and AIOps watches show in the
    // app. The file holds this session's local token: readable by you only, removed on quit. Sandbox runs aren't
    // announced: the CLI must never pick them up.
    if env != KoyEnv::Sandbox {
        let f = gateway_file(&sh);
        let _ = std::fs::create_dir_all(f.parent().unwrap());
        let body = json!({ "url": sh.url, "token": sh.token, "pid": std::process::id(), "version": version, "env": env.as_str() }).to_string();
        let _ = write_private(&f, &body);
    }

    if cfg!(target_os = "macos") {
        let m = menu::build(&handle, cfg!(debug_assertions))?;
        app.set_menu(m)?;
    }
    app.on_menu_event(|app, ev| {
        let cmd = ev.id().as_ref().to_string();
        let focused = app.webview_windows().into_values().find(|w| w.is_focused().unwrap_or(false));
        let Some(w) = focused.or_else(|| app.webview_windows().into_values().next()) else { return };
        if cmd == "dev-tools" {
            #[cfg(debug_assertions)]
            if w.is_devtools_open() {
                w.close_devtools();
            } else {
                w.open_devtools();
            }
            return;
        }
        let _ = app.emit_to(EventTarget::webview_window(w.label()), "koy:menu", cmd);
    });
    updates::init(&handle);

    // Non-production runs (sandbox, e2e) may open a folder at launch without the native picker.
    let open = std::env::var("KOY_OPEN").ok().filter(|s| !s.is_empty() && (env != KoyEnv::Production || sh.isolated.is_some()));
    create_window(&handle, open.as_deref())?;
    Ok(())
}

fn write_private(f: &Path, body: &str) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut file = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(f)?;
        file.write_all(body.as_bytes())
    }
    #[cfg(not(unix))]
    std::fs::write(f, body)
}

fn main() {
    // `koy-ide --afliz …`: the built-in afliz commands (what KOY's terminals run when no gateway binary ships alongside).
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("--afliz") {
        let rt = tokio::runtime::Runtime::new().expect("runtime");
        std::process::exit(rt.block_on(koy_gateway::cli::afliz(args[2..].to_vec())));
    }
    // One KOY IDE 2 per profile: opening it again brings the open one forward. A second copy would run its own gateway
    // on the same data folder and take over gateway.json (so afliz would lose the app). Isolated runs (tests, the
    // sandbox, side-by-side test editions with KOY_DATA_DIR) may run side by side.
    let mut builder = tauri::Builder::default();
    if isolated_dir(koy_env()).is_none() {
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            if let Some(w) = main_window(app) {
                focus(&w);
            }
        }));
    }
    let app = builder
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .invoke_handler(tauri::generate_handler![
            pick_folder,
            open_window,
            open_sign_in,
            focus_window,
            app_info,
            whats_new_shown,
            update_state,
            update_check,
            update_install,
            update_download_page,
            move_to_applications,
            update_channel
        ])
        .setup(setup)
        .build(tauri::generate_context!())
        .expect("KOY IDE 2 couldn't start");
    app.run(|app, event| match event {
        // macOS: clicking the Dock icon with no window open opens one.
        #[cfg(target_os = "macos")]
        RunEvent::Reopen { has_visible_windows: false, .. } => {
            let _ = create_window(app, None);
        }
        // macOS keeps running with no window (like every Mac app); elsewhere closing the last window quits.
        RunEvent::ExitRequested { code: None, api, .. } if cfg!(target_os = "macos") => api.prevent_exit(),
        RunEvent::Exit => {
            // "Later": a downloaded update installs as KOY quits.
            let pending = app.try_state::<updates::Shared>().is_some() && updates::state(app).status_is("ready");
            close_gateway(app);
            if pending {
                updates::install(app, false);
            }
        }
        _ => {}
    });
}

#[cfg(test)]
mod tests {
    use super::copy_from_1x;
    use std::fs;

    #[test]
    fn the_first_start_copies_1x_data_and_leaves_1x_as_it_was() {
        let base = std::env::temp_dir().join(format!("koy-1x-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let (old, new) = (base.join("KOY"), base.join("KOY IDE 2"));
        fs::create_dir_all(old.join("koy").join("projects")).unwrap();
        fs::write(old.join("koy").join("global.json"), "{}").unwrap();
        fs::write(old.join("koy").join("projects").join("p.json"), "{\"tasks\":[]}").unwrap();
        fs::write(old.join("koy").join("gateway.json"), "{\"url\":\"old\"}").unwrap();
        fs::write(old.join("Local State"), "{}").unwrap();
        fs::write(old.join("Cache"), "chromium cache").unwrap();
        assert!(copy_from_1x(&old, &new).unwrap());
        assert!(new.join("koy").join("global.json").is_file() && new.join("koy").join("projects").join("p.json").is_file());
        assert!(new.join("Local State").is_file());
        assert!(!new.join("koy").join("gateway.json").exists(), "1.x's running gateway isn't 2's");
        assert!(!new.join("Cache").exists(), "only KOY's data, not Electron's caches");
        assert!(old.join("koy").join("gateway.json").is_file() && old.join("koy").join("global.json").is_file(), "1.x is left as it was");
        // Only once: KOY IDE 2's own folder is never overwritten.
        fs::write(new.join("koy").join("global.json"), "{\"mine\":true}").unwrap();
        assert!(!copy_from_1x(&old, &new).unwrap());
        assert_eq!(fs::read_to_string(new.join("koy").join("global.json")).unwrap(), "{\"mine\":true}");
        // No 1.x: nothing to copy.
        assert!(!copy_from_1x(&base.join("none"), &base.join("fresh")).unwrap());
        let _ = fs::remove_dir_all(&base);
    }
}
