//! Live connections: server-sent events and WebSockets.
//!
//! A [`Session`] is one request's connection. It keeps a log of what happened (memory only, and
//! bounded), reconnects if the request asks it to, and lets scripts wait for messages.
//!
//! The connection itself runs on the runtime the session was created on, not on whoever happens
//! to call it. A script's runtime is gone when the script ends, but the connection isn't.

mod sse;
#[cfg(test)]
pub(crate) mod tests;
mod ws;

use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde::Serialize;
use tokio::{
    runtime::Handle,
    sync::{Notify, mpsc, oneshot, watch},
};
use ts_rs::TS;

use crate::{
    model::{HttpRequest, RequestKind},
    network::Network,
};

/// Older events are dropped past this many.
pub const MAX_EVENTS: usize = 10_000;
/// A message longer than this is shown cut short. Its real size is kept.
const MAX_DATA: usize = 1024 * 1024;
const MAX_BACKOFF: Duration = Duration::from_secs(30);
/// A connection that lasts this long starts the reconnect delay over.
const STABLE: Duration = Duration::from_secs(10);
const DEFAULT_SSE_RETRY: Duration = Duration::from_secs(3);
/// Events this close together are handed to the UI as one batch.
const BATCH_WINDOW: Duration = Duration::from_millis(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[ts(export, export_to = "../../../src/lib/bindings/")]
#[serde(rename_all = "camelCase")]
pub enum EventKind {
    /// The connection opened.
    Open,
    /// We sent a message.
    Sent,
    /// The server sent a message.
    Received,
    /// The connection closed.
    Close,
    Error,
    /// Something the app wants to say, such as that it's reconnecting.
    Info,
}

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export, export_to = "../../../src/lib/bindings/")]
#[serde(rename_all = "camelCase")]
pub struct Event {
    #[ts(type = "number")]
    pub seq: u64,
    /// Milliseconds since 1970.
    #[ts(type = "number")]
    pub at: u64,
    pub kind: EventKind,
    /// An SSE event name, or `text` or `binary` for a WebSocket frame.
    pub label: String,
    pub data: String,
    /// The real size of the message in bytes, which can be more than `data` holds.
    pub size: u32,
    pub truncated: bool,
    pub binary: bool,
    /// An SSE event's `id`.
    pub id: Option<String>,
    /// For `open`: the headers of the response.
    pub headers: Vec<(String, String)>,
}

#[derive(Debug, Clone, Serialize, PartialEq, TS)]
#[ts(export, export_to = "../../../src/lib/bindings/")]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum State {
    /// Not connected yet.
    Idle,
    Connecting,
    Open,
    Reconnecting {
        attempt: u32,
        #[ts(type = "number")]
        in_ms: u64,
    },
    Closed,
}

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export, export_to = "../../../src/lib/bindings/")]
#[serde(rename_all = "camelCase")]
pub struct Handshake {
    pub status: u16,
    pub status_text: String,
    pub headers: Vec<(String, String)>,
}

/// What a script sees of a message.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Inbound {
    pub data: String,
    pub label: String,
    pub id: Option<String>,
    pub binary: bool,
}

/// New events for the UI, and where things stand.
#[derive(Debug, Clone, Serialize, TS)]
#[ts(export, export_to = "../../../src/lib/bindings/")]
#[serde(rename_all = "camelCase")]
pub struct Batch {
    pub events: Vec<Event>,
    /// How many events have been dropped to stay within the limit, in total.
    #[ts(type = "number")]
    pub dropped: u64,
    pub state: State,
}

/// Why a connection ended.
pub(crate) enum Ended {
    /// We were asked to close.
    User,
    /// The server closed it. The text says how.
    Server(String),
    Failed(String),
}

pub(crate) enum Command {
    Send(String),
    Close,
}

pub(crate) struct ConnectError {
    pub message: String,
    /// Whether trying again could work.
    pub retryable: bool,
}

impl ConnectError {
    pub fn retryable(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            retryable: true,
        }
    }
    pub fn fatal(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            retryable: false,
        }
    }
}

