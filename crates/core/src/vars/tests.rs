use super::*;
use crate::model::{Auth, Body, BodyType, HttpRequest, Param};
use std::{collections::HashMap, fs, path::PathBuf};

struct Fixture {
    dir: tempfile::TempDir,
    system: HashMap<String, String>,
    values: Values,
    env: Option<String>,
}

impl Fixture {
    fn new() -> Self {
        let f = Self {
            dir: tempfile::tempdir().unwrap(),
            system: HashMap::new(),
            values: Values::default(),
            env: Some("local".into()),
        };
        f.file("project.yaml", "format: 1\nname: test\n")
            .file("environments/local.yaml", "")
    }
    fn file(self, path: &str, text: &str) -> Self {
        let full: PathBuf = self.dir.path().join(path);
        fs::create_dir_all(full.parent().unwrap()).unwrap();
        fs::write(full, text).unwrap();
        self
    }
    fn system(mut self, k: &str, v: &str) -> Self {
        self.system.insert(k.into(), v.into());
        self
    }
    fn typed(mut self, k: &str, v: &str) -> Self {
        self.values.typed.insert(k.into(), v.into());
        self
    }
    fn scripted(mut self, k: &str, v: &str) -> Self {
        self.values.script.insert(k.into(), v.into());
        self
    }
    fn resolve(&self, name: &str) -> Result<Option<String>, String> {
        let lookup = |k: &str| self.system.get(k).cloned();
        Context::load(self.dir.path(), None, self.env.as_deref(), &lookup)
            .unwrap()
            .resolve(name, &self.values)
    }
    fn prepare_at(&self, path: Option<&str>, req: &HttpRequest) -> Result<HttpRequest, String> {
        let lookup = |k: &str| self.system.get(k).cloned();
        Context::load(self.dir.path(), path, self.env.as_deref(), &lookup)?
            .prepare(&self.values, req)
    }
    fn url(&self, template: &str) -> Result<String, String> {
        self.prepare_at(None, &get(template)).map(|r| r.url)
    }
    fn describe(&self) -> Vec<VariableInfo> {
        let lookup = |k: &str| self.system.get(k).cloned();
        Context::load(self.dir.path(), None, self.env.as_deref(), &lookup)
            .unwrap()
            .describe(&self.values)
    }
}

fn get(url: &str) -> HttpRequest {
    HttpRequest {
        method: "GET".into(),
        url: url.into(),
        ..Default::default()
    }
}
fn p(name: &str, value: &str) -> Param {
    Param {
        name: name.into(),
        value: value.into(),
        ..Param::default()
    }
}

const ENV: &str = "environments/local.yaml";
const PROJECT: &str = "project.yaml";

/// A project whose Default environment declares `default`, with `local` overriding it with `local`.
fn layers(default: &str, local: &str) -> Fixture {
    Fixture::new().file(PROJECT, default).file(ENV, local)
}

const LINKED: &str = "vars:\n  url:\n    env: URL\n    value: default-value\n";
const OWN_VALUE: &str = "vars:\n  url: local-value\n";
const OWN_LINK: &str = "vars:\n  url:\n    env: LOCAL_URL\n";
const OWN_BOTH: &str = "vars:\n  url:\n    env: LOCAL_URL\n    value: local-value\n";

