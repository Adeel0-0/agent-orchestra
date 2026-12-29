//! Agent CLIs whose output is read line by line as it is printed (Go:
//! `internal/runner/stream.go`).

use std::collections::BTreeMap;
use std::fmt;
use std::io::{BufRead as _, BufReader, Read, Write as _};
use std::process::{Child, ChildStdin, ChildStdout, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, Once, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use orchestra_platform::find::{self, UnsafeShim, UnsafeShimArgument, UnsafeShimPath};
use orchestra_platform::os_message;
use orchestra_platform::process::{self, Group, StartError};
use orchestra_platform::proctree;

use super::command::{self, Command};
use super::{
    Buffer, Latch, PIPE_GRACE, POLL_INTERVAL, Unconfirmed, copy_to_buffer, exit_code, later,
    not_reaped, to_valid_utf8,
};

/// The longest stdout line read (Go: `maxLine`); a single JSON event can carry a large
/// tool output.
const MAX_LINE: usize = 16 * 1024 * 1024;

#[cfg(test)]
use super::UNCONFIRMED;

/// How a streaming process is started (Go: `StreamOptions`). Its debug text hides env
/// values and stdin.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct StreamOptions {
    /// The folder to run in; empty means this process's own.
    pub cwd: String,
    /// Variables added to this process's environment.
    pub env: BTreeMap<String, String>,
    /// Written to stdin, which is then closed. `None` means no stdin.
    pub stdin: Option<String>,
    /// Keeps stdin open for [`Process::write_line`] (a JSON-RPC conversation such as
    /// `codex app-server`). It can't be combined with `stdin`.
    pub interactive: bool,
}

impl fmt::Debug for StreamOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let stdin = self
            .stdin
            .as_ref()
            .map(|text| format!("<redacted {} bytes>", text.len()));
        f.debug_struct("StreamOptions")
            .field("cwd", &self.cwd)
            .field("env", &super::RedactedEnv(&self.env))
            .field("stdin", &stdin)
            .field("interactive", &self.interactive)
            .finish()
    }
}

/// Why [`start_stream`] didn't start the command.
#[derive(Debug)]
#[non_exhaustive]
pub enum StartStreamError {
    /// No command was given.
    Empty,
    /// The program isn't on `PATH`.
    NotFound(String),
    /// An argument to a `.cmd` or `.bat` file would be read by `cmd.exe` (Go:
    /// `ErrUnsafeShimArgument`).
    UnsafeShimArgument(UnsafeShimArgument),
    /// The path of a `.cmd` or `.bat` file would be read by `cmd.exe` (Go:
    /// `ErrUnsafeShimPath`).
    UnsafeShimPath(UnsafeShimPath),
    /// Both `stdin` and `interactive` were set.
    StdinAndInteractive,
    /// Starting failed, in Go's words (for example `fork/exec <program>: ...`).
    Start(String),
    /// The process group couldn't be set up; on Windows this includes Go's
    /// `ErrNoJobObject`. The command isn't running.
    Group(StartError),
}

impl fmt::Display for StartStreamError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("empty command"),
            Self::NotFound(name) => write!(f, "command not found: {name}"),
            Self::UnsafeShimArgument(err) => err.fmt(f),
            Self::UnsafeShimPath(err) => err.fmt(f),
            Self::StdinAndInteractive => f.write_str("Stdin and Interactive cannot be combined"),
            Self::Start(reason) => f.write_str(reason),
            Self::Group(err) => err.fmt(f),
        }
    }
}

impl std::error::Error for StartStreamError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::UnsafeShimArgument(err) => Some(err),
            Self::UnsafeShimPath(err) => Some(err),
            Self::Group(err) => Some(err),
            _ => None,
        }
    }
}

/// A failure while talking to a running process.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum StreamError {
    /// The process was abandoned: it couldn't be confirmed stopped (Go:
    /// `proctree.ErrUnconfirmed`).
    Unconfirmed(Unconfirmed),
    /// Stdin isn't open for writing (Go: `ErrStdinClosed`).
    StdinClosed,
    /// A stdout line was 16 MiB or longer (Go: `bufio.ErrTooLong`).
    TooLong,
    /// Reading or writing a pipe failed, in Go's words.
    Io(String),
}