/// Problems with the request itself, which retrying won't fix.
impl From<String> for ConnectError {
    fn from(message: String) -> Self {
        Self::fatal(message)
    }
}

#[derive(Default)]
struct Log {
    events: VecDeque<Event>,
    dropped: u64,
    next_seq: u64,
    /// The first event the UI hasn't been given.
    cursor: u64,
}

struct Control {
    commands: mpsc::UnboundedSender<Command>,
}

pub(crate) struct Shared {
    log: Mutex<Log>,
    /// Wakes whoever is forwarding the log: there are new events, or the state changed.
    changed: Notify,
    inbox: Mutex<VecDeque<Inbound>>,
    inbox_changed: Notify,
    state: watch::Sender<State>,
    control: Mutex<Option<Control>>,
    handshake: Mutex<Option<Handshake>>,
    bytes: AtomicUsize,
    opened: Mutex<Option<Instant>>,
    last_event_id: Mutex<Option<String>>,
    retry: Mutex<Option<Duration>>,
    user_closed: AtomicBool,
    /// The state the last batch reported, so a change of state is worth a batch of its own.
    reported: Mutex<State>,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn clip(data: String) -> (String, bool) {
    if data.len() <= MAX_DATA {
        return (data, false);
    }
    let mut end = MAX_DATA;
    while !data.is_char_boundary(end) {
        end -= 1;
    }
    (data[..end].to_string(), true)
}

impl Shared {
    fn push(&self, mut event: Event) {
        {
            let mut log = self.log.lock().unwrap();
            event.seq = log.next_seq;
            log.next_seq += 1;
            log.events.push_back(event);
            while log.events.len() > MAX_EVENTS {
                log.events.pop_front();
                log.dropped += 1;
            }
        }
        self.changed.notify_waiters();
    }

    fn make(kind: EventKind, label: &str, data: String, size: usize) -> Event {
        let (data, truncated) = clip(data);
        Event {
            seq: 0,
            at: now_ms(),
            kind,
            label: label.into(),
            data,
            size: size.min(u32::MAX as usize) as u32,
            truncated,
            binary: false,
            id: None,
            headers: vec![],
        }
    }

    fn note(&self, kind: EventKind, label: &str, text: impl Into<String>) {
        let text = text.into();
        let size = text.len();
        self.push(Self::make(kind, label, text, size));
    }

    pub fn sent(&self, label: &str, data: String) {
        let size = data.len();
        self.push(Self::make(EventKind::Sent, label, data, size));
    }

    pub fn received(&self, label: &str, data: String, id: Option<String>, binary: bool) {
        let size = data.len();
        self.received_sized(label, data, id, binary, size);
    }

    pub fn received_sized(
        &self,
        label: &str,
        data: String,
        id: Option<String>,
        binary: bool,
        size: usize,
    ) {
        let mut event = Self::make(EventKind::Received, label, data.clone(), size);
        event.id = id.clone();
        event.binary = binary;
        self.push(event);
        let mut inbox = self.inbox.lock().unwrap();
        inbox.push_back(Inbound {
            data,
            label: label.into(),
            id,
            binary,
        });
        while inbox.len() > MAX_EVENTS {
            inbox.pop_front();
        }
        drop(inbox);
        self.inbox_changed.notify_waiters();
    }

    pub fn add_bytes(&self, n: usize) {
        self.bytes.fetch_add(n, Ordering::Relaxed);
    }

    pub fn set_retry(&self, ms: u64) {
        *self.retry.lock().unwrap() = Some(Duration::from_millis(ms));
    }

    pub fn set_last_event_id(&self, id: String) {
        *self.last_event_id.lock().unwrap() = Some(id);
    }

