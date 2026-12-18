//! Running a collection.

use std::{
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

use serde::Serialize;
use ts_rs::TS;

use super::{Collection, Stage};
use crate::{
    http::{HttpResponse, parse_duration},
    model::RequestKind,
    project,
    runner::{self, Setup},
    script::{ConsoleLine, TestResult},
};

/// The most of a response's body that's kept for showing. The full response is in the
/// request's own history.
const MAX_BODY: usize = 256 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[ts(export, export_to = "../../../src/lib/bindings/")]
#[serde(rename_all = "camelCase")]
pub enum StageStatus {
    /// It ran, and nothing about it failed.
    Passed,
    /// It ran, but a test failed, or it got an error status that it didn't expect.
    Failed,
    /// It couldn't run to the end: it couldn't be found or sent, or a script threw.
    Error,
    /// It was left out, with a reason.
    Skipped,
    /// The run stopped before it got there.
    NotRun,
}

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export, export_to = "../../../src/lib/bindings/")]
#[serde(rename_all = "camelCase")]
pub struct StageResult {
    /// Where it is in the collection, from 0.
    pub index: usize,
    /// The request's path inside `requests/`.
    pub path: String,
    pub status: StageStatus,
    pub response: Option<HttpResponse>,
    /// Why it failed or was left out.
    pub message: Option<String>,
    pub tests: Vec<TestResult>,
    pub console: Vec<ConsoleLine>,
    #[ts(type = "number")]
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Default, Serialize, TS)]
#[ts(export, export_to = "../../../src/lib/bindings/")]
#[serde(rename_all = "camelCase")]
pub struct RunSummary {
    pub passed: usize,
    pub failed: usize,
    pub errors: usize,
    pub skipped: usize,
    pub not_run: usize,
    pub tests_passed: usize,
    pub tests_failed: usize,
    #[ts(type = "number")]
    pub duration_ms: u64,
    /// Someone stopped it.
    pub cancelled: bool,
}

impl RunSummary {
    pub fn ok(&self) -> bool {
        self.failed == 0 && self.errors == 0 && !self.cancelled
    }
}

/// How a run is told about itself as it goes.
#[derive(Debug, Clone, Serialize, TS)]
#[ts(export, export_to = "../../../src/lib/bindings/")]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Progress {
    Started { index: usize },
    Finished { result: Box<StageResult> },
}

/// A piece of progress, and whose it is: the id is the tab that started the run.
#[derive(Debug, Clone, Serialize, TS)]
#[ts(export, export_to = "../../../src/lib/bindings/")]
#[serde(rename_all = "camelCase")]
pub struct ProgressEvent {
    pub id: String,
    #[serde(flatten)]
    pub progress: Progress,
}

/// Everything a finished run has to say.
#[derive(Debug, Clone, Serialize, TS)]
#[ts(export, export_to = "../../../src/lib/bindings/")]
#[serde(rename_all = "camelCase")]
pub struct RunOutcome {
    pub results: Vec<StageResult>,
    pub summary: RunSummary,
}

/// What a run needs from the collection's settings, checked before anything is sent.
pub struct RunOptions {
    stop_on_failure: bool,
    fail_on_http_error: bool,
    delay: Duration,
}

impl RunOptions {
    pub fn of(collection: &Collection) -> Result<Self, String> {
        let delay = match &collection.delay {
            Some(d) => parse_duration(d).map_err(|e| format!("delay: {e}"))?,
            None => Duration::ZERO,
        };
        Ok(Self {
            stop_on_failure: collection.stop_on_failure,
            fail_on_http_error: collection.fail_on_http_error,
            delay,
        })
    }
}

fn result(index: usize, path: &str, status: StageStatus, message: Option<String>) -> StageResult {
    StageResult {
        index,
        path: path.to_string(),
        status,
        response: None,
        message,
        tests: vec![],
        console: vec![],
        duration_ms: 0,
    }
}

fn capped(mut response: HttpResponse) -> HttpResponse {
    if response.body.len() > MAX_BODY {
        let mut end = MAX_BODY;
        while !response.body.is_char_boundary(end) {
            end -= 1;
        }
        response.body.truncate(end);
        response.truncated = true;
    }
    response
}