impl fmt::Display for StreamError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unconfirmed(err) => err.fmt(f),
            Self::StdinClosed => f.write_str("process stdin is closed"),
            Self::TooLong => f.write_str("bufio.Scanner: token too long"),
            Self::Io(reason) => f.write_str(reason),
        }
    }
}

impl std::error::Error for StreamError {}

/// The process group of a [`Process`], which tests can swap.
#[derive(Debug)]
enum Slot {
    Real(Group),
    /// After the stop: nothing is killed by process id any more, which may by then
    /// belong to another process (Go: `closed`).
    Closed,
    /// A group that owns nothing, so stopping always fails (Go: `&processGroup{}`).
    #[cfg(test)]
    Empty,
    /// A group whose kill panics (Go: a nil group).
    #[cfg(test)]
    Panics,
}

impl Slot {
    fn kill(&self) {
        match self {
            Self::Real(group) => {
                let _sent = group.kill(); // only confirm_stopped decides
            }
            Self::Closed => {}
            #[cfg(test)]
            Self::Empty => {}
            #[cfg(test)]
            Self::Panics => panic!("the test made stopping panic"),
        }
    }

    fn confirm_stopped(&self, timeout: Duration) -> Result<(), Unconfirmed> {
        match self {
            Self::Real(group) => group.confirm_stopped(timeout).map_err(Into::into),
            Self::Closed => Err(Unconfirmed::plain()),
            #[cfg(test)]
            Self::Empty | Self::Panics => Err(Unconfirmed::new(vec![format!(
                "{UNCONFIRMED}: the test group owns nothing"
            )])),
        }
    }
}

/// Pipes that `wait` waits for after the exit: the stderr copy and the stdin writer.
#[derive(Debug)]
struct Pipes {
    done: Receiver<()>,
    left: usize,
}

/// A running command whose stdout is read line by line as it is printed (Go:
/// `Process`). It runs in its own process group (a Job Object on Windows), so
/// [`Process::kill`] ends the tree.
///
/// Always finish with [`Process::wait`] or [`Process::kill`]. If `kill` can't confirm
/// that the tree stopped, the process is abandoned: [`Process::lines`], `wait`,
/// [`Process::write_line`] and [`Process::close_stdin`] return instead of waiting for a
/// process that may never end. All methods take `&self`, so a `Process` can be shared
/// between threads (for example in an `Arc`).
#[derive(Debug)]
pub struct Process {
    pid: u32,
    group: Mutex<Slot>,
    child: Mutex<Option<Child>>,
    stdout: Mutex<Option<ChildStdout>>,
    stderr: Arc<Buffer>,
    pipes: Mutex<Option<Pipes>>,
    /// `None` unless interactive, or after `close_stdin`.
    stdin: Arc<Mutex<Option<ChildStdin>>>,
    reap_once: Once,
    /// Set once the main process was reaped, to its exit code (-1 if it had none).
    reaped: Arc<Latch<i64>>,
    kill_result: Mutex<Option<Result<(), Unconfirmed>>>,
    /// Set when `kill` couldn't confirm that the tree stopped.
    abandoned: Arc<Latch<()>>,
    /// The limit for confirming that the tree stopped.
    stop_timeout: Duration,
    /// The limit for then reaping the main process and its pipes.
    reap_timeout: Duration,
}

