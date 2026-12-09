//! Tests for the argument parser. Each names the Go test in `cmd/orchestra/cli_test.go`
//! it matches; the others check values printed by Go 1.27.2 on Windows (amd64).

use super::*;

fn strings(args: &[&str]) -> Vec<String> {
    args.iter().map(|s| (*s).to_owned()).collect()
}

const AGENT: FlagSpec = FlagSpec::new("agent", Kind::String).short("a");
const LEASE: FlagSpec = FlagSpec::new("lease", Kind::Int).default("1800");
const INTERVAL: FlagSpec = FlagSpec::new("interval", Kind::Float).default("2.0");
const FORCE: FlagSpec = FlagSpec::new("force", Kind::Bool);
const STATUS: FlagSpec = FlagSpec::new("status", Kind::String)
    .default("complete")
    .choices(&["complete", "paused", "failed"]);
const SPECS: [FlagSpec; 5] = [AGENT, LEASE, INTERVAL, FORCE, STATUS];

fn parse(args: &[&str]) -> Result<Parsed, UsageError> {
    parse_args(&strings(args), &SPECS, None)
}

fn error(args: &[&str]) -> String {
    match parse(args) {
        Ok(p) => panic!("{args:?} parsed: {p:?}"),
        Err(err) => err.to_string(),
    }
}

/// Go: `TestFlagsMayFollowPositionalsAndRunPassesArgsThrough`.
#[test]
fn flags_may_follow_positionals_and_run_passes_args_through() {
    let specs = [
        FlagSpec::new("agent", Kind::String),
        FlagSpec::new("lease", Kind::Int),
    ];
    let p = parse_args(
        &strings(&["T-1", "--agent=codex", "--lease", "60"]),
        &specs,
        None,
    )
    .unwrap();
    assert_eq!(p.positional, ["T-1"]);
    assert_eq!(p.str("agent"), "codex");
    assert_eq!(p.num("lease"), 60.0);

    let p = parse_args(&strings(&["script.py", "--verbose", "x"]), &[], Some(1)).unwrap();
    assert_eq!(p.positional.join(" "), "script.py --verbose x");
}

#[test]
fn defaults_apply_and_bools_start_off() {
    let p = parse(&[]).unwrap();
    assert_eq!(p.str("agent"), "");
    assert_eq!(p.str("lease"), "1800");
    assert_eq!(p.str("interval"), "2.0");
    assert_eq!(p.str("status"), "complete");
    assert_eq!(p.str("unknown"), "");
    assert!(!p.flag("force"));
    assert!(parse(&["--force"]).unwrap().flag("force"));
}

#[test]
fn only_an_exact_one_letter_alias_is_a_flag() {
    let p = parse(&["-a", "codex"]).unwrap();
    assert_eq!(p.str("agent"), "codex");
    assert!(p.positional.is_empty());
    // "-" (stdin), "-abc", "-a=codex" and an unknown "-x" stay positional.
    for arg in ["-", "-abc", "-a=codex", "-x", "-f", "-é"] {
        let p = parse(&[arg]).unwrap();
        assert_eq!(p.positional, [arg], "{arg}");
        assert_eq!(p.str("agent"), "", "{arg}");
    }
    // A missing value is reported with the long name.
    assert_eq!(error(&["-a"]), "argument --agent: expected one argument");
}

#[test]
fn there_is_no_abbreviation_matching() {
    assert_eq!(error(&["--age", "x"]), "unrecognized arguments: --age");
    assert_eq!(error(&["--forc"]), "unrecognized arguments: --forc");
    assert_eq!(error(&["--Agent=x"]), "unrecognized arguments: --Agent=x");
    assert_eq!(error(&["--=x"]), "unrecognized arguments: --=x");
}

#[test]
fn values_may_start_with_a_dash() {
    for value in ["-x", "--", "--force", "-h", "-"] {
        let p = parse(&["--agent", value, "T"]).unwrap();
        assert_eq!(p.str("agent"), value);
        assert_eq!(p.positional, ["T"]);
    }
    let p = parse(&["--agent=a=b", "--lease=-5"]).unwrap();
    assert_eq!(p.str("agent"), "a=b");
    assert_eq!(p.str("lease"), "-5");
    assert_eq!(parse(&["--agent="]).unwrap().str("agent"), "");
}

#[test]
fn a_double_dash_ends_the_flags() {
    let p = parse(&["A", "--", "--force", "-a", "--"]).unwrap();
    assert_eq!(p.positional, ["A", "--force", "-a", "--"]);
    assert!(!p.flag("force"));
}

#[test]
fn run_passes_everything_after_its_first_positional() {
    let p = parse_args(&strings(&["s.py", "--", "-h", "--force"]), &SPECS, Some(1)).unwrap();
    assert_eq!(p.positional, ["s.py", "--", "-h", "--force"]);
    // Before the first positional, flags are still flags.
    assert_eq!(
        parse_args(&strings(&["--x", "s"]), &[], Some(1))
            .unwrap_err()
            .0,
        "unrecognized arguments: --x"
    );
    let p = parse_args(&strings(&["--", "--x"]), &[], Some(1)).unwrap();
    assert_eq!(p.positional, ["--x"]);
}

