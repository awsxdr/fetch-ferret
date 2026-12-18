//! Writes a request as a curl command for Bash, PowerShell or Command Prompt.
//!
//! Each shell quotes differently, and Windows' two shells hand their arguments to `curl.exe`
//! in different ways, so every one has its own quoting. Secrets arrive as the name of the
//! variable that holds them, and are written as a reference to an environment variable of that
//! name, so that a command can be shared without the secret in it.

use crate::{
    http::parse_duration,
    model::{BodyType, HttpRequest, Param, RequestKind},
    vars::{VAR_CLOSE, VAR_OPEN},
};

use super::{CurlExport, CurlShell};

#[derive(Debug, Clone, PartialEq)]
enum Piece {
    Lit(String),
    /// An environment variable.
    Var(String),
}

/// One argument, as text and references to environment variables.
type Arg = Vec<Piece>;

fn lit(s: &str) -> Arg {
    let mut out = vec![];
    let mut rest = s;
    while let Some(open) = rest.find(VAR_OPEN) {
        let after = &rest[open + VAR_OPEN.len_utf8()..];
        let Some(close) = after.find(VAR_CLOSE) else {
            break;
        };
        if open > 0 {
            out.push(Piece::Lit(rest[..open].to_string()));
        }
        out.push(Piece::Var(env_name(&after[..close])));
        rest = &after[close + VAR_CLOSE.len_utf8()..];
    }
    if !rest.is_empty() || out.is_empty() {
        out.push(Piece::Lit(rest.to_string()));
    }
    out
}

/// Several arguments' worth of pieces as one, with neighbouring text made into one piece.
fn join(parts: &[Arg]) -> Arg {
    let mut out: Arg = vec![];
    for piece in parts.iter().flatten() {
        match (out.last_mut(), piece) {
            (Some(Piece::Lit(a)), Piece::Lit(b)) => a.push_str(b),
            _ => out.push(piece.clone()),
        }
    }
    out
}

/// A variable name as an environment variable can have it.
fn env_name(name: &str) -> String {
    let mut out: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if out.chars().next().is_none_or(|c| c.is_ascii_digit()) {
        out.insert(0, '_');
    }
    out
}

// Quoting.

fn plain(arg: &Arg) -> Option<&str> {
    match arg.as_slice() {
        [Piece::Lit(s)]
            if !s.is_empty()
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.') =>
        {
            Some(s)
        }
        _ => None,
    }
}

fn bash(arg: &Arg) -> String {
    if let Some(s) = plain(arg) {
        return s.to_string();
    }
    let mut out = String::new();
    for piece in arg {
        match piece {
            Piece::Lit(s) if s.is_empty() => {}
            Piece::Lit(s) => out += &format!("'{}'", s.replace('\'', "'\\''")),
            Piece::Var(name) => out += &format!("\"${{{name}}}\""),
        }
    }
    if out.is_empty() { "''".into() } else { out }
}

/// What a Windows program needs in front of `"` and at the end, so that it reads the text back
/// the same way: a backslash before a quote is doubled, and the quote gets one more.
fn msvcrt_escape(s: &str, at_end: bool) -> String {
    let mut out = String::new();
    let mut slashes = 0;
    for c in s.chars() {
        match c {
            '\\' => {
                slashes += 1;
                out.push(c);
            }
            '"' => {
                out.extend(std::iter::repeat_n('\\', slashes + 1));
                out.push('"');
                slashes = 0;
            }
            _ => {
                slashes = 0;
                out.push(c);
            }
        }
    }
    if at_end {
        out.extend(std::iter::repeat_n('\\', slashes));
    }
    out
}

const SMART_SINGLE: [char; 4] = ['\u{2018}', '\u{2019}', '\u{201A}', '\u{201B}'];
const SMART_DOUBLE: [char; 3] = ['\u{201C}', '\u{201D}', '\u{201E}'];