/// Starts `argv` with stdout read line by line and stderr collected (Go: `StartStream`).
/// The program is looked up on `PATH`, and arguments that `cmd.exe` would read are
/// refused for `.cmd` and `.bat` files. A command that Windows won't put in a Job Object
/// is never run.
///
/// # Errors
///
/// [`StartStreamError`], in Go's words; the command isn't running afterwards.
pub fn start_stream(argv: &[String], opts: &StreamOptions) -> Result<Process, StartStreamError> {
    let Some((name, args)) = argv.split_first() else {
        return Err(StartStreamError::Empty);
    };
    let Some(exe) = find::resolve(name) else {
        return Err(StartStreamError::NotFound(name.clone()));
    };
    find::check_shim_arguments(&exe, args).map_err(|err| match err {
        UnsafeShim::Path(err) => StartStreamError::UnsafeShimPath(err),
        UnsafeShim::Argument(err) => StartStreamError::UnsafeShimArgument(err),
    })?;
    if opts.stdin.is_some() && opts.interactive {
        return Err(StartStreamError::StdinAndInteractive);
    }
    let mut full = vec![exe.to_string_lossy().into_owned()];
    full.extend(args.iter().cloned());
    let mut prepared = command::prepare(&Command::Args(full), &opts.cwd, &opts.env, false)
        .map_err(StartStreamError::Start)?;
    if opts.stdin.is_some() || opts.interactive {
        prepared.cmd.stdin(Stdio::piped());
    }
    prepared.cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let (mut child, group) = process::spawn(&mut prepared.cmd, true).map_err(|err| match err {
        StartError::Spawn(err) => StartStreamError::Start(prepared.start_error(&err)),
        other => StartStreamError::Group(other),
    })?;

    let (done_tx, done) = mpsc::channel();
    let mut left = 0;
    let stderr = Arc::new(Buffer::default());
    if let Some(pipe) = child.stderr.take() {
        copy_to_buffer(pipe, Arc::clone(&stderr), done_tx.clone());
        left += 1;
    }
    let mut stdin = None;
    match (&opts.stdin, child.stdin.take()) {
        (Some(text), Some(pipe)) => {
            write_and_close(pipe, text.clone().into_bytes(), done_tx);
            left += 1;
        }
        (None, pipe) => stdin = pipe,
        (Some(_), None) => {}
    }
    Ok(Process {
        pid: child.id(),
        group: Mutex::new(Slot::Real(group)),
        stdout: Mutex::new(child.stdout.take()),
        child: Mutex::new(Some(child)),
        stderr,
        pipes: Mutex::new(Some(Pipes { done, left })),
        stdin: Arc::new(Mutex::new(stdin)),
        reap_once: Once::new(),
        reaped: Arc::new(Latch::default()),
        kill_result: Mutex::new(None),
        abandoned: Arc::new(Latch::default()),
        stop_timeout: proctree::TIMEOUT,
        reap_timeout: PIPE_GRACE.saturating_add(proctree::TIMEOUT),
    })
}

/// Writes `data` to stdin on a new thread, then closes it (Go: the goroutine that copies
/// a `Stdin` reader). Write errors end it, as in Go, where a command that doesn't read
/// its stdin is not an error.
fn write_and_close(mut pipe: ChildStdin, data: Vec<u8>, done: mpsc::Sender<()>) {
    let spawned = thread::Builder::new().spawn(move || {
        let _written = pipe.write_all(&data);
        drop(pipe);
        let _sent = done.send(());
    });
    drop(spawned); // without a thread stdin closes at once, and nothing waits for it
}

/// What the stdout reader sends to [`Process::lines`].
enum Scanned {
    Line(String),
    End(Result<(), StreamError>),
}

impl Process {
    /// Writes `data` and a newline to an interactive process's stdin (Go: `WriteLine`).
    /// One writer at a time, so lines never interleave.
    ///
    /// # Errors
    ///
    /// [`StreamError::StdinClosed`] if stdin isn't open, [`StreamError::Io`] if the write
    /// fails, and [`StreamError::Unconfirmed`] if the process is abandoned while the
    /// write waits.
    pub fn write_line(&self, data: &[u8]) -> Result<(), StreamError> {
        let mut line = Vec::with_capacity(data.len() + 1);
        line.extend_from_slice(data);
        line.push(b'\n');
        let stdin = Arc::clone(&self.stdin);
        self.unless_abandoned(move || {
            let mut stdin = stdin.lock().unwrap_or_else(PoisonError::into_inner);
            let Some(pipe) = stdin.as_mut() else {
                return Err(StreamError::StdinClosed);
            };
            pipe.write_all(&line)
                .map_err(|err| StreamError::Io(format!("write |1: {}", os_message(&err))))
        })
    }

    /// Closes an interactive process's stdin; later [`Process::write_line`] calls fail
    /// (Go: `CloseStdin`).
    pub fn close_stdin(&self) {
        let stdin = Arc::clone(&self.stdin);
        let _closed = self.unless_abandoned(move || {
            stdin.lock().unwrap_or_else(PoisonError::into_inner).take();
            Ok(())
        });
    }

