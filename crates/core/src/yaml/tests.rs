use super::*;
use crate::model::{
    Body, BodyType, HttpRequest, Message, MessageType, Param, RequestKind, Settings,
};
use proptest::prelude::*;

const BASE: &str = r##"# Creates an order. Needs a logged-in user.
method: POST
url: "{{baseUrl}}/orders"   # staging is slow

query:
  notify: 'true'

headers:
  # Used by the gateway for routing
  X-Tenant:   acme
  X-Request-Source: fetchferret # keep this
  X-Debug: "1"

body:
  type: json
  content: |
    {
      "customerId": "{{customerId}}",

      "qty": 2
    }

# Saved for the cancel tests
scripts:
  post: |
    // remember the id
    vars.set("orderId", res.json().id);

docs: |
  Creates an order.
"##;

fn p(name: &str, value: &str) -> Param {
    Param {
        name: name.into(),
        value: value.into(),
        ..Param::default()
    }
}

/// Edits the model read from `src`, saves it, and checks the exact file produced.
#[track_caller]
fn check(src: &str, edit: impl FnOnce(&mut HttpRequest), want: &str) {
    let mut req = read_request(src).unwrap();
    edit(&mut req);
    let out = update_request(src, &req).unwrap();
    assert_eq!(out, want);
    assert_eq!(read_request(&out).unwrap(), req);
}

#[track_caller]
fn swap(from: &str, to: &str, edit: impl FnOnce(&mut HttpRequest)) {
    assert!(BASE.contains(from));
    check(BASE, edit, &BASE.replacen(from, to, 1));
}

#[test]
fn no_change_is_byte_identical() {
    check(BASE, |_| {}, BASE);
}
#[test]
fn header_with_trailing_comment() {
    swap("fetchferret # keep", "cli # keep", |r| {
        r.headers[1].value = "cli".into()
    });
}
#[test]
fn header_with_odd_spacing() {
    swap("   acme", "   globex", |r| {
        r.headers[0].value = "globex".into()
    });
}
#[test]
fn quoted_url_with_comment() {
    swap("}}/orders\"", "}}/v2/orders\"", |r| {
        r.url = "{{baseUrl}}/v2/orders".into()
    });
}
#[test]
fn single_quotes_are_kept() {
    swap("'true'", "'false'", |r| r.query[0].value = "false".into());
}
#[test]
fn add_header() {
    swap("\"1\"\n", "\"1\"\n  X-New: abc\n", |r| {
        r.headers.push(p("X-New", "abc"))
    });
}
#[test]
fn remove_header() {
    swap("  X-Debug: \"1\"\n", "", |r| {
        r.headers.pop();
    });
}
#[test]
fn edit_json_body() {
    swap("\"qty\": 2", "\"qty\": 3", |r| {
        let b = r.body.as_mut().unwrap();
        b.content = b.content.replace(": 2", ": 3");
    });
}
#[test]
fn edit_script() {
    swap("id);\n", "id);\n    console.log(\"saved\");\n", |r| {
        r.scripts.post += "console.log(\"saved\");\n"
    });
}
#[test]
fn add_script_in_canonical_position() {
    swap("scripts:\n", "scripts:\n  pre: |\n    go();\n", |r| {
        r.scripts.pre = "go();\n".into()
    });
}
#[test]
fn add_section_in_canonical_position() {
    swap(
        "    }\n\n# Saved",
        "    }\nsettings:\n  timeout: 10s\n\n# Saved",
        |r| r.settings.timeout = Some("10s".into()),
    );
}
#[test]
fn remove_section() {
    swap("query:\n  notify: 'true'\n\n", "", |r| r.query.clear());
}
#[test]
fn value_that_needs_quoting() {
    swap("\"1\"", "\"a: b # c\"", |r| {
        r.headers[2].value = "a: b # c".into()
    });
}

// The four cases the spike prototype got wrong.
#[test]
fn comment_on_block_header_survives() {
    check(
        "url: x\nbody:\n  type: text\n  content: | # keep me\n    old\n",
        |r| r.body.as_mut().unwrap().content = "new\n".into(),
        "url: x\nbody:\n  type: text\n  content: | # keep me\n    new\n",
    );
}
#[test]
fn add_to_file_with_no_final_newline() {
    check(
        "method: GET\nurl: x\nheaders:\n  A: one",
        |r| r.headers.push(p("B", "two")),
        "method: GET\nurl: x\nheaders:\n  A: one\n  B: two\n",
    );
}
#[test]
fn removing_the_only_header_removes_the_section() {
    check(
        "url: x\nheaders:\n  A: one\n",
        |r| r.headers.clear(),
        "url: x\n",
    );
}
#[test]
fn add_to_flow_mapping() {
    check(
        "headers: { A: one }\nurl: x\n",
        |r| r.headers.push(p("B", "two")),
        "headers:\n  A: one\n  B: two\nurl: x\n",
    );
}

