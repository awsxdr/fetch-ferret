//! Thin Tauri shell: commands that call into `fetchferret-core`, plus the file watcher.

mod variables;

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex},
};

use fetchferret_core::{
    model::HttpRequest,
    model::Param,
    model::ScopeConfig,
    project::{self, LoadedRequest, LoadedScope, Project, SaveResult, ScopeChange},
    runner::{self, RunReport, Setup},
    script::Cancel,
    vars::{Context, InheritedHeader, VariableInfo},
    yaml,
};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use tauri::{AppHandle, Emitter, Manager, State};

#[derive(Default)]
struct AppState {
    open: Mutex<Option<(PathBuf, RecommendedWatcher)>>,
    in_flight: Mutex<HashMap<String, Arc<Cancel>>>,
}

impl AppState {
    fn root(&self) -> Result<PathBuf, String> {
        let open = self.open.lock().unwrap();
        open.as_ref()
            .map(|(root, _)| root.clone())
            .ok_or_else(|| "no project is open".into())
    }
}

fn watch(app: &AppHandle, state: &AppState, root: PathBuf) -> Result<(), String> {
    let app = app.clone();
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        if event.is_ok_and(|e| !matches!(e.kind, EventKind::Access(_))) {
            let _ = app.emit("project-changed", ());
        }
    })
    .map_err(|e| e.to_string())?;
    watcher
        .watch(&root, RecursiveMode::Recursive)
        .map_err(|e| e.to_string())?;
    *state.open.lock().unwrap() = Some((root, watcher));
    Ok(())
}

/// A project folder passed on the command line: `fetchferret path/to/project`.
#[tauri::command]
fn startup_path() -> Option<String> {
    let path = std::path::absolute(std::env::args().nth(1)?).ok()?;
    Some(path.to_string_lossy().into())
}

#[tauri::command]
fn open_project(app: AppHandle, state: State<AppState>, path: String) -> Result<Project, String> {
    let root = PathBuf::from(path);
    let project = project::open(&root)?;
    watch(&app, &state, root)?;
    Ok(project)
}

#[tauri::command]
fn create_project(app: AppHandle, state: State<AppState>, path: String) -> Result<Project, String> {
    let root = PathBuf::from(path);
    let name = root
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let project = project::create(&root, &name)?;
    watch(&app, &state, root)?;
    Ok(project)
}

#[tauri::command]
fn refresh_project(state: State<AppState>) -> Result<Project, String> {
    project::open(&state.root()?)
}

#[tauri::command]
fn load_request(state: State<AppState>, path: String) -> Result<LoadedRequest, String> {
    project::load(&state.root()?, &path)
}

#[tauri::command]
fn save_request(
    state: State<AppState>,
    path: String,
    base: Option<String>,
    request: HttpRequest,
) -> Result<SaveResult, String> {
    project::save(&state.root()?, &path, base.as_deref(), &request)
}

/// What the file would contain if `request` were saved over `base`.
#[tauri::command]
fn preview_request(base: Option<String>, request: HttpRequest) -> Result<String, String> {
    match base.and_then(|b| yaml::update_request(&b, &request).ok()) {
        Some(text) => Ok(text),
        None => yaml::new_request(&request),
    }
}

#[tauri::command]
fn create_request(
    state: State<AppState>,
    name: String,
    request: HttpRequest,
) -> Result<String, String> {
    project::create_request(&state.root()?, &name, &request)
}

#[tauri::command]
fn rename_request(state: State<AppState>, path: String, name: String) -> Result<String, String> {
    project::rename_request(&state.root()?, &path, &name)
}

/// Moves a request to the recycle bin, so a slip of the mouse can be undone.
#[tauri::command]
fn delete_request(state: State<AppState>, path: String) -> Result<(), String> {
    let file = project::request_file(&state.root()?, &path)?;
    trash::delete(&file).map_err(|e| format!("couldn't move {path} to the recycle bin: {e}"))
}

#[tauri::command]
fn load_scope(state: State<AppState>, file: String) -> Result<LoadedScope, String> {
    project::load_scope(&state.root()?, &file)
}

#[tauri::command]
fn save_scope(
    state: State<AppState>,
    file: String,
    base: Option<String>,
    config: ScopeConfig,
) -> Result<SaveResult, String> {
    project::save_scope(&state.root()?, &file, base.as_deref(), &config)
}