// Non-secret values.
#[test]
fn the_default_value_is_used_when_nothing_overrides_it() {
    assert_eq!(layers(LINKED, "").url("{{url}}").unwrap(), "default-value");
}
#[test]
fn the_default_env_var_beats_the_default_value() {
    let f = layers(LINKED, "").system("URL", "default-env");
    assert_eq!(f.url("{{url}}").unwrap(), "default-env");
}
#[test]
fn an_environment_value_beats_the_default_value() {
    assert_eq!(
        layers(LINKED, OWN_VALUE).url("{{url}}").unwrap(),
        "local-value"
    );
}
#[test]
fn an_environment_value_beats_the_default_env_var() {
    let f = layers(LINKED, OWN_VALUE).system("URL", "default-env");
    assert_eq!(f.url("{{url}}").unwrap(), "local-value");
}
#[test]
fn an_environment_env_var_beats_its_own_value() {
    let f = layers(LINKED, OWN_BOTH).system("LOCAL_URL", "local-env");
    assert_eq!(f.url("{{url}}").unwrap(), "local-env");
}
#[test]
fn an_unset_environment_env_var_falls_back_to_its_own_value() {
    let f = layers(LINKED, OWN_BOTH).system("URL", "default-env");
    assert_eq!(f.url("{{url}}").unwrap(), "local-value");
}
#[test]
fn an_unset_environment_env_var_with_no_value_falls_back_to_the_default_value() {
    let f = layers(LINKED, OWN_LINK).system("URL", "default-env");
    // Overriding the link replaces the default's link, so URL is not consulted.
    assert_eq!(f.url("{{url}}").unwrap(), "default-value");
}
#[test]
fn with_the_default_environment_selected_no_overrides_apply() {
    let mut f = layers(LINKED, OWN_VALUE);
    f.env = None;
    assert_eq!(f.url("{{url}}").unwrap(), "default-value");
}

// .env files are a source for env var links.
#[test]
fn dotenv_beats_the_value() {
    let f = layers(LINKED, "").file(".env", "URL=dotenv\n");
    assert_eq!(f.url("{{url}}").unwrap(), "dotenv");
}
#[test]
fn environment_dotenv_beats_plain_dotenv() {
    let f = layers(LINKED, "")
        .file(".env", "URL=dotenv\n")
        .file(".env.local", "URL=local\n");
    assert_eq!(f.url("{{url}}").unwrap(), "local");
}
#[test]
fn system_env_beats_dotenv() {
    let f = layers(LINKED, "")
        .file(".env.local", "URL=local\n")
        .system("URL", "system");
    assert_eq!(f.url("{{url}}").unwrap(), "system");
}
#[test]
fn env_vars_are_only_read_when_linked() {
    let f = layers("vars:\n  url: plain\n", "").system("url", "system");
    assert_eq!(f.url("{{url}}").unwrap(), "plain");
}

// Only the Default environment decides which variables exist.
#[test]
fn an_environment_cannot_introduce_a_variable() {
    let f = layers("", OWN_VALUE);
    assert_eq!(f.url("{{url}}").unwrap_err(), "unresolved variables: url");
}
#[test]
fn folders_do_not_define_variables() {
    let f = Fixture::new().file("requests/a/_folder.yaml", "vars:\n  x: folder\n");
    assert!(f.prepare_at(Some("a/r.http.yaml"), &get("{{x}}")).is_err());
}

// Secrets.
const SECRET: &str = "vars:\n  key:\n    secret: true\n    env: KEY\n";
const SECRET_OWN_LINK: &str = "vars:\n  key:\n    env: PROD_KEY\n";

