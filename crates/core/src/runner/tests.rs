use super::*;
use crate::{
    model::{Param, ScopeConfig, ScopeScripts, Scripts, VarDecl},
    yaml,
};
use std::{fs, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

#[derive(Debug, Clone)]
pub(crate) struct Seen {
    pub(crate) method: String,
    pub(crate) path: String,
    pub(crate) headers: Vec<(String, String)>,
    pub(crate) body: String,
}

impl Seen {
    pub(crate) fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

/// A server that answers `/login`, `/echo/..` and `/slow`, and remembers what it was sent.
async fn server() -> (u16, Arc<Mutex<Vec<Seen>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen: Arc<Mutex<Vec<Seen>>> = Arc::default();
    let log = seen.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let log = log.clone();
            tokio::spawn(async move {
                let mut buf = vec![];
                let mut chunk = [0u8; 4096];
                let head_end = loop {
                    let n = socket.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break i;
                    }
                };
                let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
                let mut lines = head.lines();
                let mut first = lines.next().unwrap().split(' ');
                let (method, path) = (first.next().unwrap(), first.next().unwrap());
                let headers: Vec<(String, String)> = lines
                    .filter_map(|l| l.split_once(": "))
                    .map(|(n, v)| (n.to_string(), v.to_string()))
                    .collect();
                let length = headers
                    .iter()
                    .find(|(n, _)| n.eq_ignore_ascii_case("content-length"))
                    .and_then(|(_, v)| v.parse::<usize>().ok())
                    .unwrap_or(0);
                while buf.len() < head_end + 4 + length {
                    let n = socket.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                }
                let body = String::from_utf8_lossy(&buf[head_end + 4..]).to_string();
                log.lock().unwrap().push(Seen {
                    method: method.into(),
                    path: path.into(),
                    headers,
                    body,
                });
                if path == "/slow" {
                    tokio::time::sleep(Duration::from_secs(30)).await;
                }
                let reply = match path {
                    "/login" => r#"{"token":"abc123"}"#.to_string(),
                    "/token" => {
                        r#"{"access_token":"oauth-token-1","token_type":"Bearer","expires_in":3600}"#
                            .to_string()
                    }
                    "/token-denied" => {
                        r#"{"error":"invalid_client","error_description":"bad credentials"}"#
                            .to_string()
                    }
                    _ => format!(r#"{{"path":"{path}"}}"#),
                };
                // `/status/404` answers with that status.
                let status: u16 = path
                    .strip_prefix("/status/")
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(200);
                let response = format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                    reply.len()
                );
                let _ = socket.write_all(response.as_bytes()).await;
            });
        }
    });
    (port, seen)
}

pub(crate) struct Project {
    pub(crate) dir: tempfile::TempDir,
    pub(crate) seen: Arc<Mutex<Vec<Seen>>>,
    pub(crate) values: Arc<Mutex<Values>>,
    pub(crate) history: Arc<crate::history::History>,
}

impl Project {
    pub(crate) async fn new() -> Self {
        let (port, seen) = server().await;
        let dir = tempfile::tempdir().unwrap();
        let project = Self {
            dir,
            seen,
            values: Arc::default(),
            history: Arc::default(),
        };
        project.scope(
            "project.yaml",
            ScopeConfig {
                vars: vec![
                    VarDecl {
                        name: "base".into(),
                        value: Some(format!("http://127.0.0.1:{port}")),
                        ..VarDecl::default()
                    },
                    VarDecl {
                        name: "greeting".into(),
                        value: Some("hello {{base}}".into()),
                        ..VarDecl::default()
                    },
                ],
                ..ScopeConfig::default()
            },
        )
    }

    fn write(&self, file: &str, text: &str) {
        let full = self.dir.path().join(file);
        fs::create_dir_all(full.parent().unwrap()).unwrap();
        fs::write(full, text).unwrap();
    }

    fn scope(self, file: &str, config: ScopeConfig) -> Self {
        self.write(file, &yaml::create(&config).unwrap());
        self
    }

    fn folder(self, dir: &str, pre: &str, post: &str) -> Self {
        let scripts = ScopeScripts {
            pre: pre.into(),
            post: post.into(),
        };
        let file = match dir {
            "" => "requests/_folder.yaml".to_string(),
            dir => format!("requests/{dir}/_folder.yaml"),
        };
        self.scope(
            &file,
            ScopeConfig {
                scripts,
                ..ScopeConfig::default()
            },
        )
    }

    fn project_scripts(self, pre: &str, post: &str) -> Self {
        let text = fs::read_to_string(self.dir.path().join("project.yaml")).unwrap();
        let mut config: ScopeConfig = yaml::read(&text).unwrap();
        config.scripts = ScopeScripts {
            pre: pre.into(),
            post: post.into(),
        };
        self.scope("project.yaml", config)
    }