    /// Runs a stdin operation, which can block while the process doesn't read, on
    /// another thread, and stops waiting for it if the process is abandoned (Go:
    /// `unlessAbandoned`).
    fn unless_abandoned(
        &self,
        op: impl FnOnce() -> Result<(), StreamError> + Send + 'static,
    ) -> Result<(), StreamError> {
        let (tx, rx) = mpsc::channel();
        thread::Builder::new()
            .spawn(move || {
                let _sent = tx.send(op());
            })
            .map_err(|err| StreamError::Io(os_message(&err)))?;
        loop {
            match rx.recv_timeout(POLL_INTERVAL) {
                Ok(result) => return result,
                Err(RecvTimeoutError::Timeout) if !self.abandoned.is_set() => {}
                Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => {
                    return Err(StreamError::Unconfirmed(Unconfirmed::plain()));
                }
            }
        }
    }

    /// Calls `f` on the caller's thread for every non-empty stdout line, without its line
    /// ending, until stdout closes, `f` returns false or the process is abandoned (Go:
    /// `Lines`). Text that isn't UTF-8 is cleaned like Go's `strings.ToValidUTF8`.
    ///
    /// Call it once: it may read past the last line it delivers, and a second call
    /// returns at once.
    ///
    /// # Errors
    ///
    /// [`StreamError::Unconfirmed`] if the process is abandoned, [`StreamError::TooLong`]
    /// for a line of 16 MiB or more, and [`StreamError::Io`] if reading fails.
    pub fn lines(&self, mut f: impl FnMut(&str) -> bool) -> Result<(), StreamError> {
        let Some(stdout) = self
            .stdout
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        else {
            return Ok(());
        };
        // No buffer: like Go's unbuffered channel, every line was received by the time
        // the reader ends, and the reader stops once this returns.
        let (tx, rx) = mpsc::sync_channel(0);
        thread::Builder::new()
            .spawn(move || {
                let end = scan(stdout, MAX_LINE, |line| {
                    tx.send(Scanned::Line(line)).is_ok()
                });
                let _sent = tx.send(Scanned::End(end));
            })
            .map_err(|err| StreamError::Io(os_message(&err)))?;
        loop {
            match rx.recv_timeout(POLL_INTERVAL) {
                Ok(Scanned::Line(line)) => {
                    if !f(&line) {
                        return Ok(());
                    }
                }
                Ok(Scanned::End(end)) => return end,
                Err(RecvTimeoutError::Timeout) => {
                    if self.abandoned.is_set() {
                        return Err(StreamError::Unconfirmed(Unconfirmed::plain()));
                    }
                }
                Err(RecvTimeoutError::Disconnected) => return Ok(()),
            }
        }
    }

    /// Starts collecting the main process's exit in the background, once (Go: `reap`).
    /// Like Go's `cmd.Wait`, it then gives stderr and the stdin writer [`PIPE_GRACE`] to
    /// finish.
    fn reap(&self) {
        self.reap_once.call_once(|| {
            let child = self
                .child
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take();
            let pipes = self
                .pipes
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take();
            let Some(mut child) = child else { return };
            let reaped = Arc::clone(&self.reaped);
            // Without a thread the process is never reaped, and `kill` reports that.
            let _reaper = thread::Builder::new().spawn(move || {
                let code = child.wait().map_or(-1, exit_code);
                if let Some(mut pipes) = pipes {
                    let until = later(Instant::now(), PIPE_GRACE);
                    while pipes.left > 0 {
                        let left = until.saturating_duration_since(Instant::now());
                        if pipes.done.recv_timeout(left).is_err() {
                            break;
                        }
                        pipes.left -= 1;
                    }
                }
                reaped.set(code);
            });
        });
    }

    /// Waits for the exit, ends anything the command left running and returns the exit
    /// code (-1 if it never ran normally or was abandoned) (Go: `Wait`). [`Process::kill`]
    /// then reports whether everything stopped.
    pub fn wait(&self) -> i64 {
        self.reap();
        loop {
            if self.reaped.wait_timeout(POLL_INTERVAL).is_some() {
                let _kept = self.kill(); // the result is kept for the caller's own kill
                break;
            }
            if self.abandoned.is_set() {
                break;
            }
        }
        self.reaped.get().unwrap_or(-1)
    }

    /// Everything the process wrote to stderr so far (Go: `Stderr`).
    #[must_use]
    pub fn stderr(&self) -> String {
        self.stderr.text()
    }

    /// How many bytes the process wrote to stderr so far.
    #[must_use]
    pub(crate) fn stderr_len(&self) -> usize {
        self.stderr.len()
    }

