//! Turns the words of a curl command into a request.

use crate::model::{Auth, Body, BodyType, HttpRequest, Param};

use super::{CurlImport, CurlShell, words};

/// Short options that take a value.
const SHORT_WITH_VALUE: &str = "AbcCdDeEFHKmoPQrtTuUwxXyYz";

/// Long options that take a value. Anything else is taken to be a flag.
const LONG_WITH_VALUE: &[&str] = &[
    "request",
    "header",
    "data",
    "data-raw",
    "data-binary",
    "data-ascii",
    "data-urlencode",
    "json",
    "form",
    "form-string",
    "user",
    "user-agent",
    "referer",
    "cookie",
    "cookie-jar",
    "max-time",
    "connect-timeout",
    "output",
    "upload-file",
    "proxy",
    "proxy-user",
    "proxy-header",
    "cert",
    "key",
    "cacert",
    "capath",
    "cert-type",
    "key-type",
    "pass",
    "resolve",
    "retry",
    "retry-delay",
    "retry-max-time",
    "url",
    "oauth2-bearer",
    "aws-sigv4",
    "write-out",
    "range",
    "limit-rate",
    "interface",
    "dump-header",
    "trace",
    "trace-ascii",
    "config",
    "request-target",
    "url-query",
    "unix-socket",
    "netrc-file",
    "pinnedpubkey",
    "ciphers",
    "tls13-ciphers",
    "noproxy",
    "speed-limit",
    "speed-time",
    "max-redirs",
    "max-filesize",
    "local-port",
    "keepalive-time",
    "happy-eyeballs-timeout-ms",
    "connect-to",
    "dns-servers",
    "doh-url",
    "expect100-timeout",
    "continue-at",
    "time-cond",
    "delegation",
    "service-name",
    "hostpubmd5",
    "mail-from",
    "mail-rcpt",
    "ftp-port",
    "quote",
    "krb",
    "login-options",
    "preproxy",
    "proxy-cacert",
    "proxy-cert",
    "proxy-key",
    "proxy-pass",
    "socks5",
    "stderr",
    "variable",
    "tls-max",
    "ech",
    "proto",
    "proto-default",
    "proto-redir",
    "referer",
    "alt-svc",
    "hsts",
    "etag-save",
    "etag-compare",
    "parallel-max",
    "rate",
    "ssl-reqd",
    "curves",
    "sasl-authzid",
];

/// Options that do nothing that matters here.
const HARMLESS_SHORT: &str = "sSvifN#0123456aBgjJlnpqRVZ4h6";
const HARMLESS_LONG: &[&str] = &[
    "silent",
    "show-error",
    "verbose",
    "include",
    "fail",
    "fail-with-body",
    "no-buffer",
    "globoff",
    "compressed",
    "http1.0",
    "http1.1",
    "http2",
    "http2-prior-knowledge",
    "http3",
    "tcp-nodelay",
    "tcp-fastopen",
    "no-keepalive",
    "path-as-is",
    "ssl-no-revoke",
    "tlsv1",
    "tlsv1.0",
    "tlsv1.1",
    "tlsv1.2",
    "tlsv1.3",
    "sslv2",
    "sslv3",
    "ipv4",
    "ipv6",
    "progress-bar",
    "no-progress-meter",
    "styled-output",
    "no-styled-output",
    "junk-session-cookies",
    "remote-time",
    "raw",
    "ssl",
    "ssl-allow-beast",
    "disable",
    "anyauth",
    "basic",
    "digest-disabled",
    "negotiate-disabled",
    "no-sessionid",
    "no-alpn",
    "no-npn",
    "tr-encoding",
    "xattr",
    "post301",
    "post302",
    "post303",
    "disallow-username-in-url",
    "suppress-connect-headers",
    "show-headers",
    "help",
    "version",
    "manual",
    "trace-time",
    "trace-ids",
    "remote-name",
    "remote-name-all",
    "create-dirs",
    "fail-early",
    "ignore-content-length",
    "mptcp",
    "haproxy-protocol",
    "retry-connrefused",
    "retry-all-errors",
];

struct Part {
    text: String,
    /// `@file`, which says to read the data from a file.
    file: bool,
}

#[derive(Default)]
struct Options {
    url: Option<String>,
    extra_urls: bool,
    method: Option<String>,
    headers: Vec<(String, String)>,
    data: Vec<Part>,
    forms: Vec<Param>,
    get: bool,
    head: bool,
    follow: bool,
    insecure: bool,
    user: Option<String>,
    bearer: Option<String>,
    aws: Option<String>,
    timeout: Option<String>,
    upload: Option<String>,
    json: bool,
    query: Vec<Param>,
    notes: Vec<String>,
}