/// `legacy` is for Windows PowerShell, which strips the double quotes from what it passes on
/// unless they're written as `\"`.
fn powershell(arg: &Arg, legacy: bool) -> String {
    if let Some(s) = plain(arg) {
        return s.to_string();
    }
    let last = arg.len().saturating_sub(1);
    // PowerShell wraps an argument that has a space in it in quotes, and a backslash just
    // before the closing one would then escape it.
    let wrapped = arg.iter().any(|p| {
        matches!(p, Piece::Lit(s) if s.contains([' ', '\t'])) || matches!(p, Piece::Var(_))
    });
    let fix = |s: &str, i: usize| {
        if legacy {
            msvcrt_escape(s, i == last && wrapped)
        } else {
            s.to_string()
        }
    };
    if let [Piece::Lit(s)] = arg.as_slice() {
        // PowerShell reads curly quotes as quotes, so they're doubled like a straight one.
        let mut out = String::from("'");
        for c in fix(s, 0).chars() {
            out.push(c);
            if c == '\'' || SMART_SINGLE.contains(&c) {
                out.push(c);
            }
        }
        out.push('\'');
        return out;
    }
    let mut out = String::from("\"");
    for (i, piece) in arg.iter().enumerate() {
        match piece {
            Piece::Lit(s) => {
                for c in fix(s, i).chars() {
                    if c == '`' || c == '"' || c == '$' || SMART_DOUBLE.contains(&c) {
                        out.push('`');
                    }
                    out.push(c);
                }
            }
            Piece::Var(name) => out += &format!("${{env:{name}}}"),
        }
    }
    out.push('"');
    out
}

/// Command Prompt doesn't see backslashes, so a quote that curl reads as part of the text still
/// switches the prompt's own idea of being inside quotes, and what's between the quotes then
/// isn't protected. Text that has any character the prompt cares about is therefore written
/// with every special character, quotes included, escaped by a `^`, as browsers do. Simple text
/// is just put in quotes.
fn cmd(arg: &Arg) -> String {
    if let Some(s) = plain(arg) {
        return s.to_string();
    }
    let special = |c: char| "\"^&|<>()%!".contains(c);
    let simple = arg.iter().all(|p| match p {
        Piece::Lit(s) => !s.chars().any(special),
        Piece::Var(_) => true,
    });
    let mut out = String::new();
    let last = arg.len().saturating_sub(1);
    if simple {
        out.push('"');
        for (i, piece) in arg.iter().enumerate() {
            match piece {
                // A backslash just before the closing quote would escape it.
                Piece::Lit(s) => out += &msvcrt_escape(s, i == last),
                Piece::Var(name) => out += &format!("%{name}%"),
            }
        }
        out.push('"');
        return out;
    }
    out.push_str("^\"");
    for (i, piece) in arg.iter().enumerate() {
        match piece {
            Piece::Lit(s) => {
                for c in msvcrt_escape(s, i == last).chars() {
                    if special(c) {
                        out.push('^');
                    }
                    out.push(c);
                }
            }
            Piece::Var(name) => out += &format!("%{name}%"),
        }
    }
    out.push_str("^\"");
    out
}

fn quote(arg: &Arg, shell: CurlShell) -> String {
    match shell {
        CurlShell::Bash => bash(arg),
        CurlShell::PowerShell => powershell(arg, false),
        CurlShell::WindowsPowerShell => powershell(arg, true),
        CurlShell::Cmd => cmd(arg),
    }
}

// The command.

/// Percent-encodes the way requests are sent, leaving variable references alone.
fn encode(s: &str) -> String {
    let mut out = String::new();
    let mut in_var = false;
    for c in s.chars() {
        match c {
            VAR_OPEN => {
                in_var = true;
                out.push(c);
            }
            VAR_CLOSE => {
                in_var = false;
                out.push(c);
            }
            _ if in_var => out.push(c),
            ' ' => out.push('+'),
            c if c.is_ascii_alphanumeric() || "*-._".contains(c) => out.push(c),
            c => {
                let mut buf = [0u8; 4];
                for b in c.encode_utf8(&mut buf).bytes() {
                    out.push_str(&format!("%{b:02X}"));
                }
            }
        }
    }
    out
}

fn with_query(url: &str, query: &[(String, String)]) -> String {
    if query.is_empty() {
        return url.to_string();
    }
    let sep = if !url.contains('?') {
        "?"
    } else if url.ends_with('?') || url.ends_with('&') {
        ""
    } else {
        "&"
    };
    let pairs: Vec<String> = query
        .iter()
        .map(|(k, v)| format!("{}={}", encode(k), encode(v)))
        .collect();
    format!("{url}{sep}{}", pairs.join("&"))
}

