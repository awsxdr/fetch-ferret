use super::*;
use crate::model::{Auth, Body, BodyType, Param, Settings};
use futures_util::{SinkExt, StreamExt};
use std::future::Future;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};
use tokio_tungstenite::tungstenite::{
    Message as Frame,
    handshake::server::{Request, Response},
    protocol::{CloseFrame, frame::coding::CloseCode},
};

pub(crate) type Heads = Arc<Mutex<Vec<String>>>;

async fn read_head(socket: &mut TcpStream) -> (String, Vec<u8>) {
    let mut buf = vec![];
    let mut chunk = [0u8; 4096];
    loop {
        let n = socket.read(&mut chunk).await.unwrap_or(0);
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&buf[..i]).to_string();
            return (head, buf[i + 4..].to_vec());
        }
    }
    (String::from_utf8_lossy(&buf).to_string(), vec![])
}

/// A raw HTTP server. `handler` gets each connection with its request head and how many
/// connections there have been before it.
pub(crate) async fn serve<F, Fut>(handler: F) -> (u16, Heads)
where
    F: Fn(TcpStream, String, Vec<u8>, usize) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = ()> + Send + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let heads: Heads = Arc::default();
    let log = heads.clone();
    let handler = Arc::new(handler);
    tokio::spawn(async move {
        let mut count = 0;
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let (head, rest) = read_head(&mut socket).await;
            log.lock().unwrap().push(head.clone());
            let handler = handler.clone();
            let n = count;
            count += 1;
            tokio::spawn(async move { handler(socket, head, rest, n).await });
        }
    });
    (port, heads)
}

pub(crate) const SSE_HEAD: &str = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n";

pub(crate) async fn say(socket: &mut TcpStream, text: &str) {
    let _ = socket.write_all(text.as_bytes()).await;
    let _ = socket.flush().await;
}

fn request(kind: RequestKind, url: String) -> HttpRequest {
    HttpRequest {
        kind,
        method: "GET".into(),
        url,
        ..HttpRequest::default()
    }
}

fn auto_reconnect(mut r: HttpRequest) -> HttpRequest {
    r.settings = Settings {
        auto_reconnect: Some(true),
        ..Settings::default()
    };
    r
}

fn session(kind: RequestKind) -> Session {
    Session::new(kind, Handle::current())
}

async fn message(s: &Session) -> Inbound {
    match s.recv(Duration::from_secs(5)).await {
        Recv::Message(m) => m,
        Recv::Timeout => panic!("no message arrived"),
        Recv::Closed => panic!("the connection closed"),
    }
}

async fn wait_closed(s: &Session) {
    tokio::time::timeout(Duration::from_secs(5), s.closed())
        .await
        .expect("the session never closed");
}

fn kinds(s: &Session) -> Vec<(EventKind, String)> {
    s.snapshot()
        .events
        .into_iter()
        .map(|e| (e.kind, e.label))
        .collect()
}

fn texts(s: &Session, kind: EventKind) -> Vec<String> {
    s.snapshot()
        .events
        .into_iter()
        .filter(|e| e.kind == kind)
        .map(|e| e.data)
        .collect()
}

// Server-sent events.
pub(crate) async fn sse_server() -> (u16, Heads) {
    serve(|mut socket, head, _, _| async move {
        say(&mut socket, SSE_HEAD).await;
        if head.starts_with("GET /ends") {
            say(&mut socket, "data: only\n\n").await;
            return;
        }
        say(
            &mut socket,
            ": hello\n\nevent: greeting\nid: 1\ndata: hi\n\ndata: {\"n\":2}\n\n",
        )
        .await;
        // Hold the stream open.
        tokio::time::sleep(Duration::from_secs(30)).await;
    })
    .await
}

