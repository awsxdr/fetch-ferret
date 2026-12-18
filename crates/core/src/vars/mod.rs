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
    model::{Auth, HttpRequest, Param, ScopeConfig, ScopeScripts, VarDecl},
    yaml,
};

/// Values held by the app rather than the project, for the selected environment.
#[derive(Debug, Clone, Default)]
pub struct Values {
    /// Secrets typed in this session. Memory only.
    pub typed: HashMap<String, String>,
    /// Set by scripts in this session. Memory only. They win over every other source, and
    /// needn't be declared.
    pub script: HashMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[ts(export, export_to = "../../../src/lib/bindings/")]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Source {
    Typed,
    /// Set by a script this session.
    Script,
    SystemEnv {
        name: String,
    },
    DotEnv {
        name: String,
        file: String,
    },
    File,
}

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export, export_to = "../../../src/lib/bindings/")]
#[serde(rename_all = "camelCase")]
pub struct VariableInfo {
    pub name: String,
    /// False for a variable a script has set that the project doesn't declare.
    pub declared: bool,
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

pub struct Context {
    /// Project first, then folders from outermost to innermost, each with its file.
    scopes: Vec<(String, ScopeConfig)>,
    variables: BTreeMap<String, Variable>,
    /// What every env var that a variable links to holds right now. Read when the context is
    /// loaded, so a context is plain data and can be shared between threads.
    linked: HashMap<String, (String, Source)>,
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

impl Context {
    /// `path` is the request's path within `requests/`, or `None` for an unsaved request.
    pub fn load(
        root: &Path,
        path: Option<&str>,
        environment: Option<&str>,
        system: &dyn Fn(&str) -> Option<String>,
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

        // System first, then `.env.<environment>`, then `.env`.
        let read = |name: &str| -> Option<(String, Source)> {
            let name = name.to_string();
            if let Some(value) = system(&name) {
                return Some((value, Source::SystemEnv { name }));
            }
            dotenv.iter().find_map(|(file, vars)| {
                let value = vars.get(&name)?.clone();
                let (file, name) = (file.clone(), name.clone());
                Some((value, Source::DotEnv { name, file }))
            })
        };
        let mut linked = HashMap::new();
        for variable in variables.values() {
            let links = [Some(&variable.default), variable.overrides.as_ref()]
                .into_iter()
                .flatten()
                .filter_map(|d| d.env.as_deref());
            for name in links {
                if let Some(found) = read(name) {
                    linked.insert(name.to_string(), found);
                }
            }
        }

        Ok(Self {
            scopes,
            variables,
            linked,
        })
    }

    fn read_env(&self, name: &str) -> Option<(String, Source)> {
        self.linked.get(name).cloned()
    }

    /// Where a name gets its value, declared or not.
    fn find(&self, name: &str, values: &Values) -> Option<(String, Source)> {
        if let Some(value) = values.script.get(name) {
            return Some((value.clone(), Source::Script));
        }
        self.lookup(self.variables.get(name)?, values)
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
        let declared = self.variables.values().map(|variable| {
            let found = self.find(&variable.default.name, values);
            let secret = variable.default.secret;
            VariableInfo {
                name: variable.default.name.clone(),
                declared: true,
                secret,
                source: found.as_ref().map(|f| f.1.clone()),
                value: found.filter(|_| !secret).map(|f| f.0),
            }
        });
        let mut undeclared: Vec<_> = values
            .script
            .iter()
            .filter(|(name, _)| !self.variables.contains_key(*name))
            .map(|(name, value)| VariableInfo {
                name: name.clone(),
                declared: false,
                secret: false,
                source: Some(Source::Script),
                value: Some(value.clone()),
            })
            .collect();
        undeclared.sort_by(|a, b| a.name.cmp(&b.name));
        declared.chain(undeclared).collect()
    }

