use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

use super::*;

/// What the token endpoint was sent.
#[derive(Debug, Clone)]
struct Seen {
    authorization: Option<String>,
    form: HashMap<String, String>,
}

type Reply = Box<dyn Fn(&Seen) -> (u16, String) + Send + Sync>;

/// A token endpoint that records what it's asked, and answers as told.
struct Idp {
    url: String,
    seen: Arc<Mutex<Vec<Seen>>>,
    reply: Arc<Mutex<Reply>>,
}

fn ok(token: &str, extra: &str) -> (u16, String) {
    (
        200,
        format!(r#"{{"access_token":"{token}","token_type":"Bearer"{extra}}}"#),
    )
}

impl Idp {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/token", listener.local_addr().unwrap());
        let seen: Arc<Mutex<Vec<Seen>>> = Arc::default();
        let reply: Arc<Mutex<Reply>> = Arc::new(Mutex::new(Box::new(|_| ok("tok-1", ""))));
        let (s, r) = (seen.clone(), reply.clone());
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    return;
                };
                let (s, r) = (s.clone(), r.clone());
                tokio::spawn(async move {
                    let mut data = Vec::new();
                    let mut buf = [0u8; 4096];
                    let (head_end, length) = loop {
                        let n = stream.read(&mut buf).await.unwrap_or(0);
                        if n == 0 {
                            return;
                        }
                        data.extend_from_slice(&buf[..n]);
                        if let Some(i) = data.windows(4).position(|w| w == b"\r\n\r\n") {
                            let head = String::from_utf8_lossy(&data[..i]).to_lowercase();
                            let length = head
                                .lines()
                                .find_map(|l| l.strip_prefix("content-length:"))
                                .and_then(|v| v.trim().parse::<usize>().ok())
                                .unwrap_or(0);
                            break (i + 4, length);
                        }
                    };
                    while data.len() < head_end + length {
                        let n = stream.read(&mut buf).await.unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        data.extend_from_slice(&buf[..n]);
                    }
                    let head = String::from_utf8_lossy(&data[..head_end]).into_owned();
                    let body = String::from_utf8_lossy(&data[head_end..]).into_owned();
                    let authorization = head.lines().find_map(|l| {
                        l.to_lowercase()
                            .starts_with("authorization:")
                            .then(|| l[14..].trim().to_string())
                    });
                    let form = Url::parse(&format!("http://x/?{body}"))
                        .unwrap()
                        .query_pairs()
                        .map(|(k, v)| (k.into_owned(), v.into_owned()))
                        .collect();
                    let seen_now = Seen {
                        authorization,
                        form,
                    };
                    let (status, json) = (r.lock().unwrap())(&seen_now);
                    s.lock().unwrap().push(seen_now);
                    let response = format!(
                        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\n\
                         Content-Length: {}\r\nConnection: close\r\n\r\n{json}",
                        json.len()
                    );
                    let _ = stream.write_all(response.as_bytes()).await;
                    let _ = stream.shutdown().await;
                });
            }
        });
        Self { url, seen, reply }
    }

    fn replies(&self, f: impl Fn(&Seen) -> (u16, String) + Send + Sync + 'static) {
        *self.reply.lock().unwrap() = Box::new(f);
    }

    fn requests(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }

    fn config(&self, fields: &[(&str, &str)]) -> Config {
        let mut all = vec![
            ("tokenUrl", self.url.as_str()),
            ("clientId", "my-client"),
            ("clientSecret", "s3cret"),
        ];
        // What a test says replaces the default for the same setting.
        for (key, value) in fields {
            match all.iter_mut().find(|(k, _)| k == key) {
                Some(found) => found.1 = value,
                None => all.push((key, value)),
            }
        }
        Config::from_auth(&Auth::new("oauth2", &all)).unwrap()
    }
}

struct Harness {
    network: Network,
    cancel: Cancel,
}

impl Harness {
    fn new() -> Self {
        Self {
            network: Network::default(),
            cancel: Cancel::default(),
        }
    }

