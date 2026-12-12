//! Approved commands, run in the project (Go: `internal/tools/shell*.go`).
//!
//! The working folder is the project, but a shell is not confined to it: approval
//! grants normal OS access. Each command runs in its own process tree (a Job Object on
//! Windows, a new process group elsewhere), which is stopped when the command ends,
//! times out or is cancelled.

mod decode;
mod env;

use std::ffi::OsString;
use std::fmt;
use std::io::Read as _;
use std::panic::{self, AssertUnwindSafe};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use orchestra_platform::process::{self, Group, StartError};
use orchestra_platform::{go_duration, proctree};

use super::{Arg, ToolError, ToolResult, number_arg};
use decode::{Utf8Decoder, decode_replace};
use env::command_env;

/// Bounds an approved command (Go: `maxCommandBytes`).
const MAX_COMMAND_BYTES: usize = 128 * 1024;
/// Bounds a command deadline, in seconds (Go: `maxTimeoutSeconds`).
const MAX_TIMEOUT_SECONDS: f64 = 600.0;
/// The retained output of one command, in bytes (Go: `DefaultOutputLimit`).
pub const DEFAULT_OUTPUT_LIMIT: usize = 16000;
/// How much is read from the output pipe at once (Go: `readChunk`).
const READ_CHUNK: usize = 4096;
/// How many read chunks wait for the caller (Go: the `chunks` channel's buffer).
const CHUNK_QUEUE: usize = 16;
/// How often cancellation and the deadline are checked.
const POLL_INTERVAL: Duration = Duration::from_millis(10);
/// Go's `proctree.ErrUnconfirmed` text.
const UNCONFIRMED: &str = "could not confirm that all started processes have stopped";
/// Go's `context.Canceled` text.
const CANCELED: &str = "context canceled";

/// Makes PowerShell write UTF-8 (Go: `psUTF8`).
#[cfg(windows)]
const PS_UTF8: &str =
    "$OutputEncoding = [Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false); ";

/// Asks a running command to stop, from any thread (Go: cancelling the context).
#[derive(Clone, Debug, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    /// A request that hasn't been made yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// Requests cancellation. It can't be undone.
    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    /// Whether cancellation was requested.
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

/// The run was cancelled while its output was being read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Cancelled;

/// Why [`Shell::run`] gave no result. The text is Go's, which may join several errors
/// with new lines like `errors.Join`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShellError {
    message: String,
    cancelled: bool,
    unconfirmed: bool,
}

impl ShellError {
    fn tool(err: &ToolError) -> Self {
        Self {
            message: err.to_string(),
            cancelled: false,
            unconfirmed: false,
        }
    }

    /// A caller's helper thread couldn't start, so no command was started. The text
    /// is worded like the shell's own helper-thread failures.
    pub(crate) fn helper_thread(role: &str, err: &std::io::Error) -> Self {
        Self {
            message: format!(
                "could not start the command's {role} thread: {}",
                go_os(err)
            ),
            cancelled: false,
            unconfirmed: false,
        }
    }

    /// Go's plain `proctree.ErrUnconfirmed`, for tests of callers.
    #[cfg(test)]
    pub(crate) fn unconfirmed_for_test() -> Self {
        Self {
            message: UNCONFIRMED.to_owned(),
            cancelled: false,
            unconfirmed: true,
        }
    }

    /// The run was cancelled (Go: `errors.Is(err, context.Canceled)`).
    pub fn is_cancelled(&self) -> bool {
        self.cancelled
    }

    /// It couldn't be confirmed that the command's processes stopped (Go:
    /// `errors.Is(err, proctree.ErrUnconfirmed)`). Later commands are refused.
    pub fn is_unconfirmed(&self) -> bool {
        self.unconfirmed
    }
}

impl fmt::Display for ShellError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ShellError {}

/// How a test replaces stopping the tree (Go: `Shell.stopTree`).
#[cfg(test)]
type StopTree = Arc<dyn Fn(&Group, Duration) -> Result<(), String> + Send + Sync>;

/// Runs approved commands in the project (Go: `Shell`).
pub struct Shell {
    /// The project folder, the commands' working folder.
    pub root: String,
    /// The default deadline in seconds (a number); `None` means 30.
    pub timeout: Option<Arg>,
    /// The retained output in bytes; 0 means [`DEFAULT_OUTPUT_LIMIT`].
    pub output_limit: usize,
    /// The first failed cleanup, which refuses later commands.
    cleanup: Mutex<Option<String>>,
    #[cfg(test)]
    stop_tree: Option<StopTree>,
    #[cfg(test)]
    stop_timeout: Option<Duration>,
    /// A test makes this thread ("waiter" or "reader") fail to start.
    #[cfg(test)]
    fail_thread: Option<&'static str>,
}

