//! Each test names the Go test in `internal/model/model_test.go` it matches. Those Go
//! tests pin down what Go does today, quirks included, so a surprising expectation is a
//! quirk to copy. The tests marked "extra" cover behavior the Go tests don't check, with
//! values measured by running Go 1.27.2 on a copy of `internal/model/model.go`.

use super::*;
use std::time::{SystemTime, UNIX_EPOCH};

fn text(s: &str) -> Value {
    Value::String(s.to_owned())
}

fn num(n: f64) -> Value {
    Value::Number(n)
}

fn list(items: Vec<Value>) -> Value {
    Value::Array(items)
}

fn map(entries: Vec<(&str, Value)>) -> Map {
    entries
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value))
        .collect()
}

fn object(entries: Vec<(&str, Value)>) -> Value {
    Value::Object(map(entries))
}

/// Writes the JSON escape `\uXXXX` as `~XXXX` in a test's expected text, so the source
/// stays plain ASCII.
fn go_escapes(shown: &str) -> String {
    shown.replace('~', "\\u")
}

fn unix_seconds() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

/// Go: `TestParseEventTypeKeepsOnlyKnownTypes`.
#[test]
fn parse_event_type_keeps_only_known_types() {
    let known = [
        (EventType::AgentClaim, "AGENT_CLAIM"),
        (EventType::AgentHeartbeat, "AGENT_HEARTBEAT"),
        (EventType::TaskProgress, "TASK_PROGRESS"),
        (EventType::HandoffRequest, "HANDOFF_REQUEST"),
        (EventType::ReviewRequest, "REVIEW_REQUEST"),
        (EventType::ReviewVerdict, "REVIEW_VERDICT"),
        (EventType::VerificationStarted, "VERIFICATION_STARTED"),
        (EventType::VerificationResult, "VERIFICATION_RESULT"),
        (EventType::GitCommitted, "GIT_COMMITTED"),
        (EventType::GitSynced, "GIT_SYNCED"),
        (EventType::GitSyncFailed, "GIT_SYNC_FAILED"),
        (EventType::CiUpdate, "CI_UPDATE"),
        (EventType::EmergencyStop, "EMERGENCY_STOP"),
        (EventType::ResumeWork, "RESUME_WORK"),
        (EventType::CustomEvent, "CUSTOM_EVENT"),
    ];
    for (kind, name) in known {
        // The on-disk text is checked here too: Go's test only round-trips it.
        assert_eq!(kind.as_str(), name);
        assert_eq!(EventType::parse(name), kind, "{name} became another type");
    }
    // `ALL` lists every type once (Go: `len(knownEventTypes) != len(known)`).
    assert_eq!(EventType::ALL.len(), known.len());
    for (kind, _) in known {
        assert_eq!(EventType::ALL.iter().filter(|t| **t == kind).count(), 1);
    }
    // Exact match only: case, spaces and new names all become CUSTOM_EVENT.
    for name in [
        "",
        "agent_claim",
        "AGENT_CLAIM ",
        " AGENT_CLAIM",
        "SOMETHING_NEW",
        "3",
    ] {
        assert_eq!(EventType::parse(name), EventType::CustomEvent, "{name:?}");
    }
}

/// Go: `TestStateValuesAreTheOnDiskStrings`.
#[test]
fn state_values_are_the_on_disk_strings() {
    let want = [
        (State::IdleClean, "IDLE_CLEAN"),
        (State::WriterActive, "WRITER_ACTIVE"),
        (State::ReadyNeedsVerify, "READY_NEEDS_VERIFY"),
        (State::Verifying, "VERIFYING"),
        (State::ReadyVerified, "READY_VERIFIED"),
        (State::Syncing, "SYNCING"),
        (State::CiMonitoring, "CI_MONITORING"),
        (State::PausedCheckpoint, "PAUSED_CHECKPOINT"),
        (State::Error, "ERROR"),
    ];
    for (state, name) in want {
        assert_eq!(state.as_str(), name);
        assert_eq!(state.to_string(), name);
    }
    assert_eq!(State::ALL.len(), want.len());
}