#[tokio::test]
async fn sse_events_arrive_in_the_log_and_for_scripts() {
    let (port, _) = sse_server().await;
    let s = session(RequestKind::Sse);
    let handshake = s
        .connect(
            PathBuf::new(),
            request(RequestKind::Sse, format!("http://127.0.0.1:{port}/events")),
        )
        .await
        .unwrap();
    assert_eq!(handshake.status, 200);
    assert!(s.is_open());

    let first = message(&s).await;
    assert_eq!(
        (
            first.label.as_str(),
            first.data.as_str(),
            first.id.as_deref()
        ),
        ("greeting", "hi", Some("1"))
    );
    assert_eq!(message(&s).await.data, "{\"n\":2}");

    let log = s.snapshot().events;
    assert_eq!(log[0].kind, EventKind::Open);
    assert_eq!(log[0].data, "200 OK");
    assert!(
        log[0]
            .headers
            .iter()
            .any(|(k, v)| k == "content-type" && v == "text/event-stream")
    );
    assert_eq!(
        log.iter().filter(|e| e.kind == EventKind::Received).count(),
        2
    );
    s.disconnect();
    wait_closed(&s).await;
    assert_eq!(texts(&s, EventKind::Close), ["you closed the connection"]);
}

#[tokio::test]
async fn sse_asks_for_an_event_stream_and_sends_the_requests_headers_and_body() {
    let (port, heads) = serve(|mut socket, _, rest, _| async move {
        say(&mut socket, SSE_HEAD).await;
        say(&mut socket, &format!("data: got {}\n\n", rest.len())).await;
        tokio::time::sleep(Duration::from_secs(30)).await;
    })
    .await;
    let s = session(RequestKind::Sse);
    let mut r = request(RequestKind::Sse, format!("http://127.0.0.1:{port}/stream"));
    r.method = "POST".into();
    r.headers = vec![Param {
        name: "X-Trace".into(),
        value: "abc".into(),
        ..Param::default()
    }];
    r.auth = Some(Auth::new("bearer", &[("token", "tok")]));
    r.body = Some(Body {
        kind: BodyType::Json,
        content: "{\"stream\":true}".into(),
        fields: vec![],
    });
    s.connect(PathBuf::new(), r).await.unwrap();
    // The body may arrive with the head, or just after it.
    let m = message(&s).await;
    assert!(m.data.starts_with("got "));
    let head = heads.lock().unwrap()[0].to_lowercase();
    assert!(head.starts_with("post /stream"), "{head}");
    assert!(head.contains("accept: text/event-stream"), "{head}");
    assert!(
        head.contains("x-trace: abc") && head.contains("authorization: bearer tok"),
        "{head}"
    );
    assert!(head.contains("content-type: application/json"), "{head}");
    s.disconnect();
}

#[tokio::test]
async fn an_accept_header_the_request_sets_is_kept() {
    let (port, heads) = sse_server().await;
    let s = session(RequestKind::Sse);
    let mut r = request(RequestKind::Sse, format!("http://127.0.0.1:{port}/events"));
    r.headers = vec![Param {
        name: "accept".into(),
        value: "application/x-ndjson".into(),
        ..Param::default()
    }];
    s.connect(PathBuf::new(), r).await.unwrap();
    let head = heads.lock().unwrap()[0].to_lowercase();
    assert!(
        head.contains("accept: application/x-ndjson") && !head.contains("text/event-stream"),
        "{head}"
    );
    s.disconnect();
}

#[tokio::test]
async fn sse_when_the_server_ends_the_stream_it_closes() {
    let (port, _) = sse_server().await;
    let s = session(RequestKind::Sse);
    s.connect(
        PathBuf::new(),
        request(RequestKind::Sse, format!("http://127.0.0.1:{port}/ends")),
    )
    .await
    .unwrap();
    assert_eq!(message(&s).await.data, "only");
    wait_closed(&s).await;
    assert_eq!(texts(&s, EventKind::Close), ["the server ended the stream"]);
    // Nothing more arrives, and waiting for it says the connection is gone.
    assert!(matches!(s.recv(Duration::from_secs(1)).await, Recv::Closed));
}

