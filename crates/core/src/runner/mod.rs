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
mod tests;

use std::{
    future::Future,
    path::PathBuf,
    pin::Pin,
    sync::{Arc, Mutex},
};

use serde::Serialize;
use ts_rs::TS;

use crate::{
    http::{self, HttpResponse},
    model::HttpRequest,
    project,
    script::{self, Cancel, ConsoleLine, Host, Limits, Script, Skip, TestResult},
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
    ) -> Arc<Self> {
        Arc::new(Self {
            root,
            environment,
            system,
            values,
            cancel,
            limits: Limits::default(),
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
pub async fn run(setup: Arc<Setup>, path: Option<String>, request: HttpRequest) -> RunReport {
    let chain = path.iter().map(|p| strip_suffix(p)).collect();
    let finished = execute(setup.clone(), chain, path, request, true).await;
    let collected = std::mem::take(&mut *setup.collected.lock().unwrap());
    RunReport {
        response: finished.response,
        error: finished.error,
        tests: collected.tests,
        console: collected.console,
    }
}

fn strip_suffix(path: &str) -> String {
    path.strip_suffix(".http.yaml").unwrap_or(path).to_string()
}

/// What `run()` hands to scripts.
struct RunHost {
    setup: Arc<Setup>,
    context: Arc<Context>,
    /// The requests being run, outermost first. The last one is this request.
    chain: Vec<String>,
}

impl Host for RunHost {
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
    let finished = execute(setup, chain, Some(file), loaded.request, false).await;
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

type Step<'a> = (String, &'a str);

fn non_empty<'a>(steps: impl IntoIterator<Item = (String, &'a String)>) -> Vec<Step<'a>> {
    steps
        .into_iter()
        .filter(|(_, source)| !source.trim().is_empty())
        .map(|(label, source)| (label, source.as_str()))
        .collect()
}

async fn execute(
    setup: Arc<Setup>,
    chain: Vec<String>,
    path: Option<String>,
    mut request: HttpRequest,
    direct: bool,
) -> Finished {
    let context = match Context::load(
        &setup.root,
        path.as_deref(),
        setup.environment.as_deref(),
        &*setup.system,
    ) {
        Ok(context) => Arc::new(context),
        Err(e) => return Finished::failed(e),
    };
    let host = Arc::new(RunHost {
        setup: setup.clone(),
        context: context.clone(),
        chain: chain.clone(),
    });
    // Scripts of a request that was called by another are named after it.
    let named = |what: &str| match (direct, chain.last()) {
        (false, Some(path)) => format!("{path}: {what}"),
        _ => what.to_string(),
    };

    // Pre scripts can change the request, but not the scripts it came with.
    let own = request.scripts.clone();
    let scopes = context.scope_scripts();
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

    let step = |label: String, source: &str, skip: Skip, req: String, res: Option<String>| {
        let setup = setup.clone();
        let host = host.clone();
        let source = source.to_string();
        let environment = setup.environment.clone();
        async move {
            let outcome = script::execute(script::Run {
                script: Script { label, source },
                root: setup.root.clone(),
                host,
                cancel: setup.cancel.clone(),
                limits: setup.limits.clone(),
                skip,
                environment: environment.unwrap_or_else(|| "Default".into()),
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
    };

    let skip_in_pre = if direct {
        Skip::Ignored("this request was sent directly, not called by another".into())
    } else {
        Skip::Allowed
    };
    for (label, source) in pre {
        let outcome = step(
            label,
            source,
            skip_in_pre.clone(),
            request::to_json(&request),
            None,
        )
        .await;
        if let Some(reason) = outcome.skipped {
            return Finished {
                skipped: Some(reason),
                ..Finished::default()
            };
        }
        if let Some(error) = outcome.error {
            return Finished::failed(error);
        }
        if let Some(json) = outcome.req
            && let Err(e) = request::apply(&mut request, &json)
        {
            return Finished::failed(e);
        }
    }

    let values = setup.values.lock().unwrap().clone();
    let prepared = match context.prepare(&values, &request) {
        Ok(prepared) => prepared,
        Err(e) => return Finished::failed(e),
    };
    let sent = tokio::select! {
        r = http::send(&setup.root, &prepared) => r,
        _ = setup.cancel.cancelled() => Err("cancelled".into()),
    };
    let response = match sent {
        Ok(response) => response,
        Err(e) => return Finished::failed(e),
    };

    let after = Skip::Ignored("skip() only works in a pre-request script".into());
    let req_json = request::to_json(&prepared);
    let res_json = serde_json::to_string(&response).ok();
    let after_scripts = post.into_iter().chain(tests.into_iter().filter(|_| direct));
    for (label, source) in after_scripts {
        let outcome = step(
            label,
            source,
            after.clone(),
            req_json.clone(),
            res_json.clone(),
        )
        .await;
        if let Some(error) = outcome.error {
            return Finished {
                response: Some(response),
                error: Some(error),
                ..Finished::default()
            };
        }
    }
    Finished {
        response: Some(response),
        ..Finished::default()
    }
}
