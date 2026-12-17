//! Turning "the data changed from A to B" into byte-range replacements.

use saphyr_parser::ScalarStyle;

use super::Value;
use super::emit;
use super::parse::{Entry, Node, parse};

#[derive(Clone)]
enum Seg {
    Key(String),
    Index(usize),
}

enum Op {
    Set(Vec<Seg>, Value),
    Remove(Vec<Seg>),
    /// Add a key to the mapping at the path. The keys are those that should precede it.
    Insert(Vec<Seg>, String, Value, Vec<String>),
    Append(Vec<Seg>, Value),
}

fn diff(path: &mut Vec<Seg>, old: &Value, new: &Value, out: &mut Vec<Op>) {
    if old == new {
        return;
    }
    match (old, new) {
        (Value::Map(a), Value::Map(b)) => {
            let common = |x: &[(String, Value)], y: &[(String, Value)]| -> Vec<String> {
                x.iter()
                    .filter(|(k, _)| y.iter().any(|(j, _)| j == k))
                    .map(|(k, _)| k.clone())
                    .collect()
            };
            if common(a, b) != common(b, a) && !path.is_empty() {
                return out.push(Op::Set(path.clone(), new.clone()));
            }
            for (k, _) in a.iter().filter(|(k, _)| new.get(k).is_none()) {
                out.push(Op::Remove(
                    [path.clone(), vec![Seg::Key(k.clone())]].concat(),
                ));
            }
            for (i, (k, v)) in b.iter().enumerate() {
                match old.get(k) {
                    Some(o) => {
                        path.push(Seg::Key(k.clone()));
                        diff(path, o, v, out);
                        path.pop();
                    }
                    None => out.push(Op::Insert(
                        path.clone(),
                        k.clone(),
                        v.clone(),
                        b[..i].iter().map(|(k, _)| k.clone()).collect(),
                    )),
                }
            }
        }
        (Value::Seq(a), Value::Seq(b)) if a.len() == b.len() => {
            for (i, (o, n)) in a.iter().zip(b).enumerate() {
                path.push(Seg::Index(i));
                diff(path, o, n, out);
                path.pop();
            }
        }
        (Value::Seq(a), Value::Seq(b)) if b.len() > a.len() && b.starts_with(a) => {
            for v in &b[a.len()..] {
                out.push(Op::Append(path.clone(), v.clone()));
            }
        }
        _ => out.push(Op::Set(path.clone(), new.clone())),
    }
}

fn newline(src: &str) -> &'static str {
    if src.contains("\r\n") { "\r\n" } else { "\n" }
}

fn line_start(s: &str, i: usize) -> usize {
    s[..i].rfind('\n').map_or(0, |p| p + 1)
}

fn next_line(s: &str, i: usize) -> usize {
    s[i..].find('\n').map_or(s.len(), |p| i + p + 1)
}

/// End of the lines belonging to the entry whose key is at `key_start`, excluding trailing blank lines.
fn entry_end(s: &str, key_start: usize) -> usize {
    let indent = key_start - line_start(s, key_start);
    let mut end = next_line(s, key_start);
    let first = s[key_start..end].trim_end();
    let may_be_list = first.ends_with(':');
    let mut p = end;
    while p < s.len() {
        let n = next_line(s, p);
        let line = s[p..n].trim_end_matches(['\r', '\n']);
        if !line.trim().is_empty() {
            let depth = line.len() - line.trim_start_matches(' ').len();
            let rest = &line[depth..];
            let list_item =
                may_be_list && depth == indent && (rest == "-" || rest.starts_with("- "));
            if depth <= indent && !list_item {
                if depth == indent && may_be_list && rest.starts_with('#') {
                    p = n;
                    continue;
                }
                break;
            }
            end = n;
        }
        p = n;
    }
    end
}

/// End of a quoted scalar. saphyr's span runs on over any trailing comment.
fn quoted_end(s: &str, start: usize, style: ScalarStyle) -> Result<usize, String> {
    let b = s.as_bytes();
    let mut i = start + 1;
    while i < b.len() {
        match (style, b[i]) {
            (ScalarStyle::DoubleQuoted, b'\\') => i += 2,
            (ScalarStyle::DoubleQuoted, b'"') => return Ok(i + 1),
            (ScalarStyle::SingleQuoted, b'\'') if b.get(i + 1) == Some(&b'\'') => i += 2,
            (ScalarStyle::SingleQuoted, b'\'') => return Ok(i + 1),
            _ => i += 1,
        }
    }
    Err("unterminated string".into())
}

