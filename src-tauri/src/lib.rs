//! Thin Tauri shell: commands that call into `fetchferret-core`, plus the file watcher.

mod menu;
mod variables;

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex},
};

use fetchferret_core::{
    collection::{self, Collection, ProgressEvent, RunOutcome},
    cookies::CookieInfo,
    curl::{self, CurlShell},
    history::{HistoryEntry, HistorySummary},
    model::HttpRequest,
    model::Param,
    model::ScopeConfig,
    network::{Network, NetworkSettings},
    oauth,
    postman::{self, PostmanImport},
    project::{
        self, LoadedCollection, LoadedRequest, LoadedScope, Project, SaveResult, ScopeChange,
    },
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
fn load_collection(state: State<AppState>, name: String) -> Result<LoadedCollection, String> {
    project::load_collection(&state.root()?, &name)
}

#[tauri::command]
fn save_collection(
    state: State<AppState>,
    name: String,
    base: Option<String>,
    collection: Collection,
) -> Result<SaveResult, String> {
    project::save_collection(&state.root()?, &name, base.as_deref(), &collection)
}

#[tauri::command]
fn create_collection(state: State<AppState>, name: String) -> Result<String, String> {
    let name = name.trim().to_string();
    project::create_collection(&state.root()?, &name)?;
    Ok(name)
}

#[tauri::command]
fn rename_collection(
    state: State<AppState>,
    name: String,
    new_name: String,
) -> Result<String, String> {
    project::rename_collection(&state.root()?, &name, &new_name)
}

/// Moves a collection to the recycle bin. The requests it lists aren't touched.
#[tauri::command]
fn delete_collection(state: State<AppState>, name: String) -> Result<(), String> {
    let file = project::collection_path(&state.root()?, &name)?;
    trash::delete(&file).map_err(|e| format!("couldn't move {name} to the recycle bin: {e}"))
}

/// Runs a collection as it's shown, saved or not. What its scripts set stays in the run: it
/// starts with what's typed in this session and none of what scripts have set, and gives
/// nothing back. `id` names the tab, for progress and for cancelling.
#[tauri::command]
async fn run_collection(
    app: AppHandle,
    state: State<'_, AppState>,
    store: State<'_, variables::Store>,
    id: String,
    collection: Collection,
) -> Result<RunOutcome, String> {
    let root = state.root()?;
    let environment = store.environment(&root);
    let session = store
        .session(&root, environment.as_deref())
        .lock()
        .unwrap()
        .clone();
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
        Arc::new(Mutex::new(collection::fresh_values(&session))),
        cancel,
        store.network(&root, environment.as_deref()),
        store.history(&root),
    );
    let (events, tab) = (app.clone(), id.clone());
    let outcome = collection::run(setup, &collection, move |progress| {
        let _ = events.emit(
            "collection-progress",
            ProgressEvent {
                id: tab.clone(),
                progress,
            },
        );
    })
    .await;
    state.in_flight.lock().unwrap().remove(&id);
    // Every request that ran is in its own history now.
    let _ = app.emit("history-changed", ());
    outcome
}

/// Reads the Postman exports at `paths` and converts them, without writing anything.
fn read_postman(paths: &[String]) -> Result<PostmanImport, String> {
    const MAX: u64 = 200 * 1024 * 1024;
    let mut inputs = vec![];
    for path in paths {
        let size = std::fs::metadata(path)
            .map_err(|e| format!("couldn't read {path}: {e}"))?
            .len();
        if size > MAX {
            return Err(format!(
                "{path} is larger than 200 MB, which is too big to import"
            ));
        }
        let text =
            std::fs::read_to_string(path).map_err(|e| format!("couldn't read {path}: {e}"))?;
        let name = PathBuf::from(path)
            .file_name()
            .map_or_else(|| path.clone(), |n| n.to_string_lossy().into_owned());
        inputs.push((name, text));
    }
    postman::convert(&inputs)
}

/// What importing these Postman exports would make, and what couldn't be converted.
#[tauri::command]
fn postman_preview(paths: Vec<String>) -> Result<PostmanImport, String> {
    read_postman(&paths)
}

