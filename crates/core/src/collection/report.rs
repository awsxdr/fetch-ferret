//! Reports of a finished run, for tools to read: JUnit XML, which CI systems show as test
//! results, and JSON.
//!
//! Neither has response bodies or headers unless asked for. They're written to places that
//! others can read, and responses can hold secrets.

use serde_json::{Value, json};

use super::{RunOutcome, StageResult, StageStatus, display_path};

/// Escapes text for XML, and drops the characters XML 1.0 can't hold at all.
fn xml(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\t' | '\n' | '\r' => out.push(c),
            c if (c as u32) < 0x20 || c == '\u{FFFE}' || c == '\u{FFFF}' => {}
            c if ('\u{7F}'..='\u{9F}').contains(&c) && c != '\u{85}' => {}
            c => out.push(c),
        }
    }
    out
}

fn seconds(ms: u64) -> String {
    format!("{:.3}", ms as f64 / 1000.0)
}

/// What a stage's own request contributes to the report, apart from its tests.
enum Own {
    Nothing,
    Passed,
    Failure(String),
    Error(String),
    Skipped(String),
}

fn own(result: &StageResult) -> Own {
    let message = |fallback: &str| result.message.clone().unwrap_or_else(|| fallback.into());
    let failed_tests = result.tests.iter().filter(|t| !t.passed).count();
    match result.status {
        StageStatus::Passed if result.tests.is_empty() => Own::Passed,
        StageStatus::Passed => Own::Nothing,
        StageStatus::Failed if failed_tests == 0 => Own::Failure(message("it failed")),
        StageStatus::Failed => Own::Nothing,
        StageStatus::Error => Own::Error(message("it couldn't be run")),
        StageStatus::Skipped => Own::Skipped(message("skipped")),
        StageStatus::NotRun => Own::Skipped("not run".into()),
    }
}

/// JUnit XML, with a test suite for each request that ran and a test case for each of its
/// tests. A request with no tests is a test case of its own.
pub fn junit(name: &str, outcome: &RunOutcome) -> String {
    let mut suites = String::new();
    let (mut tests, mut failures, mut errors, mut skipped) = (0, 0, 0, 0);
    for result in &outcome.results {
        let mut cases = String::new();
        let (mut t, mut f, mut e, mut s) = (0, 0, 0, 0);
        let suite = format!("{}. {}", result.index + 1, display_path(&result.path));
        for test in &result.tests {
            t += 1;
            cases.push_str(&format!(
                "      <testcase classname=\"{}\" name=\"{}\" time=\"0\"",
                xml(&suite),
                xml(&test.name)
            ));
            if test.passed {
                cases.push_str("/>\n");
            } else {
                f += 1;
                cases.push_str(&format!(
                    ">\n        <failure message=\"{}\"/>\n      </testcase>\n",
                    xml(&test.message)
                ));
            }
        }
        let request = match own(result) {
            Own::Nothing => None,
            Own::Passed => Some(String::new()),
            Own::Failure(m) => {
                f += 1;
                Some(format!(
                    "\n        <failure message=\"{}\"/>\n      ",
                    xml(&m)
                ))
            }
            Own::Error(m) => {
                e += 1;
                Some(format!(
                    "\n        <error message=\"{}\"/>\n      ",
                    xml(&m)
                ))
            }
            Own::Skipped(m) => {
                s += 1;
                Some(format!(
                    "\n        <skipped message=\"{}\"/>\n      ",
                    xml(&m)
                ))
            }
        };
        if let Some(inner) = request {
            t += 1;
            cases.push_str(&format!(
                "      <testcase classname=\"{}\" name=\"request\" time=\"{}\"",
                xml(&suite),
                seconds(result.duration_ms)
            ));
            if inner.is_empty() {
                cases.push_str("/>\n");
            } else {
                cases.push_str(&format!(">{inner}</testcase>\n"));
            }
        }
        let console: String = result
            .console
            .iter()
            .map(|l| format!("[{}] {}\n", l.level, l.text))
            .collect();
        suites.push_str(&format!(
            "    <testsuite name=\"{}\" tests=\"{t}\" failures=\"{f}\" errors=\"{e}\" skipped=\"{s}\" time=\"{}\">\n{cases}",
            xml(&suite),
            seconds(result.duration_ms)
        ));
        if !console.is_empty() {
            suites.push_str(&format!(
                "      <system-out>{}</system-out>\n",
                xml(&console)
            ));
        }
        suites.push_str("    </testsuite>\n");
        (tests, failures, errors, skipped) = (tests + t, failures + f, errors + e, skipped + s);
    }
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<testsuites name=\"{}\" tests=\"{tests}\" failures=\"{failures}\" errors=\"{errors}\" skipped=\"{skipped}\" time=\"{}\">\n{suites}</testsuites>\n",
        xml(name),
        seconds(outcome.summary.duration_ms)
    )
}

fn stage_json(result: &StageResult, responses: bool) -> Value {
    let mut stage = json!({
        "index": result.index,
        "request": display_path(&result.path),
        "status": result.status,
        "message": result.message,
        "durationMs": result.duration_ms,
        "httpStatus": result.response.as_ref().map(|r| r.status),
        "tests": result.tests.iter().map(|t| json!({
            "name": t.name,
            "passed": t.passed,
            "message": t.message,
        })).collect::<Vec<_>>(),
        "console": result.console.iter().map(|l| json!({
            "level": l.level,
            "text": l.text,
        })).collect::<Vec<_>>(),
    });
    if let (true, Some(r)) = (responses, &result.response) {
        stage["response"] = json!({
            "status": r.status,
            "statusText": r.status_text,
            "headers": r.headers.iter().map(|(n, v)| json!([n, v])).collect::<Vec<_>>(),
            "body": if r.binary { Value::Null } else { Value::String(r.body.clone()) },
            "truncated": r.truncated,
            "size": r.size,
        });
    }
    stage
}

