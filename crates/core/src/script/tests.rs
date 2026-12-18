use super::*;
use std::{collections::HashMap, fs};

/// A host whose variables live in a map, and whose requests are answered by `answer`.
struct Fake {
    vars: Mutex<HashMap<String, String>>,
    console: Mutex<Vec<ConsoleLine>>,
    delay: Duration,
    socket: Mutex<Option<Arc<FakeSocket>>>,
    jar: Arc<crate::cookies::CookieJar>,
}

/// A connection that already has messages waiting, and records what's sent.
#[derive(Default)]
struct FakeSocket {
    inbound: Mutex<std::collections::VecDeque<String>>,
    sent: Mutex<Vec<String>>,
    connects: std::sync::atomic::AtomicUsize,
    closed: AtomicBool,
    /// With nothing left to receive, report the connection closed instead of waiting.
    closes_when_empty: bool,
}

impl FakeSocket {
    fn with(messages: &[(&str, &str)]) -> Arc<Self> {
        let socket = Self::default();
        for (label, data) in messages {
            let json =
                serde_json::json!({"data": data, "label": label, "id": null, "binary": false});
            socket.inbound.lock().unwrap().push_back(json.to_string());
        }
        Arc::new(socket)
    }
}

impl Socket for FakeSocket {
    fn connect(&self) -> Reply<Result<String, String>> {
        self.connects.fetch_add(1, Ordering::SeqCst);
        Box::pin(async {
            Ok(r#"{"status":101,"statusText":"Switching Protocols","headers":[["upgrade","websocket"]],"durationMs":0,"size":0,"body":"","truncated":false,"binary":false}"#.into())
        })
    }
    fn send(&self, text: String) -> Reply<Result<(), String>> {
        self.sent.lock().unwrap().push(text);
        Box::pin(async { Ok(()) })
    }
    fn recv(&self, timeout: Duration) -> Reply<SocketRecv> {
        let next = self.inbound.lock().unwrap().pop_front();
        let closes = self.closes_when_empty;
        Box::pin(async move {
            match next {
                Some(json) => SocketRecv::Message(json),
                None if closes => SocketRecv::Closed,
                None => {
                    tokio::time::sleep(timeout).await;
                    SocketRecv::Timeout
                }
            }
        })
    }
    fn close(&self) -> Reply<()> {
        self.closed.store(true, Ordering::SeqCst);
        Box::pin(async {})
    }
}

impl Host for Fake {
    fn socket(&self) -> Option<Arc<dyn Socket>> {
        self.socket
            .lock()
            .unwrap()
            .clone()
            .map(|s| s as Arc<dyn Socket>)
    }
    fn cookies(&self) -> Option<Arc<crate::cookies::CookieJar>> {
        Some(self.jar.clone())
    }
    fn get(&self, name: &str) -> Result<Option<String>, String> {
        if name == "broken" {
            return Err("unresolved variables: nested".into());
        }
        Ok(self.vars.lock().unwrap().get(name).cloned())
    }
    fn set(&self, name: &str, value: String) {
        self.vars.lock().unwrap().insert(name.into(), value);
    }
    fn unset(&self, name: &str) {
        self.vars.lock().unwrap().remove(name);
    }
    fn console(&self, line: ConsoleLine) {
        self.console.lock().unwrap().push(line);
    }
    fn run(&self, path: String) -> Pin<Box<dyn Future<Output = Result<String, String>> + Send>> {
        let delay = self.delay;
        Box::pin(async move {
            tokio::time::sleep(delay).await;
            match path.as_str() {
                "orders" => Ok(r#"{"skipped":false,"status":201,"statusText":"Created",
                    "headers":[["Content-Type","application/json"]],"durationMs":3,"size":18,
                    "body":"{\"id\":\"ord_981\"}","truncated":false,"binary":false}"#
                    .into()),
                "skipping" => Ok(r#"{"skipped":true,"reason":"Already logged in"}"#.into()),
                other => Err(format!("there's no request called {other}")),
            }
        })
    }
}

struct Fixture {
    dir: tempfile::TempDir,
    host: Arc<Fake>,
    limits: Limits,
    skip: Skip,
    req: Option<String>,
    res: Option<String>,
}

impl Fixture {
    fn new() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
            host: Arc::new(Fake {
                vars: Mutex::default(),
                console: Mutex::default(),
                delay: Duration::ZERO,
                socket: Mutex::default(),
                jar: Arc::default(),
            }),
            // The defaults, so that a slow machine doesn't fail a test that isn't about limits.
            // Tests that are about a limit set a short one.
            limits: Limits::default(),
            skip: Skip::Allowed,
            req: None,
            res: None,
        }
    }
    fn var(self, name: &str, value: &str) -> Self {
        self.host.set(name, value.into());
        self
    }
    fn file(self, path: &str, text: &str) -> Self {
        let full = self.dir.path().join(path);
        fs::create_dir_all(full.parent().unwrap()).unwrap();
        fs::write(full, text).unwrap();
        self
    }
    fn cpu_limit(mut self, ms: u64) -> Self {
        self.limits.cpu = Duration::from_millis(ms);
        self
    }
    fn memory_limit(mut self, megabytes: usize) -> Self {
        self.limits.memory = megabytes << 20;
        self
    }
    fn skip(mut self, skip: Skip) -> Self {
        self.skip = skip;
        self
    }
    fn req(mut self, json: &str) -> Self {
        self.req = Some(json.into());
        self
    }
    fn res(mut self, json: &str) -> Self {
        self.res = Some(json.into());
        self
    }
    fn socket(self, socket: Arc<FakeSocket>) -> Self {
        *self.host.socket.lock().unwrap() = Some(socket);
        self
    }
    fn slow_requests(mut self, delay: Duration) -> Self {
        self.host = Arc::new(Fake {
            vars: Mutex::default(),
            console: Mutex::default(),
            delay,
            socket: Mutex::default(),
            jar: Arc::default(),
        });
        self
    }
    fn run_with(&self, source: &str, cancel: Arc<Cancel>) -> Run {
        Run {
            script: Script {
                label: "request post".into(),
                source: source.into(),
            },
            root: self.dir.path().to_path_buf(),
            host: self.host.clone(),
            cancel,
            limits: self.limits.clone(),
            skip: self.skip.clone(),
            environment: "staging".into(),
            req: self.req.clone(),
            res: self.res.clone(),
        }
    }
    async fn go(&self, source: &str) -> Outcome {
        execute(self.run_with(source, Arc::default())).await
    }
    fn get(&self, name: &str) -> Option<String> {
        self.host.vars.lock().unwrap().get(name).cloned()
    }
    fn console(&self) -> Vec<ConsoleLine> {
        self.host.console.lock().unwrap().clone()
    }
}

