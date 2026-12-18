//! Server-sent events: the line parser, and the connection that feeds it.
//!
//! The parser follows the HTML spec's "event stream interpretation": fields are `data`, `event`,
//! `id` and `retry`, an event is dispatched by a blank line, and lines may end in LF, CR or CRLF.

use std::path::Path;

use tokio::sync::mpsc;

use super::{Command, ConnectError, Ended, Handshake, Shared};
use crate::{http, model::HttpRequest, network::Network};

/// A line this long with no end is not an event stream.
const MAX_LINE: usize = 8 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub struct SseEvent {
    /// `message` unless the server named it.
    pub event: String,
    pub data: String,
    pub id: Option<String>,
}

/// What the stream said, other than events.
#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    Event(SseEvent),
    /// The server's `retry:` field, in milliseconds.
    Retry(u64),
    /// The id of the last event, which a reconnection sends back.
    LastId(String),
}

#[derive(Default)]
pub struct Parser {
    buf: Vec<u8>,
    started: bool,
    data: Vec<String>,
    event: String,
    id: Option<String>,
    last_id: Option<String>,
}

impl Parser {
    /// Adds bytes and returns what they completed.
    pub fn feed(&mut self, bytes: &[u8]) -> Result<Vec<Item>, String> {
        self.buf.extend_from_slice(bytes);
        if !self.started && self.buf.len() >= 3 {
            self.started = true;
            if self.buf.starts_with(&[0xEF, 0xBB, 0xBF]) {
                self.buf.drain(..3);
            }
        }
        let mut items = vec![];
        let mut start = 0;
        loop {
            let rest = &self.buf[start..];
            let Some(end) = rest.iter().position(|&b| b == b'\n' || b == b'\r') else {
                break;
            };
            // A CR at the very end might be the first half of a CRLF. Wait to see.
            if rest[end] == b'\r' && end + 1 == rest.len() {
                break;
            }
            let skip = if rest[end] == b'\r' && rest[end + 1] == b'\n' {
                2
            } else {
                1
            };
            let line = String::from_utf8_lossy(&rest[..end]).into_owned();
            start += end + skip;
            self.line(&line, &mut items);
        }
        self.buf.drain(..start);
        if self.buf.len() > MAX_LINE {
            return Err(
                "the server sent a line longer than 8 MB, so this isn't an event stream".into(),
            );
        }
        Ok(items)
    }

    fn line(&mut self, line: &str, items: &mut Vec<Item>) {
        if line.is_empty() {
            self.dispatch(items);
            return;
        }
        if line.starts_with(':') {
            return;
        }
        let (field, value) = match line.split_once(':') {
            Some((field, value)) => (field, value.strip_prefix(' ').unwrap_or(value)),
            None => (line, ""),
        };
        match field {
            "data" => self.data.push(value.to_string()),
            "event" => self.event = value.to_string(),
            "id" if !value.contains('\0') => self.id = Some(value.to_string()),
            "retry" => {
                if let Ok(ms) = value.parse::<u64>() {
                    items.push(Item::Retry(ms));
                }
            }
            _ => {}
        }
    }

    fn dispatch(&mut self, items: &mut Vec<Item>) {
        let id = self.id.take();
        if let Some(id) = &id {
            self.last_id = Some(id.clone());
            items.push(Item::LastId(id.clone()));
        }
        let event = std::mem::take(&mut self.event);
        if self.data.is_empty() {
            return;
        }
        let data = std::mem::take(&mut self.data).join("\n");
        items.push(Item::Event(SseEvent {
            event: if event.is_empty() {
                "message".into()
            } else {
                event
            },
            data,
            id,
        }));
    }
}

pub struct Connection {
    response: reqwest::Response,
}

