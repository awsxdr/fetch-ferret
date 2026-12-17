//! How a request looks to a script, and how a script's changes are applied back.
//!
//! Scripts see plain data: `req.method`, `req.url`, `req.query` and `req.headers` as objects, and
//! `req.body` as text. Anything the script doesn't touch is left exactly as it was written, so a
//! script that only adds a header doesn't reorder or merge the rest.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::model::{Body, BodyType, HttpRequest, Param};

#[derive(Serialize, Deserialize)]
struct ScriptRequest {
    method: String,
    url: String,
    #[serde(default)]
    query: Map<String, Value>,
    #[serde(default)]
    headers: Map<String, Value>,
    #[serde(default)]
    body: Option<String>,
}

fn has_text_body(body: &Body) -> bool {
    matches!(body.kind, BodyType::Json | BodyType::Text | BodyType::Xml)
}

fn object(params: &[Param]) -> Map<String, Value> {
    let mut map = Map::new();
    for p in params.iter().filter(|p| !p.disabled) {
        map.insert(p.name.clone(), Value::String(p.value.clone()));
    }
    map
}

pub fn to_json(request: &HttpRequest) -> String {
    let script = ScriptRequest {
        method: request.method.clone(),
        url: request.url.clone(),
        query: object(&request.query),
        headers: object(&request.headers),
        body: request
            .body
            .as_ref()
            .filter(|b| has_text_body(b))
            .map(|b| b.content.clone()),
    };
    serde_json::to_string(&script).expect("plain data serialises")
}

fn text(what: &str, name: &str, value: &Value) -> Result<String, String> {
    match value {
        Value::String(s) => Ok(s.clone()),
        Value::Number(n) => Ok(n.to_string()),
        Value::Bool(b) => Ok(b.to_string()),
        _ => Err(format!("req.{what}[\"{name}\"] should be text")),
    }
}

fn apply_params(
    list: &mut Vec<Param>,
    new: &Map<String, Value>,
    what: &str,
    ignore_case: bool,
) -> Result<(), String> {
    let key = |name: &str| {
        if ignore_case {
            name.to_ascii_lowercase()
        } else {
            name.to_string()
        }
    };
    let mut wanted: HashMap<String, (String, String)> = HashMap::new();
    for (name, value) in new {
        wanted.insert(key(name), (name.clone(), text(what, name, value)?));
    }
    // What the list said before, so that entries the script didn't touch can stay as written.
    let was: HashMap<String, String> = list
        .iter()
        .filter(|p| !p.disabled)
        .map(|p| (key(&p.name), p.value.clone()))
        .collect();

    let mut seen = vec![];
    let mut updated = vec![];
    list.retain_mut(|p| {
        if p.disabled {
            return true;
        }
        let k = key(&p.name);
        let Some((_, value)) = wanted.get(&k) else {
            return false;
        };
        let first = !seen.contains(&k);
        seen.push(k.clone());
        if was.get(&k) == Some(value) {
            return true;
        }
        if first {
            p.value = value.clone();
            updated.push(k);
            return true;
        }
        // A duplicate of something the script changed: the script only knows about one.
        false
    });
    for (name, value) in new {
        if !seen.contains(&key(name)) {
            list.push(Param {
                name: name.clone(),
                value: text(what, name, value)?,
                ..Param::default()
            });
        }
    }
    Ok(())
}

