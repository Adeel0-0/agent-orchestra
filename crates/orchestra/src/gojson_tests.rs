use super::*;

/// Decodes and encodes again, as the Go store does with an event: `None` when Go's
/// `json.Unmarshal` fails.
fn round_trip(input: &[u8]) -> Option<String> {
    let value = decode(input).ok()?;
    let mut out = String::new();
    encode(&value, &mut out).ok()?;
    Some(out)
}

/// Inputs and what Go 1.27.2 printed for them: `json.Unmarshal` into `any`, then
/// `pyDumps` (see `internal/app/jsonutil.go`). `None` means Go returned an error.
const GO_MEASURED: &[(&[u8], Option<&str>)] = &[
    (b"1", Some("1")),
    (b"-0", Some("-0")),
    (b"-0.0", Some("-0")),
    (b"0.1", Some("0.1")),
    (b"1e21", Some("1e+21")),
    (b"1e20", Some("100000000000000000000")),
    (
        b"123456789012345678901234567890",
        Some("1.2345678901234568e+29"),
    ),
    (b"1.5e-7", Some("1.5e-7")),
    (b"0.000001", Some("0.000001")),
    (b"0.0000001", Some("1e-7")),
    (b"1e-10", Some("1e-10")),
    (b"1E+2", Some("100")),
    (b"1e400", None),
    (b"-1e400", None),
    (b"1e-400", Some("0")),
    (b"9007199254740993", Some("9007199254740992")),
    (b"1.7976931348623157e308", Some("1.7976931348623157e+308")),
    (b"5e-324", Some("5e-324")),
    (b"12345678.9", Some("12345678.9")),
    (b"100", Some("100")),
    (b"1e100", Some("1e+100")),
    (b"-1.25e-7", Some("-1.25e-7")),
    (b"01", None),
    (b"1.", None),
    (b".5", None),
    (b"+1", None),
    (b"[1,2,]", None),
    (b"{\"a\":1,}", None),
    (
        b"\"\\u0000\\u0001\\u001f\\u007f\\u0080\\u00ff\"",
        Some("\"\\u0000\\u0001\\u001f\u{7f}\u{80}\u{ff}\""),
    ),
    (
        b"\"\\b\\f\\n\\r\\t\\/\\\\\\\"\"",
        Some("\"\\b\\f\\n\\r\\t/\\\\\\\"\""),
    ),
    (
        b"\"\\u2028\\u2029\\u2027\"",
        Some("\"\\u2028\\u2029\u{2027}\""),
    ),
    (b"\"<>&\"", Some("\"<>&\"")),
    (b"\"\\ud800\"", Some("\"\u{fffd}\"")),
    (b"\"\\udc00\"", Some("\"\u{fffd}\"")),
    (b"\"\\ud800\\udc00\"", Some("\"\u{10000}\"")),
    (b"\"\\ud83d\\ude00\"", Some("\"\u{1f600}\"")),
    (b"\"\\ud800\\u0041\"", Some("\"\u{fffd}A\"")),
    (b"\"\\ud800x\"", Some("\"\u{fffd}x\"")),
    (b"\"\\ud800\\ud800\\udc00\"", Some("\"\u{fffd}\u{10000}\"")),
    (b"\"\\uDEAD\"", Some("\"\u{fffd}\"")),
    (b"\"\\uZZZZ\"", None),
    (b"\"\\x\"", None),
    (b"\"\xff\"", Some("\"\u{fffd}\"")),
    (b"\"\xe2\x82\"", Some("\"\u{fffd}\u{fffd}\"")),
    (b"\"\xe2\x82a\"", Some("\"\u{fffd}\u{fffd}a\"")),
    (b"\"\xed\xa0\x80\"", Some("\"\u{fffd}\u{fffd}\u{fffd}\"")),
    (
        b"\"\xf4\x90\x80\x80\"",
        Some("\"\u{fffd}\u{fffd}\u{fffd}\u{fffd}\""),
    ),
    (b"\"\xc0\xaf\"", Some("\"\u{fffd}\u{fffd}\"")),
    (b"\"a\tb\"", None),
    (b"\"\x7f\"", Some("\"\u{7f}\"")),
    (b"\"\xef\xbb\xbf\"", Some("\"\u{feff}\"")),
    (b"\xef\xbb\xbf{}", None),
    (b"{\"b\":1,\"a\":2,\"b\":3}", Some("{\"a\": 2, \"b\": 3}")),
    (
        "{\"\":null,\"é\":[],\"Z\":{},\"a\":[{}]}".as_bytes(),
        Some("{\"\": null, \"Z\": {}, \"a\": [{}], \"é\": []}"),
    ),
    (
        b" \t\r\n{\"a\" : true , \"b\":false}\n ",
        Some("{\"a\": true, \"b\": false}"),
    ),
    (b"{} x", None),
    (b"{}{}", None),
    (b"nul", None),
    (b"[[[[1]]]]", Some("[[[[1]]]]")),
    (
        "{\"a\":\"x\u{2028}y\"}".as_bytes(),
        Some("{\"a\": \"x\\u2028y\"}"),
    ),
    (
        b"{\"a\":1.0,\"b\":1.50,\"c\":-0,\"d\":2e0}",
        Some("{\"a\": 1, \"b\": 1.5, \"c\": -0, \"d\": 2}"),
    ),
    (b"\"\\u00e9\\u00E9\"", Some("\"\u{e9}\u{e9}\"")),
    ("\"\u{1f389}\"".as_bytes(), Some("\"\u{1f389}\"")),
    (b"", None),
    (b" ", None),
];