    fn with_browser(mut self, browser: Browser) -> Self {
        self.network.browser = Some(browser);
        self
    }

    fn env(&self) -> Env<'_> {
        Env {
            network: &self.network,
            verify_tls: true,
            cancel: &self.cancel,
        }
    }

    async fn token(&self, config: &Config) -> Result<String, String> {
        access_token(config, &self.env())
            .await
            .map(|t| t.access().to_string())
    }
}

// Client credentials.

#[tokio::test]
async fn client_credentials_asks_for_a_token_with_basic_authentication() {
    let idp = Idp::start().await;
    let h = Harness::new();
    let token = h.token(&idp.config(&[])).await.unwrap();
    assert_eq!(token, "tok-1");
    let seen = &idp.requests()[0];
    assert_eq!(seen.form["grant_type"], "client_credentials");
    // "my-client:s3cret"
    assert_eq!(
        seen.authorization.as_deref(),
        Some("Basic bXktY2xpZW50OnMzY3JldA==")
    );
    assert!(!seen.form.contains_key("client_secret"));
}

#[tokio::test]
async fn the_client_id_and_secret_are_form_encoded_before_the_header_is_made() {
    let idp = Idp::start().await;
    let mut config = idp.config(&[]);
    config.client_id = "a b".into();
    config.client_secret = "p:q/r".into();
    Harness::new().token(&config).await.unwrap();
    let header = idp.requests()[0].authorization.clone().unwrap();
    let decoded = String::from_utf8(
        STANDARD
            .decode(header.trim_start_matches("Basic "))
            .unwrap(),
    )
    .unwrap();
    assert_eq!(decoded, "a+b:p%3Aq%2Fr");
}

#[tokio::test]
async fn credentials_can_go_in_the_body_instead() {
    let idp = Idp::start().await;
    let config = idp.config(&[
        ("clientAuth", "body"),
        ("scope", "read write"),
        ("audience", "api"),
    ]);
    Harness::new().token(&config).await.unwrap();
    let seen = &idp.requests()[0];
    assert_eq!(seen.authorization, None);
    assert_eq!(seen.form["client_id"], "my-client");
    assert_eq!(seen.form["client_secret"], "s3cret");
    assert_eq!(seen.form["scope"], "read write");
    assert_eq!(seen.form["audience"], "api");
}

#[tokio::test]
async fn a_client_with_no_secret_sends_only_its_id() {
    let idp = Idp::start().await;
    let config = idp.config(&[("clientSecret", "")]);
    Harness::new().token(&config).await.unwrap();
    let seen = &idp.requests()[0];
    assert_eq!(seen.authorization, None);
    assert_eq!(seen.form["client_id"], "my-client");
    assert!(!seen.form.contains_key("client_secret"));
}