const RESPONSE: &str = r#"{"status":201,"statusText":"Created",
    "headers":[["Content-Type","application/json"],["Set-Cookie","a=1"],["Set-Cookie","b=2"]],
    "durationMs":12,"size":24,"body":"{\"id\":\"ord_981\",\"n\":[1,2]}","truncated":false,
    "binary":false}"#;

fn error(o: &Outcome) -> String {
    o.error.clone().unwrap_or_default()
}

fn passed(o: &Outcome) -> Vec<(String, bool, String)> {
    o.tests
        .iter()
        .map(|t| (t.name.clone(), t.passed, t.message.clone()))
        .collect()
}

// The basics.
#[tokio::test]
async fn a_script_can_save_and_read_variables() {
    let f = Fixture::new().var("a", "1");
    let o = f
        .go("vars.set('b', vars.get('a') + '!'); vars.set('n', 5); vars.set('t', true)")
        .await;
    assert_eq!(o.error, None);
    assert_eq!(f.get("b").as_deref(), Some("1!"));
    assert_eq!(f.get("n").as_deref(), Some("5"));
    assert_eq!(f.get("t").as_deref(), Some("true"));
}

#[tokio::test]
async fn an_unknown_variable_is_undefined() {
    let f = Fixture::new();
    let o = f
        .go("vars.set('r', String(vars.get('nope') === undefined))")
        .await;
    assert_eq!(o.error, None);
    assert_eq!(f.get("r").as_deref(), Some("true"));
}

#[tokio::test]
async fn a_script_can_read_the_cookies_a_server_set() {
    let f = Fixture::new();
    f.host.jar.store(
        &"https://api.test/login".parse().unwrap(),
        ["session=abc; Path=/; HttpOnly", "theme=dark"],
    );
    let o = f
        .go("vars.set('s', cookies.get('session')); \
             vars.set('none', String(cookies.get('nope'))); \
             vars.set('count', cookies.all().length); \
             vars.set('flag', cookies.all().find(c => c.name === 'session').httpOnly)")
        .await;
    assert_eq!(o.error, None);
    assert_eq!(f.get("s").as_deref(), Some("abc"));
    assert_eq!(f.get("none").as_deref(), Some("undefined"));
    assert_eq!(f.get("count").as_deref(), Some("2"));
    assert_eq!(f.get("flag").as_deref(), Some("true"));
}

#[tokio::test]
async fn cookies_can_be_looked_up_for_a_particular_site() {
    let f = Fixture::new();
    f.host
        .jar
        .store(&"https://a.test/".parse().unwrap(), ["x=from-a"]);
    f.host
        .jar
        .store(&"https://b.test/".parse().unwrap(), ["x=from-b"]);
    let o = f
        .go(
            "vars.set('b', cookies.get('x', 'https://b.test/anything')); \
             vars.set('c', String(cookies.get('x', 'https://c.test')))",
        )
        .await;
    assert_eq!(o.error, None);
    assert_eq!(f.get("b").as_deref(), Some("from-b"));
    assert_eq!(f.get("c").as_deref(), Some("undefined"));
}