/// Imports the Postman exports as a new project in `destination`, which must be new or empty,
/// and opens it.
#[tauri::command]
fn postman_import(
    app: AppHandle,
    state: State<AppState>,
    paths: Vec<String>,
    destination: String,
) -> Result<Project, String> {
    let converted = read_postman(&paths)?;
    let root = PathBuf::from(destination);
    let project = postman::write(&root, &converted)?;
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
fn delete_request(
    state: State<AppState>,
    store: State<variables::Store>,
    path: String,
) -> Result<(), String> {
    let root = state.root()?;
    let file = project::request_file(&root, &path)?;
    trash::delete(&file).map_err(|e| format!("couldn't move {path} to the recycle bin: {e}"))?;
    store.history(&root).clear(&path);
    Ok(())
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
    app: AppHandle,
    state: State<'_, AppState>,
    store: State<'_, variables::Store>,
    id: String,
    path: Option<String>,
    key: String,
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
        store.network(&root, environment.as_deref()),
        store.history(&root),
    );
    let report = runner::run(setup, path, Some(key), request).await;
    state.in_flight.lock().unwrap().remove(&id);
    // Requests were added to the history, and cookies may have changed.
    let _ = app.emit("history-changed", ());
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
        store.network(&root, environment.as_deref()),
        store.history(&root),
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

#[tauri::command]
fn list_history(
    state: State<AppState>,
    store: State<variables::Store>,
    key: String,
) -> Result<Vec<HistorySummary>, String> {
    Ok(store.history(&state.root()?).list(&key))
}

/// One history entry. Secrets are masked unless `reveal` is set.
#[tauri::command]
fn get_history(
    state: State<AppState>,
    store: State<variables::Store>,
    id: u64,
    reveal: bool,
) -> Result<Option<HistoryEntry>, String> {
    Ok(store.history(&state.root()?).get(id, reveal))
}

/// The request as it was written, to open it again.
#[tauri::command]
fn history_source(
    state: State<AppState>,
    store: State<variables::Store>,
    id: u64,
) -> Result<Option<HttpRequest>, String> {
    Ok(store.history(&state.root()?).source(id))
}

#[tauri::command]
fn delete_history(
    app: AppHandle,
    state: State<AppState>,
    store: State<variables::Store>,
    id: u64,
) -> Result<(), String> {
    store.history(&state.root()?).remove(id);
    let _ = app.emit("history-changed", ());
    Ok(())
}

#[tauri::command]
fn clear_history(
    app: AppHandle,
    state: State<AppState>,
    store: State<variables::Store>,
    key: String,
) -> Result<(), String> {
    store.history(&state.root()?).clear(&key);
    let _ = app.emit("history-changed", ());
    Ok(())
}

/// A request was saved or renamed, so its history moves with it.
#[tauri::command]
fn move_history(
    state: State<AppState>,
    store: State<variables::Store>,
    from: String,
    to: String,
) -> Result<(), String> {
    store.history(&state.root()?).rename(&from, &to);
    Ok(())
}

/// Reads a pasted curl command. `shell` says how it was written, or is `None` to work it out.
#[tauri::command]
fn parse_curl(text: String, shell: Option<CurlShell>) -> Result<curl::CurlImport, String> {
    curl::import(&text, shell)
}

/// Writes a request as a curl command. Secrets are left out, as references to environment
/// variables, unless `reveal` is set.
#[tauri::command]
fn export_curl(
    state: State<AppState>,
    store: State<variables::Store>,
    path: Option<String>,
    request: HttpRequest,
    shell: CurlShell,
    reveal: bool,
) -> Result<curl::CurlExport, String> {
    let prepared = store.prepare_for_curl(&state.root()?, path.as_deref(), &request, reveal)?;
    curl::export(&prepared, shell)
}

/// The OAuth 2 settings a request will use, once its variables are filled in and what it
/// inherits is applied. `None` if it doesn't use OAuth 2.
fn oauth_for(
    state: &AppState,
    store: &variables::Store,
    path: Option<&str>,
    request: &HttpRequest,
) -> Result<Option<(oauth::Config, Arc<Network>, bool)>, String> {
    let root = state.root()?;
    let prepared = store.prepare(&root, path, request)?;
    let Some(auth) = prepared.auth.as_ref().filter(|a| a.kind == "oauth2") else {
        return Ok(None);
    };
    let config = oauth::Config::from_auth(auth)?;
    let network = store.network(&root, store.environment(&root).as_deref());
    Ok(Some((
        config,
        network,
        prepared.settings.verify_tls.unwrap_or(true),
    )))
}

/// Whether the request's OAuth 2 sign-in has a token. `None` if it doesn't use OAuth 2.
#[tauri::command]
fn oauth_status(
    state: State<AppState>,
    store: State<variables::Store>,
    path: Option<String>,
    request: HttpRequest,
) -> Result<Option<oauth::OAuthStatus>, String> {
    Ok(oauth_for(&state, &store, path.as_deref(), &request)?
        .map(|(config, network, _)| oauth::status(&config, &network)))
}

/// Gets a new token now, opening the browser if the grant needs it. `id` lets it be cancelled
/// like a request.
#[tauri::command]
async fn oauth_sign_in(
    app: AppHandle,
    state: State<'_, AppState>,
    store: State<'_, variables::Store>,
    id: String,
    path: Option<String>,
    request: HttpRequest,
) -> Result<Option<oauth::OAuthStatus>, String> {
    let Some((config, network, verify_tls)) = oauth_for(&state, &store, path.as_deref(), &request)?
    else {
        return Ok(None);
    };
    let cancel = Arc::new(Cancel::default());
    state
        .in_flight
        .lock()
        .unwrap()
        .insert(id.clone(), cancel.clone());
    let env = oauth::Env {
        network: &network,
        verify_tls,
        cancel: &cancel,
    };
    let result = oauth::sign_in(&config, &env).await;
    state.in_flight.lock().unwrap().remove(&id);
    let _ = app.emit("history-changed", ());
    result.map(Some)
}

#[tauri::command]
fn oauth_sign_out(
    state: State<AppState>,
    store: State<variables::Store>,
    path: Option<String>,
    request: HttpRequest,
) -> Result<(), String> {
    if let Some((config, network, _)) = oauth_for(&state, &store, path.as_deref(), &request)? {
        oauth::sign_out(&config, &network);
    }
    Ok(())
}

/// The cookies of the selected environment.
#[tauri::command]
fn list_cookies(
    state: State<AppState>,
    store: State<variables::Store>,
) -> Result<Vec<CookieInfo>, String> {
    let root = state.root()?;
    Ok(store.jar(&root, store.environment(&root).as_deref()).list())
}

#[tauri::command]
fn delete_cookie(
    state: State<AppState>,
    store: State<variables::Store>,
    domain: String,
    path: String,
    name: String,
) -> Result<(), String> {
    let root = state.root()?;
    store
        .jar(&root, store.environment(&root).as_deref())
        .remove(&domain, &path, &name);
    Ok(())
}

/// A cookie to add by hand.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct NewCookie {
    url: String,
    name: String,
    value: String,
    path: String,
    secure: bool,
    http_only: bool,
}

