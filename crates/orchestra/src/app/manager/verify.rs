//! Verify (Go: `Verify`, `startVerify` and `endVerifyCleanup` in
//! `internal/app/review.go`): runs the project's `pipeline.verify_command` in the
//! session's folder, in the background.
//!
//! The command comes from the project folder's `orchestra.json`, not the worktree's, so
//! an agent can't change what Verify runs by editing its own copy. Verification runs
//! the session's code (its tests), so it is only as safe as that code.

use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::time::Duration;

use super::hold::Hold;
use super::review::already_closed;
use super::{ApiError, Manager, closed_status, error_map, event, panic_text, with_store};
use crate::core::config;
use crate::gojson::Value;
use crate::runner::{Command, Options, RunResult, Runner, Unconfirmed};
use crate::store::{VerifyOutcome, py_strip};

/// Go's `defaultVerifyTime`.
pub(super) const DEFAULT_VERIFY_TIME: Duration = Duration::from_secs(10 * 60);
/// Go's `verifyOutputBytes`: how much of the output's end is published.
const VERIFY_OUTPUT_BYTES: usize = 8 * 1024;

/// Runs a shell command in a folder (Go: `runVerify`).
pub(super) type VerifyRunner = Arc<dyn Fn(&str, &str, &Options) -> RunResult + Send + Sync>;

pub(super) fn default_runner() -> VerifyRunner {
    Arc::new(|folder, command, opts| Runner::new(folder).run(&Command::shell(command), opts))
}

/// A verification that holds its folder and is recorded as pending cleanup.
struct VerifyJob {
    manager: Arc<Manager>,
    sid: String,
    folder: String,
    command: String,
    timeout: Duration,
    hold: Hold,
}

impl Manager {
    /// Starts verifying in the background; `verify.started` and later `verify.result`
    /// are published (Go: `Verify`).
    ///
    /// # Errors
    ///
    /// A 409 for a closed session or a busy folder; a 400 without a verify command or
    /// with an `orchestra.json` that can't be read; a 500 when the pending cleanup
    /// can't be saved.
    pub(crate) fn verify(self: &Arc<Self>, sid: &str) -> Result<(), ApiError> {
        // The thread exists before anything is held or saved (see `docs/rust/PORTING.md`
        // on threads that can't start).
        let thread = self.park()?;
        let job = self.start_verify(sid)?;
        let running = self.jobs.start();
        // The parked thread is waiting, so sending cannot fail.
        let _ = thread.send(Box::new(move || {
            let _running = running;
            job.run();
        }));
        Ok(())
    }

    /// Whether the session's project has a verify command (Go: `verifyConfigured`).
    pub(super) fn verify_configured(&self, sid: &str) -> bool {
        with_store(&self.store, |s| s.project(&s.session(sid)?.project_id))
            .ok()
            .and_then(|project| config::load(&project.path).ok())
            .and_then(|cfg| cfg.pipeline.verify_command)
            .is_some_and(|command| !py_strip(&command).is_empty())
    }

    /// Verifies on this thread, for a run. Errors as [`Manager::verify`].
    pub(super) fn verify_now(self: &Arc<Self>, sid: &str) -> Result<VerifyOutcome, ApiError> {
        Ok(self.start_verify(sid)?.run())
    }

    /// Go's `startVerify`: checks, holds the folder and publishes `verify.started`.
    fn start_verify(self: &Arc<Self>, sid: &str) -> Result<VerifyJob, ApiError> {
        let session = with_store(&self.store, |s| s.session(sid))?;
        if closed_status(&session.status) {
            return Err(already_closed(&session));
        }
        let project = with_store(&self.store, |s| s.project(&session.project_id))?;
        let cfg = config::load(&project.path)
            .map_err(|err| ApiError::Request(format!("orchestra.json could not be read: {err}")))?;
        let command = cfg
            .pipeline
            .verify_command
            .filter(|command| !py_strip(command).is_empty())
            .ok_or_else(|| {
                ApiError::Request(
                    "Set pipeline.verify_command in the project's orchestra.json to use Verify"
                        .to_owned(),
                )
            })?;
        let folder = self.folder_of(&session)?;
        let timeout = self.verify_timeout;
        let lease = i64::try_from(timeout.as_secs())
            .unwrap_or(i64::MAX)
            .saturating_add(60);
        let hold = self.hold(sid, lease, &[&folder])?;
        // Saved before anything starts, so a crash during Verify leaves the folder
        // blocked.
        with_store(&self.store, |s| s.begin_cleanup(sid))?;
        self.publish_quiet(
            sid,
            &event(
                "verify.started",
                vec![
                    ("command", Value::String(command.clone())),
                    ("message", Value::String(format!("Verifying: {command}"))),
                ],
            ),
        );
        Ok(VerifyJob {
            manager: Arc::clone(self),
            sid: sid.to_owned(),
            folder,
            command,
            timeout,
            hold,
        })
    }