#[tokio::test]
async fn a_script_can_set_delete_and_clear_cookies() {
    let f = Fixture::new();
    let o = f
        .go(
            "cookies.set('a', '1', { url: 'https://api.test', path: '/v1', secure: true }); \
             cookies.set('b', '2', { url: 'https://api.test' })",
        )
        .await;
    assert_eq!(o.error, None);
    let url = "https://api.test/v1/x".parse().unwrap();
    assert_eq!(
        f.host
            .jar
            .header_for(&url)
            .as_deref()
            .map(|h| h.contains("a=1")),
        Some(true)
    );

    f.go("cookies.delete('a')").await;
    assert_eq!(f.host.jar.list().len(), 1);
    f.go("cookies.delete('b', 'https://other.test')").await;
    assert_eq!(f.host.jar.list().len(), 1, "a different site is left alone");
    f.go("cookies.clear()").await;
    assert!(f.host.jar.list().is_empty());
}

#[tokio::test]
async fn bad_cookie_calls_say_what_is_wrong() {
    let f = Fixture::new();
    let o = f.go("cookies.set('a', '1')").await;
    assert!(error(&o).contains("needs the site"), "{o:?}");
    let o = f.go("cookies.set('a', '1', { url: 'nonsense' })").await;
    assert!(error(&o).contains("cookies.set"), "{o:?}");
    let o = f.go("cookies.get('a', 'nonsense')").await;
    assert!(error(&o).contains("full address"), "{o:?}");
}

#[tokio::test]
async fn unset_removes_a_variable() {
    let f = Fixture::new().var("token", "x");
    f.go("vars.unset('token')").await;
    assert_eq!(f.get("token"), None);
}

#[tokio::test]
async fn a_variable_that_cannot_be_resolved_throws_the_reason() {
    let o = Fixture::new().go("vars.get('broken')").await;
    assert!(error(&o).contains("unresolved variables: nested"), "{o:?}");
}

#[tokio::test]
async fn variables_are_text_so_objects_and_missing_values_are_refused() {
    let f = Fixture::new();
    let o = f.go("vars.set('x', { a: 1 })").await;
    assert!(error(&o).contains("JSON.stringify"), "{o:?}");
    let o = f.go("vars.set('x', undefined)").await;
    assert!(error(&o).contains("is undefined"), "{o:?}");
    let o = f.go("vars.set('x', null)").await;
    assert!(error(&o).contains("is null"), "{o:?}");
    assert_eq!(f.get("x"), None);
}

#[tokio::test]
async fn the_environment_name_is_available() {
    let f = Fixture::new();
    f.go("vars.set('e', env.name)").await;
    assert_eq!(f.get("e").as_deref(), Some("staging"));
}

#[tokio::test]
async fn the_response_is_available_to_post_scripts() {
    let f = Fixture::new().res(RESPONSE);
    let o = f
        .go(
            "vars.set('id', res.json().id); vars.set('s', res.status); vars.set('ok', res.ok);
             vars.set('type', res.header('content-type')); vars.set('t', res.time);
             vars.set('cookies', res.headers['set-cookie']); vars.set('len', res.json().n.length)",
        )
        .await;
    assert_eq!(o.error, None);
    assert_eq!(f.get("id").as_deref(), Some("ord_981"));
    assert_eq!(f.get("s").as_deref(), Some("201"));
    assert_eq!(f.get("ok").as_deref(), Some("true"));
    assert_eq!(f.get("type").as_deref(), Some("application/json"));
    assert_eq!(f.get("t").as_deref(), Some("12"));
    assert_eq!(f.get("cookies").as_deref(), Some("a=1, b=2"));
    assert_eq!(f.get("len").as_deref(), Some("2"));
}

