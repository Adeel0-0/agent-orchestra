//! Process groups on Linux and macOS (Go: `internal/runner/procgroup_unix.go`).

use std::io;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command};
use std::time::Duration;

use rustix::io::Errno;
use rustix::process::{Pid, Signal, kill_process_group};

use super::StartError;
use crate::proctree::Unconfirmed;
use crate::proctree::unix::kill_group;
use crate::text::os_message;

mod session;

pub(crate) use session::prepare_session;

/// Makes `cmd` start in a new process group whose id is its own pid, so that killing the
/// group ends the tree (Go: `Setpgid`).
pub(crate) fn prepare(cmd: &mut Command) {
    cmd.process_group(0);
}

/// The process group of a command started by [`super::spawn`].
///
/// Like Go, [`Group::kill`] and [`Group::confirm_stopped`] signal the group id every time
/// they are called. Once the group is gone and its leader reaped, the id may be reused,
/// so don't call them long after the command has been confirmed stopped.
#[derive(Debug)]
pub struct Group {
    pid: Option<i32>,
}

impl Group {
    /// A group for one command. It can't fail here; the result matches Windows.
    ///
    /// # Errors
    ///
    /// None on Linux and macOS.
    pub(crate) fn new() -> Result<Self, StartError> {
        Ok(Self { pid: None })
    }

    /// Records the started command. The group was formed when the process started, so
    /// there is no second step that could fail, and `need_job` changes nothing.
    ///
    /// # Errors
    ///
    /// None on Linux and macOS.
    pub(crate) fn started(&mut self, child: &Child, _need_job: bool) -> Result<(), StartError> {
        self.pid = i32::try_from(child.id()).ok();
        Ok(())
    }

    /// Sends `SIGKILL` to the whole group without waiting. A group that is already gone
    /// is not an error.
    ///
    /// # Errors
    ///
    /// [`Unconfirmed`] if the signal couldn't be sent.
    pub fn kill(&self) -> Result<(), Unconfirmed> {
        let Some(pid) = self.pid.and_then(Pid::from_raw) else {
            return Ok(());
        };
        match kill_process_group(pid, Signal::KILL) {
            Ok(()) | Err(Errno::SRCH) => Ok(()),
            Err(err) => Err(Unconfirmed::because(os_message(&io::Error::from(err)))),
        }
    }

    /// Ends everything in the group, including what the command left running after it
    /// exited (for example `npm run dev &`), and waits until the group is gone. The
    /// kernel doesn't reuse a pid while it is still the id of a live process group.
    ///
    /// # Errors
    ///
    /// [`Unconfirmed`] if the group can't be confirmed gone within `timeout`.
    pub fn confirm_stopped(&self, timeout: Duration) -> Result<(), Unconfirmed> {
        kill_group(self.pid.unwrap_or(0), timeout)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    /// Killing a group that is already gone is not an error (Go: `kill`, ESRCH).
    #[test]
    fn killing_a_finished_group_is_fine() {
        let mut group = Group::new().unwrap();
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", "exit 0"]);
        prepare(&mut cmd);
        let mut child = cmd.spawn().unwrap();
        group.started(&child, true).unwrap();
        child.wait().unwrap();
        group.kill().unwrap();
    }

    /// A command started with [`crate::process::spawn_in_session`] leads its own session
    /// and group and has no controlling terminal (Go's `Setsid` for model-run commands).
    /// Linux only: macOS `ps` has no session-id column.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_session_command_leads_its_session_without_a_terminal() {
        let mut cmd = Command::new("/bin/sh");
        cmd.args([
            "-c",
            "echo \"$$ $(ps -o sid= -p $$) $(ps -o pgid= -p $$)\"; \
             if (exec </dev/tty) 2>/dev/null; then echo tty; else echo notty; fi",
        ]);
        cmd.stdout(std::process::Stdio::piped());
        let (child, _group) = crate::process::spawn_in_session(&mut cmd, true).unwrap();
        let out = child.wait_with_output().unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        let mut lines = text.lines();
        let ids: Vec<&str> = lines.next().unwrap().split_whitespace().collect();
        assert_eq!(ids.len(), 3, "{text}");
        assert_eq!(ids[0], ids[1], "not a session leader: {text}");
        assert_eq!(ids[0], ids[2], "not a group leader: {text}");
        assert_eq!(lines.next(), Some("notty"), "{text}");
    }
}
