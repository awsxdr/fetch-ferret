use serde_json::{Value, json};

use super::*;
use crate::{
    model::{BodyType, HttpRequest, ScopeConfig},
    project, yaml,
};

fn convert_one(collection: Value) -> PostmanImport {
    convert(&[("collection.json".into(), collection.to_string())]).unwrap()
}

fn file<'a>(c: &'a PostmanImport, path: &str) -> &'a str {
    &c.files
        .iter()
        .find(|f| f.path == path)
        .unwrap_or_else(|| {
            panic!(
                "no {path}. Files: {:?}",
                c.files.iter().map(|f| &f.path).collect::<Vec<_>>()
            )
        })
        .content
}

fn request(c: &PostmanImport, path: &str) -> HttpRequest {
    yaml::read_request(file(c, path)).unwrap()
}

fn project_config(c: &PostmanImport) -> ScopeConfig {
    yaml::read(file(c, "project.yaml")).unwrap()
}

fn messages(c: &PostmanImport, kind: PostmanReportKind) -> Vec<String> {
    c.report
        .iter()
        .filter(|r| r.kind == kind)
        .map(|r| format!("{}: {}", r.subject, r.message))
        .collect()
}

fn simple(request: Value) -> Value {
    json!({
        "info": { "name": "Shop", "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json" },
        "item": [{ "name": "one", "request": request }]
    })
}

#[test]
fn a_collection_becomes_a_project_with_folders_and_requests() {
    let c = convert_one(json!({
        "info": { "name": "Shop API" },
        "item": [
            { "name": "Orders", "item": [
                { "name": "List orders", "request": { "method": "GET", "url": "{{baseUrl}}/orders" } },
                { "name": "Create order", "request": { "method": "post", "url": { "raw": "{{baseUrl}}/orders" } } },
            ]},
            { "name": "Ping", "request": "https://x.test/ping" },
        ],
        "variable": [{ "key": "baseUrl", "value": "https://api.test" }]
    }));
    assert_eq!(c.name, "Shop API");
    assert_eq!((c.requests, c.folders), (3, 1));
    assert_eq!(
        request(&c, "requests/Orders/List orders.http.yaml").url,
        "{{baseUrl}}/orders"
    );
    assert_eq!(
        request(&c, "requests/Orders/Create order.http.yaml").method,
        "POST"
    );
    assert_eq!(
        request(&c, "requests/Ping.http.yaml").url,
        "https://x.test/ping"
    );
    let vars = project_config(&c).vars;
    assert_eq!(vars[0].name, "baseUrl");
    assert_eq!(vars[0].value.as_deref(), Some("https://api.test"));
}

#[test]
fn urls_are_split_into_a_path_and_query_parameters() {
    let c = convert_one(simple(json!({
        "method": "GET",
        "url": {
            "raw": "{{base}}/users/:id?page=2&q=a%20b&off=1",
            "query": [
                { "key": "page", "value": "2" },
                { "key": "q", "value": "a b" },
                { "key": "off", "value": "1", "disabled": true },
            ],
            "variable": [{ "key": "id", "value": "42" }]
        }
    })));
    let r = request(&c, "requests/one.http.yaml");
    assert_eq!(r.url, "{{base}}/users/42");
    assert_eq!(r.query.len(), 3);
    assert_eq!(
        (r.query[1].name.as_str(), r.query[1].value.as_str()),
        ("q", "a b")
    );
    assert!(r.query[2].disabled);
}

#[test]
fn a_query_in_a_plain_url_is_taken_apart_and_decoded() {
    let c = convert_one(simple(
        json!({ "method": "GET", "url": "https://x.test/s?q=a%20b&n=1#top" }),
    ));
    let r = request(&c, "requests/one.http.yaml");
    assert_eq!(r.url, "https://x.test/s");
    assert_eq!(r.query[0].value, "a b");
}