impl fmt::Debug for Shell {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Shell")
            .field("root", &self.root)
            .field("timeout", &self.timeout)
            .field("output_limit", &self.output_limit)
            .finish_non_exhaustive()
    }
}

impl Shell {
    /// A shell tool rooted at `root`, made absolute if possible (Go: `NewShell`).
    pub fn new(root: &str) -> Self {
        let root = crate::core::config::go_abs(root).unwrap_or_else(|_| root.to_owned());
        Self {
            root,
            timeout: None,
            output_limit: 0,
            cleanup: Mutex::new(None),
            #[cfg(test)]
            stop_tree: None,
            #[cfg(test)]
            stop_timeout: None,
            #[cfg(test)]
            fail_thread: None,
        }
    }

    /// Whether every command [`Shell::run`] started is confirmed stopped (Go:
    /// `Cleanup`). The first failure is kept.
    ///
    /// # Errors
    ///
    /// That first failure's text.
    pub fn cleanup(&self) -> Result<(), ShellError> {
        let failed = self
            .cleanup
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        match failed {
            None => Ok(()),
            Some(message) => Err(ShellError {
                message,
                cancelled: false,
                unconfirmed: true,
            }),
        }
    }

    fn record_cleanup(&self, message: &str) {
        let mut failed = self.cleanup.lock().unwrap_or_else(PoisonError::into_inner);
        if failed.is_none() {
            *failed = Some(message.to_owned());
        }
    }

    /// Runs `command`, calling `on_output` (on this thread) with live UTF-8 text as it
    /// arrives, and returns the bounded output for the model (Go: `Run`). `timeout`
    /// overrides the default deadline: a number of seconds in (0, 600]; `null` counts as
    /// missing. Cancelling kills the command's tree.
    ///
    /// # Errors
    ///
    /// [`ShellError`] with Go's text: bad arguments, a command that can't start, a
    /// cancellation, or a command whose processes can't be confirmed stopped (then
    /// later commands are refused too).
    pub fn run(
        &self,
        cancel: &Cancel,
        command: &str,
        timeout: Option<&Arg>,
        on_output: &mut dyn FnMut(&str),
    ) -> Result<ToolResult, ShellError> {
        self.cleanup()?;
        if command.trim().is_empty() {
            return Err(ShellError::tool(&ToolError::new(
                "command must be a non-empty string",
            )));
        }
        if command.len() > MAX_COMMAND_BYTES {
            return Err(ShellError::tool(&ToolError::new(
                "Command exceeds 128 KiB limit",
            )));
        }
        let default_timeout = Arg::Int(30);
        let deadline_value = timeout
            .filter(|t| !matches!(t, Arg::Null))
            .or(self.timeout.as_ref().filter(|t| !matches!(t, Arg::Null)))
            .unwrap_or(&default_timeout);
        let Some((seconds, repr)) =
            number_arg(deadline_value).filter(|(s, _)| *s > 0.0 && *s <= MAX_TIMEOUT_SECONDS)
        else {
            return Err(ShellError::tool(&ToolError::new(
                "timeout must be greater than zero and at most 600 seconds",
            )));
        };
        let limit = if self.output_limit == 0 {
            DEFAULT_OUTPUT_LIMIT
        } else {
            self.output_limit
        };
        let running = self.start(command)?;
        let mut guard = StopGuard {
            shell: self,
            running: Some(running),
        };
        // Go: time.Duration(seconds * float64(time.Second)), which truncates.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let limit_time = Duration::from_nanos((seconds * 1e9) as u64);
        let outcome = guard
            .running
            .as_mut()
            .map(|r| r.collect(cancel, limit_time, limit, &repr, on_output));
        let stopped = guard.finish();
        match (outcome, stopped) {
            (Some(Ok(result)), Ok(())) => Ok(result),
            (Some(Ok(_)), Err(stop)) => Err(ShellError {
                message: stop,
                cancelled: false,
                unconfirmed: true,
            }),
            (Some(Err(Cancelled)), Ok(())) => Err(ShellError {
                message: CANCELED.to_owned(),
                cancelled: true,
                unconfirmed: false,
            }),
            (Some(Err(Cancelled)), Err(stop)) => Err(ShellError {
                message: format!("{CANCELED}\n{stop}"),
                cancelled: true,
                unconfirmed: true,
            }),
            (None, stop) => Err(ShellError {
                message: stop.err().unwrap_or_else(|| UNCONFIRMED.to_owned()),
                cancelled: false,
                unconfirmed: true,
            }),
        }
    }

