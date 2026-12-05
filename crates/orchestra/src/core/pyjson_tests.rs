//! Each test names the Go test in `internal/pyjson` it matches. The tables were printed by
//! Go 1.27.2 (`pyjson.Marshal` and `pyjson.MarshalIndent`).

use super::*;

fn s(text: &str) -> Value {
    Value::String(text.to_owned())
}

fn both(value: &Value) -> (String, String) {
    (marshal(value).unwrap(), marshal_indent(value).unwrap())
}

/// Go: `TestMarshalMatchesPythonDumps`.
#[test]
fn marshal_matches_python_dumps() {
    // Go's `event` struct: fields in declaration order; the payload is a Go map.
    let payload = Value::sorted_object([
        (
            "list".to_owned(),
            Value::Array(vec![Value::Int(1), s("<é>")]),
        ),
        ("a".to_owned(), s("x, y: z")),
    ]);
    let event = Value::Object(vec![
        ("event_id".to_owned(), s("evt_1")),
        ("payload".to_owned(), payload),
        ("timestamp".to_owned(), Value::Float(1_795_262_895.25)),
    ]);
    let want = r#"{"event_id": "evt_1", "payload": {"a": "x, y: z", "list": [1, "<\u00e9>"]}, "timestamp": 1795262895.25}"#;
    assert_eq!(marshal(&event).unwrap(), want);
}

