//! Running one script.
//!
//! Each script gets its own thread, QuickJS runtime and context, so scripts can't see each
//! other's globals and a runaway one can be stopped without touching the app. A request run by
//! `run()` is just another script on another thread.
//!
//! This module knows nothing about requests. What a script can reach is described by [`Host`];
//! [`crate::runner`] implements it.

pub(crate) mod crypto;
mod modules;
#[cfg(test)]
mod tests;

use std::{
    future::Future,
    path::PathBuf,
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Poll},
    time::{Duration, Instant},
};

use rquickjs::{
    AsyncContext, AsyncRuntime, CatchResultExt, Ctx, Exception, Function, Module, Object,
    Result as JsResult,
    function::{Async, Func},
};
use serde::Serialize;
use tokio::sync::{Notify, oneshot};
use ts_rs::TS;

const PRELUDE: &str = include_str!("prelude.js");

/// Output is cut off past this many lines, so a loop that logs can't exhaust memory.
const MAX_CONSOLE_LINES: usize = 2000;

pub type Reply<T> = Pin<Box<dyn Future<Output = T> + Send>>;

/// A live connection, for a script that tests a streaming request.
pub trait Socket: Send + Sync + 'static {
    /// Opens the connection, or returns the one that's open. The reply is the handshake's
    /// response, as JSON.
    fn connect(&self) -> Reply<Result<String, String>>;
    fn send(&self, text: String) -> Reply<Result<(), String>>;
    /// The next message that hasn't been looked at, or why there isn't one.
    fn recv(&self, timeout: Duration) -> Reply<SocketRecv>;
    fn close(&self) -> Reply<()>;
}

pub enum SocketRecv {
    /// The message, as JSON.
    Message(String),
    Timeout,
    Closed,
}

/// What a script can reach outside its own sandbox.
pub trait Host: Send + Sync + 'static {
    /// The connection to test, if this script is testing a streaming request.
    fn socket(&self) -> Option<Arc<dyn Socket>> {
        None
    }
    /// The value of a variable, or `None` if nothing has a value for it.
    fn get(&self, name: &str) -> Result<Option<String>, String>;
    fn set(&self, name: &str, value: String);
    fn unset(&self, name: &str);
    /// The cookie jar the requests use, if there is one.
    fn cookies(&self) -> Option<Arc<crate::cookies::CookieJar>> {
        None
    }
    /// Called as each line is written, so output from scripts that run each other stays in the
    /// order it happened.
    fn console(&self, line: ConsoleLine);
    /// Runs another saved request. The reply is a JSON object with a `skipped` boolean, and
    /// the response's fields if it wasn't skipped.
    fn run(&self, path: String) -> Pin<Box<dyn Future<Output = Result<String, String>> + Send>>;
}

/// Lets the user stop a run. Cloned into every script thread that the run starts.
#[derive(Default)]
pub struct Cancel {
    flag: AtomicBool,
    notify: Notify,
}

impl Cancel {
    pub fn cancel(&self) {
        self.flag.store(true, Ordering::SeqCst);
        self.notify.notify_waiters();
    }

    pub fn is_cancelled(&self) -> bool {
        self.flag.load(Ordering::SeqCst)
    }

    pub async fn cancelled(&self) {
        loop {
            let notified = self.notify.notified();
            if self.is_cancelled() {
                return;
            }
            notified.await;
        }
    }
}

#[derive(Debug, Clone)]
pub struct Limits {
    /// CPU time. Time spent waiting for the network doesn't count.
    pub cpu: Duration,
    /// Everything the script allocates, in bytes.
    pub memory: usize,
    /// Time overall, including waiting. A backstop for scripts that wait on something that
    /// never happens.
    pub wall: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            cpu: Duration::from_secs(5),
            memory: 64 << 20,
            wall: Duration::from_secs(10 * 60),
        }
    }
}

/// Whether `skip()` does anything in this script.
#[derive(Debug, Clone)]
pub enum Skip {
    Allowed,
    /// It's ignored, and the script carries on. The message is logged to the console.
    Ignored(String),
}

pub struct Script {
    /// Names the script in error messages, such as `request pre` or `folder orders post`.
    pub label: String,
    pub source: String,
}

