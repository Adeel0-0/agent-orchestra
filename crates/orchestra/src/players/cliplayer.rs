//! A CLI backend run as a streaming process (Go: `CLIBackend` and `CLIPlayer` in
//! `internal/players/base.go`).

use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};

use orchestra_platform::process::StartError;

use super::cleanup::{CleanupState, SpawnFn, spawn_thread};
use super::{
    CleanupError, Context, Emit, Event, Image, ImageSender, Mapper, NewPlayerError, Options,
    PermissionError, Player, SESSION_STARTED, SendError, check_options, error_event,
    turn_completed, valid_session_id,
};
use crate::gojson;
use crate::runner::{self, StartStreamError, StreamError, StreamOptions, Unconfirmed};

/// A command and the text for its stdin (`None`: no stdin).
pub type BuiltCommand = (Vec<String>, Option<String>);

/// What a CLI player provides: how to run one turn and how to read it (Go:
/// `CLIBackend`, and `ImageCommandBuilder` for the image methods).
pub trait CliBackend: Send + Sync {
    /// The argv and the text for stdin. Prompts go on stdin whenever the CLI allows it:
    /// npm CLIs are `cmd.exe` shims on Windows.
    fn build_command(&self, prompt: &str, opts: &Options) -> BuiltCommand;
    /// A new mapper for one turn.
    fn new_mapper(&self, cwd: &str) -> Box<dyn Mapper>;
    /// Whether the backend can pass images (Go: it implements `ImageCommandBuilder`).
    fn accepts_images(&self) -> bool {
        false
    }
    /// The command for a turn with images (Go: `BuildImageCommand`); only called when
    /// [`CliBackend::accepts_images`] is true.
    ///
    /// # Errors
    ///
    /// [`CommandError`] when an image can't be read.
    fn build_image_command(
        &self,
        _prompt: &str,
        _images: &[Image],
        _opts: &Options,
    ) -> Result<BuiltCommand, CommandError> {
        // Never called for a backend that takes no images; a backend that says it takes
        // them must build the command itself rather than drop them.
        Err(CommandError("this agent cannot take images".to_owned()))
    }
}

/// A command with images couldn't be built, in Go's words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandError(pub String);

impl fmt::Display for CommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for CommandError {}

/// The part of a streaming process that a CLI player uses (Go: `CLIProcess`).
pub trait CliProcess: Send + Sync {
    /// Calls `f` for every stdout line until it returns false or stdout ends.
    ///
    /// # Errors
    ///
    /// Reading stopped early.
    fn lines(&self, f: &mut dyn FnMut(&str) -> bool) -> Result<(), StreamError>;
    /// Waits for the exit and returns the exit code.
    fn wait(&self) -> i64;
    /// Stops the process tree.
    ///
    /// # Errors
    ///
    /// [`Unconfirmed`] when something may still be running.
    fn kill(&self) -> Result<(), Unconfirmed>;
    /// What the process wrote to stderr.
    fn stderr(&self) -> String;
}

impl CliProcess for runner::Process {
    fn lines(&self, f: &mut dyn FnMut(&str) -> bool) -> Result<(), StreamError> {
        runner::Process::lines(self, f)
    }
    fn wait(&self) -> i64 {
        runner::Process::wait(self)
    }
    fn kill(&self) -> Result<(), Unconfirmed> {
        runner::Process::kill(self)
    }
    fn stderr(&self) -> String {
        runner::Process::stderr(self)
    }
}

/// A process that couldn't be started: Go's error text, and whether something may still
/// be running (Go: `errors.Is(err, proctree.ErrUnconfirmed)`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StartFailure {
    /// The error, in Go's words.
    pub message: String,
    /// Whether the start may have left processes running.
    pub unconfirmed: bool,
}

impl From<StartStreamError> for StartFailure {
    fn from(err: StartStreamError) -> Self {
        let unconfirmed = matches!(
            &err,
            StartStreamError::Group(
                StartError::NoJobObject { cleanup, .. } | StartError::Resume { cleanup, .. }
            ) if !cleanup.is_empty()
        );
        Self {
            message: err.to_string(),
            unconfirmed,
        }
    }
}