    /// Declares a secret variable and gives it a value for this session.
    fn secret(self, name: &str, value: &str) -> Self {
        let text = fs::read_to_string(self.dir.path().join("project.yaml")).unwrap();
        let mut config: ScopeConfig = yaml::read(&text).unwrap();
        config.vars.push(VarDecl {
            name: name.into(),
            secret: true,
            ..VarDecl::default()
        });
        self.values
            .lock()
            .unwrap()
            .typed
            .insert(name.into(), value.into());
        self.scope("project.yaml", config)
    }

    pub(crate) fn request(self, path: &str, request: HttpRequest) -> Self {
        let file = format!("requests/{path}{}", request.kind.suffix());
        self.write(&file, &yaml::new_request(&request).unwrap());
        self
    }

    pub(crate) fn setup(&self) -> Arc<Setup> {
        Setup::new(
            self.dir.path().to_path_buf(),
            None,
            Arc::new(|_| None),
            self.values.clone(),
            Arc::default(),
            Arc::default(),
            self.history.clone(),
        )
    }

    /// A setup with its own variables, as a collection's run has.
    pub(crate) fn setup_with(&self, values: Values) -> Arc<Setup> {
        Setup::new(
            self.dir.path().to_path_buf(),
            None,
            Arc::new(|_| None),
            Arc::new(Mutex::new(values)),
            Arc::default(),
            Arc::default(),
            self.history.clone(),
        )
    }

    async fn send(&self, path: &str) -> RunReport {
        let file = format!("{path}.http.yaml");
        let loaded = project::load(self.dir.path(), &file).unwrap();
        run(self.setup(), Some(file), None, loaded.request).await
    }

    fn var(&self, name: &str) -> Option<String> {
        self.values.lock().unwrap().script.get(name).cloned()
    }

    pub(crate) fn requests(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }
}

pub(crate) fn get(path: &str) -> HttpRequest {
    HttpRequest {
        method: "GET".into(),
        url: format!("{{{{base}}}}{path}"),
        ..HttpRequest::default()
    }
}

pub(crate) fn scripted(path: &str, pre: &str, post: &str, tests: &str) -> HttpRequest {
    HttpRequest {
        scripts: Scripts {
            pre: pre.into(),
            post: post.into(),
            tests: tests.into(),
        },
        ..get(path)
    }
}

fn lines(report: &RunReport) -> Vec<String> {
    report.console.iter().map(|l| l.text.clone()).collect()
}

#[tokio::test]
async fn a_request_without_scripts_is_just_sent() {
    let p = Project::new().await.request("a", get("/echo/a"));
    let report = p.send("a").await;
    assert_eq!(report.error, None);
    assert_eq!(report.response.unwrap().status, 200);
    assert!(report.tests.is_empty() && report.console.is_empty());
}

#[tokio::test]
async fn scripts_run_in_the_documented_order() {
    let log = |what: &str| format!("console.log('{what}')");
    let p = Project::new()
        .await
        .project_scripts(&log("project pre"), &log("project post"))
        .folder("orders", &log("orders pre"), &log("orders post"))
        .folder("orders/admin", &log("admin pre"), &log("admin post"))
        .request(
            "orders/admin/a",
            scripted(
                "/echo/a",
                &log("request pre"),
                &log("request post"),
                &log("request tests"),
            ),
        );
    let report = p.send("orders/admin/a").await;
    assert_eq!(report.error, None);
    assert_eq!(
        lines(&report),
        [
            "project pre",
            "orders pre",
            "admin pre",
            "request pre",
            "request post",
            "admin post",
            "orders post",
            "project post",
            "request tests",
        ]
    );
    let scripts: Vec<_> = report.console.iter().map(|l| l.script.as_str()).collect();
    assert_eq!(scripts[1], "orders folder pre");
    assert_eq!(scripts[2], "orders/admin folder pre");
    assert_eq!(scripts[8], "request tests");
}

#[tokio::test]
async fn a_post_script_saves_a_value_for_later_requests() {
    let p = Project::new()
        .await
        .request(
            "login",
            scripted("/login", "", "vars.set('token', res.json().token)", ""),
        )
        .request(
            "use",
            HttpRequest {
                headers: vec![Param {
                    name: "Authorization".into(),
                    value: "Bearer {{token}}".into(),
                    ..Param::default()
                }],
                ..get("/echo/use")
            },
        );
    assert_eq!(p.send("login").await.error, None);
    assert_eq!(p.var("token").as_deref(), Some("abc123"));
    assert_eq!(p.send("use").await.error, None);
    assert_eq!(
        p.requests()[1].header("authorization"),
        Some("Bearer abc123")
    );
}