#[tokio::test]
async fn sse_an_error_status_is_reported_with_the_body_and_closes() {
    let (port, _) = serve(|mut socket, _, _, _| async move {
        say(
            &mut socket,
            "HTTP/1.1 401 Unauthorized\r\nContent-Length: 12\r\nConnection: close\r\n\r\nbad api key!",
        )
        .await;
    })
    .await;
    let s = session(RequestKind::Sse);
    let e = s
        .connect(
            PathBuf::new(),
            request(RequestKind::Sse, format!("http://127.0.0.1:{port}/x")),
        )
        .await
        .unwrap_err();
    assert!(
        e.contains("401 Unauthorized") && e.contains("bad api key!"),
        "{e}"
    );
    assert!(s.is_closed());
    assert_eq!(kinds(&s)[0].0, EventKind::Error);
}

#[tokio::test]
async fn a_connection_that_is_refused_is_reported() {
    let port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    for kind in [RequestKind::Sse, RequestKind::Ws] {
        let scheme = if kind == RequestKind::Ws {
            "ws"
        } else {
            "http"
        };
        let s = session(kind);
        let e = s
            .connect(
                PathBuf::new(),
                request(kind, format!("{scheme}://127.0.0.1:{port}/")),
            )
            .await
            .unwrap_err();
        assert!(!e.is_empty());
        assert!(s.is_closed());
    }
}

#[tokio::test]
async fn sse_reconnects_by_itself_when_asked_and_sends_the_last_event_id() {
    let (port, heads) = serve(|mut socket, _, _, n| async move {
        say(&mut socket, SSE_HEAD).await;
        if n == 0 {
            say(&mut socket, "retry: 100\nid: 5\ndata: first\n\n").await;
            return;
        }
        say(&mut socket, "data: second\n\n").await;
        tokio::time::sleep(Duration::from_secs(30)).await;
    })
    .await;
    let s = session(RequestKind::Sse);
    let r = auto_reconnect(request(
        RequestKind::Sse,
        format!("http://127.0.0.1:{port}/events"),
    ));
    s.connect(PathBuf::new(), r).await.unwrap();
    assert_eq!(message(&s).await.data, "first");
    assert_eq!(message(&s).await.data, "second");
    let second = heads.lock().unwrap()[1].to_lowercase();
    assert!(second.contains("last-event-id: 5"), "{second}");
    assert!(
        texts(&s, EventKind::Info)
            .iter()
            .any(|t| t.starts_with("Reconnecting in 100 ms"))
    );
    assert!(s.is_open());
    s.disconnect();
    wait_closed(&s).await;
}

