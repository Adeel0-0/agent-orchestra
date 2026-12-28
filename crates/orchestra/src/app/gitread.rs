//! Go's `gitRead` (`internal/app/server.go`): a read-only git command for the server.

use std::io::Read;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use orchestra_platform::find;

use super::ApiError;
use crate::runner::Pauses;

/// Go's `gitTimeout`.
const GIT_TIMEOUT: Duration = Duration::from_secs(10);
/// Go's `cmd.WaitDelay`: how long output may stay open after git exits or is killed.
const WAIT_DELAY: Duration = Duration::from_secs(2);
/// How often the exit is checked.
const POLL: Duration = Duration::from_millis(5);

/// What git printed (cut at the limit), and whether it was cut.
pub(crate) struct GitOutput {
    pub text: String,
    /// Go's `truncated`: the output went past the limit, so git was killed.
    pub truncated: bool,
}

/// [`GitOutput`] as git's bytes, not decoded (Go's `gitReadRaw`).
pub(crate) struct GitBytes {
    pub bytes: Vec<u8>,
    pub truncated: bool,
}

/// Runs `git -c core.fsmonitor=false -c safe.bareRepository=explicit --no-pager
/// --no-optional-locks -C <cwd> <args>` as Go's `gitRead` does: stdin empty, stderr
/// discarded, output capped at `limit` bytes (git is killed past it), 10 seconds at
/// most. `Ok(None)` when git isn't found or fails.
///
/// # Errors
///
/// [`ApiError::Conflict`] when cmd.exe would reinterpret the arguments (Windows, Go's
/// `shimGuard`), [`ApiError::Request`] "Git inspection timed out", and
/// [`ApiError::Internal`] if git can't be started.
pub(crate) fn git_read(
    cwd: &str,
    limit: usize,
    args: &[&str],
) -> Result<Option<GitOutput>, ApiError> {
    Ok(git_read_raw(cwd, limit, args)?.map(|out| GitOutput {
        text: decode_replace(&out.bytes),
        truncated: out.truncated,
    }))
}

/// Go's `gitReadRaw`: [`git_read`] without decoding, so a file name that is not UTF-8
/// still names its file.
///
/// # Errors
///
/// As [`git_read`].
pub(crate) fn git_read_raw(
    cwd: &str,
    limit: usize,
    args: &[&str],
) -> Result<Option<GitBytes>, ApiError> {
    let Some(git) = find::resolve("git") else {
        return Ok(None);
    };
    let mut argv = vec![
        "-c",
        "core.fsmonitor=false",
        "-c",
        "safe.bareRepository=explicit",
        "--no-pager",
        "--no-optional-locks",
        "-C",
        cwd,
    ];
    argv.extend_from_slice(args);
    if cfg!(windows) {
        find::check_shim_command(&git, "git", &argv)
            .map_err(|err| ApiError::Conflict(err.to_string()))?;
    }
    run_capped(&git, &argv, limit, GIT_TIMEOUT)
}

/// The run itself: `program` with `argv`, stdin empty, stderr discarded, stdout
/// capped at `limit` bytes (the program is killed past it), `timeout` at most.
fn run_capped(
    program: &Path,
    argv: &[&str],
    limit: usize,
    timeout: Duration,
) -> Result<Option<GitBytes>, ApiError> {
    let git = program;
    let mut child = Command::new(git)
        .args(argv)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|err| ApiError::Internal(format!("fork/exec {}: {err}", git.display())))?;
    let Some(mut stdout) = child.stdout.take() else {
        return Err(ApiError::Internal("git has no output pipe".to_owned()));
    };
    let full = Arc::new(AtomicBool::new(false));
    // Go's `capWriter`: the bytes are kept as they arrive, so they are there even when
    // a grandchild keeps the pipe open after git is killed.
    let kept = Arc::new(Mutex::new(Vec::new()));
    let (done, output) = mpsc::channel();
    let (reader_full, reader_kept) = (Arc::clone(&full), Arc::clone(&kept));
    // If a grandchild holds the pipe open, this thread stays blocked in `read` until
    // it closes it; Go closes its end after `WaitDelay` (see `docs/rust/PORTING.md`).
    std::thread::spawn(move || {
        // Keep the first limit+1 bytes, and keep draining so git never blocks.
        let mut chunk = [0_u8; 8192];
        while let Ok(n @ 1..) = stdout.read(&mut chunk) {
            let mut kept = reader_kept.lock().unwrap_or_else(PoisonError::into_inner);
            let room = (limit + 1).saturating_sub(kept.len()).min(n);
            kept.extend_from_slice(&chunk[..room]);
            if kept.len() > limit {
                reader_full.store(true, Ordering::SeqCst);
            }
        }
        let _ = done.send(());
    });
    let (exited_ok, timed_out) = wait(&mut child, &full, timeout);
    // Go's Wait fails when output stays open past WaitDelay.
    let finished = output.recv_timeout(WAIT_DELAY).is_ok();
    let kept = kept.lock().unwrap_or_else(PoisonError::into_inner).clone();
    if full.load(Ordering::SeqCst) {
        return Ok(Some(GitBytes {
            bytes: kept[..limit.min(kept.len())].to_vec(),
            truncated: true,
        }));
    }
    if timed_out {
        return Err(ApiError::Request("Git inspection timed out".to_owned()));
    }
    Ok((finished && exited_ok).then_some(GitBytes {
        bytes: kept,
        truncated: false,
    }))
}