fn status_error(status: reqwest::StatusCode, body: &str) -> ConnectError {
    let mut message = format!(
        "the server replied {} {}",
        status.as_u16(),
        status.canonical_reason().unwrap_or_default()
    );
    let body = body.trim();
    if !body.is_empty() {
        let clipped: String = body.chars().take(500).collect();
        message += &format!("\n{clipped}");
    }
    // Client errors won't fix themselves. Being rate limited or timed out might.
    let retryable = !status.is_client_error() || matches!(status.as_u16(), 408 | 429);
    ConnectError { message, retryable }
}

pub async fn connect(
    root: &Path,
    request: &HttpRequest,
    last_event_id: Option<&str>,
    network: &Network,
) -> Result<(Connection, Handshake), ConnectError> {
    let mut request = request.clone();
    for (name, value) in [
        ("Accept", "text/event-stream"),
        ("Cache-Control", "no-cache"),
    ] {
        let given = request
            .headers
            .iter()
            .any(|h| !h.disabled && h.name.eq_ignore_ascii_case(name));
        if !given {
            request.headers.push(crate::model::Param {
                name: name.into(),
                value: value.into(),
                ..Default::default()
            });
        }
    }
    let timeout = http::timeout(&request)?;
    let (client, mut built) = http::build(root, &request, true, network).await?;
    if let Some(id) = last_event_id
        && let Ok(value) = reqwest::header::HeaderValue::from_str(id)
    {
        built.headers_mut().insert("last-event-id", value);
    }
    let response = tokio::time::timeout(timeout, client.execute(built))
        .await
        .map_err(|_| ConnectError::retryable("the server didn't start responding in time"))?
        .map_err(|e| ConnectError::retryable(http::describe(e)))?;
    let status = response.status();
    if !status.is_success() {
        let body = response.text().await.unwrap_or_default();
        return Err(status_error(status, &body));
    }
    let headers = response
        .headers()
        .iter()
        .map(|(k, v)| {
            (
                k.to_string(),
                String::from_utf8_lossy(v.as_bytes()).into_owned(),
            )
        })
        .collect();
    let handshake = Handshake {
        status: status.as_u16(),
        status_text: status.canonical_reason().unwrap_or_default().into(),
        headers,
    };
    Ok((Connection { response }, handshake))
}

