use std::{
    io::{Read, Write},
    net::TcpListener,
    process::{Command, Stdio},
    sync::{Arc, Mutex},
    thread,
};

use super::*;
use crate::model::{Auth, Body, BodyType, HttpRequest, Param};
use crate::vars::{VAR_CLOSE, VAR_OPEN};

fn get(url: &str) -> HttpRequest {
    HttpRequest {
        method: "GET".into(),
        url: url.into(),
        ..HttpRequest::default()
    }
}

fn param(name: &str, value: &str) -> Param {
    Param {
        name: name.into(),
        value: value.into(),
        ..Param::default()
    }
}

fn body(kind: BodyType, content: &str) -> Option<Body> {
    Some(Body {
        kind,
        content: content.into(),
        fields: vec![],
    })
}

fn secret(name: &str) -> String {
    format!("{VAR_OPEN}{name}{VAR_CLOSE}")
}

fn read(text: &str) -> CurlImport {
    import(text, None).unwrap()
}

fn header<'a>(r: &'a HttpRequest, name: &str) -> Option<&'a str> {
    r.headers
        .iter()
        .find(|h| h.name.eq_ignore_ascii_case(name))
        .map(|h| h.value.as_str())
}

// Reading commands.

#[test]
fn a_plain_get() {
    let i = read("curl https://api.example.com/orders?id=1");
    assert_eq!(i.request.method, "GET");
    assert_eq!(i.request.url, "https://api.example.com/orders?id=1");
    assert_eq!(i.shell, CurlShell::Bash);
}

