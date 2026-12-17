//! Variables, environments, and everything a request inherits from its project and folders.
//!
//! Variables are declared in the Default environment (`project.yaml`). Other environments can
//! override a variable's value, the env var it's read from, or both.
//!
//! [`Context`] gathers what's on disk for one request. [`Context::prepare`] turns the request
//! as written into the request as it will be sent.

#[cfg(test)]
mod tests;

use std::{
    collections::{BTreeMap, HashMap},
    fs,
    path::{Component, Path},
    time::{SystemTime, UNIX_EPOCH},
};

use serde::Serialize;
use ts_rs::TS;

use crate::{
    model::{Auth, HttpRequest, Param, ScopeConfig, VarDecl},
    yaml,
};

/// Values held by the app rather than the project, for the selected environment.
#[derive(Debug, Clone, Default)]
pub struct Values {
    /// Secrets typed in this session. Memory only.
    pub typed: HashMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[ts(export, export_to = "../../../src/lib/bindings/")]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Source {
    Typed,
    SystemEnv { name: String },
    DotEnv { name: String, file: String },
    File,
}

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export, export_to = "../../../src/lib/bindings/")]
#[serde(rename_all = "camelCase")]
pub struct VariableInfo {
    pub name: String,
    pub secret: bool,
    /// Null if no source has a value.
    pub source: Option<Source>,
    /// The unexpanded value. Always null for secrets.
    pub value: Option<String>,
}

struct Variable {
    default: VarDecl,
    /// What the selected environment says about it, if anything.
    overrides: Option<VarDecl>,
}

/// A header a request gets from its project or one of its folders.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[ts(export, export_to = "../../../src/lib/bindings/")]
#[serde(rename_all = "camelCase")]
pub struct InheritedHeader {
    pub name: String,
    /// As written in the file, with variables unexpanded.
    pub value: String,
    /// The file that defines it.
    pub file: String,
}

pub struct Context<'a> {
    /// Project first, then folders from outermost to innermost, each with its file.
    scopes: Vec<(String, ScopeConfig)>,
    variables: BTreeMap<String, Variable>,
    /// Highest priority first.
    dotenv: Vec<(String, HashMap<String, String>)>,
    system: &'a dyn Fn(&str) -> Option<String>,
}

fn read_scope(root: &Path, file: &str) -> Result<Option<ScopeConfig>, String> {
    let text = match fs::read_to_string(root.join(file)) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{file}: {e}")),
    };
    if yaml::has_conflict_markers(&text) {
        return Err(format!("{file} has merge conflicts"));
    }
    yaml::read(&text)
        .map(Some)
        .map_err(|e| format!("{file}: {e}"))
}

pub fn valid_environment_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && !name.contains(['/', '\\', ':', '<', '>', '"', '|', '?', '*'])
}

