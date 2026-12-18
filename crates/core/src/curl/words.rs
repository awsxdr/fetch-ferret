//! Splits a pasted command into words the way the shell it came from would.
//!
//! Bash, PowerShell and Windows' Command Prompt all quote differently, and a curl command is
//! usually pasted from a web page, a terminal or browser dev tools without saying which. Each
//! splitter also turns the shell's own references to environment variables, such as `$TOKEN`,
//! `$env:TOKEN` and `%TOKEN%`, into `{{TOKEN}}`, so that they become variables of the request.

use super::CurlShell;

#[derive(Debug, Default)]
pub struct Words {
    pub words: Vec<String>,
    /// Names of the shell variables that became `{{variables}}`, in order of first use.
    pub variables: Vec<String>,
    pub notes: Vec<String>,
}

impl Words {
    fn variable(&mut self, name: &str) -> String {
        if !self.variables.iter().any(|v| v == name) {
            self.variables.push(name.to_string());
        }
        format!("{{{{{name}}}}}")
    }

    fn note(&mut self, note: &str) {
        if !self.notes.iter().any(|n| n == note) {
            self.notes.push(note.to_string());
        }
    }
}

/// Which shell a command looks like it was written for.
pub fn detect(text: &str) -> CurlShell {
    let lines: Vec<&str> = text.lines().map(str::trim_end).collect();
    let caret_lines = lines.iter().any(|l| l.ends_with(" ^") || *l == "^");
    if caret_lines || text.contains("^\"") {
        return CurlShell::Cmd;
    }
    let backtick_lines = lines.iter().any(|l| l.ends_with('`'));
    let lower = text.to_lowercase();
    if backtick_lines
        || lower.contains("$env:")
        || lower.contains("${env:")
        || text.contains("@'")
        || text.contains("@\"")
    {
        return CurlShell::PowerShell;
    }
    if lower.contains("curl.exe") {
        // Plain double quotes with \" inside is how Command Prompt does it. Single quotes mean
        // PowerShell.
        return if text.contains('\'') {
            CurlShell::PowerShell
        } else {
            CurlShell::Cmd
        };
    }
    CurlShell::Bash
}

pub fn split(text: &str, shell: CurlShell) -> Result<Words, String> {
    let text = text.trim_start_matches('\u{feff}').replace("\r\n", "\n");
    match shell {
        CurlShell::Bash => bash(&text),
        CurlShell::PowerShell => powershell(&text),
        CurlShell::WindowsPowerShell => {
            // This PowerShell puts quotes round an argument with a space in it, and the program
            // then reads the line again, so what it ends up with is not what was written.
            let mut w = powershell(&text)?;
            let line = w
                .words
                .iter()
                .map(|a| {
                    if a.is_empty() || a.contains([' ', '\t']) {
                        format!("\"{a}\"")
                    } else {
                        a.clone()
                    }
                })
                .collect::<Vec<_>>()
                .join(" ");
            w.words = msvcrt(&line);
            Ok(w)
        }
        CurlShell::Cmd => cmd(&text),
    }
}

fn is_name_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_'
}

fn is_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// Reads a name starting at `i`.
fn name_at(c: &[char], i: usize) -> Option<(String, usize)> {
    if !c.get(i).is_some_and(|ch| is_name_start(*ch)) {
        return None;
    }
    let end = (i..c.len())
        .find(|j| !is_name_char(c[*j]))
        .unwrap_or(c.len());
    Some((c[i..end].iter().collect(), end))
}

const OPERATORS_NOTE: &str =
    "Only the curl command was read. What comes after a pipe, `;` or `&&` was ignored.";

// Bash.

