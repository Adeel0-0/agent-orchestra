//! Go: TestPyDumpsMatchesPythonJSON and the helpers it relies on.

use super::*;

fn n(text: &str) -> Arg {
    Arg::Number(text.to_owned())
}

/// Go: TestPyDumpsMatchesPythonJSON.
#[test]
fn py_dumps_matches_python_json() {
    let v = Arg::Object(Object::from([
        ("content".to_owned(), s("é\n\"\u{1}\u{7f}")),
        ("role".to_owned(), s("user")),
        ("n".to_owned(), n("3")),
        (
            "z".to_owned(),
            Arg::Array(vec![Arg::Bool(true), Arg::Null, Arg::Float(1.5)]),
        ),
    ]));
    assert_eq!(
        py_dumps(&v, false),
        "{\"role\": \"user\", \"content\": \"é\\n\\\"\\u0001\u{7f}\", \"n\": 3, \"z\": [true, null, 1.5]}"
    );
    assert_eq!(
        py_dumps(&s("é😀\u{7f}"), true),
        r#""\u00e9\ud83d\ude00\u007f""#
    );
}

#[test]
fn py_numbers_follow_go() {
    for (f, want) in [
        (3.0, "3"),
        (-0.0, "-0"),
        (1e15, "1000000000000000"),
        (1e16, "1e+16"),
        (0.002, "0.002"),
        (1.5e-7, "1.5e-07"),
        (f64::NAN, "NaN"),
        (f64::INFINITY, "+Inf"),
    ] {
        assert_eq!(py_dumps(&Arg::Float(f), false), want, "{f}");
    }
}

#[test]
fn message_keys_are_in_pythons_order() {
    let v = obj([
        ("zeta", n("1")),
        ("arguments", s("a")),
        ("content", s("c")),
        ("alpha", n("2")),
        ("role", s("tool")),
        ("tool_call_id", s("t")),
    ]);
    assert_eq!(
        py_dumps(&v, false),
        r#"{"role": "tool", "tool_call_id": "t", "content": "c", "arguments": "a", "alpha": 2, "zeta": 1}"#
    );
}

#[test]
fn truthy_and_py_str_follow_python() {
    assert!(!truthy(None));
    assert!(!truthy(Some(&Arg::Null)));
    assert!(!truthy(Some(&n("0"))));
    assert!(!truthy(Some(&n("-0.0"))));
    assert!(
        truthy(Some(&n("1e400"))),
        "Go: a number it can't read is true"
    );
    assert!(!truthy(Some(&s(""))));
    assert!(!truthy(Some(&Arg::Array(vec![]))));
    assert!(!truthy(Some(&obj([]))));
    assert!(truthy(Some(&obj([("a", Arg::Null)]))));
    assert_eq!(py_str(&Arg::Null), "None");
    assert_eq!(py_str(&Arg::Bool(true)), "True");
    assert_eq!(py_str(&n("1.50")), "1.50");
    assert_eq!(py_str(&obj([("message", s("x"))])), r#"{"message": "x"}"#);
}

#[test]
fn ints_and_numbers_are_read_like_go() {
    assert_eq!(strict_int(Some(&n("12"))), Some(12));
    assert_eq!(strict_int(Some(&n("12.0"))), None);
    assert_eq!(strict_int(Some(&n("1e2"))), None);
    assert_eq!(strict_int(Some(&n("99999999999999999999"))), None);
    assert_eq!(restore_int(Some(&Arg::Float(12.0))), Some(12));
    assert_eq!(restore_int(Some(&Arg::Float(12.5))), None);
    assert_eq!(number_value(Some(&Arg::Bool(true)), true), Some(1.0));
    assert_eq!(number_value(Some(&Arg::Bool(true)), false), None);
    assert_eq!(number_value(Some(&n("1e400")), false), None);
}

#[test]
fn go_marshal_sorts_keys_and_escapes_html() {
    let v = obj([
        ("b", s("<a&b>")),
        (
            "a",
            Arg::Array(vec![n("1.50"), Arg::Float(0.5), Arg::Int(-3)]),
        ),
    ]);
    assert_eq!(
        go_marshal(&v).as_deref(),
        Some(r#"{"a":[1.50,0.5,-3],"b":"\u003ca\u0026b\u003e"}"#)
    );
    assert_eq!(go_marshal(&Arg::Float(f64::NAN)), None);
    assert_eq!(go_marshal(&n("1x")), None);
}

#[test]
fn values_round_trip_through_snapshots() {
    let value = Value::Object(
        [
            ("a".to_owned(), Value::Number(32000.0)),
            ("b".to_owned(), Value::Number(0.002)),
            (
                "c".to_owned(),
                Value::Array(vec![Value::Null, Value::Bool(false)]),
            ),
        ]
        .into_iter()
        .collect(),
    );
    let arg = from_value(&value);
    assert_eq!(
        arg,
        obj([
            ("a", n("32000")),
            ("b", n("0.002")),
            ("c", Arg::Array(vec![Arg::Null, Arg::Bool(false)])),
        ])
    );
    assert_eq!(to_value(&arg), value);
}

/// Rust only (PORTING row "Numbers in OpenRouter tool inputs"): a number too large for
/// an `f64` can't be journalled as a number, so the event's copy keeps its text as a
/// string instead of failing the turn. Go journals the literal itself.
#[test]
fn numbers_too_large_for_an_event_keep_their_text() {
    for text in ["1e999", "-1e999"] {
        assert_eq!(
            to_value(&Arg::Number(text.to_owned())),
            Value::String(text.to_owned())
        );
    }
    assert_eq!(
        to_value(&Arg::Number("1.50".to_owned())),
        Value::Number(1.5)
    );
}