#[test]
fn a_secret_can_be_typed() {
    assert_eq!(
        layers(SECRET, "")
            .typed("key", "s3")
            .url("{{key}}")
            .unwrap(),
        "s3"
    );
}
#[test]
fn a_typed_secret_beats_the_env_var() {
    let f = layers(SECRET, "")
        .system("KEY", "sys")
        .typed("key", "typed");
    assert_eq!(f.url("{{key}}").unwrap(), "typed");
}
#[test]
fn a_secret_inherits_the_default_env_var() {
    assert_eq!(
        layers(SECRET, "")
            .system("KEY", "sys")
            .url("{{key}}")
            .unwrap(),
        "sys"
    );
}
#[test]
fn a_secret_can_be_linked_differently_per_environment() {
    let f = layers(SECRET, SECRET_OWN_LINK)
        .system("KEY", "dev")
        .system("PROD_KEY", "prod");
    assert_eq!(f.url("{{key}}").unwrap(), "prod");
}
#[test]
fn a_secret_whose_own_env_var_is_unset_does_not_fall_back_to_the_default_secret() {
    let f = layers(SECRET, SECRET_OWN_LINK).system("KEY", "dev-token");
    assert_eq!(f.url("{{key}}").unwrap_err(), "unresolved variables: key");
}
#[test]
fn a_secret_never_uses_a_value_from_the_default_file() {
    let f = layers("vars:\n  key:\n    secret: true\n    value: oops\n", "");
    assert!(f.url("{{key}}").is_err());
}
#[test]
fn a_secret_never_uses_a_value_from_an_environment_file() {
    let f = layers(SECRET, "vars:\n  key: oops\n");
    assert!(f.url("{{key}}").is_err());
}
#[test]
fn an_environment_cannot_make_a_secret_not_secret() {
    let f = layers(
        SECRET,
        "vars:\n  key:\n    secret: false\n    value: oops\n",
    );
    assert!(f.url("{{key}}").is_err());
}
#[test]
fn a_secret_value_is_not_treated_as_a_template() {
    let f = layers("vars:\n  other: leaked\n  key:\n    secret: true\n", "")
        .typed("key", "pa{{other}}ss");
    assert_eq!(f.url("{{key}}").unwrap(), "pa{{other}}ss");
}
#[test]
fn a_value_from_an_env_var_is_not_treated_as_a_template() {
    let f = layers("vars:\n  other: leaked\n  url:\n    env: URL\n", "").system("URL", "{{other}}");
    assert_eq!(f.url("{{url}}").unwrap(), "{{other}}");
}
#[test]
fn describing_variables_never_includes_a_secret_value() {
    let f = layers(SECRET, "").system("KEY", "hunter2");
    let info = &f.describe()[0];
    assert!(info.secret && info.value.is_none());
    assert_eq!(info.source, Some(Source::SystemEnv { name: "KEY".into() }));
    assert!(!format!("{info:?}").contains("hunter2"));
}

// Templates.
#[test]
fn values_can_refer_to_other_variables() {
    let f = layers(
        "vars:\n  port: 5000\n  base: \"http://localhost:{{port}}\"\n",
        "vars:\n  port: 8080\n",
    );
    assert_eq!(
        f.url("{{base}}/orders").unwrap(),
        "http://localhost:8080/orders"
    );
}
#[test]
fn a_cycle_is_an_error() {
    let f = layers("vars:\n  a: \"{{b}}\"\n  b: \"{{a}}\"\n", "");
    assert!(f.url("{{a}}").unwrap_err().contains("refers to itself"));
}
#[test]
fn every_unresolved_name_is_reported_once() {
    let mut req = get("{{base}}/{{id}}");
    req.headers = vec![p("X", "{{id}}")];
    assert_eq!(
        Fixture::new().prepare_at(None, &req).unwrap_err(),
        "unresolved variables: base, id"
    );
}
#[test]
fn braces_that_are_not_variables_are_left_alone() {
    let mut req = get("http://x");
    req.body = Some(Body {
        kind: BodyType::Json,
        content: "{\"a\":{{\"b\":1}}".into(),
        fields: vec![],
    });
    let out = Fixture::new().prepare_at(None, &req).unwrap();
    assert_eq!(out.body.unwrap().content, "{\"a\":{{\"b\":1}}");
}
#[test]
fn built_in_values() {
    let f = Fixture::new();
    assert_eq!(f.url("{{$uuid}}").unwrap().len(), 36);
    assert!(f.url("{{$timestamp}}").unwrap().parse::<u64>().is_ok());
    assert!(f.url("{{$isoDate}}").unwrap().ends_with('Z'));
    assert!(f.url("{{$randomInt}}").unwrap().parse::<u32>().is_ok());
    assert!(f.url("{{$nope}}").is_err());
}

