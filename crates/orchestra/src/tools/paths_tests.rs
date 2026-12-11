//! Tests of the path helpers (Go: `pathutil.go`, used by `fs_test.go`).

use super::*;

#[test]
fn protected_parts_ignore_case_and_trailing_dots_and_spaces() {
    for part in [
        ".git",
        ".GIT",
        ".Orchestra",
        ".git.",
        ".git ",
        ".git. .",
        ".orchestra..",
    ] {
        assert!(is_protected_part(part), "{part:?}");
    }
    for part in ["git", ".gitignore", ".git2", "x.git", ".orchestra-x", ""] {
        assert!(!is_protected_part(part), "{part:?}");
    }
}

#[test]
fn reserved_parts_match_python() {
    for part in [
        "NUL",
        "nul",
        "NUL.txt",
        "con ",
        "COM1",
        "lpt9.log",
        "COM\u{b9}",
        "AUX:x",
        "CONIN$",
    ] {
        assert!(is_reserved_part(part), "{part:?}");
    }
    for part in ["NULL", "COM0", "COM10", "xNUL", "a.NUL", ""] {
        assert!(!is_reserved_part(part), "{part:?}");
    }
}

#[test]
fn device_paths_are_recognized() {
    if cfg!(windows) {
        for p in ["\\\\?\\C:\\x", "\\\\.\\NUL", "//?/C:/x", "\\??\\C:\\x"] {
            assert!(is_device_path(p), "{p:?}");
        }
    }
    for p in ["a", "C:\\x", "\\\\server\\share", "ab"] {
        assert!(!is_device_path(p), "{p:?}");
    }
}

#[test]
fn within_and_relative() {
    let root = if cfg!(windows) {
        "C:\\work\\proj"
    } else {
        "/work/proj"
    };
    let inside = format!("{root}{SEP}a{SEP}b");
    assert!(is_within(root, root));
    assert!(is_within(root, &inside));
    assert!(!is_within(root, &format!("{root}x")));
    assert_eq!(to_posix(&relative_to(root, &inside)), "a/b");
    if cfg!(windows) {
        // Windows names compare without case.
        assert!(is_within(root, "c:\\WORK\\Proj\\x"));
        assert!(!is_within(root, "D:\\work\\proj"));
    }
}

#[test]
fn lexical_join_keeps_dot_dot_for_later_checks() {
    let root = if cfg!(windows) { "C:\\r" } else { "/r" };
    let joined = join_lexical(root, "a/../../b");
    assert!(!is_within(
        root,
        &orchestra_platform::gopath::clean(NATIVE, &joined)
    ));
    assert_eq!(lexical_parts("a/./b//c"), ["a", "b", "c"]);
}
