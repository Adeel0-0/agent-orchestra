//! Job Objects on Windows (Go: `internal/proctree/proctree_windows.go`, and the job
//! set-up in `internal/runner/procgroup_windows.go`).
//!
//! This module calls Windows directly, so it is one of the few places where our own
//! `unsafe` code is allowed (owner, 2026-12-03). Each `unsafe` block does one call and
//! says why it is sound.
#![allow(unsafe_code)]

use std::ffi::{OsString, c_void};
use std::io;
use std::mem::size_of;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::io::{AsHandle, AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::PathBuf;
use std::ptr;
use std::time::Duration;

use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectBasicAccountingInformation, JobObjectExtendedLimitInformation,
    QueryInformationJobObject, SetInformationJobObject, TerminateJobObject,
};
use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;

use super::{Check, Unconfirmed, confirm};
use crate::text::os_message;

/// A Job Object that ends every process still in it when it is closed
/// (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`). A process added to the job takes the children
/// it starts afterwards with it, so stopping the job stops the whole tree.
#[derive(Debug)]
pub struct Job {
    handle: OwnedHandle,
}

impl Job {
    /// Creates an empty job (Go: `newProcessGroup`).
    ///
    /// # Errors
    ///
    /// [`JobError`] naming the system call that failed.
    pub fn new() -> Result<Self, JobError> {
        // SAFETY: both arguments may be null: no security attributes and no name.
        let raw = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
        if raw.is_null() {
            return Err(JobError::last("CreateJobObject"));
        }
        // SAFETY: `raw` is a valid handle that was just returned to us, and nothing else
        // owns it, so `OwnedHandle` may close it.
        let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: the handle is a live job; `info` is the record this information class
        // expects, and the size given is its size.
        let set = unsafe {
            SetInformationJobObject(
                handle.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                (&raw const info).cast::<c_void>(),
                record_size::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>(),
            )
        };
        if set == 0 {
            return Err(JobError::last("SetInformationJobObject"));
        }
        Ok(Self { handle })
    }

    /// Adds a process to the job. Windows refuses when another job forbids it.
    ///
    /// # Errors
    ///
    /// The system error if Windows refuses.
    pub fn assign(&self, process: &impl AsHandle) -> io::Result<()> {
        // SAFETY: both handles are open for the length of the call: the job because
        // `self` owns it, the process because it is borrowed.
        let assigned = unsafe {
            AssignProcessToJobObject(
                self.handle.as_raw_handle(),
                process.as_handle().as_raw_handle(),
            )
        };
        if assigned == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// Ends everything in the job and waits until it is empty (Go: `KillJob`).
    ///
    /// # Errors
    ///
    /// [`Unconfirmed`] if the job still has processes after `timeout`, or Windows can't
    /// say how many it has.
    pub fn kill(&self, timeout: Duration) -> Result<(), Unconfirmed> {
        kill_job_with(timeout, || self.terminate(), || self.active_processes())
    }

    /// Asks Windows to end everything in the job, without waiting.
    pub(crate) fn terminate(&self) -> io::Result<()> {
        // SAFETY: `self` owns the job handle, so it is open for the length of the call.
        let terminated = unsafe { TerminateJobObject(self.handle.as_raw_handle(), 1) };
        if terminated == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// How many processes in the job are still running.
    ///
    /// # Errors
    ///
    /// The system error if Windows can't say.
    pub fn active_processes(&self) -> io::Result<u32> {
        let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        // SAFETY: `self` owns the job handle; `info` is the record this information class
        // fills, the size given is its size, and the length it returned isn't needed.
        let queried = unsafe {
            QueryInformationJobObject(
                self.handle.as_raw_handle(),
                JobObjectBasicAccountingInformation,
                (&raw mut info).cast::<c_void>(),
                record_size::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>(),
                ptr::null_mut(),
            )
        };
        if queried == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(info.ActiveProcesses)
    }
}

/// Creating or setting up a [`Job`] failed. It reads like Go's error, such as
/// `CreateJobObject: Access is denied.`
#[derive(Debug)]
pub struct JobError {
    step: &'static str,
    source: io::Error,
}

impl JobError {
    /// The error Windows just reported for `step`.
    fn last(step: &'static str) -> Self {
        Self {
            step,
            source: io::Error::last_os_error(),
        }
    }
}

impl std::fmt::Display for JobError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.step, os_message(&self.source))
    }
}

impl std::error::Error for JobError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.source)
    }
}

/// The size of a Windows record, which is always far below `u32::MAX`.
fn record_size<T>() -> u32 {
    u32::try_from(size_of::<T>()).unwrap_or(u32::MAX)
}