#[tokio::test]
async fn it_does_not_reconnect_unless_asked() {
    let (port, heads) = sse_server().await;
    let s = session(RequestKind::Sse);
    s.connect(
        PathBuf::new(),
        request(RequestKind::Sse, format!("http://127.0.0.1:{port}/ends")),
    )
    .await
    .unwrap();
    wait_closed(&s).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(heads.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn disconnecting_while_waiting_to_reconnect_stops_for_good() {
    let (port, heads) = serve(|mut socket, _, _, _| async move {
        say(&mut socket, SSE_HEAD).await;
        say(&mut socket, "retry: 60000\ndata: x\n\n").await;
    })
    .await;
    let s = session(RequestKind::Sse);
    let r = auto_reconnect(request(
        RequestKind::Sse,
        format!("http://127.0.0.1:{port}/e"),
    ));
    s.connect(PathBuf::new(), r).await.unwrap();
    message(&s).await;
    let waiting = async {
        loop {
            if matches!(s.state(), State::Reconnecting { .. }) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(5), waiting)
        .await
        .unwrap();
    s.disconnect();
    wait_closed(&s).await;
    assert_eq!(heads.lock().unwrap().len(), 1);
    assert!(
        texts(&s, EventKind::Info)
            .iter()
            .any(|t| t == "Stopped reconnecting")
    );
}

#[tokio::test]
async fn a_client_error_is_not_retried() {
    let (port, heads) = serve(|mut socket, _, _, _| async move {
        say(
            &mut socket,
            "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        )
        .await;
    })
    .await;
    let s = session(RequestKind::Sse);
    let r = auto_reconnect(request(
        RequestKind::Sse,
        format!("http://127.0.0.1:{port}/e"),
    ));
    assert!(s.connect(PathBuf::new(), r).await.is_err());
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(heads.lock().unwrap().len(), 1);
}

// The log.
#[tokio::test]
async fn the_log_keeps_the_last_ten_thousand_events() {
    let (port, _) = serve(|mut socket, _, _, _| async move {
        say(&mut socket, SSE_HEAD).await;
        let mut batch = String::new();
        for i in 0..10_050 {
            batch += &format!("data: {i}\n\n");
        }
        say(&mut socket, &batch).await;
        tokio::time::sleep(Duration::from_secs(30)).await;
    })
    .await;
    let s = session(RequestKind::Sse);
    s.connect(
        PathBuf::new(),
        request(RequestKind::Sse, format!("http://127.0.0.1:{port}/e")),
    )
    .await
    .unwrap();
    // The inbox is bounded too, but what matters here is the log.
    let wait = async {
        while s
            .snapshot()
            .events
            .iter()
            .filter(|e| e.kind == EventKind::Received)
            .count()
            < 9_000
        {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(20), wait)
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    let log = s.snapshot();
    assert_eq!(log.events.len(), MAX_EVENTS);
    // 1 open event + 10,050 messages = 10,051, so 51 were dropped, oldest first.
    assert_eq!(log.dropped, 51);
    assert_eq!(log.events.last().unwrap().data, "10049");
    s.disconnect();
}

#[tokio::test]
async fn a_huge_message_is_cut_short_but_its_size_is_kept() {
    let (port, _) = serve(|mut socket, _, _, _| async move {
        say(&mut socket, SSE_HEAD).await;
        say(
            &mut socket,
            &format!("data: {}\n\n", "x".repeat(3 * 1024 * 1024)),
        )
        .await;
        tokio::time::sleep(Duration::from_secs(30)).await;
    })
    .await;
    let s = session(RequestKind::Sse);
    s.connect(
        PathBuf::new(),
        request(RequestKind::Sse, format!("http://127.0.0.1:{port}/e")),
    )
    .await
    .unwrap();
    // Scripts get the whole thing.
    assert_eq!(message(&s).await.data.len(), 3 * 1024 * 1024);
    let event = s
        .snapshot()
        .events
        .into_iter()
        .find(|e| e.kind == EventKind::Received)
        .unwrap();
    assert!(event.truncated);
    assert_eq!(event.data.len(), 1024 * 1024);
    assert_eq!(event.size, 3 * 1024 * 1024);
    s.disconnect();
}

#[tokio::test]
async fn draining_hands_out_each_event_once() {
    let (port, _) = sse_server().await;
    let s = session(RequestKind::Sse);
    s.connect(
        PathBuf::new(),
        request(RequestKind::Sse, format!("http://127.0.0.1:{port}/events")),
    )
    .await
    .unwrap();
    message(&s).await;
    message(&s).await;
    let first = s.drain();
    assert_eq!(first.events.len(), 3);
    assert_eq!(first.state, State::Open);
    assert!(s.drain().events.is_empty());
    // A new listener can still get the lot.
    assert_eq!(s.snapshot().events.len(), 3);
    s.clear_log();
    assert!(s.snapshot().events.is_empty());
    s.disconnect();
}

#[tokio::test]
async fn messages_that_arrive_before_a_script_asks_are_kept_in_order() {
    let (port, _) = serve(|mut socket, _, _, _| async move {
        say(&mut socket, SSE_HEAD).await;
        say(&mut socket, "data: 1\n\ndata: 2\n\ndata: 3\n\n").await;
        tokio::time::sleep(Duration::from_secs(30)).await;
    })
    .await;
    let s = session(RequestKind::Sse);
    s.connect(
        PathBuf::new(),
        request(RequestKind::Sse, format!("http://127.0.0.1:{port}/e")),
    )
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let got = [
        message(&s).await.data,
        message(&s).await.data,
        message(&s).await.data,
    ];
    assert_eq!(got, ["1", "2", "3"]);
    assert!(matches!(
        s.recv(Duration::from_millis(100)).await,
        Recv::Timeout
    ));
    s.disconnect();
}

#[tokio::test]
async fn a_session_can_be_used_again_after_it_closes() {
    let (port, _) = sse_server().await;
    let s = session(RequestKind::Sse);
    let r = request(RequestKind::Sse, format!("http://127.0.0.1:{port}/ends"));
    s.connect(PathBuf::new(), r.clone()).await.unwrap();
    wait_closed(&s).await;
    assert!(s.connect(PathBuf::new(), r.clone()).await.is_ok());
    assert!(s.connect(PathBuf::new(), r).await.is_err() || s.is_closed());
}

#[tokio::test]
async fn the_transcript_has_the_handshake_and_what_was_received() {
    let (port, _) = sse_server().await;
    let s = session(RequestKind::Sse);
    s.connect(
        PathBuf::new(),
        request(RequestKind::Sse, format!("http://127.0.0.1:{port}/events")),
    )
    .await
    .unwrap();
    message(&s).await;
    message(&s).await;
    let t = s.transcript();
    assert_eq!(t.handshake.unwrap().status, 200);
    assert_eq!(t.messages.len(), 2);
    assert!(t.bytes > 0);
    s.disconnect();
}

// WebSockets.
/// Echoes text, says hello on connecting, and understands a few commands.
pub(crate) async fn ws_server() -> (u16, Heads) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let heads: Heads = Arc::default();
    let seen = heads.clone();
    tokio::spawn(async move {
        loop {
            let Ok((socket, _)) = listener.accept().await else {
                return;
            };
            let seen = seen.clone();
            tokio::spawn(async move {
                let record = |req: &Request, resp: Response| {
                    let mut head = req.uri().path().to_string();
                    for (k, v) in req.headers() {
                        head += &format!("\n{}: {}", k, v.to_str().unwrap_or(""));
                    }
                    seen.lock().unwrap().push(head.to_lowercase());
                    Ok(resp)
                };
                let Ok(mut ws) = tokio_tungstenite::accept_hdr_async(socket, record).await else {
                    return;
                };
                let _ = ws.send(Frame::text("{\"type\":\"hello\"}")).await;
                while let Some(Ok(frame)) = ws.next().await {
                    match frame {
                        Frame::Text(t) if t.as_str() == "close me" => {
                            let _ = ws
                                .close(Some(CloseFrame {
                                    code: CloseCode::Library(4000),
                                    reason: "goodbye".into(),
                                }))
                                .await;
                            return;
                        }
                        Frame::Text(t) if t.as_str() == "binary" => {
                            let _ = ws
                                .send(Frame::Binary(vec![0xde, 0xad, 0xbe, 0xef].into()))
                                .await;
                        }
                        Frame::Text(t) => {
                            let _ = ws.send(Frame::text(format!("echo:{t}"))).await;
                        }
                        Frame::Close(_) => return,
                        _ => {}
                    }
                }
            });
        }
    });
    (port, heads)
}

fn ws_request(port: u16) -> HttpRequest {
    request(RequestKind::Ws, format!("ws://127.0.0.1:{port}/live"))
}

#[tokio::test]
async fn a_websocket_connects_sends_and_receives() {
    let (port, _) = ws_server().await;
    let s = session(RequestKind::Ws);
    let handshake = s.connect(PathBuf::new(), ws_request(port)).await.unwrap();
    assert_eq!(handshake.status, 101);
    assert_eq!(message(&s).await.data, "{\"type\":\"hello\"}");
    s.send("hi".into()).unwrap();
    let echo = message(&s).await;
    assert_eq!(
        (echo.data.as_str(), echo.label.as_str()),
        ("echo:hi", "text")
    );

    let log = kinds(&s);
    assert_eq!(
        log.iter().map(|(k, _)| *k).collect::<Vec<_>>(),
        [
            EventKind::Open,
            EventKind::Received,
            EventKind::Sent,
            EventKind::Received
        ]
    );
    s.disconnect();
    wait_closed(&s).await;
    assert_eq!(texts(&s, EventKind::Close), ["you closed the connection"]);
}

#[tokio::test]
async fn the_requests_headers_query_and_auth_go_in_the_handshake() {
    let (port, heads) = ws_server().await;
    let s = session(RequestKind::Ws);
    let mut r = ws_request(port);
    r.headers = vec![
        Param {
            name: "X-Tenant".into(),
            value: "acme".into(),
            ..Param::default()
        },
        // These are the handshake's own, and the request mustn't be able to break them.
        Param {
            name: "Connection".into(),
            value: "close".into(),
            ..Param::default()
        },
    ];
    r.query = vec![Param {
        name: "room".into(),
        value: "7".into(),
        ..Param::default()
    }];
    r.auth = Some(Auth::new("bearer", &[("token", "sekret")]));
    s.connect(PathBuf::new(), r).await.unwrap();
    let head = heads.lock().unwrap()[0].clone();
    assert!(head.starts_with("/live"), "{head}");
    assert!(
        head.contains("x-tenant: acme") && head.contains("authorization: bearer sekret"),
        "{head}"
    );
    assert!(head.contains("connection: upgrade"), "{head}");
    s.disconnect();
}

#[tokio::test]
async fn binary_frames_are_shown_as_hex_with_their_size() {
    let (port, _) = ws_server().await;
    let s = session(RequestKind::Ws);
    s.connect(PathBuf::new(), ws_request(port)).await.unwrap();
    message(&s).await;
    s.send("binary".into()).unwrap();
    let m = message(&s).await;
    assert!(m.binary);
    assert_eq!(m.data, "de ad be ef");
    let event = s
        .snapshot()
        .events
        .into_iter()
        .rfind(|e| e.kind == EventKind::Received)
        .unwrap();
    assert_eq!(
        (event.label.as_str(), event.size, event.binary),
        ("binary", 4, true)
    );
    s.disconnect();
}

#[tokio::test]
async fn a_close_from_the_server_is_logged_with_its_code_and_reason() {
    let (port, _) = ws_server().await;
    let s = session(RequestKind::Ws);
    s.connect(PathBuf::new(), ws_request(port)).await.unwrap();
    s.send("close me".into()).unwrap();
    wait_closed(&s).await;
    assert_eq!(
        texts(&s, EventKind::Close),
        ["the server closed the connection (code 4000): goodbye"]
    );
}

#[tokio::test]
async fn a_websocket_reconnects_when_asked() {
    let (port, heads) = ws_server().await;
    let s = session(RequestKind::Ws);
    s.connect(PathBuf::new(), auto_reconnect(ws_request(port)))
        .await
        .unwrap();
    message(&s).await;
    s.send("close me".into()).unwrap();
    // After a second's backoff it connects again, and the server says hello again.
    let hello = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            match s.recv(Duration::from_secs(10)).await {
                Recv::Message(m) if m.data.contains("hello") => return m,
                Recv::Message(_) => {}
                other => panic!("unexpected {:?}", matches!(other, Recv::Closed)),
            }
        }
    })
    .await
    .unwrap();
    assert!(hello.data.contains("hello"));
    assert_eq!(heads.lock().unwrap().len(), 2);
    s.disconnect();
    wait_closed(&s).await;
}

#[tokio::test]
async fn sending_when_not_connected_or_over_sse_is_an_error() {
    let s = session(RequestKind::Ws);
    assert!(s.send("x".into()).unwrap_err().contains("not connected"));
    let (port, _) = sse_server().await;
    let sse = session(RequestKind::Sse);
    sse.connect(
        PathBuf::new(),
        request(RequestKind::Sse, format!("http://127.0.0.1:{port}/events")),
    )
    .await
    .unwrap();
    assert!(sse.send("x".into()).unwrap_err().contains("only WebSocket"));
    sse.disconnect();
}

#[tokio::test]
async fn a_websocket_url_must_say_ws() {
    let s = session(RequestKind::Ws);
    let e = s
        .connect(
            PathBuf::new(),
            request(RequestKind::Ws, "http://127.0.0.1:1/x".into()),
        )
        .await
        .unwrap_err();
    assert!(e.contains("ws://"), "{e}");
}

#[tokio::test]
async fn aws_signatures_are_refused_for_websockets_rather_than_ignored() {
    let s = session(RequestKind::Ws);
    let mut r = request(RequestKind::Ws, "ws://127.0.0.1:1/x".into());
    r.auth = Some(Auth::new("awsv4", &[]));
    let e = s.connect(PathBuf::new(), r).await.unwrap_err();
    assert!(e.contains("AWS"), "{e}");
}

#[tokio::test]
async fn waiting_for_a_message_times_out() {
    let (port, _) = ws_server().await;
    let s = session(RequestKind::Ws);
    s.connect(PathBuf::new(), ws_request(port)).await.unwrap();
    message(&s).await;
    let started = Instant::now();
    assert!(matches!(
        s.recv(Duration::from_millis(200)).await,
        Recv::Timeout
    ));
    assert!(started.elapsed() < Duration::from_secs(2));
    s.disconnect();
}

// The app's runtime has several threads, so this one needs them too: the opener blocks one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_connection_outlives_the_runtime_that_opened_it() {
    // Scripts open connections from their own short-lived runtimes.
    let (port, _) = ws_server().await;
    let s = Arc::new(session(RequestKind::Ws));
    let opener = s.clone();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(opener.connect(PathBuf::new(), ws_request(port)))
            .unwrap();
    })
    .join()
    .unwrap();
    assert!(s.is_open());
    s.send("still here".into()).unwrap();
    let texts: Vec<_> = [message(&s).await.data, message(&s).await.data].into();
    assert_eq!(texts[1], "echo:still here");
    s.disconnect();
}

