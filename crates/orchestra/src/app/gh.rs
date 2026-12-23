//! Go's `runGH` (`internal/app/review.go`): the GitHub CLI, which opens pull requests.
//! It runs in the project folder with the user's own sign-in and never prompts.

use std::time::{Duration, Instant};

use orchestra_platform::find;

use super::ApiError;
use super::gitread::decode_replace;
use super::gitrun::{Launch, last_line, run};
use crate::gitsync::hide_credentials;

/// Go's `ghTimeout`.
const GH_TIMEOUT: Duration = Duration::from_secs(90);
/// Go's stdout `capWriter`.
const OUTPUT_LIMIT: usize = 64 * 1024;

/// Runs `gh` in `cwd` and returns what it printed (Go: `runGH`).
///
/// # Errors
///
/// A 400 when `gh` isn't installed; a 409 when cmd.exe would reinterpret the arguments
/// (Windows, Go's `shimGuard`), the time ran out or `gh` failed, with the last line it
/// printed on stderr and credentials taken out of URLs.
pub(crate) fn run_gh(cwd: &str, args: &[&str]) -> Result<String, ApiError> {
    run_gh_for(GH_TIMEOUT, cwd, args)
}

fn run_gh_for(timeout: Duration, cwd: &str, args: &[&str]) -> Result<String, ApiError> {
    let Some(gh) = find::resolve("gh") else {
        return Err(ApiError::Request(
            "The GitHub CLI (gh) is not installed".to_owned(),
        ));
    };
    let deadline = Instant::now().checked_add(timeout);
    let expired = || deadline.is_some_and(|d| Instant::now() >= d);
    let timed_out = || ApiError::Conflict("gh timed out".to_owned());
    if cfg!(windows) {
        // Go gives `exec.Command` the path it found, so that is also the name.
        find::check_shim_command(&gh, &gh.to_string_lossy(), args)
            .map_err(|err| ApiError::Conflict(err.to_string()))?;
    }
    if expired() {
        return Err(timed_out());
    }
    let ran = run(&Launch {
        program: &gh,
        argv: args,
        cwd: Some(cwd),
        env: &[("GH_PROMPT_DISABLED", "1"), ("GIT_TERMINAL_PROMPT", "0")],
        stdout_limit: OUTPUT_LIMIT,
        timeout: deadline.map_or(timeout, |d| d.saturating_duration_since(Instant::now())),
    });
    // As in `git_run`: past the deadline the result is the timeout however gh ended.
    if expired() || ran.as_ref().is_ok_and(|ran| ran.timed_out) {
        return Err(timed_out());
    }
    let failed = |stderr: &str| {
        let line = hide_credentials(last_line(stderr));
        ApiError::Conflict(format!("gh failed: {line}"))
    };
    // Go shows only stderr, which is empty when gh couldn't be started.
    let ran = ran.map_err(|_| failed(""))?;
    if ran.failure.is_some() {
        return Err(failed(&decode_replace(&ran.stderr)));
    }
    Ok(decode_replace(&ran.stdout))
}

#[cfg(test)]
#[path = "gh_tests.rs"]
mod tests;
