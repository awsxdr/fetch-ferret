//! Runs the real `ferret` program against a small local server.

use std::{fs, path::Path, process::Output};

use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    process::Command,
};

/// Answers `/ok`, `/status/<code>`, `/login`, `/who` (which says what `X-Key` it was sent) and
/// `/use` (which wants the token `/login` gave).
async fn server() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            tokio::spawn(async move {
                let mut buf = vec![0u8; 8192];
                let n = socket.read(&mut buf).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]).to_string();
                let path = head.split(' ').nth(1).unwrap_or("/").to_string();
                let header = |name: &str| {
                    head.lines()
                        .find_map(|l| {
                            l.to_lowercase()
                                .strip_prefix(&format!("{name}: "))
                                .map(String::from)
                        })
                        .unwrap_or_default()
                };
                let (status, body) = match path.as_str() {
                    "/ok" => (200, r#"{"ok":true}"#.to_string()),
                    "/login" => (200, r#"{"token":"tok-1"}"#.to_string()),
                    "/who" => (200, format!(r#"{{"key":"{}"}}"#, header("x-key"))),
                    "/use" if header("x-token") == "tok-1" => (200, "{}".to_string()),
                    "/use" => (401, "{}".to_string()),
                    p if p.starts_with("/status/") => (p[8..].parse().unwrap_or(500), "{}".into()),
                    _ => (404, "{}".into()),
                };
                let reply = format!(
                    "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(reply.as_bytes()).await;
            });
        }
    });
    port
}

fn put(root: &Path, file: &str, text: &str) {
    let path = root.join(file);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn project(port: u16) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    put(
        root,
        "project.yaml",
        &format!(
            "format: 1\nname: Shop\nvars:\n  baseUrl: \"http://127.0.0.1:{port}\"\n  key:\n    secret: true\n    env: FF_CLI_KEY\n"
        ),
    );
    put(root, "environments/staging.yaml", "");
    put(
        root,
        "requests/ok.http.yaml",
        "url: \"{{baseUrl}}/ok\"\nscripts:\n  tests: |\n    test(\"is ok\", () => expect(res.status).toBe(200));\n",
    );
    put(
        root,
        "requests/bad.http.yaml",
        "url: \"{{baseUrl}}/ok\"\nscripts:\n  tests: |\n    test(\"wants the impossible\", () => expect(res.status).toBe(500));\n",
    );
    put(
        root,
        "requests/missing.http.yaml",
        "url: \"{{baseUrl}}/status/404\"\n",
    );
    put(
        root,
        "requests/who.http.yaml",
        "url: \"{{baseUrl}}/who\"\nheaders:\n  X-Key: \"{{key}}\"\n",
    );
    put(
        root,
        "requests/login.http.yaml",
        "method: POST\nurl: \"{{baseUrl}}/login\"\nscripts:\n  post: |\n    vars.set(\"token\", res.json().token);\n",
    );
    put(
        root,
        "requests/use.http.yaml",
        "url: \"{{baseUrl}}/use\"\nheaders:\n  X-Token: \"{{token}}\"\nscripts:\n  tests: |\n    test(\"is signed in\", () => expect(res.status).toBe(200));\n",
    );
    put(
        root,
        "collections/Good.yaml",
        "stages:\n  - run: login\n  - run: use\n  - run: ok\n",
    );
    put(
        root,
        "collections/Broken.yaml",
        "stages:\n  - run: ok\n  - run: bad\n  - run: ok\n",
    );
    put(
        root,
        "collections/Errors.yaml",
        "stages:\n  - run: missing\n  - run: ok\n",
    );
    dir
}

async fn ferret(dir: &Path, args: &[&str]) -> Output {
    ferret_env(dir, args, &[]).await
}

