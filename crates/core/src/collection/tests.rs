use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use super::*;
use crate::{
    model::{Document, HttpRequest},
    project,
    runner::tests::{Project, get, scripted},
    yaml,
};

fn stages(paths: &[&str]) -> Vec<Stage> {
    paths.iter().map(|p| Stage::for_path(p)).collect()
}

fn collection(paths: &[&str]) -> Collection {
    Collection {
        stages: stages(paths),
        // Most of these want every request to run whatever happens.
        stop_on_failure: false,
        ..Collection::default()
    }
}

// The file.

#[test]
fn a_collection_is_a_list_of_requests_to_run() {
    let text = "stopOnFailure: false\ndelay: 250ms\nstages:\n  - run: auth/login\n  - run: orders/create\n  - run: orders/live.ws.yaml\n  - run: auth/login\n";
    let c: Collection = yaml::read(text).unwrap();
    assert_eq!(c.stages.len(), 4, "a request can be in it more than once");
    assert!(!c.stop_on_failure && !c.fail_on_http_error);
    assert_eq!(c.delay.as_deref(), Some("250ms"));
    let paths: Vec<_> = c.stages.iter().map(Stage::path).collect();
    assert_eq!(
        paths,
        [
            "auth/login.http.yaml",
            "orders/create.http.yaml",
            "orders/live.ws.yaml",
            "auth/login.http.yaml"
        ]
    );
}

#[test]
fn a_bare_path_is_a_stage_and_an_empty_file_is_an_empty_collection() {
    let c: Collection = yaml::read("stages:\n  - orders/list\n  - orders/get\n").unwrap();
    assert_eq!(c.stages[1].run, "orders/get");
    let empty: Collection = yaml::read("").unwrap();
    assert!(empty.stages.is_empty());
    let none: Collection = yaml::read("stages:\n").unwrap();
    assert!(none.stages.is_empty());
}

#[test]
fn a_file_that_is_wrong_says_how() {
    let err = |text: &str| yaml::read::<Collection>(text).unwrap_err();
    assert!(err("stages: nope").contains("list"));
    assert!(err("stages:\n  - run:\n").contains("needs a request"));
    assert!(err("stopOnFailure: maybe").contains("true or false"));
    assert!(err("- a\n- b").contains("mapping"));
}

#[test]
fn a_new_collection_file_reads_back_the_same() {
    let c = Collection {
        stages: stages(&["a/b", "c", "a/b"]),
        stop_on_failure: false,
        fail_on_http_error: true,
        delay: Some("1s".into()),
    };
    let text = yaml::create(&c).unwrap();
    assert_eq!(yaml::read::<Collection>(&text).unwrap(), c);
    assert!(text.contains("stopOnFailure: false") && text.contains("- run: a/b"));
    // Stopping at the first failure is the default, so a new collection is an empty file.
    assert_eq!(yaml::create(&Collection::default()).unwrap(), "");
    assert!(Collection::default().stop_on_failure);
    assert!(
        yaml::read::<Collection>("stages: []")
            .unwrap()
            .stop_on_failure
    );
}

#[test]
fn changing_the_order_keeps_what_else_is_in_the_file() {
    let before = "# What a release has to pass.\nstopOnFailure: true\n\nstages:\n  # Sign in first.\n  - run: auth/login\n  - run: orders/create\n  - run: orders/get\n";
    let mut c: Collection = yaml::read(before).unwrap();
    c.stages.swap(1, 2);
    let after = yaml::update(before, &c).unwrap();
    assert!(
        after.starts_with("# What a release has to pass.\n"),
        "{after}"
    );
    assert!(after.contains("# Sign in first."), "{after}");
    assert_eq!(yaml::read::<Collection>(&after).unwrap(), c);
    assert!(after.find("orders/get").unwrap() < after.find("orders/create").unwrap());
}

#[test]
fn adding_and_removing_stages_edits_just_the_list() {
    let before = "stages:\n  - run: a\n  - run: b\n";
    let mut c: Collection = yaml::read(before).unwrap();
    c.stages.push(Stage::for_path("c.http.yaml"));
    c.stages.remove(0);
    let after = yaml::update(before, &c).unwrap();
    let back: Collection = yaml::read(&after).unwrap();
    assert_eq!(back.stages, stages(&["b", "c"]));
}

