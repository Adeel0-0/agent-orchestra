//! Each test names the Go test in `internal/tools/fs_test.go` it matches. Extra
//! confinement tests use messages Go 1.27 gave on Windows for the same calls (measured
//! with `tests/parity/tooltool`); the comparison suite checks them against Go too.

use super::*;
use crate::tools::Arg;
use crate::tools::goos::{self, go_text};
use crate::tools::test_support::{TempDir, json_args, on_small_stack, skip_or_fail, str_args};

fn new_tools() -> (FileTools, TempDir) {
    let dir = TempDir::new();
    let ft = FileTools::new(&dir.0, 0).unwrap();
    (ft, dir)
}

fn must(ft: &FileTools, name: &str, args: &Args) -> ToolResult {
    ft.execute(name, args)
        .unwrap_or_else(|err| panic!("{name} {args:?}: {err}"))
}

fn fails(ft: &FileTools, name: &str, args: &Args) -> String {
    match ft.execute(name, args) {
        Ok(r) => panic!("{name} {args:?} succeeded: {r:?}"),
        Err(err) => err.to_string(),
    }
}

/// Go: `TestWriteReadEditAndFind`.
#[test]
fn write_read_edit_and_find() {
    let (ft, _dir) = new_tools();
    must(
        &ft,
        "write_file",
        &str_args(&[("path", "src/a.py"), ("content", "hello\nhello again\n")]),
    );
    must(
        &ft,
        "edit_file",
        &str_args(&[
            ("path", "src/a.py"),
            ("old", "hello again"),
            ("new", "goodbye"),
        ]),
    );
    assert_eq!(
        must(&ft, "read_file", &str_args(&[("path", "src/a.py")])).output,
        "hello\ngoodbye\n"
    );
    assert_eq!(
        must(&ft, "glob", &str_args(&[("pattern", "**/*.py")])).output,
        "src/a.py"
    );
    assert_eq!(
        must(&ft, "grep", &str_args(&[("pattern", "goodbye")])).output,
        "src/a.py:2:goodbye"
    );
    assert_eq!(must(&ft, "list_dir", &Args::new()).output, "src/");
}

/// Go: `TestWriteReportsAddThenUpdate`.
#[test]
fn write_reports_add_then_update() {
    let (ft, _dir) = new_tools();
    let r = must(
        &ft,
        "write_file",
        &str_args(&[("path", "dir/x.txt"), ("content", "1")]),
    );
    assert_eq!(
        (r.path.as_str(), r.kind.as_str(), r.output.as_str()),
        ("dir/x.txt", "add", "File written.")
    );
    let r = must(
        &ft,
        "write_file",
        &str_args(&[("path", "dir/x.txt"), ("content", "2")]),
    );
    assert_eq!(r.kind, "update");
}

/// Go: `TestAmbiguousEditChangesNothing`.
#[test]
fn ambiguous_edit_changes_nothing() {
    let (ft, dir) = new_tools();
    dir.write("a.txt", "same same");
    let err = fails(
        &ft,
        "edit_file",
        &str_args(&[("path", "a.txt"), ("old", "same"), ("new", "x")]),
    );
    assert_eq!(
        err,
        "edit_file requires exactly one non-empty match; file unchanged"
    );
    assert_eq!(dir.read("a.txt"), "same same");
}

/// Go: `TestGlobStarIsOneSegmentAndDoubleStarIncludesRoot`.
#[test]
fn glob_star_is_one_segment_and_double_star_includes_root() {
    let (ft, dir) = new_tools();
    dir.write("main.py", "root");
    dir.write("src/a.py", "nested");
    assert_eq!(
        must(&ft, "glob", &str_args(&[("pattern", "*.py")])).output,
        "main.py"
    );
    assert_eq!(
        must(&ft, "glob", &str_args(&[("pattern", "**/*.py")])).output,
        "main.py\nsrc/a.py"
    );
    assert_eq!(
        fails(&ft, "glob", &str_args(&[("pattern", "../*.py")])),
        "glob pattern must stay inside the project"
    );
}

