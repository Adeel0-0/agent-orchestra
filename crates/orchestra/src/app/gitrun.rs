//! Go's `gitRun` and `gitError` (`internal/app/worktree.go`): a git command that may
//! change the repository, for worktrees and review actions.
//!
//! Agents can write any file in their worktree, so nothing git reads from there may
//! decide what git executes. Every such command disables hooks (`core.hooksPath` at the
//! null device), fsmonitor, pagers, prompts and submodule recursion. Commands in a
//! session's worktree also name the repository explicitly (see
//! [`super::worktree::SessionRepo`]).

use std::fmt;
use std::io::{ErrorKind, Read};
use std::path::Path;
use std::process::{Child, ChildStderr, ChildStdout, Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use orchestra_platform::find;

use super::ApiError;
use super::gitread::decode_replace;

/// Go's `gitTimeout`.
pub(crate) const GIT_TIMEOUT: Duration = Duration::from_secs(10);
/// Go's `gitWriteTimeout`.
pub(crate) const GIT_WRITE_TIMEOUT: Duration = Duration::from_secs(120);
/// Go's `gitOutputLimit`.
pub(crate) const GIT_OUTPUT_LIMIT: usize = 1024 * 1024;
/// How much of stderr is kept (Go: the stderr `capWriter`).
const STDERR_LIMIT: usize = 64 * 1024;
/// Go's `cmd.WaitDelay`.
const WAIT_DELAY: Duration = Duration::from_secs(2);
/// How often the exit is checked.
const POLL: Duration = Duration::from_millis(5);

/// Go's `os.DevNull`.
#[cfg(windows)]
const DEV_NULL: &str = "NUL";
#[cfg(not(windows))]
const DEV_NULL: &str = "/dev/null";

/// Why a git command failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum GitRunError {
    /// Go's explicit errors: a refused shim or a timeout (409), git not installed (400).
    Api(ApiError),
    /// Go's `gitError`: git ran and failed. The text is what the user needs to see.
    Failed(String),
}

impl fmt::Display for GitRunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Api(err) => err.fmt(f),
            Self::Failed(text) => f.write_str(text),
        }
    }
}

impl std::error::Error for GitRunError {}

impl From<GitRunError> for ApiError {
    /// A plain git failure is not an explicit error in Go: a logged 500.
    fn from(err: GitRunError) -> Self {
        match err {
            GitRunError::Api(err) => err,
            GitRunError::Failed(text) => Self::Internal(text),
        }
    }
}

/// Go's `gitError.Error`: the last line git printed on stderr, or `git <first
/// argument> failed: <reason>`, with credentials taken out of URLs.
pub(crate) fn git_error_text(args: &[&str], stderr: &str, reason: &str) -> String {
    let mut msg = last_line(stderr).to_owned();
    if msg.is_empty() {
        msg = format!(
            "git {} failed: {reason}",
            args.first().copied().unwrap_or("")
        );
    }
    hide_url_userinfo(&msg)
}

/// Go's `lastLine`: the last line that isn't blank, trimmed.
pub(crate) fn last_line(s: &str) -> &str {
    s.trim()
        .split('\n')
        .rev()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("")
}

/// Go's `urlUserinfo.ReplaceAllString(msg, "$1")` for the pattern
/// `([a-zA-Z][a-zA-Z0-9+.-]*://)[^/@\s]+@`: `scheme://user:pass@` becomes `scheme://`.
pub(crate) fn hide_url_userinfo(msg: &str) -> String {
    let b = msg.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match userinfo_at(b, i) {
            Ok((scheme_end, at)) => {
                out.extend_from_slice(&b[i..scheme_end]);
                i = at + 1;
            }
            Err(next) => {
                out.extend_from_slice(&b[i..next]);
                i = next;
            }
        }
    }
    // Only ASCII-bounded ranges were dropped, so the text is still UTF-8.
    String::from_utf8(out).unwrap_or_else(|err| String::from_utf8_lossy(err.as_bytes()).into())
}

/// A match of the pattern starting at `i`: the end of `scheme://` and the `@`. With no
/// match, where to look next: a match starting later inside the same run of scheme
/// characters would end at the same place and fail the same way, so the run is
/// skipped, which keeps the scan linear like Go's RE2.
fn userinfo_at(b: &[u8], i: usize) -> Result<(usize, usize), usize> {
    if !b[i].is_ascii_alphabetic() {
        return Err(i + 1);
    }
    let mut j = i + 1;
    while j < b.len() && (b[j].is_ascii_alphanumeric() || matches!(b[j], b'+' | b'.' | b'-')) {
        j += 1;
    }
    if !b[j..].starts_with(b"://") {
        return Err(j);
    }
    let scheme_end = j + 3;
    let mut k = scheme_end;
    // RE2's `\s` is `[\t\n\f\r ]`.
    while k < b.len() && !matches!(b[k], b'/' | b'@' | b'\t' | b'\n' | b'\x0c' | b'\r' | b' ') {
        k += 1;
    }
    if k > scheme_end && b.get(k) == Some(&b'@') {
        Ok((scheme_end, k))
    } else {
        Err(j)
    }
}

