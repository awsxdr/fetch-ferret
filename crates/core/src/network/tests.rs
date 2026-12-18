use super::*;
use crate::{
    http,
    model::{HttpRequest, Param, RequestKind, Settings},
    stream::{
        EventKind, Recv, Session,
        tests::{say, serve},
    },
};
use futures_util::{SinkExt, StreamExt};
use rcgen::{
    BasicConstraints, Certificate, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa,
    Issuer, KeyPair, SanType,
};
use rustls::{
    RootCertStore, ServerConfig,
    pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
    server::WebPkiClientVerifier,
};
use std::{path::PathBuf, time::Duration};
use tokio::{io::AsyncReadExt, io::AsyncWriteExt, net::TcpListener};
use tokio_rustls::TlsAcceptor;

// ---- certificates ----
struct Ca {
    cert: Certificate,
    issuer: Issuer<'static, KeyPair>,
}

struct Issued {
    cert_pem: String,
    key_pem: String,
}

fn ca(name: &str) -> Ca {
    let key = KeyPair::generate().unwrap();
    let mut params = CertificateParams::new(Vec::<String>::new()).unwrap();
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    params.distinguished_name.push(DnType::CommonName, name);
    let cert = params.self_signed(&key).unwrap();
    Ca {
        cert,
        issuer: Issuer::new(params, key),
    }
}

fn issue(ca: &Ca, client: bool) -> Issued {
    let key = KeyPair::generate().unwrap();
    let mut params = CertificateParams::new(Vec::<String>::new()).unwrap();
    params.subject_alt_names = vec![
        SanType::IpAddress("127.0.0.1".parse().unwrap()),
        SanType::DnsName("localhost".try_into().unwrap()),
    ];
    params.extended_key_usages = vec![if client {
        ExtendedKeyUsagePurpose::ClientAuth
    } else {
        ExtendedKeyUsagePurpose::ServerAuth
    }];
    let cert = params.signed_by(&key, &ca.issuer).unwrap();
    Issued {
        cert_pem: cert.pem(),
        key_pem: key.serialize_pem(),
    }
}

fn server_config(server: &Issued, client_ca: Option<&Ca>) -> Arc<ServerConfig> {
    let chain: Vec<CertificateDer<'static>> =
        CertificateDer::pem_slice_iter(server.cert_pem.as_bytes())
            .collect::<Result<_, _>>()
            .unwrap();
    let key = PrivateKeyDer::from_pem_slice(server.key_pem.as_bytes()).unwrap();
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let builder = ServerConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .unwrap();
    let builder = match client_ca {
        Some(ca) => {
            let mut roots = RootCertStore::empty();
            roots.add(ca.cert.der().clone()).unwrap();
            let verifier = WebPkiClientVerifier::builder_with_provider(Arc::new(roots), provider)
                .build()
                .unwrap();
            builder.with_client_cert_verifier(verifier)
        }
        None => builder.with_no_client_auth(),
    };
    Arc::new(builder.with_single_cert(chain, key).unwrap())
}

/// An HTTPS server. It says how many certificates the client showed it.
async fn https_server(server: &Issued, client_ca: Option<&Ca>) -> u16 {
    let acceptor = TlsAcceptor::from(server_config(server, client_ca));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((tcp, _)) = listener.accept().await else {
                return;
            };
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                let Ok(mut tls) = acceptor.accept(tcp).await else {
                    return;
                };
                let shown = tls.get_ref().1.peer_certificates().map_or(0, |c| c.len());
                let mut buf = [0u8; 4096];
                let _ = tls.read(&mut buf).await;
                let body = "secure";
                let _ = tls
                    .write_all(
                        format!("HTTP/1.1 200 OK\r\nX-Client-Certs: {shown}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
                            .as_bytes(),
                    )
                    .await;
                let _ = tls.shutdown().await;
            });
        }
    });
    port
}

/// A secure WebSocket server that says hello and echoes.
async fn wss_server(server: &Issued, client_ca: Option<&Ca>) -> u16 {
    let acceptor = TlsAcceptor::from(server_config(server, client_ca));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((tcp, _)) = listener.accept().await else {
                return;
            };
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                let Ok(tls) = acceptor.accept(tcp).await else {
                    return;
                };
                let Ok(mut ws) = tokio_tungstenite::accept_async(tls).await else {
                    return;
                };
                let _ = ws
                    .send(tokio_tungstenite::tungstenite::Message::text("hello"))
                    .await;
                while let Some(Ok(m)) = ws.next().await {
                    if let tokio_tungstenite::tungstenite::Message::Text(t) = m {
                        let _ = ws
                            .send(tokio_tungstenite::tungstenite::Message::text(format!(
                                "echo:{t}"
                            )))
                            .await;
                    }
                }
            });
        }
    });
    port
}

