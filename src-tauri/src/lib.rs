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
    runner::{self, RunReport, Setup, StreamRun},
    script::Cancel,
    stream::{Batch, Session},
    vars::{Context, InheritedHeader, VariableInfo},
    yaml,
};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

/// A request tab's live connection. Tabs are identified by the id the UI gives them.
struct StreamEntry {
    session: Arc<Session>,
    cancel: Arc<Cancel>,
}

#[derive(Default)]
struct AppState {
    open: Mutex<Option<(PathBuf, RecommendedWatcher)>>,
    in_flight: Mutex<HashMap<String, Arc<Cancel>>>,
    streams: Mutex<HashMap<String, StreamEntry>>,
}

impl AppState {
    /// Closes every connection, such as when another project is opened.
    fn close_streams(&self) {
        for (_, entry) in self.streams.lock().unwrap().drain() {
            entry.cancel.cancel();
            entry.session.disconnect();
        }
    }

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
    state.close_streams();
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
    state.close_streams();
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
    if let Some(entry) = state.streams.lock().unwrap().get(&id) {
        entry.cancel.cancel();
        entry.session.disconnect();
    }
}

/// New events and state for one tab's live connection.
#[derive(Serialize, Clone)]
struct StreamUpdate {
    id: String,
    #[serde(flatten)]
    batch: Batch,
}

/// Passes a session's events on to the UI until the connection is closed for good.
fn forward(app: AppHandle, id: String, session: Arc<Session>) {
    tauri::async_runtime::spawn(async move {
        while let Some(batch) = session.next_batch().await {
            let update = StreamUpdate {
                id: id.clone(),
                batch,
            };
            if app.emit("stream-events", update).is_err() {
                return;
            }
        }
    });
}

#[derive(Serialize, Clone)]
struct StreamFinished {
    id: String,
    report: RunReport,
}

/// Runs the Post scripts when the connection closes, and tells the UI how they went.
fn finish_when_closed(app: AppHandle, id: String, run: Arc<StreamRun>) {
    tauri::async_runtime::spawn(async move {
        run.session().closed().await;
        let report = run.finish().await;
        let _ = app.emit("stream-finished", StreamFinished { id, report });
    });
}

/// The tab's session, which a new connection reuses so the log carries on.
fn session_for(
    state: &AppState,
    id: &str,
    request: &HttpRequest,
    cancel: &Arc<Cancel>,
) -> Arc<Session> {
    let mut streams = state.streams.lock().unwrap();
    let session = match streams.get(id) {
        Some(entry) if entry.session.kind() == request.kind => entry.session.clone(),
        _ => Arc::new(Session::new(
            request.kind,
            tauri::async_runtime::handle().inner().clone(),
        )),
    };
    streams.insert(
        id.to_string(),
        StreamEntry {
            session: session.clone(),
            cancel: cancel.clone(),
        },
    );
    session
}

fn stream_setup(
    state: &AppState,
    store: &variables::Store,
) -> Result<(Arc<Setup>, Arc<Cancel>), String> {
    let root = state.root()?;
    let environment = store.environment(&root);
    let cancel = Arc::new(Cancel::default());
    let setup = Setup::new(
        root.clone(),
        environment.clone(),
        variables::system(),
        store.session(&root, environment.as_deref()),
        cancel.clone(),
    );
    Ok((setup, cancel))
}

/// Runs the Pre scripts and opens the connection. What the scripts have written so far comes
/// back now; what the Post scripts write comes later, as a `stream-finished` event.
#[tauri::command]
async fn stream_connect(
    app: AppHandle,
    state: State<'_, AppState>,
    store: State<'_, variables::Store>,
    id: String,
    path: Option<String>,
    request: HttpRequest,
) -> Result<RunReport, String> {
    let (setup, cancel) = stream_setup(&state, &store)?;
    if let Some(entry) = state.streams.lock().unwrap().get(&id)
        && !entry.session.is_closed()
        && !matches!(entry.session.state(), fetchferret_core::stream::State::Idle)
    {
        return Err("already connected".into());
    }
    let session = session_for(&state, &id, &request, &cancel);
    let run = match runner::start_stream(setup, session.clone(), path, request).await {
        Ok(run) => Arc::new(run),
        Err(report) => return Ok(*report),
    };
    forward(app.clone(), id.clone(), session);
    match run.connect().await {
        Ok(_) => {
            finish_when_closed(app, id, run.clone());
            Ok(run.report_so_far(None))
        }
        Err(e) => Ok(run.report_so_far(Some(e))),
    }
}

/// Runs the Tests script of a streaming request, which opens and closes the connection itself.
#[tauri::command]
async fn stream_test(
    app: AppHandle,
    state: State<'_, AppState>,
    store: State<'_, variables::Store>,
    id: String,
    path: Option<String>,
    request: HttpRequest,
) -> Result<RunReport, String> {
    let (setup, cancel) = stream_setup(&state, &store)?;
    if let Some(entry) = state.streams.lock().unwrap().get(&id)
        && matches!(
            entry.session.state(),
            fetchferret_core::stream::State::Connecting
                | fetchferret_core::stream::State::Open
                | fetchferret_core::stream::State::Reconnecting { .. }
        )
    {
        return Err("disconnect before running the test".into());
    }
    let session = session_for(&state, &id, &request, &cancel);
    let run = match runner::start_stream(setup, session.clone(), path, request).await {
        Ok(run) => run,
        Err(report) => return Ok(*report),
    };
    forward(app, id, session);
    let error = run.run_test().await;
    let mut report = run.finish().await;
    report.error = error.or(report.error);
    Ok(report)
}

#[tauri::command]
fn stream_send(
    state: State<AppState>,
    store: State<variables::Store>,
    id: String,
    text: String,
) -> Result<(), String> {
    let root = state.root()?;
    let session = state
        .streams
        .lock()
        .unwrap()
        .get(&id)
        .map(|e| e.session.clone())
        .ok_or("not connected")?;
    session.send(store.expand(&root, &text)?)
}

/// Closes the connection. The Post scripts still run.
#[tauri::command]
fn stream_disconnect(state: State<AppState>, id: String) {
    if let Some(entry) = state.streams.lock().unwrap().get(&id) {
        entry.session.disconnect();
    }
}

#[tauri::command]
fn stream_clear(state: State<AppState>, id: String) {
    if let Some(entry) = state.streams.lock().unwrap().get(&id) {
        entry.session.clear_log();
    }
}

/// Forgets a tab's connection, such as when the tab is closed.
#[tauri::command]
fn stream_forget(state: State<AppState>, id: String) {
    if let Some(entry) = state.streams.lock().unwrap().remove(&id) {
        entry.cancel.cancel();
        entry.session.disconnect();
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
            stream_connect,
            stream_test,
            stream_send,
            stream_disconnect,
            stream_clear,
            stream_forget,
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