fn bash(text: &str) -> Result<Words, String> {
    let c: Vec<char> = text.chars().collect();
    let (mut w, mut cur, mut has) = (Words::default(), String::new(), false);
    let mut i = 0;
    macro_rules! flush {
        () => {
            if has {
                w.words.push(std::mem::take(&mut cur));
                has = false;
            }
        };
    }
    macro_rules! finish {
        () => {
            if has {
                w.words.push(cur);
            }
        };
    }
    while i < c.len() {
        match c[i] {
            ' ' | '\t' | '\n' | '\r' => {
                flush!();
                i += 1;
            }
            '\\' => {
                i += 1;
                match c.get(i) {
                    None => {}
                    Some('\n') => i += 1,
                    Some(&ch) => {
                        cur.push(ch);
                        has = true;
                        i += 1;
                    }
                }
            }
            '\'' => {
                has = true;
                i += 1;
                loop {
                    match c.get(i) {
                        None => return Err("a ' quote is never closed".into()),
                        Some('\'') => {
                            i += 1;
                            break;
                        }
                        Some(&ch) => {
                            cur.push(ch);
                            i += 1;
                        }
                    }
                }
            }
            '"' => {
                has = true;
                i += 1;
                loop {
                    match c.get(i) {
                        None => return Err("a \" quote is never closed".into()),
                        Some('"') => {
                            i += 1;
                            break;
                        }
                        Some('\\') => match c.get(i + 1) {
                            Some(&ch @ ('$' | '`' | '"' | '\\')) => {
                                cur.push(ch);
                                i += 2;
                            }
                            Some('\n') => i += 2,
                            _ => {
                                cur.push('\\');
                                i += 1;
                            }
                        },
                        Some('$') => i = dollar(&c, i, &mut cur, &mut w),
                        Some(&ch) => {
                            if ch == '`' {
                                w.note("A command in backticks was left as it is. FetchFerret doesn't run commands.");
                            }
                            cur.push(ch);
                            i += 1;
                        }
                    }
                }
            }
            '$' if c.get(i + 1) == Some(&'\'') => {
                has = true;
                i = ansi_c(&c, i + 2, &mut cur)?;
            }
            '$' => {
                has = true;
                i = dollar(&c, i, &mut cur, &mut w);
            }
            '|' | ';' => {
                w.note(OPERATORS_NOTE);
                break;
            }
            '&' if c.get(i + 1) == Some(&'&') => {
                w.note(OPERATORS_NOTE);
                break;
            }
            '>' | '<' if !has => {
                w.note("Redirections such as `> file` were ignored.");
                break;
            }
            '#' if !has => {
                while i < c.len() && c[i] != '\n' {
                    i += 1;
                }
            }
            ch => {
                cur.push(ch);
                has = true;
                i += 1;
            }
        }
    }
    finish!();
    Ok(w)
}

/// A `$` in bash: a variable, which becomes `{{name}}`, or something left as it is.
fn dollar(c: &[char], i: usize, cur: &mut String, w: &mut Words) -> usize {
    match c.get(i + 1) {
        Some('{') => {
            let close = (i + 2..c.len()).find(|j| c[*j] == '}');
            if let Some(close) = close
                && let Some((name, end)) = name_at(c, i + 2)
                && end == close
            {
                cur.push_str(&w.variable(&name));
                return close + 1;
            }
        }
        Some('(') => w.note(
            "A $(command) was left as it is. FetchFerret doesn't run commands, so replace it with a variable.",
        ),
        Some(_) => {
            if let Some((name, end)) = name_at(c, i + 1) {
                cur.push_str(&w.variable(&name));
                return end;
            }
        }
        None => {}
    }
    cur.push('$');
    i + 1
}