    /// The value a request would get for `name`, with nested variables expanded. `None` if
    /// nothing has a value for it.
    pub fn resolve(&self, name: &str, values: &Values) -> Result<Option<String>, String> {
        if let Some(value) = built_in(name) {
            return Ok(Some(value));
        }
        let Some((value, source)) = self.find(name, values) else {
            return Ok(None);
        };
        if source != Source::File {
            return Ok(Some(value));
        }
        let mut missing = vec![];
        let out = self.expand(&value, values, &mut vec![name.to_string()], &mut missing)?;
        match missing.is_empty() {
            true => Ok(Some(out)),
            false => Err(format!("unresolved variables: {}", missing.join(", "))),
        }
    }

    fn expand(
        &self,
        text: &str,
        values: &Values,
        stack: &mut Vec<String>,
        missing: &mut Vec<String>,
    ) -> Result<String, String> {
        Ok(self
            .expand_pair(text, values, stack, missing, Mask::Dots)?
            .0)
    }

    /// Whether a value found for `name` is a secret, and so shouldn't be shown. Anything a
    /// script set for a variable the project doesn't declare is treated as one, because it's
    /// usually a token.
    fn is_secret(&self, name: &str, source: &Source) -> bool {
        match self.variables.get(name) {
            Some(variable) => variable.default.secret,
            None => *source == Source::Script,
        }
    }