// Headers and auth.
#[test]
fn headers_merge_and_the_nearest_wins() {
    let f = Fixture::new()
        .file(
            "project.yaml",
            "headers:\n  Accept: text/plain\n  X-Project: p\n",
        )
        .file(
            "requests/a/_folder.yaml",
            "headers:\n  accept: application/json\n  X-Folder: f\n",
        );
    let mut req = get("http://x");
    req.headers = vec![p("X-Request", "r")];
    let out = f.prepare_at(Some("a/r.http.yaml"), &req).unwrap();
    assert_eq!(
        out.headers,
        [
            p("X-Project", "p"),
            p("accept", "application/json"),
            p("X-Folder", "f"),
            p("X-Request", "r")
        ]
    );
}
#[test]
fn inherited_headers_are_listed_with_where_they_come_from() {
    let f = Fixture::new()
        .file(
            "project.yaml",
            "headers:\n  Accept: text/plain\n  X-Project: \"{{p}}\"\n  X-Off: x\n",
        )
        .file(
            "requests/a/_folder.yaml",
            "headers:\n  accept: application/json\n",
        );
    let lookup = |_: &str| None;
    let context = Context::load(f.dir.path(), Some("a/r.http.yaml"), None, &lookup).unwrap();
    let own = [
        p("X-Mine", "1"),
        Param {
            disabled: true,
            ..p("x-off", "")
        },
    ];
    let header = |name: &str, value: &str, file: &str| InheritedHeader {
        name: name.into(),
        value: value.into(),
        file: file.into(),
    };
    assert_eq!(
        context.inherited_headers(&own),
        [
            header("X-Project", "{{p}}", "project.yaml"),
            header("accept", "application/json", "requests/a/_folder.yaml"),
        ]
    );
}
#[test]
fn a_disabled_header_switches_off_an_inherited_one() {
    let f = Fixture::new().file("project.yaml", "headers:\n  X-Trace: \"on\"\n");
    let mut req = get("http://x");
    req.headers = vec![Param {
        disabled: true,
        ..p("x-trace", "")
    }];
    assert!(f.prepare_at(None, &req).unwrap().headers.is_empty());
}
#[test]
fn auth_is_inherited_whole_from_the_nearest_scope() {
    let f = Fixture::new()
        .file(
            "project.yaml",
            "auth:\n  type: basic\n  username: u\n  password: p\n",
        )
        .file(
            "requests/a/_folder.yaml",
            "auth:\n  type: bearer\n  token: abc\n",
        );
    let auth = f
        .prepare_at(Some("a/r.http.yaml"), &get("http://x"))
        .unwrap()
        .auth
        .unwrap();
    assert_eq!(auth, Auth::new("bearer", &[("token", "abc")]));
}
#[test]
fn type_none_opts_out() {
    let f = Fixture::new().file(
        "project.yaml",
        "auth:\n  type: bearer\n  token: \"{{missing}}\"\n",
    );
    let req = HttpRequest {
        auth: Some(Auth::new("none", &[])),
        ..get("http://x")
    };
    assert_eq!(f.prepare_at(None, &req).unwrap().auth, None);
}
#[test]
fn an_explicit_authorization_header_beats_inherited_auth() {
    let f = Fixture::new().file(
        "project.yaml",
        "auth:\n  type: bearer\n  token: inherited\n",
    );
    let mut req = get("http://x");
    req.headers = vec![p("Authorization", "mine")];
    let out = f.prepare_at(None, &req).unwrap();
    assert_eq!(
        (out.auth, out.headers),
        (None, vec![p("Authorization", "mine")])
    );
}
#[test]
fn variables_in_auth_are_resolved() {
    let f = layers(SECRET, "").typed("key", "abc");
    let req = HttpRequest {
        auth: Some(Auth::new("bearer", &[("token", "{{key}}")])),
        ..get("http://x")
    };
    assert_eq!(
        f.prepare_at(None, &req).unwrap().auth.unwrap().get("token"),
        "abc"
    );
}

// Broken files.
#[test]
fn a_merge_conflict_in_an_environment_is_named() {
    let f = Fixture::new().file(
        ENV,
        "<<<<<<< HEAD\nvars:\n  a: 1\n=======\nvars:\n  a: 2\n>>>>>>> theirs\n",
    );
    assert_eq!(
        f.url("x").unwrap_err(),
        "environments/local.yaml has merge conflicts"
    );
}
#[test]
fn an_environment_name_cannot_escape_the_project() {
    let mut f = Fixture::new();
    f.env = Some("../../etc".into());
    assert!(f.url("x").is_err());
}