#[test]
fn a_path_variable_with_no_value_becomes_a_variable() {
    let c = convert_one(simple(json!({
        "method": "GET",
        "url": { "raw": "https://x.test/users/:id", "variable": [{ "key": "id", "value": "" }] }
    })));
    assert_eq!(
        request(&c, "requests/one.http.yaml").url,
        "https://x.test/users/{{id}}"
    );
    assert!(
        messages(&c, PostmanReportKind::Changed)
            .iter()
            .any(|m| m.contains(":id"))
    );
}

#[test]
fn headers_keep_order_and_disabled_state() {
    let c = convert_one(simple(json!({
        "method": "GET", "url": "https://x.test",
        "header": [
            { "key": "X-A", "value": "1" },
            { "key": "X-B", "value": "2", "disabled": true },
        ]
    })));
    let r = request(&c, "requests/one.http.yaml");
    assert_eq!(r.headers[0].name, "X-A");
    assert!(r.headers[1].disabled);
}

#[test]
fn raw_bodies_become_the_right_type() {
    let body = |language: Option<&str>, header: Option<&str>| {
        let mut b = json!({ "mode": "raw", "raw": "{\"a\":1}" });
        if let Some(l) = language {
            b["options"] = json!({ "raw": { "language": l } });
        }
        let mut r = json!({ "method": "POST", "url": "https://x.test", "body": b });
        if let Some(h) = header {
            r["header"] = json!([{ "key": "Content-Type", "value": h }]);
        }
        let c = convert_one(simple(r));
        request(&c, "requests/one.http.yaml")
    };
    let r = body(Some("json"), Some("application/json"));
    assert_eq!(r.body.as_ref().unwrap().kind, BodyType::Json);
    assert!(r.headers.is_empty(), "the type sends it by itself");
    assert_eq!(
        body(None, Some("application/json")).body.unwrap().kind,
        BodyType::Json
    );
    assert_eq!(body(Some("xml"), None).body.unwrap().kind, BodyType::Xml);
    let r = body(Some("text"), None);
    assert_eq!(r.body.unwrap().kind, BodyType::Text);
    let r = body(Some("html"), None);
    assert_eq!(r.headers[0].value, "text/html");
}

#[test]
fn form_bodies_and_files() {
    let c = convert_one(simple(json!({
        "method": "POST", "url": "https://x.test",
        "body": { "mode": "urlencoded", "urlencoded": [
            { "key": "a", "value": "1" }, { "key": "b", "value": "2", "disabled": true } ] }
    })));
    let b = request(&c, "requests/one.http.yaml").body.unwrap();
    assert_eq!(b.kind, BodyType::Form);
    assert!(b.fields[1].disabled);

    let c = convert_one(simple(json!({
        "method": "POST", "url": "https://x.test",
        "header": [{ "key": "Content-Type", "value": "multipart/form-data" }],
        "body": { "mode": "formdata", "formdata": [
            { "key": "name", "value": "Ada", "type": "text" },
            { "key": "avatar", "type": "file", "src": ["me.png"] } ] }
    })));
    let r = request(&c, "requests/one.http.yaml");
    let b = r.body.unwrap();
    assert_eq!(b.kind, BodyType::Multipart);
    assert!(b.fields[1].file && b.fields[1].value == "me.png");
    assert!(r.headers.is_empty(), "the boundary is added when it's sent");

    let c = convert_one(simple(json!({
        "method": "PUT", "url": "https://x.test",
        "body": { "mode": "file", "file": { "src": "data/in.bin" } }
    })));
    let b = request(&c, "requests/one.http.yaml").body.unwrap();
    assert_eq!(
        (b.kind, b.content.as_str()),
        (BodyType::File, "data/in.bin")
    );
}

#[test]
fn graphql_is_sent_as_json() {
    let c = convert_one(simple(json!({
        "method": "POST", "url": "https://x.test/graphql",
        "body": { "mode": "graphql", "graphql": { "query": "{ me { id } }", "variables": "{\"a\": 1}" } }
    })));
    let b = request(&c, "requests/one.http.yaml").body.unwrap();
    assert_eq!(b.kind, BodyType::Json);
    let parsed: Value = serde_json::from_str(&b.content).unwrap();
    assert_eq!(parsed["query"], "{ me { id } }");
    assert_eq!(parsed["variables"]["a"], 1);
    assert!(
        messages(&c, PostmanReportKind::Changed)
            .iter()
            .any(|m| m.contains("GraphQL"))
    );
}