    fn start(&self, command: &str) -> Result<Running, ShellError> {
        let mut cmd = shell_command(command).map_err(|err| ShellError::tool(&err))?;
        cmd.current_dir(&self.root)
            .env_clear()
            .envs(command_env(std::env::vars_os()))
            .stdin(Stdio::null());
        let (mut reader, writer) =
            std::io::pipe().map_err(|err| ShellError::tool(&ToolError::new(go_os(&err))))?;
        let writer_too = writer
            .try_clone()
            .map_err(|err| ShellError::tool(&ToolError::new(go_os(&err))))?;
        cmd.stdout(writer_too).stderr(writer);
        let spawned = process::spawn_in_session(&mut cmd, true);
        let program = cmd.get_program().to_string_lossy().into_owned();
        // The command holds our copies of the pipe's write end: close them, so the
        // reader sees the end of the output once the command's tree is gone.
        drop(cmd);
        let (child, group) = spawned.map_err(|err| {
            let unconfirmed = start_left_something(&err);
            let message = match &err {
                // Go: `os.StartProcess`'s `*PathError` (the shell sets `SysProcAttr`,
                // so there is no separate `chdir` check).
                StartError::Spawn(source) => format!("fork/exec {program}: {}", go_os(source)),
                _ => err.to_string(),
            };
            if unconfirmed {
                self.record_cleanup(&message);
            }
            ShellError {
                message,
                cancelled: false,
                unconfirmed,
            }
        })?;
        let (chunk_tx, chunks) = mpsc::sync_channel(CHUNK_QUEUE);
        let (exit_tx, exits) = mpsc::channel();
        let running = Running {
            group,
            chunks: Some(chunks),
            exits,
            status: None,
            #[cfg(test)]
            stop_tree: self.stop_tree.clone(),
            #[cfg(test)]
            stop_timeout: self.stop_timeout,
        };
        // The waiter gets the child through a channel, so that if its thread can't
        // start the child is still ours to stop and wait for.
        let (child_tx, child_rx) = mpsc::channel::<Child>();
        let waiter = self.spawn_thread("waiter", move || {
            if let Ok(mut child) = child_rx.recv() {
                let status = child.wait().ok();
                // The receiver is gone only once the run is over.
                let _sent = exit_tx.send(status);
            }
        });
        if let Err(err) = waiter {
            let mut child = child;
            return Err(self.abandon(&running.group, "waiter", &err, move || child.wait().is_ok()));
        }
        if let Err(mpsc::SendError(mut child)) = child_tx.send(child) {
            // The waiter thread ended before it got the child; it can't, but stay safe.
            let err = std::io::Error::other("the thread ended at once");
            return Err(self.abandon(&running.group, "waiter", &err, move || child.wait().is_ok()));
        }
        let reader_thread = self.spawn_thread("reader", move || {
            read_output(&mut reader, &chunk_tx);
        });
        if let Err(err) = reader_thread {
            let timeout = running.stop_timeout();
            let exits = &running.exits;
            return Err(self.abandon(&running.group, "reader", &err, || {
                exits.recv_timeout(timeout).is_ok()
            }));
        }
        Ok(running)
    }

    /// Starts one of a command's helper threads (`role` names it in errors). Tests can
    /// make it fail.
    fn spawn_thread(
        &self,
        role: &'static str,
        f: impl FnOnce() + Send + 'static,
    ) -> std::io::Result<()> {
        #[cfg(test)]
        if self.fail_thread == Some(role) {
            return Err(std::io::Error::other("refused by the test"));
        }
        thread::Builder::new()
            .name(format!("shell-{role}"))
            .spawn(f)
            .map(drop)
    }

    /// Stops a command whose `role` thread couldn't start: kills its tree, waits for
    /// the main process with `wait`, and returns the error. If the stop can't be
    /// confirmed, later commands are refused, as after any unconfirmed stop.
    fn abandon(
        &self,
        group: &Group,
        role: &str,
        err: &std::io::Error,
        wait: impl FnOnce() -> bool,
    ) -> ShellError {
        let mut message = format!(
            "could not start the command's {role} thread: {}",
            go_os(err)
        );
        let stopped = group.confirm_stopped(proctree::TIMEOUT);
        let waited = wait();
        let mut failures = Vec::new();
        if let Err(stop) = stopped {
            failures.push(stop.to_string());
        }
        if !waited {
            failures.push(format!("{UNCONFIRMED}: the main process did not exit"));
        }
        let unconfirmed = !failures.is_empty();
        if unconfirmed {
            message = format!("{message}\n{}", failures.join("\n"));
            self.record_cleanup(&message);
        }
        ShellError {
            message,
            cancelled: false,
            unconfirmed,
        }
    }
}

