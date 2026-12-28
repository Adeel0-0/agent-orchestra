//! Running a command to the end (Go: `Runner.Run` in `internal/runner/runner.go`).

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io;
use std::process::{Child, ExitStatus, Stdio};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use orchestra_platform::gopath::{self, Style};
use orchestra_platform::os_message;
use orchestra_platform::process::{self, Group, StartError};
use orchestra_platform::proctree;

use super::command::{self, Command, Options};
use super::{
    Buffer, Map, PIPE_GRACE, POLL_INTERVAL, Pauses, UNCONFIRMED, Unconfirmed, copy_to_buffer,
    exit_code, later,
};
use crate::core::config;
use crate::gojson::{self, Value};

/// The time limit when [`Options::timeout`] is zero (Go: `DefaultTimeout`, Python's
/// `timeout_seconds=300`).
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(300);

/// Event payloads keep only this much of stdout and stderr (Go: `payloadTailBytes`).
const PAYLOAD_TAIL_BYTES: usize = 64 * 1024;

/// How long a command is waited for once its time is up (Go: the `WaitDelay` and the
/// limit given to `waitBounded`).
const LIMITS: Limits = Limits {
    grace: PIPE_GRACE,
    bound: PIPE_GRACE.saturating_add(proctree::TIMEOUT),
};

/// The outcome of one run (Go: `Result`, Python's `ExecutionResult`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RunResult {
    /// The command as it was given.
    pub command: String,
    /// The exit code, or -1 if the command never finished normally. On Windows it is
    /// unsigned, as Go reports it.
    pub exit_code: i64,
    /// Everything the command printed on stdout.
    pub stdout: String,
    /// What it printed on stderr, or why it failed.
    pub stderr: String,
    /// How long the run took, rounded to milliseconds.
    pub duration_seconds: f64,
    /// Whether it exited with 0 and everything it started was confirmed stopped.
    pub success: bool,
    /// The JSON object found in stdout (see [`extract_json`]).
    pub parsed_json: Option<Map>,
    /// Set when it couldn't be confirmed that the command and everything it started have
    /// stopped. `success` is then false whatever the exit code.
    pub cleanup: Option<Unconfirmed>,
}

impl RunResult {
    /// The event form of the result (Go: `Payload`, Python's `to_dict`), with stdout and
    /// stderr cut to their last 64 KB so a noisy command can't bloat `events.jsonl`.
    #[must_use]
    pub fn payload(&self) -> Map {
        let parsed = match &self.parsed_json {
            Some(object) => Value::Object(object.clone()),
            None => Value::Null,
        };
        #[expect(clippy::cast_precision_loss, reason = "Go's encoder writes an int")]
        let exit_code = self.exit_code as f64;
        BTreeMap::from([
            ("command".to_owned(), Value::String(self.command.clone())),
            ("exit_code".to_owned(), Value::Number(exit_code)),
            (
                "stdout".to_owned(),
                Value::String(tail(&self.stdout, PAYLOAD_TAIL_BYTES).to_owned()),
            ),
            (
                "stderr".to_owned(),
                Value::String(tail(&self.stderr, PAYLOAD_TAIL_BYTES).to_owned()),
            ),
            (
                "duration_seconds".to_owned(),
                Value::Number(self.duration_seconds),
            ),
            ("success".to_owned(), Value::Bool(self.success)),
            ("parsed_json".to_owned(), parsed),
        ])
    }
}

/// The last `max` bytes of `s`, moved forward so no character is split (Go: `tail`).
fn tail(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut cut = s.len() - max;
    while !s.is_char_boundary(cut) {
        cut += 1;
    }
    &s[cut..]
}

/// The type of [`Runner`]'s test hook (Go: the `confirm` field).
#[cfg(test)]
type ConfirmHook = fn(&Group, Duration) -> Result<(), Unconfirmed>;

/// Runs commands in [`Runner::default_cwd`] unless [`Options::cwd`] says otherwise (Go:
/// `Runner`).
#[derive(Debug, Clone)]
pub struct Runner {
    /// The folder commands run in, as an absolute path.
    pub default_cwd: String,
    /// Replaces `Group::confirm_stopped` in tests.
    #[cfg(test)]
    pub(super) confirm: Option<ConfirmHook>,
    /// Called just before the final confirm in tests, to make `run` unwind there.
    #[cfg(test)]
    pub(super) before_confirm: Option<fn()>,
}

impl Runner {
    /// A runner rooted at `cwd`, made absolute; the current folder if it is empty (Go:
    /// `New`). If the folder can't be found out, `cwd` is kept as it is, as in Go.
    #[must_use]
    pub fn new(cwd: &str) -> Self {
        let cwd = if cwd.is_empty() {
            config::go_getwd().unwrap_or_default()
        } else {
            cwd.to_owned()
        };
        let default_cwd = config::go_abs(&cwd).unwrap_or(cwd);
        Self {
            default_cwd,
            #[cfg(test)]
            confirm: None,
            #[cfg(test)]
            before_confirm: None,
        }
    }