impl Options {
    fn note(&mut self, text: String) {
        if !self.notes.contains(&text) {
            self.notes.push(text);
        }
    }

    fn header(&mut self, raw: &str) {
        match raw.split_once(':') {
            Some((name, value)) if !name.trim().is_empty() => {
                if value.trim().is_empty() {
                    self.note(format!(
                        "`-H '{}:'` removes a header curl would add. There's nothing to remove here, so it was ignored.",
                        name.trim()
                    ));
                } else {
                    self.headers
                        .push((name.trim().to_string(), value.trim().to_string()));
                }
            }
            _ => match raw.strip_suffix(';') {
                // `Name;` sends the header with no value.
                Some(name) if !name.trim().is_empty() => {
                    self.headers.push((name.trim().to_string(), String::new()))
                }
                _ => self.note(format!(
                    "The header `{raw}` isn't `Name: value`, so it was ignored."
                )),
            },
        }
    }

    fn apply(&mut self, name: &str, value: Option<String>) {
        let v = value.unwrap_or_default();
        match name {
            "-X" | "request" => self.method = Some(v.to_uppercase()),
            "-H" | "header" => self.header(&v),
            "-d" | "data" | "data-ascii" | "data-binary" => self.data_part(&v, true),
            "data-raw" => self.data_part(&v, false),
            "data-urlencode" => self.urlencode(&v),
            "json" => {
                self.json = true;
                self.data_part(&v, true);
            }
            "-F" | "form" => self.form(&v, false),
            "form-string" => self.form(&v, true),
            "-u" | "user" => self.user = Some(v),
            "oauth2-bearer" => self.bearer = Some(v),
            "aws-sigv4" => self.aws = Some(v),
            "-A" | "user-agent" => self.headers.push(("User-Agent".into(), v)),
            "-e" | "referer" => self.headers.push(("Referer".into(), v)),
            "-r" | "range" => self.headers.push(("Range".into(), format!("bytes={v}"))),
            "-b" | "cookie" => {
                if v.contains('=') {
                    self.headers.push(("Cookie".into(), v));
                } else {
                    self.note(format!(
                        "`-b {v}` reads cookies from a file, which isn't supported. FetchFerret keeps its own cookie jar."
                    ));
                }
            }
            "-m" | "max-time" => match v.trim().parse::<f64>() {
                Ok(s) if s > 0.0 => {
                    self.timeout = Some(if s.fract() == 0.0 {
                        format!("{}s", s as u64)
                    } else {
                        format!("{}ms", (s * 1000.0).round() as u64)
                    })
                }
                _ => self.note(format!("`--max-time {v}` isn't a number of seconds, so it was ignored.")),
            },
            "-I" | "head" => self.head = true,
            "-G" | "get" => self.get = true,
            "-L" | "location" | "location-trusted" => self.follow = true,
            "-k" | "insecure" => self.insecure = true,
            "-T" | "upload-file" => self.upload = Some(v),
            "url" => self.set_url(v),
            "url-query" => {
                let (n, val) = v.split_once('=').unwrap_or((&v, ""));
                self.query.push(Param {
                    name: n.to_string(),
                    value: val.to_string(),
                    ..Param::default()
                });
            }
            "-x" | "proxy" | "preproxy" => self.note(
                "The proxy was ignored. Proxies are set once for the whole app, in Settings.".into(),
            ),
            "-E" | "cert" | "key" | "cacert" | "capath" | "cert-type" | "key-type" | "pass" => {
                self.note(
                    "Certificate options were ignored. Certificates are set once for the whole app, in Settings."
                        .into(),
                )
            }
            "connect-timeout" => self.note("`--connect-timeout` was ignored. Use the request's timeout.".into()),
            "-o" | "output" | "-O" | "-D" | "dump-header" | "-c" | "cookie-jar" | "-w" | "write-out" => {
                self.note(format!("`{}` was ignored. Responses are shown in the app.", dash(name)))
            }
            other if is_harmless(other) => {}
            other => self.note(format!("`{}` isn't supported, so it was ignored.", dash(other))),
        }
    }

    fn set_url(&mut self, v: String) {
        if self.url.is_some() {
            self.extra_urls = true;
        } else {
            self.url = Some(v);
        }
    }

    fn data_part(&mut self, v: &str, at_means_file: bool) {
        match v.strip_prefix('@').filter(|_| at_means_file) {
            Some(path) => self.data.push(Part {
                text: path.to_string(),
                file: true,
            }),
            None => self.data.push(Part {
                text: v.to_string(),
                file: false,
            }),
        }
    }

