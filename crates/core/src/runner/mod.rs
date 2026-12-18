//! Running a request the way the app does: Pre scripts, variables, send, Post scripts, Tests.
//!
//! Scripts run in this order for a request in `requests/orders/`:
//!
//! 1. project Pre, folder Pre (outermost first), request Pre
//! 2. variables and auth are resolved, and the request is sent
//! 3. request Post, folder Post (innermost first), project Post
//! 4. request Tests
//!
//! A script can call `run("auth/login")`, which goes through the same steps for that request,
//! except that its Tests don't run and `skip()` takes effect.

mod request;

#[cfg(test)]
pub(crate) mod tests;

use std::{
    future::Future,
    path::PathBuf,
    pin::Pin,
    sync::{Arc, Mutex},
    time::Duration,
};

use serde::Serialize;
use ts_rs::TS;

use crate::{
    history::{History, Record},
    http::{self, HttpResponse},
    model::{Auth, HttpRequest, RequestKind},
    network::Network,
    oauth, project,
    script::{
        self, Cancel, ConsoleLine, Host, Limits, Script, Skip, Socket, SocketRecv, TestResult,
    },
    stream::{self, Session},
    vars::{Context, Values},
};

/// How many requests can be running each other at once.
const MAX_DEPTH: usize = 8;

pub type SystemEnv = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// Everything one run needs, shared with the requests it runs.
pub struct Setup {
    pub root: PathBuf,
    pub environment: Option<String>,
    pub system: SystemEnv,
    /// The session's variables. Scripts change them while the run is going.
    pub values: Arc<Mutex<Values>>,
    pub cancel: Arc<Cancel>,
    pub limits: Limits,
    /// Proxy, certificates and cookies.
    pub network: Arc<Network>,
    pub history: Arc<History>,
    collected: Mutex<Collected>,
}

#[derive(Default)]
struct Collected {
    console: Vec<ConsoleLine>,
    tests: Vec<TestResult>,
}

impl Setup {
    pub fn new(
        root: PathBuf,
        environment: Option<String>,
        system: SystemEnv,
        values: Arc<Mutex<Values>>,
        cancel: Arc<Cancel>,
        network: Arc<Network>,
        history: Arc<History>,
    ) -> Arc<Self> {
        Arc::new(Self {
            root,
            environment,
            system,
            values,
            cancel,
            limits: Limits::default(),
            network,
            history,
            collected: Mutex::default(),
        })
    }
}

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export, export_to = "../../../src/lib/bindings/")]
#[serde(rename_all = "camelCase")]
pub struct RunReport {
    /// Missing if the request was never sent, or couldn't be.
    pub response: Option<HttpResponse>,
    /// Why the run stopped early, if it did. Output and tests up to that point are still here.
    pub error: Option<String>,
    pub tests: Vec<TestResult>,
    pub console: Vec<ConsoleLine>,
}

/// What became of one request.
#[derive(Default)]
struct Finished {
    response: Option<HttpResponse>,
    skipped: Option<String>,
    error: Option<String>,
}

impl Finished {
    fn failed(message: impl Into<String>) -> Self {
        Self {
            error: Some(message.into()),
            ..Self::default()
        }
    }
}

