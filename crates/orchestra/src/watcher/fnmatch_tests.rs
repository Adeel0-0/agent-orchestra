//! Tests for Go's `Translate`, linked to `internal/watcher/watcher_test.go`. The extra
//! tables hold values printed by Go 1.27.2 on Windows (`Translate(p).String()`, the
//! `regexp.MustCompile` panic text, and `MatchString`).

use super::*;

fn matches(pat: &str, s: &str) -> bool {
    Pattern::compile(&translate(pat))
        .unwrap_or_else(|err| panic!("{pat:?} should compile: {err}"))
        .is_match(s)
}

/// Go: TestTranslateCharacterClasses
#[test]
fn translate_character_classes() {
    assert!(matches("file[0-9].txt", "file7.txt"));
    assert!(!matches("file[!0-9].txt", "file7.txt"));
    assert!(matches("a?c", "abc"));
    assert!(!matches("a?c", "ac"));
}

/// Go: TestTranslateCharacterClasses (extra cases: the expression text Go builds).
#[test]
fn translate_builds_gos_expression_text() {
    let cases = [
        ("file[0-9].txt", r"^(?s:file[0-9]\.txt)$"),
        ("file[!0-9].txt", r"^(?s:file[^0-9]\.txt)$"),
        ("a?c", "^(?s:a.c)$"),
        ("*.pyc", r"^(?s:.*\.pyc)$"),
        ("[]a]x", "^(?s:[]a]x)$"),
        ("[!]a]x", "^(?s:[^]a]x)$"),
        ("[^a]x", r"^(?s:[\^a]x)$"),
        ("[a-]x", "^(?s:[a-]x)$"),
        ("[-a]x", "^(?s:[-a]x)$"),
        (r"[\-a]x", r"^(?s:[\\-a]x)$"),
        (r"a\b", r"^(?s:a\\b)$"),
        (r"[\]x", r"^(?s:[\\]x)$"),
        ("[[:alpha:]][ab]", r"^(?s:[[:alpha:]\][ab])$"),
        ("[", r"^(?s:\[)$"),
        ("a[b", r"^(?s:a\[b)$"),
        ("[!]", r"^(?s:\[!\])$"),
        ("é.txt", r"^(?s:Ã©\.txt)$"),
        ("[é]x", "^(?s:[é]x)$"),
        ("*é*", "^(?s:.*Ã©.*)$"),
        ("ü?", "^(?s:Ã¼.)$"),
        ("a.b", r"^(?s:a\.b)$"),
        ("a+b(c)|d{1}^$", r"^(?s:a\+b\(c\)\|d\{1\}\^\$)$"),
        ("[[:x]y:]", r"^(?s:[[:x]y:\])$"),
        ("[[:alpha:]][]a]", r"^(?s:[[:alpha:]\][]a])$"),
        ("[[:alpha:]][]*]", r"^(?s:[[:alpha:]\][]*])$"),
        ("[!!]", "^(?s:[^!])$"),
        ("[^]", r"^(?s:[\^])$"),
        ("[]]", "^(?s:[]])$"),
        ("[!]]", "^(?s:[^]])$"),
        ("[]-a]", "^(?s:[]-a])$"),
        ("[--0]", "^(?s:[--0])$"),
    ];
    for (pat, want) in cases {
        assert_eq!(translate(pat), want, "translate({pat:?})");
        assert!(Pattern::compile(want).is_ok(), "{want} compiles in Go");
    }
}

/// Go: TestTranslateCharacterClasses (extra cases: patterns Go's `regexp.MustCompile`
/// panics on, with Go's message).
#[test]
fn patterns_go_cannot_compile_are_errors_with_gos_text() {
    let cases = [
        (
            "[[:alpha:]]x",
            r"regexp: Compile(`^(?s:[[:alpha:]\]x)$`): error parsing regexp: missing closing ]: `[[:alpha:]\]x)$`",
        ),
        (
            "[[:foo:]]",
            r"regexp: Compile(`^(?s:[[:foo:]\])$`): error parsing regexp: invalid character class range: `[:foo:]`",
        ),
        (
            "[z-a]",
            "regexp: Compile(`^(?s:[z-a])$`): error parsing regexp: invalid character class range: `z-a`",
        ),
        (
            "[[:^digit:]]",
            r"regexp: Compile(`^(?s:[[:^digit:]\])$`): error parsing regexp: missing closing ]: `[[:^digit:]\])$`",
        ),
        (
            "[a[:digit:]]",
            r"regexp: Compile(`^(?s:[a[:digit:]\])$`): error parsing regexp: missing closing ]: `[a[:digit:]\])$`",
        ),
        (
            "[[:digit:]-z]",
            r"regexp: Compile(`^(?s:[[:digit:]-z\])$`): error parsing regexp: missing closing ]: `[[:digit:]-z\])$`",
        ),
        (
            "[a-[:digit:]]",
            r"regexp: Compile(`^(?s:[a-[:digit:]\])$`): error parsing regexp: invalid character class range: `a-[`",
        ),
    ];
    for (pat, want) in cases {
        let err = Pattern::compile(&translate(pat)).expect_err(pat);
        assert_eq!(err.to_string(), want, "{pat:?}");
    }
}