/// Go: `TestSearchCapIsVisibleEvenWithoutMatches`.
#[test]
fn search_cap_is_visible_even_without_matches() {
    let dir = TempDir::new();
    for i in 0..3 {
        dir.write(&format!("{i}.txt"), "nothing");
    }
    let ft = FileTools::new(&dir.0, 2).unwrap();
    for (tool, pattern) in [("glob", "*.py"), ("grep", "no match")] {
        assert_eq!(
            must(&ft, tool, &str_args(&[("pattern", pattern)])).output,
            "[scan truncated after 2 files; narrow the search path]",
            "{tool}"
        );
    }
}

/// Go: `TestTraversalAndAbsoluteEscapeAreRejected`, plus drive-relative, rooted and UNC
/// forms.
#[test]
fn traversal_and_absolute_escape_are_rejected() {
    let (ft, dir) = new_tools();
    let parent = gopath::dir(NATIVE, &dir.0);
    let outside = gopath::join(NATIVE, &parent, "outside.txt");
    let mut paths = vec![
        "../outside.txt".to_owned(),
        outside.clone(),
        "a/../../outside.txt".to_owned(),
    ];
    if WINDOWS {
        let drive = gopath::volume_name(NATIVE, &dir.0);
        paths.extend([
            "\\outside.txt".to_owned(),
            // A drive-relative path on another drive. On the root's own drive it stays
            // inside, like pathlib's join (measured with Go).
            format!(
                "{}outside.txt",
                if drive.eq_ignore_ascii_case("C:") {
                    "D:"
                } else {
                    "C:"
                }
            ),
            "\\\\server\\share\\x".to_owned(),
            "sub\\..\\..\\outside.txt".to_owned(),
        ]);
    }
    for p in &paths {
        let err = fails(
            &ft,
            "write_file",
            &str_args(&[("path", p), ("content", "bad")]),
        );
        assert_eq!(err, "Path leaves the project root", "{p}");
    }
    assert!(
        fs::metadata(&outside).is_err(),
        "file written outside the project"
    );
}

#[test]
fn empty_and_nul_paths_are_refused() {
    let (ft, _dir) = new_tools();
    for p in ["", "a\0b"] {
        assert_eq!(
            fails(&ft, "read_file", &str_args(&[("path", p)])),
            "path must be a non-empty string"
        );
    }
}

/// Go: `TestWritesCannotModifyGitOrOrchestraMetadata`.
#[test]
fn writes_cannot_modify_git_or_orchestra_metadata() {
    let (ft, dir) = new_tools();
    for sub in [".git", ".orchestra", "nested/.git"] {
        let rel = format!("{sub}/config");
        dir.write(&rel, "original");
        let target = dir.join(&rel);
        for (tool, extra) in [
            ("write_file", vec![("content", "bad")]),
            ("edit_file", vec![("old", "original"), ("new", "bad")]),
        ] {
            let mut args = str_args(&extra);
            args.insert("path".to_owned(), Arg::String(target.clone()));
            assert_eq!(
                fails(&ft, tool, &args),
                "Writes to .git and .orchestra metadata are forbidden"
            );
            assert_eq!(dir.read(&rel), "original");
        }
    }
    let mut variants = vec![
        ".git/hooks/pre-commit",
        ".GIT/x",
        "a/../.git/x",
        ".Orchestra/x",
    ];
    if WINDOWS {
        variants.extend([".git./x", ".git /x", ".git. ./x"]);
    }
    for v in variants {
        assert_eq!(
            fails(
                &ft,
                "write_file",
                &str_args(&[("path", v), ("content", "bad")])
            ),
            "Writes to .git and .orchestra metadata are forbidden",
            "{v}"
        );
    }
    // Reading metadata is allowed.
    assert_eq!(
        must(&ft, "read_file", &str_args(&[("path", ".git/config")])).output,
        "original"
    );
}

