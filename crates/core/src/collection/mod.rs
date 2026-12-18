//! Collections: an ordered list of requests that are run one after another.
//!
//! A collection is a file in the project's `collections/` folder. It lists requests that
//! already exist, in the order they should run. A request can be in it more than once, and a
//! project can have as many collections as it likes. What a script sets during a run is kept
//! to that run, so one collection can't leave anything behind for another.

pub mod report;
mod run;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{
    model::{Document, RequestKind, boolean, text},
    vars::Values,
    yaml::Value,
};

/// The variables a run starts with: what's been typed in this session is still there, and what
/// scripts have set isn't. Nothing the run sets is given back.
pub fn fresh_values(session: &Values) -> Values {
    let mut values = session.clone();
    values.script.clear();
    values
}

/// A request's path as a collection lists it: without `.http.yaml`.
pub fn display_path(path: &str) -> &str {
    path.strip_suffix(RequestKind::Http.suffix())
        .unwrap_or(path)
}

pub use run::{
    Progress, ProgressEvent, RunOptions, RunOutcome, RunSummary, StageResult, StageStatus, run,
};

/// One request in a collection.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../../src/lib/bindings/")]
#[serde(rename_all = "camelCase")]
pub struct Stage {
    /// The request's path inside `requests/`. A request that isn't HTTP keeps its suffix, such
    /// as `orders/live.ws.yaml`, and an HTTP one doesn't, as with `run()` in a script.
    pub run: String,
}

impl Stage {
    /// The path of the request's file inside `requests/`.
    pub fn path(&self) -> String {
        let run = self.run.trim().trim_start_matches('/');
        if RequestKind::of_path(run).is_some() {
            run.to_string()
        } else {
            format!("{run}{}", RequestKind::Http.suffix())
        }
    }

    /// A stage for the request at `path`, written the short way where there is one.
    pub fn for_path(path: &str) -> Self {
        Self {
            run: path
                .strip_suffix(RequestKind::Http.suffix())
                .unwrap_or(path)
                .to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../../src/lib/bindings/")]
#[serde(rename_all = "camelCase", default)]
pub struct Collection {
    pub stages: Vec<Stage>,
    /// Stop at the first request that fails. Otherwise the rest still run. On unless the file
    /// says `stopOnFailure: false`.
    pub stop_on_failure: bool,
    /// A 4xx or 5xx response fails a request that has no tests of its own.
    pub fail_on_http_error: bool,
    /// How long to wait between requests, such as `250ms`.
    pub delay: Option<String>,
}

impl Default for Collection {
    fn default() -> Self {
        Self {
            stages: vec![],
            stop_on_failure: true,
            fail_on_http_error: false,
            delay: None,
        }
    }
}

impl Document for Collection {
    fn from_value(v: &Value) -> Result<Self, String> {
        if !matches!(v, Value::Map(_)) {
            return Err("the file should contain a mapping".into());
        }
        let stages = match v.get("stages") {
            None => vec![],
            Some(Value::Seq(items)) => items
                .iter()
                .map(|item| {
                    // `- orders/list` is as good as `- run: orders/list`.
                    let run = match item {
                        Value::Scalar { .. } => text(Some(item), "stages")?,
                        _ => text(item.get("run"), "stages: run")?,
                    };
                    if run.trim().is_empty() {
                        return Err("each stage needs a request to `run`".to_string());
                    }
                    Ok(Stage { run })
                })
                .collect::<Result<_, String>>()?,
            Some(x) if text(Some(x), "stages").is_ok_and(|t| t.is_empty()) => vec![],
            Some(_) => return Err("`stages` should be a list".into()),
        };
        let delay = match text(v.get("delay"), "delay")? {
            d if d.is_empty() => None,
            d => Some(d),
        };
        Ok(Self {
            stages,
            stop_on_failure: boolean(v.get("stopOnFailure"), "stopOnFailure")?.unwrap_or(true),
            fail_on_http_error: boolean(v.get("failOnHttpError"), "failOnHttpError")?
                .unwrap_or(false),
            delay,
        })
    }

    fn to_value(&self) -> Value {
        let mut root = vec![];
        if !self.stop_on_failure {
            root.push(("stopOnFailure".to_string(), Value::plain("false")));
        }
        if self.fail_on_http_error {
            root.push(("failOnHttpError".to_string(), Value::plain("true")));
        }
        if let Some(delay) = &self.delay {
            root.push(("delay".to_string(), Value::str(delay)));
        }
        if !self.stages.is_empty() {
            root.push((
                "stages".to_string(),
                Value::Seq(
                    self.stages
                        .iter()
                        .map(|s| Value::Map(vec![("run".to_string(), Value::str(&s.run))]))
                        .collect(),
                ),
            ));
        }
        Value::Map(root)
    }
}

#[cfg(test)]
mod tests;