pub struct Run {
    pub script: Script,
    pub root: PathBuf,
    pub host: Arc<dyn Host>,
    pub cancel: Arc<Cancel>,
    pub limits: Limits,
    pub skip: Skip,
    pub environment: String,
    /// JSON. Scripts see it as `req`.
    pub req: Option<String>,
    /// JSON. Scripts see it as `res`.
    pub res: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[ts(export, export_to = "../../../src/lib/bindings/")]
#[serde(rename_all = "camelCase")]
pub struct TestResult {
    pub name: String,
    pub passed: bool,
    pub message: String,
    /// The script that defined it.
    pub script: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[ts(export, export_to = "../../../src/lib/bindings/")]
#[serde(rename_all = "camelCase")]
pub struct ConsoleLine {
    /// `log`, `info`, `debug`, `warn` or `error`.
    pub level: String,
    pub text: String,
    /// The script that wrote it.
    pub script: String,
}

#[derive(Debug, Default)]
pub struct Outcome {
    /// Why the script failed, if it did.
    pub error: Option<String>,
    /// Set if the script asked for its request to be skipped, with the reason.
    pub skipped: Option<String>,
    pub tests: Vec<TestResult>,
    /// `req` as the script left it, as JSON.
    pub req: Option<String>,
}

/// Runs a script to completion.
pub async fn execute(run: Run) -> Outcome {
    let (tx, rx) = oneshot::channel();
    let spawned = std::thread::Builder::new()
        .name("script".into())
        .stack_size(8 << 20)
        .spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("a current-thread runtime can always be built");
            let _ = tx.send(runtime.block_on(run_here(run)));
        });
    if let Err(e) = spawned {
        return failed(format!("couldn't start the script: {e}"));
    }
    rx.await
        .unwrap_or_else(|_| failed("the script stopped unexpectedly".into()))
}

fn failed(message: String) -> Outcome {
    Outcome {
        error: Some(message),
        ..Outcome::default()
    }
}

/// How long the script has been running its own code. The clock only advances while the
/// script's future is being polled, so waiting for I/O is free.
#[derive(Default)]
struct Clock {
    used: Duration,
    since: Option<Instant>,
}

impl Clock {
    fn total(&self) -> Duration {
        self.used + self.since.map_or(Duration::ZERO, |s| s.elapsed())
    }
}

struct Timed<F> {
    inner: Pin<Box<F>>,
    clock: Arc<Mutex<Clock>>,
}

impl<F: Future> Future for Timed<F> {
    type Output = F::Output;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<F::Output> {
        self.clock.lock().unwrap().since = Some(Instant::now());
        let result = self.inner.as_mut().poll(cx);
        let mut clock = self.clock.lock().unwrap();
        let elapsed = clock.since.take().map_or(Duration::ZERO, |s| s.elapsed());
        clock.used += elapsed;
        result
    }
}

/// What the script has produced so far, shared with the functions it can call.
#[derive(Default)]
struct State {
    /// A slot per test, in the order they were registered. `None` until the test finishes.
    tests: Vec<(String, Option<(bool, String)>)>,
    console_lines: usize,
    skipped: Option<String>,
    /// Promises that were rejected without anyone handling them: id and message.
    unhandled: Vec<(u64, String)>,
}

fn describe_reason<'js>(reason: &rquickjs::Value<'js>) -> String {
    let get = |key: &str| {
        reason
            .as_object()
            .and_then(|o| o.get::<_, Option<String>>(key).ok().flatten())
    };
    match (get("name"), get("message")) {
        (Some(name), Some(message)) => format!("{name}: {message}"),
        (None, Some(message)) => message,
        _ => reason
            .as_string()
            .and_then(|s| s.to_string().ok())
            .unwrap_or_else(|| "a promise was rejected".into()),
    }
}