// Found by the property tests.
#[test]
fn value_ending_in_a_whitespace_only_line() {
    check(
        "url: x\n",
        |r| {
            r.query.push(p("a", ":\n "));
            r.docs = "a".into();
        },
        "url: x\nquery:\n  a: \":\\n \"\ndocs: a\n",
    );
}

// Lists.
const LIST: &str = "url: x\nquery:\n  - { name: tag, value: urgent }\n  # the second one\n  - { name: tag, value: export }\n";
#[test]
fn edit_inside_flow_list_item() {
    check(
        LIST,
        |r| r.query[1].value = "csv".into(),
        &LIST.replace("export", "csv"),
    );
}
#[test]
fn append_to_list_keeps_comments() {
    check(
        LIST,
        |r| r.query.push(p("tag", "new")),
        &format!("{LIST}  - name: tag\n    value: new\n"),
    );
}
#[test]
fn map_to_list_when_a_header_is_disabled() {
    check(
        "url: x\nheaders:\n  A: one\n  B: two\ndocs: hi\n",
        |r| r.headers[1].disabled = true,
        "url: x\nheaders:\n  - name: A\n    value: one\n  - name: B\n    value: two\n    disabled: true\ndocs: hi\n",
    );
}
#[test]
fn zero_indented_list() {
    check(
        "url: x\nquery:\n- name: a\n  value: one\n- name: a\n  value: two\ndocs: hi\n",
        |r| r.query.clear(),
        "url: x\ndocs: hi\n",
    );
}

#[test]
fn add_auth_in_canonical_position() {
    swap(
        "\"1\"\n",
        "\"1\"\nauth:\n  type: bearer\n  token: \"{{token}}\"\n",
        |r| r.auth = Some(crate::model::Auth::new("bearer", &[("token", "{{token}}")])),
    );
}
#[test]
fn nested_auth_fields_survive_an_edit_to_a_sibling() {
    let src = "url: x\nauth:\n  type: oauth2\n  scopes: [a, b]\n  clientId: one\n";
    check(
        src,
        |r| r.auth.as_mut().unwrap().fields[0].1 = "two".into(),
        &src.replace("one", "two"),
    );
}

const ENVIRONMENT: &str = "# Staging\nvars:\n  port: 5000 # default\n  key:\n    secret: true # never commit\n    env: KEY\n";
#[test]
fn edit_a_variable() {
    let mut doc: crate::model::ScopeConfig = read(ENVIRONMENT).unwrap();
    doc.vars[0].value = Some("8080".into());
    assert_eq!(
        update(ENVIRONMENT, &doc).unwrap(),
        ENVIRONMENT.replace("5000", "8080")
    );
}
#[test]
fn add_a_variable() {
    let mut doc: crate::model::ScopeConfig = read(ENVIRONMENT).unwrap();
    doc.vars.push(crate::model::VarDecl {
        name: "host".into(),
        value: Some("localhost".into()),
        ..Default::default()
    });
    assert_eq!(
        update(ENVIRONMENT, &doc).unwrap(),
        format!("{ENVIRONMENT}  host: localhost\n")
    );
}

#[test]
fn unknown_keys_are_left_alone() {
    check(
        "url: x\nauth:\n  type: bearer # later\n  token: abc\nmine: [1, 2]\n",
        |r| r.url = "y".into(),
        "url: y\nauth:\n  type: bearer # later\n  token: abc\nmine: [1, 2]\n",
    );
}
#[test]
fn crlf_is_kept() {
    let src = BASE.replace('\n', "\r\n");
    check(
        &src,
        |r| r.headers.push(p("X-New", "abc")),
        &src.replace("\"1\"\r\n", "\"1\"\r\n  X-New: abc\r\n"),
    );
}
#[test]
fn non_ascii_before_the_edit() {
    let src = format!("# café 🦦🦦\n{BASE}");
    check(
        &src,
        |r| r.headers[0].value = "globex".into(),
        &src.replace("   acme", "   globex"),
    );
}
#[test]
fn aliases_are_refused() {
    assert!(read_request("url: &u x\ndocs: *u\n").is_err());
}
#[test]
fn a_new_file_is_canonical() {
    let req = HttpRequest {
        method: "POST".into(),
        url: "https://example.com".into(),
        headers: vec![p("Accept", "*/*")],
        body: Some(Body {
            kind: BodyType::Json,
            content: "{\n  \"a\": 1\n}\n".into(),
            fields: vec![],
        }),
        ..Default::default()
    };
    assert_eq!(
        new_request(&req).unwrap(),
        "method: POST\nurl: https://example.com\nheaders:\n  Accept: \"*/*\"\nbody:\n  type: json\n  content: |\n    {\n      \"a\": 1\n    }\n"
    );
}