#[tokio::test]
async fn a_pre_script_can_change_what_is_sent() {
    let p = Project::new().await.request(
        "a",
        scripted(
            "/echo/a",
            "req.headers['X-Signed'] = crypto.hash('sha1', req.url); req.query.page = 2;
             req.method = 'POST'; req.body = 'hi'",
            "",
            "",
        ),
    );
    assert_eq!(p.send("a").await.error, None);
    let seen = &p.requests()[0];
    assert_eq!(seen.method, "POST");
    assert_eq!(seen.path, "/echo/a?page=2");
    assert_eq!(seen.body, "hi");
    // The script saw the URL as written, before variables were substituted.
    assert_eq!(
        seen.header("x-signed"),
        Some(
            crate::script::crypto::hash("sha1", "{{base}}/echo/a", "hex")
                .unwrap()
                .as_str()
        )
    );
}

#[tokio::test]
async fn a_value_set_by_a_pre_script_is_used_by_the_same_request() {
    let p = Project::new().await.request(
        "a",
        HttpRequest {
            url: "{{base}}/echo/{{id}}".into(),
            ..scripted("", "vars.set('id', '42')", "", "")
        },
    );
    assert_eq!(p.send("a").await.error, None);
    assert_eq!(p.requests()[0].path, "/echo/42");
}

#[tokio::test]
async fn scripts_can_read_declared_variables_with_nested_references() {
    let p = Project::new().await.request(
        "a",
        scripted("/echo/a", "", "vars.set('seen', vars.get('greeting'))", ""),
    );
    assert_eq!(p.send("a").await.error, None);
    assert!(
        p.var("seen")
            .unwrap()
            .starts_with("hello http://127.0.0.1:")
    );
}

#[tokio::test]
async fn tests_see_the_response_and_are_reported() {
    let p = Project::new().await.request(
        "a",
        scripted(
            "/echo/a",
            "",
            "",
            "test('ok', () => expect(res.status).toBe(200));
             test('path', () => expect(res.json().path).toBe('/echo/b'));
             test('request', () => expect(req.url).toContain('/echo/a'));",
        ),
    );
    let report = p.send("a").await;
    let results: Vec<_> = report
        .tests
        .iter()
        .map(|t| (t.name.as_str(), t.passed))
        .collect();
    assert_eq!(results, [("ok", true), ("path", false), ("request", true)]);
    assert_eq!(
        report.tests[1].message,
        r#"Expected "/echo/a" to be "/echo/b""#
    );
    assert_eq!(report.error, None);
}

// Calling other requests.
fn login_request() -> HttpRequest {
    scripted(
        "/login",
        "if (vars.get('token')) skip('Already logged in');",
        "vars.set('token', res.json().token); console.log('logged in')",
        "test('login tests must not run when called', () => {})",
    )
}

const AUTH_PRE: &str = "await run('auth/login');
    req.headers['Authorization'] = 'Bearer ' + vars.get('token');";

#[tokio::test]
async fn a_folder_pre_script_can_log_in_once_and_the_login_is_not_repeated() {
    let p = Project::new()
        .await
        .folder("", AUTH_PRE, "")
        .request("auth/login", login_request())
        .request("orders/list", get("/echo/orders"));
    let first = p.send("orders/list").await;
    assert_eq!(first.error, None, "{first:?}");
    let second = p.send("orders/list").await;
    assert_eq!(second.error, None);
    let seen = p.requests();
    let paths: Vec<_> = seen.iter().map(|s| s.path.as_str()).collect();
    // Logged in for the first request, and not again for the second.
    assert_eq!(paths, ["/login", "/echo/orders", "/echo/orders"]);
    assert_eq!(seen[1].header("authorization"), Some("Bearer abc123"));
    assert_eq!(seen[2].header("authorization"), Some("Bearer abc123"));
}

#[tokio::test]
async fn a_called_request_runs_its_own_post_script_but_not_its_tests() {
    let p = Project::new()
        .await
        .request("auth/login", login_request())
        .request(
            "a",
            scripted(
                "/echo/a",
                "const r = await run('auth/login'); console.log(r.skipped)",
                "",
                "",
            ),
        );
    let report = p.send("a").await;
    assert_eq!(report.error, None);
    assert_eq!(p.var("token").as_deref(), Some("abc123"));
    assert_eq!(lines(&report), ["logged in", "false"]);
    assert!(report.tests.is_empty());
    assert_eq!(report.console[0].script, "auth/login: request post");
}

