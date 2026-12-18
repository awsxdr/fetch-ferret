//! The conversion itself. It works on the JSON as it's found, because exports vary a lot between
//! Postman versions and a strict schema would turn away files that are mostly fine.

use std::collections::{BTreeSet, HashMap, HashSet};

use serde_json::Value;

use super::{ImportFile, PostmanImport, PostmanReportItem, PostmanReportKind};
use crate::{
    model::{Auth, Body, BodyType, HttpRequest, Param, ScopeConfig, VarDecl},
    vars::valid_environment_name,
    yaml,
};

/// Words in a variable's name that say its value is a secret.
const SECRET_WORDS: &[&str] = &[
    "password",
    "passwd",
    "secret",
    "token",
    "apikey",
    "api_key",
    "api-key",
    "credential",
    "bearer",
    "privatekey",
    "private_key",
    "private-key",
];

/// Header names whose values are credentials.
const SECRET_HEADERS: &[&str] = &[
    "authorization",
    "proxy-authorization",
    "x-api-key",
    "api-key",
    "apikey",
    "x-auth-token",
    "x-access-token",
    "x-token",
    "x-api-token",
    "x-secret",
    "x-client-secret",
    "cookie",
];

pub fn convert(inputs: &[(String, String)]) -> Result<PostmanImport, String> {
    let mut collection: Option<(String, Value)> = None;
    let mut environments: Vec<(String, Value)> = vec![];
    for (file, text) in inputs {
        let value: Value =
            serde_json::from_str(text).map_err(|e| format!("{file} isn't valid JSON: {e}"))?;
        if value.get("info").is_some() && value.get("item").is_some_and(Value::is_array) {
            if let Some((first, _)) = &collection {
                return Err(format!(
                    "{first} and {file} are both collections. Import one collection at a time"
                ));
            }
            collection = Some((file.clone(), value));
        } else if value.get("values").is_some_and(Value::is_array) {
            environments.push((file.clone(), value));
        } else {
            return Err(format!(
                "{file} isn't a Postman collection, environment or globals export"
            ));
        }
    }
    let Some((file, collection)) = collection else {
        return Err("choose a Postman collection to import".into());
    };
    let schema = collection["info"]["schema"].as_str().unwrap_or_default();
    if schema.contains("v1.0.0") {
        return Err(format!(
            "{file} is a version 1 collection. Export it again from Postman as Collection v2.1"
        ));
    }
    let mut c = Converter::default();
    c.run(&collection, &environments);
    Ok(c.finish(
        collection["info"]["name"]
            .as_str()
            .unwrap_or("Postman import"),
    ))
}

#[derive(Default)]
struct Converter {
    report: Vec<PostmanReportItem>,
    files: Vec<ImportFile>,
    /// Declared in the project file, in order.
    vars: Vec<VarDecl>,
    /// A literal secret found in the collection, and the variable that now stands for it.
    literal_secrets: HashMap<String, String>,
    /// Names taken in each folder, lower case.
    taken: HashMap<String, HashSet<String>>,
    unsupported_dynamic: BTreeSet<String>,
    requests: usize,
    folders: usize,
    environments: usize,
    /// Responses saved as examples, which aren't imported.
    examples: usize,
    project_auth: Option<Auth>,
}

fn string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        other => other.to_string(),
    }
}

fn lines(v: &Value) -> String {
    match v {
        Value::Array(a) => a.iter().map(string).collect::<Vec<_>>().join("\n"),
        other => string(other),
    }
}

fn looks_secret(name: &str) -> bool {
    let lower = name.to_lowercase();
    SECRET_WORDS.iter().any(|w| lower.contains(w))
}

/// A name that's safe as a file or folder name, on every system.
fn file_name(raw: &str) -> String {
    let mut name: String = raw
        .chars()
        .map(|c| {
            if c.is_control() || "<>:\"/\\|?*".contains(c) {
                '-'
            } else {
                c
            }
        })
        .collect();
    name = name.trim().trim_matches('.').trim().to_string();
    if name.chars().count() > 80 {
        name = name.chars().take(80).collect::<String>().trim().to_string();
    }
    let reserved = ["con", "prn", "aux", "nul"];
    let lower = name.to_lowercase();
    let stem = lower.split('.').next().unwrap_or_default();
    let numbered = |p: &str| {
        stem.strip_prefix(p)
            .is_some_and(|n| n.len() == 1 && n.chars().all(|c| c.is_ascii_digit()))
    };
    if reserved.contains(&stem) || numbered("com") || numbered("lpt") {
        name.push('-');
    }
    if name.is_empty() {
        "request".into()
    } else {
        name
    }
}

