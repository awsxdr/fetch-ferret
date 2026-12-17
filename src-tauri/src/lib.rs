//! Thin Tauri shell: commands that call into `fetchferret-core`, plus the file watcher.

use std::{collections::HashMap, path::PathBuf, sync::Mutex};

use fetchferret_core::{
    http::{self, HttpResponse},
    model::HttpRequest,
    project::{self, LoadedRequest, Project, SaveResult},
    yaml,
};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use tauri::{AppHandle, Emitter, State};
use tokio::sync::oneshot;

#[derive(Default)]
struct AppState {
    open: Mutex<Option<(PathBuf, RecommendedWatcher)>>,
    in_flight: Mutex<HashMap<String, oneshot::Sender<()>>>,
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
async fn send_request(
    state: State<'_, AppState>,
    id: String,
    request: HttpRequest,
) -> Result<HttpResponse, String> {
    let root = state.root()?;
    let (tx, rx) = oneshot::channel();
    state.in_flight.lock().unwrap().insert(id.clone(), tx);
    let result = tokio::select! {
        r = http::send(&root, &request) => r,
        _ = rx => Err("cancelled".into()),
    };
    state.in_flight.lock().unwrap().remove(&id);
    result
}

#[tauri::command]
fn cancel_request(state: State<AppState>, id: String) {
    if let Some(tx) = state.in_flight.lock().unwrap().remove(&id) {
        let _ = tx.send(());
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(AppState::default())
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
        ])
        .run(tauri::generate_context!())
        .expect("error while running FetchFerret");
}