#[tokio::test]
async fn skip_only_takes_effect_when_the_request_is_called_by_another() {
    let p = Project::new().await.request("auth/login", login_request());
    p.values
        .lock()
        .unwrap()
        .script
        .insert("token".into(), "old".into());
    let report = p.send("auth/login").await;
    assert_eq!(report.error, None);
    // Sent anyway, with a note saying why skip() did nothing.
    assert_eq!(p.requests().len(), 1);
    assert!(
        report
            .console
            .iter()
            .any(|l| l.level == "info" && l.text.contains("sent directly"))
    );
    assert_eq!(report.tests.len(), 1);
}

#[tokio::test]
async fn a_skipped_request_is_not_sent_and_its_post_script_does_not_run() {
    let p = Project::new()
        .await
        .request("auth/login", login_request())
        .request(
            "a",
            scripted(
                "",
                "const r = await run('auth/login'); console.log(r.skipped, r.reason)",
                "",
                "",
            ),
        );
    p.values
        .lock()
        .unwrap()
        .script
        .insert("token".into(), "old".into());
    let report = p.send("a").await;
    assert_eq!(lines(&report), ["true Already logged in"]);
    assert!(p.requests().iter().all(|s| s.path != "/login"));
}

#[tokio::test]
async fn requests_that_call_each_other_stop_going_round() {
    let p = Project::new()
        .await
        .request("a", scripted("/echo/a", "await run('b')", "", ""))
        .request(
            "b",
            scripted(
                "/echo/b",
                "const r = await run('a'); console.log(r.skipped, r.reason)",
                "",
                "",
            ),
        );
    let report = p.send("a").await;
    assert_eq!(report.error, None);
    assert_eq!(lines(&report), ["true it's already running"]);
    assert_eq!(p.requests().len(), 2);
}

#[tokio::test]
async fn a_request_that_calls_itself_is_stopped() {
    let p = Project::new().await.request(
        "a",
        scripted("/echo/a", "console.log((await run('a')).skipped)", "", ""),
    );
    let report = p.send("a").await;
    assert_eq!(lines(&report), ["true"]);
}

#[tokio::test]
async fn running_something_that_does_not_exist_names_it() {
    let p = Project::new().await.request(
        "a",
        scripted("/echo/a", "await run('nope/missing')", "", ""),
    );
    let report = p.send("a").await;
    assert!(
        report
            .error
            .unwrap()
            .contains("there's no request called \"nope/missing\"")
    );
    assert!(p.requests().is_empty());
}

#[tokio::test]
async fn run_cannot_reach_files_outside_requests() {
    let p = Project::new()
        .await
        .request("a", scripted("/echo/a", "await run('../project')", "", ""));
    let report = p.send("a").await;
    assert!(report.error.is_some());
}

#[tokio::test]
async fn a_called_request_that_fails_fails_the_caller_with_its_name() {
    let p = Project::new()
        .await
        .request("broken", scripted("/echo/b", "null.boom", "", ""))
        .request("a", scripted("/echo/a", "await run('broken')", "", ""));
    let report = p.send("a").await;
    let error = report.error.unwrap();
    assert!(
        error.contains("\"broken\" failed") && error.contains("broken: request pre"),
        "{error}"
    );
}

// Failures.
#[tokio::test]
async fn a_failing_pre_script_stops_the_request_and_keeps_the_output() {
    let p = Project::new().await.request(
        "a",
        scripted(
            "/echo/a",
            "console.log('about to fail'); null.boom",
            "console.log('post')",
            "",
        ),
    );
    let report = p.send("a").await;
    assert!(report.error.as_ref().unwrap().contains("request pre:1"));
    assert!(report.response.is_none());
    assert_eq!(lines(&report), ["about to fail"]);
    assert!(p.requests().is_empty());
}

#[tokio::test]
async fn a_failing_post_script_keeps_the_response() {
    let p = Project::new().await.request(
        "a",
        scripted("/echo/a", "", "null.boom", "test('never runs', () => {})"),
    );
    let report = p.send("a").await;
    assert!(report.error.unwrap().contains("request post"));
    assert_eq!(report.response.unwrap().status, 200);
    assert!(report.tests.is_empty());
}

#[tokio::test]
async fn an_unresolved_variable_is_reported_before_sending() {
    let p = Project::new().await.request(
        "a",
        HttpRequest {
            url: "{{base}}/{{nope}}".into(),
            method: "GET".into(),
            ..HttpRequest::default()
        },
    );
    let report = p.send("a").await;
    assert!(report.error.unwrap().contains("unresolved variables: nope"));
}