    fn set_state(&self, state: State) {
        self.state.send_replace(state);
        self.changed.notify_waiters();
        self.inbox_changed.notify_waiters();
    }
}

/// One request's live connection.
pub struct Session {
    kind: RequestKind,
    runtime: Handle,
    shared: Arc<Shared>,
}

/// What a script's `socket.expect()` gets back.
pub enum Recv {
    Message(Inbound),
    Timeout,
    /// The connection is closed and nothing is waiting.
    Closed,
}

/// The connection as a whole, for a Post script.
#[derive(Debug, Clone)]
pub struct Transcript {
    pub handshake: Option<Handshake>,
    pub duration_ms: u64,
    pub bytes: usize,
    pub messages: Vec<Inbound>,
}

impl Session {
    /// `runtime` is where the connection will run.
    pub fn new(kind: RequestKind, runtime: Handle) -> Self {
        let (state, _) = watch::channel(State::Idle);
        Self {
            kind,
            runtime,
            shared: Arc::new(Shared {
                log: Mutex::default(),
                changed: Notify::new(),
                inbox: Mutex::default(),
                inbox_changed: Notify::new(),
                state,
                control: Mutex::new(None),
                handshake: Mutex::new(None),
                bytes: AtomicUsize::new(0),
                opened: Mutex::new(None),
                last_event_id: Mutex::new(None),
                retry: Mutex::new(None),
                user_closed: AtomicBool::new(false),
                reported: Mutex::new(State::Idle),
            }),
        }
    }

    pub fn kind(&self) -> RequestKind {
        self.kind
    }

    pub fn state(&self) -> State {
        self.shared.state.borrow().clone()
    }

    /// Whether the connection is finished: closed, and not about to reconnect.
    pub fn is_closed(&self) -> bool {
        *self.shared.state.borrow() == State::Closed
    }

    pub fn is_open(&self) -> bool {
        *self.shared.state.borrow() == State::Open
    }

    pub fn handshake(&self) -> Option<Handshake> {
        self.shared.handshake.lock().unwrap().clone()
    }

    /// Opens the connection and waits for it to be up. `request` has been through variable
    /// substitution.
    /// For tests that don't care about the network settings.
    #[cfg(test)]
    pub(crate) async fn connect(
        &self,
        root: PathBuf,
        request: HttpRequest,
    ) -> Result<Handshake, String> {
        self.connect_with(root, request, Arc::default()).await
    }

    pub async fn connect_with(
        &self,
        root: PathBuf,
        request: HttpRequest,
        network: Arc<Network>,
    ) -> Result<Handshake, String> {
        match self.state() {
            State::Idle | State::Closed => {}
            _ => return Err("already connected".into()),
        }
        let shared = self.shared.clone();
        shared.user_closed.store(false, Ordering::SeqCst);
        shared.inbox.lock().unwrap().clear();
        shared.bytes.store(0, Ordering::Relaxed);
        *shared.last_event_id.lock().unwrap() = None;
        *shared.retry.lock().unwrap() = None;
        shared.set_state(State::Connecting);

        let (commands, receiver) = mpsc::unbounded_channel();
        *shared.control.lock().unwrap() = Some(Control { commands });
        let (first, first_result) = oneshot::channel();
        self.runtime.spawn(supervise(
            shared, self.kind, root, request, network, receiver, first,
        ));
        first_result
            .await
            .unwrap_or_else(|_| Err("the connection stopped unexpectedly".into()))
    }

    /// Queues a message to send. WebSockets only.
    pub fn send(&self, text: String) -> Result<(), String> {
        if self.kind != RequestKind::Ws {
            return Err("only WebSocket connections can send messages".into());
        }
        if !self.is_open() {
            return Err("not connected".into());
        }
        let control = self.shared.control.lock().unwrap();
        control
            .as_ref()
            .ok_or("not connected")?
            .commands
            .send(Command::Send(text))
            .map_err(|_| "the connection has closed".to_string())
    }

    /// Closes the connection, and stops it from reconnecting.
    pub fn disconnect(&self) {
        self.shared.user_closed.store(true, Ordering::SeqCst);
        if let Some(control) = self.shared.control.lock().unwrap().as_ref() {
            let _ = control.commands.send(Command::Close);
        }
    }

    /// Waits until the connection is closed for good.
    pub async fn closed(&self) {
        let mut state = self.shared.state.subscribe();
        let _ = state
            .wait_for(|s| matches!(s, State::Closed | State::Idle))
            .await;
    }