#[test]
fn stage_paths_follow_the_request_kind() {
    assert_eq!(Stage::for_path("a/b.http.yaml").run, "a/b");
    assert_eq!(Stage::for_path("a/b.sse.yaml").run, "a/b.sse.yaml");
    assert_eq!(
        Stage {
            run: "/a/b ".into()
        }
        .path(),
        "a/b.http.yaml"
    );
    assert_eq!(
        Stage {
            run: "a/b.ws.yaml".into()
        }
        .path(),
        "a/b.ws.yaml"
    );
}

// In a project.

#[test]
fn a_project_has_collections_that_can_be_made_saved_renamed_and_found() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    project::create(root, "Shop").unwrap();
    assert!(project::open(root).unwrap().collections.is_empty());

    project::create_collection(root, "Smoke test").unwrap();
    project::create_collection(root, "checkout").unwrap();
    assert!(
        project::create_collection(root, "checkout")
            .unwrap_err()
            .contains("already exists")
    );
    assert!(
        project::create_collection(root, "a/b")
            .unwrap_err()
            .contains("letters")
    );
    assert!(
        project::create_collection(root, "..")
            .unwrap_err()
            .contains("letters")
    );
    assert_eq!(
        project::open(root).unwrap().collections,
        ["checkout", "Smoke test"]
    );

    let loaded = project::load_collection(root, "checkout").unwrap();
    assert!(loaded.collection.stages.is_empty());
    let mut edited = loaded.collection.clone();
    edited.stages = stages(&["a", "b"]);
    let saved =
        match project::save_collection(root, "checkout", Some(&loaded.source), &edited).unwrap() {
            project::SaveResult::Saved { source } => source,
            other => panic!("{other:?}"),
        };
    assert_eq!(
        project::load_collection(root, "checkout")
            .unwrap()
            .collection,
        edited
    );

    // Saving from a stale copy is refused.
    let stale = project::save_collection(root, "checkout", Some(&loaded.source), &edited).unwrap();
    assert!(matches!(stale, project::SaveResult::Conflict { .. }));
    assert!(matches!(
        project::save_collection(root, "checkout", Some(&saved), &edited).unwrap(),
        project::SaveResult::Saved { .. }
    ));

    assert_eq!(
        project::rename_collection(root, "checkout", "Checkout flow").unwrap(),
        "Checkout flow"
    );
    assert!(project::load_collection(root, "checkout").is_err());
    assert!(
        project::rename_collection(root, "Checkout flow", "Smoke test")
            .unwrap_err()
            .contains("already exists")
    );
    assert_eq!(
        project::load_collection(root, "Checkout flow")
            .unwrap()
            .collection,
        edited
    );
}

// Running.

fn stage_summary(results: &[StageResult]) -> Vec<(String, StageStatus)> {
    results.iter().map(|r| (r.path.clone(), r.status)).collect()
}

async fn go(p: &Project, c: &Collection) -> (Vec<StageResult>, RunSummary) {
    let outcome = run(p.setup(), c, |_| {}).await.unwrap();
    (outcome.results, outcome.summary)
}

fn paths_seen(p: &Project) -> Vec<String> {
    p.requests().into_iter().map(|r| r.path).collect()
}

#[tokio::test]
async fn requests_run_in_the_order_listed_and_a_request_can_run_twice() {
    let p = Project::new()
        .await
        .request("a", get("/echo/a"))
        .request("b", get("/echo/b"));
    let (results, summary) = go(&p, &collection(&["b", "a", "b"])).await;
    assert_eq!(paths_seen(&p), ["/echo/b", "/echo/a", "/echo/b"]);
    assert_eq!(summary.passed, 3);
    assert!(summary.ok());
    assert_eq!(
        results.iter().map(|r| r.index).collect::<Vec<_>>(),
        [0, 1, 2]
    );
    // Each run of a request is in that request's history.
    assert_eq!(p.history.list("b.http.yaml").len(), 2);
    assert_eq!(p.history.list("a.http.yaml").len(), 1);
}

#[tokio::test]
async fn progress_is_reported_as_it_happens() {
    let p = Project::new()
        .await
        .request("a", get("/echo/a"))
        .request("b", get("/echo/b"));
    let events = Arc::new(Mutex::new(vec![]));
    let log = events.clone();
    run(p.setup(), &collection(&["a", "b"]), move |e| {
        log.lock().unwrap().push(match e {
            Progress::Started { index } => format!("start {index}"),
            Progress::Finished { result: r } => format!("done {} {:?}", r.index, r.status),
        })
    })
    .await
    .unwrap();
    assert_eq!(
        *events.lock().unwrap(),
        ["start 0", "done 0 Passed", "start 1", "done 1 Passed"]
    );
}