pub fn apply(request: &mut HttpRequest, json: &str) -> Result<(), String> {
    let script: ScriptRequest = serde_json::from_str(json)
        .map_err(|_| "`req` was changed into something that isn't a request".to_string())?;
    let method = script.method.trim();
    if method.is_empty() {
        return Err("req.method can't be empty".into());
    }
    request.method = method.to_string();
    request.url = script.url;
    apply_params(&mut request.query, &script.query, "query", false)?;
    apply_params(&mut request.headers, &script.headers, "headers", true)?;

    match (&mut request.body, script.body) {
        (Some(body), Some(content)) if has_text_body(body) => body.content = content,
        (body @ Some(_), None) if body.as_ref().is_some_and(has_text_body) => *body = None,
        (None, Some(content)) => {
            request.body = Some(Body {
                kind: BodyType::Text,
                content,
                fields: vec![],
            });
        }
        // Forms and files aren't exposed to scripts, so there's nothing to apply.
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn param(name: &str, value: &str) -> Param {
        Param {
            name: name.into(),
            value: value.into(),
            ..Param::default()
        }
    }

    fn request() -> HttpRequest {
        HttpRequest {
            method: "POST".into(),
            url: "http://x/a".into(),
            query: vec![param("page", "1")],
            headers: vec![param("Accept", "text/plain"), param("X-Trace", "abc")],
            body: Some(Body {
                kind: BodyType::Json,
                content: "{}".into(),
                fields: vec![],
            }),
            ..HttpRequest::default()
        }
    }

    fn change(r: &mut HttpRequest, edit: impl FnOnce(&mut Value)) -> Result<(), String> {
        let mut json: Value = serde_json::from_str(&to_json(r)).unwrap();
        edit(&mut json);
        apply(r, &json.to_string())
    }

    #[test]
    fn a_script_sees_the_request_as_plain_data() {
        let json: Value = serde_json::from_str(&to_json(&request())).unwrap();
        assert_eq!(json["method"], "POST");
        assert_eq!(json["query"]["page"], "1");
        assert_eq!(json["headers"]["Accept"], "text/plain");
        assert_eq!(json["body"], "{}");
    }

    #[test]
    fn disabled_entries_are_hidden_from_scripts_and_survive_untouched() {
        let mut r = request();
        r.headers.push(Param {
            disabled: true,
            ..param("X-Off", "1")
        });
        let json: Value = serde_json::from_str(&to_json(&r)).unwrap();
        assert!(json["headers"].get("X-Off").is_none());
        change(&mut r, |j| j["headers"]["New"] = "1".into()).unwrap();
        assert!(r.headers.iter().any(|h| h.name == "X-Off" && h.disabled));
    }

    #[test]
    fn unchanged_data_comes_back_identical() {
        let mut r = request();
        r.headers.push(param("accept", "dup"));
        let before = r.clone();
        change(&mut r, |_| {}).unwrap();
        assert_eq!(r, before);
    }

    #[test]
    fn values_can_be_changed_added_and_removed() {
        let mut r = request();
        change(&mut r, |j| {
            j["url"] = "http://y/b".into();
            j["method"] = "PUT".into();
            j["headers"]["Accept"] = "application/json".into();
            j["headers"].as_object_mut().unwrap().remove("X-Trace");
            j["headers"]["X-New"] = 5.into();
            j["query"]["size"] = "10".into();
            j["body"] = r#"{"a":1}"#.into();
        })
        .unwrap();
        assert_eq!(r.method, "PUT");
        assert_eq!(r.url, "http://y/b");
        let headers: Vec<_> = r.headers.iter().map(|h| (&*h.name, &*h.value)).collect();
        assert_eq!(headers, [("Accept", "application/json"), ("X-New", "5")]);
        assert_eq!(r.query.len(), 2);
        assert_eq!(r.body.unwrap().content, r#"{"a":1}"#);
    }

    #[test]
    fn header_names_are_matched_ignoring_case_but_query_names_are_not() {
        let mut r = request();
        change(&mut r, |j| {
            let h = j["headers"].as_object_mut().unwrap();
            h.remove("Accept");
            h.insert("ACCEPT".into(), "x".into());
            let q = j["query"].as_object_mut().unwrap();
            q.insert("PAGE".into(), "2".into());
        })
        .unwrap();
        assert_eq!(r.headers[0].name, "Accept");
        assert_eq!(r.headers[0].value, "x");
        assert_eq!(r.query.len(), 2);
    }

    #[test]
    fn deleting_the_body_removes_it_and_a_new_one_is_text() {
        let mut r = request();
        change(&mut r, |j| {
            j.as_object_mut().unwrap().remove("body");
        })
        .unwrap();
        assert_eq!(r.body, None);
        change(&mut r, |j| j["body"] = "hello".into()).unwrap();
        let body = r.body.unwrap();
        assert_eq!(
            (body.kind, body.content.as_str()),
            (BodyType::Text, "hello")
        );
    }

    #[test]
    fn form_bodies_are_left_alone() {
        let mut r = request();
        r.body = Some(Body {
            kind: BodyType::Form,
            content: String::new(),
            fields: vec![param("a", "1")],
        });
        change(&mut r, |j| {
            j.as_object_mut().unwrap().remove("body");
        })
        .unwrap();
        assert_eq!(r.body.unwrap().fields.len(), 1);
    }

    #[test]
    fn nonsense_is_refused_with_a_reason() {
        let mut r = request();
        assert!(apply(&mut r, "42").unwrap_err().contains("isn't a request"));
        let e = change(&mut r, |j| j["headers"]["X"] = serde_json::json!({"a": 1})).unwrap_err();
        assert!(e.contains("req.headers[\"X\"]"), "{e}");
        let e = change(&mut r, |j| j["method"] = "".into()).unwrap_err();
        assert!(e.contains("method"), "{e}");
    }
}