struct Files {
    dir: tempfile::TempDir,
}

impl Files {
    fn new() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
        }
    }
    fn write(&self, name: &str, bytes: impl AsRef<[u8]>) -> String {
        let path = self.dir.path().join(name);
        std::fs::write(&path, bytes).unwrap();
        path.to_string_lossy().into_owned()
    }
}

fn get(url: String) -> HttpRequest {
    HttpRequest {
        method: "GET".into(),
        url,
        ..HttpRequest::default()
    }
}

fn network(settings: NetworkSettings) -> Network {
    Network {
        settings,
        ..Network::default()
    }
}

async fn fetch(url: String, network: &Network) -> Result<http::HttpResponse, String> {
    http::send_with(&PathBuf::new(), &get(url), network).await
}

fn header<'a>(response: &'a http::HttpResponse, name: &str) -> Option<&'a str> {
    response
        .headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

// ---- trust ----
#[tokio::test]
async fn a_certificate_from_an_unknown_authority_is_rejected() {
    let server = issue(&ca("Unknown"), false);
    let port = https_server(&server, None).await;
    let e = fetch(format!("https://127.0.0.1:{port}/"), &Network::default())
        .await
        .unwrap_err();
    assert!(
        e.to_lowercase().contains("cert") || e.to_lowercase().contains("unknown"),
        "{e}"
    );
}

#[tokio::test]
async fn a_custom_authority_makes_its_certificates_trusted() {
    let authority = ca("Corp CA");
    let port = https_server(&issue(&authority, false), None).await;
    let files = Files::new();
    for (name, bytes) in [
        ("ca.pem", authority.cert.pem().into_bytes()),
        ("ca.der", authority.cert.der().to_vec()),
    ] {
        let net = network(NetworkSettings {
            ca_files: vec![files.write(name, bytes)],
            ..NetworkSettings::default()
        });
        let response = fetch(format!("https://127.0.0.1:{port}/"), &net)
            .await
            .unwrap();
        assert_eq!(
            (response.status, response.body.as_str()),
            (200, "secure"),
            "{name}"
        );
    }
}

#[tokio::test]
async fn turning_verification_off_accepts_anything() {
    let port = https_server(&issue(&ca("Unknown"), false), None).await;
    let mut request = get(format!("https://127.0.0.1:{port}/"));
    request.settings = Settings {
        verify_tls: Some(false),
        ..Settings::default()
    };
    let response = http::send_with(&PathBuf::new(), &request, &Network::default())
        .await
        .unwrap();
    assert_eq!(response.status, 200);
}

#[tokio::test]
async fn a_file_that_is_not_a_certificate_is_named() {
    let files = Files::new();
    let net = network(NetworkSettings {
        ca_files: vec![files.write(
            "bad.pem",
            "-----BEGIN CERTIFICATE-----\nnot base64!\n-----END CERTIFICATE-----\n",
        )],
        ..NetworkSettings::default()
    });
    let e = fetch("https://127.0.0.1:1/".into(), &net)
        .await
        .unwrap_err();
    assert!(e.contains("bad.pem"), "{e}");
}

// ---- client certificates ----
async fn mutual_tls() -> (u16, Files, Ca, Issued) {
    let authority = ca("Corp CA");
    let port = https_server(&issue(&authority, false), Some(&authority)).await;
    let client = issue(&authority, true);
    (port, Files::new(), authority, client)
}

fn trusting(files: &Files, authority: &Ca) -> NetworkSettings {
    NetworkSettings {
        ca_files: vec![files.write("ca.pem", authority.cert.pem())],
        ..NetworkSettings::default()
    }
}

