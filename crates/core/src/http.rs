//! Sending HTTP requests.
//!
//! [`send`] expects a request that has already been through [`crate::vars::Context::prepare`]:
//! inherited headers and auth applied, and variables substituted.

use std::{
    path::Path,
    time::{Duration, Instant, SystemTime},
};

use reqwest::{
    Method,
    header::{AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue},
    multipart, redirect,
};
use serde::Serialize;
use ts_rs::TS;

use crate::{
    model::{Auth, Body, BodyType, HttpRequest, Param},
    network::Network,
};

/// Bodies larger than this are cut short for display.
const DISPLAY_LIMIT: usize = 2 * 1024 * 1024;
/// We stop downloading altogether past this.
const DOWNLOAD_LIMIT: usize = 100 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export, export_to = "../../../src/lib/bindings/")]
#[serde(rename_all = "camelCase")]
pub struct HttpResponse {
    pub status: u16,
    pub status_text: String,
    pub headers: Vec<(String, String)>,
    pub duration_ms: u32,
    pub size: u32,
    pub body: String,
    pub truncated: bool,
    pub binary: bool,
}

fn enabled(params: &[Param]) -> impl Iterator<Item = &Param> {
    params.iter().filter(|p| !p.disabled)
}

pub(crate) fn parse_duration(s: &str) -> Result<Duration, String> {
    let split = s.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(s.len());
    let (number, unit) = s.split_at(split);
    let scale = match unit {
        "ms" => 0.001,
        "s" | "" => 1.0,
        "m" => 60.0,
        _ => return Err(format!("`{s}` isn't a valid timeout. Try 500ms, 10s or 2m")),
    };
    number
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|n| *n > 0.0)
        .and_then(|n| Duration::try_from_secs_f64(n * scale).ok())
        .ok_or_else(|| format!("`{s}` isn't a valid timeout. Try 500ms, 10s or 2m"))
}

pub(crate) fn describe(e: reqwest::Error) -> String {
    if e.is_timeout() {
        return "the request timed out".into();
    }
    // The URL may contain a secret, such as an API key in the query string.
    let e = e.without_url();
    // reqwest's own message is generic; the useful part is in the source chain.
    let mut out = e.to_string();
    let mut source = std::error::Error::source(&e);
    while let Some(s) = source {
        out += &format!("\n  {s}");
        source = s.source();
    }
    out
}

async fn read_file(root: &Path, path: &str) -> Result<Vec<u8>, String> {
    let full = root.join(path);
    std::fs::read(&full).map_err(|e| format!("couldn't read {}: {e}", full.display()))
}

fn header_value(name: &str, value: &str) -> Result<HeaderValue, String> {
    let mut v = HeaderValue::from_str(value).map_err(|_| {
        format!("the value of header `{name}` contains characters that can't be sent")
    })?;
    v.set_sensitive(true);
    Ok(v)
}

/// Adds the headers or query parameters for every auth type except SigV4, which has to
/// sign the finished request.
fn apply_auth(auth: &Auth, url: &mut reqwest::Url, headers: &mut HeaderMap) -> Result<(), String> {
    match auth.kind.as_str() {
        "basic" => {
            use base64::Engine;
            let pair = format!("{}:{}", auth.get("username"), auth.get("password"));
            let encoded = base64::engine::general_purpose::STANDARD.encode(pair);
            headers.insert(
                AUTHORIZATION,
                header_value("Authorization", &format!("Basic {encoded}"))?,
            );
        }
        "bearer" => {
            let value = format!("Bearer {}", auth.get("token"));
            headers.insert(AUTHORIZATION, header_value("Authorization", &value)?);
        }
        "apikey" => {
            let key = auth.get("key");
            if key.is_empty() {
                return Err("API key auth needs a key name".into());
            }
            if auth.get("in") == "query" {
                url.query_pairs_mut().append_pair(key, auth.get("value"));
            } else {
                let name = HeaderName::from_bytes(key.as_bytes())
                    .map_err(|_| format!("`{key}` isn't a valid header name"))?;
                headers.insert(name, header_value(key, auth.get("value"))?);
            }
        }
        "awsv4" => {}
        other => return Err(format!("`{other}` auth isn't supported yet")),
    }
    Ok(())
}