    /// Substitutes variables, returning the text to send and the same text with secrets masked.
    /// They're made together so that values that differ each time, like `{{$uuid}}`, agree.
    fn expand_pair(
        &self,
        text: &str,
        values: &Values,
        stack: &mut Vec<String>,
        missing: &mut Vec<String>,
        mask: Mask,
    ) -> Result<(String, String), String> {
        let (mut out, mut shown) = (String::new(), String::new());
        let mut rest = text;
        while let Some(open) = rest.find("{{") {
            out += &rest[..open];
            shown += &rest[..open];
            let after = &rest[open + 2..];
            let name = after.find("}}").map(|close| (&after[..close], close));
            let Some((raw, close)) = name.filter(|(n, _)| is_name(n.trim())) else {
                out += "{";
                shown += "{";
                rest = &rest[open + 1..];
                continue;
            };
            let name = raw.trim();
            rest = &after[close + 2..];
            if let Some(value) = built_in(name) {
                out += &value;
                shown += &value;
                continue;
            }
            match self.find(name, values) {
                // Only values written by hand are templates. Anything from a secret or the
                // environment is used exactly as it is.
                Some((value, Source::File)) => {
                    if stack.iter().any(|n| n == name) {
                        return Err(format!("the variable `{name}` refers to itself"));
                    }
                    stack.push(name.to_string());
                    let (real, masked) = self.expand_pair(&value, values, stack, missing, mask)?;
                    out += &real;
                    shown += &masked;
                    stack.pop();
                }
                Some((value, source)) => {
                    if self.is_secret(name, &source) {
                        match mask {
                            Mask::Dots => shown += MASK,
                            Mask::Variable => {
                                shown.push(VAR_OPEN);
                                shown += name;
                                shown.push(VAR_CLOSE);
                            }
                        }
                    } else {
                        shown += &value;
                    }
                    out += &value;
                }
                None => {
                    if !missing.iter().any(|n| n == name) {
                        missing.push(name.to_string());
                    }
                }
            }
        }
        Ok((out + rest, shown + rest))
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

    /// Substitutes variables in some text, such as a message to send.
    pub fn expand_text(&self, values: &Values, text: &str) -> Result<String, String> {
        let mut missing = vec![];
        let out = self.expand(text, values, &mut vec![], &mut missing)?;
        if missing.is_empty() {
            Ok(out)
        } else {
            Err(format!("unresolved variables: {}", missing.join(", ")))
        }
    }

    /// The project's and folders' scripts, outermost first. Each has a name for error messages,
    /// such as `project` or `orders folder`.
    pub fn scope_scripts(&self) -> Vec<(String, &ScopeScripts)> {
        self.scopes
            .iter()
            .map(|(file, scope)| {
                let name = match file.strip_suffix("/_folder.yaml") {
                    Some("requests") => "requests folder".to_string(),
                    Some(dir) => format!("{} folder", dir.trim_start_matches("requests/")),
                    None => "project".to_string(),
                };
                (name, &scope.scripts)
            })
            .collect()
    }

    /// Applies inheritance and substitutes variables.
    pub fn prepare(&self, values: &Values, request: &HttpRequest) -> Result<HttpRequest, String> {
        Ok(self.prepare_pair(values, request)?.0)
    }

    /// Like [`Self::prepare`], and also returns the request with secrets masked, for showing.
    pub fn prepare_pair(
        &self,
        values: &Values,
        request: &HttpRequest,
    ) -> Result<(HttpRequest, HttpRequest), String> {
        self.prepare_masked(values, request, Mask::Dots)
    }

    /// Like [`Self::prepare_pair`], but a secret is marked with its variable's name between
    /// [`VAR_OPEN`] and [`VAR_CLOSE`] instead of with dots. For writing a command that reads the
    /// secrets from the environment.
    pub fn prepare_with_names(
        &self,
        values: &Values,
        request: &HttpRequest,
    ) -> Result<(HttpRequest, HttpRequest), String> {
        self.prepare_masked(values, request, Mask::Variable)
    }

    fn prepare_masked(
        &self,
        values: &Values,
        request: &HttpRequest,
        mask: Mask,
    ) -> Result<(HttpRequest, HttpRequest), String> {
        let mut out = request.clone();

        let merged = self.merge_headers(&request.headers);
        out.headers = merged.into_iter().map(|(_, h)| h.clone()).collect();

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

        out.query.retain(|p| !p.disabled);
        if let Some(body) = &mut out.body {
            body.fields.retain(|p| !p.disabled);
        }
        // From here the two requests have exactly the same shape.
        let mut shown = out.clone();

        let mut missing = vec![];
        let mut sub = |real: &mut String, masked: &mut String| -> Result<(), String> {
            let (r, m) = self.expand_pair(real, values, &mut vec![], &mut missing, mask)?;
            *real = r;
            *masked = m;
            Ok(())
        };
        sub(&mut out.url, &mut shown.url)?;
        for (p, q) in out
            .query
            .iter_mut()
            .chain(out.headers.iter_mut())
            .zip(shown.query.iter_mut().chain(shown.headers.iter_mut()))
        {
            sub(&mut p.name, &mut q.name)?;
            sub(&mut p.value, &mut q.value)?;
        }
        if let (Some(body), Some(shown_body)) = (&mut out.body, &mut shown.body) {
            sub(&mut body.content, &mut shown_body.content)?;
            for (p, q) in body.fields.iter_mut().zip(shown_body.fields.iter_mut()) {
                sub(&mut p.name, &mut q.name)?;
                sub(&mut p.value, &mut q.value)?;
            }
        }
        if let (
            Some(Auth { fields, .. }),
            Some(Auth {
                fields: shown_fields,
                ..
            }),
        ) = (&mut out.auth, &mut shown.auth)
        {
            for ((_, value), (_, masked)) in fields.iter_mut().zip(shown_fields.iter_mut()) {
                sub(value, masked)?;
            }
        }
        if missing.is_empty() {
            Ok((out, shown))
        } else {
            Err(format!("unresolved variables: {}", missing.join(", ")))
        }
    }
}

/// What a secret is shown as.
pub const MASK: &str = "••••••";

/// Around a secret's variable name, where [`Context::prepare_with_names`] leaves one. These are
/// private-use characters, which won't turn up in real text.
pub const VAR_OPEN: char = '\u{E000}';
pub const VAR_CLOSE: char = '\u{E001}';

/// How a secret is written in the masked copy of a request.
#[derive(Clone, Copy)]
enum Mask {
    Dots,
    Variable,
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