#[test]
fn auth_types_map_and_inherit() {
    let with = |auth: Value| {
        let c = convert_one(simple(
            json!({ "method": "GET", "url": "https://x.test", "auth": auth }),
        ));
        (request(&c, "requests/one.http.yaml").auth, c)
    };
    let (a, _) =
        with(json!({ "type": "bearer", "bearer": [{ "key": "token", "value": "{{token}}" }] }));
    assert_eq!(a.unwrap().get("token"), "{{token}}");
    let (a, _) = with(json!({ "type": "basic", "basic": [
        { "key": "username", "value": "ada" }, { "key": "password", "value": "{{pw}}" }] }));
    let a = a.unwrap();
    assert_eq!(
        (a.kind.as_str(), a.get("username"), a.get("password")),
        ("basic", "ada", "{{pw}}")
    );
    let (a, _) = with(json!({ "type": "apikey", "apikey": [
        { "key": "key", "value": "X-Key" }, { "key": "value", "value": "{{k}}" }, { "key": "in", "value": "query" }] }));
    let a = a.unwrap();
    assert_eq!((a.get("key"), a.get("in")), ("X-Key", "query"));
    let (a, _) = with(json!({ "type": "awsv4", "awsv4": [
        { "key": "accessKey", "value": "AK" }, { "key": "secretKey", "value": "{{sk}}" },
        { "key": "region", "value": "eu-west-1" }, { "key": "service", "value": "s3" }] }));
    assert_eq!(a.unwrap().get("region"), "eu-west-1");
    let (a, _) = with(json!({ "type": "noauth" }));
    assert_eq!(a.unwrap().kind, "none");
    // The older shape, where the fields are a map.
    let (a, _) = with(json!({ "type": "bearer", "bearer": { "token": "{{t}}" } }));
    assert_eq!(a.unwrap().get("token"), "{{t}}");
    let (a, c) = with(json!({ "type": "digest", "digest": [] }));
    assert!(a.is_none());
    assert!(
        messages(&c, PostmanReportKind::Skipped)
            .iter()
            .any(|m| m.contains("digest"))
    );
}

#[test]
fn oauth2_maps_the_supported_grants() {
    let c = convert_one(simple(json!({
        "method": "GET", "url": "https://x.test",
        "auth": { "type": "oauth2", "oauth2": [
            { "key": "grant_type", "value": "authorization_code_with_pkce" },
            { "key": "accessTokenUrl", "value": "https://id.test/token" },
            { "key": "authUrl", "value": "https://id.test/authorize" },
            { "key": "clientId", "value": "abc" },
            { "key": "clientSecret", "value": "{{secret}}" },
            { "key": "scope", "value": "openid" },
            { "key": "client_authentication", "value": "body" } ] }
    })));
    let a = request(&c, "requests/one.http.yaml").auth.unwrap();
    assert_eq!(a.kind, "oauth2");
    assert_eq!(a.get("grant"), "authorizationCode");
    assert_eq!(a.get("authUrl"), "https://id.test/authorize");
    assert_eq!(a.get("clientAuth"), "body");
    assert!(
        messages(&c, PostmanReportKind::Note)
            .iter()
            .any(|m| m.contains("8765"))
    );

    let c = convert_one(simple(json!({
        "method": "GET", "url": "https://x.test",
        "auth": { "type": "oauth2", "oauth2": [{ "key": "grant_type", "value": "password_credentials" }] }
    })));
    assert!(request(&c, "requests/one.http.yaml").auth.is_none());
    assert!(
        messages(&c, PostmanReportKind::Skipped)
            .iter()
            .any(|m| m.contains("password_credentials"))
    );
}