/// Go's `firstSubcommand`: the first argument that isn't an option.
fn first_subcommand<'a>(args: &[&'a str]) -> &'a str {
    args.iter()
        .copied()
        .find(|a| !a.starts_with('-'))
        .unwrap_or("command")
}

/// Go's `time.Duration.String` for a whole number of seconds (`10s`, `2m0s`, `1h0m0s`).
pub(crate) fn go_seconds(d: Duration) -> String {
    let s = d.as_secs();
    match (s / 3600, s / 60 % 60, s % 60) {
        (0, 0, sec) => format!("{sec}s"),
        (0, min, sec) => format!("{min}m{sec}s"),
        (h, min, sec) => format!("{h}h{min}m{sec}s"),
    }
}

/// Runs a git command that may change the repository (Go: `gitRun`): fsmonitor,
/// hooks, pagers and submodule recursion off, no prompts (`GIT_TERMINAL_PROMPT=0`,
/// `GIT_EDITOR=true`), output capped (the first 1 MiB and one byte are kept, as in
/// Go), `timeout` at most.
///
/// # Errors
///
/// [`GitRunError::Api`] with a conflict when cmd.exe would reinterpret the arguments
/// (Windows) or the time ran out, or `git is not installed`; [`GitRunError::Failed`]
/// when git failed.
pub(crate) fn git_run(cwd: &str, timeout: Duration, args: &[&str]) -> Result<String, GitRunError> {
    // Go's `context.WithTimeout` at the start. Go checks the context after `cmd.Run`,
    // so once this has passed the result is the timeout however git ended, and its
    // `Start` refuses a context that has already ended, so git never starts.
    let deadline = Instant::now().checked_add(timeout);
    let expired = || deadline.is_some_and(|d| Instant::now() >= d);
    let timed_out = || {
        GitRunError::Api(ApiError::Conflict(format!(
            "git {} timed out after {}",
            first_subcommand(args),
            go_seconds(timeout)
        )))
    };
    let hooks = format!("core.hooksPath={DEV_NULL}");
    let mut argv = vec![
        "-c",
        "core.fsmonitor=false",
        "-c",
        "safe.bareRepository=explicit",
        "-c",
        &hooks,
        "-c",
        "submodule.recurse=false",
        "--no-pager",
        "-C",
        cwd,
    ];
    argv.extend_from_slice(args);
    let Some(git) = find::resolve("git") else {
        if expired() {
            return Err(timed_out());
        }
        return Err(GitRunError::Api(ApiError::Request(
            "git is not installed".to_owned(),
        )));
    };
    if cfg!(windows) {
        find::check_shim_command(&git, "git", &argv)
            .map_err(|err| GitRunError::Api(ApiError::Conflict(err.to_string())))?;
    }
    if expired() {
        return Err(timed_out());
    }
    let left = deadline.map_or(timeout, |d| d.saturating_duration_since(Instant::now()));
    let ran = run(&Launch {
        program: &git,
        argv: &argv,
        cwd: None,
        env: &[("GIT_TERMINAL_PROMPT", "0"), ("GIT_EDITOR", "true")],
        stdout_limit: GIT_OUTPUT_LIMIT,
        timeout: left,
    });
    if expired() || ran.as_ref().is_ok_and(|ran| ran.timed_out) {
        return Err(timed_out());
    }
    let ran = ran.map_err(|err| GitRunError::Failed(git_error_text(args, "", &err)))?;
    match ran.failure {
        None => Ok(decode_replace(&ran.stdout)),
        Some(reason) => Err(GitRunError::Failed(git_error_text(
            args,
            &decode_replace(&ran.stderr),
            &reason,
        ))),
    }
}

/// What to run: a program found on `PATH`, with stdin empty.
pub(super) struct Launch<'a> {
    pub(super) program: &'a Path,
    pub(super) argv: &'a [&'a str],
    /// The folder to run in; `None` is this process's own.
    pub(super) cwd: Option<&'a str>,
    /// Variables added to this process's environment.
    pub(super) env: &'a [(&'a str, &'a str)],
    /// How much of stdout is kept (stderr keeps 64 KiB).
    pub(super) stdout_limit: usize,
    pub(super) timeout: Duration,
}