#[test]
fn values_read_and_written_like_go() {
    for (input, want) in GO_MEASURED {
        assert_eq!(
            round_trip(input).as_deref(),
            *want,
            "input {:?}",
            String::from_utf8_lossy(input)
        );
    }
}

/// Go's decoder accepts 10000 nested arrays and refuses 10001 (measured with Go 1.27.2).
#[test]
fn nesting_stops_at_go_s_limit() {
    for (depth, ok) in [(10_000, true), (10_001, false)] {
        let text = format!("{}{}", "[".repeat(depth), "]".repeat(depth));
        assert_eq!(decode(text.as_bytes()).is_ok(), ok, "depth {depth}");
        if ok {
            assert!(round_trip(text.as_bytes()) == Some(text), "depth {depth}");
        }
        let text = format!("{}1{}", "{\"a\":".repeat(depth), "}".repeat(depth));
        assert_eq!(decode(text.as_bytes()).is_ok(), ok, "depth {depth} objects");
    }
}

#[test]
fn go_refuses_to_write_nan_and_infinities() {
    for n in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let mut out = String::new();
        assert!(encode(&Value::Number(n), &mut out).is_err());
    }
    assert_eq!(
        UnsupportedNumber(f64::NAN).to_string(),
        "json: unsupported value: NaN"
    );
}