/// The run as JSON. `responses` adds each response's headers and body.
pub fn json(name: &str, environment: Option<&str>, outcome: &RunOutcome, responses: bool) -> Value {
    json!({
        "collection": name,
        "environment": environment,
        "ok": outcome.summary.ok(),
        "summary": outcome.summary,
        "results": outcome.results.iter().map(|r| stage_json(r, responses)).collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        collection::RunSummary,
        script::{ConsoleLine, TestResult},
    };

    fn result(index: usize, path: &str, status: StageStatus) -> StageResult {
        StageResult {
            index,
            path: path.into(),
            status,
            response: None,
            message: None,
            tests: vec![],
            console: vec![],
            duration_ms: 1500,
        }
    }

    fn test(name: &str, passed: bool, message: &str) -> TestResult {
        TestResult {
            name: name.into(),
            passed,
            message: message.into(),
            script: "Tests".into(),
        }
    }

    fn outcome(results: Vec<StageResult>) -> RunOutcome {
        RunOutcome {
            results,
            summary: RunSummary {
                duration_ms: 4000,
                ..RunSummary::default()
            },
        }
    }

    #[test]
    fn xml_text_is_escaped_and_loses_what_xml_cant_hold() {
        assert_eq!(xml("a<b>&\"'"), "a&lt;b&gt;&amp;&quot;&apos;");
        assert_eq!(xml("a\u{1}b\u{8}c\td\ne"), "abc\td\ne");
        assert_eq!(xml("héllo ✓"), "héllo ✓");
    }

    #[test]
    fn a_request_with_no_tests_is_a_test_case_of_its_own() {
        let o = outcome(vec![result(0, "auth/login", StageStatus::Passed)]);
        let x = junit("Checkout", &o);
        assert!(x.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<testsuites name=\"Checkout\" tests=\"1\" failures=\"0\" errors=\"0\" skipped=\"0\" time=\"4.000\">"));
        assert!(x.contains("<testsuite name=\"1. auth/login\" tests=\"1\""));
        assert!(
            x.contains("<testcase classname=\"1. auth/login\" name=\"request\" time=\"1.500\"/>")
        );
    }

    #[test]
    fn each_test_is_a_test_case_and_a_failing_one_has_its_message() {
        let mut r = result(1, "orders/get", StageStatus::Failed);
        r.tests = vec![
            test("is ok", true, ""),
            test("has <id>", false, "expected 1 to be 2"),
        ];
        let x = junit("c", &outcome(vec![r]));
        assert!(x.contains("tests=\"2\" failures=\"1\""));
        assert!(x.contains("name=\"is ok\" time=\"0\"/>"));
        assert!(x.contains("name=\"has &lt;id&gt;\""));
        assert!(x.contains("<failure message=\"expected 1 to be 2\"/>"));
        assert!(
            !x.contains("name=\"request\""),
            "the tests say what failed, so the request isn't a test case too"
        );
    }

    #[test]
    fn an_error_status_with_no_failing_test_is_a_failure_of_the_request() {
        let mut r = result(0, "a", StageStatus::Failed);
        r.message = Some("the response was 404".into());
        let x = junit("c", &outcome(vec![r]));
        assert!(x.contains("failures=\"1\""));
        assert!(x.contains("<failure message=\"the response was 404\"/>"));
    }

    #[test]
    fn errors_skips_and_requests_not_run_are_counted_apart() {
        let mut e = result(0, "a", StageStatus::Error);
        e.message = Some("couldn't connect".into());
        e.tests = vec![test("before it threw", true, "")];
        let s = result(1, "b", StageStatus::Skipped);
        let n = result(2, "c", StageStatus::NotRun);
        let x = junit("c", &outcome(vec![e, s, n]));
        assert!(x.contains(
            "<testsuites name=\"c\" tests=\"4\" failures=\"0\" errors=\"1\" skipped=\"2\""
        ));
        assert!(x.contains("<error message=\"couldn&apos;t connect\"/>"));
        assert!(x.contains("<skipped message=\"not run\"/>"));
        assert!(x.contains("name=\"before it threw\""));
    }

    #[test]
    fn console_output_is_kept_with_its_request() {
        let mut r = result(0, "a", StageStatus::Passed);
        r.console = vec![ConsoleLine {
            level: "log".into(),
            text: "token is <set>".into(),
            script: "Post".into(),
        }];
        let x = junit("c", &outcome(vec![r]));
        assert!(x.contains("<system-out>[log] token is &lt;set&gt;\n</system-out>"));
    }

    #[test]
    fn json_has_no_responses_unless_asked() {
        let mut r = result(0, "a", StageStatus::Passed);
        r.response = Some(crate::http::HttpResponse {
            status: 200,
            status_text: "OK".into(),
            headers: vec![("set-cookie".into(), "s=1".into())],
            duration_ms: 5,
            size: 2,
            body: "hi".into(),
            truncated: false,
            binary: false,
        });
        let o = outcome(vec![r]);
        let plain = json("c", Some("staging"), &o, false);
        assert_eq!(plain["ok"], true);
        assert_eq!(plain["environment"], "staging");
        assert_eq!(plain["results"][0]["status"], "passed");
        assert_eq!(plain["results"][0]["httpStatus"], 200);
        assert!(plain["results"][0].get("response").is_none());
        assert!(!plain.to_string().contains("s=1"));
        let full = json("c", None, &o, true);
        assert_eq!(full["environment"], Value::Null);
        assert_eq!(full["results"][0]["response"]["body"], "hi");
    }
}