/// What one run produced.
pub(super) struct Ran {
    pub(super) stdout: Vec<u8>,
    pub(super) stderr: Vec<u8>,
    pub(super) timed_out: bool,
    /// Go's `cmd.Run` error text, when it failed.
    pub(super) failure: Option<String>,
}

/// Starts the program and waits for it, its timeout at most, keeping capped output.
/// The error is Go's text for a program that couldn't be started.
pub(super) fn run(launch: &Launch<'_>) -> Result<Ran, String> {
    let program = launch.program;
    let mut command = Command::new(program);
    if let Some(cwd) = launch.cwd {
        command.current_dir(cwd);
    }
    let mut child = command
        .args(launch.argv)
        .envs(launch.env.iter().copied())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| {
            // A NUL byte never reaches the system: Go's `EINVAL`.
            let reason = match err.raw_os_error() {
                None if err.kind() == ErrorKind::InvalidInput => "invalid argument".to_owned(),
                _ => crate::tools::goos::go_text(&err),
            };
            format!("fork/exec {}: {reason}", program.display())
        })?;
    let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else {
        let _ = child.kill();
        let _ = child.wait();
        return Err("the program has no output pipes".to_owned());
    };
    let (done, finished) = mpsc::channel();
    let out = keep(Pipe::Out(stdout), launch.stdout_limit, done.clone());
    let err = keep(Pipe::Err(stderr), STDERR_LIMIT, done);
    let (status, timed_out) = wait(&mut child, launch.timeout);
    // Go's Wait fails when output stays open past WaitDelay.
    let deadline = Instant::now() + WAIT_DELAY;
    let mut closed = 0;
    while closed < 2 {
        let left = deadline.saturating_duration_since(Instant::now());
        if finished.recv_timeout(left).is_err() {
            break;
        }
        closed += 1;
    }
    let take = |kept: &Arc<Mutex<Vec<u8>>>| {
        std::mem::take(&mut *kept.lock().unwrap_or_else(PoisonError::into_inner))
    };
    let failure = match status {
        _ if timed_out => Some("signal: killed".to_owned()),
        Some(status) if !status.success() => Some(exit_text(status)),
        None => Some("wait failed".to_owned()),
        Some(_) if closed < 2 => Some("exec: WaitDelay expired before I/O complete".to_owned()),
        Some(_) => None,
    };
    Ok(Ran {
        stdout: take(&out),
        stderr: take(&err),
        timed_out,
        failure,
    })
}

enum Pipe {
    Out(ChildStdout),
    Err(ChildStderr),
}

impl Read for Pipe {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Self::Out(p) => p.read(buf),
            Self::Err(p) => p.read(buf),
        }
    }
}

/// Go's `capWriter`: keeps the first `limit + 1` bytes as they arrive and keeps
/// draining, so the program never blocks. Sends on `done` when the pipe closes.
fn keep(mut pipe: Pipe, limit: usize, done: mpsc::Sender<()>) -> Arc<Mutex<Vec<u8>>> {
    let kept = Arc::new(Mutex::new(Vec::new()));
    let into = Arc::clone(&kept);
    // If a grandchild holds the pipe open, this thread stays blocked until it closes
    // it; the run itself stops waiting after WAIT_DELAY, as Go's does.
    std::thread::spawn(move || {
        let mut chunk = [0_u8; 8192];
        while let Ok(n @ 1..) = pipe.read(&mut chunk) {
            let mut kept = into.lock().unwrap_or_else(PoisonError::into_inner);
            let room = (limit + 1).saturating_sub(kept.len()).min(n);
            kept.extend_from_slice(&chunk[..room]);
        }
        let _ = done.send(());
    });
    kept
}

/// Waits for the program, killing it when the time runs out: its status, and whether
/// the time ran out.
fn wait(child: &mut Child, timeout: Duration) -> (Option<ExitStatus>, bool) {
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return (Some(status), false),
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                return (child.wait().ok(), true);
            }
            Ok(None) => std::thread::sleep(POLL),
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return (None, false);
            }
        }
    }
}

/// Go's `ExitError.Error`.
fn exit_text(status: ExitStatus) -> String {
    if let Some(code) = status.code() {
        return format!("exit status {code}");
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            let name = match signal {
                2 => "interrupt".to_owned(),
                6 => "aborted".to_owned(),
                9 => "killed".to_owned(),
                11 => "segmentation fault".to_owned(),
                15 => "terminated".to_owned(),
                n => format!("signal {n}"),
            };
            return format!("signal: {name}");
        }
    }
    status.to_string()
}

#[cfg(test)]
#[path = "gitrun_tests.rs"]
mod tests;