#[test]
fn collection_and_folder_auth_are_inherited() {
    let c = convert_one(json!({
        "info": { "name": "X" },
        "auth": { "type": "bearer", "bearer": [{ "key": "token", "value": "{{t}}" }] },
        "item": [{ "name": "Admin",
            "auth": { "type": "basic", "basic": [{ "key": "username", "value": "u" }, { "key": "password", "value": "{{p}}" }] },
            "item": [{ "name": "r", "request": { "method": "GET", "url": "https://x.test" } }] }]
    }));
    assert_eq!(project_config(&c).auth.unwrap().kind, "bearer");
    let folder: ScopeConfig = yaml::read(file(&c, "requests/Admin/_folder.yaml")).unwrap();
    assert_eq!(folder.auth.unwrap().kind, "basic");
    assert!(request(&c, "requests/Admin/r.http.yaml").auth.is_none());
}

#[test]
fn secrets_written_into_the_collection_are_never_imported() {
    let c = convert_one(json!({
        "info": { "name": "X" },
        "item": [
            { "name": "a", "request": { "method": "GET", "url": "https://x.test",
                "auth": { "type": "bearer", "bearer": [{ "key": "token", "value": "eyJ-real-token" }] },
                "header": [{ "key": "X-Api-Key", "value": "sk-live-123" }, { "key": "Authorization", "value": "Basic abc123" }] } },
            { "name": "b", "request": { "method": "GET", "url": "https://x.test",
                "auth": { "type": "bearer", "bearer": [{ "key": "token", "value": "eyJ-real-token" }] } } },
        ],
        "variable": [
            { "key": "clientSecret", "value": "from-collection" },
            { "key": "region", "value": "eu" },
        ]
    }));
    for f in &c.files {
        for secret in ["eyJ-real-token", "sk-live-123", "abc123", "from-collection"] {
            assert!(!f.content.contains(secret), "{} contains {secret}", f.path);
        }
    }
    let vars = project_config(&c).vars;
    let secret_names: Vec<_> = vars
        .iter()
        .filter(|v| v.secret)
        .map(|v| v.name.as_str())
        .collect();
    assert!(secret_names.contains(&"clientSecret"));
    assert!(secret_names.contains(&"bearerToken"));
    assert!(vars.iter().all(|v| !v.secret || v.value.is_none()));
    assert!(
        vars.iter()
            .any(|v| v.name == "region" && v.value.as_deref() == Some("eu"))
    );
    // The same token in two places is one variable.
    let a = request(&c, "requests/a.http.yaml").auth.unwrap();
    let b = request(&c, "requests/b.http.yaml").auth.unwrap();
    assert_eq!(a.get("token"), b.get("token"));
    assert_eq!(a.get("token"), "{{bearerToken}}");
    let ra = request(&c, "requests/a.http.yaml");
    assert!(
        ra.headers
            .iter()
            .any(|h| h.name == "Authorization" && h.value.starts_with("Basic {{"))
    );
    assert!(c.secrets >= 3);
}