/// Whether a failed start may have left processes running (Go: the start error wraps
/// `proctree.ErrUnconfirmed`).
fn start_left_something(err: &StartError) -> bool {
    match err {
        StartError::NoJobObject { cleanup, .. } | StartError::Resume { cleanup, .. } => {
            !cleanup.is_empty()
        }
        _ => false,
    }
}

/// Go's text for a system error without an operation.
fn go_os(err: &std::io::Error) -> String {
    super::goos::go_text(err)
}

/// Reads the merged output in chunks until the end or until the run is over (Go: the
/// reader goroutine).
fn read_output(reader: &mut std::io::PipeReader, chunks: &SyncSender<Vec<u8>>) {
    let mut buf = vec![0u8; READ_CHUNK];
    loop {
        match reader.read(&mut buf) {
            Ok(0) | Err(_) => return,
            Ok(n) => {
                if chunks.send(buf[..n].to_vec()).is_err() {
                    return; // the run is over (Go: `done`)
                }
            }
        }
    }
}

/// One started command with its merged stdout and stderr (Go: `running`).
struct Running {
    group: Group,
    chunks: Option<Receiver<Vec<u8>>>,
    exits: Receiver<Option<ExitStatus>>,
    /// The main process's exit, once seen; `Some(None)` if it couldn't be read.
    status: Option<Option<ExitStatus>>,
    #[cfg(test)]
    stop_tree: Option<StopTree>,
    #[cfg(test)]
    stop_timeout: Option<Duration>,
}