fn sign_aws(auth: &Auth, request: &mut reqwest::Request, time: SystemTime) -> Result<(), String> {
    use aws_credential_types::Credentials;
    use aws_sigv4::http_request::{
        PayloadChecksumKind, PercentEncodingMode, SignableBody, SignableRequest, SigningSettings,
        UriPathNormalizationMode, sign,
    };
    use aws_sigv4::sign::v4;

    for required in ["accessKey", "secretKey", "region", "service"] {
        if auth.get(required).is_empty() {
            return Err(format!("AWS auth needs a value for `{required}`"));
        }
    }
    let token = Some(auth.get("sessionToken")).filter(|t| !t.is_empty());
    let identity = Credentials::new(
        auth.get("accessKey"),
        auth.get("secretKey"),
        token.map(String::from),
        None,
        "fetchferret",
    )
    .into();
    let mut settings = SigningSettings::default();
    if auth.get("service") == "s3" {
        settings.payload_checksum_kind = PayloadChecksumKind::XAmzSha256;
        settings.percent_encoding_mode = PercentEncodingMode::Single;
        settings.uri_path_normalization_mode = UriPathNormalizationMode::Disabled;
    }
    let failed = |e: &dyn std::fmt::Display| format!("couldn't sign the request: {e}");
    let params = v4::SigningParams::builder()
        .identity(&identity)
        .region(auth.get("region"))
        .name(auth.get("service"))
        .time(time)
        .settings(settings)
        .build()
        .map_err(|e| failed(&e))?
        .into();

    let body = match request.body() {
        None => &[][..],
        Some(b) => b
            .as_bytes()
            .ok_or("AWS auth can't be used with a multipart body yet")?,
    };
    let headers: Vec<(&str, &str)> = request
        .headers()
        .iter()
        .map(|(k, v)| Ok((k.as_str(), v.to_str().map_err(|e| failed(&e))?)))
        .collect::<Result<_, String>>()?;
    let signable = SignableRequest::new(
        request.method().as_str(),
        request.url().as_str(),
        headers.into_iter(),
        SignableBody::Bytes(body),
    )
    .map_err(|e| failed(&e))?;
    let (instructions, _) = sign(signable, &params)
        .map_err(|e| failed(&e))?
        .into_parts();
    let (new_headers, _) = instructions.into_parts();
    for header in new_headers {
        let mut value = HeaderValue::from_str(header.value()).map_err(|e| failed(&e))?;
        value.set_sensitive(true);
        request
            .headers_mut()
            .insert(HeaderName::from_static(header.name()), value);
    }
    Ok(())
}

fn redirect_policy(req: &HttpRequest) -> redirect::Policy {
    if !req.settings.follow_redirects.unwrap_or(true) {
        return redirect::Policy::none();
    }
    // reqwest drops `Authorization` when redirected to another origin, but it has no way of
    // knowing that an API key header or an AWS session token is a credential too.
    let custom_credentials = req
        .auth
        .as_ref()
        .is_some_and(|a| a.kind == "awsv4" || (a.kind == "apikey" && a.get("in") != "query"));
    if !custom_credentials {
        return redirect::Policy::limited(10);
    }
    redirect::Policy::custom(|attempt| {
        let same_origin = attempt
            .previous()
            .first()
            .is_some_and(|first| first.origin() == attempt.url().origin());
        if !same_origin {
            attempt.stop()
        } else if attempt.previous().len() > 10 {
            attempt.error("too many redirects")
        } else {
            attempt.follow()
        }
    })
}