#[test]
fn environments_override_values_and_secrets_stay_empty() {
    let collection = json!({
        "info": { "name": "X" },
        "item": [{ "name": "r", "request": { "method": "GET", "url": "{{baseUrl}}/x" } }],
        "variable": [{ "key": "baseUrl", "value": "http://localhost" }]
    });
    let staging = json!({
        "name": "Staging", "values": [
            { "key": "baseUrl", "value": "https://staging.test", "enabled": true },
            { "key": "apiToken", "value": "tok-123", "type": "secret", "enabled": true },
            { "key": "dbPassword", "value": "hunter2", "type": "default", "enabled": true },
            { "key": "region", "value": "eu", "enabled": true },
            { "key": "old", "value": "x", "enabled": false },
        ]
    });
    let c = convert(&[
        ("collection.json".into(), collection.to_string()),
        (
            "staging.postman_environment.json".into(),
            staging.to_string(),
        ),
    ])
    .unwrap();
    assert_eq!(c.environments, 1);
    let env: ScopeConfig = yaml::read(file(&c, "environments/Staging.yaml")).unwrap();
    let names: Vec<_> = env.vars.iter().map(|v| v.name.as_str()).collect();
    assert_eq!(names, ["baseUrl", "region"]);
    let vars = project_config(&c).vars;
    let secret = |n: &str| vars.iter().find(|v| v.name == n).map(|v| v.secret);
    assert_eq!(secret("apiToken"), Some(true));
    assert_eq!(secret("dbPassword"), Some(true), "it looks like a secret");
    assert_eq!(
        secret("region"),
        Some(false),
        "declared, so the environment can set it"
    );
    for f in &c.files {
        assert!(
            !f.content.contains("tok-123") && !f.content.contains("hunter2"),
            "{}",
            f.path
        );
    }
    assert!(
        messages(&c, PostmanReportKind::Skipped)
            .iter()
            .any(|m| m.contains("disabled"))
    );
    assert!(
        messages(&c, PostmanReportKind::Changed)
            .iter()
            .any(|m| m.contains("dbPassword"))
    );
}

#[test]
fn globals_become_project_variables_and_environments_override_them() {
    let collection = json!({ "info": { "name": "X" }, "item": [] });
    let globals = json!({ "name": "Globals", "_postman_variable_scope": "globals",
        "values": [{ "key": "shared", "value": "1", "enabled": true }] });
    let c = convert(&[
        ("c.json".into(), collection.to_string()),
        ("g.json".into(), globals.to_string()),
    ])
    .unwrap();
    assert_eq!(c.environments, 0);
    assert!(project_config(&c).vars.iter().any(|v| v.name == "shared"));
}

#[test]
fn an_environment_called_default_gets_another_name() {
    let collection = json!({ "info": { "name": "X" }, "item": [] });
    let env = json!({ "name": "Default", "values": [] });
    let c = convert(&[
        ("c.json".into(), collection.to_string()),
        ("e.json".into(), env.to_string()),
    ])
    .unwrap();
    assert!(
        c.files
            .iter()
            .any(|f| f.path == "environments/Imported default.yaml")
    );
}

#[test]
fn scripts_are_kept_in_the_docs_and_reported() {
    let c = convert_one(json!({
        "info": { "name": "X" },
        "event": [{ "listen": "prerequest", "script": { "exec": ["console.log('collection');"] } }],
        "item": [{ "name": "Folder",
            "event": [{ "listen": "test", "script": { "exec": ["pm.test('f', () => {});"] } }],
            "item": [{ "name": "r",
                "event": [
                    { "listen": "prerequest", "script": { "exec": ["pm.environment.set('a', 1);", "// next"] } },
                    { "listen": "test", "script": { "exec": ["pm.test('ok', () => pm.response.to.have.status(200));"] } },
                ],
                "request": { "method": "GET", "url": "https://x.test", "description": "Gets things." } }] }]
    }));
    let r = request(&c, "requests/Folder/r.http.yaml");
    assert!(r.docs.starts_with("Gets things."));
    assert!(r.docs.contains("pm.environment.set('a', 1);\n// next"));
    assert!(r.docs.contains("### Test script"));
    assert!(r.scripts.pre.is_empty() && r.scripts.tests.is_empty());
    let skipped = messages(&c, PostmanReportKind::Skipped);
    assert!(skipped.iter().any(|m| m.starts_with("Folder/r:") && m.contains("pre-request script and test script")), "{skipped:?}");
    assert!(c.report.iter().any(|r| {
        r.subject == "Folder"
            && r.detail
                .as_deref()
                .is_some_and(|d| d.contains("pm.test('f'"))
    }));
    assert!(
        c.report
            .iter()
            .any(|r| r.subject.is_empty()
                && r.detail.as_deref() == Some("console.log('collection');"))
    );
}

