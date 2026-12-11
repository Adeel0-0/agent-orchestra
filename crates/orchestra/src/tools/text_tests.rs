//! Tests of Python's `splitlines` and `fnmatchcase` (Go: `fs_test.go`).

use super::*;

/// Go: `TestSplitLinesMatchesPython`.
#[test]
fn split_lines_matches_python() {
    assert_eq!(
        split_lines("a\r\nb\rc\u{b}d\u{2028}e\n", false),
        ["a", "b", "c", "d", "e"]
    );
    assert_eq!(split_lines("a\nb", true), ["a\n", "b"]);
    // Python 3.12's rules.
    assert_eq!(split_lines("", true), Vec::<&str>::new());
    assert_eq!(split_lines("\n\n", false), ["", ""]);
    assert_eq!(split_lines("x\r", true), ["x\r"]);
    assert_eq!(
        split_lines("a\u{85}b\u{1c}c", true),
        ["a\u{85}", "b\u{1c}", "c"]
    );
}

/// Go: `TestFnmatchSets`.
#[test]
fn fnmatch_sets() {
    for (name, pattern, want) in [
        ("a.py", "[abc].py", true),
        ("d.py", "[!abc].py", true),
        ("a.py", "[!abc].py", false),
        ("^.py", "[^x].py", true),
        ("b.py", "[a-c].py", true),
        ("b.py", "[c-a].py", false),
        ("[.py", "[.py", true),
        ("a\\b", "a\\b", true),
        ("x", "?", true),
        ("xy", "?", false),
    ] {
        assert_eq!(
            fnmatch_case(name, pattern),
            want,
            "fnmatchcase({name:?}, {pattern:?})"
        );
    }
}

/// More of Python 3.12's `fnmatch.translate` rules, which Go copies.
#[test]
fn fnmatch_matches_python() {
    for (name, pattern, want) in [
        ("abc", "*", true),
        ("", "*", true),
        ("a\nb", "a*b", true),
        ("a.b", "a?b", true),
        ("ab", "a**b", true),
        ("a-b", "a[-]b", true),
        ("a]b", "a[]]b", true),
        ("a!b", "a[!]b", false),
        ("a", "[!]", false),
        ("!", "[!]", false),
        ("[!]", "[!]", true),
        ("-", "[a-]", true),
        ("x", "[]", false),
        ("[]", "[]", true),
        ("a&b", "a[&]b", true),
        ("a|b", "a[|]b", true),
        ("b", "[z-a]", false),
        ("A", "a", false),
        ("a+b", "a+b", true),
        ("aab", "a+b", false),
        ("(x)", "(x)", true),
    ] {
        assert_eq!(
            fnmatch_case(name, pattern),
            want,
            "fnmatchcase({name:?}, {pattern:?})"
        );
    }
}

#[test]
fn translate_matches_gos_text() {
    assert_eq!(translate_glob("*.py"), "^(?s:.*\\.py)$");
    assert_eq!(translate_glob("[!a-c]?"), "^(?s:[^a-c].)$");
    assert_eq!(translate_glob("[x"), "^(?s:\\[x)$");
}
