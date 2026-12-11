//! Values printed by Go 1.27.2 (`pyDumps`, `pyNumber`, `truthy`, `pyStr` and
//! `json.Marshal` in `internal/openrouter`).

use super::*;
use crate::tools::Arg;

fn obj(pairs: &[(&str, Arg)]) -> Arg {
    Arg::Object(
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), v.clone()))
            .collect(),
    )
}

fn s(text: &str) -> Arg {
    Arg::String(text.to_owned())
}

fn n(text: &str) -> Arg {
    Arg::Number(text.to_owned())
}

/// Go: `TestPyDumpsMatchesPythonJSON`.
#[test]
fn py_dumps_matches_python_json() {
    let v = obj(&[
        ("content", s("é\n\"\u{1}\u{7f}")),
        ("role", s("user")),
        ("n", n("3")),
        (
            "z",
            Arg::Array(vec![Arg::Bool(true), Arg::Null, Arg::Float(1.5)]),
        ),
    ]);
    assert_eq!(
        py_dumps(&v, false),
        "{\"role\": \"user\", \"content\": \"é\\n\\\"\\u0001\u{7f}\", \"n\": 3, \"z\": [true, null, 1.5]}"
    );
    assert_eq!(
        py_dumps(&s("é😀\u{7f}"), true),
        r#""\u00e9\ud83d\ude00\u007f""#
    );
}

/// The message keys come first in Python's order; the rest sorted.
#[test]
fn py_dumps_orders_message_keys_like_python() {
    let v = obj(&[
        ("z", Arg::Int(1)),
        ("ok", Arg::Bool(true)),
        ("output", s("x")),
        ("role", s("r")),
        ("a", Arg::Int(-3)),
        ("f", Arg::Array(vec![obj(&[("id", s("1"))])])),
    ]);
    assert_eq!(
        py_dumps(&v, false),
        r#"{"role": "r", "ok": true, "output": "x", "a": -3, "f": [{"id": "1"}], "z": 1}"#
    );
    // Only control characters are escaped without ensure_ascii; DEL and U+2028 too with it.
    assert_eq!(
        py_dumps(&s("\u{7f}\u{2028}<>&\u{a0}"), false),
        "\"\u{7f}\u{2028}<>&\u{a0}\""
    );
    assert_eq!(py_dumps(&s("\u{7f}\u{2028}"), true), r#""\u007f\u2028""#);
}

/// Go's `pyNumber`: integral values below 1e16 in full, the rest as `'g'`.
#[test]
fn py_number_matches_go() {
    for (f, want) in [
        (0.0, "0"),
        (-0.0, "-0"),
        (1.0, "1"),
        (1.5, "1.5"),
        (1e15, "1000000000000000"),
        (1e16, "1e+16"),
        (123_456.5, "123456.5"),
        (1_234_567.5, "1.2345675e+06"),
        (0.0001, "0.0001"),
        (0.00001, "1e-05"),
        (1e21, "1e+21"),
        (1e-7, "1e-07"),
        (f64::INFINITY, "+Inf"),
        (f64::NAN, "NaN"),
        (-2.5e-5, "-2.5e-05"),
        (9_007_199_254_740_993.0, "9007199254740992"),
    ] {
        assert_eq!(py_number(f), want, "{f}");
    }
}

/// Go's `truthy` for numbers: zero is false, anything that doesn't read as a number (or
/// overflows) is true.
#[test]
fn truthy_matches_go() {
    for (text, want) in [
        ("0", false),
        ("0.0", false),
        ("-0", false),
        ("1e-400", false),
        ("1e400", true),
        ("0e5", false),
        ("2", true),
    ] {
        assert_eq!(truthy(Some(&n(text))), want, "{text}");
    }
    assert!(!truthy(None));
    assert!(!truthy(Some(&Arg::Null)));
    assert!(!truthy(Some(&s(""))));
    assert!(truthy(Some(&s("x"))));
    assert!(!truthy(Some(&Arg::Array(vec![]))));
    assert!(!truthy(Some(&obj(&[]))));
    assert!(truthy(Some(&obj(&[("a", Arg::Null)]))));
    assert!(!truthy(Some(&Arg::Bool(false))));
}

/// Go's `pyStr`: Python's `str()` names, and JSON for containers.
#[test]
fn py_str_matches_go() {
    assert_eq!(py_str(&Arg::Null), "None");
    assert_eq!(py_str(&Arg::Bool(true)), "True");
    assert_eq!(py_str(&Arg::Bool(false)), "False");
    assert_eq!(py_str(&n("1.50")), "1.50");
    assert_eq!(py_str(&s("é")), "é");
    assert_eq!(
        py_str(&obj(&[("message", Arg::Int(2))])),
        r#"{"message": 2}"#
    );
}

/// Go's `json.Marshal` of a request body: sorted keys, compact, HTML escaped, numbers as
/// written.
#[test]
fn go_marshal_matches_json_marshal() {
    let v = obj(&[
        ("model", s("a<b>&c")),
        ("max_tokens", Arg::Int(10)),
        ("n", n("1.0")),
        ("stream", Arg::Bool(true)),
        ("f", Arg::Float(0.5)),
        ("list", Arg::Array(vec![Arg::Null, s("\u{2028}")])),
    ]);
    assert_eq!(
        go_marshal(&v).unwrap(),
        r#"{"f":0.5,"list":[null,"\u2028"],"max_tokens":10,"model":"a\u003cb\u003e\u0026c","n":1.0,"stream":true}"#
    );
    assert!(go_marshal(&Arg::Float(f64::NAN)).is_err());
}

/// Go's `strconv.ParseFloat(s, 64)`, measured with Go 1.27.2 (`None` is an error).
#[test]
fn go_parse_float_matches_go() {
    for (text, want) in [
        ("0x1p-2", Some(0.25)),
        ("0x1.8p1", Some(3.0)),
        ("0x_1p0", Some(1.0)),
        ("0x1_0p0", Some(16.0)),
        ("0x1p", None),
        ("0xp1", None),
        ("0x.8p0", Some(0.5)),
        ("0x1.p0", Some(1.0)),
        ("0X1P3", Some(8.0)),
        ("0x1p+2", Some(4.0)),
        ("1_0", Some(10.0)),
        ("1__0", None),
        ("_1", None),
        ("1_", None),
        ("1_.5", None),
        ("1e_5", None),
        ("1e1_0", Some(1e10)),
        ("1.5_5", Some(1.55)),
        ("-0x1p1", Some(-2.0)),
        ("+inf", Some(f64::INFINITY)),
        ("-Infinity", Some(f64::NEG_INFINITY)),
        ("+nan", None),
        ("1e400", None),
        ("-1e400", None),
        ("1e-400", Some(0.0)),
        (".", None),
        ("", None),
        ("e5", None),
        ("1e", None),
        ("+", None),
        ("0x", None),
        ("0x1.8", None),
        ("1.5e+3", Some(1500.0)),
        ("infinit", None),
        ("0x1p1_0", Some(1024.0)),
        ("0x1fffffffffffffp0", Some(9_007_199_254_740_991.0)),
        ("0x1.fffffffffffff8p0", Some(2.0)),
    ] {
        assert_eq!(go_parse_float(text), want, "{text}");
    }
    for text in ["nan", "NAN"] {
        assert!(go_parse_float(text).is_some_and(f64::is_nan), "{text}");
    }
}