#[tauri::command]
fn save_scopes(state: State<AppState>, changes: Vec<ScopeChange>) -> Result<(), String> {
    project::save_scopes(&state.root()?, &changes)
}

#[tauri::command]
fn create_environment(state: State<AppState>, name: String) -> Result<(), String> {
    project::create_environment(&state.root()?, &name)
}

#[tauri::command]
fn unignored_dotenv(state: State<AppState>) -> Result<Vec<String>, String> {
    Ok(project::unignored_dotenv(&state.root()?))
}

#[tauri::command]
fn get_environment(
    state: State<AppState>,
    store: State<variables::Store>,
) -> Result<Option<String>, String> {
    Ok(store.environment(&state.root()?))
}

#[tauri::command]
fn set_environment(
    state: State<AppState>,
    store: State<variables::Store>,
    name: Option<String>,
) -> Result<(), String> {
    store.set_environment(&state.root()?, name)
}

#[tauri::command]
fn list_variables(
    state: State<AppState>,
    store: State<variables::Store>,
    environment: Option<String>,
) -> Result<Vec<VariableInfo>, String> {
    store.describe(&state.root()?, environment.as_deref())
}

#[tauri::command]
fn set_secret(
    state: State<AppState>,
    store: State<variables::Store>,
    environment: Option<String>,
    name: String,
    value: Option<String>,
) -> Result<(), String> {
    store.set_secret(&state.root()?, environment.as_deref(), &name, value)
}

#[tauri::command]
fn inherited_headers(
    state: State<AppState>,
    path: Option<String>,
    headers: Vec<Param>,
) -> Result<Vec<InheritedHeader>, String> {
    // Values are shown as written, so no environment or env vars are needed.
    let no_env = |_: &str| None;
    let context = Context::load(&state.root()?, path.as_deref(), None, &no_env)?;
    Ok(context.inherited_headers(&headers))
}

/// What would stop this request from being sent, if anything.
#[tauri::command]
fn check_request(
    state: State<AppState>,
    store: State<variables::Store>,
    path: Option<String>,
    request: HttpRequest,
) -> Result<Option<String>, String> {
    let root = state.root()?;
    // A script that runs first may set the variables that are missing now.
    if store.has_pre_scripts(&root, path.as_deref(), &request)? {
        return Ok(None);
    }
    Ok(store.prepare(&root, path.as_deref(), &request).err())
}

#[tauri::command]
async fn send_request(
    state: State<'_, AppState>,
    store: State<'_, variables::Store>,
    id: String,
    path: Option<String>,
    request: HttpRequest,
) -> Result<RunReport, String> {
    let root = state.root()?;
    let environment = store.environment(&root);
    let cancel = Arc::new(Cancel::default());
    state
        .in_flight
        .lock()
        .unwrap()
        .insert(id.clone(), cancel.clone());
    let setup = Setup::new(
        root.clone(),
        environment.clone(),
        variables::system(),
        store.session(&root, environment.as_deref()),
        cancel,
    );
    let report = runner::run(setup, path, request).await;
    state.in_flight.lock().unwrap().remove(&id);
    Ok(report)
}

#[tauri::command]
fn cancel_request(state: State<AppState>, id: String) {
    if let Some(cancel) = state.in_flight.lock().unwrap().remove(&id) {
        cancel.cancel();
    }
}

/// Forgets a value that a script set.
#[tauri::command]
fn clear_script_value(
    state: State<AppState>,
    store: State<variables::Store>,
    environment: Option<String>,
    name: String,
) -> Result<(), String> {
    store.clear_script_value(&state.root()?, environment.as_deref(), &name);
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(AppState::default())
        .setup(|app| {
            // The override exists so tests don't touch the real app data folder.
            let dir = match std::env::var_os("FETCHFERRET_DATA_DIR") {
                Some(dir) => PathBuf::from(dir),
                None => app.path().app_data_dir()?,
            };
            app.manage(variables::Store::load(&dir));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            startup_path,
            open_project,
            create_project,
            refresh_project,
            load_request,
            save_request,
            preview_request,
            create_request,
            send_request,
            cancel_request,
            rename_request,
            delete_request,
            load_scope,
            save_scope,
            save_scopes,
            create_environment,
            get_environment,
            set_environment,
            list_variables,
            set_secret,
            clear_script_value,
            check_request,
            inherited_headers,
            unignored_dotenv,
        ])
        .run(tauri::generate_context!())
        .expect("error while running FetchFerret");
}