/// Payloads and the `Type` Go 1.27.2 read from them into `struct{ Type string }`, as
/// `Store.Events` does (errors ignored).
const GO_TYPE_FIELD: &[(&str, &str)] = &[
    (r#"{"type":"a"}"#, "a"),
    (r#"{"Type":"a"}"#, "a"),
    (r#"{"TYPE":"a"}"#, "a"),
    (r#"{"tYpE":"a"}"#, "a"),
    (r#"{"type":"a","type":1}"#, "a"),
    (r#"{"type":"a","Type":"b"}"#, "b"),
    (r#"{"type":"a","type":null}"#, "a"),
    (r#"{"type":1,"type":"b"}"#, "b"),
    (r#"{"type":"a","type":["x"]}"#, "a"),
    (r#"{"type":"a","type":{}}"#, "a"),
    (r#"{"type":"a","x":1e400}"#, "a"),
    (r#"{"type":1e400}"#, ""),
    (r#"{"type":"a","x":}"#, ""),
    (r#"["type"]"#, ""),
    (r#"{"type":"a"} x"#, ""),
    (r#"{"type":"a"}"#, "a"),
    (r#"{"type":"a","nested":{"type":"b"}}"#, "a"),
    ("{\"typ\u{17f}\":\"a\"}", ""),
    ("null", ""),
    ("", ""),
];

#[test]
fn the_type_field_is_read_like_go() {
    for (payload, want) in GO_TYPE_FIELD {
        assert_eq!(type_field(payload.as_bytes()), *want, "payload {payload}");
    }
}

/// Go checks the syntax before it decodes: a number too large for `f64` is valid syntax.
#[test]
fn the_syntax_check_accepts_numbers_too_large_for_f64() {
    assert!(check_syntax(b"[1e400]").is_ok());
    assert!(decode(b"[1e400]").is_err());
    assert!(check_syntax(b"[1e400,]").is_err());
}

#[test]
fn an_object_is_written_from_its_members() {
    let members = BTreeMap::from([
        ("b".to_owned(), Value::Number(1.0)),
        ("a".to_owned(), Value::Array(vec![Value::Null])),
    ]);
    let mut out = String::new();
    encode_object(&members, &mut out).unwrap();
    assert_eq!(out, r#"{"a": [null], "b": 1}"#);
}

/// Go 1.27.2's `json.Marshal` (HTML escaped) and an `Encoder` after
/// `SetEscapeHTML(false)`, on values read with `json.Unmarshal`: the app server's
/// `writeJSON` and `orderedObject`.
#[test]
fn compact_output_matches_go() {
    let cases: &[(&str, &str, &str)] = &[
        (
            r#"{"b":[1,2.5,null,true],"a":"<&> \u2028 é \"q\" \\ \n"}"#,
            r#"{"a":"\u003c\u0026\u003e \u2028 é \"q\" \\ \n","b":[1,2.5,null,true]}"#,
            r#"{"a":"<&> \u2028 é \"q\" \\ \n","b":[1,2.5,null,true]}"#,
        ),
        (
            r#"{"<k>":{"x":1e21,"y":-0.000001}}"#,
            r#"{"\u003ck\u003e":{"x":1e+21,"y":-0.000001}}"#,
            r#"{"<k>":{"x":1e+21,"y":-0.000001}}"#,
        ),
        (r#""\u0001""#, r#""\u0001""#, r#""\u0001""#),
    ];
    for (input, marshal, encoder) in cases {
        let value = decode(input.as_bytes()).unwrap();
        let mut out = String::new();
        encode_compact(&value, true, &mut out).unwrap();
        assert_eq!(out, *marshal, "json.Marshal of {input}");
        out.clear();
        encode_compact(&value, false, &mut out).unwrap();
        assert_eq!(out, *encoder, "Encoder without HTML escaping of {input}");
    }
    let mut out = String::new();
    encode_string_compact("<a&b>", true, &mut out);
    assert_eq!(out, r#""\u003ca\u0026b\u003e""#);
}

/// Runs `f` on a thread with a 1 MiB stack, smaller than tokio's `spawn_blocking`
/// threads (2 MiB): a value that nests 10000 deep must not be walked by recursion.
pub(crate) fn on_small_stack(f: impl FnOnce() + Send + 'static) {
    let joined = std::thread::Builder::new()
        .stack_size(1 << 20)
        .spawn(f)
        .map(std::thread::JoinHandle::join);
    assert!(
        matches!(joined, Ok(Ok(()))),
        "the check failed on a small stack"
    );
}

/// A value 10000 levels deep (Go's limit), alternating arrays and objects.
pub(crate) fn deep_value(depth: usize) -> Value {
    let mut value = Value::String("bottom".to_owned());
    for level in 0..depth {
        value = if level % 2 == 0 {
            Value::Array(vec![Value::Null, value])
        } else {
            Value::Object(BTreeMap::from([("k".to_owned(), value)]))
        };
    }
    value
}

/// Clone, compare and debug-print walk the value without recursion.
#[test]
fn deep_values_clone_compare_and_print_on_a_small_stack() {
    on_small_stack(|| {
        let value = deep_value(MAX_DEPTH);
        let copy = value.clone();
        assert!(copy == value, "a clone differs");
        let other = deep_value(MAX_DEPTH - 1);
        assert!(copy != other, "values of different depth compare equal");
        let printed = format!("{value:?}");
        assert!(
            printed.starts_with("Object({\"k\": Array([Null, Object({\"k\": "),
            "{}",
            &printed[..60]
        );
        assert!(printed.contains("String(\"bottom\")"));
        let decoded =
            decode(format!("{}{}", "[".repeat(MAX_DEPTH), "]".repeat(MAX_DEPTH)).as_bytes());
        assert!(decoded.is_ok_and(|v| v.clone() == v));
    });
}

/// The derived forms, which the hand-written ones replace, for small values.
#[test]
fn clone_compare_and_debug_match_the_derived_forms() {
    let value = Value::Object(BTreeMap::from([
        (
            "a".to_owned(),
            Value::Array(vec![Value::Bool(true), Value::Number(1.5), Value::Null]),
        ),
        ("b".to_owned(), Value::String("x\"y".to_owned())),
        ("c".to_owned(), Value::Object(BTreeMap::new())),
        ("d".to_owned(), Value::Array(Vec::new())),
    ]));
    assert_eq!(
        format!("{value:?}"),
        r#"Object({"a": Array([Bool(true), Number(1.5), Null]), "b": String("x\"y"), "c": Object({}), "d": Array([])})"#
    );
    assert_eq!(value.clone(), value);
    assert_ne!(Value::Number(f64::NAN), Value::Number(f64::NAN));
    assert_ne!(Value::Array(vec![Value::Null]), Value::Array(Vec::new()));
    assert_ne!(
        Value::Object(BTreeMap::from([("a".to_owned(), Value::Null)])),
        Value::Object(BTreeMap::from([("b".to_owned(), Value::Null)]))
    );
    assert_ne!(Value::Null, Value::Bool(false));
}