    /// Runs `c` and never fails: failures are in the result, as in Go (exit code -1 and
    /// the reason in stderr). Afterwards it ends anything the command left running and
    /// confirms that the whole tree stopped; if that can't be confirmed,
    /// [`RunResult::cleanup`] is set and `success` is false.
    #[must_use]
    pub fn run(&self, c: &Command, opts: &Options) -> RunResult {
        let timeout = if opts.timeout.is_zero() {
            DEFAULT_TIMEOUT
        } else {
            opts.timeout
        };
        let cwd = if opts.cwd.is_empty() {
            self.default_cwd.as_str()
        } else {
            opts.cwd.as_str()
        };
        let mut res = RunResult {
            command: c.display(),
            exit_code: -1,
            ..RunResult::default()
        };
        let start = Instant::now();
        if opts.stop.is_stopped() {
            res.stderr = "context canceled".to_owned(); // Go's `Start`
        } else {
            self.run_into(&mut res, c, cwd, opts, timeout);
        }
        res.duration_seconds = (start.elapsed().as_secs_f64() * 1000.0).round() / 1000.0;
        res.parsed_json = extract_json(&res.stdout);
        res
    }

    fn run_into(
        &self,
        res: &mut RunResult,
        c: &Command,
        cwd: &str,
        opts: &Options,
        timeout: Duration,
    ) {
        let deadline = later(Instant::now(), timeout);
        let mut prepared = match command::prepare(c, cwd, &opts.env, cfg!(windows)) {
            Ok(prepared) => prepared,
            Err(reason) => {
                res.stderr = reason;
                return;
            }
        };
        prepared.cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
        let (mut child, group) = match process::spawn(&mut prepared.cmd, false) {
            Ok(started) => started,
            Err(StartError::Spawn(err)) => {
                res.stderr = prepared.start_error(&err);
                return;
            }
            Err(StartError::Resume {
                reason, cleanup, ..
            }) => {
                // `spawn` already reaped it and checked its tree, as Go's `Run` does.
                res.stderr = reason;
                if !cleanup.is_empty() {
                    res.cleanup = Some(Unconfirmed::new(cleanup));
                }
                add_cleanup_note(res);
                return;
            }
            Err(err) => {
                res.stderr = err.to_string();
                return;
            }
        };
        // Go's deferred confirm runs whatever happens; this covers an unwind from here on.
        let unwind_guard = StopOnUnwind(&group);
        let stdout = Arc::new(Buffer::default());
        let stderr = Arc::new(Buffer::default());
        let readers = start_readers(&mut child, &stdout, &stderr);

        let child = RefCell::new(child);
        let waited = wait_process(
            || match child.borrow_mut().try_wait() {
                Ok(Some(status)) => Some(Ok(status)),
                Ok(None) => None,
                Err(err) => Some(Err(err)),
            },
            deadline,
            || opts.stop.is_stopped(),
            LIMITS,
            || {
                let _sent = group.kill(); // Go's `Cancel`: only confirm_stopped decides
            },
            || {
                let _sent = child.borrow_mut().kill(); // Go's `WaitDelay` kill
            },
        );
        match waited {
            Waited::Stuck => {
                // The command outlived its kill: its exit status (and its output, which it
                // may still be writing) can't be trusted. Like Go's goroutine, a thread
                // keeps waiting so it is reaped if it ever ends.
                res.cleanup = Some(stuck_error(LIMITS.bound));
                res.stderr = "Command did not exit after it was stopped.".to_owned();
                let mut child = child.into_inner();
                let _reaper = thread::Builder::new().spawn(move || child.wait());
            }
            Waited::Exited {
                status,
                cancelled,
                at,
            } => {
                // Go's `awaitGoroutines`: the pipes get `WaitDelay` after the exit, or what
                // is left of it after the stop; past that they are given up on.
                let pipes_until = match cancelled {
                    None => Some(later(at, LIMITS.grace)),
                    Some(stopped) => {
                        (at < later(stopped, LIMITS.grace)).then_some(later(stopped, LIMITS.grace))
                    }
                };
                if let Some(until) = pipes_until {
                    readers.wait_until(until);
                }
                self.finish(res, status, &stdout, &stderr);
                // Go checks its context here: the time may have run out, or the stop come,
                // while the pipes were waited for, even if the command exited before.
                let stopped_first = cancelled.is_some_and(|at| at < deadline);
                let ended = if Instant::now() >= deadline && !stopped_first {
                    format!(
                        "Command timed out after {} seconds.",
                        format_seconds(timeout)
                    )
                } else if opts.stop.is_stopped() {
                    "Command was stopped.".to_owned()
                } else {
                    String::new()
                };
                if !ended.is_empty() {
                    (res.stderr, res.exit_code, res.success) = (ended, -1, false);
                }
            }
        }
        #[cfg(test)]
        if let Some(hook) = self.before_confirm {
            hook();
        }
        if let Err(err) = self.confirm_stopped(&group) {
            res.cleanup = Some(Unconfirmed::join(res.cleanup.take(), err));
        }
        add_cleanup_note(res);
        drop(unwind_guard);
        // Windows: closing the job ends anything still in it. On Unix `Group` has no
        // `Drop`, so it simply goes out of scope here.
        #[cfg(windows)]
        drop(group);
    }

