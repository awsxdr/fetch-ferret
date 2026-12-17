//! Writing new YAML text.

use super::Value;
use super::parse::{Node, parse};

pub fn plain_safe(s: &str, flow: bool) -> bool {
    if s.is_empty() || s.contains(['\n', '\r']) || (flow && s.contains([',', '[', ']', '{', '}'])) {
        return false;
    }
    let lower = s.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "true" | "false" | "null" | "~" | "yes" | "no" | "on" | "off"
    ) || s.parse::<f64>().is_ok()
    {
        return false;
    }
    match parse(&format!("k: {s}\n")) {
        Ok(Node::Map { entries, .. }) => matches!(
            entries.as_slice(),
            [e] if matches!(&e.value, Node::Scalar { text, style: saphyr_parser::ScalarStyle::Plain, .. } if text == s)
        ),
        _ => false,
    }
}

pub fn double_quoted(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out += "\\\"",
            '\\' => out += "\\\\",
            '\n' => out += "\\n",
            '\r' => out += "\\r",
            '\t' => out += "\\t",
            c if c.is_control() => out += &format!("\\u{:04x}", c as u32),
            c => out.push(c),
        }
    }
    out + "\""
}

/// Whether a literal block scalar can hold this value exactly.
fn block_safe(v: &str) -> bool {
    let body = v.trim_end_matches('\n');
    let Some(first) = body.split('\n').find(|l| !l.trim().is_empty()) else {
        return false;
    };
    // Lines of only spaces or tabs are indistinguishable from the gaps between entries.
    let whitespace_line = body
        .split('\n')
        .any(|l| !l.is_empty() && l.trim().is_empty());
    v.contains('\n')
        && v.len() - body.len() <= 1
        && !whitespace_line
        && !first.starts_with('\t')
        && !v.chars().any(|c| c.is_control() && c != '\n' && c != '\t')
}

fn block(v: &str, indent: usize, nl: &str, comment: &str) -> String {
    let body = v.trim_end_matches('\n');
    let chomp = if v.len() == body.len() { "-" } else { "" };
    let first = body.split('\n').find(|l| !l.is_empty()).unwrap_or("");
    let width = if first.starts_with(' ') { "2" } else { "" };
    let mut out = format!("|{width}{chomp}{comment}{nl}");
    for line in body.split('\n') {
        if !line.is_empty() {
            out += &" ".repeat(indent);
            out += line;
        }
        out += nl;
    }
    out
}

/// Everything after `key`, starting with the colon and ending with a newline.
pub fn after_key(value: &Value, indent: usize, nl: &str, comment: &str) -> String {
    match value {
        Value::Scalar { text, plain } => {
            if block_safe(text) {
                format!(": {}", block(text, indent + 2, nl, comment))
            } else if *plain || plain_safe(text, false) {
                format!(": {text}{comment}{nl}")
            } else {
                format!(": {}{comment}{nl}", double_quoted(text))
            }
        }
        Value::Map(e) if e.is_empty() => format!(": {{}}{nl}"),
        Value::Seq(s) if s.is_empty() => format!(": []{nl}"),
        Value::Map(entries) => {
            let inner: String = entries
                .iter()
                .map(|(k, v)| entry(k, v, indent + 2, nl))
                .collect();
            format!(":{nl}{inner}")
        }
        Value::Seq(items) => {
            let inner: String = items.iter().map(|v| item(v, indent + 2, nl)).collect();
            format!(":{nl}{inner}")
        }
    }
}

pub fn entry(key: &str, value: &Value, indent: usize, nl: &str) -> String {
    let key = if plain_safe(key, false) {
        key.to_string()
    } else {
        double_quoted(key)
    };
    format!(
        "{}{key}{}",
        " ".repeat(indent),
        after_key(value, indent, nl, "")
    )
}

pub fn item(value: &Value, indent: usize, nl: &str) -> String {
    let pad = " ".repeat(indent);
    match value {
        Value::Map(entries) if !entries.is_empty() => {
            let inner: String = entries
                .iter()
                .map(|(k, v)| entry(k, v, indent + 2, nl))
                .collect();
            format!("{pad}- {}", &inner[indent + 2..])
        }
        Value::Scalar { text, .. } => format!("{pad}- {}{nl}", double_quoted(text)),
        _ => format!("{pad}- {{}}{nl}"),
    }
}