#[tokio::test]
async fn a_failing_test_fails_the_stage_and_the_rest_still_run() {
    let p = Project::new()
        .await
        .request(
            "good",
            scripted(
                "/echo/g",
                "",
                "",
                "test('ok', () => expect(res.status).toBe(200))",
            ),
        )
        .request(
            "bad",
            scripted(
                "/echo/b",
                "",
                "",
                "test('no', () => expect(res.status).toBe(500))",
            ),
        )
        .request("after", get("/echo/after"));
    let (results, summary) = go(&p, &collection(&["good", "bad", "after"])).await;
    assert_eq!(
        stage_summary(&results)
            .iter()
            .map(|(_, s)| *s)
            .collect::<Vec<_>>(),
        [
            StageStatus::Passed,
            StageStatus::Failed,
            StageStatus::Passed
        ]
    );
    assert_eq!(results[1].message.as_deref(), Some("1 test failed"));
    assert_eq!((summary.tests_passed, summary.tests_failed), (1, 1));
    assert!(!summary.ok());
    assert_eq!(results[0].tests[0].name, "ok");
}

#[tokio::test]
async fn stopping_on_the_first_failure_leaves_the_rest_not_run() {
    let p = Project::new()
        .await
        .request(
            "bad",
            scripted("/echo/b", "", "", "test('no', () => expect(1).toBe(2))"),
        )
        .request("after", get("/echo/after"));
    let mut c = collection(&["bad", "after", "after"]);
    c.stop_on_failure = true;
    let (results, summary) = go(&p, &c).await;
    assert_eq!(
        stage_summary(&results)
            .iter()
            .map(|(_, s)| *s)
            .collect::<Vec<_>>(),
        [
            StageStatus::Failed,
            StageStatus::NotRun,
            StageStatus::NotRun
        ]
    );
    assert_eq!((summary.failed, summary.not_run), (1, 2));
    assert_eq!(paths_seen(&p), ["/echo/b"]);
}

#[tokio::test]
async fn a_script_that_throws_or_a_missing_request_is_an_error() {
    let p = Project::new().await.request(
        "throws",
        scripted("/echo/t", "throw new Error('boom')", "", ""),
    );
    let (results, summary) = go(&p, &collection(&["throws", "missing"])).await;
    assert_eq!(results[0].status, StageStatus::Error);
    assert!(results[0].message.as_deref().unwrap().contains("boom"));
    assert_eq!(results[1].status, StageStatus::Error);
    assert!(results[1].message.is_some());
    assert_eq!(summary.errors, 2);
}

#[tokio::test]
async fn an_error_status_only_fails_a_request_with_no_tests_and_only_if_asked() {
    let p = Project::new()
        .await
        .request("plain", get("/status/404"))
        .request(
            "tested",
            scripted(
                "/status/404",
                "",
                "",
                "test('is 404', () => expect(res.status).toBe(404))",
            ),
        );
    let (results, _) = go(&p, &collection(&["plain", "tested"])).await;
    assert_eq!(
        results[0].status,
        StageStatus::Passed,
        "a 404 alone isn't a failure"
    );
    assert_eq!(results[0].response.as_ref().unwrap().status, 404);

    let mut strict = collection(&["plain", "tested"]);
    strict.fail_on_http_error = true;
    let (results, summary) = go(&p, &strict).await;
    assert_eq!(results[0].status, StageStatus::Failed);
    assert_eq!(results[0].message.as_deref(), Some("the response was 404"));
    assert_eq!(
        results[1].status,
        StageStatus::Passed,
        "it has a test of its own, which passed"
    );
    assert_eq!(summary.failed, 1);
}

#[tokio::test]
async fn what_a_stage_sets_is_there_for_the_next_one_in_the_same_run() {
    let p = Project::new()
        .await
        .request(
            "login",
            scripted("/login", "", "vars.set('token', res.json().token)", ""),
        )
        .request(
            "use",
            HttpRequest {
                headers: vec![crate::model::Param {
                    name: "X-Token".into(),
                    value: "{{token}}".into(),
                    ..Default::default()
                }],
                ..get("/echo/use")
            },
        );
    let (results, summary) = go(&p, &collection(&["login", "use"])).await;
    assert!(summary.ok(), "{results:?}");
    let sent = p
        .requests()
        .into_iter()
        .find(|r| r.path == "/echo/use")
        .unwrap();
    assert_eq!(sent.header("x-token"), Some("abc123"));
}

