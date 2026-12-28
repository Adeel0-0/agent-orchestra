//! Tests of the argument helpers, policy and schemas (Go: `fs_test.go`).

use super::*;
use crate::gojson;

fn args(json: &str) -> Args {
    match decode(json.as_bytes()).unwrap() {
        Arg::Object(members) => members,
        other => panic!("not an object: {other:?}"),
    }
}

/// Go: `TestPolicyModesGateWritesAndCommands`.
#[test]
fn policy_modes_gate_writes_and_commands() {
    for (mode, write, command) in [
        ("read-only", true, true),
        ("edit", false, true),
        ("full", false, false),
    ] {
        assert!(!needs_permission(mode, "read_file").unwrap(), "{mode}");
        assert_eq!(
            needs_permission(mode, "write_file").unwrap(),
            write,
            "{mode}"
        );
        assert_eq!(
            needs_permission(mode, "edit_file").unwrap(),
            write,
            "{mode}"
        );
        assert_eq!(
            needs_permission(mode, "run_command").unwrap(),
            command,
            "{mode}"
        );
    }
    assert_eq!(
        needs_permission("invalid", "write_file")
            .unwrap_err()
            .to_string(),
        "Unknown permission mode: invalid"
    );
    assert_eq!(
        needs_permission("edit", "invented")
            .unwrap_err()
            .to_string(),
        "Unknown tool: invented"
    );
    // The mode is checked first.
    assert_eq!(
        needs_permission("bad", "invented").unwrap_err().to_string(),
        "Unknown permission mode: bad"
    );
}

/// The exact text that models get, as Go printed it (commit `f85da0c`). A changed word can change
/// what a model does, so it must be changed here too, on purpose.
#[test]
fn schemas_are_sent_word_for_word() {
    let mut text = String::new();
    gojson::encode_compact(&gojson::Value::Array(schemas()), false, &mut text).unwrap();
    assert_eq!(
        text,
        include_str!("../../tests/data/tool_schemas.json").trim_end()
    );
}

/// Go: `TestSchemasAreFreshAndComplete`.
#[test]
fn schemas_are_fresh_and_complete() {
    let s = schemas();
    assert_eq!(s.len(), 7);
    let mut text = String::new();
    gojson::encode_compact(&gojson::Value::Array(s), false, &mut text).unwrap();
    for name in [
        "read_file",
        "list_dir",
        "glob",
        "grep",
        "write_file",
        "edit_file",
        "run_command",
        "\"exclusiveMinimum\":0",
        "\"required\":[]",
    ] {
        assert!(text.contains(name), "schema missing {name}: {text}");
    }
}

#[test]
fn bounded_counts_characters() {
    assert_eq!(bounded("héllo", 5), "héllo");
    assert_eq!(bounded("héllo", 2), "hé\n[output truncated]");
    assert_eq!(bounded("abc", 0), "\n[output truncated]");
}

#[test]
fn string_arg_uses_a_default_only_when_missing() {
    let a = args(r#"{"path": 4, "name": "x", "nothing": null}"#);
    assert_eq!(string_arg(&a, "name", None).unwrap(), "x");
    assert_eq!(string_arg(&a, "missing", Some(".")).unwrap(), ".");
    assert_eq!(
        string_arg(&a, "path", Some(".")).unwrap_err().to_string(),
        "path must be a string"
    );
    assert_eq!(
        string_arg(&a, "nothing", Some("."))
            .unwrap_err()
            .to_string(),
        "nothing must be a string"
    );
    assert_eq!(
        string_arg(&a, "missing", None).unwrap_err().to_string(),
        "missing must be a string"
    );
}

/// Go's `intArg` and `numberArg` on decoded numbers.
#[test]
fn numbers_keep_their_text() {
    let a = args(
        r#"{"i": 7, "neg": -0, "f": 2.5, "e": 1e2, "big": 99999999999999999999,
            "small": -99999999999999999999, "b": true, "s": "3"}"#,
    );
    assert_eq!(int_arg(&a["i"]), Some(7));
    assert_eq!(int_arg(&a["neg"]), Some(0));
    assert_eq!(int_arg(&a["f"]), None);
    assert_eq!(int_arg(&a["e"]), None);
    assert_eq!(int_arg(&a["big"]), Some(i64::MAX));
    assert_eq!(int_arg(&a["small"]), Some(i64::MIN));
    assert_eq!(int_arg(&a["b"]), None);
    assert_eq!(int_arg(&a["s"]), None);
    assert_eq!(int_arg(&Arg::Int(3)), Some(3));
    assert_eq!(number_arg(&a["i"]), Some((7.0, "7".to_owned())));
    assert_eq!(number_arg(&a["neg"]), Some((-0.0, "-0".to_owned())));
    assert_eq!(number_arg(&a["f"]), Some((2.5, "2.5".to_owned())));
    assert_eq!(number_arg(&a["e"]), Some((100.0, "100.0".to_owned())));
    assert_eq!(number_arg(&a["b"]), None);
    assert_eq!(number_arg(&a["s"]), None);
    assert_eq!(number_arg(&Arg::Float(0.2)), Some((0.2, "0.2".to_owned())));
    assert_eq!(number_arg(&Arg::Int(30)), Some((30.0, "30".to_owned())));
}