// Values set by scripts.
#[test]
fn a_script_value_beats_every_other_source() {
    let f = layers(LINKED, OWN_VALUE)
        .system("URL", "env")
        .scripted("url", "scripted");
    assert_eq!(f.url("{{url}}").unwrap(), "scripted");
}
#[test]
fn a_script_value_beats_a_typed_secret() {
    let f = layers(SECRET, "")
        .typed("key", "typed")
        .scripted("key", "scripted");
    assert_eq!(f.url("{{key}}").unwrap(), "scripted");
}
#[test]
fn an_undeclared_script_value_can_be_used_in_a_request() {
    let f = Fixture::new().scripted("token", "abc");
    assert_eq!(f.url("/{{token}}").unwrap(), "/abc");
}
#[test]
fn a_script_value_is_used_exactly_as_set() {
    let f = layers("vars:\n  other: x\n", "").scripted("token", "{{other}}");
    assert_eq!(f.url("{{token}}").unwrap(), "{{other}}");
}
#[test]
fn a_script_value_is_reported_as_the_source() {
    let f = layers(LINKED, "").scripted("url", "scripted");
    let info = &f.describe()[0];
    assert_eq!(info.source, Some(Source::Script));
    assert_eq!(info.value.as_deref(), Some("scripted"));
    assert!(info.declared);
}
#[test]
fn a_script_value_for_a_secret_stays_hidden() {
    let f = layers(SECRET, "").scripted("key", "scripted");
    assert_eq!(f.describe()[0].value, None);
}
#[test]
fn undeclared_script_values_are_listed_after_the_declared_variables() {
    let f = layers("vars:\n  b: 1\n", "")
        .scripted("zeta", "1")
        .scripted("alpha", "2");
    let names: Vec<_> = f
        .describe()
        .into_iter()
        .map(|v| (v.name, v.declared))
        .collect();
    assert_eq!(
        names,
        [
            ("b".into(), true),
            ("alpha".into(), false),
            ("zeta".into(), false)
        ]
    );
}

// Reading a variable from a script.
#[test]
fn resolve_expands_nested_variables() {
    let f = layers("vars:\n  base: http://x\n  url: \"{{base}}/v1\"\n", "");
    assert_eq!(f.resolve("url").unwrap().as_deref(), Some("http://x/v1"));
}
#[test]
fn resolve_returns_nothing_for_an_unknown_variable() {
    assert_eq!(Fixture::new().resolve("nope").unwrap(), None);
}
#[test]
fn resolve_returns_nothing_for_a_secret_with_no_value() {
    assert_eq!(layers(SECRET, "").resolve("key").unwrap(), None);
}
#[test]
fn resolve_reports_what_a_nested_reference_is_missing() {
    let f = layers("vars:\n  url: \"{{base}}/v1\"\n", "");
    assert!(f.resolve("url").unwrap_err().contains("base"));
}
#[test]
fn resolve_supports_built_ins() {
    let uuid = Fixture::new().resolve("$uuid").unwrap().unwrap();
    assert_eq!(uuid.len(), 36);
}

#[test]
fn text_can_be_expanded_and_says_what_is_missing() {
    let f = layers("vars:\n  id: 7\n", "");
    let lookup = |_: &str| None;
    let context = Context::load(f.dir.path(), None, f.env.as_deref(), &lookup).unwrap();
    assert_eq!(
        context
            .expand_text(&f.values, "{\"order\": {{id}}}")
            .unwrap(),
        "{\"order\": 7}"
    );
    let e = context
        .expand_text(&f.values, "{{id}} {{nope}}")
        .unwrap_err();
    assert!(e.contains("nope"), "{e}");
}

// Masking secrets for display.
fn pair(f: &Fixture, req: &HttpRequest) -> (HttpRequest, HttpRequest) {
    let lookup = |k: &str| f.system.get(k).cloned();
    Context::load(f.dir.path(), None, f.env.as_deref(), &lookup)
        .unwrap()
        .prepare_pair(&f.values, req)
        .unwrap()
}