impl StartFailure {
    /// What `Cleanup` keeps from this failure (Go: `recordStart`).
    pub(crate) fn cleanup_error(&self) -> Option<CleanupError> {
        self.unconfirmed
            .then(|| CleanupError::Start(self.message.clone()))
    }
}

/// Starts a CLI (Go: the `Start` field; `None` there means `runner.StartStream`).
pub type StartFn = Arc<
    dyn Fn(&[String], &StreamOptions) -> Result<Arc<dyn CliProcess>, StartFailure> + Send + Sync,
>;

/// Go's `runner.StartStream` as a [`StartFn`].
pub(crate) fn start_stream(
    argv: &[String],
    opts: &StreamOptions,
) -> Result<Arc<dyn CliProcess>, StartFailure> {
    let proc = runner::start_stream(argv, opts)?;
    Ok(Arc::new(proc))
}

/// Runs a [`CliBackend`] as a streaming process (Go: `CLIPlayer`).
pub struct CliPlayer {
    player_id: String,
    backend: Box<dyn CliBackend>,
    opts: Mutex<Options>,
    start: StartFn,
    cleanup: CleanupState,
    spawn: SpawnFn,
}

impl fmt::Debug for CliPlayer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CliPlayer")
            .field("player_id", &self.player_id)
            .field("opts", &self.opts())
            .finish_non_exhaustive()
    }
}

impl CliPlayer {
    /// Go's `NewCLIPlayer`: validates the options and resolves the folder.
    ///
    /// # Errors
    ///
    /// [`NewPlayerError`] for a bad permission, an unsafe session id or a folder that
    /// can't be made absolute.
    pub fn new(
        id: &str,
        backend: Box<dyn CliBackend>,
        opts: Options,
    ) -> Result<Self, NewPlayerError> {
        Ok(Self {
            player_id: id.to_owned(),
            backend,
            opts: Mutex::new(check_options(opts)?),
            start: Arc::new(start_stream),
            cleanup: CleanupState::default(),
            spawn: spawn_thread,
        })
    }

    /// The options, with the session id seen so far.
    #[must_use]
    pub fn opts(&self) -> Options {
        self.opts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Replaces how the CLI is started (Go: setting `Start`; tests use it).
    pub fn set_start(&mut self, start: StartFn) {
        self.start = start;
    }

    /// Replaces how the cancel watcher's thread is started.
    #[cfg(test)]
    pub(crate) fn set_spawn(&mut self, spawn: SpawnFn) {
        self.spawn = spawn;
    }

    fn send_command(
        &self,
        ctx: &Context,
        command: BuiltCommand,
        emit: Emit<'_>,
    ) -> Result<(), SendError> {
        let (argv, stdin) = command;
        let cwd = self.opts().cwd;
        let mut mapper = self.backend.new_mapper(&cwd);
        let stream_opts = StreamOptions {
            cwd,
            stdin,
            ..StreamOptions::default()
        };
        let proc = match (self.start)(&argv, &stream_opts) {
            Ok(proc) => proc,
            Err(err) => {
                self.cleanup.record_start(err.cleanup_error());
                for e in mapper.finish(-1, &err.message) {
                    emit(e);
                }
                return Ok(());
            }
        };
        // Stopped on every way out, including a panic in emit.
        let (stop, watching) = StopOnDrop::new(ctx, &proc, &self.cleanup, self.spawn);
        if let Err(err) = watching {
            // A cancel could not stop the agent until its next line: stop it now.
            drop(stop);
            let message =
                format!("Could not watch the agent for a cancel, so it was stopped: {err}");
            for e in mapper.finish(-1, &message) {
                emit(e);
            }
            return Ok(());
        }
        let read = proc.lines(&mut |line| {
            if ctx.is_cancelled() {
                return false;
            }
            // CLIs occasionally print plain text; it is not an event.
            let Some(obj) = gojson::decode(line.as_bytes())
                .ok()
                .and_then(gojson::Value::into_object)
            else {
                return true;
            };
            for e in mapper.feed(&obj) {
                self.note_session(&e);
                emit(e);
            }
            true
        });
        if ctx.is_cancelled() {
            drop(stop);
            return Err(SendError::Cancelled);
        }
        if read.is_err() {
            // Reading stopped early (for example, a line was too long). Nothing empties
            // the CLI's output now, so it could block forever instead of exiting.
            let _kept = proc.kill();
        }
        let (mut code, mut detail) = (proc.wait(), proc.stderr());
        if let Err(err) = read {
            // Some output is lost, so even exit code 0 is not a success.
            code = -1;
            detail = format!("Could not read all of the agent's output: {err}");
        }
        for e in mapper.finish(code, &detail) {
            emit(e);
        }
        drop(stop);
        Ok(())
    }

    fn note_session(&self, e: &Event) {
        if e.kind != SESSION_STARTED {
            return;
        }
        let id = e.str("backend_session_id");
        if !id.is_empty() && valid_session_id(id) {
            id.clone_into(
                &mut self
                    .opts
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .session_id,
            );
        }
    }
}

/// Kills the process when the turn ends and records the result (Go: the deferred
/// `close(stop)` and `recordStop(proc.Kill())`). Until then a thread kills it as soon
/// as the turn's context is cancelled.
struct StopOnDrop<'a> {
    local: Context,
    proc: &'a Arc<dyn CliProcess>,
    cleanup: &'a CleanupState,
}

