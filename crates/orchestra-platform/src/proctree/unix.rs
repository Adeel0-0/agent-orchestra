//! Process groups on Linux and macOS (Go: `internal/proctree/proctree_unix.go`).

use std::io;
use std::time::Duration;

use rustix::io::Errno;
use rustix::process::{Pid, Signal, kill_process_group};

use super::{Check, Unconfirmed, confirm};
use crate::text::os_message;

/// Sends `SIGKILL` to process group `pgid` and waits until the group is gone (Go:
/// `KillGroup`). The caller must reap the group's leader at the same time if it is a
/// child, because an unreaped leader keeps the group alive.
///
/// # Errors
///
/// [`Unconfirmed`] if the group is still there after `timeout`, or `pgid` is 0, 1 or
/// negative: signalling those would reach our own group or every process we may signal.
pub fn kill_group(pgid: i32, timeout: Duration) -> Result<(), Unconfirmed> {
    // Check before `Pid::from_raw`, which asserts in debug builds that the value is not
    // negative.
    let Some(pid) = Some(pgid).filter(|&id| id > 1).and_then(Pid::from_raw) else {
        return Err(Unconfirmed::because(format!(
            "invalid process group {pgid}"
        )));
    };
    kill_group_with(
        pgid,
        timeout,
        || kill_process_group(pid, Signal::KILL),
        || all_dead(pgid),
    )
}

/// [`kill_group`] with the system calls passed in, so tests can make them fail.
fn kill_group_with(
    pgid: i32,
    timeout: Duration,
    mut kill: impl FnMut() -> Result<(), Errno>,
    mut all_dead: impl FnMut() -> bool,
) -> Result<(), Unconfirmed> {
    confirm(timeout, || match kill() {
        // EPERM is not proof: macOS returns it for a group of zombies, and any system
        // can return it for a process we may not signal. Keep trying until ESRCH.
        Err(Errno::SRCH) => Check::Gone,
        Err(err) => Check::Failed(format!(
            "kill process group {pgid}: {}",
            os_message(&io::Error::from(err))
        )),
        Ok(()) if all_dead() => Check::Gone,
        Ok(()) => Check::NotYet,
    })
}

/// Whether every visible member of the group has died and is only waiting to be reaped.
#[cfg(target_os = "linux")]
fn all_dead(pgid: i32) -> bool {
    super::linux::only_zombies(pgid)
}

/// This can't be checked here, so only an empty group counts as stopped (Go:
/// `zombies_other.go`).
#[cfg(not(target_os = "linux"))]
fn all_dead(_pgid: i32) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::process::CommandExt;
    use std::process::Command;
    use std::time::Duration;

    use rustix::io::Errno;

    use crate::proctree::TIMEOUT;

    /// Go: `TestKillGroupRefusesUnsafeGroups`.
    #[test]
    fn kill_group_refuses_unsafe_groups() {
        for pgid in [-5, 0, 1] {
            let err = kill_group(pgid, Duration::from_secs(1)).unwrap_err();
            assert_eq!(
                err.to_string(),
                format!(
                    "could not confirm that all started processes have stopped: \
                     invalid process group {pgid}"
                )
            );
        }
    }

    /// Go: `TestKillGroupConfirmsAStoppedGroup`.
    #[test]
    fn kill_group_confirms_a_stopped_group() {
        let mut child = Command::new("/bin/sh")
            .args(["-c", "sleep 60 & sleep 60"])
            .process_group(0)
            .spawn()
            .unwrap();
        let pgid = i32::try_from(child.id()).unwrap();
        // Reap the leader while the group is being stopped.
        let reaper = std::thread::spawn(move || child.wait());
        kill_group(pgid, TIMEOUT).unwrap();
        reaper.join().unwrap().unwrap();
    }

    /// Go: `TestKillGroupNeedsAGoneGroupNotJustASentSignal`. A signal that was sent, or
    /// refused, is not proof: the group must really be gone.
    #[test]
    fn kill_group_needs_a_gone_group_not_just_a_sent_signal() {
        let cases = [
            ("sent but still running", Ok(()), false, false),
            ("not permitted", Err(Errno::PERM), false, false),
            ("not permitted, all dead", Err(Errno::PERM), true, false),
            ("sent and all dead", Ok(()), true, true),
            ("group is gone", Err(Errno::SRCH), false, true),
        ];
        for (name, kill, all_dead, confirmed) in cases {
            let result = kill_group_with(1234, Duration::from_millis(50), || kill, || all_dead);
            assert_eq!(result.is_ok(), confirmed, "{name}: {result:?}");
        }
        let err = kill_group_with(1234, Duration::ZERO, || Err(Errno::PERM), || false)
            .unwrap_err()
            .to_string();
        assert!(
            err.starts_with(
                "could not confirm that all started processes have stopped: \
                 kill process group 1234: "
            ) && !err.contains("os error"),
            "{err}"
        );
    }
}