#[test]
fn headers_method_and_a_json_body() {
    let i = read(
        r#"curl -X PUT 'https://x.test/a' \
  -H 'Authorization: Bearer abc' \
  -H "Content-Type: application/json" \
  --data-raw '{"name":"Ada"}' -L"#,
    );
    let r = i.request;
    assert_eq!(r.method, "PUT");
    assert_eq!(header(&r, "authorization"), Some("Bearer abc"));
    let b = r.body.clone().unwrap();
    assert_eq!(
        (b.kind, b.content.as_str()),
        (BodyType::Json, r#"{"name":"Ada"}"#)
    );
    assert_eq!(header(&r, "content-type"), None, "implied by the body type");
    assert_eq!(r.settings.follow_redirects, None, "-L is the default here");
}

#[test]
fn data_makes_a_post_and_a_missing_l_means_no_redirects() {
    let r = read("curl https://x.test -d 'a=1&b=hello%20there'").request;
    assert_eq!(r.method, "POST");
    let b = r.body.unwrap();
    assert_eq!(b.kind, BodyType::Form);
    assert_eq!(b.fields[0], param("a", "1"));
    assert_eq!(b.fields[1], param("b", "hello there"));
    assert_eq!(r.settings.follow_redirects, Some(false));
}

#[test]
fn data_that_is_not_form_fields_is_kept_as_text_with_curls_content_type() {
    let i = read("curl https://x.test -d '{\"a\":1}'");
    let r = i.request;
    assert_eq!(r.body.as_ref().unwrap().kind, BodyType::Text);
    assert_eq!(
        header(&r, "content-type"),
        Some("application/x-www-form-urlencoded")
    );
    assert!(i.notes.iter().any(|n| n.contains("isn't form data")));
}

#[test]
fn content_types_choose_the_body_type() {
    let r = |ct: &str| {
        read(&format!(
            "curl https://x.test -H 'Content-Type: {ct}' -d 'x'"
        ))
        .request
        .body
        .unwrap()
        .kind
    };
    assert_eq!(r("application/json; charset=utf-8"), BodyType::Json);
    assert_eq!(r("text/xml"), BodyType::Xml);
    assert_eq!(r("text/plain"), BodyType::Text);
    assert_eq!(r("application/octet-stream"), BodyType::Text);
}

#[test]
fn json_option_sets_the_headers_curl_would() {
    let r = read("curl https://x.test --json '{\"a\":1}'").request;
    assert_eq!(r.method, "POST");
    assert_eq!(r.body.as_ref().unwrap().kind, BodyType::Json);
    assert_eq!(header(&r, "accept"), Some("application/json"));
}

#[test]
fn several_data_options_are_joined() {
    let r = read("curl https://x.test -d a=1 -d b=2 --data-urlencode 'c=x y&z'").request;
    let fields = r.body.unwrap().fields;
    let got: Vec<_> = fields
        .iter()
        .map(|f| (f.name.as_str(), f.value.as_str()))
        .collect();
    assert_eq!(got, [("a", "1"), ("b", "2"), ("c", "x y&z")]);
}

#[test]
fn a_data_file_becomes_a_file_body() {
    let r = read("curl https://x.test --data-binary @payload.bin").request;
    let b = r.body.unwrap();
    assert_eq!(
        (b.kind, b.content.as_str()),
        (BodyType::File, "payload.bin")
    );
    // --data-raw doesn't treat @ specially.
    let r = read("curl https://x.test --data-raw '@not-a-file'").request;
    assert_eq!(r.body.unwrap().content, "@not-a-file");
}

#[test]
fn multipart_fields_and_files() {
    let r = read(
        "curl https://x.test -F name=Ada -F 'avatar=@me.png;type=image/png' --form-string 'raw=@x'",
    )
    .request;
    let b = r.body.unwrap();
    assert_eq!(b.kind, BodyType::Multipart);
    assert_eq!(b.fields[0], param("name", "Ada"));
    assert!(b.fields[1].file && b.fields[1].value == "me.png");
    assert_eq!(b.fields[2], param("raw", "@x"));
    assert_eq!(r.method, "POST");
}

#[test]
fn get_moves_data_into_the_query() {
    let r = read("curl -G https://x.test/s -d q=rust -d 'n=a b'").request;
    assert_eq!(r.method, "GET");
    assert!(r.body.is_none());
    assert_eq!(r.query, vec![param("q", "rust"), param("n", "a b")]);
}

#[test]
fn head_and_upload() {
    assert_eq!(read("curl -I https://x.test").request.method, "HEAD");
    let r = read("curl -T report.csv https://x.test/up").request;
    assert_eq!(r.method, "PUT");
    assert_eq!(r.body.unwrap().kind, BodyType::File);
}

#[test]
fn authentication_options() {
    let r = read("curl -u ada:pa:ss https://x.test").request;
    let a = r.auth.unwrap();
    assert_eq!(
        (a.kind.as_str(), a.get("username"), a.get("password")),
        ("basic", "ada", "pa:ss")
    );
    let r = read("curl --oauth2-bearer tok123 https://x.test").request;
    assert_eq!(r.auth.unwrap().get("token"), "tok123");
    let r = read("curl --aws-sigv4 aws:amz:eu-west-1:s3 -u AK:SK https://x.test").request;
    let a = r.auth.unwrap();
    assert_eq!(
        (
            a.kind.as_str(),
            a.get("region"),
            a.get("service"),
            a.get("accessKey")
        ),
        ("awsv4", "eu-west-1", "s3", "AK")
    );
    let i = read("curl -u ada https://x.test");
    assert_eq!(i.request.auth.unwrap().get("password"), "");
    assert!(i.notes.iter().any(|n| n.contains("no password")));
}

#[test]
fn settings_and_small_options() {
    let r =
        read("curl -sSLk --max-time 2.5 -A 'Bot/1' -e https://r.test -b 'a=1; b=2' https://x.test")
            .request;
    assert_eq!(r.settings.verify_tls, Some(false));
    assert_eq!(r.settings.follow_redirects, None);
    assert_eq!(r.settings.timeout.as_deref(), Some("2500ms"));
    assert_eq!(header(&r, "user-agent"), Some("Bot/1"));
    assert_eq!(header(&r, "referer"), Some("https://r.test"));
    assert_eq!(header(&r, "cookie"), Some("a=1; b=2"));
    assert_eq!(
        read("curl -m 30 https://x.test")
            .request
            .settings
            .timeout
            .as_deref(),
        Some("30s")
    );
}

#[test]
fn attached_values_and_clustered_flags() {
    let r = read("curl -XPOST -H'X-A: 1' -d@f.json https://x.test").request;
    assert_eq!(r.method, "POST");
    assert_eq!(header(&r, "x-a"), Some("1"));
    assert_eq!(r.body.unwrap().content, "f.json");
}

#[test]
fn a_url_with_no_scheme_gets_http() {
    assert_eq!(
        read("curl localhost:3000/a").request.url,
        "http://localhost:3000/a"
    );
    assert_eq!(
        read("curl --url https://x.test/b").request.url,
        "https://x.test/b"
    );
}

#[test]
fn headers_the_client_sets_itself_are_left_out_and_the_user_is_told() {
    let i =
        read("curl https://x.test -H 'Accept-Encoding: gzip, br' -H 'Host: other' -H 'X-Keep: 1'");
    assert_eq!(header(&i.request, "accept-encoding"), None);
    assert_eq!(header(&i.request, "host"), None);
    assert_eq!(header(&i.request, "x-keep"), Some("1"));
    assert!(i.notes.iter().any(|n| n.contains("Accept-Encoding")));
}

#[test]
fn unsupported_things_are_reported_not_dropped_silently() {
    let i = read(
        "curl -x http://proxy:8080 --cacert ca.pem -o out.json --retry 3 --weird-flag https://x.test",
    );
    let all = i.notes.join("\n");
    assert!(all.contains("proxy"), "{all}");
    assert!(all.contains("Certificate"), "{all}");
    assert!(all.contains("-o"), "{all}");
    assert!(all.contains("--retry"), "{all}");
    assert!(all.contains("--weird-flag"), "{all}");
}

#[test]
fn errors_say_what_is_wrong() {
    assert!(import("", None).unwrap_err().contains("paste"));
    assert!(
        import("wget https://x.test", None)
            .unwrap_err()
            .contains("curl")
    );
    assert!(import("curl -X POST", None).unwrap_err().contains("no URL"));
    assert!(
        import("curl 'unclosed", None)
            .unwrap_err()
            .contains("never closed")
    );
}

#[test]
fn a_prompt_and_what_follows_a_pipe_are_ignored() {
    let i = read("$ curl https://x.test/a | jq .");
    assert_eq!(i.request.url, "https://x.test/a");
    assert!(i.notes.iter().any(|n| n.contains("pipe")));
}

// Bash.

#[test]
fn bash_quoting() {
    let r =
        read(r#"curl https://x.test -H 'A: it'\''s' -H "B: say \"hi\" \$HOME" -H C:\ x"#).request;
    assert_eq!(header(&r, "a"), Some("it's"));
    // $HOME in double quotes is a variable, but \$ isn't.
    assert_eq!(header(&r, "b"), Some("say \"hi\" $HOME"));
    assert_eq!(header(&r, "c"), Some("x"));
}

#[test]
fn bash_ansi_c_quotes_as_browsers_write_them() {
    let r = read(
        r#"curl https://x.test --data-raw $'{\n  \"a\": \"caf\u00e9 \xf0\x9f\x98\x80\"\n}' -H $'X: tab\there'"#,
    )
    .request;
    assert_eq!(
        r.body.as_ref().unwrap().content,
        "{\n  \"a\": \"caf\u{e9} \u{1F600}\"\n}"
    );
    assert_eq!(header(&r, "x"), Some("tab\there"));
}

#[test]
fn shell_variables_become_template_variables() {
    let i = read(
        r#"curl https://x.test/$ID -H "Authorization: Bearer ${TOKEN}" -H 'X: $NOT_EXPANDED'"#,
    );
    assert_eq!(i.request.url, "https://x.test/{{ID}}");
    assert_eq!(
        header(&i.request, "authorization"),
        Some("Bearer {{TOKEN}}")
    );
    assert_eq!(header(&i.request, "x"), Some("$NOT_EXPANDED"));
    assert!(
        i.notes
            .iter()
            .any(|n| n.contains("{{ID}}") && n.contains("{{TOKEN}}"))
    );
}

// Windows.

#[test]
fn command_prompt_the_way_chrome_copies_it() {
    let text = "curl ^\"https://x.test/a?b=1^&c=2^\" ^\n  -H ^\"Content-Type: application/json^\" ^\n  --data-raw ^\"^{^\\^\"name^\\^\":^\\^\"Ada ^& Bob^\\^\"^}^\" ^\n  --insecure";
    let i = read(text);
    assert_eq!(i.shell, CurlShell::Cmd);
    let r = i.request;
    assert_eq!(r.url, "https://x.test/a?b=1&c=2");
    let b = r.body.unwrap();
    assert_eq!(b.content, r#"{"name":"Ada & Bob"}"#);
    assert_eq!(b.kind, BodyType::Json);
    assert_eq!(r.settings.verify_tls, Some(false));
}

#[test]
fn command_prompt_with_plain_double_quotes() {
    let r = import(
        r#"curl.exe -X POST "https://x.test/p" -H "Content-Type: application/json" -d "{\"a\":\"b c\"}""#,
        None,
    )
    .unwrap();
    assert_eq!(r.shell, CurlShell::Cmd);
    assert_eq!(r.request.body.unwrap().content, r#"{"a":"b c"}"#);
}

#[test]
fn command_prompt_variables_and_backslashes() {
    let i = import(
        r#"curl "https://x.test" -H "Authorization: Bearer %TOKEN%" -d "@C:\temp\x.json""#,
        Some(CurlShell::Cmd),
    )
    .unwrap();
    assert_eq!(
        header(&i.request, "authorization"),
        Some("Bearer {{TOKEN}}")
    );
    assert_eq!(i.request.body.unwrap().content, r"C:\temp\x.json");
    // Percent-encoded text is not a variable.
    let i = import(r#"curl "https://x.test/a%41%42b""#, Some(CurlShell::Cmd)).unwrap();
    assert_eq!(i.request.url, "https://x.test/a%41%42b");
}

#[test]
fn powershell_with_backticks_single_quotes_and_here_strings() {
    let text = "curl.exe 'https://x.test/a' `\n  -H 'X-Name: O''Brien' `\n  -H \"Authorization: Bearer $env:TOKEN\" `\n  --data-raw @'\n{\n  \"a\": 1\n}\n'@";
    let i = read(text);
    assert_eq!(i.shell, CurlShell::PowerShell);
    let r = i.request;
    assert_eq!(header(&r, "x-name"), Some("O'Brien"));
    assert_eq!(header(&r, "authorization"), Some("Bearer {{TOKEN}}"));
    assert_eq!(r.body.unwrap().content, "{\n  \"a\": 1\n}");
}

#[test]
fn powershell_double_quote_escapes() {
    let r = import(
        "curl.exe \"https://x.test\" -H \"A: say `\"hi`\" and `$HOME and ``tick\" -H \"B: she said \"\"yes\"\"\"",
        Some(CurlShell::PowerShell),
    )
    .unwrap()
    .request;
    assert_eq!(header(&r, "a"), Some("say \"hi\" and $HOME and `tick"));
    assert_eq!(header(&r, "b"), Some("she said \"yes\""));
}

#[test]
fn the_shell_is_recognised_and_can_be_chosen() {
    assert_eq!(read("curl https://x.test").shell, CurlShell::Bash);
    assert_eq!(
        read("curl.exe https://x.test -H 'a: b'").shell,
        CurlShell::PowerShell
    );
    assert_eq!(
        read("curl.exe https://x.test -H \"a: b\"").shell,
        CurlShell::Cmd
    );
    assert_eq!(
        read("curl https://x.test -H \"A: $env:X\"").shell,
        CurlShell::PowerShell
    );
    // The same text means different things in different shells.
    let text = r#"curl https://x.test -H "A: \\x""#;
    assert_eq!(
        header(&import(text, Some(CurlShell::Bash)).unwrap().request, "a"),
        Some("\\x")
    );
    assert_eq!(
        header(&import(text, Some(CurlShell::Cmd)).unwrap().request, "a"),
        Some("\\\\x")
    );
}

// Writing commands.

fn sample() -> HttpRequest {
    HttpRequest {
        method: "POST".into(),
        url: "https://api.test/orders".into(),
        query: vec![param("id", "a b")],
        headers: vec![param("X-Trace", "abc")],
        auth: Some(Auth::new("bearer", &[("token", &secret("apiToken"))])),
        body: body(BodyType::Json, "{\"name\":\"O'Brien\"}"),
        ..HttpRequest::default()
    }
}

#[test]
fn bash_output() {
    let e = export(&sample(), CurlShell::Bash).unwrap();
    assert_eq!(
        e.command,
        "curl 'https://api.test/orders?id=a+b' \\\n  -H 'X-Trace: abc' \\\n  -H 'Authorization: Bearer '\"${apiToken}\" \\\n  -H 'Content-Type: application/json' \\\n  --data-raw '{\"name\":\"O'\\''Brien\"}' \\\n  -L"
    );
    assert_eq!(e.variables, ["apiToken"]);
}

#[test]
fn powershell_output() {
    let e = export(&sample(), CurlShell::PowerShell).unwrap();
    assert_eq!(
        e.command,
        "curl.exe 'https://api.test/orders?id=a+b' `\n  -H 'X-Trace: abc' `\n  -H \"Authorization: Bearer ${env:apiToken}\" `\n  -H 'Content-Type: application/json' `\n  --data-raw '{\"name\":\"O''Brien\"}' `\n  -L"
    );
}

#[test]
fn windows_powershell_escapes_double_quotes_for_the_program() {
    let e = export(&sample(), CurlShell::WindowsPowerShell).unwrap();
    assert!(
        e.command
            .contains(r#"--data-raw '{\"name\":\"O''Brien\"}'"#),
        "{}",
        e.command
    );
}

#[test]
fn command_prompt_output() {
    let e = export(&sample(), CurlShell::Cmd).unwrap();
    assert_eq!(
        e.command,
        "curl.exe \"https://api.test/orders?id=a+b\" ^\n  -H \"X-Trace: abc\" ^\n  -H \"Authorization: Bearer %apiToken%\" ^\n  -H \"Content-Type: application/json\" ^\n  --data-raw ^\"{\\^\"name\\^\":\\^\"O'Brien\\^\"}^\" ^\n  -L"
    );
    assert!(e.notes.iter().any(|n| n.contains("%variables%")));
}

#[test]
fn methods_flags_and_settings() {
    let mut r = get("https://x.test");
    r.method = "DELETE".into();
    r.settings.verify_tls = Some(false);
    r.settings.follow_redirects = Some(false);
    r.settings.timeout = Some("1500ms".into());
    let c = export(&r, CurlShell::Bash).unwrap().command;
    assert_eq!(
        c,
        "curl 'https://x.test' \\\n  -X DELETE \\\n  -k \\\n  --max-time 1.5"
    );
    r.method = "HEAD".into();
    assert!(
        export(&r, CurlShell::Bash)
            .unwrap()
            .command
            .contains("\n  -I ")
    );
    r.method = "GET".into();
    assert!(!export(&r, CurlShell::Bash).unwrap().command.contains("-X"));
}

#[test]
fn authentication_is_written_as_curl_options() {
    let mut r = get("https://x.test");
    r.auth = Some(Auth::new(
        "basic",
        &[("username", "ada"), ("password", &secret("pw"))],
    ));
    let e = export(&r, CurlShell::Bash).unwrap();
    assert!(e.command.contains("-u 'ada:'\"${pw}\""), "{}", e.command);
    r.auth = Some(Auth::new(
        "apikey",
        &[("key", "k"), ("value", "v"), ("in", "query")],
    ));
    assert!(
        export(&r, CurlShell::Bash)
            .unwrap()
            .command
            .contains("'https://x.test?k=v'")
    );
    r.auth = Some(Auth::new(
        "awsv4",
        &[
            ("accessKey", "AK"),
            ("secretKey", &secret("sk")),
            ("region", "eu-west-1"),
            ("service", "s3"),
        ],
    ));
    let e = export(&r, CurlShell::Bash).unwrap();
    assert!(
        e.command.contains("--aws-sigv4 'aws:amz:eu-west-1:s3'"),
        "{}",
        e.command
    );
    r.auth = Some(Auth::new("oauth2", &[]));
    let e = export(&r, CurlShell::Bash).unwrap();
    assert_eq!(e.variables, ["ACCESS_TOKEN"]);
    assert!(e.notes.iter().any(|n| n.contains("never copied")));
}

#[test]
fn body_kinds() {
    let mut r = get("https://x.test");
    r.method = "POST".into();
    r.body = Some(Body {
        kind: BodyType::Form,
        content: String::new(),
        fields: vec![param("a b", "1&2"), param("c", "é")],
    });
    let c = export(&r, CurlShell::Bash).unwrap().command;
    assert!(
        c.contains("--data-urlencode 'a+b=1&2'") && c.contains("--data-urlencode 'c=é'"),
        "{c}"
    );
    r.body = Some(Body {
        kind: BodyType::Multipart,
        content: String::new(),
        fields: vec![
            param("t", "@looks like a file"),
            Param {
                name: "f".into(),
                value: "a.png".into(),
                file: true,
                ..Param::default()
            },
        ],
    });
    let c = export(&r, CurlShell::Bash).unwrap().command;
    assert!(
        c.contains("--form-string 't=@looks like a file'") && c.contains("-F 'f=@a.png'"),
        "{c}"
    );
    r.body = body(BodyType::File, "data/in.bin");
    let c = export(&r, CurlShell::Bash).unwrap().command;
    assert!(
        c.contains("--data-binary '@data/in.bin'") && c.contains("application/octet-stream"),
        "{c}"
    );
    // A Content-Type written by hand wins.
    r.body = body(BodyType::Json, "{}");
    r.headers = vec![param("content-type", "application/vnd.api+json")];
    let c = export(&r, CurlShell::Bash).unwrap().command;
    assert_eq!(c.matches("ontent-").count(), 1, "{c}");
}

#[test]
fn streaming_and_websockets() {
    let mut r = get("https://x.test/events");
    r.kind = crate::model::RequestKind::Sse;
    let c = export(&r, CurlShell::Bash).unwrap().command;
    assert!(c.contains("-N") && c.contains("text/event-stream"), "{c}");
    r.kind = crate::model::RequestKind::Ws;
    assert!(
        export(&r, CurlShell::Bash)
            .unwrap_err()
            .contains("WebSocket")
    );
}

#[test]
fn command_prompt_cannot_have_line_breaks_in_a_body() {
    let mut r = get("https://x.test");
    r.method = "POST".into();
    r.body = body(BodyType::Json, "{\n  \"a\": 1\n}");
    let e = export(&r, CurlShell::Cmd).unwrap();
    assert!(e.command.contains("{\\^\"a\\^\":1}"), "{}", e.command);
    r.body = body(BodyType::Text, "line one\nline two");
    let e = export(&r, CurlShell::Cmd).unwrap();
    assert!(
        e.command.contains("@body.txt") && e.notes.iter().any(|n| n.contains("body.txt")),
        "{}",
        e.command
    );
}

#[test]
fn no_variables_are_listed_when_secrets_are_included() {
    let mut r = sample();
    r.auth = Some(Auth::new("bearer", &[("token", "real-token")]));
    let e = export(&r, CurlShell::Bash).unwrap();
    assert!(e.variables.is_empty() && e.command.contains("Bearer real-token"));
}

#[test]
fn awkward_variable_names_make_valid_environment_variables() {
    let mut r = get("https://x.test");
    r.headers = vec![
        param("X", &secret("my-token.v2")),
        param("Y", &secret("9lives")),
    ];
    let e = export(&r, CurlShell::Bash).unwrap();
    assert_eq!(e.variables, ["my_token_v2", "_9lives"]);
}

// Reading back what was written. This is only for the quoting to agree with itself. That it
// agrees with the real shells is tested below.

const AWKWARD: &[&str] = &[
    "plain",
    "with space",
    "it's",
    "say \"hi\"",
    "back\\slash",
    "trailing\\",
    "a\\\"b",
    "\\\\\"",
    "$HOME ${X} $(date)",
    "`tick` ``",
    "100%",
    "%PATH% %%",
    "a&b|c<d>e^f(g)",
    "!bang!",
    "semi;colon # hash ~tilde",
    "{\"a\":1,\"b\":[1,2]}",
    "x=y&z=w",
    "*glob?[x]",
    "@file <file",
    "\u{201C}curly\u{201D} \u{2018}single\u{2019}",
    "caf\u{e9} \u{1F600}",
];

const SHELLS: [CurlShell; 4] = [
    CurlShell::Bash,
    CurlShell::PowerShell,
    CurlShell::WindowsPowerShell,
    CurlShell::Cmd,
];

fn awkward_request(value: &str) -> HttpRequest {
    HttpRequest {
        method: "POST".into(),
        url: "https://x.test/p".into(),
        headers: vec![param("X-V", value)],
        body: body(BodyType::Text, value),
        ..HttpRequest::default()
    }
}

#[test]
fn what_is_written_reads_back_the_same_in_every_shell() {
    for shell in SHELLS {
        for value in AWKWARD {
            let r = awkward_request(value);
            let e = export(&r, shell).unwrap();
            let back = import(&e.command, Some(shell))
                .unwrap_or_else(|err| panic!("{shell:?} {value:?}: {err}\n{}", e.command));
            let b = back.request;
            assert_eq!(
                header(&b, "x-v"),
                Some(*value),
                "{shell:?} header {value:?}\n{}",
                e.command
            );
            assert_eq!(
                b.body.as_ref().map(|b| b.content.as_str()),
                Some(*value),
                "{shell:?} body {value:?}\n{}",
                e.command
            );
        }
    }
}

#[test]
fn line_breaks_survive_everywhere_but_command_prompt() {
    let value = "line one\nline \"two\"\n\ttabbed";
    for shell in [
        CurlShell::Bash,
        CurlShell::PowerShell,
        CurlShell::WindowsPowerShell,
    ] {
        let mut r = awkward_request("x");
        r.body = body(BodyType::Text, value);
        let e = export(&r, shell).unwrap();
        let back = import(&e.command, Some(shell)).unwrap().request;
        assert_eq!(
            back.body.unwrap().content,
            value,
            "{shell:?}\n{}",
            e.command
        );
    }
}

#[test]
fn variables_read_back_as_template_variables_in_every_shell() {
    for shell in SHELLS {
        let mut r = get("https://x.test/a");
        r.headers = vec![param(
            "Authorization",
            &format!("Bearer {}", secret("apiToken")),
        )];
        let e = export(&r, shell).unwrap();
        let back = import(&e.command, Some(shell)).unwrap().request;
        assert_eq!(
            header(&back, "authorization"),
            Some("Bearer {{apiToken}}"),
            "{shell:?}\n{}",
            e.command
        );
    }
}

// Running the commands. These start the real shells, because the quoting is only right if the
// shell and curl agree with it. A shell that isn't installed is skipped.

#[derive(Debug, Clone)]
struct Got {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Got {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

/// A server that records each request and says OK.
fn server() -> (u16, Arc<Mutex<Vec<Got>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen: Arc<Mutex<Vec<Got>>> = Arc::default();
    let log = seen.clone();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let log = log.clone();
            thread::spawn(move || {
                let mut data = Vec::new();
                let mut buf = [0u8; 8192];
                let head_end = loop {
                    let n = stream.read(&mut buf).unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    data.extend_from_slice(&buf[..n]);
                    if let Some(i) = data.windows(4).position(|w| w == b"\r\n\r\n") {
                        break i + 4;
                    }
                };
                let head = String::from_utf8_lossy(&data[..head_end]).into_owned();
                let mut lines = head.lines();
                let mut first = lines.next().unwrap_or_default().split(' ');
                let (method, path) = (
                    first.next().unwrap_or_default().to_string(),
                    first.next().unwrap_or_default().to_string(),
                );
                let headers: Vec<(String, String)> = lines
                    .filter_map(|l| l.split_once(':'))
                    .map(|(n, v)| (n.to_string(), v.trim().to_string()))
                    .collect();
                let length = headers
                    .iter()
                    .find(|(n, _)| n.eq_ignore_ascii_case("content-length"))
                    .and_then(|(_, v)| v.parse::<usize>().ok())
                    .unwrap_or(0);
                while data.len() < head_end + length {
                    let n = stream.read(&mut buf).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    data.extend_from_slice(&buf[..n]);
                }
                log.lock().unwrap().push(Got {
                    method,
                    path,
                    headers,
                    body: data[head_end..].to_vec(),
                });
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                );
            });
        }
    });
    (port, seen)
}

/// Whether text beyond ASCII can be sent through this shell and curl. Command Prompt reads what's
/// typed in the console's code page, and Git's curl on Windows turns arguments into the ANSI code
/// page. Neither is anything to do with how the command is written.
fn takes_unicode(shell: CurlShell) -> bool {
    !(shell == CurlShell::Cmd || (shell == CurlShell::Bash && cfg!(windows)))
}

fn runs(program: &str, args: &[&str]) -> bool {
    Command::new(program)
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// The program that runs commands for a shell, if it's here.
fn available(shell: CurlShell) -> Option<String> {
    // On Windows, `bash` may be the stub that starts Linux, so Git's is looked for first.
    let git_bash = r"C:\Program Files\Git\bin\bash.exe";
    let bash = if cfg!(windows) && std::path::Path::new(git_bash).exists() {
        git_bash
    } else {
        "bash"
    };
    let found = match shell {
        CurlShell::Bash => runs(bash, &["-c", "curl --version"]).then(|| bash.to_string()),
        CurlShell::PowerShell => runs("pwsh", &["-NoProfile", "-Command", "curl.exe --version"])
            .then(|| "pwsh".to_string()),
        CurlShell::WindowsPowerShell if cfg!(windows) => runs(
            "powershell",
            &["-NoProfile", "-Command", "curl.exe --version"],
        )
        .then(|| "powershell".to_string()),
        CurlShell::Cmd if cfg!(windows) => {
            runs("cmd", &["/C", "curl.exe --version"]).then(|| "cmd".to_string())
        }
        _ => None,
    };
    if found.is_none() {
        eprintln!("skipping {shell:?}: not available here");
    }
    found
}

/// Runs a command in the shell, as if it had been pasted, with `env` set.
fn run_command(
    shell: CurlShell,
    program: &str,
    command: &str,
    env: &[(&str, &str)],
) -> Result<(), String> {
    let dir = tempfile::tempdir().unwrap();
    let mut cmd = match shell {
        CurlShell::Bash => {
            // Read from standard input, which keeps Windows from changing the text on the way.
            let mut c = Command::new(program);
            c.args(["--noprofile", "--norc", "-s"]);
            c
        }
        CurlShell::PowerShell | CurlShell::WindowsPowerShell => {
            // A file, with a byte order mark so that Windows PowerShell reads it as UTF-8.
            let file = dir.path().join("run.ps1");
            let mut bytes = vec![0xEF, 0xBB, 0xBF];
            bytes.extend_from_slice(command.as_bytes());
            std::fs::write(&file, bytes).unwrap();
            let mut c = Command::new(program);
            c.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
                .arg(&file);
            c
        }
        CurlShell::Cmd => {
            // Typed at the prompt, which is how a pasted command is read.
            let mut c = Command::new(program);
            c.args(["/Q", "/D"]);
            c
        }
    };
    cmd.current_dir(dir.path());
    for (k, v) in env {
        cmd.env(k, v);
    }
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    {
        let mut stdin = child.stdin.take().unwrap();
        match shell {
            CurlShell::Cmd => {
                let text = format!("{}\r\nexit\r\n", command.replace('\n', "\r\n"));
                let _ = stdin.write_all(text.as_bytes());
            }
            CurlShell::Bash => {
                let _ = stdin.write_all(format!("{command}\n").as_bytes());
            }
            _ => {}
        }
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    if text.to_lowercase().contains("curl: (") || (shell != CurlShell::Cmd && !out.status.success())
    {
        return Err(text);
    }
    Ok(())
}

/// Exports the request for the shell, runs it, and returns what the server was sent.
fn send_through(
    shell: CurlShell,
    program: &str,
    mut request: HttpRequest,
    env: &[(&str, &str)],
) -> Result<Got, String> {
    let (port, seen) = server();
    request.url = request.url.replace("PORT", &port.to_string());
    let e = export(&request, shell).unwrap();
    run_command(shell, program, &e.command, env)
        .map_err(|err| format!("{err}\n--- command ---\n{}", e.command))?;
    let got = seen.lock().unwrap().last().cloned();
    got.ok_or_else(|| format!("the server saw nothing\n--- command ---\n{}", e.command))
}

#[test]
fn every_shell_sends_headers_with_awkward_text_unchanged() {
    for shell in SHELLS {
        let Some(program) = available(shell) else {
            continue;
        };
        let mut r = get("http://127.0.0.1:PORT/h");
        // Command Prompt reads what's typed in the console's code page, so it gets ASCII only.
        let usable: Vec<&&str> = AWKWARD
            .iter()
            .filter(|v| takes_unicode(shell) || v.is_ascii())
            .collect();
        r.headers = usable
            .iter()
            .enumerate()
            .map(|(i, v)| param(&format!("X-H{i}"), v))
            .collect();
        let got =
            send_through(shell, &program, r, &[]).unwrap_or_else(|e| panic!("{shell:?}: {e}"));
        for (i, v) in usable.iter().enumerate() {
            assert_eq!(
                got.header(&format!("X-H{i}")),
                Some(**v),
                "{shell:?}: header {v:?}"
            );
        }
    }
}

#[test]
fn every_shell_sends_bodies_with_awkward_text_unchanged() {
    for shell in SHELLS {
        let Some(program) = available(shell) else {
            continue;
        };
        for value in AWKWARD
            .iter()
            .filter(|v| takes_unicode(shell) || v.is_ascii())
        {
            let mut r = get("http://127.0.0.1:PORT/b");
            r.method = "POST".into();
            r.body = body(BodyType::Text, value);
            let got = send_through(shell, &program, r, &[])
                .unwrap_or_else(|e| panic!("{shell:?} {value:?}: {e}"));
            assert_eq!(
                String::from_utf8_lossy(&got.body),
                *value,
                "{shell:?}: body {value:?}"
            );
            assert_eq!(got.method, "POST");
        }
    }
}

#[test]
fn every_shell_sends_multiline_json_unchanged() {
    for shell in SHELLS {
        let Some(program) = available(shell) else {
            continue;
        };
        let json = "{\n  \"name\": \"Ada \\\"the\\\" Countess\",\n  \"path\": \"C:\\\\temp\",\n  \"n\": [1, 2]\n}";
        let mut r = get("http://127.0.0.1:PORT/j");
        r.method = "PUT".into();
        r.body = body(BodyType::Json, json);
        let got =
            send_through(shell, &program, r, &[]).unwrap_or_else(|e| panic!("{shell:?}: {e}"));
        let sent = String::from_utf8_lossy(&got.body).into_owned();
        let parse = |s: &str| serde_json::from_str::<serde_json::Value>(s).unwrap();
        assert_eq!(parse(&sent), parse(json), "{shell:?}: {sent}");
        assert_eq!(got.method, "PUT");
        assert_eq!(got.header("content-type"), Some("application/json"));
    }
}

#[test]
fn every_shell_reads_secrets_from_the_environment() {
    for shell in SHELLS {
        let Some(program) = available(shell) else {
            continue;
        };
        let mut r = get("http://127.0.0.1:PORT/s");
        r.headers = vec![param("X-Token", &format!("Bearer {}", secret("apiToken")))];
        r.auth = Some(Auth::new(
            "basic",
            &[("username", "ada"), ("password", &secret("pw"))],
        ));
        let got = send_through(
            shell,
            &program,
            r,
            &[("apiToken", "tok-123"), ("pw", "p@ss")],
        )
        .unwrap_or_else(|e| panic!("{shell:?}: {e}"));
        assert_eq!(got.header("x-token"), Some("Bearer tok-123"), "{shell:?}");
        // "ada:p@ss"
        assert_eq!(
            got.header("authorization"),
            Some("Basic YWRhOnBAc3M="),
            "{shell:?}"
        );
    }
}

#[test]
fn every_shell_sends_forms_queries_and_methods() {
    for shell in SHELLS {
        let Some(program) = available(shell) else {
            continue;
        };
        let mut r = get("http://127.0.0.1:PORT/f");
        r.method = "PATCH".into();
        r.query = vec![param("q", "a b&c"), param("n", "100%")];
        r.body = Some(Body {
            kind: BodyType::Form,
            content: String::new(),
            fields: vec![param("name", "O'Brien \"x\""), param("v", "1&2=3")],
        });
        let got =
            send_through(shell, &program, r, &[]).unwrap_or_else(|e| panic!("{shell:?}: {e}"));
        assert_eq!(got.method, "PATCH", "{shell:?}");
        assert_eq!(got.path, "/f?q=a+b%26c&n=100%25", "{shell:?}");
        let text = String::from_utf8_lossy(&got.body).into_owned();
        // Newer curl writes a space as +, older as %20.
        assert_eq!(
            text.replace('+', "%20"),
            "name=O%27Brien%20%22x%22&v=1%262%3D3",
            "{shell:?}"
        );
    }
}

#[test]
fn every_shell_sends_multipart_text_fields_unchanged() {
    for shell in SHELLS {
        let Some(program) = available(shell) else {
            continue;
        };
        let mut r = get("http://127.0.0.1:PORT/m");
        r.method = "POST".into();
        r.body = Some(Body {
            kind: BodyType::Multipart,
            content: String::new(),
            fields: vec![param("a", "@not a file; type=x"), param("b", "say \"hi\"")],
        });
        let got =
            send_through(shell, &program, r, &[]).unwrap_or_else(|e| panic!("{shell:?}: {e}"));
        let text = String::from_utf8_lossy(&got.body).into_owned();
        assert!(
            text.contains("@not a file; type=x") && text.contains("say \"hi\""),
            "{shell:?}: {text}"
        );
        assert!(
            got.header("content-type")
                .unwrap()
                .starts_with("multipart/form-data")
        );
    }
}
