//! `window.koy` — what KOY's pages get from the desktop shell (the same interface the Electron preload exposed):
//! the gateway's address and token, the native folder picker, windows, sign-in in the default browser, app info,
//! updates and menu commands. Injected before the page's own scripts, and only into KOY's own pages.

pub fn script(gateway_url: &str, token: &str, platform: &str, open_folder: Option<&str>, dev_url: Option<&str>) -> String {
    let j = |s: &str| serde_json::to_string(s).unwrap();
    let open = open_folder.map(j).unwrap_or_else(|| "null".into());
    let dev = dev_url.map(j).unwrap_or_else(|| "null".into());
    format!(
        r#"(() => {{
  const own = ['tauri://localhost', 'http://tauri.localhost', 'https://tauri.localhost'];
  const dev = {dev};
  if (!own.includes(location.origin) && !(dev && location.href.startsWith(dev))) return;
  // A window opened for a folder: the app reads it from ?open= (as it did in the Electron shell).
  const open = {open};
  if (open && !new URLSearchParams(location.search).has('open')) history.replaceState(null, '', location.pathname + '?open=' + encodeURIComponent(open) + location.hash);
  const T = () => window.__TAURI__;
  const invoke = (cmd, args) => T().core.invoke(cmd, args);
  /** Events for this window only; returns an unsubscribe function right away (the listener is set up asynchronously). */
  const on = (event, cb) => {{
    let off = null, gone = false;
    const start = () => T().webviewWindow.getCurrentWebviewWindow().listen(event, (e) => cb(e.payload)).then((u) => {{ if (gone) u(); else off = u; }});
    if (T()) start(); else window.addEventListener('DOMContentLoaded', start, {{ once: true }});
    return () => {{ gone = true; if (off) off(); }};
  }};
  Object.defineProperty(window, 'koy', {{ configurable: false, writable: false, value: Object.freeze({{
    gatewayUrl: {url}, token: {token}, platform: {platform},
    pickFolder: () => invoke('pick_folder'),
    openWindow: (folder) => invoke('open_window', {{ folder: String(folder) }}),
    openSignIn: (url) => invoke('open_sign_in', {{ url: String(url) }}),
    focusWindow: () => invoke('focus_window'),
    appInfo: () => invoke('app_info'),
    whatsNewShown: () => invoke('whats_new_shown'),
    updates: Object.freeze({{
      state: () => invoke('update_state'),
      check: () => invoke('update_check'),
      install: () => invoke('update_install'),
      openDownloadPage: () => invoke('update_download_page'),
      moveToApplications: () => invoke('move_to_applications'),
      setChannel: (channel) => invoke('update_channel', {{ channel }}),
      onChange: (cb) => on('koy:update', cb),
    }}),
    onMenu: (cb) => on('koy:menu', cb),
    // Windows: no system title bar (main.rs create_window), so the top bar draws – ☐ ✕ with these.
    win: Object.freeze({{
      minimize: () => T().window.getCurrentWindow().minimize(),
      toggleMaximize: () => T().window.getCurrentWindow().toggleMaximize(),
      close: () => T().window.getCurrentWindow().close(),
      isMaximized: () => T().window.getCurrentWindow().isMaximized(),
      onResized: (cb) => {{ let off = null, gone = false; T().window.getCurrentWindow().onResized(() => cb()).then((u) => {{ if (gone) u(); else off = u; }}); return () => {{ gone = true; if (off) off(); }}; }},
    }}),
  }}) }});
}})();"#,
        url = j(gateway_url),
        token = j(token),
        platform = j(platform),
    )
}
