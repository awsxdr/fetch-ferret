//! A YAML tree that remembers where each node is in the source.

use saphyr_parser::{Event, Parser, ScalarStyle};

use super::Value;

pub enum Node {
    Scalar {
        start: usize,
        end: usize,
        style: ScalarStyle,
        text: String,
    },
    Map {
        flow: bool,
        entries: Vec<Entry>,
    },
    Seq {
        flow: bool,
        items: Vec<Node>,
    },
}

pub struct Entry {
    pub key: String,
    pub key_start: usize,
    pub key_end: usize,
    pub value: Node,
}

impl Node {
    pub fn to_value(&self) -> Value {
        match self {
            Node::Scalar { text, style, .. } => Value::Scalar {
                text: text.clone(),
                plain: *style == ScalarStyle::Plain,
            },
            Node::Map { entries, .. } => Value::Map(
                entries
                    .iter()
                    .map(|e| (e.key.clone(), e.value.to_value()))
                    .collect(),
            ),
            Node::Seq { items, .. } => Value::Seq(items.iter().map(Node::to_value).collect()),
        }
    }
}

type Events<'a> = Vec<(Event<'a>, usize, usize)>;

pub fn parse(src: &str) -> Result<Node, String> {
    // saphyr's markers count characters, but we splice bytes.
    let mut bytes: Vec<usize> = src.char_indices().map(|(i, _)| i).collect();
    bytes.push(src.len());
    let at = |c: usize| bytes[c.min(bytes.len() - 1)];

    let mut events: Events = Vec::new();
    let mut documents = 0;
    for event in Parser::new_from_str(src) {
        let (event, span) = event.map_err(|e| e.to_string())?;
        match event {
            Event::Alias(_) => {
                return Err("YAML aliases (`*name`) aren't supported in request files".into());
            }
            Event::DocumentStart(_) => documents += 1,
            Event::StreamStart | Event::StreamEnd | Event::DocumentEnd | Event::Nothing => {}
            e => events.push((e, at(span.start.index()), at(span.end.index()))),
        }
    }
    if documents > 1 {
        return Err("request files must contain a single YAML document".into());
    }
    if events.is_empty() {
        return Ok(Node::Map {
            flow: false,
            entries: vec![],
        });
    }
    node(src, &events, &mut 0)
}

fn node(src: &str, events: &Events, i: &mut usize) -> Result<Node, String> {
    let (event, start, end) = &events[*i];
    *i += 1;
    let opens_with = |c: u8| src.as_bytes().get(*start) == Some(&c);
    match event {
        Event::Scalar(text, style, ..) => Ok(Node::Scalar {
            start: *start,
            end: *end,
            style: *style,
            text: text.to_string(),
        }),
        Event::MappingStart(..) => {
            let mut entries: Vec<Entry> = vec![];
            while !matches!(events[*i].0, Event::MappingEnd) {
                let (Event::Scalar(key, ..), key_start, key_end) = &events[*i] else {
                    return Err("mapping keys must be plain text".into());
                };
                let (key, key_start, key_end) = (key.to_string(), *key_start, *key_end);
                if entries.iter().any(|e| e.key == key) {
                    return Err(format!("`{key}` appears more than once"));
                }
                *i += 1;
                let value = node(src, events, i)?;
                entries.push(Entry {
                    key,
                    key_start,
                    key_end,
                    value,
                });
            }
            *i += 1;
            Ok(Node::Map {
                flow: opens_with(b'{'),
                entries,
            })
        }
        Event::SequenceStart(..) => {
            let mut items = vec![];
            while !matches!(events[*i].0, Event::SequenceEnd) {
                items.push(node(src, events, i)?);
            }
            *i += 1;
            Ok(Node::Seq {
                flow: opens_with(b'['),
                items,
            })
        }
        _ => Err("unexpected YAML structure".into()),
    }
}