    /// `--data-urlencode`: `content`, `=content`, `name=content`, `@file` or `name@file`.
    fn urlencode(&mut self, v: &str) {
        let (name, content) = match (v.find('='), v.find('@')) {
            (Some(eq), at) if at.is_none_or(|a| eq < a) => (Some(&v[..eq]), &v[eq + 1..]),
            (_, Some(at)) => {
                self.note(
                    "`--data-urlencode` with a file isn't supported, so it was ignored.".into(),
                );
                let _ = at;
                return;
            }
            _ => (None, v),
        };
        let text = match name {
            Some(n) if !n.is_empty() => format!("{n}={}", encode_form(content)),
            _ => encode_form(content),
        };
        self.data.push(Part { text, file: false });
    }

    /// `-F`: `name=value`, `name=@file`, `name=<file`, with optional `;type=` and `;filename=`.
    fn form(&mut self, v: &str, literal: bool) {
        let Some((name, rest)) = v.split_once('=') else {
            self.note(format!(
                "The form field `{v}` has no `=`, so it was ignored."
            ));
            return;
        };
        let mut value = rest.to_string();
        if !literal {
            for extra in [";type=", ";filename=", ";headers="] {
                if let Some(at) = value.find(extra) {
                    let dropped = value.split_off(at);
                    self.note(format!(
                        "`{}` on the field `{name}` was ignored.",
                        dropped.trim_start_matches(';')
                    ));
                }
            }
        }
        let path = value
            .strip_prefix('@')
            .or_else(|| value.strip_prefix('<'))
            .filter(|_| !literal);
        self.forms.push(match path {
            Some(path) => Param {
                name: name.to_string(),
                value: path.to_string(),
                file: true,
                ..Param::default()
            },
            None => Param {
                name: name.to_string(),
                value,
                ..Param::default()
            },
        });
    }
}

fn dash(name: &str) -> String {
    if name.starts_with('-') {
        name.to_string()
    } else {
        format!("--{name}")
    }
}

fn is_harmless(name: &str) -> bool {
    match name.strip_prefix('-') {
        Some(short) => short.len() == 1 && HARMLESS_SHORT.contains(short),
        None => HARMLESS_LONG.contains(&name) || name.starts_with("no-"),
    }
}

fn encode_form(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Takes `%XX` and `+` back to what they stand for.
fn decode_form(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len()
                && b[i + 1].is_ascii_hexdigit()
                && b[i + 2].is_ascii_hexdigit() =>
            {
                out.push(u8::from_str_radix(&s[i + 1..i + 3], 16).unwrap());
                i += 2;
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn pairs(text: &str) -> Vec<Param> {
    text.split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (n, v) = p.split_once('=').unwrap_or((p, ""));
            Param {
                name: decode_form(n),
                value: decode_form(v),
                ..Param::default()
            }
        })
        .collect()
}

pub fn import(text: &str, shell: Option<CurlShell>) -> Result<CurlImport, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("paste a curl command".into());
    }
    let shell = shell.unwrap_or_else(|| words::detect(text));
    let split = words::split(text, shell)?;
    let mut words = split.words.into_iter();

    // A prompt that was copied along with the command.
    let first = words.next().unwrap_or_default();
    let first = if matches!(first.as_str(), "$" | ">" | "PS>") {
        words.next().unwrap_or_default()
    } else {
        first
    };
    let program = first
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .to_lowercase();
    if program != "curl" && program != "curl.exe" {
        return Err("that doesn't look like a curl command. It should start with `curl`".into());
    }

    let mut o = Options::default();
    let mut rest: Vec<String> = words.collect();
    rest.reverse();
    let mut only_urls = false;
    while let Some(word) = rest.pop() {
        if only_urls || word == "-" || !word.starts_with('-') {
            o.set_url(word);
            continue;
        }
        if word == "--" {
            only_urls = true;
            continue;
        }
        if let Some(long) = word.strip_prefix("--") {
            // `--header=value` isn't curl, but is easy to ask for by mistake. Not supported.
            let wants = LONG_WITH_VALUE.contains(&long);
            if wants {
                match rest.pop() {
                    Some(v) => o.apply(long, Some(v)),
                    None => o.note(format!("`--{long}` has no value, so it was ignored.")),
                }
            } else {
                o.apply(long, None);
            }
            continue;
        }
        // One or more short options in a row: `-sSL`, `-XPOST`, `-H'a: b'`.
        let letters: Vec<char> = word[1..].chars().collect();
        let mut i = 0;
        while i < letters.len() {
            let letter = letters[i];
            let option = format!("-{letter}");
            if SHORT_WITH_VALUE.contains(letter) {
                let attached: String = letters[i + 1..].iter().collect();
                let value = if attached.is_empty() {
                    rest.pop()
                } else {
                    Some(attached)
                };
                match value {
                    Some(v) => o.apply(&option, Some(v)),
                    None => o.note(format!("`{option}` has no value, so it was ignored.")),
                }
                break;
            }
            o.apply(&option, None);
            i += 1;
        }
    }

    let mut notes = split.notes;
    if !split.variables.is_empty() {
        notes.push(format!(
            "{} became {}. Give {} a value in Variables, and make anything secret a secret.",
            if split.variables.len() == 1 {
                "A shell variable"
            } else {
                "CurlShell variables"
            },
            split
                .variables
                .iter()
                .map(|v| format!("{{{{{v}}}}}"))
                .collect::<Vec<_>>()
                .join(", "),
            if split.variables.len() == 1 {
                "it"
            } else {
                "them"
            },
        ));
    }

    let mut request = build(o, &mut notes)?;
    request.method = request.method.to_uppercase();
    Ok(CurlImport {
        request,
        notes,
        shell,
    })
}