    /// Fills in the result of a command that exited (the end of Go's `Run`).
    fn finish(
        &self,
        res: &mut RunResult,
        status: io::Result<ExitStatus>,
        stdout: &Buffer,
        stderr: &Buffer,
    ) {
        res.stdout = stdout.text();
        res.stderr = stderr.text();
        match status {
            Ok(status) => res.exit_code = exit_code(status),
            Err(err) => res.stderr = os_message(&err),
        }
        res.success = res.exit_code == 0;
    }

    fn confirm_stopped(&self, group: &Group) -> Result<(), Unconfirmed> {
        #[cfg(test)]
        if let Some(confirm) = self.confirm {
            return confirm(group, proctree::TIMEOUT);
        }
        group.confirm_stopped(proctree::TIMEOUT).map_err(Into::into)
    }

    /// Runs a script the way `orchestra run` does (Go: `RunScript`): `.py` files with the
    /// Python found on `PATH` (`python`, `python3`, then the Windows `py -3` launcher),
    /// anything else directly. A relative `script` is inside the run's folder.
    #[must_use]
    pub fn run_script(&self, script: &str, args: &[String], opts: &Options) -> RunResult {
        let style = Style::NATIVE;
        let mut path = script.to_owned();
        if !gopath::is_abs(style, &path) {
            let base = if opts.cwd.is_empty() {
                &self.default_cwd
            } else {
                &opts.cwd
            };
            path = gopath::join(style, base, &path);
        }
        let mut argv = vec![path.clone()];
        argv.extend(args.iter().cloned());
        if gopath::ext(style, &path).eq_ignore_ascii_case(".py") {
            match find_python() {
                Ok(mut interpreter) => {
                    interpreter.extend(argv);
                    argv = interpreter;
                }
                Err(reason) => {
                    return RunResult {
                        command: argv.join(" "),
                        exit_code: -1,
                        stderr: reason,
                        ..RunResult::default()
                    };
                }
            }
        }
        self.run(&Command::Args(argv), opts)
    }
}

/// Go: `findPython`.
fn find_python() -> Result<Vec<String>, String> {
    for name in ["python", "python3"] {
        if let Some(path) = orchestra_platform::find::resolve(name) {
            return Ok(vec![path.to_string_lossy().into_owned()]);
        }
    }
    if let Some(path) = orchestra_platform::find::resolve("py") {
        return Ok(vec![path.to_string_lossy().into_owned(), "-3".to_owned()]);
    }
    Err("no Python interpreter found on PATH (tried python, python3, py)".to_owned())
}

/// Adds the cleanup failure to stderr and clears `success`, as Go's `Run` does at the
/// end.
fn add_cleanup_note(res: &mut RunResult) {
    if let Some(cleanup) = &res.cleanup {
        res.success = false;
        res.stderr = format!("{}\n[cleanup] {cleanup}", res.stderr)
            .trim()
            .to_owned();
    }
}

/// The threads copying stdout and stderr.
struct Readers {
    done: Receiver<()>,
    left: usize,
}

fn start_readers(child: &mut Child, stdout: &Arc<Buffer>, stderr: &Arc<Buffer>) -> Readers {
    let (done_tx, done) = mpsc::channel();
    let mut left = 0;
    if let Some(pipe) = child.stdout.take() {
        copy_to_buffer(pipe, Arc::clone(stdout), done_tx.clone());
        left += 1;
    }
    if let Some(pipe) = child.stderr.take() {
        copy_to_buffer(pipe, Arc::clone(stderr), done_tx);
        left += 1;
    }
    Readers { done, left }
}

impl Readers {
    /// Waits until both pipes have ended or `until` passes. After that their output is
    /// taken as it is, like Go closing the pipes when `WaitDelay` expires.
    fn wait_until(mut self, until: Instant) {
        while self.left > 0 {
            let left = until.saturating_duration_since(Instant::now());
            match self.done.recv_timeout(left) {
                Ok(()) => self.left -= 1,
                Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => return,
            }
        }
    }
}