fn seconds(timeout: &str) -> Option<String> {
    let d = parse_duration(timeout).ok()?;
    let s = format!("{:.3}", d.as_secs_f64());
    Some(s.trim_end_matches('0').trim_end_matches('.').to_string())
}

fn enabled(list: &[Param]) -> impl Iterator<Item = &Param> {
    list.iter().filter(|p| !p.disabled)
}

pub fn export(request: &HttpRequest, shell: CurlShell) -> Result<CurlExport, String> {
    if request.kind == RequestKind::Ws {
        return Err("a WebSocket can't be written as a curl command".into());
    }
    let mut notes: Vec<String> = vec![];
    let mut opts: Vec<Vec<Arg>> = vec![];
    let flag = |s: &str| lit(s);

    let mut headers: Vec<(String, String)> = enabled(&request.headers)
        .map(|h| (h.name.clone(), h.value.clone()))
        .collect();
    let mut query: Vec<(String, String)> = enabled(&request.query)
        .map(|q| (q.name.clone(), q.value.clone()))
        .collect();
    let has_header = |headers: &[(String, String)], name: &str| {
        headers.iter().any(|(n, _)| n.eq_ignore_ascii_case(name))
    };

    // Authentication.
    if let Some(auth) = &request.auth {
        match auth.kind.as_str() {
            "basic" => opts.push(vec![
                flag("-u"),
                join(&[
                    lit(auth.get("username")),
                    lit(":"),
                    lit(auth.get("password")),
                ]),
            ]),
            "bearer" => headers.push((
                "Authorization".into(),
                format!("Bearer {}", auth.get("token")),
            )),
            "apikey" if auth.get("in") == "query" => {
                query.push((auth.get("key").into(), auth.get("value").into()))
            }
            "apikey" => headers.push((auth.get("key").into(), auth.get("value").into())),
            "awsv4" => {
                opts.push(vec![
                    flag("--aws-sigv4"),
                    join(&[lit(&format!(
                        "aws:amz:{}:{}",
                        auth.get("region"),
                        auth.get("service")
                    ))]),
                ]);
                opts.push(vec![
                    flag("-u"),
                    join(&[
                        lit(auth.get("accessKey")),
                        lit(":"),
                        lit(auth.get("secretKey")),
                    ]),
                ]);
                if !auth.get("sessionToken").is_empty() {
                    headers.push((
                        "x-amz-security-token".into(),
                        auth.get("sessionToken").into(),
                    ));
                }
                notes.push("`--aws-sigv4` needs curl 7.75 or newer.".into());
            }
            "oauth2" => {
                headers.push((
                    "Authorization".into(),
                    format!("Bearer {VAR_OPEN}ACCESS_TOKEN{VAR_CLOSE}"),
                ));
                notes.push("OAuth 2 tokens are never copied. Set ACCESS_TOKEN to a token.".into());
            }
            other => notes.push(format!(
                "`{other}` auth can't be written as curl options, so it was left out."
            )),
        }
    }

    // The body.
    let mut data: Vec<Vec<Arg>> = vec![];
    let mut default_type: Option<&str> = None;
    if let Some(body) = &request.body {
        match body.kind {
            BodyType::Json | BodyType::Text | BodyType::Xml => {
                if !body.content.is_empty() {
                    default_type = Some(match body.kind {
                        BodyType::Json => "application/json",
                        BodyType::Xml => "application/xml",
                        _ => "text/plain; charset=utf-8",
                    });
                    let mut content = body.content.clone();
                    // Command Prompt can't have a line break in an argument.
                    if shell == CurlShell::Cmd && content.contains('\n') {
                        match serde_json::from_str::<serde_json::Value>(&content) {
                            Ok(v) if body.kind == BodyType::Json => {
                                content = serde_json::to_string(&v).unwrap_or(content);
                                notes.push("The JSON was put on one line, because Command Prompt can't have line breaks in a command.".into());
                            }
                            _ => {
                                notes.push("This body has line breaks, which Command Prompt can't put in a command. Save it as body.txt and the command will send that.".into());
                                content = "@body.txt".into();
                                data.push(vec![flag("--data-binary"), lit(&content)]);
                                content.clear();
                            }
                        }
                    }
                    if !content.is_empty() {
                        data.push(vec![flag("--data-raw"), lit(&content)]);
                    }
                }
            }
            BodyType::Form => {
                for f in enabled(&body.fields) {
                    data.push(vec![
                        flag("--data-urlencode"),
                        join(&[lit(&encode(&f.name)), lit("="), lit(&f.value)]),
                    ]);
                }
                if data.is_empty() {
                    data.push(vec![flag("--data-raw"), lit("")]);
                }
            }
            BodyType::Multipart => {
                for f in enabled(&body.fields) {
                    if f.file {
                        data.push(vec![
                            flag("-F"),
                            join(&[lit(&f.name), lit("=@"), lit(&f.value)]),
                        ]);
                    } else {
                        data.push(vec![
                            flag("--form-string"),
                            join(&[lit(&f.name), lit("="), lit(&f.value)]),
                        ]);
                    }
                }
            }
            BodyType::File => {
                default_type = Some("application/octet-stream");
                data.push(vec![
                    flag("--data-binary"),
                    join(&[lit("@"), lit(&body.content)]),
                ]);
                notes.push(
                    "The file's path is relative to the project folder, so it may need changing."
                        .into(),
                );
            }
        }
    }
    if let Some(ct) = default_type
        && !has_header(&headers, "content-type")
    {
        headers.push(("Content-Type".into(), ct.into()));
    }
    if request.kind == RequestKind::Sse {
        if !has_header(&headers, "accept") {
            headers.push(("Accept".into(), "text/event-stream".into()));
        }
        opts.push(vec![flag("-N")]);
    }

    // The method. `-d` and `-F` make a POST by themselves.
    let method = request.method.to_uppercase();
    let has_body = !data.is_empty();
    match (method.as_str(), has_body) {
        ("HEAD", _) => opts.insert(0, vec![flag("-I")]),
        ("GET", false) | ("POST", true) => {}
        _ => opts.insert(0, vec![flag("-X"), lit(&method)]),
    }
    for header in headers {
        let (name, value) = header;
        let arg = if value.is_empty() {
            join(&[lit(&name), lit(";")])
        } else {
            join(&[lit(&name), lit(": "), lit(&value)])
        };
        opts.push(vec![flag("-H"), arg]);
    }
    opts.extend(data);

    if request.settings.follow_redirects.unwrap_or(true) {
        opts.push(vec![flag("-L")]);
    }
    if request.settings.verify_tls == Some(false) {
        opts.push(vec![flag("-k")]);
    }
    if let Some(t) = request.settings.timeout.as_deref().and_then(seconds) {
        opts.push(vec![flag("--max-time"), lit(&t)]);
    }

    // Put it together.
    let url_arg = lit(&with_query(&request.url, &query));
    let program = if shell == CurlShell::Bash {
        "curl"
    } else {
        "curl.exe"
    };
    let mut lines = vec![format!("{program} {}", quote(&url_arg, shell))];
    for option in &opts {
        lines.push(
            option
                .iter()
                .map(|a| quote(a, shell))
                .collect::<Vec<_>>()
                .join(" "),
        );
    }
    let (join_with, indent) = match shell {
        CurlShell::Bash => (" \\\n", "  "),
        CurlShell::PowerShell | CurlShell::WindowsPowerShell => (" `\n", "  "),
        CurlShell::Cmd => (" ^\n", "  "),
    };
    let command = lines
        .iter()
        .enumerate()
        .map(|(i, l)| {
            if i == 0 {
                l.clone()
            } else {
                format!("{indent}{l}")
            }
        })
        .collect::<Vec<_>>()
        .join(join_with);

    // The environment variables the command reads, in the order they appear.
    let mut variables: Vec<String> = vec![];
    for arg in std::iter::once(&url_arg).chain(opts.iter().flatten()) {
        for piece in arg {
            if let Piece::Var(name) = piece
                && !variables.contains(name)
            {
                variables.push(name.clone());
            }
        }
    }
    if shell == CurlShell::Cmd && !variables.is_empty() {
        notes.push("A value with a quote, &, | or ^ in it can't be passed through %variables% in Command Prompt.".into());
    }
    Ok(CurlExport {
        command,
        variables,
        notes,
    })
}
