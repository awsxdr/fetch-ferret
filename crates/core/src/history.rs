//! Request history: what was sent and what came back, this session only.
//!
//! It lives in memory, per project, and is gone when the app closes. Each request has its own
//! list, found by its key: the path of its file, or the tab's placeholder while it's untitled. Secrets are masked in
//! what's shown, but the real values are kept alongside so that an entry can be revealed when
//! asked for. They're no more exposed than they are in the running app.

use std::{collections::VecDeque, sync::Mutex};

use serde::Serialize;
use ts_rs::TS;

use crate::{http::HttpResponse, model::HttpRequest};

/// The most entries kept for one request.
const MAX_PER_REQUEST: usize = 50;
/// The most entries kept in all.
const MAX_ENTRIES: usize = 5000;
/// The most memory the entries' requests and responses may take up, roughly.
const MAX_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export, export_to = "../../../src/lib/bindings/")]
#[serde(rename_all = "camelCase")]
pub struct HistoryEntry {
    #[ts(type = "number")]
    pub id: u64,
    /// Milliseconds since 1970.
    #[ts(type = "number")]
    pub at: u64,
    pub environment: Option<String>,
    /// The request as it was sent. Secrets are masked unless the entry was revealed.
    pub request: HttpRequest,
    pub response: Option<HttpResponse>,
    /// Why there's no response.
    pub error: Option<String>,
    /// Run by another request's script rather than sent directly.
    pub nested: bool,
}

/// What the list needs, without the bodies.
#[derive(Debug, Clone, Serialize, TS)]
#[ts(export, export_to = "../../../src/lib/bindings/")]
#[serde(rename_all = "camelCase")]
pub struct HistorySummary {
    #[ts(type = "number")]
    pub id: u64,
    #[ts(type = "number")]
    pub at: u64,
    pub method: String,
    pub url: String,
    pub status: Option<u16>,
    pub duration_ms: Option<u32>,
    pub failed: bool,
    pub nested: bool,
}

/// What's recorded for one request.
pub struct Record {
    pub at: u64,
    pub environment: Option<String>,
    /// Whose history this belongs to.
    pub key: String,
    /// The request as written, before scripts or variables, for opening it again.
    pub source: HttpRequest,
    /// The request as sent, with real values.
    pub sent: HttpRequest,
    /// The same, with secrets masked.
    pub masked: HttpRequest,
    pub response: Result<HttpResponse, String>,
    pub nested: bool,
}

struct Stored {
    key: String,
    entry: HistoryEntry,
    revealed: HttpRequest,
    source: HttpRequest,
    bytes: usize,
}

#[derive(Default)]
struct Inner {
    entries: VecDeque<Stored>,
    next_id: u64,
    bytes: usize,
}

#[derive(Default)]
pub struct History {
    inner: Mutex<Inner>,
}

fn size_of(request: &HttpRequest) -> usize {
    let params = |p: &[crate::model::Param]| -> usize {
        p.iter().map(|p| p.name.len() + p.value.len()).sum()
    };
    request.url.len()
        + params(&request.query)
        + params(&request.headers)
        + request
            .body
            .as_ref()
            .map_or(0, |b| b.content.len() + params(&b.fields))
}

impl History {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record(&self, record: Record) -> u64 {
        let (response, error) = match record.response {
            Ok(r) => (Some(r), None),
            Err(e) => (None, Some(e)),
        };
        let bytes = size_of(&record.sent)
            + size_of(&record.masked)
            + size_of(&record.source)
            + response.as_ref().map_or(0, |r| {
                r.body.len()
                    + r.headers
                        .iter()
                        .map(|(k, v)| k.len() + v.len())
                        .sum::<usize>()
            })
            + 512;
        let mut inner = self.inner.lock().unwrap();
        let id = inner.next_id;
        inner.next_id += 1;
        inner.bytes += bytes;
        inner.entries.push_back(Stored {
            key: record.key.clone(),
            entry: HistoryEntry {
                id,
                at: record.at,
                environment: record.environment,
                request: record.masked,
                response,
                error,
                nested: record.nested,
            },
            revealed: record.sent,
            source: record.source,
            bytes,
        });
        // This request's oldest entries go first, then the oldest of all.
        while inner.entries.iter().filter(|s| s.key == record.key).count() > MAX_PER_REQUEST {
            if let Some(i) = inner.entries.iter().position(|s| s.key == record.key) {
                let old = inner.entries.remove(i).unwrap();
                inner.bytes -= old.bytes;
            }
        }
        while inner.entries.len() > MAX_ENTRIES
            || (inner.bytes > MAX_BYTES && inner.entries.len() > 1)
        {
            if let Some(old) = inner.entries.pop_front() {
                inner.bytes -= old.bytes;
            }
        }
        id
    }

