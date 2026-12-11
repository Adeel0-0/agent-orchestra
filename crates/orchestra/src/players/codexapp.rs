//! Codex through `codex app-server`, its JSON-RPC protocol (Go:
//! `internal/players/codexapp.go`).
//!
//! Unlike `codex exec`, the app server asks before each command or file change and waits
//! for an answer, so Orchestra can show a real approval prompt. Each turn starts the
//! server, resumes the thread, runs one turn and stops the server; the thread id is the
//! resumable session id.

use std::collections::HashMap;
use std::fmt;
use std::fmt::Write as _;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::cleanup::{CleanupState, SpawnFn, spawn_thread};
use super::cliplayer::StartFailure;
use super::jsonvalues::{as_map, as_slice, as_str, go_int64, go_v, int_of, map_of, number};
use super::mapper::go_trim;
use super::{
    CODEX_EXECUTABLE, CODEX_ID, CleanupError, Context, Emit, Event, FILE_CHANGED, Image,
    ImageSender, Map, NOTICE, NewPlayerError, Options, PERMISSION_REQUESTED, PermissionError,
    Player, REASONING_DELTA, SESSION_STARTED, SendError, TEXT_DELTA, TOOL_FINISHED, TOOL_OUTPUT,
    TOOL_STARTED, USAGE, check_options, data, error_event, new_codex, permission_or_edit, text,
    turn_completed, valid_session_id,
};
use crate::gojson::{self, Value};
use crate::runner::{self, StreamError, StreamOptions, Unconfirmed};
use crate::watcher::gorel;

/// After a cancel, how long the app server gets before it is killed (Go: the
/// `time.AfterFunc(2*time.Second, ...)`).
const INTERRUPT_GRACE: Duration = Duration::from_secs(2);

/// A newline-delimited JSON-RPC stream to a child process (Go: `rpcConn`).
pub trait RpcConn: Send + Sync {
    /// Writes one line.
    ///
    /// # Errors
    ///
    /// The write failed.
    fn write_line(&self, data: &[u8]) -> Result<(), StreamError>;
    /// Calls `f` for every line until it returns false or the stream ends.
    ///
    /// # Errors
    ///
    /// Reading stopped early.
    fn lines(&self, f: &mut dyn FnMut(&str) -> bool) -> Result<(), StreamError>;
    /// Closes stdin.
    fn close_stdin(&self);
    /// Stops the process tree.
    ///
    /// # Errors
    ///
    /// [`Unconfirmed`] when something may still be running.
    fn kill(&self) -> Result<(), Unconfirmed>;
    /// What the process wrote to stderr.
    fn stderr(&self) -> String;
}

impl RpcConn for runner::Process {
    fn write_line(&self, data: &[u8]) -> Result<(), StreamError> {
        runner::Process::write_line(self, data)
    }
    fn lines(&self, f: &mut dyn FnMut(&str) -> bool) -> Result<(), StreamError> {
        runner::Process::lines(self, f)
    }
    fn close_stdin(&self) {
        runner::Process::close_stdin(self);
    }
    fn kill(&self) -> Result<(), Unconfirmed> {
        runner::Process::kill(self)
    }
    fn stderr(&self) -> String {
        runner::Process::stderr(self)
    }
}

/// Starts the app server in a folder (Go: the `dial` field).
pub type DialFn = Arc<dyn Fn(&str) -> Result<Arc<dyn RpcConn>, StartFailure> + Send + Sync>;

fn dial_codex_app(cwd: &str) -> Result<Arc<dyn RpcConn>, StartFailure> {
    let argv = [CODEX_EXECUTABLE.to_owned(), "app-server".to_owned()];
    let opts = StreamOptions {
        cwd: cwd.to_owned(),
        interactive: true,
        ..StreamOptions::default()
    };
    Ok(Arc::new(runner::start_stream(&argv, &opts)?))
}