pub async fn pump(
    mut conn: Connection,
    shared: &Shared,
    commands: &mut mpsc::UnboundedReceiver<Command>,
) -> Ended {
    let mut parser = Parser::default();
    loop {
        tokio::select! {
            chunk = conn.response.chunk() => match chunk {
                Ok(Some(bytes)) => {
                    shared.add_bytes(bytes.len());
                    match parser.feed(&bytes) {
                        Ok(items) => {
                            for item in items {
                                match item {
                                    Item::Event(e) => shared.received(&e.event, e.data, e.id, false),
                                    Item::Retry(ms) => shared.set_retry(ms),
                                    Item::LastId(id) => shared.set_last_event_id(id),
                                }
                            }
                        }
                        Err(e) => return Ended::Failed(e),
                    }
                }
                Ok(None) => return Ended::Server("the server ended the stream".into()),
                Err(e) => return Ended::Failed(http::describe(e)),
            },
            command = commands.recv() => match command {
                Some(Command::Send(_)) => {}
                Some(Command::Close) | None => return Ended::User,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(chunks: &[&str]) -> Vec<SseEvent> {
        let mut parser = Parser::default();
        let mut events = vec![];
        for chunk in chunks {
            for item in parser.feed(chunk.as_bytes()).unwrap() {
                if let Item::Event(e) = item {
                    events.push(e);
                }
            }
        }
        events
    }

    fn event(event: &str, data: &str) -> SseEvent {
        SseEvent {
            event: event.into(),
            data: data.into(),
            id: None,
        }
    }

    #[test]
    fn a_simple_event() {
        assert_eq!(parse(&["data: hello\n\n"]), [event("message", "hello")]);
    }

    #[test]
    fn named_events_and_ids() {
        let events = parse(&["event: order.created\nid: 7\ndata: {}\n\n"]);
        assert_eq!(
            events,
            [SseEvent {
                event: "order.created".into(),
                data: "{}".into(),
                id: Some("7".into())
            }]
        );
    }

    #[test]
    fn several_data_lines_are_joined_with_newlines() {
        assert_eq!(
            parse(&["data: a\ndata: b\ndata:\ndata: c\n\n"]),
            [event("message", "a\nb\n\nc")]
        );
    }

    #[test]
    fn only_one_leading_space_is_removed() {
        assert_eq!(
            parse(&["data:  two\ndata:none\n\n"]),
            [event("message", " two\nnone")]
        );
    }

    #[test]
    fn comments_and_unknown_fields_are_ignored() {
        assert_eq!(
            parse(&[": keep-alive\nfoo: bar\ndata: x\n\n"]),
            [event("message", "x")]
        );
    }

    #[test]
    fn a_line_with_no_colon_is_a_field_with_an_empty_value() {
        assert_eq!(parse(&["data\n\n"]), [event("message", "")]);
    }

    #[test]
    fn an_event_with_no_data_is_not_dispatched() {
        assert!(parse(&["event: ping\n\n"]).is_empty());
        // ...and its name doesn't leak into the next event.
        assert_eq!(
            parse(&["event: ping\n\ndata: x\n\n"]),
            [event("message", "x")]
        );
    }

    #[test]
    fn every_line_ending_works() {
        assert_eq!(parse(&["data: a\r\n\r\ndata: b\r\rdata: c\n\n"]).len(), 3);
    }

    #[test]
    fn events_can_arrive_in_pieces() {
        let events = parse(&["da", "ta: he", "llo\n", "\n", "data: again\n", "\n"]);
        assert_eq!(
            events,
            [event("message", "hello"), event("message", "again")]
        );
    }

    #[test]
    fn a_crlf_split_between_chunks_is_one_line_ending() {
        let events = parse(&["data: a\r", "\n\r", "\ndata: b\n\n"]);
        assert_eq!(events, [event("message", "a"), event("message", "b")]);
    }

    #[test]
    fn a_multi_byte_character_split_between_chunks_survives() {
        let bytes = "data: héllo ✓\n\n".as_bytes();
        let mut parser = Parser::default();
        let mut out = parser.feed(&bytes[..8]).unwrap();
        out.extend(parser.feed(&bytes[8..]).unwrap());
        assert_eq!(out, [Item::Event(event("message", "héllo ✓"))]);
    }

    #[test]
    fn a_leading_byte_order_mark_is_dropped() {
        let mut parser = Parser::default();
        let items = parser.feed(b"\xEF\xBB\xBFdata: x\n\n").unwrap();
        assert_eq!(items, [Item::Event(event("message", "x"))]);
    }

    #[test]
    fn retry_and_last_id_are_reported() {
        let mut parser = Parser::default();
        let items = parser
            .feed(b"retry: 1500\nretry: soon\nid: 42\ndata: x\n\n")
            .unwrap();
        assert!(items.contains(&Item::Retry(1500)));
        assert!(!items.iter().any(|i| matches!(i, Item::Retry(0))));
        assert!(items.contains(&Item::LastId("42".into())));
        // An id with no data still counts.
        let items = parser.feed(b"id: 43\n\n").unwrap();
        assert_eq!(items, [Item::LastId("43".into())]);
    }

    #[test]
    fn an_endless_line_is_refused() {
        let mut parser = Parser::default();
        let chunk = vec![b'x'; 1024 * 1024];
        let result = (0..9).try_for_each(|_| parser.feed(&chunk).map(|_| ()));
        assert!(result.unwrap_err().contains("8 MB"));
    }

    #[test]
    fn an_unfinished_event_is_never_dispatched() {
        assert!(parse(&["data: never finished\n"]).is_empty());
    }
}
