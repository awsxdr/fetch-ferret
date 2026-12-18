//! The menu bar.
//!
//! The menu is the system's own: the bar at the top of the screen on macOS and the window's menu
//! bar elsewhere, so that it's reachable by keyboard and with a screen reader without any work
//! of ours. An item does nothing itself. It sends its id to the page as a `menu` event, and the
//! page does what the button for it would. That keeps what a command does in one place.
//!
//! Where an item lives follows each platform's habit. On macOS the application menu has About,
//! Settings and Quit, and elsewhere they're in Help and File.

use std::collections::HashMap;

use tauri::{
    AppHandle, Wry,
    menu::{
        IsMenuItem, Menu, MenuBuilder, MenuItem, MenuItemBuilder, PredefinedMenuItem, Submenu,
        SubmenuBuilder,
    },
};

/// The items whose enabled state changes while the app is used, by id.
pub struct Items(HashMap<&'static str, MenuItem<Wry>>);

fn item(
    app: &AppHandle,
    items: &mut HashMap<&'static str, MenuItem<Wry>>,
    id: &'static str,
    label: &str,
    shortcut: Option<&str>,
    enabled: bool,
) -> tauri::Result<MenuItem<Wry>> {
    let mut builder = MenuItemBuilder::with_id(id, label).enabled(enabled);
    if let Some(shortcut) = shortcut {
        builder = builder.accelerator(shortcut);
    }
    let made = builder.build(app)?;
    items.insert(id, made.clone());
    Ok(made)
}

pub fn build(app: &AppHandle) -> tauri::Result<(Menu<Wry>, Items)> {
    let mut items = HashMap::new();
    let mut make =
        |id, label: &str, shortcut, enabled| item(app, &mut items, id, label, shortcut, enabled);

    // What's always there.
    let new_project = make("new-project", "Project…", Some("CmdOrCtrl+Shift+N"), true)?;
    let open_project = make("open-project", "Open project…", Some("CmdOrCtrl+O"), true)?;
    let import_postman = make("import-postman", "Postman collection…", None, true)?;
    let settings = make("settings", "Settings…", Some("CmdOrCtrl+,"), true)?;
    let exit = make(
        "exit",
        if cfg!(target_os = "macos") {
            "Quit FetchFerret"
        } else {
            "Exit"
        },
        cfg!(target_os = "macos").then_some("CmdOrCtrl+Q"),
        true,
    )?;
    let about = make(
        "about",
        if cfg!(target_os = "macos") {
            "About FetchFerret"
        } else {
            "About"
        },
        None,
        true,
    )?;

    // What needs a project, or something open in it.
    let new_http = make("new-http", "HTTP request", Some("CmdOrCtrl+N"), false)?;
    let new_sse = make("new-sse", "Server-sent events request", None, false)?;
    let new_ws = make("new-ws", "WebSocket request", None, false)?;
    let new_curl = make("new-curl", "From a curl command…", None, false)?;
    let new_environment = make("new-environment", "Environment…", None, false)?;
    let new_collection = make("new-collection", "Collection…", None, false)?;
    let save = make("save", "Save", Some("CmdOrCtrl+S"), false)?;
    let rename = make("rename", "Rename…", None, false)?;
    let delete = make("delete", "Delete…", None, false)?;
    let close_tab = make("close-tab", "Close tab", Some("CmdOrCtrl+W"), false)?;
    let copy_curl = make("copy-curl", "Copy as curl command…", None, false)?;
    let variables = make("variables", "Variables…", None, false)?;
    let project_settings = make("project-settings", "Project settings…", None, false)?;
    let cookies = make("cookies", "Cookies…", None, false)?;

    let request = Submenu::with_items(
        app,
        "Request",
        true,
        &[&new_http, &new_sse, &new_ws, &new_curl],
    )?;
    let new = Submenu::with_items(
        app,
        "New",
        true,
        &[
            &new_project,
            &request as &dyn IsMenuItem<Wry>,
            &new_collection,
            &new_environment,
        ],
    )?;
    let import = Submenu::with_items(app, "Import", true, &[&import_postman])?;

    let mut file = SubmenuBuilder::new(app, "File")
        .item(&new)
        .item(&open_project)
        .item(&import)
        .separator()
        .item(&save)
        .item(&rename)
        .item(&delete)
        .item(&close_tab);
    if cfg!(not(target_os = "macos")) {
        file = file.separator().item(&settings).separator().item(&exit);
    }
    let file = file.build()?;

    let edit = SubmenuBuilder::new(app, "Edit")
        .undo()
        .redo()
        .separator()
        .cut()
        .copy()
        .paste()
        .select_all()
        .separator()
        .item(&copy_curl)
        .build()?;

    let project = SubmenuBuilder::new(app, "Project")
        .item(&variables)
        .item(&project_settings)
        .item(&cookies)
        .build()?;

    let mut menu = MenuBuilder::new(app);
    if cfg!(target_os = "macos") {
        let application = SubmenuBuilder::new(app, "FetchFerret")
            .item(&about)
            .separator()
            .item(&settings)
            .separator()
            .hide()
            .hide_others()
            .show_all()
            .separator()
            .item(&exit)
            .build()?;
        menu = menu.item(&application);
    }
    menu = menu.item(&file).item(&edit).item(&project);
    if cfg!(target_os = "macos") {
        let window = SubmenuBuilder::new(app, "Window")
            .item(&PredefinedMenuItem::minimize(app, None)?)
            .item(&PredefinedMenuItem::maximize(app, None)?)
            .build()?;
        menu = menu.item(&window);
    } else {
        let help = SubmenuBuilder::new(app, "Help").item(&about).build()?;
        menu = menu.item(&help);
    }
    Ok((menu.build()?, Items(items)))
}

/// What's open, which decides what the menu can do.
#[tauri::command]
pub fn set_menu_state(
    items: tauri::State<Items>,
    project: bool,
    tab: bool,
    saved: bool,
    curl: bool,
) {
    let enabled = |id: &str, on: bool| {
        if let Some(item) = items.0.get(id) {
            let _ = item.set_enabled(on);
        }
    };
    for id in [
        "new-http",
        "new-sse",
        "new-ws",
        "new-curl",
        "new-environment",
        "new-collection",
        "variables",
        "project-settings",
        "cookies",
    ] {
        enabled(id, project);
    }
    for id in ["save", "close-tab"] {
        enabled(id, tab);
    }
    for id in ["rename", "delete"] {
        enabled(id, saved);
    }
    enabled("copy-curl", curl);
}

/// Opens the project's home page in the browser, for the About box.
#[tauri::command]
pub fn open_repository() -> Result<(), String> {
    webbrowser::open(REPOSITORY).map_err(|e| e.to_string())
}

pub const REPOSITORY: &str = "https://github.com/awsxdr/fetch-ferret";