#[test]
fn dynamic_variables_are_mapped_or_reported() {
    let c = convert_one(simple(json!({
        "method": "POST", "url": "https://x.test/{{$guid}}",
        "header": [{ "key": "X-T", "value": "{{$timestamp}}" }, { "key": "X-I", "value": "{{$isoTimestamp}}" }, { "key": "X-N", "value": "{{$randomFirstName}}" }],
        "body": { "mode": "raw", "raw": "{\"n\": {{$randomInt}}}" }
    })));
    let r = request(&c, "requests/one.http.yaml");
    assert_eq!(r.url, "https://x.test/{{$uuid}}");
    assert_eq!(r.headers[0].value, "{{$timestamp}}");
    assert_eq!(r.headers[1].value, "{{$isoDate}}");
    assert!(r.body.unwrap().content.contains("{{$randomInt}}"));
    assert!(
        messages(&c, PostmanReportKind::Skipped)
            .iter()
            .any(|m| m.contains("$randomFirstName"))
    );
}

#[test]
fn variable_names_with_spaces_are_made_usable() {
    let c = convert_one(json!({
        "info": { "name": "X" },
        "item": [{ "name": "r", "request": { "method": "GET", "url": "{{base url}}/x" } }],
        "variable": [{ "key": "base url", "value": "http://h" }]
    }));
    assert_eq!(request(&c, "requests/r.http.yaml").url, "{{base_url}}/x");
    assert_eq!(project_config(&c).vars[0].name, "base_url");
}

#[test]
fn names_that_cannot_be_files_are_changed_and_duplicates_kept_apart() {
    let c = convert_one(json!({
        "info": { "name": "X" },
        "item": [
            { "name": "a/b: c?", "request": { "method": "GET", "url": "https://x.test/1" } },
            { "name": "Same", "request": { "method": "GET", "url": "https://x.test/2" } },
            { "name": "same", "request": { "method": "GET", "url": "https://x.test/3" } },
            { "name": "CON", "request": { "method": "GET", "url": "https://x.test/4" } },
            { "name": "", "request": { "method": "GET", "url": "https://x.test/5" } },
        ]
    }));
    let paths: Vec<_> = c.files.iter().map(|f| f.path.as_str()).collect();
    assert!(paths.contains(&"requests/a-b- c-.http.yaml"), "{paths:?}");
    assert!(
        paths.contains(&"requests/Same.http.yaml") && paths.contains(&"requests/same 2.http.yaml"),
        "{paths:?}"
    );
    assert!(paths.contains(&"requests/CON-.http.yaml"), "{paths:?}");
    assert!(paths.contains(&"requests/request.http.yaml"), "{paths:?}");
    assert_eq!(c.requests, 5);
}

#[test]
fn empty_folders_and_example_responses_are_mentioned() {
    let c = convert_one(json!({
        "info": { "name": "X" },
        "item": [
            { "name": "Empty", "item": [] },
            { "name": "r", "request": { "method": "GET", "url": "https://x.test" },
              "response": [{ "name": "ok", "code": 200 }, { "name": "bad", "code": 500 }] },
        ]
    }));
    assert!(
        messages(&c, PostmanReportKind::Note)
            .iter()
            .any(|m| m.contains("no requests"))
    );
    assert!(
        messages(&c, PostmanReportKind::Note)
            .iter()
            .any(|m| m.contains("2 saved example responses"))
    );
}

#[test]
fn folder_variables_are_promoted_when_they_do_not_clash() {
    let c = convert_one(json!({
        "info": { "name": "X" },
        "variable": [{ "key": "a", "value": "1" }],
        "item": [{ "name": "F",
            "variable": [{ "key": "a", "value": "2" }, { "key": "b", "value": "3" }],
            "item": [{ "name": "r", "request": { "method": "GET", "url": "https://x.test" } }] }]
    }));
    let vars = project_config(&c).vars;
    assert_eq!(
        vars.iter()
            .find(|v| v.name == "a")
            .unwrap()
            .value
            .as_deref(),
        Some("1")
    );
    assert_eq!(
        vars.iter()
            .find(|v| v.name == "b")
            .unwrap()
            .value
            .as_deref(),
        Some("3")
    );
    assert!(
        messages(&c, PostmanReportKind::Skipped)
            .iter()
            .any(|m| m.contains("`a`"))
    );
    assert!(
        messages(&c, PostmanReportKind::Changed)
            .iter()
            .any(|m| m.contains("`b`"))
    );
}