/// Runs a request that the user asked for directly. `path` is its file within `requests/`, or
/// `None` if it isn't saved.
pub async fn run(
    setup: Arc<Setup>,
    path: Option<String>,
    key: Option<String>,
    request: HttpRequest,
) -> RunReport {
    let chain = path.iter().map(|p| strip_suffix(p)).collect();
    let finished = execute(setup.clone(), chain, path, key, request, true).await;
    let collected = std::mem::take(&mut *setup.collected.lock().unwrap());
    RunReport {
        response: finished.response,
        error: finished.error,
        tests: collected.tests,
        console: collected.console,
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn strip_suffix(path: &str) -> String {
    match RequestKind::of_path(path) {
        Some(kind) => path.strip_suffix(kind.suffix()).unwrap_or(path).to_string(),
        None => path.to_string(),
    }
}

/// What `run()` hands to scripts.
struct RunHost {
    setup: Arc<Setup>,
    context: Arc<Context>,
    /// The requests being run, outermost first. The last one is this request.
    chain: Vec<String>,
    /// The connection to test, for the Tests script of a streaming request.
    socket: Option<Arc<dyn Socket>>,
}

impl Host for RunHost {
    fn socket(&self) -> Option<Arc<dyn Socket>> {
        self.socket.clone()
    }

    fn get(&self, name: &str) -> Result<Option<String>, String> {
        let values = self.setup.values.lock().unwrap();
        self.context.resolve(name, &values)
    }

    fn set(&self, name: &str, value: String) {
        let mut values = self.setup.values.lock().unwrap();
        values.script.insert(name.to_string(), value);
    }

    fn unset(&self, name: &str) {
        self.setup.values.lock().unwrap().script.remove(name);
    }

    fn cookies(&self) -> Option<Arc<crate::cookies::CookieJar>> {
        self.setup.network.jar.clone()
    }

    fn console(&self, line: ConsoleLine) {
        self.setup.collected.lock().unwrap().console.push(line);
    }

    fn run(&self, path: String) -> Pin<Box<dyn Future<Output = Result<String, String>> + Send>> {
        Box::pin(call(self.setup.clone(), self.chain.clone(), path))
    }
}

/// The reply to a script's `run(path)`, as JSON.
async fn call(setup: Arc<Setup>, mut chain: Vec<String>, path: String) -> Result<String, String> {
    let name = strip_suffix(path.trim().trim_start_matches('/'));
    if name.is_empty() {
        return Err("run() needs the path of a request, such as run(\"auth/login\")".into());
    }
    let skipped =
        |reason: &str| Ok(serde_json::json!({ "skipped": true, "reason": reason }).to_string());
    // A folder's Pre script that logs in will itself run before the login request. Stopping the
    // nested call is what keeps that from going round forever.
    if chain.contains(&name) {
        return skipped("it's already running");
    }
    if chain.len() >= MAX_DEPTH {
        return Err(format!(
            "run(\"{name}\") is nested more than {MAX_DEPTH} requests deep. Is a script calling itself?"
        ));
    }
    let file = format!("{name}.http.yaml");
    let exists = project::request_file(&setup.root, &file).is_ok_and(|f| f.is_file());
    if !exists {
        return Err(format!("there's no request called \"{name}\""));
    }
    let loaded = project::load(&setup.root, &file)?;
    if loaded.conflicted {
        return Err(format!("\"{name}\" has merge conflicts"));
    }

    chain.push(name.clone());
    let finished = execute(setup, chain, Some(file), None, loaded.request, false).await;
    if let Some(reason) = finished.skipped {
        return skipped(&reason);
    }
    if let Some(error) = finished.error {
        return Err(format!("\"{name}\" failed: {error}"));
    }
    let response = finished
        .response
        .ok_or("the request produced no response")?;
    let mut json = serde_json::to_value(&response).map_err(|e| e.to_string())?;
    json["skipped"] = false.into();
    Ok(json.to_string())
}

/// The scripts a request runs, and what they need.
struct Plan {
    setup: Arc<Setup>,
    chain: Vec<String>,
    direct: bool,
    context: Arc<Context>,
    /// Label and source of each script, in the order they run.
    pre: Vec<(String, String)>,
    post: Vec<(String, String)>,
    tests: Vec<(String, String)>,
}

fn non_empty<'a>(steps: impl IntoIterator<Item = (String, &'a String)>) -> Vec<(String, String)> {
    steps
        .into_iter()
        .filter(|(_, source)| !source.trim().is_empty())
        .map(|(label, source)| (label, source.clone()))
        .collect()
}

impl Plan {
    fn load(
        setup: Arc<Setup>,
        chain: Vec<String>,
        path: Option<&str>,
        request: &HttpRequest,
        direct: bool,
    ) -> Result<Self, String> {
        let context = Context::load(
            &setup.root,
            path,
            setup.environment.as_deref(),
            &*setup.system,
        )?;
        // Scripts of a request that was called by another are named after it.
        let named = |what: &str| match (direct, chain.last()) {
            (false, Some(path)) => format!("{path}: {what}"),
            _ => what.to_string(),
        };
        let scopes = context.scope_scripts();
        let own = &request.scripts;
        let pre = non_empty(
            scopes
                .iter()
                .map(|(name, s)| (named(&format!("{name} pre")), &s.pre))
                .chain([(named("request pre"), &own.pre)]),
        );
        let post = non_empty(
            [(named("request post"), &own.post)].into_iter().chain(
                scopes
                    .iter()
                    .rev()
                    .map(|(name, s)| (named(&format!("{name} post")), &s.post)),
            ),
        );
        let tests = non_empty([(named("request tests"), &own.tests)]);
        Ok(Self {
            setup,
            chain,
            direct,
            context: Arc::new(context),
            pre,
            post,
            tests,
        })
    }