#[tokio::test]
async fn res_json_explains_a_body_that_is_not_json() {
    let f = Fixture::new().res(&RESPONSE.replace(r#"{\"id\":\"ord_981\",\"n\":[1,2]}"#, "oops"));
    let o = f.go("res.json()").await;
    assert!(error(&o).contains("isn't valid JSON"), "{o:?}");
}

// Tests.
#[tokio::test]
async fn passing_and_failing_tests_are_reported_in_order() {
    let o = Fixture::new()
        .res(RESPONSE)
        .go("test('created', () => expect(res.status).toBe(201));
             test('wrong', () => expect(res.status).toBe(200));
             test('throws', () => { null.x });")
        .await;
    assert_eq!(o.error, None);
    let tests = passed(&o);
    assert_eq!(tests[0], ("created".into(), true, "".into()));
    assert_eq!(
        tests[1],
        ("wrong".into(), false, "Expected 201 to be 200".into())
    );
    assert_eq!(tests[2].0, "throws");
    assert!(
        !tests[2].1 && tests[2].2.starts_with("TypeError"),
        "{tests:?}"
    );
}

#[tokio::test]
async fn async_tests_are_awaited_before_the_script_finishes() {
    let o = Fixture::new()
        .go(
            "test('slow pass', async () => { await run('orders'); expect(1).toBe(1) });
             test('slow fail', async () => { await Promise.resolve(); expect(1).toBe(2) });",
        )
        .await;
    let tests = passed(&o);
    assert_eq!(tests.len(), 2, "{o:?}");
    assert!(tests[0].1);
    assert!(!tests[1].1);
}

#[tokio::test]
async fn a_failing_async_test_is_not_reported_as_passing() {
    let o = Fixture::new()
        .go("test('x', async () => { await run('orders'); throw new Error('late') })")
        .await;
    assert_eq!(passed(&o), [("x".into(), false, "Error: late".into())]);
}

#[tokio::test]
async fn expect_supports_the_common_matchers_and_not() {
    let o = Fixture::new()
        .go(
            "const data = { a: 1, list: [1, 2, 3], nested: { x: 'y' }, text: 'hello world' };
             test('equal', () => expect(data).toEqual({ a: 1, list: [1,2,3], nested: { x: 'y' }, text: 'hello world' }));
             test('not equal', () => expect(data).not.toEqual({ a: 2 }));
             test('contain', () => { expect(data.list).toContain(2); expect(data.text).toContain('world') });
             test('length', () => expect(data.list).toHaveLength(3));
             test('match', () => { expect(data.text).toMatch(/^hello/); expect(data.text).toMatch('lo w') });
             test('property', () => { expect(data).toHaveProperty('nested.x', 'y'); expect(data).toHaveProperty('list[1]', 2);
                                       expect(data).not.toHaveProperty('nope') });
             test('object', () => expect(data).toMatchObject({ nested: { x: 'y' } }));
             test('compare', () => { expect(5).toBeGreaterThan(4); expect(5).toBeLessThanOrEqual(5) });
             test('truthy', () => { expect(1).toBeTruthy(); expect('').toBeFalsy(); expect(null).toBeNull();
                                    expect(undefined).toBeUndefined(); expect(0).toBeDefined() });
             test('throw', () => { expect(() => { throw new Error('bad thing') }).toThrow('bad'); expect(() => 1).not.toThrow() });",
        )
        .await;
    assert_eq!(o.error, None);
    let failing: Vec<_> = passed(&o).into_iter().filter(|t| !t.1).collect();
    assert_eq!(failing, [], "{o:?}");
    assert_eq!(o.tests.len(), 10);
}

#[tokio::test]
async fn failed_expectations_say_what_was_expected() {
    let o = Fixture::new()
        .go("test('a', () => expect('x').toBe('y'));
             test('b', () => expect([1]).not.toContain(1));
             test('c', () => expect({ a: 1 }).toHaveProperty('a', 2));
             test('d', () => expect(1).toBeGreaterThan(2));")
        .await;
    let messages: Vec<_> = o.tests.iter().map(|t| t.message.as_str()).collect();
    assert_eq!(
        messages,
        [
            r#"Expected "x" to be "y""#,
            "Expected [1] not to contain 1",
            r#"Expected {"a":1} to have property "a" equal to 2"#,
            "Expected 1 to be greater than 2",
        ]
    );
}

#[tokio::test]
async fn replacement_patterns_in_values_are_shown_literally() {
    let o = Fixture::new()
        .go("test('a', () => expect('$&').toBe('$1'))")
        .await;
    assert_eq!(o.tests[0].message, r#"Expected "$&" to be "$1""#);
}

// Errors.
#[tokio::test]
async fn errors_name_the_script_and_the_line() {
    let o = Fixture::new()
        .go("let a = 1;\nlet b = 2;\nnull.boom;")
        .await;
    assert!(error(&o).contains("request post:3"), "{o:?}");
}

#[tokio::test]
async fn syntax_errors_are_reported() {
    let o = Fixture::new().go("let = = 1").await;
    assert!(o.error.is_some(), "{o:?}");
}

#[tokio::test]
async fn an_unhandled_rejection_is_an_error() {
    let o = Fixture::new()
        .go("(async () => { throw new Error('nobody is listening') })()")
        .await;
    assert!(error(&o).contains("nobody is listening"), "{o:?}");
}

#[tokio::test]
async fn a_rejection_the_script_handles_is_fine() {
    let o = Fixture::new()
        .go("try { await run('missing') } catch (e) { vars.set('why', e.message) }")
        .await;
    assert_eq!(o.error, None);
}

// Imports.
#[tokio::test]
async fn scripts_can_import_from_the_scripts_folder() {
    let f = Fixture::new().file(
        "scripts/signing.js",
        "export const sign = s => 'signed:' + s;",
    );
    let o = f
        .go("import { sign } from 'scripts/signing.js'; vars.set('sig', sign('x'))")
        .await;
    assert_eq!(o.error, None);
    assert_eq!(f.get("sig").as_deref(), Some("signed:x"));
}

#[tokio::test]
async fn files_in_scripts_can_import_each_other_relatively() {
    let f = Fixture::new()
        .file(
            "scripts/a/outer.js",
            "import { v } from './inner.js'; export const w = v + 1;",
        )
        .file("scripts/a/inner.js", "export const v = 41;")
        .file(
            "scripts/shared.js",
            "import { w } from './a/outer.js'; export const z = w;",
        );
    let o = f
        .go("import { z } from 'scripts/shared.js'; vars.set('z', z)")
        .await;
    assert_eq!(o.error, None);
    assert_eq!(f.get("z").as_deref(), Some("42"));
}

#[tokio::test]
async fn imports_from_outside_scripts_are_refused() {
    let f = Fixture::new()
        .file("secrets.js", "export const k = 1;")
        .file("scripts/escape.js", "export * from '../secrets.js';");
    for source in [
        "import { k } from '../secrets.js'; vars.set('k', k)",
        "import { k } from 'secrets.js'; vars.set('k', k)",
        "import { k } from 'scripts/../secrets.js'; vars.set('k', k)",
        "import { k } from 'scripts/escape.js'; vars.set('k', k)",
    ] {
        let o = f.go(source).await;
        assert!(o.error.is_some(), "{source}: {o:?}");
    }
    assert_eq!(f.get("k"), None);
}

#[tokio::test]
async fn a_missing_import_says_so() {
    let o = Fixture::new().go("import 'scripts/nope.js'").await;
    assert!(o.error.is_some(), "{o:?}");
}

// run() and skip().
#[tokio::test]
async fn run_returns_the_response_of_the_other_request() {
    let f = Fixture::new();
    let o = f
        .go("const r = await run('orders'); vars.set('id', r.json().id); vars.set('s', r.skipped)")
        .await;
    assert_eq!(o.error, None);
    assert_eq!(f.get("id").as_deref(), Some("ord_981"));
    assert_eq!(f.get("s").as_deref(), Some("false"));
}

#[tokio::test]
async fn run_reports_a_skipped_request_with_its_reason() {
    let f = Fixture::new();
    let o = f
        .go("const r = await run('skipping'); vars.set('s', r.skipped); vars.set('why', r.reason)")
        .await;
    assert_eq!(o.error, None);
    assert_eq!(f.get("s").as_deref(), Some("true"));
    assert_eq!(f.get("why").as_deref(), Some("Already logged in"));
}

#[tokio::test]
async fn run_throws_when_the_request_fails() {
    let o = Fixture::new().go("await run('nothing')").await;
    assert!(
        error(&o).contains("there's no request called nothing"),
        "{o:?}"
    );
}

#[tokio::test]
async fn an_unawaited_run_still_finishes_before_the_script_does() {
    let f = Fixture::new().slow_requests(Duration::from_millis(100));
    let o = f
        .go("run('orders').then(r => vars.set('late', r.status))")
        .await;
    assert_eq!(o.error, None);
    assert_eq!(f.get("late").as_deref(), Some("201"));
}

#[tokio::test]
async fn an_unawaited_run_that_fails_is_reported() {
    let o = Fixture::new().go("run('nothing')").await;
    assert!(
        error(&o).contains("there's no request called nothing"),
        "{o:?}"
    );
}

#[tokio::test]
async fn skip_ends_the_script_and_carries_the_reason() {
    let f = Fixture::new();
    let o = f.go("skip('Already logged in'); vars.set('nope', 1)").await;
    assert_eq!(o.skipped.as_deref(), Some("Already logged in"));
    assert_eq!(o.error, None);
    assert_eq!(f.get("nope"), None);
}

#[tokio::test]
async fn skip_cannot_be_caught() {
    let f = Fixture::new();
    let o = f
        .go("try { skip('x') } catch {} finally { vars.set('finally', 1) } vars.set('after', 1)")
        .await;
    assert_eq!(o.skipped.as_deref(), Some("x"));
    assert_eq!(f.get("after"), None);
}

#[tokio::test]
async fn skip_can_be_ignored_with_a_note_in_the_console() {
    let f = Fixture::new().skip(Skip::Ignored("this request was sent directly".into()));
    let o = f
        .go("skip('Already logged in'); vars.set('after', 1)")
        .await;
    assert_eq!(o.skipped, None);
    assert_eq!(o.error, None);
    assert_eq!(f.get("after").as_deref(), Some("1"));
    let console = f.console();
    assert_eq!(console.len(), 1);
    assert_eq!(console[0].level, "info");
    assert!(console[0].text.contains("this request was sent directly"));
    assert!(console[0].text.contains("Already logged in"));
}

// Limits.
#[tokio::test]
async fn an_infinite_loop_is_stopped() {
    let t = Instant::now();
    let o = Fixture::new().cpu_limit(400).go("while (true) {}").await;
    assert!(error(&o).contains("CPU time"), "{o:?}");
    assert!(t.elapsed() < Duration::from_secs(3));
}

#[tokio::test]
async fn catching_cannot_stop_the_interruption() {
    let o = Fixture::new()
        .cpu_limit(400)
        .go("while (true) { try { while (true) {} } catch {} }")
        .await;
    assert!(error(&o).contains("CPU time"), "{o:?}");
}

#[tokio::test]
async fn waiting_for_the_network_does_not_use_up_the_cpu_budget() {
    let f = Fixture::new()
        .slow_requests(Duration::from_millis(900))
        .cpu_limit(400);
    let o = f.go("await run('orders'); vars.set('done', 1)").await;
    assert_eq!(o.error, None);
    assert_eq!(f.get("done").as_deref(), Some("1"));
}

#[tokio::test]
async fn a_loop_after_an_await_is_still_stopped() {
    let o = Fixture::new()
        .cpu_limit(400)
        .go("await run('orders'); while (true) {}")
        .await;
    assert!(error(&o).contains("CPU time"), "{o:?}");
}

#[tokio::test]
async fn a_catastrophic_regex_is_stopped() {
    let t = Instant::now();
    let o = Fixture::new()
        .cpu_limit(400)
        .go("/^(a+)+$/.test('a'.repeat(40) + '!')")
        .await;
    assert!(o.error.is_some(), "{o:?}");
    assert!(t.elapsed() < Duration::from_secs(3));
}

#[tokio::test]
async fn runaway_memory_is_stopped() {
    // Plenty of CPU time, so it's the memory limit that stops it however slow the machine is.
    let o = Fixture::new()
        .memory_limit(16)
        .go("const a = []; while (true) a.push('x'.repeat(100000))")
        .await;
    assert!(error(&o).contains("memory"), "{o:?}");
}

#[tokio::test]
async fn infinite_recursion_is_an_error_not_a_crash() {
    let o = Fixture::new().go("const f = () => f() + 1; f()").await;
    assert!(error(&o).contains("recursed"), "{o:?}");
}

#[tokio::test]
async fn a_script_that_waits_forever_can_be_cancelled() {
    let f = Fixture::new();
    let cancel = Arc::new(Cancel::default());
    let c = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(100)).await;
        c.cancel();
    });
    let t = Instant::now();
    let o = execute(f.run_with("await new Promise(() => {})", cancel)).await;
    assert_eq!(o.error.as_deref(), Some("cancelled"));
    assert!(t.elapsed() < Duration::from_secs(2));
}

#[tokio::test]
async fn a_script_that_waits_forever_hits_the_wall_clock_limit() {
    let mut f = Fixture::new();
    f.limits.wall = Duration::from_millis(150);
    let o = f.go("await new Promise(() => {})").await;
    assert!(error(&o).contains("still running"), "{o:?}");
}

// Isolation.
#[tokio::test]
async fn scripts_have_no_filesystem_process_or_network_access() {
    let o = Fixture::new()
        .go(
            "test('sandbox', () => expect([typeof process, typeof require, typeof fetch,
                typeof std, typeof os, typeof XMLHttpRequest, typeof __host].join())
                .toBe('undefined,undefined,undefined,undefined,undefined,undefined,undefined'))",
        )
        .await;
    assert_eq!(passed(&o), [("sandbox".into(), true, "".into())], "{o:?}");
}