/// Go: `TestEscapedQuotesInsideStringsAreLeftAlone`.
#[test]
fn escaped_quotes_inside_strings_are_left_alone() {
    let value = Value::sorted_object([("k".to_owned(), s(r#"say "a,b": \ ok"#))]);
    assert_eq!(marshal(&value).unwrap(), r#"{"k": "say \"a,b\": \\ ok"}"#);
}

/// Go: `TestAstralCharacterBecomesSurrogatePair`.
#[test]
fn astral_character_becomes_surrogate_pair() {
    assert_eq!(marshal(&s("🎻")).unwrap(), r#""\ud83c\udfbb""#);
}

/// Go: `TestMarshalIndentKeepsColonSpaceAndEscapes`.
#[test]
fn marshal_indent_keeps_colon_space_and_escapes() {
    let value = Value::sorted_object([
        ("pid".to_owned(), Value::Int(7)),
        ("agent_id".to_owned(), s("ü")),
    ]);
    assert_eq!(
        marshal_indent(&value).unwrap(),
        "{\n  \"agent_id\": \"\\u00fc\",\n  \"pid\": 7\n}"
    );
}

/// Go's encoder escapes `"`, `\`, control characters, U+2028 and U+2029; pyjson then
/// escapes other non-ASCII characters, but leaves U+FFFD as it is (a Go quirk). The same
/// text comes from both functions.
#[test]
fn strings_are_escaped_like_go() {
    let cases = [
        ("\u{2028}\u{2029}", r#""\u2028\u2029""#),
        (
            "\u{0}\u{1}\u{8}\u{c}\n\r\t\u{7f}\u{1f}",
            "\"\\u0000\\u0001\\b\\f\\n\\r\\t\u{7f}\\u001f\"",
        ),
        ("<>&/", r#""<>&/""#),
        ("\u{fffd}", "\"\u{fffd}\""),
        ("a\u{fffd}b", "\"a\u{fffd}b\""),
        ("é🎻中", r#""\u00e9\ud83c\udfbb\u4e2d""#),
    ];
    for (text, want) in cases {
        let (compact, indented) = both(&s(text));
        assert_eq!(compact, want, "marshal {text:?}");
        assert_eq!(indented, want, "marshal_indent {text:?}");
    }
}

/// Go writes a `float64` with the shortest text that reads back the same, and an
/// exponent only below 1e-6 or from 1e21 up; a Go `int` as plain digits.
#[test]
fn numbers_are_written_like_go() {
    let floats = [
        (1.0, "1"),
        (0.1, "0.1"),
        (1e21, "1e+21"),
        (1e20, "100000000000000000000"),
        (1e-7, "1e-7"),
        (1e-6, "0.000001"),
        (123_456_789_012_345_680_000.0, "123456789012345680000"),
        (-0.0, "-0"),
        (5e-324, "5e-324"),
        (1.797_693_134_862_315_7e308, "1.7976931348623157e+308"),
        (1_795_262_895.25, "1795262895.25"),
        (-2.5e-8, "-2.5e-8"),
        (12_345_678.9e15, "1.23456789e+22"),
    ];
    for (n, want) in floats {
        assert_eq!(
            both(&Value::Float(n)),
            (want.to_owned(), want.to_owned()),
            "{n}"
        );
    }
    let ints = [(1_i64 << 62, "4611686018427387904"), (-7, "-7")];
    for (n, want) in ints {
        assert_eq!(
            both(&Value::Int(n)),
            (want.to_owned(), want.to_owned()),
            "{n}"
        );
    }
}

/// Go: `json: unsupported value: NaN` (and `+Inf`, `-Inf`) from both functions.
#[test]
fn nan_and_infinities_fail_like_go() {
    let cases = [
        (f64::NAN, "json: unsupported value: NaN"),
        (f64::INFINITY, "json: unsupported value: +Inf"),
        (f64::NEG_INFINITY, "json: unsupported value: -Inf"),
    ];
    for (n, want) in cases {
        let nested = Value::Array(vec![Value::Int(1), Value::Float(n)]);
        assert_eq!(marshal(&nested).unwrap_err().to_string(), want);
        assert_eq!(marshal_indent(&nested).unwrap_err().to_string(), want);
    }
}

/// Empty arrays and objects stay on one line; Go's map keys are sorted by their bytes.
#[test]
fn layout_matches_go() {
    let inner = Value::sorted_object([
        (
            "x".to_owned(),
            Value::Array(vec![Value::Int(1), Value::Array(vec![Value::Int(2)])]),
        ),
        ("y".to_owned(), Value::Bool(true)),
    ]);
    let value = Value::sorted_object([
        ("z".to_owned(), Value::Array(Vec::new())),
        ("a".to_owned(), Value::Object(Vec::new())),
        ("é".to_owned(), Value::Null),
        ("B".to_owned(), Value::Null),
        ("m".to_owned(), inner),
    ]);
    assert_eq!(
        both(&value),
        (
            r#"{"B": null, "a": {}, "m": {"x": [1, [2]], "y": true}, "z": [], "\u00e9": null}"#
                .to_owned(),
            "{\n  \"B\": null,\n  \"a\": {},\n  \"m\": {\n    \"x\": [\n      1,\n      [\n        2\n      ]\n    ],\n    \"y\": true\n  },\n  \"z\": [],\n  \"\\u00e9\": null\n}"
                .to_owned()
        )
    );
    assert_eq!(
        both(&Value::Array(Vec::new())),
        ("[]".to_owned(), "[]".to_owned())
    );
    assert_eq!(
        both(&Value::Object(Vec::new())),
        ("{}".to_owned(), "{}".to_owned())
    );
    assert_eq!(both(&Value::Null), ("null".to_owned(), "null".to_owned()));
    let mixed = Value::Array(vec![
        s("x"),
        Value::sorted_object([("k".to_owned(), s("v"))]),
    ]);
    assert_eq!(
        both(&mixed),
        (
            r#"["x", {"k": "v"}]"#.to_owned(),
            "[\n  \"x\",\n  {\n    \"k\": \"v\"\n  }\n]".to_owned()
        )
    );
    let keys = Value::sorted_object([("k:".to_owned(), s("a,b")), ("é\"".to_owned(), s("\\"))]);
    assert_eq!(
        both(&keys),
        (
            r#"{"k:": "a,b", "\u00e9\"": "\\"}"#.to_owned(),
            "{\n  \"k:\": \"a,b\",\n  \"\\u00e9\\\"\": \"\\\\\"\n}".to_owned()
        )
    );
}

/// A value read by `gojson` keeps Go's sorted keys and `float64` numbers.
#[test]
fn values_read_by_gojson_convert_like_go_any() {
    let read =
        crate::gojson::decode(br#"{"b": [1.5, true, null], "a": "\u00e9", "b2": {}}"#).unwrap();
    assert_eq!(
        marshal(&Value::from(&read)).unwrap(),
        r#"{"a": "\u00e9", "b": [1.5, true, null], "b2": {}}"#
    );
}

/// Duplicate keys in a Go map can't exist: the last one given wins, as in a map.
#[test]
fn sorted_object_keeps_the_last_duplicate() {
    let value = Value::sorted_object([
        ("k".to_owned(), Value::Int(1)),
        ("k".to_owned(), Value::Int(2)),
    ]);
    assert_eq!(marshal(&value).unwrap(), r#"{"k": 2}"#);
}

/// A value nested 10000 deep, as `gojson` allows, converts, writes and drops without
/// running out of stack.
#[test]
fn deep_values_need_no_recursion() {
    let depth = 10_000;
    let text = format!("{}{}", "[".repeat(depth), "]".repeat(depth));
    let read = crate::gojson::decode(text.as_bytes()).unwrap();
    let value = Value::from(&read);
    assert_eq!(marshal(&value).unwrap(), text);
    let indented = marshal_indent(&value).unwrap();
    assert!(indented.starts_with("[\n  [\n    ["), "{}", &indented[..20]);
}

/// Go's encoder refuses arrays and objects nested more than 10000 deep, at the first one
/// too deep, so a NaN inside it isn't reached (measured with Go 1.27.2).
#[test]
fn nesting_deeper_than_10000_fails_like_go() {
    fn nest(depth: usize, leaf: Value) -> Value {
        (0..depth).fold(leaf, |inner, _| Value::Array(vec![inner]))
    }
    assert!(marshal(&nest(10_000, Value::Int(1))).is_ok());
    for leaf in [
        Value::Int(1),
        Value::Float(f64::NAN),
        Value::Object(Vec::new()),
    ] {
        let deep = nest(10_001, leaf);
        assert_eq!(
            marshal(&deep).unwrap_err().to_string(),
            "exceeded max depth"
        );
        assert_eq!(
            marshal_indent(&deep).unwrap_err().to_string(),
            "exceeded max depth"
        );
    }
    let nan_first = Value::Array(vec![Value::Float(f64::NAN), nest(10_001, Value::Null)]);
    assert_eq!(
        marshal(&nan_first).unwrap_err().to_string(),
        "json: unsupported value: NaN"
    );
}
