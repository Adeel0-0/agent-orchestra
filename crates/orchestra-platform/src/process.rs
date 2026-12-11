//! Starts a command in its own process group, so that the whole tree it starts can be
//! stopped and checked later (Go: `processGroup` in `internal/runner/procgroup_*.go`).

#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

use std::error::Error;
use std::fmt;
use std::io;
use std::process::{Child, Command};

#[cfg(unix)]
pub use unix::Group;
#[cfg(unix)]
use unix::prepare;
#[cfg(windows)]
pub use windows::Group;
#[cfg(windows)]
use windows::prepare;
#[cfg(windows)]
pub use windows::stop_inheriting_std_handles;

/// Does nothing on Linux and macOS: Rust opens every file and pipe there with
/// close-on-exec, and a child's stdin, stdout and stderr are replaced when it starts,
/// so a child only gets what it is given, as in Go. See the Windows version.
///
/// # Errors
///
/// None.
#[cfg(unix)]
pub fn stop_inheriting_std_handles() -> io::Result<()> {
    Ok(())
}

use std::time::Duration;

use crate::proctree::{TIMEOUT, reap};
use crate::text::os_message;

/// How long a command that failed to start in its group may take to be reaped (Go:
/// `pipeGrace + proctree.Timeout`).
const REAP_LIMIT: Duration = TIMEOUT.saturating_add(Duration::from_secs(5));

/// Go's `ErrNoJobObject`, the start of a [`StartError::NoJobObject`] message.
const NO_JOB_OBJECT: &str = "Windows did not let Orchestra put the agent in a Job Object \
    (another job on this computer may prevent it), so the agent was not started: \
    the processes it starts could not be stopped or checked";

/// Starts `cmd` in a new process group (a Job Object on Windows), so that
/// [`Group::kill`] and [`Group::confirm_stopped`] reach everything it starts (Go: the
/// group steps of `runner.StartStream`). Starting, joining the group and resuming are one
/// step, so a command can never run outside its group by mistake.
///
/// With `need_job`, a command that Windows won't put in a Job Object is never run: it is
/// ended while still suspended and waited for. Without it, the command runs anyway, and
/// [`Group::confirm_stopped`] then always reports that its tree can't be checked.
///
/// # Errors
///
/// [`StartError`] if the group can't be made, the command can't start, or (Windows) it
/// can't join the job or be resumed. The command is not running afterwards.
pub fn spawn(cmd: &mut Command, need_job: bool) -> Result<(Child, Group), StartError> {
    prepare(cmd);
    spawn_with(cmd, |group, child| group.started(child, need_job))
}

/// [`spawn`] for the commands models run (Go: the shell tool's `Setsid`): on Linux and
/// macOS the command also starts a new session, so it has no controlling terminal. Its
/// group id is still its pid, so [`Group`] works the same. On Windows it is [`spawn`].
///
/// # Errors
///
/// As [`spawn`].
pub fn spawn_in_session(cmd: &mut Command, need_job: bool) -> Result<(Child, Group), StartError> {
    #[cfg(unix)]
    unix::prepare_session(cmd);
    #[cfg(windows)]
    prepare(cmd);
    spawn_with(cmd, |group, child| group.started(child, need_job))
}

/// [`spawn`] with the group step passed in, so tests can make it fail. After a failure
/// it cleans up like Go's `StartStream`, and adds what couldn't be confirmed to the
/// error. Dropping the group then closes the job, which ends anything left in it. The
/// caller has already prepared `cmd`.
fn spawn_with(
    cmd: &mut Command,
    start: impl FnOnce(&mut Group, &Child) -> Result<(), StartError>,
) -> Result<(Child, Group), StartError> {
    let mut group = Group::new()?;
    let mut child = cmd.spawn().map_err(StartError::Spawn)?;
    let Err(mut err) = start(&mut group, &child) else {
        return Ok((child, group));
    };
    let mut cleanup = Vec::new();
    if matches!(err, StartError::NoJobObject { .. }) {
        // Still suspended: it has run nothing, so ending it and collecting its exit is
        // enough. Like Go, the kill error only matters if the exit can't be collected.
        let killed = child.kill();
        if let Err(reaped) = reap(move || child.wait(), REAP_LIMIT) {
            if let Err(kill) = killed {
                cleanup.push(os_message(&kill));
            }
            cleanup.push(reaped.to_string());
        }
    } else {
        // It may have run before the error: collect its exit and check its tree.
        if let Err(reaped) = reap(move || child.wait(), REAP_LIMIT) {
            cleanup.push(reaped.to_string());
        }
        if let Err(stopped) = group.confirm_stopped(TIMEOUT) {
            cleanup.push(stopped.to_string());
        }
    }
    err.add_cleanup(cleanup);
    Err(err)
}