/// Python's `repr(float)`, as Go writes it (values printed by Python 3.12).
#[test]
fn float_repr_matches_python() {
    for (f, want) in [
        (0.2, "0.2"),
        (1.0, "1.0"),
        (100.0, "100.0"),
        (0.0001, "0.0001"),
        (0.00001, "1e-05"),
        (1.5e-7, "1.5e-07"),
        (1e16, "1e+16"),
        (1.2345e20, "1.2345e+20"),
        (1e100, "1e+100"),
        (123_456_789.125, "123456789.125"),
        (-0.0, "-0.0"),
        (f64::INFINITY, "inf"),
        (f64::NEG_INFINITY, "-inf"),
        (f64::NAN, "nan"),
    ] {
        assert_eq!(py_float_repr(f), want, "{f}");
    }
}

/// The decoder reads like Go's `json.Decoder` with `UseNumber`.
#[test]
fn decode_reads_like_go() {
    let a = args(r#"{"a": "x", "a": "y", "u": "\u00e9\ud83c\udf89\ud800x", "n": [1, 2.0, -3e-2]}"#);
    assert_eq!(a["a"], Arg::String("y".to_owned()));
    assert_eq!(a["u"], Arg::String("é🎉\u{fffd}x".to_owned()));
    assert_eq!(
        a["n"],
        Arg::Array(vec![
            Arg::Number("1".to_owned()),
            Arg::Number("2.0".to_owned()),
            Arg::Number("-3e-2".to_owned()),
        ])
    );
    for bad in [
        "",
        "{",
        "{} x",
        "01",
        "1.",
        "-",
        "\"\u{1}\"",
        "[1,]",
        "{\"a\" 1}",
        "tru",
    ] {
        assert!(decode(bad.as_bytes()).is_err(), "{bad:?} was read");
    }
    assert_eq!(
        decode(b"\"a\xffb\"").unwrap(),
        Arg::String("a\u{fffd}b".to_owned())
    );
}

/// Nesting is capped at 200 levels (owner, 2026-12-11; Go allows 10000), so deep input
/// can't overflow a 2 MiB stack, and a value at the cap can be printed and dropped there.
#[test]
fn deep_nesting_is_refused_without_overflow() {
    use crate::tools::test_support::on_small_stack;
    let deep = format!("{}{}", "[".repeat(100_000), "]".repeat(100_000));
    let err = on_small_stack(move || decode(deep.as_bytes()).unwrap_err().to_string());
    assert_eq!(err, "JSON nested deeper than 200 levels at byte 200");
    let at_cap = format!("{}{}", "[".repeat(200), "]".repeat(200));
    let printed = on_small_stack(move || {
        let value = decode(at_cap.as_bytes()).unwrap();
        let text = format!("{value:?}");
        drop(value);
        text
    });
    assert!(printed.starts_with("Array([Array(["), "{printed}");
    let over = format!("{}{}", "[".repeat(201), "]".repeat(201));
    assert!(decode(over.as_bytes()).is_err());
    let objects = format!("{}1{}", "{\"a\":".repeat(201), "}".repeat(201));
    assert!(decode(objects.as_bytes()).is_err());
}

/// Rust only: `decode_prefix` reads one value and says where it ended (leading space
/// included), leaving what follows alone; the OpenRouter catalog and tool arguments
/// use it as Go's `json.Decoder` does.
#[test]
fn decode_prefix_reads_one_value_and_leaves_the_rest() {
    let input = b"  {\"a\":1} tail";
    let (value, used) = decode_prefix(input).unwrap();
    assert_eq!(
        value,
        Arg::Object([("a".to_owned(), Arg::Number("1".to_owned()))].into())
    );
    assert_eq!(&input[..used], b"  {\"a\":1}");
    let (value, used) = decode_prefix(b"[1][2]").unwrap();
    assert_eq!(used, 3);
    assert!(matches!(value, Arg::Array(_)));
    assert!(decode_prefix(b"tail").is_err());
    assert!(decode_prefix(b"").is_err());
}