#[test]
fn things_that_are_not_imports_are_refused_with_a_reason() {
    let err = |inputs: &[(&str, &str)]| {
        convert(
            &inputs
                .iter()
                .map(|(a, b)| (a.to_string(), b.to_string()))
                .collect::<Vec<_>>(),
        )
        .unwrap_err()
    };
    assert!(err(&[("a.json", "not json")]).contains("isn't valid JSON"));
    assert!(err(&[("a.json", "{\"hello\": 1}")]).contains("isn't a Postman"));
    assert!(err(&[("a.json", "{\"values\": []}")]).contains("choose a Postman collection"));
    let c = json!({ "info": { "name": "X" }, "item": [] }).to_string();
    assert!(err(&[("a.json", &c), ("b.json", &c)]).contains("one collection at a time"));
    let v1 = json!({ "info": { "name": "X", "schema": ".../v1.0.0/collection.json" }, "item": [] })
        .to_string();
    assert!(err(&[("a.json", &v1)]).contains("version 1"));
}

#[test]
fn what_is_written_opens_as_a_project_and_its_requests_load() {
    let c = convert_one(json!({
        "info": { "name": "Shop API" },
        "auth": { "type": "bearer", "bearer": [{ "key": "token", "value": "{{token}}" }] },
        "item": [
            { "name": "Orders", "auth": { "type": "noauth" }, "item": [
                { "name": "Create", "request": { "method": "POST", "url": "{{baseUrl}}/orders",
                    "header": [{ "key": "X-Id", "value": "{{$guid}}" }],
                    "body": { "mode": "raw", "raw": "{\n  \"a\": 1\n}", "options": { "raw": { "language": "json" } } } } },
            ]},
        ],
        "variable": [{ "key": "baseUrl", "value": "https://api.test" }, { "key": "token", "type": "secret" }]
    }));
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("shop");
    let opened = write(&root, &c).unwrap();
    assert_eq!(opened.name, "Shop API");
    assert!(root.join(".gitignore").exists());
    let loaded = project::load(&root, "Orders/Create.http.yaml").unwrap();
    assert_eq!(loaded.request.method, "POST");
    assert_eq!(loaded.request.body.unwrap().content, "{\n  \"a\": 1\n}");
    let folder = project::load_scope(&root, "requests/Orders/_folder.yaml").unwrap();
    assert_eq!(folder.config.auth.unwrap().kind, "none");
    let scope = project::load_scope(&root, "project.yaml").unwrap();
    assert!(
        scope
            .config
            .vars
            .iter()
            .any(|v| v.name == "token" && v.secret)
    );
}

#[test]
fn a_folder_that_is_not_empty_is_never_written_into() {
    let c = convert_one(json!({ "info": { "name": "X" }, "item": [] }));
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("notes.txt"), "mine").unwrap();
    let err = write(dir.path(), &c).unwrap_err();
    assert!(err.contains("isn't empty"), "{err}");
    assert_eq!(
        std::fs::read_to_string(dir.path().join("notes.txt")).unwrap(),
        "mine"
    );
    assert!(!dir.path().join("project.yaml").exists());
}

#[test]
fn the_report_counts_what_was_imported() {
    let c = convert_one(json!({
        "info": { "name": "X" },
        "variable": [{ "key": "a", "value": "1" }, { "key": "pw", "type": "secret" }],
        "item": [{ "name": "F", "item": [{ "name": "r", "request": { "method": "GET", "url": "https://x.test" } }] }]
    }));
    assert_eq!(
        (c.requests, c.folders, c.variables, c.secrets),
        (1, 1, 2, 1)
    );
}