#[tokio::test]
async fn globals_do_not_leak_from_one_script_to_the_next() {
    let f = Fixture::new();
    f.go("globalThis.leak = 1").await;
    let o = f
        .go("test('clean', () => expect(typeof leak).toBe('undefined'))")
        .await;
    assert!(o.tests[0].passed, "{o:?}");
}

#[tokio::test]
async fn scripts_can_run_at_the_same_time() {
    let f = Arc::new(Fixture::new());
    let tasks: Vec<_> = (0..8)
        .map(|i| {
            let f = f.clone();
            tokio::spawn(async move { f.go(&format!("vars.set('k{i}', {i})")).await })
        })
        .collect();
    for task in tasks {
        assert_eq!(task.await.unwrap().error, None);
    }
    assert_eq!(f.get("k7").as_deref(), Some("7"));
}

// Console.
#[tokio::test]
async fn console_output_is_collected_with_its_level() {
    let f = Fixture::new();
    let o = f
        .go(
            "console.log('a', 1, { b: [2] }); console.warn('careful'); console.error(new Error('bad').message);
             console.info(null, undefined); console.debug(() => 1)",
        )
        .await;
    assert_eq!(o.error, None);
    let console = f.console();
    let lines: Vec<_> = console
        .iter()
        .map(|l| (l.level.as_str(), l.text.as_str()))
        .collect();
    assert_eq!(lines[0].0, "log");
    assert!(
        lines[0].1.starts_with("a 1 {") && lines[0].1.contains("\"b\""),
        "{lines:?}"
    );
    assert_eq!(lines[1], ("warn", "careful"));
    assert_eq!(lines[2], ("error", "bad"));
    assert_eq!(lines[3], ("info", "null undefined"));
    assert_eq!(lines[4].0, "debug");
    assert_eq!(console[0].script, "request post");
}