fn is_lower_hex(s: &str) -> bool {
    s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Go: `TestEventIDsAndRandomHex`.
#[test]
fn event_ids_and_random_hex() {
    let mut seen = std::collections::HashSet::new();
    for _ in 0..1000 {
        let id = new_event_id();
        let digits = id.strip_prefix("evt_").unwrap_or("");
        assert!(
            digits.len() == 12 && is_lower_hex(digits),
            "event id {id:?}"
        );
        assert!(seen.insert(id.clone()), "event id {id:?} repeated");
    }
    for n in [0, 1, 3, 16] {
        let got = random_hex(n);
        assert!(
            got.len() == 2 * n && is_lower_hex(&got),
            "random_hex({n}) = {got:?}"
        );
    }
    // Extra: the 16-byte ids that name sessions don't repeat either.
    let ids: std::collections::HashSet<String> = (0..1000).map(|_| random_hex(16)).collect();
    assert_eq!(ids.len(), 1000);
}

/// Go: `TestNowIsUnixSecondsWithAFraction`.
#[test]
fn now_is_unix_seconds_with_a_fraction() {
    let before = unix_seconds().floor();
    let current = now();
    let after = unix_seconds().floor() + 1.0;
    assert!(
        current >= before && current <= after,
        "now() = {current}, want between {before} and {after}"
    );
    // Whole seconds would also fall in that range. A fraction shows up within a few
    // tries unless the clock ticks only once a second.
    for _ in 0..100 {
        let current = now();
        if current != current.trunc() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    panic!("now() returned whole seconds every time");
}

/// What a `parse_event` case should produce. A `timestamp` of `None` means "now".
struct WantEvent {
    event_id: &'static str,
    event_type: EventType,
    source_agent: &'static str,
    payload: Vec<(&'static str, Value)>,
    timestamp: Option<f64>,
}

fn want(
    event_id: &'static str,
    event_type: EventType,
    source_agent: &'static str,
    payload: Vec<(&'static str, Value)>,
    timestamp: Option<f64>,
) -> Option<WantEvent> {
    Some(WantEvent {
        event_id,
        event_type,
        source_agent,
        payload,
        timestamp,
    })
}

/// Go: `TestParseEventDefaultsAndErrors`, all 17 cases (`None` means an error).
#[test]
fn parse_event_defaults_and_errors() {
    use EventType::{AgentClaim, CustomEvent};
    let cases: Vec<(&str, &str, Option<WantEvent>)> = vec![
        (
            "complete",
            r#"{"event_id": "e1", "event_type": "AGENT_CLAIM", "source_agent": "codex", "payload": {"a": 1}, "timestamp": 5.5}"#,
            want("e1", AgentClaim, "codex", vec![("a", num(1.0))], Some(5.5)),
        ),
        (
            "missing fields",
            "{}",
            want("", CustomEvent, "unknown", vec![], None),
        ),
        (
            "unknown type, extra keys",
            r#"{"event_type": "FROM_THE_FUTURE", "extra": true, "timestamp": 1}"#,
            want("", CustomEvent, "unknown", vec![], Some(1.0)),
        ),
        (
            "values that are not strings",
            r#"{"event_id": null, "event_type": 3, "source_agent": 12.5, "timestamp": true}"#,
            want("None", CustomEvent, "12.5", vec![], Some(1.0)),
        ),
        (
            "timestamp as text",
            r#"{"timestamp": "1000000000.5"}"#,
            want("", CustomEvent, "unknown", vec![], Some(1_000_000_000.5)),
        ),
        (
            "timestamp false",
            r#"{"timestamp": false}"#,
            want("", CustomEvent, "unknown", vec![], Some(0.0)),
        ),
        (
            "empty payload",
            r#"{"payload": {}}"#,
            want("", CustomEvent, "unknown", vec![], None),
        ),
        ("payload null", r#"{"payload": null}"#, None),
        ("payload is a list", r#"{"payload": [1]}"#, None),
        ("payload is text", r#"{"payload": "x"}"#, None),
        ("timestamp null", r#"{"timestamp": null}"#, None),
        ("timestamp is bad text", r#"{"timestamp": "soon"}"#, None),
        ("timestamp is an object", r#"{"timestamp": {}}"#, None),
        ("not an object", "[1]", None),
        ("null", "null", None),
        ("not JSON", "not json", None),
        ("cut off", r#"{"event_id": "e"#, None),
    ];
    assert_eq!(cases.len(), 17);
    for (name, line, expected) in cases {
        let before = now();
        let got = parse_event(line.as_bytes());
        let after = now();
        let Some(expected) = expected else {
            assert!(got.is_err(), "{name}: parsed {got:?}");
            continue;
        };
        let got = got.unwrap_or_else(|err| panic!("{name}: {err}"));
        match expected.timestamp {
            Some(ts) => assert_eq!(got.timestamp, ts, "{name}"),
            None => assert!(
                got.timestamp >= before && got.timestamp <= after,
                "{name}: timestamp {} is not now",
                got.timestamp
            ),
        }
        assert_eq!(got.event_id, expected.event_id, "{name}");
        assert_eq!(got.event_type, expected.event_type, "{name}");
        assert_eq!(got.source_agent, expected.source_agent, "{name}");
        assert_eq!(got.payload, map(expected.payload), "{name}");
    }
}

/// Extra: Go measured the error text of each way a line can fail. Where Go's text comes
/// from its JSON package, the Rust text is `invalid JSON at byte N` (see PORTING.md);
/// everything else is Go's text.
#[test]
fn parse_event_error_text_matches_go() {
    const KIND: &str = "json: cannot unmarshal";
    const MAP: &str = "into Go value of type map[string]interface {}";
    let go_text = [
        ("[1]", format!("{KIND} array {MAP}")),
        ("[1e999]", format!("{KIND} array {MAP}")),
        ("null", "event is not a JSON object".to_owned()),
        (" null ", "event is not a JSON object".to_owned()),
        (r#""x""#, format!("{KIND} string {MAP}")),
        ("3", format!("{KIND} number {MAP}")),
        ("-1", format!("{KIND} number {MAP}")),
        ("true", format!("{KIND} bool {MAP}")),
        ("false", format!("{KIND} bool {MAP}")),
        (r#"{"payload": 1}"#, "payload is not an object".to_owned()),
        (
            r#"{"payload": null}"#,
            "payload is not an object".to_owned(),
        ),
        (r#"{"timestamp": null}"#, "not a number: <nil>".to_owned()),
        (r#"{"timestamp":[1,"a"]}"#, "not a number: [1 a]".to_owned()),
        (
            r#"{"payload": {}, "timestamp": {"a": 1}}"#,
            "not a number: map[a:1]".to_owned(),
        ),
        (
            r#"{"timestamp": "soon"}"#,
            r#"strconv.ParseFloat: parsing "soon": invalid syntax"#.to_owned(),
        ),
    ];
    for (line, want) in go_text {
        match parse_event(line.as_bytes()) {
            Err(err) => assert_eq!(err.to_string(), want, "{line}"),
            Ok(event) => panic!("{line}: parsed {event:?}"),
        }
    }
    // Go's own JSON errors: the text differs, the failure doesn't.
    for line in [
        "not json",
        "",
        r#"{"a":}"#,
        r#"{"a":1e999}"#,
        r#"{"timestamp": 1e999}"#,
        r#"{"event_type":"AGENT_CLAIM"} x"#,
    ] {
        match parse_event(line.as_bytes()) {
            Err(err) => assert!(
                err.to_string().starts_with("invalid JSON at byte "),
                "{line}: {err}"
            ),
            Ok(event) => panic!("{line}: parsed {event:?}"),
        }
    }
}

/// Go: `TestHandoffFromDictDefaults`.
#[test]
fn handoff_from_dict_defaults() {
    let h = handoff_from_dict(Map::new());
    assert!(
        h.task_id.is_empty()
            && h.agent_id.is_empty()
            && h.status == "unknown"
            && h.summary.is_empty()
            && h.changed_files.is_none()
            && h.test_results.is_empty(),
        "defaults {h:?}"
    );
    let current = now();
    assert!(
        h.timestamp <= current && h.timestamp >= current - 5.0,
        "timestamp {} is not now",
        h.timestamp
    );

    let h = handoff_from_dict(map(vec![
        ("task_id", text("T-1")),
        ("agent_id", text("codex")),
        ("status", text("complete")),
        ("summary", text("done")),
        ("changed_files", list(vec![text("a.go"), num(3.0)])),
        ("test_results", object(vec![("ok", Value::Bool(true))])),
        ("timestamp", text("12.5")),
    ]));
    assert_eq!(h.task_id, "T-1");
    assert_eq!(h.agent_id, "codex");
    assert_eq!(h.status, "complete");
    assert_eq!(h.summary, "done");
    assert_eq!(h.changed_files.as_ref().map(Vec::len), Some(2));
    assert_eq!(h.test_results.get("ok"), Some(&Value::Bool(true)));
    assert_eq!(h.timestamp, 12.5);

    // Values of the wrong type: text fields are shown as text, the rest is left out.
    let h = handoff_from_dict(map(vec![
        ("status", Value::Null),
        ("task_id", num(7.0)),
        ("changed_files", text("a.go")),
        ("test_results", list(vec![num(1.0)])),
        ("timestamp", text("soon")),
    ]));
    assert_eq!(h.status, "None");
    assert_eq!(h.task_id, "7");
    assert!(h.changed_files.is_none());
    assert!(h.test_results.is_empty());
    let current = now();
    assert!(
        h.timestamp <= current && h.timestamp >= current - 5.0,
        "a bad timestamp should mean now, got {}",
        h.timestamp
    );
}

/// Go: `TestPyStrFormatsLikePython`.
#[test]
fn py_str_formats_like_python() {
    let data = map(vec![
        ("nil", Value::Null),
        ("text", text("a b")),
        ("empty", text("")),
        ("true", Value::Bool(true)),
        ("false", Value::Bool(false)),
        ("int", num(7.0)),
        ("negative", num(-7.0)),
        ("zero", num(0.0)),
        ("negative zero", num(-0.0)),
        ("fraction", num(1.5)),
        ("small", num(1e-7)),
        ("large int", num(1e15)),
        ("at the limit", num(1e16)),
        ("huge", num(1e21)),
        ("list", list(vec![num(1.0), text("a")])),
        ("object", object(vec![("b", num(1.0)), ("a", text("<&>"))])),
    ]);
    // A float with no fractional part, below 1e16, is shown as an integer, and -0.0 as
    // "0": Go can't tell a JSON integer from a float. Python would print "7.0" and
    // "-0.0". Copy Go. Lists and objects are Go's compact JSON with HTML characters
    // escaped; Python would print a dict.
    let want = [
        ("nil", "None"),
        ("text", "a b"),
        ("empty", ""),
        ("true", "True"),
        ("false", "False"),
        ("int", "7"),
        ("negative", "-7"),
        ("zero", "0"),
        ("negative zero", "0"),
        ("fraction", "1.5"),
        ("small", "1e-07"),
        ("large int", "1000000000000000"),
        ("at the limit", "1e+16"),
        ("huge", "1e+21"),
        ("list", r#"[1,"a"]"#),
    ];
    for (key, want) in want {
        assert_eq!(py_str(&data, key, "DEFAULT"), want, "{key}");
    }
    let object_want = go_escapes(r#"{"a":"~003c~0026~003e","b":1}"#);
    assert_eq!(py_str(&data, "object", "DEFAULT"), object_want);
    assert_eq!(py_str(&data, "missing", "DEFAULT"), "DEFAULT");
    // Go's `nil` map is an empty map here.
    assert_eq!(py_str(&Map::new(), "missing", "x"), "x");
}

/// Extra: numbers that aren't whole, printed by Go 1.27.2 (`strconv` `%g` with the
/// shortest digits, an exponent below 1e-4 or from 1e6 up, at least two exponent
/// digits), plus the non-finite values.
#[test]
fn py_str_numbers_match_go() {
    let cases = [
        (1_234_567.5, "1.2345675e+06"),
        (100_000.5, "100000.5"),
        (999_999.5, "999999.5"),
        (999_999.999_9, "999999.9999"),
        (0.0001, "0.0001"),
        (0.00001, "1e-05"),
        (0.000_123_45, "0.00012345"),
        (123_456.7, "123456.7"),
        (1_000_000_000_000_000.5, "1.0000000000000005e+15"),
        (5e-324, "5e-324"),
        (1.797_693_134_862_315_7e308, "1.7976931348623157e+308"),
        (-1.5e-5, "-1.5e-05"),
        (-1_234_567.5, "-1.2345675e+06"),
        (12_345_678_901_234_567_890.0, "1.2345678901234567e+19"),
        (1e16 + 2.0, "1.0000000000000002e+16"),
        (1e22, "1e+22"),
        (0.1, "0.1"),
        (0.300_000_000_000_000_04, "0.30000000000000004"),
        (-0.5, "-0.5"),
        (123_456_789.123, "1.23456789123e+08"),
        (f64::NAN, "NaN"),
        (f64::INFINITY, "+Inf"),
        (f64::NEG_INFINITY, "-Inf"),
        (9_999_999_999_999_998.0, "9999999999999998"),
        (1e16, "1e+16"),
        (99_999_999_999_999_990.0, "9.999999999999998e+16"),
        (0.000_123, "0.000123"),
        (1.5e-5, "1.5e-05"),
        (2.5e-7, "2.5e-07"),
    ];
    for (n, want) in cases {
        assert_eq!(py_str(&map(vec![("k", num(n))]), "k", "D"), want, "{n:e}");
    }
}

/// Extra: lists and objects as Go's `json.Marshal` writes them (compact, keys sorted,
/// `<`, `>` and `&` escaped, U+2028 and U+2029 escaped); a value Marshal refuses (NaN or
/// an infinity) gives the empty text because Go ignores the error.
#[test]
fn py_str_json_matches_go() {
    let first = list(vec![
        text("<tag>&"),
        text("a\u{2028}b\u{2029}"),
        text("q\"\\/\n\t\u{1}\u{7f}"),
        text("héllo ✓ 😀"),
        num(1_234_567.5),
        num(1e21),
        num(1e-7),
        num(1.0),
        num(0.0),
        Value::Null,
        Value::Bool(true),
        object(vec![]),
        list(vec![]),
    ]);
    let first_want = go_escapes(r#"["~003ctag~003e~0026","a~2028b~2029","q\"\\/\n\t~0001<DEL>","héllo ✓ 😀",1234567.5,1e+21,1e-7,1,0,null,true,{},[]]"#)
        .replace("<DEL>", "\u{7f}");
    let second = object(vec![
        ("z", num(1.0)),
        ("a", list(vec![object(vec![("b", Value::Null)])])),
        ("<", text("&")),
        ("é", num(2.5)),
    ]);
    let second_want = go_escapes(r#"{"~003c":"~0026","a":[{"b":null}],"z":1,"é":2.5}"#);
    let cases = [
        (first, first_want.as_str()),
        (second, second_want.as_str()),
        (list(vec![num(f64::NAN)]), ""),
        (list(vec![num(f64::INFINITY)]), ""),
        (object(vec![("x", num(f64::NEG_INFINITY))]), ""),
        (list(vec![]), "[]"),
        (object(vec![]), "{}"),
    ];
    for (value, want) in cases {
        assert_eq!(py_str(&map(vec![("k", value)]), "k", "D"), want);
    }
}

/// `depth` arrays inside each other.
fn nested_arrays(depth: usize) -> String {
    format!("{}{}", "[".repeat(depth), "]".repeat(depth))
}

/// Extra: values nested as deep as Go's decoder allows (10000 levels, the object around
/// them counting as one) are formatted, moved and dropped without running out of stack:
/// in an error message, in `py_str`, as an event's payload and in a handoff.
#[test]
fn deeply_nested_values_do_not_overflow_the_stack() {
    const DEPTH: usize = 10_000;
    // As a timestamp: the error message shows the whole value.
    let nested = nested_arrays(DEPTH - 1);
    let line = format!(r#"{{"timestamp": {nested}}}"#);
    match parse_event(line.as_bytes()) {
        Err(err) => assert!(err.to_string() == format!("not a number: {nested}")),
        Ok(event) => panic!("parsed {event:?}"),
    }
    // One level more is more than Go accepts.
    let too_deep = format!(r#"{{"timestamp": {}}}"#, nested_arrays(DEPTH));
    assert!(parse_event(too_deep.as_bytes()).is_err());
    // As text.
    let value = crate::gojson::decode(nested_arrays(DEPTH).as_bytes()).unwrap_or(Value::Null);
    assert!(py_str(&map(vec![("k", value)]), "k", "D") == nested_arrays(DEPTH));
    // As a payload and in a handoff, which keep it.
    let line = format!(r#"{{"payload": {{"deep": {}}}}}"#, nested_arrays(DEPTH - 2));
    let event = parse_event(line.as_bytes()).unwrap_or_else(|err| panic!("{err}"));
    assert!(event.payload.contains_key("deep"));
    let data = map(vec![
        (
            "changed_files",
            crate::gojson::decode(nested_arrays(DEPTH).as_bytes()).unwrap_or(Value::Null),
        ),
        (
            "test_results",
            object(vec![(
                "deep",
                crate::gojson::decode(nested_arrays(DEPTH - 2).as_bytes()).unwrap_or(Value::Null),
            )]),
        ),
    ]);
    let handoff = handoff_from_dict(data);
    assert_eq!(handoff.changed_files.as_ref().map(Vec::len), Some(1));
    assert!(handoff.test_results.contains_key("deep"));
}

/// Go: `TestPyFloatAndLockExpiry`.
#[test]
fn py_float_and_lock_expiry() {
    let good = [
        (num(2.5), 2.5),
        (text("2.5"), 2.5),
        (text("1e3"), 1000.0),
        (text("-1"), -1.0),
        (Value::Bool(true), 1.0),
        (Value::Bool(false), 0.0),
    ];
    for (value, want) in good {
        assert_eq!(py_float(&value).ok(), Some(want), "{value:?}");
    }
    // Python's float() accepts surrounding spaces; Go does not. Copy Go.
    for value in [
        Value::Null,
        text(""),
        text(" 1"),
        text("soon"),
        list(vec![]),
        object(vec![]),
    ] {
        assert!(py_float(&value).is_err(), "{value:?} succeeded");
    }
    assert_eq!(py_float(&text("inf")).ok(), Some(f64::INFINITY));

    let cases = [
        (Map::new(), 0.0),
        (map(vec![("expires_at", num(12.5))]), 12.5),
        (map(vec![("expires_at", text("12.5"))]), 12.5),
        (map(vec![("expires_at", Value::Null)]), 0.0),
        (map(vec![("expires_at", text("soon"))]), 0.0),
        (map(vec![("expires_at", Value::Bool(true))]), 1.0),
    ];
    for (lock, want) in cases {
        assert_eq!(lock_expires_at(&lock), want, "{lock:?}");
    }
}

/// Extra: the text of each way `py_float` fails, as Go 1.27.2 prints it (`%v` of a list or
/// object shows its members separated by spaces, an object as `map[key:value ...]` with
/// sorted keys, `nil` as `<nil>`, and numbers in `%g` form).
#[test]
fn py_float_error_text_matches_go() {
    let cases = [
        (Value::Null, "not a number: <nil>".to_owned()),
        (
            list(vec![
                num(1.0),
                text("a"),
                Value::Null,
                Value::Bool(true),
                num(1_234_567.5),
                num(1e21),
                num(1e-7),
                list(vec![]),
                object(vec![]),
            ]),
            "not a number: [1 a <nil> true 1.2345675e+06 1e+21 1e-07 [] map[]]".to_owned(),
        ),
        (
            object(vec![
                ("b", num(1.5)),
                ("a", list(vec![])),
                ("c", Value::Null),
                ("d", text("txt")),
                ("e", object(vec![("z", num(0.0))])),
            ]),
            "not a number: map[a:[] b:1.5 c:<nil> d:txt e:map[z:0]]".to_owned(),
        ),
        (
            text("soon"),
            r#"strconv.ParseFloat: parsing "soon": invalid syntax"#.to_owned(),
        ),
        (
            text("1e999"),
            r#"strconv.ParseFloat: parsing "1e999": value out of range"#.to_owned(),
        ),
        (
            text("x\ny"),
            r#"strconv.ParseFloat: parsing "x\ny": invalid syntax"#.to_owned(),
        ),
        (
            text("é"),
            r#"strconv.ParseFloat: parsing "é": invalid syntax"#.to_owned(),
        ),
        (
            text(""),
            r#"strconv.ParseFloat: parsing "": invalid syntax"#.to_owned(),
        ),
        (
            text(" 1"),
            r#"strconv.ParseFloat: parsing " 1": invalid syntax"#.to_owned(),
        ),
        (
            list(vec![num(f64::INFINITY)]),
            "not a number: [+Inf]".to_owned(),
        ),
    ];
    for (value, want) in cases {
        match py_float(&value) {
            Err(err) => assert_eq!(err.to_string(), want, "{value:?}"),
            Ok(n) => panic!("{value:?} parsed as {n}"),
        }
    }
}

/// What Go's `strconv.ParseFloat` returned for a text.
#[derive(Debug)]
enum Parsed {
    /// A number, as the bits of the `f64` (`NaN` compares as any NaN).
    Exact(u64),
    /// "value out of range" (Go returns an infinity with it).
    Range,
    /// "invalid syntax".
    Syntax,
}

/// Extra: `parse_go_float` against 139 texts printed by Go 1.27.2's
/// `strconv.ParseFloat(s, 64)`: digit separators, hexadecimal floats, `inf` and `nan`
/// spellings, overflow and underflow, rounding at the edges of the range.
#[test]
fn parse_go_float_matches_go() {
    let table: &[(&str, Parsed)] = &[
        ("1_0", Parsed::Exact(0x4024000000000000)),
        ("1_000.5", Parsed::Exact(0x408f440000000000)),
        ("_1", Parsed::Syntax),
        ("1_", Parsed::Syntax),
        ("1__0", Parsed::Syntax),
        ("0x1p-2", Parsed::Exact(0x3fd0000000000000)),
        ("0x1_0p0", Parsed::Exact(0x4030000000000000)),
        ("0x_1p0", Parsed::Exact(0x3ff0000000000000)),
        ("0x1.8p1", Parsed::Exact(0x4008000000000000)),
        ("0x1", Parsed::Syntax),
        ("0x.8p0", Parsed::Exact(0x3fe0000000000000)),
        ("0X1P3", Parsed::Exact(0x4020000000000000)),
        ("0x1p", Parsed::Syntax),
        ("0x1p+", Parsed::Syntax),
        ("0x", Parsed::Syntax),
        ("1e", Parsed::Syntax),
        ("1e+", Parsed::Syntax),
        ("1e5", Parsed::Exact(0x40f86a0000000000)),
        ("1E5", Parsed::Exact(0x40f86a0000000000)),
        (".5", Parsed::Exact(0x3fe0000000000000)),
        ("5.", Parsed::Exact(0x4014000000000000)),
        (".", Parsed::Syntax),
        ("+.5e-3", Parsed::Exact(0x3f40624dd2f1a9fc)),
        ("e5", Parsed::Syntax),
        ("inf", Parsed::Exact(0x7ff0000000000000)),
        ("+Inf", Parsed::Exact(0x7ff0000000000000)),
        ("-inf", Parsed::Exact(0xfff0000000000000)),
        ("infinity", Parsed::Exact(0x7ff0000000000000)),
        ("INFINITY", Parsed::Exact(0x7ff0000000000000)),
        ("infinit", Parsed::Syntax),
        ("infinityx", Parsed::Syntax),
        ("nan", Parsed::Exact(0x7ff8000000000001)),
        ("NaN", Parsed::Exact(0x7ff8000000000001)),
        ("+nan", Parsed::Syntax),
        ("-nan", Parsed::Syntax),
        ("nanx", Parsed::Syntax),
        ("1e999", Parsed::Range),
        ("-1e999", Parsed::Range),
        ("1e-999", Parsed::Exact(0x0000000000000000)),
        ("4.9e-324", Parsed::Exact(0x0000000000000001)),
        ("2e-324", Parsed::Exact(0x0000000000000000)),
        ("2.5e-324", Parsed::Exact(0x0000000000000001)),
        ("2.4703282292062328e-324", Parsed::Exact(0x0000000000000001)),
        ("1.7976931348623157e308", Parsed::Exact(0x7fefffffffffffff)),
        ("1.7976931348623159e308", Parsed::Range),
        ("0x1p1024", Parsed::Range),
        ("0x1p-1074", Parsed::Exact(0x0000000000000001)),
        ("0x1p-1075", Parsed::Exact(0x0000000000000000)),
        ("0x1.8p-1074", Parsed::Exact(0x0000000000000002)),
        ("0x1.fffffffffffffp1023", Parsed::Exact(0x7fefffffffffffff)),
        ("0x1.fffffffffffff8p1023", Parsed::Range),
        ("0x1.00000000000008p0", Parsed::Exact(0x3ff0000000000000)),
        ("0x1.00000000000018p0", Parsed::Exact(0x3ff0000000000002)),
        ("0x1.000000000000081p0", Parsed::Exact(0x3ff0000000000001)),
        ("0x123456789abcdef12p-4", Parsed::Exact(0x43b23456789abcdf)),
        ("0x1.p0", Parsed::Exact(0x3ff0000000000000)),
        ("0x.p0", Parsed::Syntax),
        ("1.5_5", Parsed::Exact(0x3ff8cccccccccccd)),
        ("1._5", Parsed::Syntax),
        ("1_.5", Parsed::Syntax),
        ("0_1", Parsed::Exact(0x3ff0000000000000)),
        ("0b1", Parsed::Syntax),
        ("0o7", Parsed::Syntax),
        ("01", Parsed::Exact(0x3ff0000000000000)),
        ("1e1_0", Parsed::Exact(0x4202a05f20000000)),
        ("1e_10", Parsed::Syntax),
        ("0x1p1_0", Parsed::Exact(0x4090000000000000)),
        ("0x1_p0", Parsed::Syntax),
        ("   ", Parsed::Syntax),
        ("", Parsed::Syntax),
        ("\t1", Parsed::Syntax),
        ("1 ", Parsed::Syntax),
        ("٣", Parsed::Syntax),
        ("1e0x", Parsed::Syntax),
        ("00x1p0", Parsed::Syntax),
        ("0x0p0", Parsed::Exact(0x0000000000000000)),
        ("-0x0p0", Parsed::Exact(0x8000000000000000)),
        ("-0", Parsed::Exact(0x8000000000000000)),
        ("+0", Parsed::Exact(0x0000000000000000)),
        ("+", Parsed::Syntax),
        ("-", Parsed::Syntax),
        ("1e+5", Parsed::Exact(0x40f86a0000000000)),
        ("1e-5", Parsed::Exact(0x3ee4f8b588e368f1)),
        ("0x1P-2", Parsed::Exact(0x3fd0000000000000)),
        ("0x1p-2f", Parsed::Syntax),
        ("1f", Parsed::Syntax),
        ("1d", Parsed::Syntax),
        ("0xep0", Parsed::Exact(0x402c000000000000)),
        ("0x1e", Parsed::Syntax),
        ("0x1.e", Parsed::Syntax),
        ("0xAp0", Parsed::Exact(0x4024000000000000)),
        ("0x1p5000", Parsed::Range),
        ("0x1p-5000", Parsed::Exact(0x0000000000000000)),
        (
            "0x0.0000000000000000000000000001p0",
            Parsed::Exact(0x38f0000000000000),
        ),
        ("1e400000000000000000000", Parsed::Range),
        (
            "1e-400000000000000000000",
            Parsed::Exact(0x0000000000000000),
        ),
        ("0e99999999999999999999", Parsed::Exact(0x0000000000000000)),
        (
            "0x0p99999999999999999999",
            Parsed::Exact(0x0000000000000000),
        ),
        ("0x1p99999999999999999999", Parsed::Range),
        (
            "0x1p-99999999999999999999",
            Parsed::Exact(0x0000000000000000),
        ),
        ("0x1.fffffffffffffp-1022", Parsed::Exact(0x001fffffffffffff)),
        ("0x1.0000000000001p-1022", Parsed::Exact(0x0010000000000001)),
        ("0x0.fffffffffffffp-1022", Parsed::Exact(0x000fffffffffffff)),
        ("0x0.8p-1073", Parsed::Exact(0x0000000000000001)),
        ("0x1p-1076", Parsed::Exact(0x0000000000000000)),
        (
            "0x1.0000000000000001p-1075",
            Parsed::Exact(0x0000000000000001),
        ),
        ("0x1.8p-1075", Parsed::Exact(0x0000000000000001)),
        (
            "0x1.00000000000001p-1075",
            Parsed::Exact(0x0000000000000001),
        ),
        (
            "123456789012345678901234567890",
            Parsed::Exact(0x45f8ee90ff6c373e),
        ),
        (
            "0.000000000000000000000000000000000001",
            Parsed::Exact(0x38754484932d2e72),
        ),
        ("1e23", Parsed::Exact(0x44b52d02c7e14af6)),
        ("8.41e21", Parsed::Exact(0x447c7e83209e90b2)),
        ("9007199254740993", Parsed::Exact(0x4340000000000000)),
        (
            "9007199254740993.0000000000000000000000001",
            Parsed::Exact(0x4340000000000001),
        ),
        ("1.7976931348623158e308", Parsed::Exact(0x7fefffffffffffff)),
        ("2.2250738585072014e-308", Parsed::Exact(0x0010000000000000)),
        ("2.2250738585072011e-308", Parsed::Exact(0x000fffffffffffff)),
        ("00000000000000000001", Parsed::Exact(0x3ff0000000000000)),
        ("-.5", Parsed::Exact(0xbfe0000000000000)),
        ("+-1", Parsed::Syntax),
        ("1.2.3", Parsed::Syntax),
        ("1e5.5", Parsed::Syntax),
        ("0x1.8", Parsed::Syntax),
        ("0x1p-0", Parsed::Exact(0x3ff0000000000000)),
        ("0x0.1p4", Parsed::Exact(0x3ff0000000000000)),
        ("0xfffffffffffffffffp0", Parsed::Exact(0x4430000000000000)),
        ("0x1ffffffffffffffffp-70", Parsed::Exact(0x3fa0000000000000)),
        ("1_e5", Parsed::Syntax),
        ("1e5_", Parsed::Syntax),
        ("0x1p5_", Parsed::Syntax),
        ("١", Parsed::Syntax),
        ("1,5", Parsed::Syntax),
        ("1e+-5", Parsed::Syntax),
        ("0x1.0p0", Parsed::Exact(0x3ff0000000000000)),
        ("Infinity", Parsed::Exact(0x7ff0000000000000)),
        ("-Infinity", Parsed::Exact(0xfff0000000000000)),
        ("iNF", Parsed::Exact(0x7ff0000000000000)),
        ("n", Parsed::Syntax),
        ("i", Parsed::Syntax),
    ];
    assert_eq!(table.len(), 139);
    for (input, want) in table {
        let got = parse_go_float(input);
        match (want, &got) {
            (Parsed::Exact(bits), Ok(f)) => {
                let want = f64::from_bits(*bits);
                assert!(
                    f.to_bits() == *bits || (f.is_nan() && want.is_nan()),
                    "{input:?}: got {f:e}, want {want:e}"
                );
            }
            (Parsed::Range, Err(ParseFloatError::Range(text))) => assert_eq!(text, input),
            (Parsed::Syntax, Err(ParseFloatError::Syntax(text))) => assert_eq!(text, input),
            _ => panic!("{input:?}: got {got:?}, want {want:?}"),
        }
    }
}