impl<'a> Context<'a> {
    /// `path` is the request's path within `requests/`, or `None` for an unsaved request.
    pub fn load(
        root: &Path,
        path: Option<&str>,
        environment: Option<&str>,
        system: &'a dyn Fn(&str) -> Option<String>,
    ) -> Result<Self, String> {
        let mut files = vec!["project.yaml".to_string()];
        if let Some(path) = path {
            let mut dir = "requests".to_string();
            files.push(format!("{dir}/_folder.yaml"));
            let parent = Path::new(path).parent().unwrap_or(Path::new(""));
            for part in parent.components() {
                let Component::Normal(part) = part else {
                    return Err(format!("`{path}` isn't a valid request path"));
                };
                dir = format!("{dir}/{}", part.to_string_lossy());
                files.push(format!("{dir}/_folder.yaml"));
            }
        } else {
            files.push("requests/_folder.yaml".into());
        }

        let mut scopes = vec![];
        let mut variables = BTreeMap::new();
        for file in files {
            if let Some(scope) = read_scope(root, &file)? {
                // Folders contribute headers and auth, but don't define variables.
                if file == "project.yaml" {
                    for decl in &scope.vars {
                        let variable = Variable {
                            default: decl.clone(),
                            overrides: None,
                        };
                        variables.insert(decl.name.clone(), variable);
                    }
                }
                scopes.push((file, scope));
            }
        }

        let mut dotenv = vec![];
        let mut dotenv_files = vec![];
        if let Some(name) = environment {
            if !valid_environment_name(name) {
                return Err(format!("`{name}` isn't a valid environment name"));
            }
            let file = format!("environments/{name}.yaml");
            let scope = read_scope(root, &file)?
                .ok_or_else(|| format!("the environment `{name}` no longer exists"))?;
            // An environment can only override variables that the Default environment declares.
            for decl in scope.vars {
                if let Some(variable) = variables.get_mut(&decl.name) {
                    variable.overrides = Some(decl);
                }
            }
            dotenv_files.push(format!(".env.{name}"));
        }
        dotenv_files.push(".env".into());
        for file in dotenv_files {
            let full = root.join(&file);
            if !full.is_file() {
                continue;
            }
            // Errors deliberately don't quote the file: it's likely to contain secrets.
            let bad = |_| format!("{file} couldn't be read. Check that each line is NAME=value");
            let values = dotenvy::from_path_iter(&full)
                .map_err(bad)?
                .collect::<Result<HashMap<_, _>, _>>()
                .map_err(bad)?;
            dotenv.push((file, values));
        }

        Ok(Self {
            scopes,
            variables,
            dotenv,
            system,
        })
    }

    fn read_env(&self, name: &str) -> Option<(String, Source)> {
        let name = name.to_string();
        if let Some(value) = (self.system)(&name) {
            return Some((value, Source::SystemEnv { name }));
        }
        self.dotenv.iter().find_map(|(file, vars)| {
            let file = file.clone();
            let value = vars.get(&name)?.clone();
            let name = name.clone();
            Some((value, Source::DotEnv { name, file }))
        })
    }

    fn lookup(&self, variable: &Variable, values: &Values) -> Option<(String, Source)> {
        let Variable { default, overrides } = variable;
        let own_link = overrides.as_ref().and_then(|o| o.env.as_deref());

        if default.secret {
            if let Some(value) = values.typed.get(&default.name) {
                return Some((value.clone(), Source::Typed));
            }
            // An environment with its own link must not fall back to the Default's secret:
            // that could send a development token to production.
            return self.read_env(own_link.or(default.env.as_deref())?);
        }

        let file = |value: &String| (value.clone(), Source::File);
        own_link
            .and_then(|name| self.read_env(name))
            .or_else(|| overrides.as_ref()?.value.as_ref().map(file))
            .or_else(|| {
                // Overriding the link replaces the Default's link.
                match own_link {
                    Some(_) => None,
                    None => self.read_env(default.env.as_deref()?),
                }
            })
            .or_else(|| default.value.as_ref().map(file))
    }

    pub fn describe(&self, values: &Values) -> Vec<VariableInfo> {
        self.variables
            .values()
            .map(|variable| {
                let found = self.lookup(variable, values);
                let secret = variable.default.secret;
                VariableInfo {
                    name: variable.default.name.clone(),
                    secret,
                    source: found.as_ref().map(|f| f.1.clone()),
                    value: found.filter(|_| !secret).map(|f| f.0),
                }
            })
            .collect()
    }

    fn expand(
        &self,
        text: &str,
        values: &Values,
        stack: &mut Vec<String>,
        missing: &mut Vec<String>,
    ) -> Result<String, String> {
        let mut out = String::new();
        let mut rest = text;
        while let Some(open) = rest.find("{{") {
            out += &rest[..open];
            let after = &rest[open + 2..];
            let name = after.find("}}").map(|close| (&after[..close], close));
            let Some((raw, close)) = name.filter(|(n, _)| is_name(n.trim())) else {
                out += "{";
                rest = &rest[open + 1..];
                continue;
            };
            let name = raw.trim();
            rest = &after[close + 2..];
            if let Some(value) = built_in(name) {
                out += &value;
                continue;
            }
            let found = self
                .variables
                .get(name)
                .and_then(|variable| self.lookup(variable, values));
            match found {
                // Only values written by hand are templates. Anything from a secret or the
                // environment is used exactly as it is.
                Some((value, Source::File)) => {
                    if stack.iter().any(|n| n == name) {
                        return Err(format!("the variable `{name}` refers to itself"));
                    }
                    stack.push(name.to_string());
                    out += &self.expand(&value, values, stack, missing)?;
                    stack.pop();
                }
                Some((value, _)) => out += &value,
                None => {
                    if !missing.iter().any(|n| n == name) {
                        missing.push(name.to_string());
                    }
                }
            }
        }
        Ok(out + rest)
    }