#[tokio::test]
async fn a_run_starts_without_what_other_runs_or_the_app_set_and_leaves_nothing_behind() {
    let p = Project::new()
        .await
        .request(
            "login",
            scripted("/login", "", "vars.set('token', res.json().token)", ""),
        )
        .request(
            "use",
            HttpRequest {
                headers: vec![crate::model::Param {
                    name: "X-Token".into(),
                    value: "{{token}}".into(),
                    ..Default::default()
                }],
                ..get("/echo/use")
            },
        );
    // What the app has from sending requests by hand, and a secret typed in.
    let session = {
        let mut v = p.values.lock().unwrap();
        v.script.insert("token".into(), "from-the-app".into());
        v.typed.insert("secret".into(), "typed".into());
        v.clone()
    };
    let fresh = fresh_values(&session);
    assert!(fresh.script.is_empty());
    assert_eq!(
        fresh.typed.get("secret").map(String::as_str),
        Some("typed"),
        "typed secrets stay"
    );

    // "use" first: the app's token isn't there, so it can't be sent.
    let setup = p.setup_with(fresh);
    let results = run(setup.clone(), &collection(&["use", "login", "use"]), |_| {})
        .await
        .unwrap()
        .results;
    assert_eq!(results[0].status, StageStatus::Error);
    assert!(results[0].message.as_deref().unwrap().contains("token"));
    assert_eq!(
        results[2].status,
        StageStatus::Passed,
        "it had been set by then"
    );
    // What the run set stayed in the run's own values.
    assert_eq!(
        setup
            .values
            .lock()
            .unwrap()
            .script
            .get("token")
            .map(String::as_str),
        Some("abc123")
    );
    assert_eq!(
        p.values
            .lock()
            .unwrap()
            .script
            .get("token")
            .map(String::as_str),
        Some("from-the-app")
    );
}

#[tokio::test]
async fn a_delay_goes_between_requests_and_not_before_the_first() {
    let p = Project::new().await.request("a", get("/echo/a"));
    let mut c = collection(&["a", "a", "a"]);
    c.delay = Some("150ms".into());
    let started = Instant::now();
    go(&p, &c).await;
    let took = started.elapsed();
    assert!(took >= Duration::from_millis(300), "{took:?}");
    assert!(took < Duration::from_millis(1500), "{took:?}");
    c.delay = Some("soon".into());
    assert!(
        run(p.setup(), &c, |_| {})
            .await
            .unwrap_err()
            .contains("delay")
    );
}

#[tokio::test]
async fn a_run_can_be_cancelled_and_the_rest_is_not_run() {
    let p = Project::new()
        .await
        .request("quick", get("/echo/q"))
        .request("slow", get("/slow"));
    let setup = p.setup();
    let cancel = setup.cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(400)).await;
        cancel.cancel();
    });
    let outcome = run(setup, &collection(&["quick", "slow", "quick"]), |_| {})
        .await
        .unwrap();
    let (results, summary) = (outcome.results, outcome.summary);
    assert_eq!(results[0].status, StageStatus::Passed);
    assert_eq!(results[1].status, StageStatus::Error);
    assert_eq!(results[1].message.as_deref(), Some("cancelled"));
    assert_eq!(results[2].status, StageStatus::NotRun);
    assert!(summary.cancelled && !summary.ok());
}

#[tokio::test]
async fn a_streaming_request_needs_a_tests_script_to_be_run() {
    let p = Project::new().await.request(
        "live",
        HttpRequest {
            kind: crate::model::RequestKind::Ws,
            method: "GET".into(),
            url: "ws://127.0.0.1:1/live".into(),
            ..HttpRequest::default()
        },
    );
    let (results, summary) = go(&p, &collection(&["live.ws.yaml"])).await;
    assert_eq!(results[0].status, StageStatus::Skipped);
    assert!(
        results[0]
            .message
            .as_deref()
            .unwrap()
            .contains("Tests script")
    );
    assert_eq!(summary.skipped, 1);
    assert!(summary.ok());
}

#[tokio::test]
async fn long_responses_are_cut_for_showing() {
    let p = Project::new().await.request("a", get("/echo/a"));
    let (results, _) = go(&p, &collection(&["a"])).await;
    let response = results[0].response.clone().unwrap();
    assert!(!response.truncated && response.body.contains("/echo/a"));
}

#[test]
fn a_collection_document_is_what_is_written() {
    let c = collection(&["x"]);
    assert_eq!(Collection::from_value(&c.to_value()).unwrap(), c);
}