    pub fn clear_log(&self) {
        let mut log = self.shared.log.lock().unwrap();
        log.events.clear();
        log.dropped = 0;
        log.cursor = log.next_seq;
    }

    /// Waits until there's something new for the UI, and returns it. Events that arrive close
    /// together come back as one batch. Returns `None` once the connection is closed and
    /// everything has been handed out.
    pub async fn next_batch(&self) -> Option<Batch> {
        loop {
            // Listen before looking, so that nothing arriving in between is missed.
            let notified = self.shared.changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();

            let batch = self.drain();
            let state_changed = self.report_state(&batch.state);
            if !batch.events.is_empty() || state_changed {
                tokio::time::sleep(BATCH_WINDOW).await;
                let more = self.drain();
                self.report_state(&more.state);
                let mut events = batch.events;
                events.extend(more.events);
                return Some(Batch {
                    events,
                    dropped: more.dropped,
                    state: more.state,
                });
            }
            if batch.state == State::Closed {
                return None;
            }
            notified.await;
        }
    }

    fn report_state(&self, state: &State) -> bool {
        let mut reported = self.shared.reported.lock().unwrap();
        let changed = *reported != *state;
        *reported = state.clone();
        changed
    }

    /// The events that haven't been handed out yet.
    pub fn drain(&self) -> Batch {
        let mut log = self.shared.log.lock().unwrap();
        let cursor = log.cursor;
        let events = log
            .events
            .iter()
            .filter(|e| e.seq >= cursor)
            .cloned()
            .collect();
        log.cursor = log.next_seq;
        Batch {
            events,
            dropped: log.dropped,
            state: self.state(),
        }
    }

    /// Everything in the log, for a UI that has just started listening.
    pub fn snapshot(&self) -> Batch {
        let mut log = self.shared.log.lock().unwrap();
        log.cursor = log.next_seq;
        Batch {
            events: log.events.iter().cloned().collect(),
            dropped: log.dropped,
            state: self.state(),
        }
    }

    /// The next message a script hasn't seen. Messages that arrive between calls are kept.
    pub async fn recv(&self, timeout: Duration) -> Recv {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let notified = self.shared.inbox_changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if let Some(message) = self.shared.inbox.lock().unwrap().pop_front() {
                return Recv::Message(message);
            }
            if matches!(self.state(), State::Closed | State::Idle) {
                return Recv::Closed;
            }
            tokio::select! {
                _ = &mut notified => {}
                _ = tokio::time::sleep_until(deadline) => return Recv::Timeout,
            }
        }
    }

    /// Everything the server sent, and how the connection went.
    pub fn transcript(&self) -> Transcript {
        let log = self.shared.log.lock().unwrap();
        let messages = log
            .events
            .iter()
            .filter(|e| e.kind == EventKind::Received)
            .map(|e| Inbound {
                data: e.data.clone(),
                label: e.label.clone(),
                id: e.id.clone(),
                binary: e.binary,
            })
            .collect();
        let duration_ms = self
            .shared
            .opened
            .lock()
            .unwrap()
            .map_or(0, |t| t.elapsed().as_millis() as u64);
        Transcript {
            handshake: self.handshake(),
            duration_ms,
            bytes: self.shared.bytes.load(Ordering::Relaxed),
            messages,
        }
    }
}

fn backoff(attempt: u32) -> Duration {
    let seconds = 1u64 << attempt.saturating_sub(1).min(5);
    Duration::from_secs(seconds).min(MAX_BACKOFF)
}