    /// Runs one script, and keeps its test results.
    async fn step(
        &self,
        label: &str,
        source: &str,
        skip: Skip,
        req: String,
        res: Option<String>,
        socket: Option<Arc<dyn Socket>>,
    ) -> script::Outcome {
        let setup = &self.setup;
        let host = Arc::new(RunHost {
            setup: setup.clone(),
            context: self.context.clone(),
            chain: self.chain.clone(),
            socket,
        });
        let outcome = script::execute(script::Run {
            script: Script {
                label: label.into(),
                source: source.into(),
            },
            root: setup.root.clone(),
            host,
            cancel: setup.cancel.clone(),
            limits: setup.limits.clone(),
            skip,
            environment: setup
                .environment
                .clone()
                .unwrap_or_else(|| "Default".into()),
            req: Some(req),
            res,
        })
        .await;
        setup
            .collected
            .lock()
            .unwrap()
            .tests
            .extend(outcome.tests.clone());
        outcome
    }

    /// Runs the Pre scripts, which can change `request`. `Err` is why the request shouldn't go
    /// on: it was skipped, or a script failed.
    async fn run_pre(&self, request: &mut HttpRequest) -> Result<(), Box<Finished>> {
        let skip = if self.direct {
            Skip::Ignored("this request was sent directly, not called by another".into())
        } else {
            Skip::Allowed
        };
        for (label, source) in &self.pre {
            let outcome = self
                .step(
                    label,
                    source,
                    skip.clone(),
                    request::to_json(request),
                    None,
                    None,
                )
                .await;
            if let Some(reason) = outcome.skipped {
                return Err(Box::new(Finished {
                    skipped: Some(reason),
                    ..Finished::default()
                }));
            }
            if let Some(error) = outcome.error {
                return Err(Box::new(Finished::failed(error)));
            }
            if let Some(json) = outcome.req
                && let Err(e) = request::apply(request, &json)
            {
                return Err(Box::new(Finished::failed(e)));
            }
        }
        Ok(())
    }

    /// Substitutes variables and applies inherited headers and auth. Also returns the request
    /// with secrets masked, for history.
    fn prepare(&self, request: &HttpRequest) -> Result<(HttpRequest, HttpRequest), String> {
        let values = self.setup.values.lock().unwrap().clone();
        self.context.prepare_pair(&values, request)
    }

    /// Swaps OAuth 2 auth for the bearer token it gets, which may mean signing in. Everything
    /// else is returned as it is. The result is only for sending: it holds a secret, so it
    /// isn't what's recorded or shown to scripts.
    async fn authorize(&self, prepared: &HttpRequest) -> Result<HttpRequest, String> {
        let Some(auth) = prepared.auth.as_ref().filter(|a| a.kind == "oauth2") else {
            return Ok(prepared.clone());
        };
        let config = oauth::Config::from_auth(auth)?;
        let env = oauth::Env {
            network: &self.setup.network,
            verify_tls: prepared.settings.verify_tls.unwrap_or(true),
            cancel: &self.setup.cancel,
        };
        let token = oauth::access_token(&config, &env).await?;
        let mut sendable = prepared.clone();
        sendable.auth = Some(Auth::new("bearer", &[("token", token.access())]));
        Ok(sendable)
    }

    /// Runs the Post scripts, then the Tests if `with_tests`. Returns why one failed, if it did.
    async fn run_after(
        &self,
        prepared: &HttpRequest,
        res: Option<String>,
        with_tests: bool,
    ) -> Option<String> {
        let ignored = Skip::Ignored("skip() only works in a pre-request script".into());
        let req = request::to_json(prepared);
        let tests = self.tests.iter().filter(|_| with_tests);
        for (label, source) in self.post.iter().chain(tests) {
            let outcome = self
                .step(
                    label,
                    source,
                    ignored.clone(),
                    req.clone(),
                    res.clone(),
                    None,
                )
                .await;
            if outcome.error.is_some() {
                return outcome.error;
            }
        }
        None
    }
}