    /// Go's `endVerifyCleanup`: unblocks the session if Verify's processes are
    /// confirmed stopped, and says whether it did. Otherwise, or if that can't be
    /// saved, the session is `cleanup_failed` and stays blocked until the user
    /// confirms, as after a turn.
    fn end_verify_cleanup(&self, sid: &str, cleanup: Option<&Unconfirmed>) -> bool {
        let problem = match cleanup {
            Some(err) => err.to_string(),
            None => match with_store(&self.store, |s| s.end_cleanup(sid)) {
                Ok(()) => return true,
                Err(err) => format!("saving the end of Verify: {err}"),
            },
        };
        self.log(&format!(
            "orchestra app: Verify cleanup failed for session {sid}: {problem}"
        ));
        if let Err(err) = with_store(&self.store, |s| s.end_turn(sid, "cleanup_failed", false)) {
            self.log(&format!(
                "orchestra app: status update failed for session {sid}: {err}"
            ));
        }
        self.publish_quiet(sid, &error_map("Verify cleanup failed; the folder is blocked until leftover processes are stopped and confirmed."));
        false
    }
}

impl VerifyJob {
    /// Runs the command, unblocks or keeps blocking the folder, and publishes
    /// `verify.result`.
    fn run(self) -> VerifyOutcome {
        let Self {
            manager: m,
            sid,
            folder,
            command,
            timeout,
            hold,
        } = self;
        let opts = Options {
            // cmd.exe would otherwise run a planted npm.cmd or go.bat from the folder
            // before the real tool on PATH.
            env: BTreeMap::from([(
                "NoDefaultCurrentDirectoryInExePath".to_owned(),
                "1".to_owned(),
            )]),
            timeout,
            stop: m.closing.clone(),
            ..Options::default()
        };
        // A panic (Go would crash) can't tell whether the command stopped, so it
        // counts as unconfirmed and the folder stays blocked.
        let res = catch_unwind(AssertUnwindSafe(|| {
            (m.run_verify)(&folder, &command, &opts)
        }))
        .unwrap_or_else(|payload| RunResult {
            exit_code: -1,
            stderr: panic_text(&*payload),
            cleanup: Some(Unconfirmed::plain()),
            ..RunResult::default()
        });
        if m.end_verify_cleanup(&sid, res.cleanup.as_ref()) {
            drop(hold);
        } else {
            hold.keep_locked();
        }
        let message = result_message(&res);
        #[expect(clippy::cast_precision_loss, reason = "Go's encoder writes an int")]
        let exit_code = res.exit_code as f64;
        m.publish_quiet(
            &sid,
            &event(
                "verify.result",
                vec![
                    ("ok", Value::Bool(res.success)),
                    ("exit_code", Value::Number(exit_code)),
                    ("duration_seconds", Value::Number(res.duration_seconds)),
                    ("command", Value::String(command)),
                    (
                        "output",
                        Value::String(output_tail(&res.stdout, &res.stderr)),
                    ),
                    ("message", Value::String(message.clone())),
                ],
            ),
        );
        VerifyOutcome {
            ok: res.success,
            message,
        }
    }
}

/// The result in words, with the duration to a tenth of a second.
fn result_message(res: &RunResult) -> String {
    let (exit, seconds) = (res.exit_code, res.duration_seconds);
    if res.cleanup.is_some() {
        format!(
            "Verification could not confirm that its processes stopped (exit {exit}) in {seconds:.1}s"
        )
    } else if res.success {
        format!("Verification passed in {seconds:.1}s")
    } else {
        format!("Verification failed (exit {exit}) in {seconds:.1}s")
    }
}

/// Both outputs, trimmed, cut to the last 8 KiB. Go cuts at a byte, and its encoder
/// writes each byte of a split character as U+FFFD; so does this.
fn output_tail(stdout: &str, stderr: &str) -> String {
    let output = format!("{stdout}\n{stderr}");
    let output = output.trim();
    if output.len() <= VERIFY_OUTPUT_BYTES {
        return output.to_owned();
    }
    let tail = &output.as_bytes()[output.len() - VERIFY_OUTPUT_BYTES..];
    format!("[earlier output cut]\n{}", String::from_utf8_lossy(tail))
}

#[cfg(test)]
#[path = "verify_tests.rs"]
mod tests;
