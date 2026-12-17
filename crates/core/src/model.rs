//! The editable contents of an `.http.yaml` request file.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::yaml::Value;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../../src/lib/bindings/")]
#[serde(rename_all = "camelCase")]
pub struct HttpRequest {
    pub method: String,
    pub url: String,
    pub query: Vec<Param>,
    pub headers: Vec<Param>,
    /// Null means "inherit".
    pub auth: Option<Auth>,
    pub body: Option<Body>,
    pub settings: Settings,
    pub scripts: Scripts,
    pub docs: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../../src/lib/bindings/")]
#[serde(rename_all = "camelCase")]
pub struct Param {
    pub name: String,
    pub value: String,
    pub disabled: bool,
    /// Multipart only: `value` is a file path relative to the project root.
    pub file: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../../src/lib/bindings/")]
#[serde(rename_all = "lowercase")]
pub enum BodyType {
    Json,
    Text,
    Xml,
    Form,
    Multipart,
    File,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../../src/lib/bindings/")]
#[serde(rename_all = "camelCase")]
pub struct Body {
    pub kind: BodyType,
    /// Text for json/text/xml, or the path for file.
    pub content: String,
    /// Fields for form/multipart.
    pub fields: Vec<Param>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../../src/lib/bindings/")]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub timeout: Option<String>,
    pub follow_redirects: Option<bool>,
    pub verify_tls: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../../src/lib/bindings/")]
#[serde(rename_all = "camelCase")]
pub struct Scripts {
    pub pre: String,
    pub post: String,
    pub tests: String,
}

impl BodyType {
    fn as_str(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Text => "text",
            Self::Xml => "xml",
            Self::Form => "form",
            Self::Multipart => "multipart",
            Self::File => "file",
        }
    }

    fn parse(s: &str) -> Result<Self, String> {
        [
            Self::Json,
            Self::Text,
            Self::Xml,
            Self::Form,
            Self::Multipart,
            Self::File,
        ]
        .into_iter()
        .find(|t| t.as_str() == s)
        .ok_or_else(|| format!("unknown body type `{s}`"))
    }