async fn execute(
    setup: Arc<Setup>,
    chain: Vec<String>,
    path: Option<String>,
    key: Option<String>,
    mut request: HttpRequest,
    direct: bool,
) -> Finished {
    let plan = match Plan::load(setup.clone(), chain, path.as_deref(), &request, direct) {
        Ok(plan) => plan,
        Err(e) => return Finished::failed(e),
    };
    // What the user wrote, for opening it again from history.
    let source = request.clone();
    if let Err(finished) = plan.run_pre(&mut request).await {
        return *finished;
    }
    let (prepared, masked) = match plan.prepare(&request) {
        Ok(prepared) => prepared,
        Err(e) => return Finished::failed(e),
    };
    let sent = match plan.authorize(&prepared).await {
        Ok(sendable) => tokio::select! {
            r = http::send_with(&setup.root, &sendable, &setup.network) => r,
            _ = setup.cancel.cancelled() => Err("cancelled".into()),
        },
        Err(e) => Err(e),
    };
    setup.history.record(Record {
        at: now_ms(),
        environment: setup.environment.clone(),
        key: key.or_else(|| path.clone()).unwrap_or_default(),
        source,
        sent: prepared.clone(),
        masked,
        response: sent.clone(),
        nested: !direct,
    });
    let response = match sent {
        Ok(response) => response,
        Err(e) => return Finished::failed(e),
    };
    let res_json = serde_json::to_string(&response).ok();
    let error = plan.run_after(&prepared, res_json, direct).await;
    Finished {
        response: Some(response),
        error,
        ..Finished::default()
    }
}

// Streaming requests.

/// A script's view of the connection it's testing.
struct SessionSocket {
    session: Arc<Session>,
    root: PathBuf,
    /// The request as it will be sent.
    request: HttpRequest,
    network: Arc<Network>,
}

fn handshake_json(h: &stream::Handshake) -> String {
    serde_json::json!({
        "status": h.status,
        "statusText": h.status_text,
        "headers": h.headers,
        "durationMs": 0,
        "size": 0,
        "body": "",
        "truncated": false,
        "binary": false,
    })
    .to_string()
}

impl Socket for SessionSocket {
    fn connect(&self) -> script::Reply<Result<String, String>> {
        let (session, root, request, network) = (
            self.session.clone(),
            self.root.clone(),
            self.request.clone(),
            self.network.clone(),
        );
        Box::pin(async move {
            if let (true, Some(handshake)) = (session.is_open(), session.handshake()) {
                return Ok(handshake_json(&handshake));
            }
            session
                .connect_with(root, request, network)
                .await
                .map(|h| handshake_json(&h))
        })
    }

    fn send(&self, text: String) -> script::Reply<Result<(), String>> {
        let result = self.session.send(text);
        Box::pin(async move { result })
    }

    fn recv(&self, timeout: Duration) -> script::Reply<SocketRecv> {
        let session = self.session.clone();
        Box::pin(async move {
            match session.recv(timeout).await {
                stream::Recv::Message(m) => {
                    SocketRecv::Message(serde_json::to_string(&m).unwrap_or_default())
                }
                stream::Recv::Timeout => SocketRecv::Timeout,
                stream::Recv::Closed => SocketRecv::Closed,
            }
        })
    }

    fn close(&self) -> script::Reply<()> {
        let session = self.session.clone();
        Box::pin(async move {
            session.disconnect();
            session.closed().await;
        })
    }
}

/// A streaming request that has had its Pre scripts run and its variables substituted, and is
/// ready to connect.
pub struct StreamRun {
    plan: Plan,
    session: Arc<Session>,
    prepared: HttpRequest,
}