#[tokio::test]
async fn an_unsaved_request_can_be_run() {
    let p = Project::new().await;
    let request = scripted("/echo/x", "", "console.log(res.status)", "");
    let report = run(p.setup(), None, None, request).await;
    assert_eq!(report.error, None);
    assert_eq!(lines(&report), ["200"]);
}

#[tokio::test]
async fn cancelling_stops_a_request_that_is_waiting_for_the_server() {
    let p = Project::new()
        .await
        .request("a", scripted("/slow", "", "console.log('post')", ""));
    let setup = p.setup();
    let cancel = setup.cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(200)).await;
        cancel.cancel();
    });
    let loaded = project::load(p.dir.path(), "a.http.yaml").unwrap();
    let started = std::time::Instant::now();
    let report = run(setup, Some("a.http.yaml".into()), None, loaded.request).await;
    assert_eq!(report.error.as_deref(), Some("cancelled"));
    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(report.console.is_empty());
}

#[tokio::test]
async fn project_and_folder_scripts_also_run_for_called_requests() {
    let p = Project::new()
        .await
        .project_scripts(
            "console.log('project pre for ' + req.url.split('/').pop())",
            "",
        )
        .request("b", get("/echo/b"))
        .request("a", scripted("/echo/a", "await run('b')", "", ""));
    let report = p.send("a").await;
    assert_eq!(report.error, None);
    assert_eq!(lines(&report), ["project pre for a", "project pre for b"]);
}

// Streaming requests.
use crate::stream::{
    self,
    tests::{sse_server, ws_server},
};

fn ws(port: u16, pre: &str, post: &str, tests: &str) -> HttpRequest {
    HttpRequest {
        kind: RequestKind::Ws,
        method: "GET".into(),
        url: format!("ws://127.0.0.1:{port}/live"),
        scripts: Scripts {
            pre: pre.into(),
            post: post.into(),
            tests: tests.into(),
        },
        ..HttpRequest::default()
    }
}

struct Streaming {
    run: StreamRun,
    setup: Arc<Setup>,
}

async fn start(p: &Project, request: HttpRequest) -> Result<Streaming, Box<RunReport>> {
    let setup = p.setup();
    let kind = request.kind;
    let session = Arc::new(Session::new(kind, tokio::runtime::Handle::current()));
    let path = format!("live{}", kind.suffix());
    let run = start_stream(setup.clone(), session, Some(path), request).await?;
    Ok(Streaming { run, setup })
}

async fn first_message(s: &Session) -> crate::stream::Inbound {
    match s.recv(Duration::from_secs(5)).await {
        stream::Recv::Message(m) => m,
        _ => panic!("no message"),
    }
}

#[tokio::test]
async fn pre_and_post_scripts_wrap_a_connection_opened_by_hand() {
    let (port, heads) = ws_server().await;
    let p = Project::new()
        .await
        .project_scripts("", "console.log('project post')");
    let request = ws(
        port,
        "console.log('pre'); vars.set('room', '7'); req.headers['X-Room'] = vars.get('room')",
        "console.log('post saw ' + res.messages.length + ' messages, status ' + res.status);
         vars.set('last', res.messages[res.messages.length - 1].data)",
        "",
    );
    let streaming = start(&p, request).await.ok().unwrap();
    // The Pre script has run, and its output is available before anything connects.
    let report = streaming.run.report_so_far(None);
    assert_eq!(lines(&report), ["pre"]);

    let handshake = streaming.run.connect().await.unwrap();
    assert_eq!(handshake.status, 101);
    let session = streaming.run.session();
    first_message(session).await;
    session.send("hello".into()).unwrap();
    assert_eq!(first_message(session).await.data, "echo:hello");
    session.disconnect();
    session.closed().await;

    let report = streaming.run.finish().await;
    assert_eq!(report.error, None);
    assert_eq!(
        lines(&report),
        ["post saw 2 messages, status 101", "project post"]
    );
    assert_eq!(p.var("last").as_deref(), Some("echo:hello"));
    assert!(heads.lock().unwrap()[0].contains("x-room: 7"));
}

#[tokio::test]
async fn a_failing_pre_script_stops_a_stream_before_it_connects() {
    let (port, heads) = ws_server().await;
    let p = Project::new().await;
    let request = ws(port, "console.log('before'); null.boom", "", "");
    let report = start(&p, request).await.err().unwrap();
    assert!(report.error.as_ref().unwrap().contains("request pre:1"));
    assert_eq!(lines(&report), ["before"]);
    assert!(heads.lock().unwrap().is_empty());
}

#[tokio::test]
async fn an_unresolved_variable_stops_a_stream_before_it_connects() {
    let p = Project::new().await;
    let mut request = ws(1, "", "", "");
    request.url = "ws://127.0.0.1:1/{{missing}}".into();
    let report = start(&p, request).await.err().unwrap();
    assert!(
        report
            .error
            .unwrap()
            .contains("unresolved variables: missing")
    );
}