#[tokio::test]
async fn console_output_is_kept_when_the_script_fails() {
    let f = Fixture::new();
    let o = f.go("console.log('before'); null.x").await;
    assert!(o.error.is_some());
    assert_eq!(f.console()[0].text, "before");
}

#[tokio::test]
async fn a_noisy_script_cannot_fill_memory_with_output() {
    let f = Fixture::new();
    f.go("for (let i = 0; i < 100000; i++) console.log(i)")
        .await;
    let console = f.console();
    assert_eq!(console.len(), MAX_CONSOLE_LINES + 1);
    assert!(console.last().unwrap().text.contains("cut off"));
}

// Crypto.
#[tokio::test]
async fn crypto_is_available_to_scripts() {
    let f = Fixture::new();
    let o = f
        .go(
            "vars.set('hash', crypto.hash('sha256', 'abc'));
             vars.set('hmac', crypto.hmac('sha256', 'Jefe', 'what do ya want for nothing?'));
             vars.set('b64', crypto.base64Encode('hi')); vars.set('un', crypto.base64Decode('aGk='));
             vars.set('uuid', crypto.randomUUID());
             vars.set('b64hash', crypto.hash('sha1', 'abc', 'base64'))",
        )
        .await;
    assert_eq!(o.error, None);
    assert_eq!(
        f.get("hash").as_deref(),
        Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
    );
    assert_eq!(
        f.get("hmac").as_deref(),
        Some("5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843")
    );
    assert_eq!(f.get("b64").as_deref(), Some("aGk="));
    assert_eq!(f.get("un").as_deref(), Some("hi"));
    assert_eq!(f.get("uuid").unwrap().len(), 36);
    assert_eq!(
        f.get("b64hash").as_deref(),
        Some("qZk+NkcGgWq6PiVxeFDCbJzQ2J0=")
    );
}