/// The app server's sandbox, approval policy and the sandbox type it reports back, by
/// permission mode (Go: `codexApprovalPolicy`).
fn approval_policy(p: &str) -> [&'static str; 3] {
    match p {
        "read-only" => ["read-only", "never", "readOnly"],
        "full" => ["danger-full-access", "never", "dangerFullAccess"],
        _ => ["workspace-write", "untrusted", "workspaceWrite"],
    }
}

#[derive(Clone, Debug)]
struct PendingApproval {
    rpc_id: Value,
}

#[derive(Default)]
struct Shared {
    conn: Option<Arc<dyn RpcConn>>,
    /// By Orchestra request id.
    pending: HashMap<String, PendingApproval>,
}

/// Codex through `codex app-server` (Go: `CodexAppPlayer`).
pub struct CodexAppPlayer {
    opts: Mutex<Options>,
    dial: DialFn,
    shared: Mutex<Shared>,
    cleanup: CleanupState,
    spawn: SpawnFn,
}

impl fmt::Debug for CodexAppPlayer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CodexAppPlayer")
            .field("opts", &self.opts())
            .finish_non_exhaustive()
    }
}

/// Go's `NewCodexApp`.
///
/// # Errors
///
/// [`NewPlayerError`] for a bad permission, an unsafe session id or a folder that can't
/// be made absolute.
pub fn new_codex_app(opts: Options) -> Result<CodexAppPlayer, NewPlayerError> {
    Ok(CodexAppPlayer {
        opts: Mutex::new(check_options(opts)?),
        dial: Arc::new(dial_codex_app),
        shared: Mutex::new(Shared::default()),
        cleanup: CleanupState::default(),
        spawn: spawn_thread,
    })
}

/// Go's `NewCodexPlayer`: the app-server player, or the `codex exec` player when
/// `ORCHESTRA_CODEX_TRANSPORT=exec` (a fallback if a Codex update changes the
/// experimental app-server protocol).
///
/// # Errors
///
/// As the player's constructor.
pub fn new_codex_player(opts: Options) -> Result<Box<dyn Player>, NewPlayerError> {
    if std::env::var_os("ORCHESTRA_CODEX_TRANSPORT").is_some_and(|v| v == "exec") {
        return Ok(Box::new(new_codex(opts)?));
    }
    Ok(Box::new(new_codex_app(opts)?))
}

/// Go's `json.Marshal` of a message, written as one line.
fn write_rpc(conn: &dyn RpcConn, msg: &Value) -> Result<(), String> {
    let mut line = String::new();
    gojson::encode_compact(msg, true, &mut line).map_err(|err| err.to_string())?;
    conn.write_line(line.as_bytes())
        .map_err(|err| err.to_string())
}

impl CodexAppPlayer {
    /// The options, with the thread id seen so far.
    #[must_use]
    pub fn opts(&self) -> Options {
        self.opts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Replaces how the app server is started (tests use it).
    pub fn set_dial(&mut self, dial: DialFn) {
        self.dial = dial;
    }

    /// Replaces how the cancel watcher's thread is started.
    #[cfg(test)]
    pub(crate) fn set_spawn(&mut self, spawn: SpawnFn) {
        self.spawn = spawn;
    }

    fn shared(&self) -> MutexGuard<'_, Shared> {
        self.shared.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Ends the turn's connection on every way out (Go: the deferred cleanup in
/// `SendWithImages`): forget it and its approvals, kill first (that breaks the pipe,
/// which unblocks a write stuck on a server that stopped reading), then close stdin.
struct ConnGuard<'a> {
    player: &'a CodexAppPlayer,
    conn: Arc<dyn RpcConn>,
}

impl Drop for ConnGuard<'_> {
    fn drop(&mut self) {
        {
            let mut shared = self.player.shared();
            shared.conn = None;
            shared.pending.clear();
        }
        self.player.cleanup.record_stop(self.conn.kill());
        self.conn.close_stdin();
    }
}

/// On cancel: kill the server after [`INTERRUPT_GRACE`], and meanwhile ask it to
/// interrupt the turn (Go: the cancel goroutine). Dropping it ends the watch.
struct CancelWatch {
    stop: Context,
    local: Context,
}