    /// One request's entries, newest first.
    pub fn list(&self, key: &str) -> Vec<HistorySummary> {
        self.inner
            .lock()
            .unwrap()
            .entries
            .iter()
            .rev()
            .filter(|s| s.key == key)
            .map(|s| HistorySummary {
                id: s.entry.id,
                at: s.entry.at,
                method: s.entry.request.method.clone(),
                url: s.entry.request.url.clone(),
                status: s.entry.response.as_ref().map(|r| r.status),
                duration_ms: s.entry.response.as_ref().map(|r| r.duration_ms),
                failed: s.entry.error.is_some(),
                nested: s.entry.nested,
            })
            .collect()
    }

    /// One entry. With `reveal`, its request has the real values instead of masks.
    pub fn get(&self, id: u64, reveal: bool) -> Option<HistoryEntry> {
        let inner = self.inner.lock().unwrap();
        let stored = inner.entries.iter().find(|s| s.entry.id == id)?;
        let mut entry = stored.entry.clone();
        if reveal {
            entry.request = stored.revealed.clone();
        }
        Some(entry)
    }

    /// The request as it was written, to open it again.
    pub fn source(&self, id: u64) -> Option<HttpRequest> {
        let inner = self.inner.lock().unwrap();
        inner
            .entries
            .iter()
            .find(|s| s.entry.id == id)
            .map(|s| s.source.clone())
    }

    pub fn remove(&self, id: u64) {
        let mut inner = self.inner.lock().unwrap();
        if let Some(i) = inner.entries.iter().position(|s| s.entry.id == id)
            && let Some(old) = inner.entries.remove(i)
        {
            inner.bytes -= old.bytes;
        }
    }

    /// Forgets one request's history.
    pub fn clear(&self, key: &str) {
        let mut inner = self.inner.lock().unwrap();
        let mut freed = 0;
        inner.entries.retain(|s| {
            let keep = s.key != key;
            if !keep {
                freed += s.bytes;
            }
            keep
        });
        inner.bytes -= freed;
    }

    /// Hands a request's history to a new key, for when it's saved or renamed.
    pub fn rename(&self, from: &str, to: &str) {
        if from == to {
            return;
        }
        let mut inner = self.inner.lock().unwrap();
        for s in inner.entries.iter_mut().filter(|s| s.key == from) {
            s.key = to.to_string();
        }
    }