/// Adds a cookie by hand, as if the site had set it.
#[tauri::command]
fn add_cookie(
    state: State<AppState>,
    store: State<variables::Store>,
    cookie: NewCookie,
) -> Result<(), String> {
    let root = state.root()?;
    store.jar(&root, store.environment(&root).as_deref()).add(
        &cookie.url,
        &cookie.name,
        &cookie.value,
        &cookie.path,
        cookie.secure,
        cookie.http_only,
    )
}

#[tauri::command]
fn clear_cookies(state: State<AppState>, store: State<variables::Store>) -> Result<(), String> {
    let root = state.root()?;
    store
        .jar(&root, store.environment(&root).as_deref())
        .clear();
    Ok(())
}

#[tauri::command]
fn get_network_settings(store: State<variables::Store>) -> NetworkSettings {
    store.network_settings()
}

/// Saves the proxy and certificate settings. Returns what's wrong with them, if anything.
#[tauri::command]
fn save_network_settings(
    store: State<variables::Store>,
    settings: NetworkSettings,
) -> Result<Vec<String>, String> {
    store.set_network_settings(settings)
}

/// The proxy's password, for this session only.
#[tauri::command]
fn set_proxy_password(store: State<variables::Store>, password: Option<String>) {
    store.set_proxy_password(password);
}

#[tauri::command]
fn proxy_password_set(store: State<variables::Store>) -> bool {
    store.has_proxy_password()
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
            let (menu, items) = menu::build(app.handle())?;
            app.set_menu(menu)?;
            app.manage(items);
            Ok(())
        })
        .on_menu_event(|app, event| {
            // The page decides what each item does.
            let _ = app.emit("menu", event.id().as_ref());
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
            list_history,
            get_history,
            history_source,
            delete_history,
            clear_history,
            move_history,
            list_cookies,
            delete_cookie,
            add_cookie,
            load_collection,
            save_collection,
            create_collection,
            rename_collection,
            delete_collection,
            run_collection,
            postman_preview,
            postman_import,
            menu::set_menu_state,
            menu::open_repository,
            parse_curl,
            export_curl,
            oauth_status,
            oauth_sign_in,
            oauth_sign_out,
            clear_cookies,
            get_network_settings,
            save_network_settings,
            set_proxy_password,
            proxy_password_set,
            check_request,
            inherited_headers,
            unignored_dotenv,
        ])
        .run(tauri::generate_context!())
        .expect("error while running FetchFerret");
}