fn build(mut o: Options, notes: &mut Vec<String>) -> Result<HttpRequest, String> {
    let Some(mut url) = o.url.take() else {
        return Err("there's no URL in that command".into());
    };
    if o.extra_urls {
        notes.push("Only the first URL was used.".into());
    }
    if !url.contains("://") {
        // curl assumes http.
        url = format!("http://{}", url.trim_start_matches("//"));
    }

    let mut req = HttpRequest {
        url,
        ..HttpRequest::default()
    };
    let mut headers: Vec<(String, String)> = std::mem::take(&mut o.headers);

    // Headers the client sets for itself, which would only get in the way.
    headers.retain(|(name, _)| {
        let drop = [
            "accept-encoding",
            "content-length",
            "host",
            "connection",
            "expect",
        ]
        .contains(&name.to_lowercase().as_str());
        if drop {
            notes.push(format!(
                "The `{name}` header was left out. FetchFerret sets it itself."
            ));
        }
        !drop
    });
    let content_type = headers
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case("content-type"))
        .map(|(_, v)| v.to_lowercase());
    if headers
        .iter()
        .any(|(n, v)| n.eq_ignore_ascii_case("accept") && v.contains("text/event-stream"))
    {
        notes.push("This asks for server-sent events. Choose + New request > Server-sent events to see them as they arrive.".into());
    }

    let uploading = o.upload.is_some();
    let body_in_query = o.get && !o.data.is_empty();

    // The body.
    if body_in_query {
        for part in std::mem::take(&mut o.data) {
            if part.file {
                notes
                    .push("`-G` with a data file isn't supported, so the file was ignored.".into());
            } else {
                req.query.extend(pairs(&part.text));
            }
        }
    } else if !o.forms.is_empty() {
        req.body = Some(Body {
            kind: BodyType::Multipart,
            content: String::new(),
            fields: std::mem::take(&mut o.forms),
        });
        // The boundary is added with the Content-Type, so one written by hand would clash.
        headers.retain(|(n, _)| !n.eq_ignore_ascii_case("content-type"));
        if !o.data.is_empty() {
            notes.push(
                "Form fields and data can't be sent together, so the data was ignored.".into(),
            );
        }
    } else if let Some(path) = o.upload.take() {
        req.body = Some(Body {
            kind: BodyType::File,
            content: path,
            fields: vec![],
        });
        notes.push(
            "A file body is read from its path, which is relative to the project folder.".into(),
        );
    } else if !o.data.is_empty() {
        let only_file = o.data.len() == 1 && o.data[0].file;
        if only_file {
            let path = o.data.remove(0).text;
            req.body = Some(Body {
                kind: BodyType::File,
                content: path,
                fields: vec![],
            });
            notes.push(
                "A file body is read from its path, which is relative to the project folder."
                    .into(),
            );
        } else {
            if o.data.iter().any(|p| p.file) {
                notes.push(
                    "A data file mixed with other data isn't supported, so the file was ignored."
                        .into(),
                );
            }
            let joined = o
                .data
                .iter()
                .filter(|p| !p.file)
                .map(|p| p.text.as_str())
                .collect::<Vec<_>>()
                .join("&");
            req.body = Some(text_body(
                joined,
                o.json,
                &mut headers,
                content_type.as_deref(),
                notes,
            ));
        }
    }

    // The method.
    req.method = match (&o.method, o.head, req.body.is_some(), uploading) {
        (Some(m), ..) => m.clone(),
        (None, true, ..) => "HEAD".into(),
        (None, _, true, true) => "PUT".into(),
        (None, _, true, false) => "POST".into(),
        _ => "GET".into(),
    };
    req.query.extend(o.query);

    // Authentication.
    if let Some(user) = o.user.take() {
        let (name, pass) = match user.split_once(':') {
            Some((n, p)) => (n.to_string(), p.to_string()),
            None => {
                notes.push(
                    "`-u` had no password, so curl would have asked for one. It was left empty."
                        .into(),
                );
                (user, String::new())
            }
        };
        match o.aws.take() {
            Some(aws) => {
                let parts: Vec<&str> = aws.split(':').collect();
                let (region, service) = (
                    parts.get(2).copied().unwrap_or(""),
                    parts.get(3).copied().unwrap_or(""),
                );
                req.auth = Some(Auth::new(
                    "awsv4",
                    &[
                        ("accessKey", &name),
                        ("secretKey", &pass),
                        ("region", region),
                        ("service", service),
                    ],
                ));
            }
            None => {
                req.auth = Some(Auth::new(
                    "basic",
                    &[("username", &name), ("password", &pass)],
                ))
            }
        }
    } else if let Some(token) = o.bearer.take() {
        req.auth = Some(Auth::new("bearer", &[("token", &token)]));
    } else if o.aws.is_some() {
        notes.push("`--aws-sigv4` needs `-u accessKey:secretKey`, so it was ignored.".into());
    }

    req.headers = headers
        .into_iter()
        .map(|(name, value)| Param {
            name,
            value,
            ..Param::default()
        })
        .collect();

    // Settings. curl doesn't follow redirects unless it's told to.
    if !o.follow {
        req.settings.follow_redirects = Some(false);
        notes.push("curl doesn't follow redirects without `-L`, so this request doesn't either. Change that in its Settings.".into());
    }
    if o.insecure {
        req.settings.verify_tls = Some(false);
    }
    req.settings.timeout = o.timeout.take();
    notes.append(&mut o.notes);
    Ok(req)
}