async fn run_here(run: Run) -> Outcome {
    let Run {
        script,
        root,
        host,
        cancel,
        limits,
        skip,
        environment,
        req,
        res,
    } = run;
    let clock = Arc::new(Mutex::new(Clock::default()));
    let state = Arc::new(Mutex::new(State::default()));
    let skip_requested = Arc::new(AtomicBool::new(false));

    let runtime = match AsyncRuntime::new() {
        Ok(runtime) => runtime,
        Err(e) => return failed(format!("couldn't start the script engine: {e}")),
    };
    runtime.set_memory_limit(limits.memory).await;
    runtime.set_max_stack_size(1 << 20).await;
    {
        let (clock, cancel, skip_requested) =
            (clock.clone(), cancel.clone(), skip_requested.clone());
        let budget = limits.cpu;
        runtime
            .set_interrupt_handler(Some(Box::new(move || {
                cancel.is_cancelled()
                    || skip_requested.load(Ordering::SeqCst)
                    || clock.lock().unwrap().total() > budget
            })))
            .await;
    }
    {
        let state = state.clone();
        let next_id = std::cell::Cell::new(0u64);
        runtime
            .set_host_promise_rejection_tracker(Some(Box::new(
                move |_ctx, promise, reason, handled| {
                    let Some(object) = promise.as_object() else {
                        return;
                    };
                    let mut state = state.lock().unwrap();
                    if handled {
                        if let Ok(id) = object.get::<_, u64>("__rejection") {
                            state.unhandled.retain(|(i, _)| *i != id);
                        }
                    } else {
                        next_id.set(next_id.get() + 1);
                        let id = next_id.get();
                        let _ = object.set("__rejection", id);
                        state.unhandled.push((id, describe_reason(&reason)));
                    }
                },
            )))
            .await;
    }
    runtime
        .set_loader(
            modules::ProjectModules::new(root.clone()),
            modules::ProjectModules::new(root),
        )
        .await;
    let context = match AsyncContext::full(&runtime).await {
        Ok(context) => context,
        Err(e) => return failed(format!("couldn't start the script engine: {e}")),
    };

    let label = script.label.clone();
    let body = {
        let (state, host, skip_requested, label) = (
            state.clone(),
            host.clone(),
            skip_requested.clone(),
            label.clone(),
        );
        context.async_with(async move |ctx| {
            let bridge = Object::new(ctx.clone()).map_err(|e| e.to_string())?;
            install(
                &bridge,
                Bridge {
                    state: state.clone(),
                    host,
                    skip,
                    skip_requested,
                    label: label.clone(),
                },
            )
            .map_err(|e| e.to_string())?;
            bridge
                .set("environment", environment)
                .map_err(|e| e.to_string())?;
            if let Some(req) = req {
                bridge.set("req", req).map_err(|e| e.to_string())?;
            }
            if let Some(res) = res {
                bridge.set("res", res).map_err(|e| e.to_string())?;
            }
            ctx.globals()
                .set("__host", bridge)
                .map_err(|e| e.to_string())?;
            ctx.eval::<(), _>(PRELUDE)
                .catch(&ctx)
                .map_err(|e| format!("internal error in the script prelude: {e}"))?;

            let promise = Module::evaluate(ctx.clone(), label.as_str(), script.source)
                .catch(&ctx)
                .map_err(|e| e.to_string())?;
            promise
                .into_future::<()>()
                .await
                .catch(&ctx)
                .map_err(|e| e.to_string())?;

            // Tests that are still running, and run() calls nobody waited for.
            let settled: Function = ctx.globals().get("__settled").map_err(|e| e.to_string())?;
            let pending: rquickjs::Promise = settled.call(()).map_err(|e| e.to_string())?;
            pending
                .into_future::<()>()
                .await
                .catch(&ctx)
                .map_err(|e| e.to_string())?;

            // The script may have replaced `req` altogether, so read it back defensively.
            let req = ctx
                .eval::<Option<String>, _>(
                    "typeof req === 'undefined' ? null : JSON.stringify(req)",
                )
                .unwrap_or(None);
            Ok::<_, String>(req)
        })
    };

    let timed = Timed {
        inner: Box::pin(body),
        clock: clock.clone(),
    };
    let result: Result<Option<String>, String> = tokio::select! {
        r = timed => r.map_err(|e| e.to_string()).and_then(|inner| inner),
        _ = cancel.cancelled() => Err("cancelled".into()),
        _ = tokio::time::sleep(limits.wall) => Err(format!(
            "the script was still running after {} and was stopped",
            duration_text(limits.wall)
        )),
    };

    let memory_used = runtime.memory_usage().await.memory_used_size.max(0) as usize;
    let mut state = state.lock().unwrap();
    let skipped = state.skipped.clone();
    let mut req = None;
    let mut error = None;
    match result {
        Ok(json) if skipped.is_none() => {
            req = json;
            if let Some((_, message)) = state.unhandled.first() {
                error = Some(format!(
                    "a promise was rejected and never handled: {message}"
                ));
            }
        }
        Ok(_) => {}
        Err(_) if skipped.is_some() => {}
        Err(_) if cancel.is_cancelled() => error = Some("cancelled".into()),
        Err(_) if clock.lock().unwrap().total() > limits.cpu => {
            error = Some(format!(
                "{label} used more than {} of CPU time and was stopped",
                duration_text(limits.cpu)
            ));
        }
        Err(message) => error = Some(friendly(&message, memory_used, limits.memory)),
    }

    let tests = std::mem::take(&mut state.tests)
        .into_iter()
        .map(|(name, outcome)| {
            let (passed, message) =
                outcome.unwrap_or((false, "the script ended before this test finished".into()));
            TestResult {
                name,
                passed,
                message,
                script: label.clone(),
            }
        })
        .collect();
    Outcome {
        error,
        skipped,
        tests,
        req,
    }
}