struct Found<'a> {
    node: &'a Node,
    /// Set when the node is the value of a mapping entry.
    entry: Option<&'a Entry>,
    in_flow: bool,
}

fn find<'a>(root: &'a Node, path: &[Seg]) -> Result<Found<'a>, String> {
    let mut found = Found {
        node: root,
        entry: None,
        in_flow: false,
    };
    for seg in path {
        found = match (seg, found.node) {
            (Seg::Key(k), Node::Map { flow, entries }) => {
                let e = entries
                    .iter()
                    .find(|e| e.key == *k)
                    .ok_or(format!("`{k}` not found"))?;
                Found {
                    node: &e.value,
                    entry: Some(e),
                    in_flow: found.in_flow || *flow,
                }
            }
            (Seg::Index(i), Node::Seq { flow, items }) => Found {
                node: items.get(*i).ok_or("list item not found")?,
                entry: None,
                in_flow: found.in_flow || *flow,
            },
            _ => return Err("file is shaped differently from the model".into()),
        };
    }
    Ok(found)
}

fn replace_entry(src: &mut String, e: &Entry, value: &Value) -> Result<(), String> {
    let colon = e.key_end + src[e.key_end..].find(':').ok_or("no colon after key")?;
    let indent = e.key_start - line_start(src, e.key_start);
    let first_line = &src[colon + 1..next_line(src, colon)];
    // Keep a comment that sits on a block scalar's header line: `content: | # note`
    let header = first_line.trim();
    let comment = match header.find(" #") {
        Some(i) if header.starts_with(['|', '>']) => header[i..].to_string(),
        _ => String::new(),
    };
    let nl = newline(src);
    let end = entry_end(src, e.key_start);
    src.replace_range(colon..end, &emit::after_key(value, indent, nl, &comment));
    Ok(())
}

fn set(src: &mut String, path: &[Seg], value: &Value) -> Result<(), String> {
    let root = parse(src)?;
    let found = find(&root, path)?;
    if let (
        Node::Scalar {
            start,
            end,
            style,
            text,
        },
        Value::Scalar { text: new, plain },
    ) = (found.node, value)
    {
        let block = matches!(style, ScalarStyle::Literal | ScalarStyle::Folded);
        if !block && !new.contains('\n') && !text.is_empty() {
            let (end, rendered) = match style {
                ScalarStyle::SingleQuoted => (
                    quoted_end(src, *start, *style)?,
                    format!("'{}'", new.replace('\'', "''")),
                ),
                ScalarStyle::DoubleQuoted => {
                    (quoted_end(src, *start, *style)?, emit::double_quoted(new))
                }
                _ => {
                    // `port: 5000` edited to 8080 should stay unquoted.
                    let typed = |s: &str| s.parse::<f64>().is_ok() || s == "true" || s == "false";
                    let safe = *plain
                        || emit::plain_safe(new, found.in_flow)
                        || (typed(text) && typed(new) && new.trim() == new);
                    (
                        start + src[*start..*end].trim_end().len(),
                        if safe {
                            new.clone()
                        } else {
                            emit::double_quoted(new)
                        },
                    )
                }
            };
            src.replace_range(*start..end, &rendered);
            return Ok(());
        }
    }
    replace_entry(
        src,
        found
            .entry
            .ok_or("can't replace a bare list item in place")?,
        value,
    )
}

fn remove(src: &mut String, path: &[Seg]) -> Result<(), String> {
    let root = parse(src)?;
    let e = find(&root, path)?
        .entry
        .ok_or("can't remove a list item in place")?;
    let start = line_start(src, e.key_start);
    if !src[start..e.key_start].trim().is_empty() {
        return Err("key shares its line with other content".into());
    }
    let mut end = entry_end(src, e.key_start);
    let blank_before = start == 0 || src[line_start(src, start - 1)..start].trim().is_empty();
    if blank_before && end < src.len() && src[end..next_line(src, end)].trim().is_empty() {
        end = next_line(src, end);
    }
    src.replace_range(start..end, "");
    Ok(())
}