/// Connects, pumps messages until the connection ends, and reconnects if that's wanted.
async fn supervise(
    shared: Arc<Shared>,
    kind: RequestKind,
    root: PathBuf,
    request: HttpRequest,
    network: Arc<Network>,
    mut commands: mpsc::UnboundedReceiver<Command>,
    first: oneshot::Sender<Result<Handshake, String>>,
) {
    let mut first = Some(first);
    let auto = request.settings.auto_reconnect.unwrap_or(false);
    let mut attempt = 0u32;

    loop {
        attempt += 1;
        if attempt > 1 {
            shared.set_state(State::Connecting);
        }
        let last_id = shared.last_event_id.lock().unwrap().clone();
        if attempt == 1 && kind == RequestKind::Ws && network.has_custom_proxy() {
            shared.note(
                EventKind::Info,
                "proxy",
                "The proxy settings aren't used for WebSocket connections yet, so this connects directly",
            );
        }
        let opened = match kind {
            RequestKind::Ws => ws::connect(&request, &network)
                .await
                .map(|(c, h)| (Conn::Ws(Box::new(c)), h)),
            _ => sse::connect(&root, &request, last_id.as_deref(), &network)
                .await
                .map(|(c, h)| (Conn::Sse(c), h)),
        };

        let mut lasted = Duration::ZERO;
        let retry = match opened {
            Err(e) => {
                shared.note(EventKind::Error, "error", e.message.clone());
                if let Some(first) = first.take() {
                    shared.set_state(State::Closed);
                    let _ = first.send(Err(e.message));
                    return;
                }
                e.retryable
            }
            Ok((connection, handshake)) => {
                let mut open = Shared::make(
                    EventKind::Open,
                    "open",
                    format!("{} {}", handshake.status, handshake.status_text),
                    0,
                );
                open.headers = handshake.headers.clone();
                shared.push(open);
                *shared.handshake.lock().unwrap() = Some(handshake.clone());
                *shared.opened.lock().unwrap() = Some(Instant::now());
                shared.set_state(State::Open);
                if let Some(first) = first.take() {
                    let _ = first.send(Ok(handshake));
                }

                let began = Instant::now();
                let ended = match connection {
                    Conn::Ws(c) => ws::pump(*c, &shared, &mut commands).await,
                    Conn::Sse(c) => sse::pump(c, &shared, &mut commands).await,
                };
                lasted = began.elapsed();
                match ended {
                    Ended::User => {
                        shared.note(EventKind::Close, "close", "you closed the connection");
                        false
                    }
                    Ended::Server(how) => {
                        shared.note(EventKind::Close, "close", how);
                        true
                    }
                    Ended::Failed(why) => {
                        shared.note(EventKind::Error, "error", why);
                        true
                    }
                }
            }
        };

        if !retry || !auto || shared.user_closed.load(Ordering::SeqCst) {
            break;
        }
        if lasted >= STABLE {
            attempt = 0;
        }
        // An event stream can say how long to wait. Otherwise back off, so that a server which
        // keeps refusing isn't hammered.
        let delay = match kind {
            RequestKind::Sse => shared.retry.lock().unwrap().unwrap_or(DEFAULT_SSE_RETRY),
            _ => backoff(attempt),
        };
        shared.note(
            EventKind::Info,
            "reconnect",
            format!(
                "Reconnecting in {} (attempt {})",
                describe(delay),
                attempt + 1
            ),
        );
        shared.set_state(State::Reconnecting {
            attempt: attempt + 1,
            in_ms: delay.as_millis() as u64,
        });
        // Waiting to reconnect can be cut short by closing.
        let cancelled = tokio::select! {
            _ = tokio::time::sleep(delay) => false,
            command = recv_close(&mut commands) => command,
        };
        if cancelled || shared.user_closed.load(Ordering::SeqCst) {
            shared.note(EventKind::Info, "reconnect", "Stopped reconnecting");
            break;
        }
    }

    *shared.control.lock().unwrap() = None;
    shared.set_state(State::Closed);
}

enum Conn {
    Sse(sse::Connection),
    // Boxed because a WebSocket's connection is much bigger than an SSE one.
    Ws(Box<ws::Connection>),
}

/// Resolves when a close is requested, or true when the channel is gone.
async fn recv_close(commands: &mut mpsc::UnboundedReceiver<Command>) -> bool {
    loop {
        match commands.recv().await {
            Some(Command::Close) | None => return true,
            Some(Command::Send(_)) => {}
        }
    }
}

fn describe(d: Duration) -> String {
    if d.as_millis() < 1000 {
        format!("{} ms", d.as_millis())
    } else {
        format!("{} s", d.as_secs_f64())
    }
}