async fn run_stage(
    setup: &Arc<Setup>,
    root: &Path,
    index: usize,
    stage: &Stage,
    options: &RunOptions,
) -> StageResult {
    let path = stage.path();
    let loaded = match project::load(root, &path) {
        Ok(loaded) => loaded,
        Err(e) => return result(index, &path, StageStatus::Error, Some(e)),
    };
    if loaded.conflicted {
        let message = "this request has merge conflicts. Resolve them in git first";
        return result(index, &path, StageStatus::Error, Some(message.into()));
    }
    let request = loaded.request;
    let started = Instant::now();
    let report = match request.kind {
        RequestKind::Http => runner::run(setup.clone(), Some(path.clone()), None, request).await,
        _ if request.scripts.tests.trim().is_empty() => {
            let message = "a streaming request can only be run here if it has a Tests script, which opens the connection itself";
            return result(index, &path, StageStatus::Skipped, Some(message.into()));
        }
        _ => runner::run_stream_test(setup.clone(), Some(path.clone()), request).await,
    };
    let status_code = report.response.as_ref().map(|r| r.status);
    let failed_tests = report.tests.iter().filter(|t| !t.passed).count();
    let (status, message) = if let Some(error) = report.error {
        (StageStatus::Error, Some(error))
    } else if failed_tests > 0 {
        (
            StageStatus::Failed,
            Some(format!(
                "{failed_tests} test{} failed",
                if failed_tests == 1 { "" } else { "s" }
            )),
        )
    } else if options.fail_on_http_error
        && report.tests.is_empty()
        && let Some(code) = status_code.filter(|c| *c >= 400)
    {
        (
            StageStatus::Failed,
            Some(format!("the response was {code}")),
        )
    } else {
        (StageStatus::Passed, None)
    };
    StageResult {
        index,
        path,
        status,
        response: report.response.map(capped),
        message,
        tests: report.tests,
        console: report.console,
        duration_ms: started.elapsed().as_millis() as u64,
    }
}

/// Runs each stage in turn. `setup` holds the variables for the run, which no other run shares.
pub async fn run(
    setup: Arc<Setup>,
    collection: &Collection,
    mut progress: impl FnMut(Progress) + Send,
) -> Result<RunOutcome, String> {
    let options = RunOptions::of(collection)?;
    let started = Instant::now();
    let mut results: Vec<StageResult> = vec![];
    let mut stopped = false;
    for (index, stage) in collection.stages.iter().enumerate() {
        if stopped || setup.cancel.is_cancelled() {
            let r = result(index, &stage.path(), StageStatus::NotRun, None);
            progress(Progress::Finished {
                result: Box::new(r.clone()),
            });
            results.push(r);
            continue;
        }
        if index > 0 && !options.delay.is_zero() {
            tokio::select! {
                _ = tokio::time::sleep(options.delay) => {}
                _ = setup.cancel.cancelled() => {}
            }
            if setup.cancel.is_cancelled() {
                let r = result(index, &stage.path(), StageStatus::NotRun, None);
                progress(Progress::Finished {
                    result: Box::new(r.clone()),
                });
                results.push(r);
                continue;
            }
        }
        progress(Progress::Started { index });
        let r = run_stage(&setup, &setup.root.clone(), index, stage, &options).await;
        if options.stop_on_failure && matches!(r.status, StageStatus::Failed | StageStatus::Error) {
            stopped = true;
        }
        progress(Progress::Finished {
            result: Box::new(r.clone()),
        });
        results.push(r);
    }
    let mut summary = RunSummary {
        duration_ms: started.elapsed().as_millis() as u64,
        cancelled: setup.cancel.is_cancelled(),
        ..RunSummary::default()
    };
    for r in &results {
        match r.status {
            StageStatus::Passed => summary.passed += 1,
            StageStatus::Failed => summary.failed += 1,
            StageStatus::Error => summary.errors += 1,
            StageStatus::Skipped => summary.skipped += 1,
            StageStatus::NotRun => summary.not_run += 1,
        }
        summary.tests_passed += r.tests.iter().filter(|t| t.passed).count();
        summary.tests_failed += r.tests.iter().filter(|t| !t.passed).count();
    }
    Ok(RunOutcome { results, summary })
}