fn duration_text(d: Duration) -> String {
    if d.as_secs() >= 60 && d.as_secs().is_multiple_of(60) {
        format!("{} min", d.as_secs() / 60)
    } else if d.as_millis() >= 1000 {
        format!("{} s", d.as_secs_f64())
    } else {
        format!("{} ms", d.as_millis())
    }
}

/// Engine messages that mean nothing to someone who wrote a script.
///
/// `used` is how much memory the script's runtime holds when it failed, and `limit` is what it
/// was allowed.
fn friendly(message: &str, used: usize, limit: usize) -> String {
    let out_of_memory = format!("the script used more than {} MB of memory", limit >> 20);
    if message.contains("out of memory") {
        out_of_memory
    } else if message.contains("Exception generated by quickjs: Null") {
        // When the memory limit is hit, some platforms can't even allocate an error to throw
        // and throw null instead. A script that throws null itself has plenty of memory left.
        if used > limit / 2 {
            out_of_memory
        } else {
            "the script threw null".into()
        }
    } else if message.contains("call stack size exceeded") {
        // The trace is the same frame hundreds of times over. A few show where it starts.
        let top: Vec<_> = message.lines().skip(1).take(2).collect();
        format!("the script recursed too deeply\n{}", top.join("\n"))
    } else {
        message.into()
    }
}

struct Bridge {
    state: Arc<Mutex<State>>,
    host: Arc<dyn Host>,
    skip: Skip,
    skip_requested: Arc<AtomicBool>,
    label: String,
}