/// A variable name FetchFerret can substitute: letters, digits and `_-.$`.
fn var_name(raw: &str) -> String {
    let name: String = raw
        .trim()
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || "_-.$".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    if name.is_empty() { "_".into() } else { name }
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && b[i + 1].is_ascii_hexdigit()
            && b[i + 2].is_ascii_hexdigit()
        {
            out.push(u8::from_str_radix(&s[i + 1..i + 3], 16).unwrap());
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

impl Converter {
    fn say(
        &mut self,
        kind: PostmanReportKind,
        subject: &str,
        message: impl Into<String>,
        detail: Option<String>,
    ) {
        self.report.push(PostmanReportItem {
            kind,
            subject: subject.into(),
            message: message.into(),
            detail,
        });
    }

    fn skipped(&mut self, subject: &str, message: impl Into<String>) {
        self.say(PostmanReportKind::Skipped, subject, message, None);
    }

    fn changed(&mut self, subject: &str, message: impl Into<String>) {
        self.say(PostmanReportKind::Changed, subject, message, None);
    }

    fn note(&mut self, subject: &str, message: impl Into<String>) {
        self.say(PostmanReportKind::Note, subject, message, None);
    }

    /// A name for a file or folder inside `dir`, that no other has.
    fn unique(&mut self, dir: &str, raw: &str, subject: &str) -> String {
        let base = file_name(raw);
        let taken = self.taken.entry(dir.to_string()).or_default();
        let mut name = base.clone();
        let mut n = 1;
        while !taken.insert(name.to_lowercase()) {
            n += 1;
            name = format!("{base} {n}");
        }
        if name != raw {
            let message = format!("saved as `{name}`, because `{raw}` can't be a file name here");
            self.changed(subject, message);
        }
        name
    }

    // Variables.

    /// Postman's `{{variables}}` as FetchFerret writes them.
    fn fix(&mut self, text: &str, subject: &str) -> String {
        let mut out = String::new();
        let mut rest = text;
        while let Some(open) = rest.find("{{") {
            out += &rest[..open];
            let after = &rest[open + 2..];
            let Some(close) = after.find("}}") else {
                break;
            };
            let raw = after[..close].trim();
            rest = &after[close + 2..];
            let name = match raw {
                "$guid" | "$randomUUID" => "$uuid".to_string(),
                "$timestamp" => "$timestamp".into(),
                "$isoTimestamp" => "$isoDate".into(),
                "$randomInt" => "$randomInt".into(),
                d if d.starts_with('$') => {
                    if self.unsupported_dynamic.insert(d.to_string()) {
                        self.say(
                            PostmanReportKind::Skipped,
                            subject,
                            format!(
                                "`{{{{{d}}}}}` is a Postman dynamic variable that FetchFerret doesn't have. A request that uses it won't send until it's replaced, for example by a variable set in a Pre script."
                            ),
                            None,
                        );
                    }
                    d.to_string()
                }
                other => {
                    let fixed = var_name(other);
                    if fixed != other {
                        let message = format!(
                            "the variable `{other}` is now `{fixed}`, because variable names can't have spaces or punctuation"
                        );
                        self.changed(subject, message);
                    }
                    fixed
                }
            };
            out += &format!("{{{{{name}}}}}");
        }
        out + rest
    }

    fn declare(&mut self, decl: VarDecl) {
        match self.vars.iter_mut().find(|v| v.name == decl.name) {
            Some(existing) => {
                // A later source may make it a secret, never the other way.
                if decl.secret {
                    existing.secret = true;
                    existing.value = None;
                }
            }
            None => self.vars.push(decl),
        }
    }

    /// The variable that stands for a secret that was written out in the collection.
    fn secret_variable(&mut self, hint: &str, literal: &str, subject: &str) -> String {
        if let Some(name) = self.literal_secrets.get(literal) {
            return name.clone();
        }
        let mut name = hint.to_string();
        let mut n = 1;
        while self.vars.iter().any(|v| v.name == name) {
            n += 1;
            name = format!("{hint}{n}");
        }
        self.vars.push(VarDecl {
            name: name.clone(),
            secret: true,
            ..VarDecl::default()
        });
        self.literal_secrets
            .insert(literal.to_string(), name.clone());
        self.changed(
            subject,
            format!("a secret that was written into the collection is now the secret variable `{{{{{name}}}}}`, which has no value yet. Secrets are never saved in a project"),
        );
        name
    }

    /// A value that may be a secret: kept if it refers to a variable, and otherwise replaced.
    fn credential(&mut self, value: &Value, hint: &str, subject: &str) -> String {
        let text = string(value);
        if text.is_empty() {
            return text;
        }
        if text.contains("{{") {
            return self.fix(&text, subject);
        }
        format!("{{{{{}}}}}", self.secret_variable(hint, &text, subject))
    }

    // Auth.

    fn auth(&mut self, v: &Value, subject: &str) -> Option<Auth> {
        let kind = v.get("type")?.as_str()?;
        // Postman writes the fields as a list of key and value, or in older versions as a map.
        let field = |key: &str| -> Value {
            match v.get(kind) {
                Some(Value::Array(items)) => items
                    .iter()
                    .find(|i| i["key"] == key)
                    .map(|i| i["value"].clone())
                    .unwrap_or(Value::Null),
                Some(map @ Value::Object(_)) => map.get(key).cloned().unwrap_or(Value::Null),
                _ => Value::Null,
            }
        };
        let plain = |c: &mut Self, key: &str| c.fix(&string(&field(key)), subject);
        Some(match kind {
            "noauth" => Auth::new("none", &[]),
            "bearer" => {
                let token = self.credential(&field("token"), "bearerToken", subject);
                Auth::new("bearer", &[("token", &token)])
            }
            "basic" => {
                let username = plain(self, "username");
                let password = self.credential(&field("password"), "basicPassword", subject);
                Auth::new("basic", &[("username", &username), ("password", &password)])
            }
            "apikey" => {
                let key = plain(self, "key");
                let value = self.credential(&field("value"), "apiKey", subject);
                let location = string(&field("in"));
                let mut fields = vec![("key", key.as_str()), ("value", value.as_str())];
                if location == "query" {
                    fields.push(("in", "query"));
                }
                Auth::new("apikey", &fields)
            }
            "awsv4" => {
                let access = plain(self, "accessKey");
                let secret = self.credential(&field("secretKey"), "awsSecretKey", subject);
                let session = self.credential(&field("sessionToken"), "awsSessionToken", subject);
                let (region, service) = (plain(self, "region"), plain(self, "service"));
                let mut fields = vec![
                    ("accessKey", access.as_str()),
                    ("secretKey", secret.as_str()),
                    ("region", region.as_str()),
                    ("service", service.as_str()),
                ];
                if !session.is_empty() {
                    fields.push(("sessionToken", session.as_str()));
                }
                Auth::new("awsv4", &fields)
            }
            "oauth2" => return self.oauth2(&field, subject),
            other => {
                self.skipped(
                    subject,
                    format!("`{other}` authentication isn't supported, so this inherits what's above it instead"),
                );
                return None;
            }
        })
    }

    fn oauth2(&mut self, field: &dyn Fn(&str) -> Value, subject: &str) -> Option<Auth> {
        let grant = string(&field("grant_type"));
        let kind = match grant.as_str() {
            "" | "client_credentials" => "clientCredentials",
            "authorization_code" | "authorization_code_with_pkce" => "authorizationCode",
            other => {
                self.skipped(
                    subject,
                    format!("the OAuth 2 grant `{other}` isn't supported. Only client credentials and authorization code are, so this inherits what's above it instead"),
                );
                return None;
            }
        };
        let get = |c: &mut Self, key: &str| c.fix(&string(&field(key)), subject);
        let token_url = get(self, "accessTokenUrl");
        let auth_url = get(self, "authUrl");
        let client_id = get(self, "clientId");
        let secret = self.credential(&field("clientSecret"), "clientSecret", subject);
        let scope = get(self, "scope");
        let audience = get(self, "audience");
        let mut fields: Vec<(&str, &str)> = vec![
            ("grant", kind),
            ("tokenUrl", &token_url),
            ("clientId", &client_id),
        ];
        if kind == "authorizationCode" {
            fields.push(("authUrl", &auth_url));
        }
        if !secret.is_empty() {
            fields.push(("clientSecret", &secret));
        }
        if !scope.is_empty() {
            fields.push(("scope", &scope));
        }
        if !audience.is_empty() {
            fields.push(("audience", &audience));
        }
        if string(&field("client_authentication")) == "body" {
            fields.push(("clientAuth", "body"));
        }
        if kind == "authorizationCode" {
            self.note(
                subject,
                "browser sign-in always uses PKCE, and returns to http://127.0.0.1:8765/callback. Register that address with the provider, or change the redirect port in the auth settings",
            );
        }
        Some(Auth::new("oauth2", &fields))
    }

    // Requests.

    /// The URL without its query, and the query parameters.
    fn url(&mut self, v: &Value, subject: &str) -> (String, Vec<Param>) {
        let raw = match v {
            Value::String(s) => s.clone(),
            Value::Object(_) => match v.get("raw").and_then(Value::as_str) {
                Some(raw) => raw.to_string(),
                None => {
                    let protocol = v.get("protocol").map(string).filter(|p| !p.is_empty());
                    let host = match &v["host"] {
                        Value::Array(parts) => {
                            parts.iter().map(string).collect::<Vec<_>>().join(".")
                        }
                        other => string(other),
                    };
                    let port = v.get("port").map(string).filter(|p| !p.is_empty());
                    let path = match &v["path"] {
                        Value::Array(parts) => {
                            parts.iter().map(string).collect::<Vec<_>>().join("/")
                        }
                        other => string(other),
                    };
                    format!(
                        "{}{}{}/{}",
                        protocol.map(|p| format!("{p}://")).unwrap_or_default(),
                        host,
                        port.map(|p| format!(":{p}")).unwrap_or_default(),
                        path
                    )
                }
            },
            _ => String::new(),
        };
        let (base, raw_query) = match raw.split_once('?') {
            Some((b, q)) => (b.to_string(), Some(q.to_string())),
            None => (raw, None),
        };
        let base = base.split('#').next().unwrap_or_default().to_string();
        let mut url = self.fix(&base, subject);

        // `:id` in the path, with its value from the list of path variables.
        if let Some(list) = v.get("variable").and_then(Value::as_array) {
            for item in list {
                let (key, value) = (string(&item["key"]), string(&item["value"]));
                let marker = format!("/:{key}");
                if key.is_empty() || !url.contains(&marker) {
                    continue;
                }
                let replacement = if value.is_empty() {
                    let name = var_name(&key);
                    self.changed(subject, format!("the path variable `:{key}` is now `{{{{{name}}}}}`. Give it a value in Variables"));
                    format!("/{{{{{name}}}}}")
                } else {
                    format!("/{}", self.fix(&value, subject))
                };
                url = url.replace(&marker, &replacement);
            }
        }

        let mut query = vec![];
        match v.get("query").and_then(Value::as_array) {
            Some(list) => {
                for q in list {
                    let name = self.fix(&string(&q["key"]), subject);
                    let value = self.fix(&string(&q["value"]), subject);
                    query.push(Param {
                        name,
                        value,
                        disabled: q["disabled"].as_bool().unwrap_or(false),
                        file: false,
                    });
                }
            }
            None => {
                for pair in raw_query
                    .iter()
                    .flat_map(|q| q.split('&'))
                    .filter(|p| !p.is_empty())
                {
                    let (n, val) = pair.split_once('=').unwrap_or((pair, ""));
                    let (name, value) = (percent_decode(n), percent_decode(val));
                    let (name, value) = (self.fix(&name, subject), self.fix(&value, subject));
                    query.push(Param {
                        name,
                        value,
                        disabled: false,
                        file: false,
                    });
                }
            }
        }
        (url, query)
    }

    fn headers(&mut self, v: &Value, subject: &str) -> Vec<Param> {
        let mut out = vec![];
        for h in v.as_array().into_iter().flatten() {
            let name = self.fix(&string(&h["key"]), subject);
            if name.is_empty() {
                continue;
            }
            let raw = string(&h["value"]);
            let lower = name.to_lowercase();
            let value = if SECRET_HEADERS.contains(&lower.as_str())
                && !raw.is_empty()
                && !raw.contains("{{")
            {
                // Keep a scheme such as `Bearer`, which isn't secret.
                let (prefix, secret) = match raw.split_once(' ') {
                    Some((p, s))
                        if ["bearer", "basic", "token"].contains(&p.to_lowercase().as_str()) =>
                    {
                        (format!("{p} "), s.to_string())
                    }
                    _ => (String::new(), raw.clone()),
                };
                let hint = format!("{}Header", var_name(&lower).replace(['-', '.'], "_"));
                let hint = hint.replace('_', "");
                format!(
                    "{prefix}{{{{{}}}}}",
                    self.secret_variable(&hint, &secret, subject)
                )
            } else {
                self.fix(&raw, subject)
            };
            out.push(Param {
                name,
                value,
                disabled: h["disabled"].as_bool().unwrap_or(false),
                file: false,
            });
        }
        out
    }

    /// The body, and the content type it needs to be sent with, if it isn't what the body
    /// type sends by itself.
    fn body(&mut self, v: &Value, headers: &[Param], subject: &str) -> Option<Body> {
        if v.is_null() || v["disabled"].as_bool().unwrap_or(false) {
            return None;
        }
        let mode = v["mode"].as_str()?;
        let params = |c: &mut Self, list: &Value, file_ok: bool| -> Vec<Param> {
            let mut out = vec![];
            for f in list.as_array().into_iter().flatten() {
                let is_file = file_ok && f["type"] == "file";
                let name = c.fix(&string(&f["key"]), subject);
                let value = if is_file {
                    let src = match &f["src"] {
                        Value::Array(a) => a.first().map(string).unwrap_or_default(),
                        other => string(other),
                    };
                    c.note(subject, format!("the file `{src}` is read from that path, which is relative to the project folder. Check it"));
                    src
                } else {
                    c.fix(&string(&f["value"]), subject)
                };
                out.push(Param {
                    name,
                    value,
                    disabled: f["disabled"].as_bool().unwrap_or(false),
                    file: is_file,
                });
            }
            out
        };
        let content_type = headers
            .iter()
            .find(|h| !h.disabled && h.name.eq_ignore_ascii_case("content-type"))
            .map(|h| h.value.to_lowercase());
        match mode {
            "raw" => {
                let text = self.fix(&string(&v["raw"]), subject);
                if text.trim().is_empty() {
                    return None;
                }
                let language = v["options"]["raw"]["language"].as_str().unwrap_or_default();
                let kind = match language {
                    "json" => BodyType::Json,
                    "xml" => BodyType::Xml,
                    "" => match content_type.as_deref() {
                        Some(ct) if ct.contains("json") => BodyType::Json,
                        Some(ct) if ct.contains("xml") => BodyType::Xml,
                        _ => BodyType::Text,
                    },
                    "html" | "javascript" | "text" => BodyType::Text,
                    other => {
                        self.note(
                            subject,
                            format!("the body is `{other}`, and is sent as plain text"),
                        );
                        BodyType::Text
                    }
                };
                Some(Body {
                    kind,
                    content: text,
                    fields: vec![],
                })
            }
            "urlencoded" => Some(Body {
                kind: BodyType::Form,
                content: String::new(),
                fields: params(self, &v["urlencoded"], false),
            }),
            "formdata" => Some(Body {
                kind: BodyType::Multipart,
                content: String::new(),
                fields: params(self, &v["formdata"], true),
            }),
            "file" => {
                let src = string(&v["file"]["src"]);
                self.note(subject, format!("the body is the file `{src}`, read from that path, which is relative to the project folder. Check it"));
                Some(Body {
                    kind: BodyType::File,
                    content: src,
                    fields: vec![],
                })
            }
            "graphql" => {
                let query = self.fix(&string(&v["graphql"]["query"]), subject);
                let variables = self.fix(&string(&v["graphql"]["variables"]), subject);
                let mut object = serde_json::Map::new();
                object.insert("query".into(), Value::String(query));
                if let Ok(parsed) = serde_json::from_str::<Value>(&variables)
                    && !variables.trim().is_empty()
                {
                    object.insert("variables".into(), parsed);
                }
                self.changed(
                    subject,
                    "the GraphQL body is sent as JSON, which is what a GraphQL server expects",
                );
                Some(Body {
                    kind: BodyType::Json,
                    content: serde_json::to_string_pretty(&Value::Object(object))
                        .unwrap_or_default(),
                    fields: vec![],
                })
            }
            other => {
                self.skipped(
                    subject,
                    format!("the body mode `{other}` isn't supported, so there's no body"),
                );
                None
            }
        }
    }

    /// The code of Postman's scripts as docs, so that it isn't lost.
    fn scripts(&mut self, events: &Value, subject: &str) -> String {
        let mut docs = String::new();
        let mut names = vec![];
        for e in events.as_array().into_iter().flatten() {
            let code = lines(&e["script"]["exec"]);
            if code.trim().is_empty() || e["disabled"].as_bool().unwrap_or(false) {
                continue;
            }
            let title = match e["listen"].as_str() {
                Some("prerequest") => "Pre-request script",
                Some("test") => "Test script",
                _ => "Script",
            };
            names.push(title.to_lowercase());
            docs += &format!("### {title}\n\n```js\n{code}\n```\n\n");
        }
        if names.is_empty() {
            return String::new();
        }
        self.skipped(
            subject,
            format!(
                "the {} wasn't imported, because Postman scripts use `pm.*`, which FetchFerret doesn't have. The code is in the request's Docs",
                names.join(" and ")
            ),
        );
        format!(
            "## Postman scripts (not imported)\n\nTranslate what you need into the Pre, Post and Tests scripts.\n\n{}",
            docs.trim_end()
        )
    }

    fn request(&mut self, item: &Value, subject: &str) -> HttpRequest {
        let req = &item["request"];
        let mut out = HttpRequest {
            method: "GET".into(),
            ..HttpRequest::default()
        };
        if let Value::String(url) = req {
            out.url = self.fix(url, subject);
            return out;
        }
        out.method = req["method"].as_str().unwrap_or("GET").to_uppercase();
        let (url, query) = self.url(&req["url"], subject);
        out.url = url;
        out.query = query;
        out.headers = self.headers(&req["header"], subject);
        out.auth = req
            .get("auth")
            .filter(|a| !a.is_null())
            .and_then(|a| self.auth(a, subject));
        out.body = self.body(&req["body"], &out.headers, subject);

        // A Content-Type that the body type sends by itself needn't be written out.
        if let Some(body) = &out.body {
            let implied = match body.kind {
                BodyType::Json => "application/json",
                BodyType::Xml => "application/xml",
                BodyType::Form => "application/x-www-form-urlencoded",
                _ => "text/plain; charset=utf-8",
            };
            if body.kind != BodyType::Multipart {
                out.headers.retain(|h| {
                    !(h.name.eq_ignore_ascii_case("content-type")
                        && h.value.to_lowercase() == implied)
                });
            } else {
                // The boundary is added with the Content-Type, so one written by hand would clash.
                out.headers
                    .retain(|h| !h.name.eq_ignore_ascii_case("content-type"));
            }
            let language = req["body"]["options"]["raw"]["language"]
                .as_str()
                .unwrap_or_default();
            let wanted = match language {
                "html" => Some("text/html"),
                "javascript" => Some("application/javascript"),
                _ => None,
            };
            if let Some(ct) = wanted
                && !out
                    .headers
                    .iter()
                    .any(|h| h.name.eq_ignore_ascii_case("content-type"))
            {
                out.headers.push(Param {
                    name: "Content-Type".into(),
                    value: ct.into(),
                    ..Param::default()
                });
            }
        }

        let mut docs = match &item["request"]["description"] {
            Value::String(s) => s.clone(),
            d => string(&d["content"]),
        };
        if docs.is_empty() {
            docs = match &item["description"] {
                Value::String(s) => s.clone(),
                d => string(&d["content"]),
            };
        }
        let scripts = self.scripts(&item["event"], subject);
        if !scripts.is_empty() {
            if !docs.is_empty() {
                docs += "\n\n";
            }
            docs += &scripts;
        }
        out.docs = docs;
        if item["response"].as_array().is_some_and(|r| !r.is_empty()) {
            self.examples += item["response"].as_array().map_or(0, Vec::len);
        }
        out
    }

    // The whole collection.

    fn items(&mut self, items: &Value, dir: &str) {
        for item in items.as_array().into_iter().flatten() {
            let name = string(&item["name"]);
            if let Some(children) = item.get("item").filter(|c| c.is_array()) {
                let folder = self.unique(dir, &name, &format!("{dir}{name}"));
                let path = format!("{dir}{folder}/");
                let subject = path.trim_end_matches('/').to_string();
                self.folder(item, &path, &subject);
                let before = self.requests;
                self.items(children, &path);
                if self.requests == before {
                    self.note(
                        &subject,
                        "this folder has no requests, so it wasn't created",
                    );
                } else {
                    self.folders += 1;
                }
            } else if item.get("request").is_some() {
                let file = self.unique(dir, &name, &format!("{dir}{name}"));
                let subject = format!("{dir}{file}");
                let request = self.request(item, &subject);
                match yaml::new_request(&request) {
                    Ok(text) => {
                        self.files.push(ImportFile {
                            path: format!("requests/{subject}.http.yaml"),
                            content: text,
                        });
                        self.requests += 1;
                    }
                    Err(e) => self.skipped(&subject, format!("couldn't be written: {e}")),
                }
            }
        }
    }

    /// What a folder sets for the requests inside it.
    fn folder(&mut self, item: &Value, dir: &str, subject: &str) {
        let mut config = ScopeConfig::default();
        if let Some(a) = item.get("auth").filter(|a| !a.is_null()) {
            config.auth = self.auth(a, subject);
        }
        for e in item["event"].as_array().into_iter().flatten() {
            let code = lines(&e["script"]["exec"]);
            if !code.trim().is_empty() {
                self.say(
                    PostmanReportKind::Skipped,
                    subject,
                    format!(
                        "the folder's {} wasn't imported, because Postman scripts use `pm.*`, which FetchFerret doesn't have",
                        match e["listen"].as_str() {
                            Some("prerequest") => "pre-request script",
                            Some("test") => "test script",
                            _ => "script",
                        }
                    ),
                    Some(code),
                );
            }
        }
        // Folders can't define variables here, so they become project variables if they can.
        for v in item["variable"].as_array().into_iter().flatten() {
            let name = var_name(&string(&v["key"]));
            let value = self.fix(&string(&v["value"]), subject);
            match self.vars.iter().find(|d| d.name == name) {
                Some(d) if d.value.as_deref() != Some(value.as_str()) => self.skipped(
                    subject,
                    format!("the folder variable `{name}` has a different value from the project's, and folders can't define variables. It wasn't imported"),
                ),
                Some(_) => {}
                None => {
                    self.vars.push(VarDecl {
                        name: name.clone(),
                        value: Some(value),
                        ..VarDecl::default()
                    });
                    self.changed(subject, format!("the folder variable `{name}` is now a variable of the whole project, because folders can't define variables"));
                }
            }
        }
        if config.auth.is_some()
            && let Ok(text) = yaml::create(&config)
        {
            self.files.push(ImportFile {
                path: format!("requests/{dir}_folder.yaml"),
                content: text,
            });
        }
    }

    fn variables(&mut self, list: &Value, subject: &str) {
        for v in list.as_array().into_iter().flatten() {
            if v["disabled"].as_bool().unwrap_or(false) {
                continue;
            }
            let raw = string(&v["key"]);
            if raw.is_empty() {
                continue;
            }
            let name = var_name(&raw);
            if name != raw {
                self.changed(subject, format!("the variable `{raw}` is now `{name}`, because variable names can't have spaces or punctuation"));
            }
            let value = string(&v["value"]);
            let secret = v["type"] == "secret" || looks_secret(&name);
            if secret {
                if !value.is_empty() && v["type"] != "secret" {
                    self.changed(subject, format!("`{name}` looks like a secret, so it's a secret variable and its value wasn't imported"));
                } else if !value.is_empty() {
                    self.note(
                        subject,
                        format!("the value of the secret `{name}` wasn't imported"),
                    );
                }
                self.declare(VarDecl {
                    name,
                    secret: true,
                    ..VarDecl::default()
                });
            } else {
                let value = self.fix(&value, subject);
                self.declare(VarDecl {
                    name,
                    value: Some(value),
                    ..VarDecl::default()
                });
            }
        }
    }

    fn environment(&mut self, env: &Value, fallback: &str) {
        let raw = env["name"]
            .as_str()
            .filter(|n| !n.trim().is_empty())
            .unwrap_or(fallback);
        let globals = env["_postman_variable_scope"] == "globals";
        let subject = if globals {
            "globals".to_string()
        } else {
            format!("environment {raw}")
        };
        if globals {
            self.variables(&env["values"], &subject);
            self.note(
                &subject,
                "Postman's globals became variables of the whole project",
            );
            return;
        }
        let mut name: String = raw
            .chars()
            .map(|c| {
                if c.is_alphanumeric() || " -_".contains(c) {
                    c
                } else {
                    '-'
                }
            })
            .collect();
        name = name.trim().to_string();
        if name.is_empty() || name.eq_ignore_ascii_case("default") {
            name = "Imported default".into();
        }
        let base = name.clone();
        let mut n = 1;
        while !valid_environment_name(&name)
            || self.files.iter().any(|f| {
                f.path
                    .eq_ignore_ascii_case(&format!("environments/{name}.yaml"))
            })
        {
            n += 1;
            name = format!("{base} {n}");
        }
        if name != raw {
            self.changed(&subject, format!("saved as the environment `{name}`"));
        }
        let mut config = ScopeConfig::default();
        let mut disabled = 0;
        for v in env["values"].as_array().into_iter().flatten() {
            if v["enabled"].as_bool() == Some(false) {
                disabled += 1;
                continue;
            }
            let key = string(&v["key"]);
            if key.is_empty() {
                continue;
            }
            let var = var_name(&key);
            let value = string(&v["value"]);
            let secret = v["type"] == "secret" || looks_secret(&var);
            if secret {
                if !value.is_empty() && v["type"] != "secret" {
                    self.changed(&subject, format!("`{var}` looks like a secret, so it's a secret variable and its value wasn't imported"));
                } else if !value.is_empty() {
                    self.note(
                        &subject,
                        format!("the value of the secret `{var}` wasn't imported"),
                    );
                }
                self.declare(VarDecl {
                    name: var,
                    secret: true,
                    ..VarDecl::default()
                });
            } else {
                let value = self.fix(&value, &subject);
                self.declare(VarDecl {
                    name: var.clone(),
                    ..VarDecl::default()
                });
                config.vars.push(VarDecl {
                    name: var,
                    value: Some(value),
                    ..VarDecl::default()
                });
            }
        }
        if disabled > 0 {
            self.skipped(
                &subject,
                format!(
                    "{disabled} disabled variable{} weren't imported",
                    if disabled == 1 { "" } else { "s" }
                ),
            );
        }
        if let Ok(text) = yaml::create(&config) {
            self.files.push(ImportFile {
                path: format!("environments/{name}.yaml"),
                content: text,
            });
            self.environments += 1;
        }
    }

    fn run(&mut self, collection: &Value, environments: &[(String, Value)]) {
        self.variables(&collection["variable"], "");
        if let Some(a) = collection.get("auth").filter(|a| !a.is_null()) {
            self.project_auth = self.auth(a, "the collection");
        }
        for e in collection["event"].as_array().into_iter().flatten() {
            let code = lines(&e["script"]["exec"]);
            if !code.trim().is_empty() {
                self.say(
                    PostmanReportKind::Skipped,
                    "",
                    "the collection's scripts weren't imported, because Postman scripts use `pm.*`, which FetchFerret doesn't have",
                    Some(code),
                );
            }
        }
        self.items(&collection["item"], "");
        // Globals first, so that environments override them.
        let (globals, envs): (Vec<_>, Vec<_>) = environments
            .iter()
            .partition(|(_, e)| e["_postman_variable_scope"] == "globals");
        for (file, e) in globals.into_iter().chain(envs) {
            let fallback = file.rsplit(['/', '\\']).next().unwrap_or(file);
            let fallback = fallback
                .trim_end_matches(".json")
                .trim_end_matches(".postman_environment");
            self.environment(e, fallback);
        }
        if self.unsupported_dynamic.is_empty() && self.examples == 0 {
            return;
        }
        if self.examples > 0 {
            let message = format!(
                "{} saved example response{} weren't imported",
                self.examples,
                if self.examples == 1 { "" } else { "s" }
            );
            self.note("", message);
        }
    }

    fn finish(mut self, name: &str) -> PostmanImport {
        let config = ScopeConfig {
            vars: std::mem::take(&mut self.vars),
            auth: self.project_auth.take(),
            ..ScopeConfig::default()
        };
        let secrets = config.vars.iter().filter(|v| v.secret).count();
        let variables = config.vars.len();
        let project = yaml::update(&yaml::new_project(name), &config)
            .unwrap_or_else(|_| yaml::new_project(name));
        self.files.insert(
            0,
            ImportFile {
                path: "project.yaml".into(),
                content: project,
            },
        );
        PostmanImport {
            name: name.to_string(),
            files: self.files,
            report: self.report,
            requests: self.requests,
            folders: self.folders,
            environments: self.environments,
            variables,
            secrets,
        }
    }
}