/// `$'...'`, which understands backslash escapes. Browsers use it for text that has line breaks
/// or non-ASCII characters in it. `i` is just after the opening quote.
fn ansi_c(c: &[char], mut i: usize, cur: &mut String) -> Result<usize, String> {
    let mut bytes: Vec<u8> = vec![];
    let push = |bytes: &mut Vec<u8>, ch: char| {
        let mut buf = [0u8; 4];
        bytes.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
    };
    let hex = |i: &mut usize, max: usize| -> Option<u32> {
        let start = *i;
        while *i < c.len() && *i - start < max && c[*i].is_ascii_hexdigit() {
            *i += 1;
        }
        u32::from_str_radix(&c[start..*i].iter().collect::<String>(), 16).ok()
    };
    loop {
        match c.get(i) {
            None => return Err("a $' quote is never closed".into()),
            Some('\'') => {
                i += 1;
                break;
            }
            Some('\\') => {
                i += 1;
                let Some(&e) = c.get(i) else { continue };
                i += 1;
                match e {
                    'n' => bytes.push(b'\n'),
                    't' => bytes.push(b'\t'),
                    'r' => bytes.push(b'\r'),
                    'a' => bytes.push(7),
                    'b' => bytes.push(8),
                    'e' | 'E' => bytes.push(27),
                    'f' => bytes.push(12),
                    'v' => bytes.push(11),
                    '\\' | '\'' | '"' | '?' => push(&mut bytes, e),
                    'x' => match hex(&mut i, 2) {
                        Some(b) => bytes.push(b as u8),
                        None => bytes.extend_from_slice(b"\\x"),
                    },
                    'u' | 'U' => {
                        let max = if e == 'u' { 4 } else { 8 };
                        match hex(&mut i, max).and_then(char::from_u32) {
                            Some(ch) => push(&mut bytes, ch),
                            None => bytes.extend_from_slice(format!("\\{e}").as_bytes()),
                        }
                    }
                    '0'..='7' => {
                        let start = i - 1;
                        while i < c.len() && i - start < 3 && ('0'..='7').contains(&c[i]) {
                            i += 1;
                        }
                        let n = u32::from_str_radix(&c[start..i].iter().collect::<String>(), 8)
                            .unwrap_or(0);
                        bytes.push(n as u8);
                    }
                    other => {
                        bytes.push(b'\\');
                        push(&mut bytes, other);
                    }
                }
            }
            Some(&ch) => {
                push(&mut bytes, ch);
                i += 1;
            }
        }
    }
    cur.push_str(&String::from_utf8_lossy(&bytes));
    Ok(i)
}

// PowerShell.

fn powershell(text: &str) -> Result<Words, String> {
    let c: Vec<char> = text.chars().collect();
    let (mut w, mut cur, mut has) = (Words::default(), String::new(), false);
    let mut i = 0;
    macro_rules! flush {
        () => {
            if has {
                w.words.push(std::mem::take(&mut cur));
                has = false;
            }
        };
    }
    macro_rules! finish {
        () => {
            if has {
                w.words.push(cur);
            }
        };
    }
    while i < c.len() {
        match c[i] {
            ' ' | '\t' | '\n' | '\r' => {
                flush!();
                i += 1;
            }
            '`' => {
                i += 1;
                match c.get(i) {
                    None => {}
                    Some('\n') => i += 1,
                    Some(&ch) => {
                        cur.push(ch);
                        has = true;
                        i += 1;
                    }
                }
            }
            ch if is_single_quote(ch) => {
                has = true;
                i += 1;
                i = single_quoted(&c, i, &mut cur)?;
            }
            ch if is_double_quote(ch) => {
                has = true;
                i += 1;
                i = double_quoted(&c, i, &mut cur, &mut w)?;
            }
            '@' if matches!(c.get(i + 1), Some('\'' | '"')) && c.get(i + 2) == Some(&'\n') => {
                has = true;
                let quote = c[i + 1];
                let start = i + 3;
                // The body ends at a line that starts with the quote and an @.
                if c.get(start) == Some(&quote) && c.get(start + 1) == Some(&'@') {
                    i = start + 2;
                    continue;
                }
                let Some(end) = (start..c.len()).find(|j| {
                    c[*j] == '\n' && c.get(j + 1) == Some(&quote) && c.get(j + 2) == Some(&'@')
                }) else {
                    return Err("a here-string is never closed".into());
                };
                if quote == '\'' {
                    cur.extend(&c[start..end]);
                } else {
                    expand_double(&c[start..end], &mut cur, &mut w);
                }
                i = end + 3;
            }
            '$' => {
                has = true;
                i = ps_dollar(&c, i, &mut cur, &mut w);
            }
            '|' | ';' => {
                w.note(OPERATORS_NOTE);
                break;
            }
            '>' | '<' if !has => {
                w.note("Redirections such as `> file` were ignored.");
                break;
            }
            '#' if !has => {
                while i < c.len() && c[i] != '\n' {
                    i += 1;
                }
            }
            ch => {
                cur.push(ch);
                has = true;
                i += 1;
            }
        }
    }
    finish!();
    // `--%` stops PowerShell reading the rest. It isn't an argument.
    w.words.retain(|word| word != "--%");
    Ok(w)
}