/// Go: `TestHardlinkAliasCannotModifyProtectedMetadata`.
#[test]
fn hardlink_alias_cannot_modify_protected_metadata() {
    let (ft, dir) = new_tools();
    dir.write(".git/config", "original");
    if fs::hard_link(dir.join(".git/config"), dir.join("ordinary.txt")).is_err() {
        skip_or_fail("filesystem does not support hardlinks");
        return;
    }
    for (tool, extra) in [
        ("write_file", vec![("content", "bad")]),
        ("edit_file", vec![("old", "original"), ("new", "bad")]),
    ] {
        let mut args = str_args(&extra);
        args.insert("path".to_owned(), Arg::String("ordinary.txt".to_owned()));
        assert_eq!(
            fails(&ft, tool, &args),
            "Writes to hardlinked files are forbidden; the target may alias protected metadata"
        );
        assert_eq!(dir.read(".git/config"), "original");
    }
    // A hard link may still be read.
    assert_eq!(
        must(&ft, "read_file", &str_args(&[("path", "ordinary.txt")])).output,
        "original"
    );
}

/// Go: `TestReadFileLineRanges`.
#[test]
fn read_file_line_ranges() {
    let (ft, dir) = new_tools();
    let text: String = (0..8000).map(|i| format!("line-{i:05}\n")).collect();
    dir.write("large.py", &text);
    let got = must(
        &ft,
        "read_file",
        &json_args(r#"{"path":"large.py","offset":7000,"limit":3}"#),
    )
    .output;
    assert_eq!(
        got,
        "line-07000\nline-07001\nline-07002\n\n[lines 7001-7003 of 8000; 997 lines remain; next offset: 7003]"
    );
    for bad in [
        r#"{"offset":-1}"#,
        r#"{"limit":0}"#,
        r#"{"offset":true}"#,
        r#"{"limit":2.5}"#,
        r#"{"limit":2001}"#,
        r#"{"limit":"3"}"#,
    ] {
        let mut args = json_args(bad);
        args.insert("path".to_owned(), Arg::String("large.py".to_owned()));
        assert_eq!(
            fails(&ft, "read_file", &args),
            "offset must be a non-negative line index; limit must be 1 to 2000 lines",
            "{bad}"
        );
    }
}

/// Measured with Go: a range past the end, the first lines by default and a file read
/// whole when no range is given.
#[test]
fn read_file_ranges_at_the_edges() {
    let (ft, dir) = new_tools();
    dir.write("two", "a\nb\n");
    let read = |json: &str| must(&ft, "read_file", &json_args(json)).output;
    assert_eq!(
        read(r#"{"path":"two","offset":1}"#),
        "b\n\n[lines 2-2 of 2; 0 lines remain; next offset: 2]"
    );
    assert_eq!(
        read(r#"{"path":"two","offset":5}"#),
        "\n[lines 2-2 of 2; 0 lines remain; next offset: 2]"
    );
    assert_eq!(read(r#"{"path":"two"}"#), "a\nb\n");
    let many: String = (0..250).map(|i| format!("{i}\n")).collect();
    dir.write("many", &many);
    assert!(
        read(r#"{"path":"many"}"#)
            .ends_with("\n[lines 1-200 of 250; 50 lines remain; next offset: 200]")
    );
}

/// Go: `TestSymlinkEscapeIsNotReadOrSearched`.
#[test]
fn symlink_escape_is_not_read_or_searched() {
    let (ft, dir) = new_tools();
    let outside = TempDir::new();
    outside.write("secret.txt", "secret");
    if symlink_dir(&outside.0, &dir.join("link")).is_err() {
        skip_or_fail("creating symlinks requires permission on this machine");
        return;
    }
    assert_eq!(
        fails(&ft, "read_file", &str_args(&[("path", "link/secret.txt")])),
        "Path leaves the project root"
    );
    assert!(
        !must(&ft, "grep", &str_args(&[("pattern", "secret")]))
            .output
            .contains("secret")
    );
}

/// Go: `TestDanglingSymlinkCannotWriteOutside`.
#[test]
fn dangling_symlink_cannot_write_outside() {
    let (ft, dir) = new_tools();
    let outside = TempDir::new();
    let target = outside.join("new.txt");
    if symlink_file(&target, &dir.join("dangling")).is_err() {
        skip_or_fail("creating symlinks requires permission on this machine");
        return;
    }
    assert_eq!(
        fails(
            &ft,
            "write_file",
            &str_args(&[("path", "dangling"), ("content", "x")])
        ),
        "Path leaves the project root"
    );
    assert!(
        fs::metadata(&target).is_err(),
        "file created outside the project"
    );
}

/// A link inside the project to a file inside it may be read and written.
#[test]
fn symlink_inside_the_project_is_followed() {
    let (ft, dir) = new_tools();
    dir.write("real.txt", "inside");
    if symlink_file(&dir.join("real.txt"), &dir.join("alias.txt")).is_err() {
        skip_or_fail("creating symlinks requires permission on this machine");
        return;
    }
    assert_eq!(
        must(&ft, "read_file", &str_args(&[("path", "alias.txt")])).output,
        "inside"
    );
    let r = must(
        &ft,
        "write_file",
        &str_args(&[("path", "alias.txt"), ("content", "new")]),
    );
    assert_eq!(r.path, "real.txt");
    assert_eq!(dir.read("real.txt"), "new");
    // glob and grep skip links.
    assert_eq!(
        must(&ft, "glob", &str_args(&[("pattern", "*.txt")])).output,
        "real.txt"
    );
}

#[cfg(unix)]
fn symlink_dir(target: &str, link: &str) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(unix)]
fn symlink_file(target: &str, link: &str) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(windows)]
fn symlink_dir(target: &str, link: &str) -> std::io::Result<()> {
    std::os::windows::fs::symlink_dir(target, link)
}

#[cfg(windows)]
fn symlink_file(target: &str, link: &str) -> std::io::Result<()> {
    std::os::windows::fs::symlink_file(target, link)
}

/// Go: `TestBadArgumentsAndLargeReadsAreBounded`.
#[test]
fn bad_arguments_and_large_reads_are_bounded() {
    let (ft, dir) = new_tools();
    dir.write("large", &"x".repeat(20000));
    let got = must(&ft, "read_file", &str_args(&[("path", "large")])).output;
    assert_eq!(
        got,
        format!(
            "{}\n[output truncated]\n[line 1 exceeds output cap; use an approved command to inspect the long line]",
            "x".repeat(OUTPUT_LIMIT - 200)
        )
    );
    assert_eq!(
        fails(&ft, "read_file", &json_args(r#"{"path": 4}"#)),
        "path must be a string"
    );
    assert_eq!(
        fails(
            &ft,
            "edit_file",
            &str_args(&[("path", "large"), ("old", ""), ("new", "x")])
        ),
        "edit_file requires exactly one non-empty match; file unchanged"
    );
    assert_eq!(fails(&ft, "unknown", &Args::new()), "Unknown tool: unknown");
    assert_eq!(
        fails(&ft, "write_file", &str_args(&[("path", "w")])),
        "content must be a string"
    );
}

/// Go: `TestBinaryAndOversizeFilesAreRefused`.
#[test]
fn binary_and_oversize_files_are_refused() {
    let (ft, dir) = new_tools();
    dir.write("bin", "a\0b");
    dir.write("huge", &"x".repeat(FILE_LIMIT + 1));
    fs::write(dir.join("latin1"), b"caf\xe9").unwrap();
    assert_eq!(
        fails(&ft, "read_file", &str_args(&[("path", "bin")])),
        "Binary files are not supported"
    );
    assert_eq!(
        fails(&ft, "read_file", &str_args(&[("path", "huge")])),
        "File exceeds 1 MiB text-tool limit"
    );
    assert_eq!(
        fails(&ft, "read_file", &str_args(&[("path", "latin1")])),
        "'utf-8' codec can't decode the file: invalid UTF-8"
    );
    let big = "x".repeat(FILE_LIMIT + 1);
    assert_eq!(
        fails(
            &ft,
            "write_file",
            &str_args(&[("path", "w"), ("content", &big)])
        ),
        "Write exceeds 1 MiB text-tool limit"
    );
    assert!(fs::metadata(dir.join("w")).is_err());
}

/// Go: `TestWindowsDevicesAndStreamPathsAreRefused`, plus the extended forms.
#[cfg(windows)]
#[test]
fn windows_devices_and_stream_paths_are_refused() {
    let (ft, dir) = new_tools();
    for (p, want) in [
        ("NUL", "Reserved Windows path"),
        ("NUL.txt", "Reserved Windows path"),
        ("sub/COM1", "Reserved Windows path"),
        ("con .log", "Reserved Windows path"),
        (
            "a.txt:secret",
            "Device paths and alternate streams are not supported",
        ),
        (
            "a.txt:secret:$DATA",
            "Device paths and alternate streams are not supported",
        ),
        (
            "\\\\?\\C:\\x",
            "Device paths and alternate streams are not supported",
        ),
        (
            "\\\\.\\NUL",
            "Device paths and alternate streams are not supported",
        ),
        (
            "\\??\\C:\\x",
            "Device paths and alternate streams are not supported",
        ),
        (
            "//?/C:/x",
            "Device paths and alternate streams are not supported",
        ),
    ] {
        assert_eq!(
            fails(
                &ft,
                "write_file",
                &str_args(&[("path", p), ("content", "bad")])
            ),
            want,
            "{p}"
        );
    }
    assert_eq!(
        fs::read_dir(&dir.0).unwrap().count(),
        0,
        "something was written"
    );
}

/// Names Windows treats as the same file read the same file (measured with Go).
#[cfg(windows)]
#[test]
fn windows_aliases_of_a_file_resolve_to_it() {
    let (ft, dir) = new_tools();
    dir.write("a.txt", "x");
    for p in ["a.txt::$DATA", "A.TXT", "a.txt.", "a.txt ", "sub/../a.txt"] {
        assert_eq!(
            must(&ft, "read_file", &str_args(&[("path", p)])).output,
            "x",
            "{p}"
        );
    }
    // Trailing dots and spaces are dropped by Windows when writing too.
    let r = must(
        &ft,
        "write_file",
        &str_args(&[("path", "new. "), ("content", "y")]),
    );
    assert_eq!((r.path.as_str(), r.kind.as_str()), ("new", "add"));
    assert_eq!(dir.read("new"), "y");
}

/// An 8.3 short name resolves to the long name, so it can't hide `.orchestra`.
#[cfg(windows)]
#[test]
fn windows_short_names_resolve_to_long_names() {
    let (ft, dir) = new_tools();
    dir.write(".orchestra/state.json", "original");
    dir.write("longfilename-inside.txt", "long");
    let Some(short) = short_name(&dir.join(".orchestra")) else {
        skip_or_fail("8.3 names are off on this volume");
        return;
    };
    let rel = format!("{short}/state.json");
    assert_eq!(
        fails(
            &ft,
            "write_file",
            &str_args(&[("path", &rel), ("content", "bad")])
        ),
        "Writes to .git and .orchestra metadata are forbidden"
    );
    assert_eq!(dir.read(".orchestra/state.json"), "original");
    if let Some(short) = short_name(&dir.join("longfilename-inside.txt")) {
        let r = must(
            &ft,
            "write_file",
            &str_args(&[("path", &short), ("content", "new")]),
        );
        assert_eq!(r.path, "longfilename-inside.txt");
    }
}

/// The 8.3 name of `p` from `cmd /c for %I in (p) do @echo %~snxI`, if it has one.
#[cfg(windows)]
fn short_name(p: &str) -> Option<String> {
    use std::os::windows::process::CommandExt as _;
    let out = std::process::Command::new("cmd.exe")
        .raw_arg(format!("/c for %I in (\"{p}\") do @echo %~snxI"))
        .output()
        .ok()?;
    let name = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    let long = gopath::base(NATIVE, p);
    (!name.is_empty() && !name.eq_ignore_ascii_case(&long)).then_some(name)
}

/// Go: `TestJunctionEscapeIsRefusedWithoutSymlinkPrivileges`.
#[cfg(windows)]
#[test]
fn junction_escape_is_refused_without_symlink_privileges() {
    use crate::tools::test_support::mklink_j;
    let (ft, dir) = new_tools();
    let outside = TempDir::new();
    outside.write("secret.txt", "secret");
    mklink_j(&dir.join("junction"), &outside.0);
    for (tool, extra) in [
        ("read_file", vec![]),
        ("write_file", vec![("content", "x")]),
    ] {
        let path = if tool == "read_file" {
            "junction/secret.txt"
        } else {
            "junction/new.txt"
        };
        let mut args = str_args(&extra);
        args.insert("path".to_owned(), Arg::String(path.to_owned()));
        assert_eq!(fails(&ft, tool, &args), "Path leaves the project root");
    }
    assert_eq!(
        must(&ft, "grep", &str_args(&[("pattern", "secret")])).output,
        ""
    );
    assert_eq!(
        must(&ft, "glob", &str_args(&[("pattern", "**/*.txt")])).output,
        ""
    );
    assert_eq!(must(&ft, "list_dir", &Args::new()).output, "junction/");
    assert!(fs::metadata(outside.join("new.txt")).is_err());
}

/// Go: `TestDanglingJunctionsCannotRedirectWritesOutside`.
#[cfg(windows)]
#[test]
fn dangling_junctions_cannot_redirect_writes_outside() {
    use crate::tools::test_support::mklink_j;
    let (ft, dir) = new_tools();
    let outside = TempDir::new();
    mklink_j(&dir.join("dangling"), &outside.join("missing"));
    mklink_j(&dir.join("b"), &outside.0);
    mklink_j(&dir.join("a"), &dir.join("b/c"));
    for p in ["dangling/x.txt", "a/x.txt", "a"] {
        assert_eq!(
            fails(
                &ft,
                "write_file",
                &str_args(&[("path", p), ("content", "x")])
            ),
            "Path leaves the project root",
            "{p}"
        );
    }
    assert_eq!(fs::read_dir(&outside.0).unwrap().count(), 0);
}

/// A junction to a folder inside the project is followed for reads and writes, but
/// glob and grep don't walk into it.
#[cfg(windows)]
#[test]
fn junction_inside_the_project_is_followed_but_not_walked() {
    use crate::tools::test_support::mklink_j;
    let (ft, dir) = new_tools();
    dir.write("real/a.txt", "inside");
    mklink_j(&dir.join("j"), &dir.join("real"));
    assert_eq!(
        must(&ft, "read_file", &str_args(&[("path", "j/a.txt")])).output,
        "inside"
    );
    let r = must(
        &ft,
        "write_file",
        &str_args(&[("path", "j/b.txt"), ("content", "x")]),
    );
    assert_eq!(r.path, "real/b.txt");
    assert_eq!(
        must(&ft, "glob", &str_args(&[("pattern", "**/*.txt")])).output,
        "real/a.txt\nreal/b.txt"
    );
    // A junction into .git is protected like .git.
    dir.write(".git/config", "original");
    mklink_j(&dir.join("g"), &dir.join(".git"));
    assert_eq!(
        fails(
            &ft,
            "write_file",
            &str_args(&[("path", "g/config"), ("content", "bad")])
        ),
        "Writes to .git and .orchestra metadata are forbidden"
    );
}

/// Measured Go texts for system errors on Windows.
#[cfg(windows)]
#[test]
fn system_errors_use_gos_text() {
    let (ft, dir) = new_tools();
    dir.write("a.txt", "x");
    std::fs::create_dir(dir.join("sub")).unwrap();
    let p = |rel: &str| dir.join(rel);
    assert_eq!(
        fails(&ft, "read_file", &str_args(&[("path", "sub")])),
        format!("read {}: Incorrect function.", p("sub"))
    );
    assert_eq!(
        fails(&ft, "read_file", &str_args(&[("path", "missing")])),
        format!(
            "open {}: The system cannot find the file specified.",
            p("missing")
        )
    );
    assert_eq!(
        fails(&ft, "list_dir", &str_args(&[("path", "a.txt")])),
        format!(
            "readdir {}: The system cannot find the path specified.",
            p("a.txt")
        )
    );
    assert_eq!(
        fails(
            &ft,
            "write_file",
            &str_args(&[("path", "a.txt/x"), ("content", "y")])
        ),
        format!(
            "mkdir {}: The system cannot find the path specified.",
            p("a.txt")
        )
    );
    assert_eq!(
        fails(
            &ft,
            "write_file",
            &str_args(&[("path", "sub"), ("content", "y")])
        ),
        format!("open {}: is a directory", p("sub"))
    );
}

/// Go's texts for the same system errors on Linux and macOS, from Go's source: `read` of
/// a folder gives EISDIR, `ReadDir` of a file and `MkdirAll` under one give ENOTDIR,
/// with Go's lower-case messages and operation names.
#[cfg(unix)]
#[test]
fn system_errors_use_gos_text_on_unix() {
    let (ft, dir) = new_tools();
    dir.write("a.txt", "x");
    std::fs::create_dir(dir.join("sub")).unwrap();
    let p = |rel: &str| dir.join(rel);
    assert_eq!(
        fails(&ft, "read_file", &str_args(&[("path", "sub")])),
        format!("read {}: is a directory", p("sub"))
    );
    let readdir = if cfg!(target_os = "macos") {
        "fdopendir"
    } else {
        "readdirent"
    };
    assert_eq!(
        fails(&ft, "list_dir", &str_args(&[("path", "a.txt")])),
        format!("{readdir} {}: not a directory", p("a.txt"))
    );
    assert_eq!(
        fails(
            &ft,
            "write_file",
            &str_args(&[("path", "a.txt/x"), ("content", "y")])
        ),
        format!("mkdir {}: not a directory", p("a.txt"))
    );
}

/// A file swapped for a junction after `resolve` is a known gap shared with Go (see
/// `PORTING.md`): `resolve` itself must still see the swap when called again.
#[cfg(windows)]
#[test]
fn resolve_sees_a_swapped_junction() {
    use crate::tools::test_support::mklink_j;
    let (ft, dir) = new_tools();
    let outside = TempDir::new();
    std::fs::create_dir(dir.join("d")).unwrap();
    assert!(ft.resolve("d/x.txt", true).is_ok());
    std::fs::remove_dir(dir.join("d")).unwrap();
    mklink_j(&dir.join("d"), &outside.0);
    assert_eq!(
        ft.resolve("d/x.txt", true).unwrap_err().to_string(),
        "Path leaves the project root"
    );
}

#[test]
fn new_refuses_a_file_as_root() {
    let dir = TempDir::new();
    dir.write("f", "x");
    assert_eq!(
        FileTools::new(&dir.join("f"), 0).unwrap_err().to_string(),
        "Project root must be a directory"
    );
}

/// Many `**` parts in a glob can't overflow the stack (owner, 2026-12-11).
#[test]
fn deep_double_star_globs_do_not_overflow() {
    let patterns = vec!["**".to_owned(); 15_000];
    let parts = vec!["a".to_owned(); 50];
    assert!(on_small_stack(move || glob_matches(&parts, &patterns)));
    let mut patterns = vec!["**".to_owned(); 15_000];
    patterns.push("b".to_owned());
    let parts = vec!["a".to_owned(); 50];
    assert!(!on_small_stack(move || glob_matches(&parts, &patterns)));
}

/// Glob patterns are capped at 4 KiB (owner, 2026-12-11; Go has no cap).
#[test]
fn glob_patterns_are_capped() {
    let (ft, dir) = new_tools();
    dir.write("a.txt", "x");
    let at_cap = format!("**/{}", "*".repeat(GLOB_PATTERN_LIMIT - 3));
    assert_eq!(at_cap.len(), GLOB_PATTERN_LIMIT);
    assert_eq!(
        must(&ft, "glob", &str_args(&[("pattern", &at_cap)])).output,
        "a.txt"
    );
    let over = format!("{at_cap}*");
    assert_eq!(
        fails(&ft, "glob", &str_args(&[("pattern", &over)])),
        "Glob pattern exceeds 4 KiB limit"
    );
}

/// Paths are capped at 32 KiB (owner, 2026-12-11; Go has no cap).
#[test]
fn paths_are_capped() {
    let (ft, _dir) = new_tools();
    let over = "a/".repeat(PATH_LIMIT / 2) + "b";
    assert_eq!(
        fails(
            &ft,
            "write_file",
            &str_args(&[("path", &over), ("content", "x")])
        ),
        "Path exceeds 32 KiB limit"
    );
    let at_cap = "a".repeat(PATH_LIMIT);
    assert_ne!(
        fails(&ft, "read_file", &str_args(&[("path", &at_cap)])),
        "Path exceeds 32 KiB limit"
    );
}

/// `mkdir_all` of a path with many missing parts can't overflow the stack, and still
/// names the part Go names.
#[test]
fn mkdir_all_of_a_deep_path_does_not_overflow() {
    let dir = TempDir::new();
    dir.write("file.txt", "x");
    let deep = dir.join(&format!("file.txt/{}", "a/".repeat(10_000)));
    let err = on_small_stack(move || goos::mkdir_all(&deep).unwrap_err().to_string());
    let reason = go_text(&std::io::Error::from_raw_os_error(if WINDOWS {
        3
    } else {
        20
    }));
    assert_eq!(err, format!("mkdir {}: {reason}", dir.join("file.txt")));
    // Making many missing folders still works, from the top down.
    let made = dir.join(&"b/".repeat(200));
    let target = made.clone();
    on_small_stack(move || goos::mkdir_all(&target).unwrap());
    assert!(fs::metadata(&made).unwrap().is_dir());
}

/// Folders in [`walking_a_deep_tree_does_not_overflow`]: deep enough to overflow a
/// recursive walk on a 2 MiB stack in a debug build (1,000 did not; measured 2026-12-11),
/// and shallow enough to stay fast: every Windows path call costs time in the depth.
const DEEP_TREE: usize = 2_000;

/// A deep folder tree can't overflow the stack in glob and grep.
#[test]
fn walking_a_deep_tree_does_not_overflow() {
    let dir = TempDir::new();
    let mut p = dir.0.clone();
    for _ in 0..DEEP_TREE {
        p = gopath::join(NATIVE, &p, "a");
        fs::create_dir(&p).unwrap();
    }
    fs::write(gopath::join(NATIVE, &p, "x.txt"), "found").unwrap();
    let ft = FileTools::new(&dir.0, 0).unwrap();
    let out = on_small_stack(move || {
        ft.execute("grep", &str_args(&[("pattern", "found")]))
            .unwrap()
            .output
    });
    assert!(
        out.ends_with("/x.txt:1:found"),
        "{}",
        &out[out.len().saturating_sub(80)..]
    );
}