fn insert(
    src: &mut String,
    path: &[Seg],
    key: &str,
    value: &Value,
    before: &[String],
) -> Result<(), String> {
    let root = parse(src)?;
    let found = find(&root, path)?;
    let nl = newline(src);
    match found.node {
        Node::Map {
            flow: false,
            entries,
        } if !entries.is_empty() => {
            let indent = entries[0].key_start - line_start(src, entries[0].key_start);
            let previous = before
                .iter()
                .rev()
                .find_map(|k| entries.iter().find(|e| e.key == *k));
            let at = match previous {
                Some(e) => entry_end(src, e.key_start),
                None => line_start(src, entries[0].key_start),
            };
            src.insert_str(at, &emit::entry(key, value, indent, nl));
            Ok(())
        }
        Node::Map { flow: false, .. } if path.is_empty() => {
            src.push_str(&emit::entry(key, value, 0, nl));
            Ok(())
        }
        node => {
            // A flow mapping or an empty value: rewrite it as a block mapping.
            let mut all = match node.to_value() {
                Value::Map(entries) => entries,
                _ => vec![],
            };
            all.push((key.to_string(), value.clone()));
            replace_entry(
                src,
                found.entry.ok_or("nowhere to insert")?,
                &Value::Map(all),
            )
        }
    }
}

fn append(src: &mut String, path: &[Seg], value: &Value) -> Result<(), String> {
    let root = parse(src)?;
    let found = find(&root, path)?;
    let (Node::Seq { flow: false, .. }, Some(e)) = (found.node, found.entry) else {
        return Err("not a block list".into());
    };
    let first = next_line(src, e.key_start);
    let indent = src[first..]
        .lines()
        .find(|l| l.trim_start().starts_with('-'))
        .map(|l| l.len() - l.trim_start().len())
        .ok_or("couldn't find the list's indentation")?;
    let at = entry_end(src, e.key_start);
    let text = emit::item(value, indent, newline(src));
    src.insert_str(at, &text);
    Ok(())
}

fn prepare(src: &str) -> String {
    let mut out = src.to_string();
    if !out.is_empty() && !out.ends_with('\n') {
        out += newline(src);
    }
    out
}

/// Touch only the fields that changed.
pub fn precise(src: &str, old: &Value, new: &Value) -> Result<String, String> {
    let mut ops = vec![];
    diff(&mut vec![], old, new, &mut ops);
    let mut out = prepare(src);
    for op in ops {
        match op {
            // A field the model defaults (like `method`) may not be in the file yet.
            Op::Set(path, v) => match path.split_last() {
                Some((Seg::Key(k), parent)) if find(&parse(&out)?, &path).is_err() => {
                    insert(&mut out, parent, k, &v, &[])?
                }
                _ => set(&mut out, &path, &v)?,
            },
            Op::Remove(path) => {
                if find(&parse(&out)?, &path).is_ok() {
                    remove(&mut out, &path)?
                }
            }
            Op::Insert(path, k, v, before) => insert(&mut out, &path, &k, &v, &before)?,
            Op::Append(path, v) => append(&mut out, &path, &v)?,
        }
    }
    Ok(out)
}

/// Rewrite each top-level section that changed, leaving the other sections alone.
pub fn coarse(src: &str, old: &Value, new: &Value) -> Result<String, String> {
    let (Value::Map(a), Value::Map(b)) = (old, new) else {
        return Err("not a mapping".into());
    };
    let mut out = prepare(src);
    let present = |out: &str, k: &str| Ok::<_, String>(parse(out)?.to_value().get(k).is_some());
    for (k, _) in a {
        if new.get(k).is_none() && present(&out, k)? {
            remove(&mut out, &[Seg::Key(k.clone())])?;
        }
    }
    for (i, (k, v)) in b.iter().enumerate() {
        if old.get(k) == Some(v) {
            continue;
        }
        if present(&out, k)? {
            let root = parse(&out)?;
            let found = find(&root, &[Seg::Key(k.clone())])?;
            replace_entry(&mut out, found.entry.ok_or("no entry")?, v)?;
        } else {
            let before: Vec<String> = b[..i].iter().map(|(k, _)| k.clone()).collect();
            insert(&mut out, &[], k, v, &before)?;
        }
    }
    Ok(out)
}