#[test]
fn usage_error_texts_match_go() {
    assert_eq!(
        error(&["--force=yes"]),
        "argument --force: ignored explicit argument 'yes'"
    );
    assert_eq!(
        error(&["--force="]),
        "argument --force: ignored explicit argument ''"
    );
    assert_eq!(
        error(&["--lease"]),
        "argument --lease: expected one argument"
    );
    assert_eq!(
        error(&["--lease", "soon"]),
        "argument --lease: invalid int value: 'soon'"
    );
    assert_eq!(
        error(&["--lease", "0x10"]),
        "argument --lease: invalid int value: '0x10'"
    );
    assert_eq!(
        error(&["--interval", "soon"]),
        "argument --interval: invalid float value: 'soon'"
    );
    assert_eq!(
        error(&["--interval", "1e999"]),
        "argument --interval: invalid float value: '1e999'"
    );
    assert_eq!(
        error(&["--status", "done"]),
        "argument --status: invalid choice: 'done' (choose from 'complete', 'paused', 'failed')"
    );
    assert_eq!(error(&["--nope"]), "unrecognized arguments: --nope");
}

/// Go's `strconv.Atoi`, measured.
#[test]
fn ints_follow_go_atoi() {
    let cases: &[(&str, Option<i64>)] = &[
        ("0", Some(0)),
        ("60", Some(60)),
        ("+5", Some(5)),
        ("-5", Some(-5)),
        ("-0", Some(0)),
        ("+0", Some(0)),
        ("007", Some(7)),
        ("", None),
        ("+", None),
        ("-", None),
        (" 5", None),
        ("5 ", None),
        ("1_000", None),
        ("0x10", None),
        ("0b1", None),
        ("0o7", None),
        ("1e3", None),
        ("1.0", None),
        ("\u{663}", None),
        ("9223372036854775807", Some(i64::MAX)),
        ("9223372036854775808", None),
        ("-9223372036854775808", Some(i64::MIN)),
        ("-9223372036854775809", None),
        ("+9223372036854775807", Some(i64::MAX)),
        ("00000000000000000000009", Some(9)),
        ("+00000000000000000000", Some(0)),
        ("+-5", None),
        ("--5", None),
        ("99999999999999999999", None),
    ];
    for (text, want) in cases {
        assert_eq!(atoi(text), *want, "{text:?}");
    }
}

/// Go accepts `float` values as `strconv.ParseFloat` does, including `_` between
/// digits, hex floats and `nan`.
#[test]
fn floats_follow_go_parse_float() {
    for value in [
        "2.0",
        "1_0",
        "0x1p-2",
        "nan",
        "inf",
        "-Infinity",
        "1e-10",
        ".5",
        "5.",
    ] {
        assert!(parse(&["--interval", value]).is_ok(), "{value}");
    }
    for value in ["", "1__0", "_1", "0x", "1e", "NaN1", " 1", "1,5", "+nan"] {
        assert!(parse(&["--interval", value]).is_err(), "{value}");
    }
    assert_eq!(parse(&["--interval", "1_0"]).unwrap().num("interval"), 10.0);
    assert_eq!(
        parse(&["--interval", "0x1p-2"]).unwrap().num("interval"),
        0.25
    );
}

/// Go's `int(float64)`, measured on amd64. ARM64 saturates (FCVTZS); not measured here.
#[test]
fn float_to_int_copies_go_on_this_processor() {
    assert_eq!(go_float_to_int(60.0), 60);
    assert_eq!(go_float_to_int(-0.9), 0);
    assert_eq!(
        go_float_to_int(9_007_199_254_740_993_f64),
        9_007_199_254_740_992
    );
    assert_eq!(
        go_float_to_int(9_223_372_036_854_775_295_f64),
        9_223_372_036_854_774_784
    );
    assert_eq!(go_float_to_int(-9_223_372_036_854_775_808_f64), i64::MIN);
    let high = [
        9_223_372_036_854_775_296_f64,
        9_223_372_036_854_775_807_f64,
        1e300,
        f64::INFINITY,
    ];
    for f in high {
        let want = if cfg!(target_arch = "x86_64") {
            i64::MIN
        } else {
            i64::MAX
        };
        assert_eq!(go_float_to_int(f), want, "{f}");
    }
    let want_nan = if cfg!(target_arch = "x86_64") {
        i64::MIN
    } else {
        0
    };
    assert_eq!(go_float_to_int(f64::NAN), want_nan);
    assert_eq!(go_float_to_int(-1e300), i64::MIN);
}

#[test]
fn lists_are_quoted_like_python() {
    assert_eq!(quoted_list(&["a", "it's"]), r"'a', 'it\'s'");
    assert_eq!(py_list(&["."]), "['.']");
    assert_eq!(py_list::<&str>(&[]), "[]");
}