/// Runs the Pre scripts of a streaming request. The caller then connects, or runs the test
/// script, and finally calls [`StreamRun::finish`].
pub async fn start_stream(
    setup: Arc<Setup>,
    session: Arc<Session>,
    path: Option<String>,
    mut request: HttpRequest,
) -> Result<StreamRun, Box<RunReport>> {
    let chain = path.iter().map(|p| strip_suffix(p)).collect();
    let fail = |setup: &Arc<Setup>, message: String| {
        let collected = std::mem::take(&mut *setup.collected.lock().unwrap());
        Box::new(RunReport {
            response: None,
            error: Some(message),
            tests: collected.tests,
            console: collected.console,
        })
    };
    let plan = Plan::load(setup.clone(), chain, path.as_deref(), &request, true)
        .map_err(|e| fail(&setup, e))?;
    if let Err(finished) = plan.run_pre(&mut request).await {
        return Err(fail(&setup, finished.error.unwrap_or_default()));
    }
    let (prepared, _) = plan.prepare(&request).map_err(|e| fail(&setup, e))?;
    // Scripts only ever see `req`, which has no auth in it, so the token can stay in here.
    let prepared = plan
        .authorize(&prepared)
        .await
        .map_err(|e| fail(&setup, e))?;
    Ok(StreamRun {
        plan,
        session,
        prepared,
    })
}

/// Runs the Tests script of a streaming request, which opens and closes the connection itself,
/// and everything around it. For a request that isn't being watched, such as in a collection.
pub async fn run_stream_test(
    setup: Arc<Setup>,
    path: Option<String>,
    request: HttpRequest,
) -> RunReport {
    let session = Arc::new(Session::new(
        request.kind,
        tokio::runtime::Handle::current(),
    ));
    let run = match start_stream(setup, session, path, request).await {
        Ok(run) => run,
        Err(report) => return *report,
    };
    let error = run.run_test().await;
    let mut report = run.finish().await;
    report.error = error.or(report.error);
    report
}

impl StreamRun {
    pub fn session(&self) -> &Arc<Session> {
        &self.session
    }

    /// Opens the connection, for use by hand.
    pub async fn connect(&self) -> Result<stream::Handshake, String> {
        let root = self.plan.setup.root.clone();
        let network = self.plan.setup.network.clone();
        self.session
            .connect_with(root, self.prepared.clone(), network)
            .await
    }

    /// What the scripts have written and tested so far, which isn't included again later.
    pub fn report_so_far(&self, error: Option<String>) -> RunReport {
        let collected = std::mem::take(&mut *self.plan.setup.collected.lock().unwrap());
        RunReport {
            response: None,
            error,
            tests: collected.tests,
            console: collected.console,
        }
    }

    /// Runs the request's Tests script, which opens and closes the connection itself.
    pub async fn run_test(&self) -> Option<String> {
        let Some((label, source)) = self.plan.tests.first() else {
            return Some("this request has no Tests script".into());
        };
        let socket: Arc<dyn Socket> = Arc::new(SessionSocket {
            session: self.session.clone(),
            root: self.plan.setup.root.clone(),
            request: self.prepared.clone(),
            network: self.plan.setup.network.clone(),
        });
        let outcome = self
            .plan
            .step(
                label,
                source,
                Skip::Ignored("skip() only works in a pre-request script".into()),
                request::to_json(&self.prepared),
                None,
                Some(socket),
            )
            .await;
        // A script that forgot to close, or failed, doesn't leave the connection open.
        self.session.disconnect();
        self.session.closed().await;
        outcome.error
    }

    /// Runs the Post scripts once the connection has closed. If it never opened, there's
    /// nothing to run them for.
    pub async fn finish(&self) -> RunReport {
        let mut error = None;
        if !self.plan.setup.cancel.is_cancelled()
            && let Some(res) = stream_response(&self.session)
        {
            error = self.plan.run_after(&self.prepared, Some(res), false).await;
        }
        self.report_so_far(error)
    }
}

/// The connection as a response: the handshake, and everything that was received.
fn stream_response(session: &Session) -> Option<String> {
    let transcript = session.transcript();
    let handshake = transcript.handshake?;
    let messages: Vec<_> = transcript
        .messages
        .iter()
        .map(|m| {
            serde_json::json!({ "data": m.data, "event": m.label, "id": m.id, "binary": m.binary })
        })
        .collect();
    Some(
        serde_json::json!({
            "status": handshake.status,
            "statusText": handshake.status_text,
            "headers": handshake.headers,
            "durationMs": transcript.duration_ms,
            "size": transcript.bytes,
            "body": "",
            "truncated": false,
            "binary": false,
            "messages": messages,
        })
        .to_string(),
    )
}