/// Go: TestTranslateCharacterClasses (extra cases: `MatchString` results from Go).
#[test]
fn matching_follows_gos_regexp() {
    let cases = [
        ("é.txt", "é.txt", false),
        ("é.txt", "Ã©.txt", true),
        ("[é]x", "éx", true),
        ("ü?", "Ã¼a", true),
        ("ü?", "Ã¼éx", false),
        ("?", "é", true),
        ("??", "é", false),
        ("[[:alpha:]][ab]", "a", true),
        ("[[:alpha:]][ab]", "]", true),
        ("[[:alpha:]][ab]", "[", true),
        ("[[:alpha:]][ab]", "aa", false),
        ("[[:alpha:]][]a]", "a]", false),
        ("[[:alpha:]][]a]", "[a]", true),
        ("[!]a]x", "\nx", true),
        ("[^a]x", "^x", true),
        ("[^a]x", "bx", false),
        (r"[\-a]x", "_x", true),
        (r"[\-a]x", r"\x", true),
        ("[]-a]x", "^x", true),
        ("*", "a\nb", true),
        ("?", "\n", true),
        ("[!a]", "\n", true),
    ];
    for (pat, s, want) in cases {
        assert_eq!(matches(pat, s), want, "{pat:?} on {s:?}");
    }
}

/// Go: TestShouldIgnoreMatchesPythonRules (extra case: Go's `strings.ToLower`, used on
/// Windows). Go 1.27.2 (Unicode 17.0.0) changes 1488 characters; the hash is FNV-1a over
/// each changed character and its lowercase, printed by Go.
#[test]
fn lowercase_matches_gos_tolower_for_every_character() {
    let mut changed = 0;
    let mut hash: u64 = 14_695_981_039_346_656_037;
    for c in (0..=MAX_RUNE).filter_map(char::from_u32) {
        let lower = go_lower_char(c);
        if lower != c {
            changed += 1;
            hash = (hash ^ u64::from(u32::from(c))).wrapping_mul(1_099_511_628_211);
            hash = (hash ^ u64::from(u32::from(lower))).wrapping_mul(1_099_511_628_211);
        }
    }
    assert_eq!(changed, 1488);
    assert_eq!(hash, 3_157_494_916_758_258_150);
    assert_eq!(go_lower("İ\u{212A}ẞ"), "ikß");
}

/// Go: TestTranslateCharacterClasses (extra cases: Go's repetition rules, for the text a
/// `[:name:]` class leaves behind).
#[test]
fn repetitions_follow_gos_rules() {
    let p = Pattern::compile("^(?s:a*?b)$").expect("non-greedy star");
    assert!(p.is_match("aab") && p.is_match("b") && !p.is_match("ac"));
    let err = Pattern::compile("^(?s:a**)$").expect_err("nested");
    assert_eq!(err.kind, PatternErrorKind::InvalidRepeatOp);
    assert_eq!(err.expr, "**");
    let err = Pattern::compile("^(?s:a*??)$").expect_err("nested after non-greedy");
    assert_eq!(err.kind, PatternErrorKind::InvalidRepeatOp);
    assert_eq!(err.expr, "*??");
    let err = Pattern::compile("^(?s:a))$").expect_err("extra paren");
    assert_eq!(
        err.to_string(),
        "regexp: Compile(`^(?s:a))$`): error parsing regexp: unexpected ): `^(?s:a))$`"
    );
    let p = Pattern::compile("^(?s:^*a)$").expect("repeated begin");
    assert!(p.is_match("a") && !p.is_match("aab"));
    let err = Pattern::compile("^(?s:*a)$").expect_err("nothing to repeat");
    assert_eq!(err.kind, PatternErrorKind::MissingRepeatArgument);
    assert_eq!(err.expr, "*");
    let p = Pattern::compile("^(?s:a+)$").expect("plus");
    assert!(p.is_match("aaa") && !p.is_match(""));
    let p = Pattern::compile("^(?s:ab?)$").expect("quest");
    assert!(p.is_match("a") && p.is_match("ab") && !p.is_match("abb"));
}