impl CancelWatch {
    fn start(
        ctx: &Context,
        conn: &Arc<dyn RpcConn>,
        ids: &Arc<Mutex<(String, String)>>,
        spawn: SpawnFn,
    ) -> std::io::Result<Self> {
        let (stop, local) = (Context::new(), ctx.child());
        let (watch_stop, watch_local) = (stop.clone(), local.clone());
        let (conn, ids) = (Arc::clone(conn), Arc::clone(ids));
        spawn(Box::new(move || {
            watch_local.wait();
            if watch_stop.is_cancelled() {
                return;
            }
            let (thread_id, turn_id) = ids.lock().unwrap_or_else(PoisonError::into_inner).clone();
            if !thread_id.is_empty() && !turn_id.is_empty() {
                let target = Arc::clone(&conn);
                let _writer = thread::Builder::new().spawn(move || {
                    let msg = Value::Object(data([
                        ("jsonrpc", text("2.0")),
                        ("id", Value::Number(9999.0)),
                        ("method", text("turn/interrupt")),
                        (
                            "params",
                            Value::Object(data([
                                ("threadId", text(thread_id)),
                                ("turnId", text(turn_id)),
                            ])),
                        ),
                    ]));
                    let _sent = write_rpc(target.as_ref(), &msg);
                });
            }
            // The kill is what stops it; the interrupt is a courtesy to stop cleanly.
            if !watch_stop.wait_timeout(INTERRUPT_GRACE) {
                let _kept = conn.kill(); // recorded by the connection guard
            }
        }))?;
        Ok(Self { stop, local })
    }
}

impl Drop for CancelWatch {
    fn drop(&mut self) {
        self.stop.cancel();
        self.local.cancel();
    }
}

mod turn;
use turn::Turn;

/// Go's `insideFolder`: whether `path` is `root` or inside it.
fn inside_folder(root: &str, path: &str) -> bool {
    let up = format!("..{}", std::path::MAIN_SEPARATOR);
    gorel::rel(root, path).is_some_and(|rel| {
        !orchestra_platform::gopath::is_abs(orchestra_platform::gopath::Style::NATIVE, &rel)
            && rel != ".."
            && !rel.starts_with(&up)
    })
}

/// Go's `relativeTo`: paths inside the project relative to it, with `/`.
fn relative_to(root: &str, path: &str) -> String {
    match gorel::rel(root, path) {
        Some(rel)
            if !rel.starts_with("..")
                && !orchestra_platform::gopath::is_abs(
                    orchestra_platform::gopath::Style::NATIVE,
                    &rel,
                ) =>
        {
            if cfg!(windows) {
                rel.replace('\\', "/")
            } else {
                rel
            }
        }
        _ => path.to_owned(),
    }
}

/// Go's `randomNonce`: 4 random bytes in hex, or the clock if there is no randomness.
fn random_nonce() -> String {
    let mut bytes = [0u8; 4];
    if getrandom::fill(&mut bytes).is_err() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        return format!("{nanos:x}");
    }
    bytes.iter().fold(String::new(), |mut out, b| {
        let _ = write!(out, "{b:02x}");
        out
    })
}

/// Go's `lastNonEmptyLine`.
fn last_non_empty_line(s: &str) -> &str {
    go_trim(go_trim(s).rsplit('\n').next().unwrap_or(""))
}

impl Player for CodexAppPlayer {
    /// `codex`: a different transport for the same agent.
    fn id(&self) -> &str {
        CODEX_ID
    }

    fn session_id(&self) -> String {
        self.opts().session_id
    }

    fn send(&self, ctx: &Context, prompt: &str, emit: Emit<'_>) -> Result<(), SendError> {
        self.send_with_images(ctx, prompt, &[], emit)
    }

