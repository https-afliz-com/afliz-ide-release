//! The native menu (macOS; Windows and Linux draw the same menu row inside the window). Items forward a command string
//! to the focused window — the same commands the in-window menu uses.

use tauri::menu::{AboutMetadataBuilder, Menu, MenuItemBuilder, PredefinedMenuItem, SubmenuBuilder};
use tauri::{AppHandle, Runtime};

/// The product name this build was made as ("KOY IDE 2", or a side-by-side test edition built with --name): window titles,
/// menus, the data folder and the keychain entries follow it.
static NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();
pub fn set_app_name(n: &str) {
    let _ = NAME.set(n.to_string());
}
pub fn app_name() -> &'static str {
    NAME.get().map(String::as_str).unwrap_or("KOY IDE 2")
}

pub fn build<R: Runtime>(app: &AppHandle<R>, dev_tools: bool) -> tauri::Result<Menu<R>> {
    let name = app_name();
    let item = |id: &str, label: &str, accel: Option<&str>| {
        let b = MenuItemBuilder::with_id(id, label);
        match accel {
            Some(a) => b.accelerator(a).build(app),
            None => b.build(app),
        }
    };
    let about = AboutMetadataBuilder::new()
        .name(Some(name))
        .version(Some(app.package_info().version.to_string()))
        .copyright(Some("Copyright © 2026 Anh Luu Services Co. Ltd. — Business Source License 1.1"))
        .build();
    let app_menu = SubmenuBuilder::new(app, name)
        .item(&PredefinedMenuItem::about(app, Some(&format!("About {name}")), Some(about))?)
        .item(&item("check-updates", "Check for Updates…", None)?)
        .separator()
        .services()
        .separator()
        .item(&PredefinedMenuItem::hide(app, Some(&format!("Hide {name}")))?)
        .hide_others()
        .show_all()
        .separator()
        .item(&PredefinedMenuItem::quit(app, Some(&format!("Quit {name}")))?)
        .build()?;
    let file = SubmenuBuilder::new(app, "File")
        .item(&item("open-folder", "Open Folder…", Some("CmdOrCtrl+O"))?)
        .item(&item("close-folder", "Close Folder", None)?)
        .item(&item("settings", "Settings", Some("CmdOrCtrl+,"))?)
        .separator()
        .item(&PredefinedMenuItem::close_window(app, None)?)
        .build()?;
    let edit = SubmenuBuilder::new(app, "Edit").undo().redo().separator().cut().copy().paste().select_all().build()?;
    let mut view = SubmenuBuilder::new(app, "View")
        .item(&item("rail:explorer", "Explorer", Some("CmdOrCtrl+Shift+E"))?)
        .item(&item("rail:scm", "Source Control", Some("CmdOrCtrl+Shift+G"))?)
        .item(&item("rail:agents", "Manage Agents", None)?)
        .item(&item("rail:tasks", "Tasks", None)?)
        .item(&item("rail:connections", "Connections", None)?)
        .separator()
        .item(&item("focus", "Focus Mode", Some("CmdOrCtrl+Shift+F"))?)
        .fullscreen();
    if dev_tools {
        view = view.item(&item("dev-tools", "Toggle Developer Tools", Some("Alt+CmdOrCtrl+I"))?);
    }
    let view = view.build()?;
    let task = SubmenuBuilder::new(app, "Task").item(&item("new-task", "New Task…", Some("CmdOrCtrl+Shift+T"))?).build()?;
    let window = SubmenuBuilder::new(app, "Window").minimize().maximize().separator().close_window().build()?;
    let help = SubmenuBuilder::new(app, "Help").item(&item("whats-new", "What's New", None)?).item(&item("feedback", "Send Feedback…", None)?).build()?;
    Menu::with_items(app, &[&app_menu, &file, &edit, &view, &task, &window, &help])
}