#[tokio::test]
async fn crypto_errors_are_catchable_exceptions() {
    let f = Fixture::new();
    let o = f
        .go("try { crypto.hash('rot13', 'x') } catch (e) { vars.set('why', e.message) }")
        .await;
    assert_eq!(o.error, None);
    assert!(f.get("why").unwrap().contains("rot13"));
}

// The request.
#[tokio::test]
async fn a_script_can_change_the_request() {
    let f = Fixture::new().req(r#"{"method":"GET","url":"/a","headers":{"X":"1"}}"#);
    let o = f
        .go("req.url = '/b'; req.headers['Y'] = '2'; delete req.headers.X; req.method = 'POST'")
        .await;
    assert_eq!(o.error, None);
    let req: serde_json::Value = serde_json::from_str(&o.req.unwrap()).unwrap();
    assert_eq!(req["url"], "/b");
    assert_eq!(req["method"], "POST");
    assert_eq!(req["headers"], serde_json::json!({"Y": "2"}));
}

#[tokio::test]
async fn the_request_is_not_returned_when_the_script_was_given_none() {
    let o = Fixture::new().go("1").await;
    assert_eq!(o.req, None);
}

// How engine failures are worded.
const NULL_EXCEPTION: &str = "Exception generated by quickjs: Null\"null\"\n";

#[test]
fn running_out_of_memory_is_explained_however_the_engine_reports_it() {
    let limit = 16 << 20;
    assert!(friendly("out of memory", 0, limit).contains("16 MB"));
    // macOS throws null, because it can't allocate an error object.
    assert!(friendly(NULL_EXCEPTION, 15 << 20, limit).contains("16 MB of memory"));
}

#[test]
fn a_script_that_throws_null_is_not_blamed_on_memory() {
    assert_eq!(
        friendly(NULL_EXCEPTION, 1 << 20, 64 << 20),
        "the script threw null"
    );
}

#[tokio::test]
async fn a_script_that_throws_null_says_so() {
    let o = Fixture::new().go("throw null").await;
    assert_eq!(o.error.as_deref(), Some("the script threw null"), "{o:?}");
}

// Testing streaming requests.
#[tokio::test]
async fn there_is_no_socket_unless_the_request_streams() {
    let o = Fixture::new()
        .go("test('none', () => expect(typeof socket).toBe('undefined'))")
        .await;
    assert!(o.tests[0].passed, "{o:?}");
}

#[tokio::test]
async fn a_script_can_connect_send_expect_and_close() {
    let socket = FakeSocket::with(&[
        ("text", r#"{"type":"subscribed"}"#),
        ("text", r#"{"type":"order.created","id":7}"#),
    ]);
    let f = Fixture::new().socket(socket.clone());
    let o = f
        .go("const handshake = await socket.connect();
             vars.set('status', handshake.status);
             await socket.send({ action: 'subscribe' });
             await socket.send('plain text');
             await socket.expect(m => m.type === 'subscribed');
             const event = await socket.expect(m => m.type === 'order.created');
             vars.set('id', event.id);
             await socket.close();")
        .await;
    assert_eq!(o.error, None);
    assert_eq!(f.get("status").as_deref(), Some("101"));
    assert_eq!(f.get("id").as_deref(), Some("7"));
    assert_eq!(
        *socket.sent.lock().unwrap(),
        [r#"{"action":"subscribe"}"#, "plain text"]
    );
    assert!(socket.closed.load(Ordering::SeqCst));
}

#[tokio::test]
async fn expect_skips_messages_that_do_not_match() {
    let socket = FakeSocket::with(&[
        ("text", "{\"n\":1}"),
        ("text", "{\"n\":2}"),
        ("text", "{\"n\":3}"),
    ]);
    let f = Fixture::new().socket(socket.clone());
    let o = f
        .go("const m = await socket.expect(m => m.n === 2); vars.set('n', m.n)")
        .await;
    assert_eq!(o.error, None);
    assert_eq!(f.get("n").as_deref(), Some("2"));
    // What was skipped is gone, but what came after is still there for the next expect.
    let o = f
        .go("const m = await socket.expect(m => true); vars.set('next', m.n)")
        .await;
    assert_eq!(o.error, None);
    assert_eq!(f.get("next").as_deref(), Some("3"));
}

#[tokio::test]
async fn expect_gives_the_predicate_text_as_text_and_describes_the_message() {
    let socket = FakeSocket::with(&[("greeting", "hello there")]);
    let f = Fixture::new().socket(socket);
    let o = f
        .go(
            "const v = await socket.expect((value, info) => {
                vars.set('type', typeof value); vars.set('event', info.event); vars.set('raw', info.raw);
                return true;
             });",
        )
        .await;
    assert_eq!(o.error, None);
    assert_eq!(f.get("type").as_deref(), Some("string"));
    assert_eq!(f.get("event").as_deref(), Some("greeting"));
    assert_eq!(f.get("raw").as_deref(), Some("hello there"));
}

#[tokio::test]
async fn expect_can_use_an_async_predicate() {
    let socket = FakeSocket::with(&[("text", "1")]);
    let f = Fixture::new().socket(socket);
    let o = f
        .go("await socket.expect(async v => { await Promise.resolve(); return v === 1 })")
        .await;
    assert_eq!(o.error, None);
}

#[tokio::test]
async fn a_timeout_says_what_arrived_instead() {
    let socket = FakeSocket::with(&[("text", "{\"type\":\"other\"}")]);
    let o = Fixture::new()
        .socket(socket)
        .go("await socket.expect(m => m.type === 'wanted', { timeout: '150ms' })")
        .await;
    let e = error(&o);
    assert!(e.contains("no message matched within 150ms"), "{e}");
    assert!(
        e.contains("1 other message arrived") && e.contains("other"),
        "{e}"
    );
}

#[tokio::test]
async fn a_timeout_with_nothing_received_says_so() {
    let o = Fixture::new()
        .socket(FakeSocket::with(&[]))
        .go("await socket.expect(() => true, { timeout: 100 })")
        .await;
    let e = error(&o);
    assert!(
        e.contains("within 100 ms") && e.contains("No messages arrived"),
        "{e}"
    );
}

#[tokio::test]
async fn waiting_for_a_message_is_not_charged_to_the_cpu_budget() {
    let o = Fixture::new()
        .cpu_limit(300)
        .socket(FakeSocket::with(&[]))
        .go("try { await socket.expect(() => true, { timeout: '1s' }) } catch {} vars.set('done', 1)")
        .await;
    assert_eq!(o.error, None);
}

#[tokio::test]
async fn a_connection_that_closes_before_a_match_is_explained() {
    let socket = Arc::new(FakeSocket {
        closes_when_empty: true,
        ..FakeSocket::default()
    });
    let o = Fixture::new()
        .socket(socket)
        .go("await socket.expect(() => true)")
        .await;
    assert!(error(&o).contains("the connection closed first"), "{o:?}");
}

#[tokio::test]
async fn timeouts_can_be_written_several_ways() {
    for (given, fine) in [
        ("'1s'", true),
        ("'250ms'", true),
        ("'1m'", true),
        ("500", true),
        ("'soon'", false),
    ] {
        let o = Fixture::new()
            .socket(FakeSocket::with(&[("text", "1")]))
            .go(&format!(
                "await socket.expect(() => true, {{ timeout: {given} }})"
            ))
            .await;
        assert_eq!(o.error.is_none(), fine, "{given}: {o:?}");
    }
}

#[tokio::test]
async fn expect_needs_a_predicate() {
    let o = Fixture::new()
        .socket(FakeSocket::with(&[]))
        .go("await socket.expect('nope')")
        .await;
    assert!(
        error(&o).contains("predicate should be a function"),
        "{o:?}"
    );
}

#[tokio::test]
async fn socket_calls_nobody_awaited_still_finish() {
    let socket = FakeSocket::with(&[]);
    let f = Fixture::new().socket(socket.clone());
    let o = f.go("socket.send('late'); socket.send('later')").await;
    assert_eq!(o.error, None);
    assert_eq!(socket.sent.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn a_streaming_response_has_its_messages_parsed() {
    let f = Fixture::new().res(
        r#"{"status":101,"statusText":"","headers":[],"durationMs":5,"size":9,"body":"","truncated":false,
            "binary":false,"messages":[{"data":"{\"a\":1}","event":"update","id":"3","binary":false},
            {"data":"plain","event":"message","id":null,"binary":false}]}"#,
    );
    let o = f
        .go(
            "vars.set('count', res.messages.length); vars.set('a', res.messages[0].data.a);
             vars.set('event', res.messages[0].event); vars.set('plain', res.messages[1].data)",
        )
        .await;
    assert_eq!(o.error, None);
    assert_eq!(f.get("count").as_deref(), Some("2"));
    assert_eq!(f.get("a").as_deref(), Some("1"));
    assert_eq!(f.get("event").as_deref(), Some("update"));
    assert_eq!(f.get("plain").as_deref(), Some("plain"));
}