    pub fn len(&self) -> usize {
        self.inner.lock().unwrap().entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(url: &str) -> HttpRequest {
        HttpRequest {
            method: "GET".into(),
            url: url.into(),
            ..HttpRequest::default()
        }
    }

    fn response(status: u16, body: &str) -> HttpResponse {
        HttpResponse {
            status,
            status_text: String::new(),
            headers: vec![],
            duration_ms: 12,
            size: body.len() as u32,
            body: body.into(),
            truncated: false,
            binary: false,
        }
    }

    fn record(url: &str) -> Record {
        Record {
            at: 1,
            environment: None,
            key: "a".into(),
            source: request(&format!("{url}/source")),
            sent: request(&format!("{url}/real")),
            masked: request(&format!("{url}/masked")),
            response: Ok(response(200, "ok")),
            nested: false,
        }
    }

    #[test]
    fn entries_are_listed_newest_first() {
        let h = History::new();
        h.record(record("http://a"));
        h.record(record("http://b"));
        let urls: Vec<_> = h.list("a").into_iter().map(|e| e.url).collect();
        assert_eq!(urls, ["http://b/masked", "http://a/masked"]);
    }

    #[test]
    fn an_entry_shows_masked_values_unless_revealed() {
        let h = History::new();
        let id = h.record(record("http://a"));
        assert_eq!(h.get(id, false).unwrap().request.url, "http://a/masked");
        assert_eq!(h.get(id, true).unwrap().request.url, "http://a/real");
        assert_eq!(h.source(id).unwrap().url, "http://a/source");
        assert!(h.get(999, false).is_none());
    }

    #[test]
    fn the_list_never_holds_real_values() {
        let h = History::new();
        h.record(record("http://a"));
        let text = format!("{:?}", h.list("a"));
        assert!(!text.contains("real"), "{text}");
    }

    #[test]
    fn a_failure_is_recorded_without_a_response() {
        let h = History::new();
        let id = h.record(Record {
            response: Err("connection refused".into()),
            ..record("http://a")
        });
        let entry = h.get(id, false).unwrap();
        assert!(entry.response.is_none());
        assert_eq!(entry.error.as_deref(), Some("connection refused"));
        assert!(h.list("a")[0].failed);
    }

    #[test]
    fn the_oldest_entries_go_first_when_there_are_too_many() {
        let h = History::new();
        for i in 0..MAX_PER_REQUEST + 5 {
            h.record(record(&format!("http://{i}")));
        }
        assert_eq!(h.len(), MAX_PER_REQUEST);
        let list = h.list("a");
        assert_eq!(list.last().unwrap().id, 5);
        assert_eq!(list[0].id, MAX_PER_REQUEST as u64 + 4);
    }

    #[test]
    fn big_responses_push_out_old_entries_but_never_the_newest() {
        let h = History::new();
        let big = "x".repeat(20 * 1024 * 1024);
        for i in 0..5 {
            h.record(Record {
                response: Ok(response(200, &big)),
                ..record(&format!("http://{i}"))
            });
        }
        assert!(h.len() <= 3, "{} entries kept", h.len());
        assert!(!h.is_empty());
        assert_eq!(h.list("a")[0].id, 4);
        h.record(Record {
            response: Ok(response(200, &"y".repeat(100 * 1024 * 1024))),
            ..record("http://huge")
        });
        assert_eq!(h.len(), 1, "a single huge entry is still kept");
    }

    #[test]
    fn entries_can_be_removed_and_cleared() {
        let h = History::new();
        let a = h.record(record("http://a"));
        h.record(record("http://b"));
        h.remove(a);
        assert_eq!(h.len(), 1);
        h.remove(a);
        assert_eq!(h.len(), 1);
        h.clear("a");
        assert!(h.is_empty());
        // Ids aren't reused, so a stale click can't open a different entry.
        assert!(h.record(record("http://c")) > a);
    }

    fn record_for(key: &str, url: &str) -> Record {
        Record {
            key: key.into(),
            ..record(url)
        }
    }

    #[test]
    fn each_request_has_its_own_list() {
        let h = History::new();
        h.record(record_for("a", "http://1"));
        h.record(record_for("b", "http://2"));
        h.record(record_for("a", "http://3"));
        assert_eq!(h.list("a").len(), 2);
        assert_eq!(h.list("b").len(), 1);
        assert!(h.list("c").is_empty());
    }

    #[test]
    fn one_busy_request_does_not_push_out_another() {
        let h = History::new();
        h.record(record_for("quiet", "http://q"));
        for i in 0..MAX_PER_REQUEST * 2 {
            h.record(record_for("busy", &format!("http://{i}")));
        }
        assert_eq!(h.list("busy").len(), MAX_PER_REQUEST);
        assert_eq!(h.list("quiet").len(), 1);
    }

    #[test]
    fn clearing_one_request_leaves_the_others() {
        let h = History::new();
        h.record(record_for("a", "http://1"));
        h.record(record_for("b", "http://2"));
        h.clear("a");
        assert!(h.list("a").is_empty());
        assert_eq!(h.list("b").len(), 1);
    }

    #[test]
    fn history_follows_a_request_when_it_is_renamed_or_saved() {
        let h = History::new();
        let id = h.record(record_for("untitled:1", "http://1"));
        h.rename("untitled:1", "login.http.yaml");
        assert!(h.list("untitled:1").is_empty());
        assert_eq!(h.list("login.http.yaml")[0].id, id);
    }
}