async fn ferret_env(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_ferret"));
    command
        .args(args)
        .current_dir(dir)
        .env_remove("FETCHFERRET_PROJECT")
        .env_remove("FETCHFERRET_ENV")
        .env_remove("FF_CLI_KEY");
    for (k, v) in env {
        command.env(k, v);
    }
    command.output().await.unwrap()
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn code(o: &Output) -> i32 {
    o.status.code().unwrap()
}

#[tokio::test]
async fn a_passing_collection_exits_zero_and_says_what_ran() {
    let p = project(server().await);
    let o = ferret(p.path(), &["run", "Good"]).await;
    assert_eq!(code(&o), 0, "{}{}", out(&o), err(&o));
    let text = out(&o);
    assert!(text.starts_with("Good\n"), "{text}");
    assert!(text.contains("PASS  1. login  200"), "{text}");
    assert!(text.contains("PASS  3. ok  200"), "{text}");
    assert!(text.contains("Passed: 3 passed. 2 tests passed."), "{text}");
}

#[tokio::test]
async fn variables_a_request_sets_reach_the_next_one() {
    let p = project(server().await);
    let o = ferret(p.path(), &["run", "Good", "-v"]).await;
    assert_eq!(code(&o), 0, "{}", out(&o));
    assert!(out(&o).contains("ok is signed in"), "{}", out(&o));
}

#[tokio::test]
async fn a_failing_test_exits_one_and_stops_by_default() {
    let p = project(server().await);
    let o = ferret(p.path(), &["run", "Broken"]).await;
    assert_eq!(code(&o), 1);
    let text = out(&o);
    assert!(text.contains("FAIL  2. bad"), "{text}");
    assert!(text.contains("x wants the impossible"), "{text}");
    assert!(text.contains("----  3. ok"), "{text}");
    assert!(
        text.contains("Failed: 1 passed, 1 failed, 1 not run"),
        "{text}"
    );
}

#[tokio::test]
async fn stopping_can_be_turned_off_on_the_command_line() {
    let p = project(server().await);
    let o = ferret(p.path(), &["run", "Broken", "--stop-on-failure=false"]).await;
    assert_eq!(code(&o), 1);
    assert!(out(&o).contains("PASS  3. ok"), "{}", out(&o));
}

#[tokio::test]
async fn an_error_status_only_fails_a_request_when_asked() {
    let p = project(server().await);
    let o = ferret(p.path(), &["run", "Errors"]).await;
    assert_eq!(code(&o), 0, "{}", out(&o));
    let o = ferret(p.path(), &["run", "Errors", "--fail-on-http-error"]).await;
    assert_eq!(code(&o), 1);
    assert!(out(&o).contains("the response was 404"), "{}", out(&o));
}

#[tokio::test]
async fn it_says_why_it_couldnt_start_and_exits_two() {
    let p = project(server().await);
    let nowhere = tempfile::tempdir().unwrap();
    let o = ferret(nowhere.path(), &["run", "Good"]).await;
    assert_eq!(code(&o), 2);
    assert!(err(&o).contains("no project.yaml"), "{}", err(&o));

    let o = ferret(p.path(), &["run", "Nope"]).await;
    assert_eq!(code(&o), 2);
    assert!(err(&o).starts_with("ferret: "), "{}", err(&o));

    let o = ferret(p.path(), &["run", "Good", "--env", "prod"]).await;
    assert_eq!(code(&o), 2);
    assert!(
        err(&o).contains("no environment called prod"),
        "{}",
        err(&o)
    );
    assert!(err(&o).contains("staging"), "{}", err(&o));

    let o = ferret(p.path(), &["run", "Good", "--delay", "soon"]).await;
    assert_eq!(code(&o), 2, "{}", out(&o));
    let o = ferret(p.path(), &["run", "Good", "--var", "oops"]).await;
    assert_eq!(code(&o), 2);
    assert!(err(&o).contains("NAME=VALUE"), "{}", err(&o));
}

#[tokio::test]
async fn it_finds_the_project_from_a_folder_inside_it_or_by_name() {
    let p = project(server().await);
    let inside = p.path().join("requests");
    let o = ferret(&inside, &["run", "collections/Good.yaml"]).await;
    assert_eq!(code(&o), 0, "{}{}", out(&o), err(&o));
    let elsewhere = tempfile::tempdir().unwrap();
    let dir = p.path().to_str().unwrap();
    let o = ferret(elsewhere.path(), &["run", "Good", "--project", dir]).await;
    assert_eq!(code(&o), 0, "{}{}", out(&o), err(&o));
    let o = ferret_env(
        elsewhere.path(),
        &["run", "Good"],
        &[("FETCHFERRET_PROJECT", dir)],
    )
    .await;
    assert_eq!(code(&o), 0, "{}{}", out(&o), err(&o));
}

#[tokio::test]
async fn a_secret_comes_from_the_environment_and_stays_out_of_the_reports() {
    let p = project(server().await);
    let report = p.path().join("out/report.json");
    let args = ["send", "who", "--json", report.to_str().unwrap()];
    let o = ferret_env(p.path(), &args, &[("FF_CLI_KEY", "s3cret-value")]).await;
    assert_eq!(code(&o), 0, "{}{}", out(&o), err(&o));
    assert!(
        out(&o).contains(r#""key":"s3cret-value""#),
        "the server saw it: {}",
        out(&o)
    );
    let json = fs::read_to_string(&report).unwrap();
    assert!(!json.contains("s3cret-value"), "{json}");
}

#[tokio::test]
async fn a_missing_secret_is_an_error_not_an_empty_value() {
    let p = project(server().await);
    let o = ferret(p.path(), &["send", "who"]).await;
    assert_eq!(code(&o), 1);
    assert!(err(&o).contains("key"), "{}", err(&o));
}

#[tokio::test]
async fn var_overrides_what_the_project_says() {
    let p = project(server().await);
    let o = ferret(
        p.path(),
        &["run", "Good", "--var", "baseUrl=http://127.0.0.1:1"],
    )
    .await;
    assert_eq!(code(&o), 1);
    assert!(out(&o).contains("ERROR"), "{}", out(&o));
}

#[tokio::test]
async fn it_writes_junit_and_json_reports() {
    let p = project(server().await);
    let junit = p.path().join("reports/junit.xml");
    let json = p.path().join("reports/run.json");
    let o = ferret(
        p.path(),
        &[
            "run",
            "Broken",
            "--junit",
            junit.to_str().unwrap(),
            "--json",
            json.to_str().unwrap(),
        ],
    )
    .await;
    assert_eq!(code(&o), 1);
    let xml = fs::read_to_string(&junit).unwrap();
    assert!(
        xml.contains("<testsuites name=\"Broken\" tests=\"3\" failures=\"1\""),
        "{xml}"
    );
    assert!(xml.contains("<failure"), "{xml}");
    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&json).unwrap()).unwrap();
    assert_eq!(value["ok"], false);
    assert_eq!(value["collection"], "Broken");
    assert_eq!(value["summary"]["failed"], 1);
    assert_eq!(value["results"][2]["status"], "notRun");
    assert!(value["results"][0].get("response").is_none());

    let full = p.path().join("full.json");
    ferret(
        p.path(),
        &[
            "run",
            "Good",
            "--json",
            full.to_str().unwrap(),
            "--include-responses",
        ],
    )
    .await;
    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&full).unwrap()).unwrap();
    assert_eq!(value["results"][2]["response"]["body"], r#"{"ok":true}"#);
}

#[tokio::test]
async fn send_prints_only_the_response_on_stdout() {
    let p = project(server().await);
    let o = ferret(p.path(), &["send", "ok"]).await;
    assert_eq!(code(&o), 0);
    assert_eq!(out(&o), "{\"ok\":true}\n");
    assert!(err(&o).contains("PASS"), "{}", err(&o));

    let o = ferret(p.path(), &["send", "requests/ok.http.yaml", "-i"]).await;
    assert!(out(&o).starts_with("200 OK\n"), "{}", out(&o));
    assert!(
        out(&o).contains("content-type: application/json"),
        "{}",
        out(&o)
    );
    assert!(out(&o).ends_with("\n\n{\"ok\":true}\n"), "{}", out(&o));
}

#[tokio::test]
async fn send_exits_one_when_a_test_fails() {
    let p = project(server().await);
    let o = ferret(p.path(), &["send", "bad"]).await;
    assert_eq!(code(&o), 1);
    assert!(err(&o).contains("x wants the impossible"), "{}", err(&o));
}