/// The URL and headers a request goes out with: query parameters added, auth applied. Used by
/// every kind of request, so that they can't disagree about what a request means.
pub(crate) fn target(req: &HttpRequest) -> Result<(reqwest::Url, HeaderMap), String> {
    let mut url = reqwest::Url::parse(&req.url)
        .map_err(|e| format!("`{}` isn't a valid URL: {e}", req.url))?;
    if enabled(&req.query).next().is_some() {
        url.query_pairs_mut()
            .extend_pairs(enabled(&req.query).map(|p| (&p.name, &p.value)));
    }

    let mut headers = HeaderMap::new();
    for p in enabled(&req.headers) {
        let name = HeaderName::from_bytes(p.name.as_bytes())
            .map_err(|_| format!("`{}` isn't a valid header name", p.name))?;
        let value = HeaderValue::from_str(&p.value).map_err(|_| {
            format!(
                "the value of header `{}` contains characters that can't be sent",
                p.name
            )
        })?;
        headers.append(name, value);
    }

    if let Some(auth) = &req.auth {
        apply_auth(auth, &mut url, &mut headers)?;
    }
    Ok((url, headers))
}

pub(crate) fn timeout(req: &HttpRequest) -> Result<Duration, String> {
    Ok(req
        .settings
        .timeout
        .as_deref()
        .map(parse_duration)
        .transpose()?
        .unwrap_or(Duration::from_secs(30)))
}

/// Builds the client and the finished, signed request. With `streaming`, the timeout covers
/// connecting and waiting for the response to start, but not how long the body goes on for.
pub(crate) async fn build(
    root: &Path,
    req: &HttpRequest,
    streaming: bool,
    network: &Network,
) -> Result<(reqwest::Client, reqwest::Request), String> {
    let method = Method::from_bytes(req.method.as_bytes())
        .map_err(|_| format!("`{}` isn't a valid HTTP method", req.method))?;
    let timeout = timeout(req)?;
    let mut client = reqwest::Client::builder()
        .user_agent(concat!("FetchFerret/", env!("CARGO_PKG_VERSION")))
        .redirect(redirect_policy(req))
        .tls_danger_accept_invalid_certs(!req.settings.verify_tls.unwrap_or(true));
    client = if streaming {
        client.connect_timeout(timeout)
    } else {
        client.timeout(timeout)
    };
    let (url, mut headers) = target(req)?;
    let client = network
        .configure(
            client,
            url.host_str().unwrap_or_default(),
            req.settings.cookies.unwrap_or(true),
        )?
        .build()
        .map_err(describe)?;

    let mut builder = client.request(method, url);
    if let Some(Body {
        kind,
        content,
        fields,
    }) = &req.body
    {
        let mut default_type = |t: &'static str| {
            headers
                .entry(CONTENT_TYPE)
                .or_insert(HeaderValue::from_static(t));
        };
        builder = match kind {
            BodyType::Json => {
                default_type("application/json");
                builder.body(content.clone())
            }
            BodyType::Text => {
                default_type("text/plain; charset=utf-8");
                builder.body(content.clone())
            }
            BodyType::Xml => {
                default_type("application/xml");
                builder.body(content.clone())
            }
            BodyType::File => {
                default_type("application/octet-stream");
                builder.body(read_file(root, content).await?)
            }
            BodyType::Form => {
                default_type("application/x-www-form-urlencoded");
                let mut form = reqwest::Url::parse("http://form").expect("static URL");
                form.query_pairs_mut()
                    .extend_pairs(enabled(fields).map(|p| (&p.name, &p.value)));
                builder.body(form.query().unwrap_or_default().to_string())
            }
            BodyType::Multipart => {
                // The boundary is generated, so a hand-written Content-Type would be wrong.
                headers.remove(CONTENT_TYPE);
                let mut form = multipart::Form::new();
                for p in enabled(fields) {
                    form = if p.file {
                        let name = Path::new(&p.value)
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .into_owned();
                        form.part(
                            p.name.clone(),
                            multipart::Part::bytes(read_file(root, &p.value).await?)
                                .file_name(name),
                        )
                    } else {
                        form.text(p.name.clone(), p.value.clone())
                    };
                }
                builder.multipart(form)
            }
        };
    }

    let mut request = builder.headers(headers).build().map_err(describe)?;
    if let Some(auth) = req.auth.as_ref().filter(|a| a.kind == "awsv4") {
        sign_aws(auth, &mut request, SystemTime::now())?;
    }
    Ok((client, request))
}

