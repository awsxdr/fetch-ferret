//! Reading and minimally editing request YAML.
//!
//! An existing file is never re-serialised. We locate the field that changed, replace
//! those bytes, and reparse the result to prove it says what we meant before returning it.

mod edit;
mod emit;
mod parse;
#[cfg(test)]
mod tests;

use crate::model::{Document, HttpRequest};

#[derive(Debug, Clone)]
pub enum Value {
    /// `plain` marks text that should be written without quotes, such as `true`.
    Scalar {
        text: String,
        plain: bool,
    },
    Map(Vec<(String, Value)>),
    Seq(Vec<Value>),
}

/// Compares data only: how a scalar is written doesn't matter.
impl PartialEq for Value {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Scalar { text: a, .. }, Self::Scalar { text: b, .. }) => a == b,
            (Self::Map(a), Self::Map(b)) => a == b,
            (Self::Seq(a), Self::Seq(b)) => a == b,
            _ => false,
        }
    }
}

impl Value {
    pub fn str(s: &str) -> Self {
        Self::Scalar {
            text: s.into(),
            plain: false,
        }
    }
    pub fn plain(s: &str) -> Self {
        Self::Scalar {
            text: s.into(),
            plain: true,
        }
    }
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Self::Map(e) => e.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
}

pub fn read<T: Document>(src: &str) -> Result<T, String> {
    T::from_value(&parse::parse(src)?.to_value())
}

fn read_like<T: Document>(src: &str, like: &T) -> Result<T, String> {
    T::from_value_like(&parse::parse(src)?.to_value(), like)
}

/// Returns `src` changed as little as possible so that it describes `new`.
pub fn update<T: Document>(src: &str, new: &T) -> Result<String, String> {
    let old: T = read_like(src, new)?;
    if old == *new {
        return Ok(src.to_string());
    }
    let (old, target) = (old.to_value(), new.to_value());
    let verified = |out: &String| read_like(out, new).is_ok_and(|r| r == *new);
    if let Ok(out) = edit::precise(src, &old, &target)
        && verified(&out)
    {
        return Ok(out);
    }
    if let Ok(out) = edit::coarse(src, &old, &target)
        && verified(&out)
    {
        return Ok(out);
    }
    Err(
        "this change couldn't be saved without risking the rest of the file, so nothing was written"
            .into(),
    )
}

/// The text of a new file describing `doc`.
pub fn create<T: Document>(doc: &T) -> Result<String, String> {
    let Value::Map(entries) = doc.to_value() else {
        unreachable!()
    };
    let out: String = entries
        .iter()
        .map(|(k, v)| emit::entry(k, v, 0, "\n"))
        .collect();
    if read_like(&out, doc)? != *doc {
        return Err("generated file did not read back correctly".into());
    }
    Ok(out)
}

pub fn read_request(src: &str) -> Result<HttpRequest, String> {
    read(src)
}

/// Reads a request file of a known kind.
pub fn read_request_as(src: &str, kind: crate::model::RequestKind) -> Result<HttpRequest, String> {
    read_like(
        src,
        &HttpRequest {
            kind,
            ..HttpRequest::default()
        },
    )
}

pub fn update_request(src: &str, new: &HttpRequest) -> Result<String, String> {
    update(src, new)
}

pub fn new_request(req: &HttpRequest) -> Result<String, String> {
    create(req)
}

/// Whether the text contains the markers git leaves behind in a conflicted file.
pub fn has_conflict_markers(src: &str) -> bool {
    let has = |marker: &str| src.lines().any(|l| l.starts_with(marker));
    has("<<<<<<<") && has(">>>>>>>")
}

/// The `name` from a `project.yaml`, if it has one.
pub fn read_name(src: &str) -> Result<Option<String>, String> {
    Ok(match parse::parse(src)?.to_value().get("name") {
        Some(Value::Scalar { text, .. }) if !text.is_empty() => Some(text.clone()),
        _ => None,
    })
}

pub fn new_project(name: &str) -> String {
    emit::entry("format", &Value::plain("1"), 0, "\n")
        + &emit::entry("name", &Value::str(name), 0, "\n")
}