#[tokio::test]
async fn post_scripts_do_not_run_for_a_connection_that_never_opened() {
    let p = Project::new().await;
    let request = ws(1, "", "console.log('post')", "");
    let streaming = start(&p, request).await.ok().unwrap();
    assert!(streaming.run.connect().await.is_err());
    let report = streaming.run.finish().await;
    assert!(report.console.is_empty());
}

#[tokio::test]
async fn the_test_script_drives_a_websocket() {
    let (port, _) = ws_server().await;
    let p = Project::new().await;
    let tests = "const handshake = await socket.connect();
        test('upgraded', () => expect(handshake.status).toBe(101));
        const hello = await socket.expect(m => m.type === 'hello');
        test('says hello', () => expect(hello.type).toBe('hello'));
        await socket.send('ping');
        const reply = await socket.expect(m => typeof m === 'string' && m.startsWith('echo:'));
        test('echoes', () => expect(reply).toBe('echo:ping'));
        await socket.close();";
    let streaming = start(&p, ws(port, "", "console.log('post ran')", tests))
        .await
        .ok()
        .unwrap();
    assert_eq!(streaming.run.run_test().await, None);
    assert!(streaming.run.session().is_closed());
    let report = streaming.run.finish().await;
    assert_eq!(report.error, None);
    let results: Vec<_> = report
        .tests
        .iter()
        .map(|t| (t.name.as_str(), t.passed))
        .collect();
    assert_eq!(
        results,
        [("upgraded", true), ("says hello", true), ("echoes", true)]
    );
    // Post runs after the connection closes, in test mode too.
    assert_eq!(lines(&report), ["post ran"]);
}

#[tokio::test]
async fn a_test_that_times_out_fails_with_what_arrived_and_still_closes() {
    let (port, _) = ws_server().await;
    let p = Project::new().await;
    let tests = "await socket.connect();
        await socket.expect(m => m.type === 'never', { timeout: '300ms' });";
    let streaming = start(&p, ws(port, "", "", tests)).await.ok().unwrap();
    let error = streaming.run.run_test().await.unwrap();
    assert!(error.contains("no message matched within 300ms"), "{error}");
    assert!(error.contains("hello"), "{error}");
    assert!(streaming.run.session().is_closed());
}

#[tokio::test]
async fn a_test_script_that_forgets_to_close_does_not_leave_the_connection_open() {
    let (port, _) = ws_server().await;
    let p = Project::new().await;
    let streaming = start(&p, ws(port, "", "", "await socket.connect()"))
        .await
        .ok()
        .unwrap();
    assert_eq!(streaming.run.run_test().await, None);
    assert!(streaming.run.session().is_closed());
}

#[tokio::test]
async fn running_the_test_needs_a_test_script() {
    let (port, _) = ws_server().await;
    let p = Project::new().await;
    let streaming = start(&p, ws(port, "", "", "")).await.ok().unwrap();
    assert!(
        streaming
            .run
            .run_test()
            .await
            .unwrap()
            .contains("no Tests script")
    );
}

#[tokio::test]
async fn a_streaming_test_can_call_http_requests() {
    let (port, _) = ws_server().await;
    let p = Project::new().await.request(
        "login",
        scripted("/login", "", "vars.set('token', res.json().token)", ""),
    );
    let tests = "await socket.connect();
        const login = await run('login');
        test('logged in', () => expect(login.status).toBe(200));
        await socket.send('token ' + vars.get('token'));
        const reply = await socket.expect(m => typeof m === 'string' && m.startsWith('echo:'));
        test('server saw the token', () => expect(reply).toBe('echo:token abc123'));";
    let streaming = start(&p, ws(port, "", "", tests)).await.ok().unwrap();
    assert_eq!(streaming.run.run_test().await, None);
    let report = streaming.run.finish().await;
    assert!(report.tests.iter().all(|t| t.passed), "{report:?}");
    assert_eq!(report.tests.len(), 2);
}