    fn has_fields(self) -> bool {
        matches!(self, Self::Form | Self::Multipart)
    }
}

fn text(v: Option<&Value>, what: &str) -> Result<String, String> {
    match v {
        None => Ok(String::new()),
        Some(Value::Scalar { text, plain })
            if *plain && matches!(text.as_str(), "" | "~" | "null") =>
        {
            Ok(String::new())
        }
        Some(Value::Scalar { text, .. }) => Ok(text.clone()),
        Some(_) => Err(format!("`{what}` should be a single value")),
    }
}

fn boolean(v: Option<&Value>, what: &str) -> Result<Option<bool>, String> {
    match v {
        None => Ok(None),
        Some(v) => match text(Some(v), what)?.as_str() {
            "true" => Ok(Some(true)),
            "false" => Ok(Some(false)),
            _ => Err(format!("`{what}` should be true or false")),
        },
    }
}

fn params(v: Option<&Value>, what: &str) -> Result<Vec<Param>, String> {
    match v {
        None => Ok(vec![]),
        Some(Value::Map(entries)) => entries
            .iter()
            .map(|(k, v)| {
                Ok(Param {
                    name: k.clone(),
                    value: text(Some(v), k)?,
                    ..Param::default()
                })
            })
            .collect(),
        Some(Value::Seq(items)) => items
            .iter()
            .map(|item| {
                let file = item.get("file");
                Ok(Param {
                    name: text(item.get("name"), "name")?,
                    value: text(file.or(item.get("value")), "value")?,
                    disabled: boolean(item.get("disabled"), "disabled")?.unwrap_or(false),
                    file: file.is_some(),
                })
            })
            .collect(),
        Some(v @ Value::Scalar { .. }) if text(Some(v), what)?.is_empty() => Ok(vec![]),
        Some(_) => Err(format!("`{what}` should be a mapping or a list")),
    }
}

/// Map form where it can represent the params, list form otherwise.
fn params_value(params: &[Param]) -> Value {
    let simple = params
        .iter()
        .enumerate()
        .all(|(i, p)| !p.disabled && !p.file && params[..i].iter().all(|q| q.name != p.name));
    if simple {
        return Value::Map(
            params
                .iter()
                .map(|p| (p.name.clone(), Value::str(&p.value)))
                .collect(),
        );
    }
    Value::Seq(
        params
            .iter()
            .map(|p| {
                let mut e = vec![
                    ("name".to_string(), Value::str(&p.name)),
                    (
                        if p.file { "file" } else { "value" }.to_string(),
                        Value::str(&p.value),
                    ),
                ];
                if p.disabled {
                    e.push(("disabled".into(), Value::plain("true")));
                }
                Value::Map(e)
            })
            .collect(),
    )
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../../src/lib/bindings/")]
pub struct Auth {
    pub kind: String,
    /// The remaining keys of the `auth` block, in file order.
    pub fields: Vec<(String, String)>,
}

impl Auth {
    pub fn new(kind: &str, fields: &[(&str, &str)]) -> Self {
        Self {
            kind: kind.into(),
            fields: fields
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        }
    }

    pub fn get(&self, key: &str) -> &str {
        let found = self.fields.iter().find(|(k, _)| k == key);
        found.map_or("", |(_, v)| v)
    }

    pub fn sets_authorization(&self) -> bool {
        matches!(self.kind.as_str(), "basic" | "bearer" | "awsv4")
    }

    fn to_value(&self) -> Value {
        let mut entries = vec![("type".to_string(), Value::str(&self.kind))];
        entries.extend(self.fields.iter().map(|(k, v)| (k.clone(), Value::str(v))));
        Value::Map(entries)
    }
}

fn auth(v: Option<&Value>) -> Result<Option<Auth>, String> {
    let Some(v) = v else { return Ok(None) };
    let Value::Map(entries) = v else {
        return Err("`auth` should be a mapping with a `type`".into());
    };
    let kind = text(v.get("type"), "auth.type")?;
    if kind.is_empty() {
        return Err("`auth` needs a `type`".into());
    }
    let fields = entries
        .iter()
        // Nested values belong to auth types we don't edit yet. They stay in the file untouched.
        .filter_map(|(k, v)| match v {
            Value::Scalar { text, .. } if k != "type" => Some((k.clone(), text.clone())),
            _ => None,
        })
        .collect();
    Ok(Some(Auth { kind, fields }))
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../../src/lib/bindings/")]
#[serde(rename_all = "camelCase")]
pub struct VarDecl {
    pub name: String,
    pub value: Option<String>,
    pub env: Option<String>,
    pub secret: bool,
}

/// The scripts of a project or folder. They wrap every request inside it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../../src/lib/bindings/")]
#[serde(rename_all = "camelCase")]
pub struct ScopeScripts {
    pub pre: String,
    pub post: String,
}

/// What `project.yaml`, a `_folder.yaml` or an environment file can define.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../../src/lib/bindings/")]
#[serde(rename_all = "camelCase")]
pub struct ScopeConfig {
    pub vars: Vec<VarDecl>,
    pub headers: Vec<Param>,
    pub auth: Option<Auth>,
    pub scripts: ScopeScripts,
}

/// A type that is stored as (part of) a YAML file.
pub trait Document: PartialEq + Sized {
    fn from_value(v: &Value) -> Result<Self, String>;
    fn to_value(&self) -> Value;
}

impl Document for HttpRequest {
    fn from_value(v: &Value) -> Result<Self, String> {
        HttpRequest::from_value(v)
    }
    fn to_value(&self) -> Value {
        HttpRequest::to_value(self)
    }
}

impl Document for ScopeConfig {
    fn from_value(v: &Value) -> Result<Self, String> {
        if !matches!(v, Value::Map(_)) {
            return Err("the file should contain a mapping".into());
        }
        let vars = match v.get("vars") {
            None => vec![],
            Some(Value::Map(entries)) => entries
                .iter()
                .map(|(name, v)| {
                    let optional = |k: &str| v.get(k).map(|x| text(Some(x), k)).transpose();
                    Ok(match v {
                        Value::Map(_) => VarDecl {
                            name: name.clone(),
                            value: optional("value")?,
                            env: optional("env")?,
                            secret: boolean(v.get("secret"), "secret")?.unwrap_or(false),
                        },
                        _ => VarDecl {
                            name: name.clone(),
                            value: Some(text(Some(v), name)?),
                            ..VarDecl::default()
                        },
                    })
                })
                .collect::<Result<_, String>>()?,
            Some(x) if text(Some(x), "vars").is_ok_and(|t| t.is_empty()) => vec![],
            Some(_) => return Err("`vars` should be a mapping".into()),
        };
        let sc = v.get("scripts");
        let script = |k: &str| text(sc.and_then(|s| s.get(k)), k);
        Ok(Self {
            vars,
            headers: params(v.get("headers"), "headers")?,
            auth: auth(v.get("auth"))?,
            scripts: ScopeScripts {
                pre: script("pre")?,
                post: script("post")?,
            },
        })
    }

    fn to_value(&self) -> Value {
        let mut root = vec![];
        if !self.vars.is_empty() {
            let vars = self.vars.iter().map(|d| {
                let value = match (&d.value, &d.env, d.secret) {
                    (Some(value), None, false) => Value::str(value),
                    _ => {
                        let mut m = vec![];
                        if d.secret {
                            m.push(("secret".to_string(), Value::plain("true")));
                        }
                        if let Some(env) = &d.env {
                            m.push(("env".to_string(), Value::str(env)));
                        }
                        if let Some(value) = &d.value {
                            m.push(("value".to_string(), Value::str(value)));
                        }
                        Value::Map(m)
                    }
                };
                (d.name.clone(), value)
            });
            root.push(("vars".to_string(), Value::Map(vars.collect())));
        }
        if !self.headers.is_empty() {
            root.push(("headers".into(), params_value(&self.headers)));
        }
        if let Some(a) = &self.auth {
            root.push(("auth".into(), a.to_value()));
        }
        let scripts: Vec<_> = [("pre", &self.scripts.pre), ("post", &self.scripts.post)]
            .into_iter()
            .filter(|(_, v)| !v.is_empty())
            .map(|(k, v)| (k.to_string(), Value::str(v)))
            .collect();
        if !scripts.is_empty() {
            root.push(("scripts".into(), Value::Map(scripts)));
        }
        Value::Map(root)
    }
}

impl HttpRequest {
    pub fn from_value(v: &Value) -> Result<Self, String> {
        if !matches!(v, Value::Map(_)) {
            return Err("a request file should contain a mapping".into());
        }
        let body = match v.get("body") {
            None => None,
            Some(b) => {
                let kind = BodyType::parse(&text(b.get("type"), "body.type")?)?;
                let content_key = if kind == BodyType::File {
                    "path"
                } else {
                    "content"
                };
                Some(Body {
                    kind,
                    content: if kind.has_fields() {
                        String::new()
                    } else {
                        text(b.get(content_key), content_key)?
                    },
                    fields: if kind.has_fields() {
                        params(b.get("fields"), "body.fields")?
                    } else {
                        vec![]
                    },
                })
            }
        };
        let s = v.get("settings");
        let get = |k: &str| s.and_then(|s| s.get(k));
        let sc = v.get("scripts");
        let script = |k: &str| text(sc.and_then(|s| s.get(k)), k);
        Ok(Self {
            method: match text(v.get("method"), "method")? {
                m if m.is_empty() => "GET".into(),
                m => m,
            },
            url: text(v.get("url"), "url")?,
            query: params(v.get("query"), "query")?,
            headers: params(v.get("headers"), "headers")?,
            auth: auth(v.get("auth"))?,
            body,
            settings: Settings {
                timeout: get("timeout")
                    .map(|t| text(Some(t), "timeout"))
                    .transpose()?,
                follow_redirects: boolean(get("followRedirects"), "followRedirects")?,
                verify_tls: boolean(get("verifyTls"), "verifyTls")?,
            },
            scripts: Scripts {
                pre: script("pre")?,
                post: script("post")?,
                tests: script("tests")?,
            },
            docs: text(v.get("docs"), "docs")?,
        })
    }

    /// Canonical form: fixed key order, empty sections omitted.
    pub fn to_value(&self) -> Value {
        let mut root: Vec<(String, Value)> = vec![
            ("method".into(), Value::str(&self.method)),
            ("url".into(), Value::str(&self.url)),
        ];
        if !self.query.is_empty() {
            root.push(("query".into(), params_value(&self.query)));
        }
        if !self.headers.is_empty() {
            root.push(("headers".into(), params_value(&self.headers)));
        }
        if let Some(a) = &self.auth {
            root.push(("auth".into(), a.to_value()));
        }
        if let Some(b) = &self.body {
            let mut m = vec![("type".to_string(), Value::str(b.kind.as_str()))];
            if b.kind.has_fields() {
                if !b.fields.is_empty() {
                    m.push(("fields".into(), params_value(&b.fields)));
                }
            } else if !b.content.is_empty() {
                let key = if b.kind == BodyType::File {
                    "path"
                } else {
                    "content"
                };
                m.push((key.into(), Value::str(&b.content)));
            }
            root.push(("body".into(), Value::Map(m)));
        }
        let mut s = vec![];
        if let Some(t) = &self.settings.timeout {
            s.push(("timeout".to_string(), Value::str(t)));
        }
        for (k, b) in [
            ("followRedirects", self.settings.follow_redirects),
            ("verifyTls", self.settings.verify_tls),
        ] {
            if let Some(b) = b {
                s.push((
                    k.to_string(),
                    Value::plain(if b { "true" } else { "false" }),
                ));
            }
        }
        if !s.is_empty() {
            root.push(("settings".into(), Value::Map(s)));
        }
        let scripts: Vec<_> = [
            ("pre", &self.scripts.pre),
            ("post", &self.scripts.post),
            ("tests", &self.scripts.tests),
        ]
        .into_iter()
        .filter(|(_, v)| !v.is_empty())
        .map(|(k, v)| (k.to_string(), Value::str(v)))
        .collect();
        if !scripts.is_empty() {
            root.push(("scripts".into(), Value::Map(scripts)));
        }
        if !self.docs.is_empty() {
            root.push(("docs".into(), Value::str(&self.docs)));
        }
        Value::Map(root)
    }
}