/// Waits for git, killing it past the limit or the time: whether it exited with 0,
/// and whether the time ran out.
fn wait(child: &mut Child, full: &AtomicBool, timeout: Duration) -> (bool, bool) {
    let deadline = Instant::now() + timeout;
    let mut pauses = Pauses::up_to(POLL);
    loop {
        if full.load(Ordering::SeqCst) {
            let _ = child.kill();
            return (child.wait().is_ok_and(|s| s.success()), false);
        }
        match child.try_wait() {
            Ok(Some(status)) => return (status.success(), false),
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return (false, true);
            }
            Ok(None) => std::thread::sleep(pauses.next()),
            // Kill and reap it, so it neither runs on nor stays a zombie.
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return (false, false);
            }
        }
    }
}

/// Go's `decodeReplace` (Python's `errors="replace"`): each byte that isn't part of
/// valid UTF-8 becomes one U+FFFD.
pub(crate) fn decode_replace(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    for chunk in bytes.utf8_chunks() {
        out.push_str(chunk.valid());
        out.extend(std::iter::repeat_n('\u{fffd}', chunk.invalid().len()));
    }
    out
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn each_bad_byte_is_replaced_like_go() {
        assert_eq!(
            decode_replace(b"a\xe2\x82b\xff"),
            "a\u{fffd}\u{fffd}b\u{fffd}"
        );
        assert_eq!(decode_replace("é".as_bytes()), "é");
    }

    /// A shell that prints more than the limit, then waits while a grandchild keeps
    /// its output open: Go keeps the capped bytes (its `capWriter`) even though the
    /// pipe stays open past `WaitDelay`.
    fn printer_that_lingers() -> (std::path::PathBuf, Vec<&'static str>) {
        if cfg!(windows) {
            let cmd = std::env::var_os("ComSpec").unwrap_or_else(|| "cmd.exe".into());
            (
                cmd.into(),
                vec![
                    "/d",
                    "/c",
                    "start /b ping -n 6 127.0.0.1& echo aaaaaaaaaaaa",
                ],
            )
        } else {
            (
                "/bin/sh".into(),
                vec!["-c", "sleep 6 & printf aaaaaaaaaaaa; wait"],
            )
        }
    }

    #[test]
    fn capped_output_is_kept_when_the_pipe_stays_open() {
        let (program, argv) = printer_that_lingers();
        let started = Instant::now();
        let out = run_capped(&program, &argv, 5, GIT_TIMEOUT)
            .unwrap()
            .expect("output");
        // What came first (the echo, or on Windows maybe ping's banner) is kept.
        assert_eq!(
            (out.bytes.len(), out.truncated),
            (5, true),
            "{:?}",
            out.bytes
        );
        assert!(
            started.elapsed() < Duration::from_secs(8),
            "{:?}",
            started.elapsed()
        );
    }

    #[test]
    fn a_short_timeout_is_go_s_timeout_error() {
        let (program, argv) = printer_that_lingers();
        let err = run_capped(&program, &argv, 1000, Duration::ZERO).err();
        assert!(
            matches!(&err, Some(ApiError::Request(text)) if text == "Git inspection timed out"),
            "{err:?}"
        );
    }

    /// Whether git is on `PATH`. When it isn't, the test says so by name, and fails
    /// on CI (`CI` set), where git must be there.
    pub(crate) fn have_git(test: &str) -> bool {
        if find::resolve("git").is_some() {
            return true;
        }
        assert!(
            std::env::var_os("CI").is_none(),
            "{test}: git is not on PATH"
        );
        eprintln!("SKIPPED {test}: git is not on PATH");
        false
    }

    #[test]
    fn real_git_output_is_capped_and_truncated() {
        if !have_git("real_git_output_is_capped_and_truncated") {
            return;
        }
        let dir = std::env::temp_dir();
        let out = git_read(&dir.to_string_lossy(), 7, &["--version"])
            .unwrap()
            .expect("output");
        assert_eq!((out.text.as_str(), out.truncated), ("git ver", true));
        let out = git_read(&dir.to_string_lossy(), 4096, &["--version"])
            .unwrap()
            .expect("output");
        assert!(out.text.starts_with("git version "), "{}", out.text);
        assert!(!out.truncated);
        // `help -a` prints far more than the limit; git is killed.
        let out = git_read(&dir.to_string_lossy(), 64, &["help", "-a"])
            .unwrap()
            .expect("output");
        assert_eq!((out.text.len(), out.truncated), (64, true));
    }

    #[test]
    fn real_git_in_a_missing_folder_gives_nothing() {
        if !have_git("real_git_in_a_missing_folder_gives_nothing") {
            return;
        }
        let missing = std::env::temp_dir().join("orchestra-no-such-folder-3c1");
        let out = git_read(&missing.to_string_lossy(), 128, &["rev-parse", "HEAD"]).unwrap();
        assert!(out.is_none());
    }

    #[test]
    fn a_missing_program_cannot_start() {
        let missing = std::env::temp_dir().join("orchestra-no-such-git-3c1.exe");
        let err = run_capped(&missing, &["--version"], 128, GIT_TIMEOUT).err();
        assert!(matches!(err, Some(ApiError::Internal(_))), "{err:?}");
    }
}