#[tokio::test]
async fn the_test_script_can_wait_for_server_sent_events() {
    let (port, _) = sse_server().await;
    let p = Project::new().await;
    let request = HttpRequest {
        kind: RequestKind::Sse,
        method: "GET".into(),
        url: format!("http://127.0.0.1:{port}/events"),
        scripts: Scripts {
            tests: "await socket.connect();
                const greeting = await socket.expect((data, info) => info.event === 'greeting');
                test('named event', () => expect(greeting).toBe('hi'));
                const json = await socket.expect(m => m.n === 2);
                test('json event', () => expect(json.n).toBe(2));
                let refused;
                try { await socket.send('x') } catch (e) { refused = e.message }
                test('sse cannot send', () => expect(refused).toContain('only WebSocket'));"
                .into(),
            ..Scripts::default()
        },
        ..HttpRequest::default()
    };
    let streaming = start(&p, request).await.ok().unwrap();
    assert_eq!(streaming.run.run_test().await, None);
    let report = streaming.run.finish().await;
    assert!(report.tests.iter().all(|t| t.passed), "{report:?}");
    assert_eq!(report.tests.len(), 3);
}

#[tokio::test]
async fn cancelling_skips_the_post_scripts() {
    let (port, _) = ws_server().await;
    let p = Project::new().await;
    let streaming = start(&p, ws(port, "", "console.log('post')", ""))
        .await
        .ok()
        .unwrap();
    streaming.run.connect().await.unwrap();
    streaming.setup.cancel.cancel();
    streaming.run.session().disconnect();
    streaming.run.session().closed().await;
    assert!(streaming.run.finish().await.console.is_empty());
}