    /// Every header to send, unexpanded, with the file it's inherited from (or `None` if it's
    /// the request's own).
    fn merge_headers<'b>(&'b self, own: &'b [Param]) -> Vec<(Option<&'b str>, &'b Param)> {
        let mut merged: Vec<(Option<&str>, &Param)> = vec![];
        let inherited = self
            .scopes
            .iter()
            .map(|(file, s)| (Some(file.as_str()), s.headers.as_slice()));
        for (file, layer) in inherited.chain([(None, own)]) {
            // A header here replaces inherited ones of the same name. A disabled one removes them.
            merged.retain(|(_, h)| !layer.iter().any(|l| l.name.eq_ignore_ascii_case(&h.name)));
            merged.extend(layer.iter().filter(|h| !h.disabled).map(|h| (file, h)));
        }
        merged
    }

    /// The inherited headers that will be sent with a request that has these headers of its own.
    pub fn inherited_headers(&self, own: &[Param]) -> Vec<InheritedHeader> {
        self.merge_headers(own)
            .into_iter()
            .filter_map(|(file, h)| {
                Some(InheritedHeader {
                    name: h.name.clone(),
                    value: h.value.clone(),
                    file: file?.to_string(),
                })
            })
            .collect()
    }

    /// Applies inheritance and substitutes variables.
    pub fn prepare(&self, values: &Values, request: &HttpRequest) -> Result<HttpRequest, String> {
        let mut out = request.clone();

        let merged = self.merge_headers(&request.headers);
        let mut headers: Vec<Param> = merged.into_iter().map(|(_, h)| h.clone()).collect();

        let inherited = self.scopes.iter().rev().find_map(|(_, s)| s.auth.clone());
        let own_authorization = request
            .headers
            .iter()
            .any(|h| !h.disabled && h.name.eq_ignore_ascii_case("authorization"));
        out.auth = match &request.auth {
            Some(auth) => Some(auth.clone()),
            None => inherited.filter(|a| !(own_authorization && a.sets_authorization())),
        }
        .filter(|a| a.kind != "none");

        let mut missing = vec![];
        let mut sub = |text: &mut String| -> Result<(), String> {
            *text = self.expand(text, values, &mut vec![], &mut missing)?;
            Ok(())
        };
        sub(&mut out.url)?;
        out.query.retain(|p| !p.disabled);
        for p in out.query.iter_mut().chain(headers.iter_mut()) {
            sub(&mut p.name)?;
            sub(&mut p.value)?;
        }
        if let Some(body) = &mut out.body {
            sub(&mut body.content)?;
            body.fields.retain(|p| !p.disabled);
            for p in &mut body.fields {
                sub(&mut p.name)?;
                sub(&mut p.value)?;
            }
        }
        if let Some(Auth { fields, .. }) = &mut out.auth {
            for (_, value) in fields {
                sub(value)?;
            }
        }
        out.headers = headers;
        if missing.is_empty() {
            Ok(out)
        } else {
            Err(format!("unresolved variables: {}", missing.join(", ")))
        }
    }
}

fn is_name(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_alphanumeric() || "_-.$".contains(c))
}

fn built_in(name: &str) -> Option<String> {
    Some(match name {
        "$uuid" => uuid::Uuid::new_v4().to_string(),
        "$timestamp" => SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs()
            .to_string(),
        "$isoDate" => time::OffsetDateTime::now_utc()
            .format(&time::format_description::well_known::Rfc3339)
            .ok()?,
        "$randomInt" => fastrand::u32(0..1000).to_string(),
        _ => return None,
    })
}