#[test]
fn the_reconnect_delay_doubles_up_to_a_limit() {
    let delays: Vec<_> = (1..=8).map(|n| backoff(n).as_secs()).collect();
    assert_eq!(delays, [1, 2, 4, 8, 16, 30, 30, 30]);
}

#[tokio::test]
async fn batches_group_events_and_end_when_the_connection_closes() {
    let (port, _) = serve(|mut socket, _, _, _| async move {
        say(&mut socket, SSE_HEAD).await;
        say(&mut socket, "data: 1\n\ndata: 2\n\ndata: 3\n\n").await;
    })
    .await;
    let s = session(RequestKind::Sse);
    s.connect(
        PathBuf::new(),
        request(RequestKind::Sse, format!("http://127.0.0.1:{port}/e")),
    )
    .await
    .unwrap();
    let mut events = vec![];
    let mut batches = 0;
    let mut last_state = State::Idle;
    while let Some(batch) = tokio::time::timeout(Duration::from_secs(5), s.next_batch())
        .await
        .expect("a batch never came")
    {
        batches += 1;
        events.extend(batch.events);
        last_state = batch.state;
    }
    assert_eq!(last_state, State::Closed);
    // Open, three messages, and the close, in order, with nothing missed or repeated.
    let seqs: Vec<_> = events.iter().map(|e| e.seq).collect();
    assert_eq!(seqs, (0..seqs.len() as u64).collect::<Vec<_>>());
    assert_eq!(
        events
            .iter()
            .filter(|e| e.kind == EventKind::Received)
            .count(),
        3
    );
    assert_eq!(events.last().unwrap().kind, EventKind::Close);
    assert!(batches <= 4, "{batches} batches for a handful of events");
}

#[tokio::test]
async fn a_change_of_state_alone_is_reported() {
    let (port, _) = sse_server().await;
    let s = session(RequestKind::Sse);
    s.connect(
        PathBuf::new(),
        request(RequestKind::Sse, format!("http://127.0.0.1:{port}/events")),
    )
    .await
    .unwrap();
    // Take everything so far, then close with nothing in the log but the closing itself.
    while s
        .next_batch()
        .await
        .is_some_and(|b| b.state != State::Open || b.events.len() < 3)
    {}
    s.disconnect();
    let batch = tokio::time::timeout(Duration::from_secs(5), s.next_batch())
        .await
        .unwrap()
        .unwrap();
    assert!(
        batch.events.iter().any(|e| e.kind == EventKind::Close) || batch.state == State::Closed
    );
}
