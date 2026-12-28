//! Each test names the Go test in `internal/runner` (`shimguard_test.go`, PR #36) it
//! matches.
//!
//! Go's `shimDir` puts the folder on `PATH` so an injected `mk` is found. Here the
//! commands run in that folder, where cmd.exe looks first, so only the tests that need
//! a program found through `PATH` change it (in a child process: see `test_child`).

// Most tests here are Windows only; the helpers they share are unused elsewhere.
#![cfg_attr(
    not(windows),
    allow(dead_code, unused_imports, reason = "the shim tests run on Windows")
)]

use super::super::test_support::{TempDir, env, helper, serial};
use super::*;
use crate::test_child::{in_child, path_with};
use std::path::Path;

/// Go: `shimDir`. tool.cmd and tool.bat record that they ran and echo their arguments;
/// mk.cmd creates a marker. An injected "&mk" in an argument to tool.cmd would run it.
fn shim_dir(dir: &Path) {
    let tool = "@type nul > \"%~dp0ran.txt\"\r\n@echo %*\r\n@exit /b 0\r\n";
    for (name, body) in [
        ("tool.cmd", tool),
        ("tool.bat", tool),
        ("mk.cmd", "@type nul > \"%~dp0injected.txt\"\r\n"),
    ] {
        std::fs::write(dir.join(name), body).unwrap();
    }
}

/// Go: `assertRefusedWithoutStarting`.
fn assert_refused_without_starting(dir: &Path, name: &str, res: &RunResult) {
    assert!(
        !res.success && res.exit_code == -1,
        "{name:?}: unsafe argument was not refused: {res:?}"
    );
    assert!(
        res.stderr
            .contains("argument would be interpreted by cmd.exe"),
        "{name:?}: stderr {:?} does not name the refusal",
        res.stderr
    );
    for marker in ["ran.txt", "injected.txt"] {
        let path = dir.join(marker);
        assert!(
            !path.exists(),
            "{name:?}: {marker} exists: a process started"
        );
    }
}

fn text(path: &Path) -> String {
    path.to_str().unwrap().to_owned()
}

/// Go: `TestRunRefusesCmdMetacharactersInShimArguments`. Go sets the secret with
/// `t.Setenv`; here it goes in `Options::env`, which the command would inherit the same.
#[cfg(windows)]
#[test]
fn run_refuses_cmd_metacharacters_in_shim_arguments() {
    let _serial = serial();
    let temp = TempDir::new();
    shim_dir(&temp.0);
    let opts = Options {
        env: [("ORCH_GUARD_SECRET".to_owned(), "leaked-value".to_owned())].into(),
        ..Options::default()
    };
    for arg in [
        "x&mk",
        "%ORCH_GUARD_SECRET%",
        "a|mk",
        "a^b",
        "a\"b",
        "a!b",
        "a<b",
        "a>b",
    ] {
        for shim in ["tool.cmd", "TOOL.BAT"] {
            let res = Runner::new(&temp.text()).run(
                &Command::args([text(&temp.join(shim)), arg.to_owned()]),
                &opts,
            );
            assert_refused_without_starting(&temp.0, &format!("{shim} {arg}"), &res);
            assert!(
                !format!("{}{}", res.stdout, res.stderr).contains("leaked-value"),
                "{shim} {arg:?}: environment variable was expanded"
            );
        }
    }
}