impl Running {
    /// Reads the output until it ends, the deadline passes or the run is cancelled
    /// ([`Cancelled`]), then builds Go's result.
    fn collect(
        &mut self,
        cancel: &Cancel,
        limit_time: Duration,
        limit: usize,
        repr: &str,
        on_output: &mut dyn FnMut(&str),
    ) -> Result<ToolResult, Cancelled> {
        let deadline = crate::runner::later(Instant::now(), limit_time);
        let mut emit = |text: &str| {
            if !text.is_empty() {
                on_output(text);
            }
        };
        let mut output: Vec<u8> = Vec::new();
        let mut decoder = Utf8Decoder::default();
        let mut truncated = false;
        let mut timed_out = false;
        let chunks = self.chunks.as_ref().ok_or(Cancelled)?;
        loop {
            if cancel.is_cancelled() {
                return Err(Cancelled);
            }
            let now = Instant::now();
            if now >= deadline {
                timed_out = true;
                break;
            }
            match chunks.recv_timeout(POLL_INTERVAL.min(deadline - now)) {
                Ok(chunk) => {
                    let remaining = limit.saturating_sub(output.len());
                    let retained = &chunk[..remaining.min(chunk.len())];
                    output.extend_from_slice(retained);
                    if !retained.is_empty() {
                        emit(&decoder.decode(retained, false));
                    }
                    truncated = truncated || chunk.len() > remaining;
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        if !timed_out {
            loop {
                if cancel.is_cancelled() {
                    return Err(Cancelled);
                }
                let now = Instant::now();
                if now >= deadline {
                    timed_out = true;
                    break;
                }
                match self.exits.recv_timeout(POLL_INTERVAL.min(deadline - now)) {
                    Ok(status) => {
                        self.status = Some(status);
                        break;
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => {
                        self.status = Some(None);
                        break;
                    }
                }
            }
        }
        let mut text = decode_replace(&output);
        emit(&decoder.decode(&[], true));
        if truncated {
            text.push_str("\n[output truncated]");
            emit("\n[output truncated]");
        }
        if timed_out {
            let marker = format!("\n[command timed out after {repr}s]");
            text.push_str(&marker);
            emit(&marker);
        }
        let exit_ok = matches!(self.status, Some(Some(status)) if status.code() == Some(0));
        Ok(ToolResult {
            output: text,
            ok: !timed_out && exit_ok,
            ..ToolResult::default()
        })
    }

    /// Stops everything the command started (even after a normal exit) and waits for
    /// the main process, within a time limit (Go: `running.stop`). `Err` holds Go's
    /// joined text; each part starts with "could not confirm ...".
    fn stop(mut self) -> Result<(), String> {
        drop(self.chunks.take()); // Go: close(done)
        let timeout = self.stop_timeout();
        let mut failures: Vec<String> = Vec::new();
        if let Err(err) = self.stop_tree(timeout) {
            if err.starts_with(UNCONFIRMED) {
                failures.push(err);
            } else {
                failures.push(format!("{UNCONFIRMED}: {err}"));
            }
        }
        if self.status.is_none() && self.exits.recv_timeout(timeout).is_err() {
            failures.push(format!(
                "{UNCONFIRMED}: the main process did not exit within {}",
                go_duration(timeout)
            ));
        }
        // Go: tree.close(). On Windows this closes the job (on its last handle); on
        // Linux and macOS the group holds nothing to close.
        #[cfg_attr(not(windows), allow(clippy::drop_non_drop))]
        drop(self.group);
        if failures.is_empty() {
            Ok(())
        } else {
            Err(failures.join("\n"))
        }
    }

    #[cfg(not(test))]
    fn stop_timeout(&self) -> Duration {
        proctree::TIMEOUT
    }

    #[cfg(test)]
    fn stop_timeout(&self) -> Duration {
        self.stop_timeout.unwrap_or(proctree::TIMEOUT)
    }

    #[cfg(not(test))]
    fn stop_tree(&self, timeout: Duration) -> Result<(), String> {
        self.group
            .confirm_stopped(timeout)
            .map_err(|err| err.to_string())
    }

    #[cfg(test)]
    fn stop_tree(&self, timeout: Duration) -> Result<(), String> {
        match &self.stop_tree {
            Some(stop) => stop(&self.group, timeout),
            None => self
                .group
                .confirm_stopped(timeout)
                .map_err(|err| err.to_string()),
        }
    }
}

/// Stops the command however the run ends, even when the output callback panics, and
/// keeps a failed cleanup for [`Shell::cleanup`] (Go: the deferred stop in `Run`).
struct StopGuard<'a> {
    shell: &'a Shell,
    running: Option<Running>,
}

impl StopGuard<'_> {
    fn finish(&mut self) -> Result<(), String> {
        let Some(running) = self.running.take() else {
            return Ok(());
        };
        // Go starts from "unconfirmed", so a stop that panics still counts as failed.
        match panic::catch_unwind(AssertUnwindSafe(|| running.stop())) {
            Ok(Ok(())) => Ok(()),
            Ok(Err(text)) => {
                self.shell.record_cleanup(&text);
                Err(text)
            }
            Err(payload) => {
                self.shell.record_cleanup(UNCONFIRMED);
                panic::resume_unwind(payload)
            }
        }
    }
}

impl Drop for StopGuard<'_> {
    fn drop(&mut self) {
        if let Some(running) = self.running.take() {
            // Only reached while unwinding from a panic in the output callback.
            match panic::catch_unwind(AssertUnwindSafe(|| running.stop())) {
                Ok(Ok(())) => {}
                Ok(Err(text)) => self.shell.record_cleanup(&text),
                Err(_) => self.shell.record_cleanup(UNCONFIRMED),
            }
        }
    }
}

/// The program and arguments that run `command` (Go: `shellCommand`). Go fails to start
/// a command with a NUL in an argument with "invalid argument".
fn shell_command(command: &str) -> Result<Command, ToolError> {
    let program = shell_program()?;
    if command.contains('\0') {
        return Err(ToolError::new(format!(
            "fork/exec {}: invalid argument",
            program.to_string_lossy()
        )));
    }
    let mut cmd = Command::new(&program);
    #[cfg(windows)]
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        &format!("{PS_UTF8}{command}"),
    ]);
    #[cfg(not(windows))]
    cmd.args(["-c", command]);
    Ok(cmd)
}

/// PowerShell from the system folder by full path, so a `powershell.exe` in the project
/// is never picked up; else one found on `PATH` the safe way (Go: `powershellPath`).
#[cfg(windows)]
fn shell_program() -> Result<OsString, ToolError> {
    if let Ok(path) = orchestra_platform::links::system_powershell()
        && std::fs::metadata(&path).is_ok()
    {
        return Ok(path.into_os_string());
    }
    orchestra_platform::find::resolve("powershell.exe")
        .map(std::path::PathBuf::into_os_string)
        .ok_or_else(|| {
            ToolError::new("exec: \"powershell.exe\": executable file not found in %PATH%")
        })
}

#[cfg(not(windows))]
#[allow(clippy::unnecessary_wraps)] // the Windows version can fail
fn shell_program() -> Result<OsString, ToolError> {
    Ok(OsString::from("/bin/sh"))
}

#[cfg(test)]
#[path = "shell_tests.rs"]
mod tests;