#[tokio::test]
async fn a_token_is_reused_until_it_is_about_to_run_out() {
    let idp = Idp::start().await;
    idp.replies(|_| ok("tok", r#","expires_in":3600"#));
    let (h, config) = (Harness::new(), idp.config(&[]));
    h.token(&config).await.unwrap();
    h.token(&config).await.unwrap();
    assert_eq!(idp.requests().len(), 1);

    // One that's within the margin of running out is replaced.
    idp.replies(|_| ok("short", r#","expires_in":10"#));
    sign_out(&config, &h.network);
    assert_eq!(h.token(&config).await.unwrap(), "short");
    idp.replies(|_| ok("again", ""));
    assert_eq!(h.token(&config).await.unwrap(), "again");
    assert_eq!(idp.requests().len(), 3);
}

#[tokio::test]
async fn a_token_with_no_expiry_is_kept() {
    let idp = Idp::start().await;
    let (h, config) = (Harness::new(), idp.config(&[]));
    h.token(&config).await.unwrap();
    h.token(&config).await.unwrap();
    assert_eq!(idp.requests().len(), 1);
}

#[tokio::test]
async fn the_lifetime_may_be_sent_as_text() {
    let idp = Idp::start().await;
    idp.replies(|_| ok("tok", r#","expires_in":"3600""#));
    let (h, config) = (Harness::new(), idp.config(&[]));
    h.token(&config).await.unwrap();
    let status = status(&config, &h.network);
    assert!(status.signed_in);
    assert!(status.expires_at.unwrap() > now_ms() + 3_000_000);
}

#[tokio::test]
async fn different_scopes_get_different_tokens() {
    let idp = Idp::start().await;
    let count = Arc::new(AtomicUsize::new(0));
    let c = count.clone();
    idp.replies(move |_| ok(&format!("tok-{}", c.fetch_add(1, Ordering::SeqCst)), ""));
    let h = Harness::new();
    let a = h.token(&idp.config(&[("scope", "a")])).await.unwrap();
    let b = h.token(&idp.config(&[("scope", "b")])).await.unwrap();
    let a_again = h.token(&idp.config(&[("scope", "a")])).await.unwrap();
    assert_ne!(a, b);
    assert_eq!(a, a_again);
}

#[tokio::test]
async fn requests_sent_together_share_one_token_request() {
    let idp = Idp::start().await;
    let (h, config) = (Harness::new(), idp.config(&[]));
    let (a, b, c) = tokio::join!(h.token(&config), h.token(&config), h.token(&config));
    assert!(a.is_ok() && b.is_ok() && c.is_ok());
    assert_eq!(idp.requests().len(), 1);
}

#[tokio::test]
async fn an_expired_token_is_refreshed_and_keeps_its_refresh_token_if_none_comes_back() {
    let idp = Idp::start().await;
    idp.replies(|s| match s.form["grant_type"].as_str() {
        "refresh_token" => ok("renewed", r#","expires_in":3600"#),
        _ => ok("first", r#","expires_in":1,"refresh_token":"r-1""#),
    });
    let (h, config) = (Harness::new(), idp.config(&[]));
    assert_eq!(h.token(&config).await.unwrap(), "first");
    assert!(status(&config, &h.network).can_refresh);
    assert_eq!(h.token(&config).await.unwrap(), "renewed");
    let refresh = &idp.requests()[1];
    assert_eq!(refresh.form["grant_type"], "refresh_token");
    assert_eq!(refresh.form["refresh_token"], "r-1");
    assert!(status(&config, &h.network).can_refresh, "r-1 is kept");
}

#[tokio::test]
async fn a_refresh_that_is_refused_falls_back_to_asking_again() {
    let idp = Idp::start().await;
    idp.replies(|s| match s.form["grant_type"].as_str() {
        "refresh_token" => (400, r#"{"error":"invalid_grant"}"#.into()),
        _ => ok("second", r#","expires_in":1,"refresh_token":"r-1""#),
    });
    let (h, config) = (Harness::new(), idp.config(&[]));
    h.token(&config).await.unwrap();
    assert_eq!(h.token(&config).await.unwrap(), "second");
    let grants: Vec<_> = idp
        .requests()
        .iter()
        .map(|s| s.form["grant_type"].clone())
        .collect();
    assert_eq!(
        grants,
        ["client_credentials", "refresh_token", "client_credentials"]
    );
}

#[tokio::test]
async fn refusals_say_why_and_never_include_the_secret() {
    let idp = Idp::start().await;
    idp.replies(|_| {
        (
            401,
            r#"{"error":"invalid_client","error_description":"Unknown client"}"#.into(),
        )
    });
    let err = Harness::new().token(&idp.config(&[])).await.unwrap_err();
    assert!(
        err.contains("invalid_client") && err.contains("Unknown client"),
        "{err}"
    );
    assert!(
        !err.contains("s3cret") && !err.contains("my-client:"),
        "{err}"
    );

    idp.replies(|_| (500, "<html>oops</html>".into()));
    let err = Harness::new().token(&idp.config(&[])).await.unwrap_err();
    assert!(err.contains("HTTP 500"), "{err}");
}

#[tokio::test]
async fn odd_replies_are_explained() {
    let idp = Idp::start().await;
    idp.replies(|_| (200, r#"{"token_type":"Bearer"}"#.into()));
    let err = Harness::new().token(&idp.config(&[])).await.unwrap_err();
    assert!(err.contains("no access_token"), "{err}");

    idp.replies(|_| (200, r#"{"access_token":"x","token_type":"MAC"}"#.into()));
    let err = Harness::new().token(&idp.config(&[])).await.unwrap_err();
    assert!(err.contains("only Bearer"), "{err}");

    idp.replies(|_| (200, "not json".into()));
    let err = Harness::new().token(&idp.config(&[])).await.unwrap_err();
    assert!(err.contains("no access_token"), "{err}");
}

#[tokio::test]
async fn an_unreachable_server_is_reported_without_its_address() {
    let config = Config::from_auth(&Auth::new(
        "oauth2",
        &[
            ("tokenUrl", "http://127.0.0.1:1/token?key=hunter2"),
            ("clientId", "c"),
        ],
    ))
    .unwrap();
    let err = Harness::new().token(&config).await.unwrap_err();
    assert!(err.contains("couldn't get an OAuth 2 token"), "{err}");
    assert!(!err.contains("hunter2"), "{err}");
}

#[tokio::test]
async fn tokens_never_appear_in_debug_output_or_status() {
    let idp = Idp::start().await;
    idp.replies(|_| {
        ok(
            "super-secret-token",
            r#","refresh_token":"super-secret-refresh""#,
        )
    });
    let (h, config) = (Harness::new(), idp.config(&[]));
    let token = access_token(&config, &h.env()).await.unwrap();
    let shown = format!("{token:?} {:?}", status(&config, &h.network));
    assert!(!shown.contains("super-secret"), "{shown}");
}

#[tokio::test]
async fn signing_out_forgets_the_token() {
    let idp = Idp::start().await;
    let (h, config) = (Harness::new(), idp.config(&[]));
    h.token(&config).await.unwrap();
    assert!(status(&config, &h.network).signed_in);
    sign_out(&config, &h.network);
    assert!(!status(&config, &h.network).signed_in);
    h.token(&config).await.unwrap();
    assert_eq!(idp.requests().len(), 2);
}

#[tokio::test]
async fn signing_in_gets_a_new_token_even_if_one_is_held() {
    let idp = Idp::start().await;
    let (h, config) = (Harness::new(), idp.config(&[]));
    h.token(&config).await.unwrap();
    let after = sign_in(&config, &h.env()).await.unwrap();
    assert!(after.signed_in);
    assert_eq!(idp.requests().len(), 2);
}

#[tokio::test]
async fn a_cancelled_request_stops_waiting() {
    let idp = Idp::start().await;
    let (h, config) = (Harness::new(), idp.config(&[]));
    h.cancel.cancel();
    assert_eq!(h.token(&config).await.unwrap_err(), "cancelled");
    assert!(idp.requests().is_empty());
}

// Reading the settings.

#[test]
fn settings_are_checked_with_a_reason() {
    let build = |fields: &[(&str, &str)]| Config::from_auth(&Auth::new("oauth2", fields));
    let err = |fields: &[(&str, &str)]| build(fields).unwrap_err();
    assert!(err(&[]).contains("token URL"));
    assert!(err(&[("tokenUrl", "ftp://x")]).contains("http"));
    assert!(err(&[("tokenUrl", "http://x/t")]).contains("client ID"));
    let base = [("tokenUrl", "http://x/t"), ("clientId", "c")];
    assert!(build(&base).is_ok());
    let with = |extra: (&'static str, &'static str)| {
        let mut all = base.to_vec();
        all.push(extra);
        err(&all)
    };
    assert!(with(("grant", "password")).contains("isn't supported"));
    assert!(with(("grant", "authorizationCode")).contains("authorization URL"));
    assert!(with(("redirectPort", "99999")).contains("redirect port"));
    assert!(with(("clientAuth", "mtls")).contains("isn't supported"));
}

#[test]
fn defaults_are_client_credentials_basic_authentication_and_the_usual_port() {
    let config = Config::from_auth(&Auth::new(
        "oauth2",
        &[("tokenUrl", "http://x/t"), ("clientId", "c")],
    ))
    .unwrap();
    assert_eq!(config.grant, Grant::ClientCredentials);
    assert!(!config.credentials_in_body);
    assert_eq!(config.port, DEFAULT_PORT);
}

// Authorization code with PKCE. The browser is played by a function that follows the sign-in
// address, as a person would, and is sent back with whatever the test says.

/// What the browser was sent to.
#[derive(Debug, Clone, Default)]
struct Visit {
    query: HashMap<String, String>,
}

#[derive(Clone, Copy)]
enum Outcome {
    Approve,
    WrongStateThenApprove,
    Deny,
    Nothing,
}

fn browser(outcome: Outcome, visits: Arc<Mutex<Vec<Visit>>>) -> Browser {
    Arc::new(move |address: &str| {
        let url = Url::parse(address).map_err(|e| e.to_string())?;
        let query: HashMap<String, String> = url
            .query_pairs()
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        visits.lock().unwrap().push(Visit {
            query: query.clone(),
        });
        let redirect = query["redirect_uri"].clone();
        let state = query["state"].clone();
        tokio::spawn(async move {
            let client = reqwest::Client::new();
            let go = |q: String| {
                let (client, redirect) = (client.clone(), redirect.clone());
                async move {
                    let _ = client.get(format!("{redirect}?{q}")).send().await;
                }
            };
            match outcome {
                Outcome::Approve => go(format!("code=the-code&state={state}")).await,
                Outcome::WrongStateThenApprove => {
                    go("code=evil&state=nope".into()).await;
                    go(format!("code=the-code&state={state}")).await;
                }
                Outcome::Deny => {
                    go(format!(
                        "error=access_denied&error_description=No%20thanks&state={state}"
                    ))
                    .await
                }
                Outcome::Nothing => {}
            }
        });
        Ok(())
    })
}

fn code_config(idp: &Idp, fields: &[(&str, &str)]) -> Config {
    let mut all = vec![
        ("grant", "authorizationCode"),
        ("authUrl", "http://idp.test/authorize?tenant=t1"),
        // A free port, so that tests don't collide.
        ("redirectPort", "0"),
        ("scope", "openid email"),
    ];
    for (key, value) in fields {
        match all.iter_mut().find(|(k, _)| k == key) {
            Some(found) => found.1 = value,
            None => all.push((key, value)),
        }
    }
    idp.config(&all)
}

#[tokio::test]
async fn the_browser_sign_in_gets_a_token_using_pkce() {
    let idp = Idp::start().await;
    let visits: Arc<Mutex<Vec<Visit>>> = Arc::default();
    let h = Harness::new().with_browser(browser(Outcome::Approve, visits.clone()));
    let config = code_config(&idp, &[]);
    assert_eq!(h.token(&config).await.unwrap(), "tok-1");

    let visit = &visits.lock().unwrap()[0].query;
    assert_eq!(visit["response_type"], "code");
    assert_eq!(visit["client_id"], "my-client");
    assert_eq!(visit["scope"], "openid email");
    assert_eq!(visit["tenant"], "t1", "the address's own query is kept");
    assert_eq!(visit["code_challenge_method"], "S256");
    assert!(visit["redirect_uri"].starts_with("http://127.0.0.1:"));
    assert!(visit["redirect_uri"].ends_with("/callback"));
    assert!(!visit.contains_key("client_secret"));

    let seen = &idp.requests()[0];
    assert_eq!(seen.form["grant_type"], "authorization_code");
    assert_eq!(seen.form["code"], "the-code");
    assert_eq!(seen.form["redirect_uri"], visit["redirect_uri"]);
    // The verifier sent now is the one the earlier challenge was made from.
    let verifier = &seen.form["code_verifier"];
    assert!(verifier.len() >= 43 && verifier.len() <= 128);
    assert_eq!(challenge(verifier), visit["code_challenge"]);
    assert_ne!(visit["state"], *verifier);
}

#[tokio::test]
async fn the_second_request_does_not_open_the_browser_again() {
    let idp = Idp::start().await;
    let visits: Arc<Mutex<Vec<Visit>>> = Arc::default();
    let h = Harness::new().with_browser(browser(Outcome::Approve, visits.clone()));
    let config = code_config(&idp, &[]);
    h.token(&config).await.unwrap();
    h.token(&config).await.unwrap();
    assert_eq!(visits.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_reply_with_the_wrong_state_is_turned_away() {
    let idp = Idp::start().await;
    let visits: Arc<Mutex<Vec<Visit>>> = Arc::default();
    let h = Harness::new().with_browser(browser(Outcome::WrongStateThenApprove, visits));
    h.token(&code_config(&idp, &[])).await.unwrap();
    let codes: Vec<_> = idp
        .requests()
        .iter()
        .map(|s| s.form["code"].clone())
        .collect();
    assert_eq!(
        codes,
        ["the-code"],
        "the forged code never reached the server"
    );
}

#[tokio::test]
async fn a_refused_sign_in_says_so() {
    let idp = Idp::start().await;
    let h = Harness::new().with_browser(browser(Outcome::Deny, Arc::default()));
    let err = h.token(&code_config(&idp, &[])).await.unwrap_err();
    assert!(
        err.contains("refused") && err.contains("access_denied") && err.contains("No thanks"),
        "{err}"
    );
    assert!(idp.requests().is_empty());
}

#[tokio::test]
async fn waiting_for_the_browser_can_be_cancelled() {
    let idp = Idp::start().await;
    let h = Harness::new().with_browser(browser(Outcome::Nothing, Arc::default()));
    let config = code_config(&idp, &[]);
    let cancel = &h.cancel;
    let (result, _) = tokio::join!(h.token(&config), async {
        tokio::time::sleep(Duration::from_millis(200)).await;
        cancel.cancel();
    });
    assert_eq!(result.unwrap_err(), "cancelled");
}

#[tokio::test]
async fn a_port_that_is_taken_is_explained() {
    let taken = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = taken.local_addr().unwrap().port().to_string();
    let idp = Idp::start().await;
    let h = Harness::new().with_browser(browser(Outcome::Approve, Arc::default()));
    let err = h
        .token(&code_config(&idp, &[("redirectPort", port.as_str())]))
        .await
        .unwrap_err();
    assert!(
        err.contains(&port) && err.contains("can be changed"),
        "{err}"
    );
}

#[tokio::test]
async fn a_browser_that_cannot_be_opened_is_reported() {
    let idp = Idp::start().await;
    let config = code_config(&idp, &[]);
    let err = Harness::new().token(&config).await.unwrap_err();
    assert!(err.contains("can't open a web browser"), "{err}");

    let failing: Browser = Arc::new(|_| Err("no browser installed".into()));
    let err = Harness::new()
        .with_browser(failing)
        .token(&config)
        .await
        .unwrap_err();
    assert!(
        err.contains("couldn't open the browser") && err.contains("no browser installed"),
        "{err}"
    );
}

#[tokio::test]
async fn other_paths_on_the_port_are_not_found() {
    let idp = Idp::start().await;
    let probe: Browser = Arc::new(|address: &str| {
        let url = Url::parse(address).unwrap();
        let query: HashMap<_, _> = url.query_pairs().into_owned().collect();
        let redirect = query["redirect_uri"].replace("/callback", "/other");
        let state = query["state"].clone();
        let real = query["redirect_uri"].clone();
        tokio::spawn(async move {
            let client = reqwest::Client::new();
            let other = client
                .get(format!("{redirect}?code=x&state={state}"))
                .send()
                .await
                .unwrap();
            assert_eq!(other.status(), 404);
            let _ = client
                .get(format!("{real}?code=the-code&state={state}"))
                .send()
                .await;
        });
        Ok(())
    });
    let h = Harness::new().with_browser(probe);
    h.token(&code_config(&idp, &[])).await.unwrap();
    assert_eq!(idp.requests()[0].form["code"], "the-code");
}