/// Setting up a command's process group failed.
#[derive(Debug)]
#[non_exhaustive]
pub enum StartError {
    /// The Job Object couldn't be created (Windows).
    #[cfg(windows)]
    Job(crate::proctree::windows::JobError),
    /// The command couldn't be started.
    Spawn(io::Error),
    /// Windows refused to put a command that needs a job into one (Go:
    /// `ErrNoJobObject`). The command was ended before it ran anything.
    #[non_exhaustive]
    NoJobObject {
        /// Why Windows refused.
        source: io::Error,
        /// What couldn't be confirmed while ending the command, if anything.
        cleanup: Vec<String>,
    },
    /// The suspended command couldn't be resumed. Its tree was asked to stop.
    #[non_exhaustive]
    Resume {
        /// What failed, in Go's words.
        reason: String,
        /// What couldn't be confirmed while stopping its tree, if anything.
        cleanup: Vec<String>,
    },
}

impl StartError {
    fn add_cleanup(&mut self, more: Vec<String>) {
        match self {
            Self::NoJobObject { cleanup, .. } | Self::Resume { cleanup, .. } => {
                cleanup.extend(more);
            }
            #[cfg(windows)]
            Self::Job(_) => {}
            Self::Spawn(_) => {}
        }
    }
}

/// Adds each cleanup failure on its own line, like Go's `errors.Join`.
fn write_cleanup(f: &mut fmt::Formatter<'_>, cleanup: &[String]) -> fmt::Result {
    for failure in cleanup {
        writeln!(f)?;
        f.write_str(failure)?;
    }
    Ok(())
}

impl fmt::Display for StartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            #[cfg(windows)]
            Self::Job(err) => err.fmt(f),
            Self::Spawn(err) => f.write_str(&os_message(err)),
            Self::NoJobObject { source, cleanup } => {
                write!(f, "{NO_JOB_OBJECT} ({})", os_message(source))?;
                write_cleanup(f, cleanup)
            }
            Self::Resume { reason, cleanup } => {
                f.write_str(reason)?;
                write_cleanup(f, cleanup)
            }
        }
    }
}

impl Error for StartError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            #[cfg(windows)]
            Self::Job(err) => Some(err),
            Self::Spawn(source) | Self::NoJobObject { source, .. } => Some(source),
            Self::Resume { .. } => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command};
    use std::thread;
    use std::time::{Duration, Instant};

    use crate::proctree::TIMEOUT;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir()
                .join(format!("orchestra-process-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A shell command that leaves a background process, which writes `marker` if it is
    /// still alive 3 seconds later, then runs `then`.
    fn shell(marker: &Path, then: &str) -> Command {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            let mut cmd =
                Command::new(crate::proctree::windows::system_program("cmd.exe").unwrap());
            cmd.raw_arg(format!(
                "/c \"start /b cmd /c \"ping -n 4 127.0.0.1 >nul & echo alive>\"{}\"\" & {then}\"",
                marker.display()
            ));
            cmd
        }
        #[cfg(unix)]
        {
            let mut cmd = Command::new("/bin/sh");
            cmd.arg("-c").arg(format!(
                "(sleep 3; echo alive > '{}') & {then}",
                marker.display()
            ));
            cmd
        }
    }

    /// Waits for `child` with a time limit, so a test never hangs.
    fn wait_ended(child: &mut Child) {
        let deadline = Instant::now() + TIMEOUT;
        while child.try_wait().unwrap().is_none() {
            assert!(Instant::now() < deadline, "the command is still running");
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn start(cmd: &mut Command) -> (Child, Group) {
        spawn(cmd, true).unwrap()
    }

    fn assert_never_written(marker: &Path) {
        thread::sleep(Duration::from_secs(4));
        assert!(!marker.exists(), "a process outlived its group");
    }

    /// Go: `TestStreamKillEndsTheWholeTree`.
    #[test]
    fn killing_a_group_ends_the_whole_tree() {
        let temp = TempDir::new("kill");
        let marker = temp.0.join("grandchild_survived");
        #[cfg(windows)]
        let hang = "ping -n 30 127.0.0.1 >nul";
        #[cfg(unix)]
        let hang = "sleep 30";
        let (mut child, group) = start(&mut shell(&marker, hang));
        thread::sleep(Duration::from_millis(500));
        let _sent = group.kill();
        // Reap first, like Go's `stop`: an unreaped main process keeps its group alive.
        wait_ended(&mut child);
        group.confirm_stopped(TIMEOUT).unwrap();
        assert_never_written(&marker);
    }

    /// Go: `TestKillAfterNormalExitEndsLeftoverProcesses` and
    /// `TestRunEndsWhatTheCommandLeftRunning`.
    #[test]
    fn confirming_after_a_normal_exit_ends_what_was_left_running() {
        let temp = TempDir::new("leftover");
        let marker = temp.0.join("leftover_survived");
        let (mut child, group) = start(&mut shell(&marker, "exit 0"));
        wait_ended(&mut child);
        group.confirm_stopped(TIMEOUT).unwrap();
        assert_never_written(&marker);
    }
}