impl<'a> StopOnDrop<'a> {
    /// The guard, and whether its watcher thread started.
    fn new(
        ctx: &Context,
        proc: &'a Arc<dyn CliProcess>,
        cleanup: &'a CleanupState,
        spawn: SpawnFn,
    ) -> (Self, std::io::Result<()>) {
        let local = ctx.child();
        let (watch, turn, target) = (local.clone(), ctx.clone(), Arc::clone(proc));
        let watching = spawn(Box::new(move || {
            watch.wait();
            if turn.is_cancelled() {
                let _kept = target.kill(); // the drop below records the same result
            }
        }));
        let guard = Self {
            local,
            proc,
            cleanup,
        };
        (guard, watching)
    }
}

impl Drop for StopOnDrop<'_> {
    fn drop(&mut self) {
        self.local.cancel();
        self.cleanup.record_stop(self.proc.kill());
    }
}

impl Player for CliPlayer {
    fn id(&self) -> &str {
        &self.player_id
    }

    fn session_id(&self) -> String {
        self.opts().session_id
    }

    fn send(&self, ctx: &Context, prompt: &str, emit: Emit<'_>) -> Result<(), SendError> {
        let command = self.backend.build_command(prompt, &self.opts());
        self.send_command(ctx, command, emit)
    }

    fn answer_permission(&self, _: &str, _: bool) -> Result<(), PermissionError> {
        Err(PermissionError::Unsupported)
    }

    fn cleanup(&self) -> Result<(), CleanupError> {
        self.cleanup.get()
    }

    fn image_sender(&self) -> Option<&dyn ImageSender> {
        Some(self)
    }
}

impl ImageSender for CliPlayer {
    fn accepts_images(&self) -> bool {
        self.backend.accepts_images()
    }

    fn send_with_images(
        &self,
        ctx: &Context,
        prompt: &str,
        images: &[Image],
        emit: Emit<'_>,
    ) -> Result<(), SendError> {
        if !self.backend.accepts_images() || images.is_empty() {
            return self.send(ctx, prompt, emit);
        }
        match self
            .backend
            .build_image_command(prompt, images, &self.opts())
        {
            Ok(command) => self.send_command(ctx, command, emit),
            Err(err) => {
                emit(error_event(&format!("Could not attach the images: {err}")));
                emit(turn_completed("error"));
                Ok(())
            }
        }
    }
}

#[cfg(test)]
#[path = "cliplayer_tests.rs"]
mod tests;