/// [`Job::kill`] with the system calls passed in, so tests can make them fail (Go:
/// `killJob`).
fn kill_job_with(
    timeout: Duration,
    mut terminate: impl FnMut() -> io::Result<()>,
    mut count_active: impl FnMut() -> io::Result<u32>,
) -> Result<(), Unconfirmed> {
    confirm(timeout, || {
        let killed = terminate();
        match count_active() {
            Err(err) => Check::Failed(format!("QueryInformationJobObject: {}", os_message(&err))),
            Ok(0) => Check::Gone,
            Ok(_) => match killed {
                Err(err) => Check::Failed(format!("TerminateJobObject: {}", os_message(&err))),
                Ok(()) => Check::NotYet,
            },
        }
    })
}

/// The full path of a program in the Windows system folder, such as `taskkill.exe`.
/// Orchestra never looks for these on `PATH` or in the project folder.
///
/// # Errors
///
/// [`io::ErrorKind::InvalidInput`] if `name` isn't a plain file name (it has a folder,
/// a drive or a `..`), or the system error if Windows can't say where its system
/// folder is.
pub(crate) fn system_program(name: &str) -> io::Result<PathBuf> {
    if name.is_empty() || name == "." || name == ".." || name.contains(['\\', '/', ':']) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{name:?} is not a plain file name"),
        ));
    }
    let mut buffer = vec![0u16; 260];
    loop {
        let capacity = u32::try_from(buffer.len()).unwrap_or(u32::MAX);
        // SAFETY: `buffer` has room for `capacity` UTF-16 units, and Windows writes no
        // more than that.
        let written = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), capacity) };
        let written = usize::try_from(written).unwrap_or(usize::MAX);
        if written == 0 {
            return Err(io::Error::last_os_error());
        }
        if written < buffer.len() {
            buffer.truncate(written);
            return Ok(PathBuf::from(OsString::from_wide(&buffer)).join(name));
        }
        // Too small: `written` is the size needed, counting the final zero.
        buffer.resize(written, 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    /// A cleanup tool always comes from the system folder, so anything that could point
    /// elsewhere is refused.
    #[test]
    fn system_program_takes_only_plain_names() {
        let path = system_program("taskkill.exe").unwrap();
        assert!(path.ends_with("taskkill.exe"), "{}", path.display());
        for name in [
            "",
            ".",
            "..",
            "..\\taskkill.exe",
            "C:\\x\\taskkill.exe",
            "C:taskkill.exe",
            "x/taskkill.exe",
        ] {
            let err = system_program(name).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::InvalidInput, "{name:?}");
        }
    }
    use std::process::{Child, Command};
    use std::time::Duration;

    use crate::proctree::TIMEOUT;

    /// Go: `TestKillJobNeedsAUsableJob`. Go also tries a zero and a closed handle; a
    /// `Job` can't be either, so those cases have no Rust match.
    #[test]
    fn kill_job_confirms_an_empty_job() {
        let job = Job::new().unwrap();
        job.kill(Duration::from_secs(1)).unwrap();
    }

    /// Go: `TestKillJobNeedsAnEmptyJobNotJustASuccessfulKill`.
    #[test]
    fn kill_job_needs_an_empty_job_not_just_a_successful_kill() {
        let kills = Cell::new(0);
        let err = kill_job_with(
            Duration::from_millis(50),
            || {
                kills.set(kills.get() + 1);
                Ok(())
            },
            || Ok(1),
        )
        .unwrap_err();
        assert!(kills.get() >= 2, "{} kills", kills.get());
        assert_eq!(
            err.to_string(),
            "could not confirm that all started processes have stopped within 50ms"
        );
        let err = kill_job_with(
            Duration::ZERO,
            || Ok(()),
            || Err(io::Error::from_raw_os_error(6)),
        )
        .unwrap_err()
        .to_string();
        assert!(
            err.contains(": QueryInformationJobObject: ") && !err.contains("os error"),
            "{err}"
        );
    }

    /// A process that sleeps for a minute.
    fn sleeper() -> Child {
        Command::new(system_program("ping.exe").unwrap())
            .args(["-n", "60", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap()
    }

    /// Go: `TestKillJobCountsAndStopsALiveProcess`. Checks the real system calls, and the
    /// layout of the accounting record, on a live process.
    #[test]
    fn kill_job_counts_and_stops_a_live_process() {
        let job = Job::new().unwrap();
        let mut child = sleeper();
        job.assign(&child).unwrap();
        assert_eq!(job.active_processes().unwrap(), 1);
        job.kill(TIMEOUT).unwrap();
        assert_eq!(job.active_processes().unwrap(), 0);
        child.wait().unwrap();
    }

    /// Closing the job ends what is still in it (`KILL_ON_JOB_CLOSE`, as in Go's
    /// `newProcessGroup`).
    #[test]
    fn dropping_a_job_ends_its_processes() {
        let job = Job::new().unwrap();
        let mut child = sleeper();
        job.assign(&child).unwrap();
        drop(job);
        let deadline = std::time::Instant::now() + TIMEOUT;
        while child.try_wait().unwrap().is_none() {
            assert!(std::time::Instant::now() < deadline, "still running");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