fn text() -> impl Strategy<Value = String> {
    let atoms = vec![
        "a", "Z", " ", "  ", "\n", "\n\n", "\t", ":", ": ", "#", " #", "- ", "\"", "'", "\\",
        "{{x}}", "|", ">", "---", "é", "🦦", "true", "1", "null", "~", "[", "{", "&a", "*a", "!",
        "%", ",", "}",
    ];
    prop::collection::vec(prop::sample::select(atoms), 0..7).prop_map(|v| v.concat())
}
fn param() -> impl Strategy<Value = Param> {
    (text(), text(), any::<bool>()).prop_map(|(name, value, disabled)| Param {
        name,
        value,
        disabled,
        file: false,
    })
}
fn request() -> impl Strategy<Value = HttpRequest> {
    (
        text(),
        prop::collection::vec(param(), 0..4),
        prop::collection::vec(param(), 0..4),
        prop::option::of(text()),
        text(),
        text(),
        prop::option::of(any::<bool>()),
    )
        .prop_map(|(url, query, headers, body, post, docs, tls)| {
            let mut r = HttpRequest {
                method: "GET".into(),
                url,
                query,
                headers,
                docs,
                ..Default::default()
            };
            r.body = body.map(|content| Body {
                kind: BodyType::Text,
                content,
                fields: vec![],
            });
            r.scripts.post = post;
            r.settings.verify_tls = tls;
            r
        })
}
proptest! {
    #![proptest_config(ProptestConfig::with_cases(4_000))]
    #[test]
    fn any_edit_to_the_sample_file_saves_correctly(req in request()) {
        let out = update_request(BASE, &req).unwrap();
        prop_assert_eq!(read_request(&out).unwrap(), req);
    }
    #[test]
    fn any_edit_between_two_generated_files_saves_correctly(a in request(), b in request()) {
        let src = new_request(&a).unwrap();
        let out = update_request(&src, &b).unwrap();
        prop_assert_eq!(read_request(&out).unwrap(), b);
    }
}

// WebSocket and SSE files.
fn ws_file() -> &'static str {
    "# Live updates\nurl: \"{{wsUrl}}/orders/live\"\nmessages:\n  - name: Subscribe\n    type: json\n    content: |\n      { \"action\": \"subscribe\" }\n  - name: Ping\n    type: text\n    content: ping\nsettings:\n  autoReconnect: true\n"
}

#[test]
fn a_websocket_file_reads_its_messages_and_settings() {
    let r = read_request_as(ws_file(), RequestKind::Ws).unwrap();
    assert_eq!(r.kind, RequestKind::Ws);
    assert_eq!(r.url, "{{wsUrl}}/orders/live");
    assert_eq!(r.messages.len(), 2);
    assert_eq!(r.messages[0].kind, MessageType::Json);
    assert_eq!(r.messages[0].content, "{ \"action\": \"subscribe\" }\n");
    assert_eq!(r.messages[1].name, "Ping");
    assert_eq!(r.settings.auto_reconnect, Some(true));
}

#[test]
fn editing_a_websocket_file_keeps_the_comment_and_messages() {
    let mut r = read_request_as(ws_file(), RequestKind::Ws).unwrap();
    r.url = "wss://other".into();
    let out = update(ws_file(), &r).unwrap();
    assert!(
        out.starts_with("# Live updates\nurl: \"wss://other\"\nmessages:"),
        "{out}"
    );
    assert_eq!(read_request_as(&out, RequestKind::Ws).unwrap(), r);
}

#[test]
fn messages_can_be_added_changed_and_removed() {
    let mut r = read_request_as(ws_file(), RequestKind::Ws).unwrap();
    r.messages[1].content = "pong".into();
    r.messages.push(Message {
        name: "Unsubscribe".into(),
        kind: MessageType::Json,
        content: "{\n  \"action\": \"unsubscribe\"\n}".into(),
    });
    let out = update(ws_file(), &r).unwrap();
    assert_eq!(read_request_as(&out, RequestKind::Ws).unwrap(), r);
    r.messages.remove(0);
    let out = update(&out, &r).unwrap();
    assert_eq!(read_request_as(&out, RequestKind::Ws).unwrap(), r);
}

#[test]
fn a_new_websocket_file_has_no_method_or_body() {
    let r = HttpRequest {
        kind: RequestKind::Ws,
        method: "GET".into(),
        url: "ws://x".into(),
        messages: vec![Message {
            name: "Hi".into(),
            kind: MessageType::Text,
            content: "hello".into(),
        }],
        ..Default::default()
    };
    let text = new_request(&r).unwrap();
    assert!(!text.contains("method"), "{text}");
    assert!(text.contains("messages:"), "{text}");
    assert_eq!(
        read_request_as(&text, RequestKind::Ws).unwrap().messages,
        r.messages
    );
}

#[test]
fn an_sse_file_takes_a_method_and_a_body_like_http() {
    let r = HttpRequest {
        kind: RequestKind::Sse,
        method: "POST".into(),
        url: "http://x/stream".into(),
        body: Some(Body {
            kind: BodyType::Json,
            content: "{\"stream\":true}".into(),
            fields: vec![],
        }),
        settings: Settings {
            auto_reconnect: Some(false),
            ..Settings::default()
        },
        ..Default::default()
    };
    let text = new_request(&r).unwrap();
    assert!(
        text.contains("method: POST") && text.contains("autoReconnect: false"),
        "{text}"
    );
    assert_eq!(read_request_as(&text, RequestKind::Sse).unwrap(), r);
}