/// PowerShell reads curly quotes as quotes too.
fn is_single_quote(c: char) -> bool {
    matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}')
}

fn is_double_quote(c: char) -> bool {
    matches!(c, '"' | '\u{201C}' | '\u{201D}' | '\u{201E}')
}

/// Reads to the closing quote, where two in a row are one. `i` is after the opening quote.
fn single_quoted(c: &[char], mut i: usize, cur: &mut String) -> Result<usize, String> {
    loop {
        match c.get(i) {
            None => return Err("a ' quote is never closed".into()),
            Some(&q) if is_single_quote(q) && c.get(i + 1).is_some_and(|n| is_single_quote(*n)) => {
                cur.push(q);
                i += 2;
            }
            Some(&q) if is_single_quote(q) => return Ok(i + 1),
            Some(&ch) => {
                cur.push(ch);
                i += 1;
            }
        }
    }
}

/// Reads to the closing `"`, with PowerShell's backtick escapes and `""`. `i` is after the
/// opening quote.
fn double_quoted(
    c: &[char],
    mut i: usize,
    cur: &mut String,
    w: &mut Words,
) -> Result<usize, String> {
    let start = i;
    loop {
        match c.get(i) {
            None => return Err("a \" quote is never closed".into()),
            Some('`') => i += 2,
            Some(&q) if is_double_quote(q) && c.get(i + 1).is_some_and(|n| is_double_quote(*n)) => {
                i += 2
            }
            Some(&q) if is_double_quote(q) => break,
            Some(_) => i += 1,
        }
    }
    expand_double(&c[start..i.min(c.len())], cur, w);
    Ok(i + 1)
}

/// The text of a PowerShell double-quoted string with its escapes and variables worked out.
fn expand_double(body: &[char], cur: &mut String, w: &mut Words) {
    let mut i = 0;
    while i < body.len() {
        match body[i] {
            '`' => {
                i += 1;
                if let Some(&e) = body.get(i) {
                    cur.push(match e {
                        'n' => '\n',
                        't' => '\t',
                        'r' => '\r',
                        '0' => '\0',
                        'a' => '\u{7}',
                        'b' => '\u{8}',
                        'f' => '\u{c}',
                        'v' => '\u{b}',
                        other => other,
                    });
                    i += 1;
                }
            }
            q if is_double_quote(q) => {
                // A doubled quote, which is how PowerShell writes one inside.
                cur.push(q);
                i += if body.get(i + 1).is_some_and(|n| is_double_quote(*n)) {
                    2
                } else {
                    1
                };
            }
            '$' => i = ps_dollar(body, i, cur, w),
            ch => {
                cur.push(ch);
                i += 1;
            }
        }
    }
}