/// Adds the functions that `prelude.js` wraps into the script API.
fn install<'js>(bridge: &Object<'js>, b: Bridge) -> JsResult<()> {
    let Bridge {
        state,
        host,
        skip,
        skip_requested,
        label,
    } = b;

    let (s, h) = (state.clone(), host.clone());
    let from = label.clone();
    bridge.set(
        "console",
        Func::from(move |level: String, text: String| {
            let mut s = s.lock().unwrap();
            s.console_lines += 1;
            let text = match s.console_lines {
                n if n <= MAX_CONSOLE_LINES => text,
                n if n == MAX_CONSOLE_LINES + 1 => {
                    format!("Output was cut off after {MAX_CONSOLE_LINES} lines")
                }
                _ => return,
            };
            let level = if s.console_lines > MAX_CONSOLE_LINES {
                "warn".into()
            } else {
                level
            };
            h.console(ConsoleLine {
                level,
                text,
                script: from.clone(),
            });
        }),
    )?;

    let h = host.clone();
    bridge.set(
        "get",
        Func::from(
            move |ctx: Ctx<'js>, name: String| -> JsResult<Option<String>> {
                h.get(&name)
                    .map_err(|message| Exception::throw_message(&ctx, &message))
            },
        ),
    )?;
    let h = host.clone();
    bridge.set(
        "set",
        Func::from(move |name: String, value: String| h.set(&name, value)),
    )?;
    let h = host.clone();
    bridge.set("unset", Func::from(move |name: String| h.unset(&name)))?;

    // Cookies. Each call says what's wrong if there's no jar or the cookie isn't acceptable.
    let h = host.clone();
    bridge.set(
        "cookieList",
        Func::from(move |ctx: Ctx<'js>| -> JsResult<String> {
            let jar = h
                .cookies()
                .ok_or_else(|| Exception::throw_message(&ctx, "there is no cookie jar here"))?;
            serde_json::to_string(&jar.list())
                .map_err(|e| Exception::throw_message(&ctx, &e.to_string()))
        }),
    )?;
    let h = host.clone();
    bridge.set(
        "cookieAdd",
        Func::from(
            move |ctx: Ctx<'js>,
                  url: String,
                  name: String,
                  value: String,
                  path: String,
                  secure: bool,
                  http_only: bool|
                  -> JsResult<()> {
                let jar = h
                    .cookies()
                    .ok_or_else(|| Exception::throw_message(&ctx, "there is no cookie jar here"))?;
                jar.add(&url, &name, &value, &path, secure, http_only)
                    .map_err(|e| Exception::throw_message(&ctx, &format!("cookies.set: {e}")))
            },
        ),
    )?;
    let h = host.clone();
    bridge.set(
        "cookieRemove",
        Func::from(move |domain: String, path: String, name: String| {
            if let Some(jar) = h.cookies() {
                jar.remove(&domain, &path, &name);
            }
        }),
    )?;
    let h = host.clone();
    bridge.set(
        "cookieClear",
        Func::from(move || {
            if let Some(jar) = h.cookies() {
                jar.clear();
            }
        }),
    )?;

    let (s, h) = (state.clone(), host.clone());
    let from = label;
    bridge.set(
        "skip",
        Func::from(move |reason: String| -> bool {
            let mut s = s.lock().unwrap();
            match &skip {
                Skip::Allowed => {
                    s.skipped = Some(reason);
                    skip_requested.store(true, Ordering::SeqCst);
                    true
                }
                Skip::Ignored(why) => {
                    let text = if reason.is_empty() {
                        format!("skip() was ignored: {why}")
                    } else {
                        format!("skip(\"{reason}\") was ignored: {why}")
                    };
                    h.console(ConsoleLine {
                        level: "info".into(),
                        text,
                        script: from.clone(),
                    });
                    false
                }
            }
        }),
    )?;

    let s = state.clone();
    bridge.set(
        "beginTest",
        Func::from(move |name: String| -> usize {
            let mut s = s.lock().unwrap();
            s.tests.push((name, None));
            s.tests.len() - 1
        }),
    )?;
    let s = state.clone();
    bridge.set(
        "endTest",
        Func::from(move |slot: usize, passed: bool, message: String| {
            if let Some(test) = s.lock().unwrap().tests.get_mut(slot) {
                test.1 = Some((passed, message));
            }
        }),
    )?;

    if let Some(socket) = host.socket() {
        bridge.set("hasSocket", true)?;
        let encode = |r: Result<String, String>| match r {
            Ok(text) => format!("O{text}"),
            Err(message) => format!("E{message}"),
        };
        let k = socket.clone();
        bridge.set(
            "socketConnect",
            Func::from(Async(move || {
                let reply = k.connect();
                async move { encode(reply.await) }
            })),
        )?;
        let k = socket.clone();
        bridge.set(
            "socketSend",
            Func::from(Async(move |text: String| {
                let reply = k.send(text);
                async move { encode(reply.await.map(|()| String::new())) }
            })),
        )?;
        let k = socket.clone();
        bridge.set(
            "socketRecv",
            Func::from(Async(move |ms: f64| {
                let reply = k.recv(Duration::from_millis(ms.max(0.0) as u64));
                async move {
                    match reply.await {
                        SocketRecv::Message(json) => format!("M{json}"),
                        SocketRecv::Timeout => "T".to_string(),
                        SocketRecv::Closed => "C".to_string(),
                    }
                }
            })),
        )?;
        let k = socket;
        bridge.set(
            "socketClose",
            Func::from(Async(move || {
                let reply = k.close();
                async move {
                    reply.await;
                    "O".to_string()
                }
            })),
        )?;
    }

    let h = host;
    bridge.set(
        "run",
        Func::from(Async(move |path: String| {
            let reply = h.run(path);
            async move {
                match reply.await {
                    Ok(json) => format!("O{json}"),
                    Err(message) => format!("E{message}"),
                }
            }
        })),
    )?;

    // Crypto.
    let fail = |ctx: &Ctx<'js>, message: String| Exception::throw_message(ctx, &message);
    bridge.set(
        "hash",
        Func::from(
            move |ctx: Ctx<'js>, algorithm: String, data: String, encoding: String| {
                crypto::hash(&algorithm, &data, &encoding).map_err(|m| fail(&ctx, m))
            },
        ),
    )?;
    bridge.set(
        "hmac",
        Func::from(
            move |ctx: Ctx<'js>, algorithm: String, key: String, data: String, encoding: String| {
                crypto::hmac(&algorithm, &key, &data, &encoding).map_err(|m| fail(&ctx, m))
            },
        ),
    )?;
    bridge.set(
        "base64Encode",
        Func::from(|text: String| crypto::base64_encode(&text)),
    )?;
    bridge.set(
        "base64Decode",
        Func::from(move |ctx: Ctx<'js>, text: String| {
            crypto::base64_decode(&text).map_err(|m| fail(&ctx, m))
        }),
    )?;
    bridge.set("uuid", Func::from(|| uuid::Uuid::new_v4().to_string()))?;
    Ok(())
}