fn request_with_secret_everywhere() -> HttpRequest {
    HttpRequest {
        method: "POST".into(),
        url: "http://x/{{key}}?plain={{open}}".into(),
        query: vec![p("k", "{{key}}")],
        headers: vec![p("X-Key", "Bearer {{key}}"), p("X-Open", "{{open}}")],
        body: Some(Body {
            kind: BodyType::Json,
            content: "{\"k\": \"{{key}}\"}".into(),
            fields: vec![],
        }),
        auth: Some(Auth::new("bearer", &[("token", "{{key}}")])),
        ..HttpRequest::default()
    }
}

const WITH_SECRET: &str =
    "vars:\n  key:\n    secret: true\n    env: KEY\n  open: visible\n  wrapped: \"id={{key}}\"\n";

#[test]
fn secrets_are_masked_everywhere_in_the_copy_for_showing() {
    let f = layers(WITH_SECRET, "").system("KEY", "hunter2");
    let (real, shown) = pair(&f, &request_with_secret_everywhere());
    assert_eq!(real.url, "http://x/hunter2?plain=visible");
    assert_eq!(shown.url, format!("http://x/{MASK}?plain=visible"));
    assert_eq!(real.query[0].value, "hunter2");
    assert_eq!(shown.query[0].value, MASK);
    assert_eq!(real.headers[0].value, "Bearer hunter2");
    assert_eq!(shown.headers[0].value, format!("Bearer {MASK}"));
    assert_eq!(shown.headers[1].value, "visible");
    assert_eq!(
        shown.body.as_ref().unwrap().content,
        format!("{{\"k\": \"{MASK}\"}}")
    );
    assert_eq!(real.auth.as_ref().unwrap().get("token"), "hunter2");
    assert_eq!(shown.auth.as_ref().unwrap().get("token"), MASK);
    let json = format!("{shown:?}");
    assert!(!json.contains("hunter2"), "{json}");
}

#[test]
fn a_typed_secret_is_masked_too() {
    let f = layers("vars:\n  key:\n    secret: true\n", "").typed("key", "typed-value");
    let (real, shown) = pair(&f, &get("http://x/{{key}}"));
    assert_eq!(real.url, "http://x/typed-value");
    assert_eq!(shown.url, format!("http://x/{MASK}"));
}

#[test]
fn a_secret_inside_another_variable_is_still_masked() {
    let f = layers(WITH_SECRET, "").system("KEY", "hunter2");
    let (real, shown) = pair(&f, &get("http://x/{{wrapped}}"));
    assert_eq!(real.url, "http://x/id=hunter2");
    assert_eq!(shown.url, format!("http://x/id={MASK}"));
}

#[test]
fn values_a_script_set_for_undeclared_variables_are_masked() {
    let f = Fixture::new().scripted("token", "abc123");
    let (real, shown) = pair(&f, &get("http://x/{{token}}"));
    assert_eq!(real.url, "http://x/abc123");
    assert_eq!(shown.url, format!("http://x/{MASK}"));
}

#[test]
fn values_a_script_set_for_declared_variables_follow_the_declaration() {
    let f = layers("vars:\n  plain: a\n  key:\n    secret: true\n", "")
        .scripted("plain", "visible-now")
        .scripted("key", "scripted-secret");
    let (real, shown) = pair(&f, &get("http://x/{{plain}}/{{key}}"));
    assert_eq!(real.url, "http://x/visible-now/scripted-secret");
    assert_eq!(shown.url, format!("http://x/visible-now/{MASK}"));
}

#[test]
fn values_that_differ_each_time_agree_between_the_two_copies() {
    let f = Fixture::new();
    let (real, shown) = pair(&f, &get("http://x/{{$uuid}}/{{$randomInt}}"));
    assert_eq!(real.url, shown.url);
}

#[test]
fn preparing_for_display_does_not_change_what_is_sent() {
    let f = layers(WITH_SECRET, "").system("KEY", "hunter2");
    let request = request_with_secret_everywhere();
    let (real, _) = pair(&f, &request);
    assert_eq!(real.url, "http://x/hunter2?plain=visible");
    assert_eq!(real.headers.len(), 2);
}