pub async fn send(root: &Path, req: &HttpRequest) -> Result<HttpResponse, String> {
    send_with(root, req, &Network::default()).await
}

pub async fn send_with(
    root: &Path,
    req: &HttpRequest,
    network: &Network,
) -> Result<HttpResponse, String> {
    let (client, request) = build(root, req, false, network).await?;
    let started = Instant::now();
    let mut response = client.execute(request).await.map_err(describe)?;
    let status = response.status();
    let response_headers = response
        .headers()
        .iter()
        .map(|(k, v)| {
            (
                k.to_string(),
                String::from_utf8_lossy(v.as_bytes()).into_owned(),
            )
        })
        .collect();
    let mut kept = Vec::new();
    let mut size = 0usize;
    while let Some(chunk) = response.chunk().await.map_err(describe)? {
        size += chunk.len();
        if size > DOWNLOAD_LIMIT {
            return Err("the response is larger than 100 MB, so the download was stopped".into());
        }
        let room = DISPLAY_LIMIT - kept.len();
        kept.extend_from_slice(&chunk[..chunk.len().min(room)]);
    }
    let truncated = size > kept.len();
    let binary = match std::str::from_utf8(&kept) {
        Ok(s) => s.contains('\0'),
        // A multi-byte character cut in half by truncation doesn't make it binary.
        Err(e) => !(truncated && e.error_len().is_none()),
    };
    Ok(HttpResponse {
        status: status.as_u16(),
        status_text: status.canonical_reason().unwrap_or_default().into(),
        headers: response_headers,
        duration_ms: started.elapsed().as_millis() as u32,
        size: size as u32,
        body: if binary {
            String::new()
        } else {
            String::from_utf8_lossy(&kept).into_owned()
        },
        truncated,
        binary,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Settings;
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::mpsc,
    };

    /// Serves one canned response, and hands back the raw request it received.
    fn serve(response: Vec<u8>, delay: Duration) -> (String, mpsc::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            s.set_read_timeout(Some(Duration::from_millis(250)))
                .unwrap();
            let (mut got, mut buf) = (vec![], [0u8; 4096]);
            while let Ok(n @ 1..) = s.read(&mut buf) {
                got.extend_from_slice(&buf[..n]);
            }
            tx.send(String::from_utf8_lossy(&got).into_owned()).ok();
            std::thread::sleep(delay);
            s.write_all(&response).ok();
        });
        (url, rx)
    }
    fn ok() -> Vec<u8> {
        b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nhi".to_vec()
    }
    fn p(name: &str, value: &str) -> Param {
        Param {
            name: name.into(),
            value: value.into(),
            ..Param::default()
        }
    }
    fn get(url: &str) -> HttpRequest {
        HttpRequest {
            method: "GET".into(),
            url: url.into(),
            ..Default::default()
        }
    }
    async fn go(req: &HttpRequest) -> Result<HttpResponse, String> {
        send(Path::new("."), req).await
    }

    #[tokio::test]
    async fn sends_query_and_headers_but_not_disabled_ones() {
        let (url, sent) = serve(ok(), Duration::ZERO);
        let mut req = get(&format!("{url}/orders?a=1"));
        req.query = vec![
            p("tag", "one two"),
            Param {
                disabled: true,
                ..p("off", "x")
            },
        ];
        req.headers = vec![
            p("X-Yes", "1"),
            Param {
                disabled: true,
                ..p("X-No", "1")
            },
        ];
        let res = go(&req).await.unwrap();
        assert_eq!((res.status, res.body.as_str()), (200, "hi"));
        let raw = sent.recv().unwrap();
        assert!(
            raw.starts_with("GET /orders?a=1&tag=one+two HTTP/1.1"),
            "{raw}"
        );
        assert!(raw.contains("x-yes: 1") && !raw.contains("x-no"));
    }

    #[tokio::test]
    async fn json_body_gets_a_content_type() {
        let (url, sent) = serve(ok(), Duration::ZERO);
        let req = HttpRequest {
            method: "POST".into(),
            body: Some(Body {
                kind: BodyType::Json,
                content: "{}".into(),
                fields: vec![],
            }),
            ..get(&url)
        };
        go(&req).await.unwrap();
        let raw = sent.recv().unwrap();
        assert!(
            raw.contains("content-type: application/json") && raw.ends_with("{}"),
            "{raw}"
        );
    }

    #[tokio::test]
    async fn an_explicit_content_type_wins() {
        let (url, sent) = serve(ok(), Duration::ZERO);
        let req = HttpRequest {
            headers: vec![p("Content-Type", "application/vnd.api+json")],
            body: Some(Body {
                kind: BodyType::Json,
                content: "{}".into(),
                fields: vec![],
            }),
            ..get(&url)
        };
        go(&req).await.unwrap();
        let raw = sent.recv().unwrap();
        assert_eq!(raw.matches("content-type:").count(), 1);
        assert!(raw.contains("application/vnd.api+json"));
    }

    #[tokio::test]
    async fn form_body() {
        let (url, sent) = serve(ok(), Duration::ZERO);
        let req = HttpRequest {
            body: Some(Body {
                kind: BodyType::Form,
                content: String::new(),
                fields: vec![p("a", "1"), p("b", "x&y")],
            }),
            ..get(&url)
        };
        go(&req).await.unwrap();
        assert!(sent.recv().unwrap().ends_with("a=1&b=x%26y"));
    }

    #[tokio::test]
    async fn multipart_with_a_file() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("note.txt"), "from disk").unwrap();
        let (url, sent) = serve(ok(), Duration::ZERO);
        let req = HttpRequest {
            method: "POST".into(),
            body: Some(Body {
                kind: BodyType::Multipart,
                content: String::new(),
                fields: vec![Param {
                    file: true,
                    ..p("doc", "note.txt")
                }],
            }),
            ..get(&url)
        };
        send(dir.path(), &req).await.unwrap();
        let raw = sent.recv().unwrap();
        assert!(
            raw.contains("multipart/form-data; boundary=")
                && raw.contains("filename=\"note.txt\"")
                && raw.contains("from disk")
        );
    }

    #[tokio::test]
    async fn timeout_is_applied() {
        let (url, _sent) = serve(ok(), Duration::from_secs(3));
        let req = HttpRequest {
            settings: Settings {
                timeout: Some("600ms".into()),
                ..Default::default()
            },
            ..get(&url)
        };
        assert_eq!(go(&req).await.unwrap_err(), "the request timed out");
    }

    #[tokio::test]
    async fn redirects_can_be_turned_off() {
        let (url, _sent) = serve(b"HTTP/1.1 302 Found\r\nlocation: http://127.0.0.1:1/\r\ncontent-length: 0\r\nconnection: close\r\n\r\n".to_vec(), Duration::ZERO);
        let req = HttpRequest {
            settings: Settings {
                follow_redirects: Some(false),
                ..Default::default()
            },
            ..get(&url)
        };
        assert_eq!(go(&req).await.unwrap().status, 302);
    }

    #[tokio::test]
    async fn large_bodies_are_truncated_for_display() {
        let len = DISPLAY_LIMIT + 1000;
        let mut response =
            format!("HTTP/1.1 200 OK\r\ncontent-length: {len}\r\nconnection: close\r\n\r\n")
                .into_bytes();
        response.extend(std::iter::repeat_n(b'a', len));
        let (url, _sent) = serve(response, Duration::ZERO);
        let res = go(&get(&url)).await.unwrap();
        assert!(res.truncated && !res.binary);
        assert_eq!((res.size as usize, res.body.len()), (len, DISPLAY_LIMIT));
    }

    fn with_auth(url: &str, auth: Auth) -> HttpRequest {
        HttpRequest {
            auth: Some(auth),
            ..get(url)
        }
    }

    #[tokio::test]
    async fn basic_auth() {
        let (url, sent) = serve(ok(), Duration::ZERO);
        let auth = Auth::new(
            "basic",
            &[("username", "Aladdin"), ("password", "open sesame")],
        );
        go(&with_auth(&url, auth)).await.unwrap();
        assert!(
            sent.recv()
                .unwrap()
                .contains("authorization: Basic QWxhZGRpbjpvcGVuIHNlc2FtZQ==")
        );
    }

    #[tokio::test]
    async fn bearer_auth() {
        let (url, sent) = serve(ok(), Duration::ZERO);
        go(&with_auth(
            &url,
            Auth::new("bearer", &[("token", "abc123")]),
        ))
        .await
        .unwrap();
        assert!(
            sent.recv()
                .unwrap()
                .contains("authorization: Bearer abc123")
        );
    }

    #[tokio::test]
    async fn api_key_in_a_header() {
        let (url, sent) = serve(ok(), Duration::ZERO);
        let auth = Auth::new("apikey", &[("key", "X-Api-Key"), ("value", "k1")]);
        go(&with_auth(&url, auth)).await.unwrap();
        assert!(sent.recv().unwrap().contains("x-api-key: k1"));
    }

    #[tokio::test]
    async fn api_key_in_the_query() {
        let (url, sent) = serve(ok(), Duration::ZERO);
        let auth = Auth::new(
            "apikey",
            &[("key", "api_key"), ("value", "k1"), ("in", "query")],
        );
        go(&with_auth(&url, auth)).await.unwrap();
        assert!(sent.recv().unwrap().starts_with("GET /?api_key=k1 "));
    }

    #[tokio::test]
    async fn an_api_key_header_is_not_sent_to_another_origin_by_a_redirect() {
        let (elsewhere, leaked) = serve(ok(), Duration::ZERO);
        let redirect = format!(
            "HTTP/1.1 302 Found\r\nlocation: {elsewhere}/\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
        );
        let (url, _sent) = serve(redirect.into_bytes(), Duration::ZERO);
        let auth = Auth::new("apikey", &[("key", "X-Api-Key"), ("value", "k1")]);
        assert_eq!(go(&with_auth(&url, auth)).await.unwrap().status, 302);
        assert!(leaked.recv_timeout(Duration::from_millis(500)).is_err());
    }

    #[tokio::test]
    async fn an_unsupported_auth_type_is_not_sent_unauthenticated() {
        let err = go(&with_auth("http://127.0.0.1:1", Auth::new("oauth2", &[]))).await;
        assert_eq!(err.unwrap_err(), "`oauth2` auth isn't supported yet");
    }

    /// `get-vanilla` from AWS's published Signature Version 4 test suite.
    #[test]
    fn aws_signature_matches_the_official_test_vector() {
        let auth = Auth::new(
            "awsv4",
            &[
                ("accessKey", "AKIDEXAMPLE"),
                ("secretKey", "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY"),
                ("region", "us-east-1"),
                ("service", "service"),
            ],
        );
        let url = reqwest::Url::parse("https://example.amazonaws.com/").unwrap();
        let mut request = reqwest::Request::new(Method::GET, url);
        let time = SystemTime::UNIX_EPOCH + Duration::from_secs(1_440_938_160);
        sign_aws(&auth, &mut request, time).unwrap();
        assert_eq!(request.headers()["x-amz-date"], "20150830T123600Z");
        assert_eq!(
            request.headers()[AUTHORIZATION],
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20150830/us-east-1/service/aws4_request, SignedHeaders=host;x-amz-date, Signature=5fa00fa31553b73ebf1942676e86291e8372ff2a2260956d9b8aae1d763fbf31"
        );
    }

    #[test]
    fn durations() {
        assert_eq!(parse_duration("500ms").unwrap(), Duration::from_millis(500));
        assert_eq!(parse_duration("2m").unwrap(), Duration::from_secs(120));
        assert!(parse_duration("soon").is_err() && parse_duration("-1s").is_err());
    }
}
