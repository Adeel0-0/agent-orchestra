//! Values printed by Go 1.27.2 (`strconv.FormatFloat(x, 'g', -1, 64)`, `%v`, `int64`
//! on amd64) and the Python-style helpers (Go: `jsonvalues.go`).

use super::*;
use crate::gojson;

#[test]
fn format_g_matches_go() {
    let cases: [(f64, &str); 14] = [
        (0.5, "0.5"),
        (1_234_567.5, "1.2345675e+06"),
        (0.00001, "1e-05"),
        (1e15, "1e+15"),
        (1_234_567_890_123_456.0, "1.234567890123456e+15"),
        (1e21, "1e+21"),
        (-2.5e-7, "-2.5e-07"),
        (123_456.0, "123456"),
        (999_999.5, "999999.5"),
        (100_000.25, "100000.25"),
        (0.0001, "0.0001"),
        (f64::MAX, "1.7976931348623157e+308"),
        (5e-324, "5e-324"),
        (3.0, "3"),
    ];
    for (x, want) in cases {
        assert_eq!(format_g(x), want, "{x}");
    }
}

#[test]
fn go_v_matches_go() {
    let v = gojson::decode(br#"{"b":[1,null,"x",{"z":true}],"a":2.5,"c":{}}"#)
        .unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(go_v(&v), "map[a:2.5 b:[1 <nil> x map[z:true]] c:map[]]");
}

#[test]
fn int64_conversion_is_amd64s() {
    assert_eq!(go_int64(1e19), i64::MIN);
    assert_eq!(go_int64(-1e19), i64::MIN);
    assert_eq!(go_int64(9.2e18), 9_200_000_000_000_000_000);
    assert_eq!(go_int64(-(2f64.powi(63))), i64::MIN);
    assert_eq!(go_int64(1.9), 1);
    assert_eq!(go_int64(-1.9), -1);
}

#[test]
fn py_str_and_truthiness_follow_python() {
    let v = |text: &str| gojson::decode(text.as_bytes()).unwrap_or_else(|err| panic!("{err}"));
    let cases = [
        ("null", "None"),
        ("true", "True"),
        ("false", "False"),
        ("12", "12"),
        ("-0", "0"),
        ("1.5", "1.5"),
        ("1e15", "1e+15"),
        (r#""<x>""#, "<x>"),
        (r#"{"b":"<&>","a":[1,2]}"#, r#"{"a": [1, 2], "b": "<&>"}"#),
    ];
    for (text, want) in cases {
        assert_eq!(py_str(&v(text)), want, "{text}");
    }
    for (text, want) in [
        ("null", false),
        ("0", false),
        ("0.5", true),
        (r#""""#, false),
        ("[]", false),
        ("{}", false),
        ("[0]", true),
    ] {
        assert_eq!(truthy(Some(&v(text))), want, "{text}");
    }
    assert!(!truthy(None));
    let obj = v(r#"{"n":null,"s":"x","i":7.9,"m":{"k":1},"l":[1]}"#)
        .into_object()
        .unwrap_or_default();
    assert_eq!(str_of(&obj, "n", "def"), "def");
    assert_eq!(str_of(&obj, "gone", "def"), "def");
    assert_eq!(str_of(&obj, "i", ""), "7.9");
    assert_eq!(int_of(obj.get("i")), 7);
    assert_eq!(int_of(obj.get("s")), 0);
    assert_eq!(map_of(&obj, "m").len(), 1);
    assert!(map_of(&obj, "s").is_empty() && list_of(&obj, "m").is_empty());
    assert_eq!(list_of(&obj, "l").len(), 1);
    assert_eq!(or_nil(""), Value::Null);
}