// History.
#[tokio::test]
async fn a_request_that_is_sent_is_recorded_with_secrets_masked() {
    let mut request = get("/echo/a");
    request.headers = vec![Param {
        name: "Authorization".into(),
        value: "Bearer {{key}}".into(),
        ..Param::default()
    }];
    let p = Project::new()
        .await
        .secret("key", "hunter2")
        .request("a", request);
    assert_eq!(p.send("a").await.error, None);

    let list = p.history.list("a.http.yaml");
    assert_eq!(list.len(), 1);
    assert_eq!((list[0].status, list[0].nested), (Some(200), false));
    assert!(list[0].url.ends_with("/echo/a"));

    let shown = p.history.get(list[0].id, false).unwrap();
    assert_eq!(
        shown.request.headers[0].value,
        format!("Bearer {}", crate::vars::MASK)
    );
    assert!(!format!("{shown:?}").contains("hunter2"));
    assert_eq!(shown.response.unwrap().body, r#"{"path":"/echo/a"}"#);
    let revealed = p.history.get(list[0].id, true).unwrap();
    assert_eq!(revealed.request.headers[0].value, "Bearer hunter2");
    // The server really did get the real value.
    assert_eq!(
        p.requests()[0].header("authorization"),
        Some("Bearer hunter2")
    );
}

#[tokio::test]
async fn history_keeps_what_was_written_and_what_was_sent_after_scripts_changed_it() {
    let p = Project::new().await.request(
        "a",
        scripted(
            "/echo/a",
            "req.headers['X-Added'] = 'by-script'; req.query.q = '1'",
            "",
            "",
        ),
    );
    p.send("a").await;
    let id = p.history.list("a.http.yaml")[0].id;
    let sent = p.history.get(id, false).unwrap().request;
    assert!(sent.headers.iter().any(|h| h.name == "X-Added"));
    assert!(sent.query.iter().any(|q| q.name == "q"));
    let source = p.history.source(id).unwrap();
    assert!(source.headers.is_empty() && source.query.is_empty());
    assert!(source.url.starts_with("{{base}}"), "{}", source.url);
}

#[tokio::test]
async fn a_failed_send_is_recorded_but_a_request_that_could_not_be_prepared_is_not() {
    let p = Project::new().await.request(
        "down",
        HttpRequest {
            url: "http://127.0.0.1:1/".into(),
            ..get("")
        },
    );
    p.send("down").await;
    let list = p.history.list("down.http.yaml");
    assert_eq!(list.len(), 1);
    assert!(list[0].failed);
    assert!(p.history.get(list[0].id, false).unwrap().error.is_some());

    let p = Project::new().await.request(
        "unresolved",
        HttpRequest {
            url: "{{base}}/{{nope}}".into(),
            ..get("")
        },
    );
    p.send("unresolved").await;
    assert!(p.history.is_empty());
}

#[tokio::test]
async fn requests_run_by_scripts_are_recorded_too_and_marked() {
    let p = Project::new()
        .await
        .folder("", AUTH_PRE, "")
        .request("auth/login", login_request())
        .request("orders/list", get("/echo/orders"));
    p.send("orders/list").await;
    // Each is filed under its own request, and the login is marked as run by a script.
    let own = p.history.list("orders/list.http.yaml");
    assert_eq!(own.len(), 1);
    assert!(!own[0].nested);
    let login = p.history.list("auth/login.http.yaml");
    assert_eq!(login.len(), 1);
    assert!(login[0].nested);
}

#[tokio::test]
async fn an_unsaved_request_is_filed_under_the_key_it_was_sent_with() {
    let p = Project::new().await;
    let report = run(p.setup(), None, Some("untitled:1".into()), get("/echo/x")).await;
    assert_eq!(report.error, None);
    assert_eq!(p.history.list("untitled:1").len(), 1);
    assert_eq!(p.history.len(), 1);
}

#[tokio::test]
async fn streaming_requests_are_not_recorded() {
    let (port, _) = ws_server().await;
    let p = Project::new().await;
    let streaming = start(&p, ws(port, "", "", "await socket.connect()"))
        .await
        .ok()
        .unwrap();
    streaming.run.run_test().await;
    assert!(p.history.is_empty());
}

// OAuth 2.

fn oauth_request(path: &str, token_path: &str) -> HttpRequest {
    HttpRequest {
        auth: Some(Auth::new(
            "oauth2",
            &[
                ("tokenUrl", &format!("{{{{base}}}}{token_path}")),
                ("clientId", "client-1"),
                ("clientSecret", "{{key}}"),
                ("scope", "read"),
            ],
        )),
        ..get(path)
    }
}

#[tokio::test]
async fn a_request_with_oauth_auth_is_sent_with_the_token_and_the_token_stays_out_of_history() {
    let p = Project::new()
        .await
        .secret("key", "hunter2")
        .request("a", oauth_request("/echo/a", "/token"));
    assert_eq!(p.send("a").await.error, None);

    let seen = p.requests();
    let token_request = seen.iter().find(|r| r.path == "/token").unwrap();
    assert!(
        token_request
            .header("authorization")
            .unwrap()
            .starts_with("Basic ")
    );
    assert!(token_request.body.contains("grant_type=client_credentials"));
    assert!(token_request.body.contains("scope=read"));
    let sent = seen.iter().find(|r| r.path == "/echo/a").unwrap();
    assert_eq!(sent.header("authorization"), Some("Bearer oauth-token-1"));

    let list = p.history.list("a.http.yaml");
    let id = list[0].id;
    for reveal in [false, true] {
        let shown = format!("{:?}", p.history.get(id, reveal).unwrap());
        assert!(!shown.contains("oauth-token-1"), "reveal={reveal}: {shown}");
    }
    let masked = format!("{:?}", p.history.get(id, false).unwrap());
    assert!(!masked.contains("hunter2"), "{masked}");
    assert!(masked.contains(crate::vars::MASK));
    // The token isn't in what a script sees either.
    let source = p.history.source(id).unwrap();
    assert_eq!(source.auth.unwrap().kind, "oauth2");
}

#[tokio::test]
async fn oauth_auth_can_be_inherited_from_the_project() {
    let p = Project::new().await.secret("key", "hunter2");
    let text = fs::read_to_string(p.dir.path().join("project.yaml")).unwrap();
    let mut config: ScopeConfig = yaml::read(&text).unwrap();
    config.auth = oauth_request("", "/token").auth;
    let p = p.scope("project.yaml", config).request("a", get("/echo/a"));
    assert_eq!(p.send("a").await.error, None);
    let sent = p
        .requests()
        .into_iter()
        .find(|r| r.path == "/echo/a")
        .unwrap();
    assert_eq!(sent.header("authorization"), Some("Bearer oauth-token-1"));
}

#[tokio::test]
async fn a_refused_token_stops_the_request_before_it_is_sent() {
    let p = Project::new()
        .await
        .secret("key", "hunter2")
        .request("a", oauth_request("/echo/a", "/token-denied"));
    let report = p.send("a").await;
    let error = report.error.unwrap();
    assert!(
        error.contains("invalid_client") && error.contains("bad credentials"),
        "{error}"
    );
    assert!(!error.contains("hunter2"));
    assert!(report.response.is_none());
    assert!(p.requests().iter().all(|r| r.path != "/echo/a"));
}

#[tokio::test]
async fn incomplete_oauth_settings_say_what_is_missing() {
    let mut request = oauth_request("/echo/a", "/token");
    request.auth = Some(Auth::new("oauth2", &[("clientId", "c")]));
    let p = Project::new().await.request("a", request);
    let error = p.send("a").await.error.unwrap();
    assert!(error.contains("token URL"), "{error}");
}

#[tokio::test]
async fn a_streaming_request_gets_its_token_too() {
    let (port, _) = ws_server().await;
    let p = Project::new().await.secret("key", "hunter2");
    let mut request = ws(port, "", "", "");
    request.auth = oauth_request("", "/token").auth;
    let started = start(&p, request).await;
    // The connection itself is made to a different server, so only the sign-in matters.
    assert!(started.is_ok());
    assert!(p.requests().iter().any(|r| r.path == "/token"));
}