/// npm installs agent CLIs as `.cmd` files that hand `%*` to a program. It must get exactly the
/// arguments Orchestra gave (Go: `TestNodeBehindAShimGetsTheArgumentsSent`).
#[cfg(windows)]
#[test]
fn the_program_behind_a_shim_gets_the_arguments_sent() {
    let _serial = serial();
    let temp = TempDir::new();
    let shim = temp.join("agent.cmd");
    std::fs::write(&shim, format!("@\"{}\" %*\r\n", helper())).unwrap();
    let opts = Options {
        env: env("args", None),
        ..Options::default()
    };
    for args in [
        &["plain", "words", "--flag"][..],
        &[""],
        &["a", "", "b"],
        &[" ", "a b", " lead", "trail "],
        &["\\", "dir\\", "a b\\", "a b\\\\", "x\\\\", "c:\\x y\\"],
        &["C:\\Program Files\\app", "a\\b\\\\c", "\\\\server\\share"],
        &["p=q", "--flag=1", "a,b", "a;b", "=", ",", ";"],
        &["a\tb", "café", "日本語", "*?", "*.txt"],
        &["(x)", "a)b", "it's", "a`b", "@at", "#hash", "~tilde"],
        &["$dollar", "+plus", "[x]", "{y}", "/flag", "-", "--", "."],
        &["https://example.com/a?b=c", "..\\x", "a:b"],
    ] {
        let mut command = vec![text(&shim)];
        command.extend(args.iter().map(|arg| (*arg).to_owned()));
        let res = Runner::new(&temp.text()).run(&Command::args(command), &opts);
        let want: Vec<String> = args.iter().map(|arg| format!("{arg:?}")).collect();
        let got: Vec<&str> = res.stdout.lines().collect();
        assert_eq!(got, want, "{res:?}");
    }
}

/// Go: `TestRunGuardSeesCmdShimsWithTrailingSpacesOrDots`.
#[cfg(windows)]
#[test]
fn run_guard_sees_cmd_shims_with_trailing_spaces_or_dots() {
    let _serial = serial();
    let temp = TempDir::new();
    shim_dir(&temp.0);
    for name in [
        "tool.cmd ",
        "tool.cmd.",
        "TOOL.CMD . .",
        "tool.bat  ",
        "tool.cmd\\.",
        "tool.cmd\\.\\.",
        "tool.cmd/./.",
        "tool.cmd .\\.",
    ] {
        // Joined by hand: a path join would clean the name.
        let res = Runner::new(&temp.text()).run(
            &Command::args([format!("{}\\{name}", temp.text()), "x&mk".to_owned()]),
            &Options::default(),
        );
        assert_refused_without_starting(&temp.0, name, &res);
    }
}

/// Go: `TestRunFindsShimOnPathAndRefusesUnsafeArgument`.
#[cfg(windows)]
#[test]
fn run_finds_shim_on_path_and_refuses_unsafe_argument() {
    let _serial = serial();
    let temp = TempDir::new();
    let Some(dir) = in_child(
        "runner::run::shimguard_tests::run_finds_shim_on_path_and_refuses_unsafe_argument",
        &temp.0,
        path_with(&temp.0),
    ) else {
        return;
    };
    shim_dir(&dir);
    let res = Runner::new(&text(&dir)).run(&Command::args(["tool", "x&mk"]), &Options::default());
    assert_refused_without_starting(&dir, "tool (PATH)", &res);
    // PATHEXT decides which of tool.bat and tool.cmd is found.
    assert!(
        res.stderr.contains("to tool.bat:") || res.stderr.contains("to tool.cmd:"),
        "refusal should name the opened file: {:?}",
        res.stderr
    );
}

/// Go: `TestRunScriptRefusesUnsafeArgumentToBatchScript`.
#[cfg(windows)]
#[test]
fn run_script_refuses_unsafe_argument_to_batch_script() {
    let _serial = serial();
    let temp = TempDir::new();
    shim_dir(&temp.0);
    let res =
        Runner::new(&temp.text()).run_script("tool.bat", &["x&mk".to_owned()], &Options::default());
    assert_refused_without_starting(&temp.0, "RunScript tool.bat", &res);
}

/// Go: `TestRunPassesPlainArgumentsToShims`.
#[cfg(windows)]
#[test]
fn run_passes_plain_arguments_to_shims() {
    let _serial = serial();
    let temp = TempDir::new();
    shim_dir(&temp.0);
    let lists: [&[&str]; 3] = [
        &["--version"],
        &["auth", "status"],
        &["hello", "a b", "x=y", "-c", "C:\\some\\path"],
    ];
    for args in lists {
        let argv = std::iter::once(text(&temp.join("tool.cmd")))
            .chain(args.iter().map(|arg| (*arg).to_owned()));
        let res = Runner::new(&temp.text()).run(&Command::args(argv), &Options::default());
        assert!(
            res.success && res.stdout.contains(args[0]),
            "{args:?}: plain arguments refused or lost: {res:?}"
        );
    }
    assert!(
        !temp.join("injected.txt").exists(),
        "a plain argument ran another command"
    );
}