/// A `$` in PowerShell: `$env:NAME`, `${env:NAME}` or a variable of the script's own.
fn ps_dollar(c: &[char], i: usize, cur: &mut String, w: &mut Words) -> usize {
    let lower = |from: usize, n: usize| -> String {
        c[from.min(c.len())..(from + n).min(c.len())]
            .iter()
            .collect::<String>()
            .to_lowercase()
    };
    if c.get(i + 1) == Some(&'{') {
        if lower(i + 2, 4) == "env:"
            && let Some((name, end)) = name_at(c, i + 6)
            && c.get(end) == Some(&'}')
        {
            cur.push_str(&w.variable(&name));
            return end + 1;
        }
    } else if lower(i + 1, 4) == "env:" {
        if let Some((name, end)) = name_at(c, i + 5) {
            cur.push_str(&w.variable(&name));
            return end;
        }
    } else if c.get(i + 1) == Some(&'(') {
        w.note("A $(...) was left as it is. FetchFerret doesn't run commands, so replace it with a variable.");
    } else if let Some((name, end)) = name_at(c, i + 1) {
        w.note("A PowerShell variable was turned into a {{variable}} of the same name.");
        cur.push_str(&w.variable(&name));
        return end;
    }
    cur.push('$');
    i + 1
}

// Command Prompt.

/// Command Prompt, then the way curl.exe splits what it's given. They're separate steps: the
/// prompt takes out its own `^` escapes and `%variables%`, and the program then reads quotes
/// and backslashes. Browsers write `^"` for every quote, and that only makes sense in two steps.
fn cmd(text: &str) -> Result<Words, String> {
    let c: Vec<char> = text.chars().collect();
    let mut w = Words::default();
    let mut out = String::new();
    let (mut in_quotes, mut i) = (false, 0);
    while i < c.len() {
        match c[i] {
            '"' => {
                in_quotes = !in_quotes;
                out.push('"');
                i += 1;
            }
            '^' if !in_quotes => {
                i += 1;
                match c.get(i) {
                    // A caret before a line break joins the lines.
                    Some('\n') => i += 1,
                    Some(&ch) => {
                        out.push(ch);
                        i += 1;
                    }
                    None => {}
                }
            }
            '%' => {
                // `%NAME%`. A pair of hex digits is a percent-encoded character instead, as in
                // `%41%42`.
                let close = c[i + 1..]
                    .iter()
                    .position(|ch| *ch == '%')
                    .map(|p| p + i + 1);
                let name = close.map(|close| c[i + 1..close].iter().collect::<String>());
                match name {
                    Some(name)
                        if name.chars().next().is_some_and(is_name_start)
                            && name.chars().all(is_name_char)
                            && !(name.len() <= 2
                                && name.chars().all(|ch| ch.is_ascii_hexdigit())) =>
                    {
                        out.push_str(&w.variable(&name));
                        i = close.unwrap() + 1;
                    }
                    _ => {
                        out.push('%');
                        i += 1;
                    }
                }
            }
            ch => {
                out.push(ch);
                i += 1;
            }
        }
    }
    w.words = msvcrt(&out);
    Ok(w)
}

/// How a Windows program splits its command line: quotes group, `\"` is a quote, and
/// backslashes only count when they're in front of a quote.
fn msvcrt(line: &str) -> Vec<String> {
    let c: Vec<char> = line.chars().collect();
    let (mut words, mut cur, mut has, mut in_quotes) = (vec![], String::new(), false, false);
    let mut i = 0;
    while i < c.len() {
        match c[i] {
            '\\' => {
                let start = i;
                while c.get(i) == Some(&'\\') {
                    i += 1;
                }
                let slashes = i - start;
                has = true;
                if c.get(i) == Some(&'"') {
                    cur.extend(std::iter::repeat_n('\\', slashes / 2));
                    if slashes % 2 == 1 {
                        cur.push('"');
                        i += 1;
                    }
                } else {
                    cur.extend(std::iter::repeat_n('\\', slashes));
                }
            }
            '"' => {
                has = true;
                if in_quotes && c.get(i + 1) == Some(&'"') {
                    // Two quotes inside quotes make one.
                    cur.push('"');
                    i += 2;
                } else {
                    in_quotes = !in_quotes;
                    i += 1;
                }
            }
            ' ' | '\t' | '\n' | '\r' if !in_quotes => {
                if has {
                    words.push(std::mem::take(&mut cur));
                    has = false;
                }
                i += 1;
            }
            ch => {
                cur.push(ch);
                has = true;
                i += 1;
            }
        }
    }
    if has {
        words.push(cur);
    }
    words
}