#[tokio::test]
async fn a_server_that_wants_a_client_certificate_refuses_without_one() {
    let (port, files, authority, _) = mutual_tls().await;
    let net = network(trusting(&files, &authority));
    assert!(
        fetch(format!("https://127.0.0.1:{port}/"), &net)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn a_client_certificate_is_sent_to_the_hosts_it_is_for() {
    let (port, files, authority, client) = mutual_tls().await;
    let mut settings = trusting(&files, &authority);
    settings.client_certs = vec![ClientCert {
        host: "127.0.0.1".into(),
        cert: files.write("client.pem", &client.cert_pem),
        key: files.write("client.key", &client.key_pem),
    }];
    let response = fetch(format!("https://127.0.0.1:{port}/"), &network(settings))
        .await
        .unwrap();
    assert_eq!(response.status, 200);
    assert_eq!(header(&response, "x-client-certs"), Some("1"));
}

#[tokio::test]
async fn a_client_certificate_for_another_host_is_not_sent() {
    let (port, files, authority, client) = mutual_tls().await;
    let mut settings = trusting(&files, &authority);
    settings.client_certs = vec![ClientCert {
        host: "other.example.com".into(),
        cert: files.write("client.pem", &client.cert_pem),
        key: files.write("client.key", &client.key_pem),
    }];
    assert!(
        fetch(format!("https://127.0.0.1:{port}/"), &network(settings))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn an_encrypted_private_key_is_refused_with_advice() {
    let files = Files::new();
    let net = network(NetworkSettings {
        client_certs: vec![ClientCert {
            host: "127.0.0.1".into(),
            cert: files.write("c.pem", "x"),
            key: files.write(
                "k.pem",
                "-----BEGIN ENCRYPTED PRIVATE KEY-----\nabc\n-----END ENCRYPTED PRIVATE KEY-----\n",
            ),
        }],
        ..NetworkSettings::default()
    });
    let e = fetch("https://127.0.0.1:1/".into(), &net)
        .await
        .unwrap_err();
    assert!(e.contains("encrypted") && e.contains("openssl pkey"), "{e}");
}

// ---- proxy ----
fn through(proxy: &str) -> NetworkSettings {
    NetworkSettings {
        proxy: ProxySettings {
            mode: ProxyMode::Custom,
            url: proxy.into(),
            ..ProxySettings::default()
        },
        ..NetworkSettings::default()
    }
}

/// A plain HTTP proxy that answers everything itself, and records what it was asked.
async fn proxy_server() -> (u16, crate::stream::tests::Heads) {
    serve(|mut socket, _, _, _| async move {
        say(
            &mut socket,
            "HTTP/1.1 200 OK\r\nContent-Length: 9\r\nConnection: close\r\n\r\nvia proxy",
        )
        .await;
    })
    .await
}

#[tokio::test]
async fn a_custom_proxy_carries_the_request() {
    let (port, heads) = proxy_server().await;
    let net = network(through(&format!("http://127.0.0.1:{port}")));
    let response = fetch("http://app.example.test/orders?x=1".into(), &net)
        .await
        .unwrap();
    assert_eq!(response.body, "via proxy");
    let head = heads.lock().unwrap()[0].clone();
    assert!(
        head.starts_with("GET http://app.example.test/orders?x=1 HTTP/1.1"),
        "{head}"
    );
}

#[tokio::test]
async fn proxy_credentials_are_sent() {
    let (port, heads) = proxy_server().await;
    let mut settings = through(&format!("http://127.0.0.1:{port}"));
    settings.proxy.username = "user".into();
    let net = Network {
        settings,
        proxy_password: Some("pass".into()),
        ..Network::default()
    };
    fetch("http://app.example.test/".into(), &net)
        .await
        .unwrap();
    let head = heads.lock().unwrap()[0].to_lowercase();
    // base64("user:pass")
    assert!(
        head.contains("proxy-authorization: basic dxnlcjpwyxnz"),
        "{head}"
    );
}

#[tokio::test]
async fn loopback_addresses_skip_the_proxy() {
    let (proxy, heads) = proxy_server().await;
    let (target, _) = serve(|mut socket, _, _, _| async move {
        say(
            &mut socket,
            "HTTP/1.1 200 OK\r\nContent-Length: 6\r\nConnection: close\r\n\r\ndirect",
        )
        .await;
    })
    .await;
    let net = network(through(&format!("http://127.0.0.1:{proxy}")));
    let response = fetch(format!("http://127.0.0.1:{target}/"), &net)
        .await
        .unwrap();
    assert_eq!(response.body, "direct");
    assert!(heads.lock().unwrap().is_empty());
}

#[tokio::test]
async fn hosts_in_the_bypass_list_skip_the_proxy() {
    let (port, heads) = proxy_server().await;
    let mut settings = through(&format!("http://127.0.0.1:{port}"));
    settings.proxy.no_proxy = "internal.example.test".into();
    // It goes to the real address, which doesn't exist, and not to the proxy.
    assert!(
        fetch("http://internal.example.test/".into(), &network(settings))
            .await
            .is_err()
    );
    assert!(heads.lock().unwrap().is_empty());
}

// ---- cookies ----
async fn cookie_server() -> (u16, crate::stream::tests::Heads) {
    serve(|mut socket, head, _, _| async move {
        let reply = if head.starts_with("GET /login") {
            "HTTP/1.1 200 OK\r\nSet-Cookie: sid=abc123; Path=/\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok"
        } else {
            "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok"
        };
        say(&mut socket, reply).await;
    })
    .await
}

fn with_jar() -> (Network, Arc<CookieJar>) {
    let jar = Arc::new(CookieJar::new());
    (
        Network {
            jar: Some(jar.clone()),
            ..Network::default()
        },
        jar,
    )
}

fn cookie_of(heads: &crate::stream::tests::Heads, request: usize) -> Option<String> {
    heads.lock().unwrap()[request]
        .lines()
        .find(|l| l.to_lowercase().starts_with("cookie:"))
        .map(|l| l[7..].trim().to_string())
}

#[tokio::test]
async fn cookies_from_one_response_are_sent_on_the_next_request() {
    let (port, heads) = cookie_server().await;
    let (net, jar) = with_jar();
    fetch(format!("http://127.0.0.1:{port}/login"), &net)
        .await
        .unwrap();
    fetch(format!("http://127.0.0.1:{port}/orders"), &net)
        .await
        .unwrap();
    assert_eq!(cookie_of(&heads, 0), None);
    assert_eq!(cookie_of(&heads, 1).as_deref(), Some("sid=abc123"));
    assert_eq!(jar.list()[0].name, "sid");
}

#[tokio::test]
async fn a_request_can_turn_cookies_off() {
    let (port, heads) = cookie_server().await;
    let (net, jar) = with_jar();
    let mut login = get(format!("http://127.0.0.1:{port}/login"));
    login.settings.cookies = Some(false);
    http::send_with(&PathBuf::new(), &login, &net)
        .await
        .unwrap();
    assert!(jar.list().is_empty(), "it shouldn't have stored the cookie");
    jar.store(
        &reqwest::Url::parse(&format!("http://127.0.0.1:{port}/")).unwrap(),
        ["kept=1"],
    );
    let mut next = get(format!("http://127.0.0.1:{port}/orders"));
    next.settings.cookies = Some(false);
    http::send_with(&PathBuf::new(), &next, &net).await.unwrap();
    assert_eq!(cookie_of(&heads, 1), None);
}

#[tokio::test]
async fn without_a_jar_nothing_is_kept() {
    let (port, heads) = cookie_server().await;
    fetch(
        format!("http://127.0.0.1:{port}/login"),
        &Network::default(),
    )
    .await
    .unwrap();
    fetch(
        format!("http://127.0.0.1:{port}/orders"),
        &Network::default(),
    )
    .await
    .unwrap();
    assert_eq!(cookie_of(&heads, 1), None);
}

#[tokio::test]
async fn a_cookie_header_written_by_hand_is_left_alone() {
    let (port, heads) = cookie_server().await;
    let (net, jar) = with_jar();
    jar.store(
        &reqwest::Url::parse(&format!("http://127.0.0.1:{port}/")).unwrap(),
        ["jar=1"],
    );
    let mut request = get(format!("http://127.0.0.1:{port}/orders"));
    request.headers = vec![Param {
        name: "Cookie".into(),
        value: "manual=1".into(),
        ..Param::default()
    }];
    http::send_with(&PathBuf::new(), &request, &net)
        .await
        .unwrap();
    assert_eq!(cookie_of(&heads, 0).as_deref(), Some("manual=1"));
}

// ---- WebSockets ----
fn ws_request(port: u16) -> HttpRequest {
    HttpRequest {
        kind: RequestKind::Ws,
        method: "GET".into(),
        url: format!("wss://127.0.0.1:{port}/live"),
        ..HttpRequest::default()
    }
}

async fn ws_connect(
    request: HttpRequest,
    net: Network,
) -> (Session, Result<crate::stream::Handshake, String>) {
    let session = Session::new(RequestKind::Ws, tokio::runtime::Handle::current());
    let result = session
        .connect_with(PathBuf::new(), request, Arc::new(net))
        .await;
    (session, result)
}

async fn first(session: &Session) -> String {
    match session.recv(Duration::from_secs(5)).await {
        Recv::Message(m) => m.data,
        _ => panic!("no message"),
    }
}

#[tokio::test]
async fn a_secure_websocket_needs_a_trusted_certificate() {
    let authority = ca("Corp CA");
    let port = wss_server(&issue(&authority, false), None).await;
    let (_, result) = ws_connect(ws_request(port), Network::default()).await;
    assert!(result.is_err(), "an unknown authority should be refused");

    let files = Files::new();
    let net = network(trusting(&files, &authority));
    let (session, result) = ws_connect(ws_request(port), net).await;
    assert_eq!(result.unwrap().status, 101);
    assert_eq!(first(&session).await, "hello");
    session.send("hi".into()).unwrap();
    assert_eq!(first(&session).await, "echo:hi");
    session.disconnect();
}

#[tokio::test]
async fn a_secure_websocket_can_skip_verification() {
    let port = wss_server(&issue(&ca("Unknown"), false), None).await;
    let mut request = ws_request(port);
    request.settings.verify_tls = Some(false);
    let (session, result) = ws_connect(request, Network::default()).await;
    assert!(result.is_ok(), "{result:?}");
    session.disconnect();
}

#[tokio::test]
async fn a_secure_websocket_can_use_a_client_certificate() {
    let authority = ca("Corp CA");
    let port = wss_server(&issue(&authority, false), Some(&authority)).await;
    let client = issue(&authority, true);
    let files = Files::new();

    let (_, result) = ws_connect(ws_request(port), network(trusting(&files, &authority))).await;
    assert!(result.is_err(), "the server needs a client certificate");

    let mut settings = trusting(&files, &authority);
    settings.client_certs = vec![ClientCert {
        host: "127.0.0.1".into(),
        cert: files.write("client.pem", &client.cert_pem),
        key: files.write("client.key", &client.key_pem),
    }];
    let (session, result) = ws_connect(ws_request(port), network(settings)).await;
    assert!(result.is_ok(), "{result:?}");
    session.disconnect();
}

/// A WebSocket server that sets a cookie in its handshake and records the cookie it was sent.
async fn cookie_ws_server() -> (u16, Arc<std::sync::Mutex<Vec<Option<String>>>>) {
    use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen: Arc<std::sync::Mutex<Vec<Option<String>>>> = Arc::default();
    let log = seen.clone();
    tokio::spawn(async move {
        loop {
            let Ok((tcp, _)) = listener.accept().await else {
                return;
            };
            let log = log.clone();
            tokio::spawn(async move {
                let callback = |req: &Request, mut resp: Response| {
                    let cookie = req
                        .headers()
                        .get("cookie")
                        .and_then(|v| v.to_str().ok())
                        .map(String::from);
                    log.lock().unwrap().push(cookie);
                    resp.headers_mut()
                        .append("set-cookie", "fromws=1; Path=/".parse().unwrap());
                    Ok(resp)
                };
                let Ok(mut ws) = tokio_tungstenite::accept_hdr_async(tcp, callback).await else {
                    return;
                };
                while let Some(Ok(_)) = ws.next().await {}
            });
        }
    });
    (port, seen)
}

#[tokio::test]
async fn websocket_handshakes_send_and_store_cookies() {
    let (port, seen) = cookie_ws_server().await;
    let (net, jar) = with_jar();
    let origin = reqwest::Url::parse(&format!("http://127.0.0.1:{port}/")).unwrap();
    jar.store(&origin, ["sid=abc"]);
    let mut request = ws_request(port);
    request.url = format!("ws://127.0.0.1:{port}/live");

    let (session, result) = ws_connect(request.clone(), net.clone()).await;
    result.unwrap();
    session.disconnect();
    assert_eq!(seen.lock().unwrap()[0].as_deref(), Some("sid=abc"));
    assert!(
        jar.list().iter().any(|c| c.name == "fromws"),
        "the cookie it set should be kept"
    );

    // Turned off for the request, it neither sends nor stores.
    jar.clear();
    jar.store(&origin, ["sid=abc"]);
    request.settings.cookies = Some(false);
    let (session, result) = ws_connect(request, net).await;
    result.unwrap();
    session.disconnect();
    assert_eq!(seen.lock().unwrap()[1], None);
    assert!(!jar.list().iter().any(|c| c.name == "fromws"));
}

#[tokio::test]
async fn a_custom_proxy_is_noted_for_websockets_which_cannot_use_it() {
    let (port, _) = crate::stream::tests::ws_server().await;
    let mut request = ws_request(port);
    request.url = format!("ws://127.0.0.1:{port}/live");
    let net = network(through("http://127.0.0.1:9"));
    let (session, result) = ws_connect(request, net).await;
    result.unwrap();
    let notes: Vec<_> = session
        .snapshot()
        .events
        .into_iter()
        .filter(|e| e.kind == EventKind::Info)
        .map(|e| e.data)
        .collect();
    assert!(
        notes
            .iter()
            .any(|n| n.contains("proxy settings aren't used")),
        "{notes:?}"
    );
    session.disconnect();
}