/// Go: `TestRunPassesMetacharactersToNonShimPrograms`. The guard is only for cmd.exe:
/// arguments to a real program may contain anything.
#[test]
fn run_passes_metacharacters_to_non_shim_programs() {
    let _serial = serial();
    let res = Runner::new("").run(
        &Command::args([helper(), "a&b|c%PATH%\"d\"^!".to_owned()]),
        &Options {
            env: env("json", None),
            ..Options::default()
        },
    );
    assert!(
        res.success,
        "metacharacters refused for a non-shim program: {res:?}"
    );
}

/// Go: `TestRunRefusesShimWhosePathHasCmdMetacharacters`, without its part found
/// through `PATH` (the next test). The path is on the command line cmd.exe parses, so
/// "x&mk&y" would run mk.
#[cfg(windows)]
#[test]
fn run_refuses_shim_whose_path_has_cmd_metacharacters() {
    let _serial = serial();
    let temp = TempDir::new();
    shim_dir(&temp.0);
    let sub = temp.join("x&mk&y");
    std::fs::create_dir(&sub).unwrap();
    std::fs::write(sub.join("tool.cmd"), "@exit /b 0\r\n").unwrap();
    let injected = temp.join("injected.txt");
    let tool = text(&sub.join("tool.cmd"));
    for args in [vec![tool.clone()], vec![tool.clone(), "plain".to_owned()]] {
        let res = Runner::new(&temp.text()).run(&Command::args(args.clone()), &Options::default());
        assert!(
            !res.success
                && res.exit_code == -1
                && res
                    .stderr
                    .contains("its path would be interpreted by cmd.exe"),
            "{args:?}: not refused: {res:?}"
        );
        assert_eq!(
            res.stderr,
            format!(
                "refusing to run {}: its path would be interpreted by cmd.exe",
                orchestra_platform::go_quote(&tool)
            )
        );
        assert!(!injected.exists(), "{args:?}: injected command ran");
    }
    let Err(err) = start_stream_for_test(&tool) else {
        panic!("StartStream: not refused");
    };
    assert!(
        matches!(err, super::super::StartStreamError::UnsafeShimPath(_)),
        "StartStream: {err}"
    );
    assert!(!injected.exists(), "StartStream: injected command ran");
}

/// Go: `TestRunRefusesShimWhosePathHasCmdMetacharacters`, its part found through
/// `PATH`: `tool` resolves to `...\x&mk&y\tool.cmd`.
#[cfg(windows)]
#[test]
fn run_refuses_shim_on_path_whose_path_has_cmd_metacharacters() {
    let _serial = serial();
    let temp = TempDir::new();
    let Some(dir) = in_child(
        "runner::run::shimguard_tests::run_refuses_shim_on_path_whose_path_has_cmd_metacharacters",
        &temp.0,
        path_with(&temp.join("x&mk&y")),
    ) else {
        return;
    };
    let sub = dir.join("x&mk&y");
    std::fs::write(dir.join("mk.cmd"), "@type nul > \"%~dp0injected.txt\"\r\n").unwrap();
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::write(sub.join("tool.cmd"), "@exit /b 0\r\n").unwrap();
    let res = Runner::new(&text(&dir)).run(&Command::args(["tool"]), &Options::default());
    assert!(
        res.stderr
            .contains("its path would be interpreted by cmd.exe"),
        "tool on PATH: not refused: {res:?}"
    );
    assert!(
        !dir.join("injected.txt").exists(),
        "tool on PATH: injected command ran"
    );
}

#[cfg(windows)]
fn start_stream_for_test(
    tool: &str,
) -> Result<super::super::Process, super::super::StartStreamError> {
    super::super::start_stream(&[tool.to_owned()], &super::super::StreamOptions::default())
}