/// How long [`wait_process`] waits after the time is up.
#[derive(Debug, Clone, Copy)]
pub(super) struct Limits {
    /// Until the main process is killed and the pipes are given up on (Go: `WaitDelay`).
    pub(super) grace: Duration,
    /// Until the wait is given up on (Go: the limit given to `waitBounded`).
    pub(super) bound: Duration,
}

/// Ends a started command's tree if [`Runner::run`] unwinds before its own confirm (Go
/// confirms in a `defer`). On Windows closing the job would end it anyway; on Linux and
/// macOS only this does. It uses the real confirm, never the test hook, so a panicking
/// hook can't panic again while unwinding.
struct StopOnUnwind<'a>(&'a Group);

impl Drop for StopOnUnwind<'_> {
    fn drop(&mut self) {
        if thread::panicking() {
            let _sent = self.0.kill();
            // Nothing can be reported while unwinding; the kill and confirm are best effort.
            let _confirmed = self.0.confirm_stopped(proctree::TIMEOUT);
        }
    }
}

/// What [`wait_process`] saw.
#[derive(Debug)]
pub(super) enum Waited<S> {
    /// The main process exited.
    Exited {
        /// What `poll` returned.
        status: S,
        /// When it was stopped because the time was up, if it was.
        cancelled: Option<Instant>,
        /// When the exit was seen.
        at: Instant,
    },
    /// It was stopped and didn't exit within [`Limits::bound`].
    Stuck,
}

/// Waits for the main process, as Go's `exec.Cmd.Wait` with a context, `Cancel` and
/// `WaitDelay`, inside `waitBounded`, do: `poll` returns the exit once there is one.
/// A command is never limited while its time lasts. When `deadline` passes or `stopped` says
/// so, `cancel` stops its group; after [`Limits::grace`] more, `kill_main` kills the main
/// process; after [`Limits::bound`] the wait is given up on.
pub(super) fn wait_process<S>(
    mut poll: impl FnMut() -> Option<S>,
    deadline: Instant,
    stopped: impl Fn() -> bool,
    limits: Limits,
    cancel: impl FnOnce(),
    kill_main: impl FnOnce(),
) -> Waited<S> {
    let exited = |status, cancelled| Waited::Exited {
        status,
        cancelled,
        at: Instant::now(),
    };
    if let Some(status) = poll_until(&mut poll, deadline, stopped) {
        return exited(status, None);
    }
    let deadline = deadline.min(Instant::now()); // when it was stopped
    cancel();
    if let Some(status) = poll_until(&mut poll, later(deadline, limits.grace), || false) {
        return exited(status, Some(deadline));
    }
    kill_main();
    match poll_until(&mut poll, later(deadline, limits.bound), || false) {
        Some(status) => exited(status, Some(deadline)),
        None => Waited::Stuck,
    }
}

/// Calls `poll` until it returns something, `until` passes or `stopped` says so. It always tries
/// once.
fn poll_until<S>(
    poll: &mut impl FnMut() -> Option<S>,
    until: Instant,
    stopped: impl Fn() -> bool,
) -> Option<S> {
    let mut pauses = Pauses::up_to(POLL_INTERVAL);
    loop {
        if let Some(status) = poll() {
            return Some(status);
        }
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() || stopped() {
            return None;
        }
        thread::sleep(left.min(pauses.next()));
    }
}

/// Go's `waitBounded` error for a command that didn't exit within `limit` of being
/// stopped.
pub(super) fn stuck_error(limit: Duration) -> Unconfirmed {
    Unconfirmed::new(vec![format!(
        "{UNCONFIRMED}: the command did not exit within {} of being stopped",
        orchestra_platform::go_duration(limit)
    )])
}

/// Go: `formatSeconds`, the shortest decimal text with no exponent.
fn format_seconds(d: Duration) -> String {
    format!("{}", d.as_secs_f64())
}

/// The object in a command's stdout (Go: `ExtractJSON`, Python's `_extract_json`): all
/// of it if it is one JSON object, otherwise the last line that is one.
#[must_use]
pub fn extract_json(text: &str) -> Option<Map> {
    let stripped = text.trim();
    if stripped.is_empty() {
        return None;
    }
    if let Some(object) = parse_object(stripped) {
        return Some(object);
    }
    let lines = stripped.replace("\r\n", "\n");
    lines.split('\n').rev().find_map(|line| {
        let line = line.trim();
        if line.starts_with('{') && line.ends_with('}') {
            parse_object(line)
        } else {
            None
        }
    })
}

/// Go: `parseObject`.
fn parse_object(s: &str) -> Option<Map> {
    gojson::decode(s.as_bytes()).ok()?.into_object()
}

#[cfg(test)]
use super::to_valid_utf8;

#[cfg(test)]
#[path = "run_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "shimguard_tests.rs"]
mod shimguard_tests;