    fn answer_permission(&self, request_id: &str, allow: bool) -> Result<(), PermissionError> {
        let (req, conn) = {
            let mut shared = self.shared();
            let req = shared.pending.remove(request_id);
            (req, shared.conn.clone())
        };
        let (Some(req), Some(conn)) = (req, conn) else {
            return Err(PermissionError::NotPending);
        };
        let decision = if allow { "accept" } else { "decline" };
        let msg = Value::Object(data([
            ("jsonrpc", text("2.0")),
            ("id", req.rpc_id),
            (
                "result",
                Value::Object(data([("decision", text(decision))])),
            ),
        ]));
        write_rpc(conn.as_ref(), &msg).map_err(PermissionError::Write)
    }

    fn cleanup(&self) -> Result<(), CleanupError> {
        self.cleanup.get()
    }

    fn image_sender(&self) -> Option<&dyn ImageSender> {
        Some(self)
    }
}

impl ImageSender for CodexAppPlayer {
    /// The app server reads local image files (`localImage` input).
    fn accepts_images(&self) -> bool {
        true
    }

    fn send_with_images(
        &self,
        ctx: &Context,
        prompt: &str,
        images: &[Image],
        emit: Emit<'_>,
    ) -> Result<(), SendError> {
        let cwd = self.opts().cwd;
        let conn = match (self.dial)(&cwd) {
            Ok(conn) => conn,
            Err(err) => {
                self.cleanup.record_start(err.cleanup_error());
                emit(error_event(&format!(
                    "Could not start `codex app-server`: {}",
                    err.message
                )));
                emit(turn_completed("error"));
                return Ok(());
            }
        };
        self.shared().conn = Some(Arc::clone(&conn));
        let guard = ConnGuard {
            player: self,
            conn: Arc::clone(&conn),
        };
        let ids = Arc::new(Mutex::new((String::new(), String::new())));
        let mut t = Turn {
            p: self,
            conn: conn.as_ref(),
            emit,
            cwd,
            next_id: 0,
            waiting: HashMap::new(),
            ids: Arc::clone(&ids),
            thread_id: String::new(),
            files: HashMap::new(),
            usage: [0; 3],
            nonce: random_nonce(),
            images,
            done: false,
            failure: String::new(),
        };
        let watch = match CancelWatch::start(ctx, &conn, &ids, self.spawn) {
            Ok(watch) => watch,
            Err(err) => {
                // A cancel could not stop the server: stop it now (the guard kills it).
                t.emit(error_event(&format!(
                    "Could not watch `codex app-server` for a cancel, so it was stopped: {err}"
                )));
                t.emit(turn_completed("error"));
                drop(guard);
                return Ok(());
            }
        };
        let client = data([(
            "clientInfo",
            Value::Object(data([
                ("name", text("agent-orchestra")),
                ("version", text("0.1.0")),
            ])),
        )]);
        if let Err(err) = t.request("initialize", client) {
            t.failure = err;
        }
        if t.failure.is_empty() {
            let _read = conn.lines(&mut |line| {
                if ctx.is_cancelled() {
                    return false;
                }
                // Anything that isn't a JSON-RPC object is skipped.
                let Ok(value) = gojson::decode(line.as_bytes()) else {
                    return true;
                };
                match &value {
                    Value::Object(msg) => t.handle(prompt, msg),
                    // Go decodes `null` into a nil map, which has no method and no id.
                    Value::Null => {}
                    _ => return true,
                }
                !t.done && t.failure.is_empty()
            });
        }
        let result = if ctx.is_cancelled() {
            Err(SendError::Cancelled)
        } else {
            if !t.done {
                let msg = if t.failure.is_empty() {
                    let mut msg = "codex app-server ended before the turn finished".to_owned();
                    let stderr = conn.stderr();
                    let tail = last_non_empty_line(&stderr);
                    if !tail.is_empty() {
                        msg.push_str(": ");
                        msg.push_str(tail);
                    }
                    msg
                } else {
                    std::mem::take(&mut t.failure)
                };
                t.emit(error_event(&msg));
                t.emit(turn_completed("error"));
            }
            Ok(())
        };
        drop(watch);
        drop(guard);
        result
    }
}

#[cfg(test)]
#[path = "codexapp_tests.rs"]
mod tests;