    /// The process id of the started command (Go: `Pid`).
    #[must_use]
    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// Ends the process and everything it started (including processes it left running
    /// after exiting, such as `npm run dev &`), then reaps it (Go: `Kill`). It succeeds
    /// only when all of that is confirmed, within a time limit. Safe to call more than
    /// once (the first result is kept), at the same time as [`Process::wait`], and after
    /// the process has exited.
    ///
    /// # Errors
    ///
    /// [`Unconfirmed`] if something may still be running. The process is then abandoned.
    pub fn kill(&self) -> Result<(), Unconfirmed> {
        // Like Go's `sync.Once`, the lock is held while the first call stops the tree, so
        // a call at the same time waits for that result instead of returning early.
        // Stopping is bounded by `stop_timeout` and `reap_timeout`.
        let mut result = self
            .kill_result
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(result) = result.as_ref() {
            return result.clone();
        }
        // Stays if stopping panics, as do the lock's poison and the abandonment below.
        *result = Some(Err(Unconfirmed::plain()));
        let abandon = AbandonOnDrop(Some(&self.abandoned));
        let stopped = self.stop();
        if stopped.is_ok() {
            abandon.disarm();
        }
        *result = Some(stopped.clone());
        stopped
    }

    /// Go: `stop`.
    fn stop(&self) -> Result<(), Unconfirmed> {
        // Held for the whole (bounded) stop: only `stop`, which runs once, uses the group.
        let mut group = self.group.lock().unwrap_or_else(PoisonError::into_inner);
        if !self.reaped.is_set() {
            group.kill();
        }
        self.reap(); // an unreaped main process would keep its group alive
        let stopped = group.confirm_stopped(self.stop_timeout).err();
        let reaped = match self.reaped.wait_timeout(self.reap_timeout) {
            Some(_) => None,
            None => Some(not_reaped(self.reap_timeout)),
        };
        *group = Slot::Closed; // Windows: closing the job is one more attempt if that failed
        match (stopped, reaped) {
            (None, None) => Ok(()),
            (Some(err), None) | (None, Some(err)) => Err(err),
            (Some(stopped), Some(reaped)) => Err(Unconfirmed::join(Some(stopped), reaped)),
        }
    }

    /// Replaces the process group, returning the old one (tests only).
    #[cfg(test)]
    fn swap_group(&mut self, slot: Slot) -> Slot {
        std::mem::replace(
            self.group.get_mut().unwrap_or_else(PoisonError::into_inner),
            slot,
        )
    }
}

/// Marks the process abandoned when dropped, unless disarmed: also when stopping panics.
struct AbandonOnDrop<'a>(Option<&'a Latch<()>>);

impl AbandonOnDrop<'_> {
    fn disarm(mut self) {
        self.0 = None;
    }
}

impl Drop for AbandonOnDrop<'_> {
    fn drop(&mut self) {
        if let Some(abandoned) = self.0 {
            abandoned.set(());
        }
    }
}

/// Reads `reader` line by line like Go's `bufio.Scanner` with `ScanLines` and a `max`
/// byte buffer, and calls `send` with every non-empty line until it returns false (Go:
/// `scan`). One CR before the LF is dropped, as `ScanLines` does, then text that isn't
/// UTF-8 is cleaned and any CRs left at the end are trimmed. A last line without LF
/// counts. A line of `max` bytes or more, without its LF, is an error, as in Go.
fn scan(
    reader: impl Read,
    max: usize,
    mut send: impl FnMut(String) -> bool,
) -> Result<(), StreamError> {
    let mut reader = BufReader::with_capacity(64 * 1024, reader);
    let limit = u64::try_from(max).unwrap_or(u64::MAX);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        let n = Read::take(&mut reader, limit)
            .read_until(b'\n', &mut buf)
            .map_err(|err| StreamError::Io(format!("read |0: {}", os_message(&err))))?;
        if n == 0 {
            return Ok(());
        }
        let line = match buf.strip_suffix(b"\n") {
            Some(line) => line,
            None if n >= max => return Err(StreamError::TooLong),
            None => &buf[..],
        };
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let text = to_valid_utf8(line);
        let text = text.trim_end_matches('\r');
        if text.is_empty() {
            continue;
        }
        if !send(text.to_owned()) {
            return Ok(());
        }
    }
}

#[cfg(test)]
#[path = "stream_tests.rs"]
mod tests;