/// The body for `-d` data: JSON, XML, form fields or plain text, as its Content-Type says.
fn text_body(
    text: String,
    json_flag: bool,
    headers: &mut Vec<(String, String)>,
    content_type: Option<&str>,
    notes: &mut Vec<String>,
) -> Body {
    let kind_of = |ct: &str| {
        if ct.contains("json") {
            Some(BodyType::Json)
        } else if ct.contains("xml") {
            Some(BodyType::Xml)
        } else if ct.contains("x-www-form-urlencoded") {
            Some(BodyType::Form)
        } else {
            None
        }
    };
    let kind = match content_type {
        _ if json_flag && content_type.is_none() => BodyType::Json,
        Some(ct) => kind_of(ct).unwrap_or(BodyType::Text),
        // curl labels `-d` data as a form even when it isn't one.
        None => BodyType::Form,
    };
    // The content type this kind of body gets by itself, which needn't be written out.
    let implied = |ct: &str| match kind {
        BodyType::Json => ct == "application/json",
        BodyType::Xml => ct == "application/xml",
        BodyType::Form => ct == "application/x-www-form-urlencoded",
        _ => ct == "text/plain; charset=utf-8",
    };
    if json_flag {
        // `--json` also asks for JSON back.
        for (name, value) in [
            ("Content-Type", "application/json"),
            ("Accept", "application/json"),
        ] {
            if !headers.iter().any(|(n, _)| n.eq_ignore_ascii_case(name)) {
                headers.push((name.into(), value.into()));
            }
        }
    }
    headers
        .retain(|(n, v)| !(n.eq_ignore_ascii_case("content-type") && implied(&v.to_lowercase())));
    match kind {
        BodyType::Form => {
            let fields = pairs(&text);
            let is_form = !text.is_empty()
                && fields.iter().all(|f| !f.name.is_empty())
                && !text.contains('\n');
            if is_form && (content_type.is_some() || text.contains('=')) {
                return Body {
                    kind,
                    content: String::new(),
                    fields,
                };
            }
            // Not form fields, though curl would call them that. Sent as they are.
            if content_type.is_none() {
                headers.push((
                    "Content-Type".into(),
                    "application/x-www-form-urlencoded".into(),
                ));
                notes.push("curl sends this as `application/x-www-form-urlencoded`, though it isn't form data, so that header was kept.".into());
            }
            Body {
                kind: BodyType::Text,
                content: text,
                fields: vec![],
            }
        }
        _ => Body {
            kind,
            content: text,
            fields: vec![],
        },
    }
}
