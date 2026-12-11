//! Process groups on Windows: a Job Object (Go: `internal/runner/procgroup_windows.go`).
//!
//! This module calls Windows directly, so our own `unsafe` code is allowed here (owner,
//! 2026-12-03). Each `unsafe` block does one call and says why it is sound.
#![allow(unsafe_code)]

use std::io;
use std::mem::size_of;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, SetHandleInformation,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows_sys::Win32::System::Threading::{
    CREATE_NEW_PROCESS_GROUP, CREATE_SUSPENDED, OpenThread, ResumeThread, THREAD_SUSPEND_RESUME,
};

use super::StartError;
use crate::proctree::windows::{Job, system_program};
use crate::proctree::{TIMEOUT, Unconfirmed};
use crate::text::os_message;

/// How often a running `taskkill` is checked.
const POLL_INTERVAL: Duration = Duration::from_millis(10);

/// Marks this process's stdin, stdout and stderr handles as not inheritable, so the
/// programs it starts later don't get copies of them unless they are passed on
/// explicitly (Rust's `Stdio::inherit` duplicates them for that child). Go's
/// `syscall.StartProcess` gives each child only the handles it names; Rust's standard
/// library lets a child inherit every inheritable handle. Test helpers call this to
/// leave a background process the way a Go program would, without holding the caller's
/// pipes open.
///
/// # Errors
///
/// The system's error if a handle can't be changed.
pub fn stop_inheriting_std_handles() -> io::Result<()> {
    let handles = [
        io::stdin().as_raw_handle(),
        io::stdout().as_raw_handle(),
        io::stderr().as_raw_handle(),
    ];
    for handle in handles {
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            continue; // no such handle: nothing to inherit
        }
        // SAFETY: the call takes a handle value and no pointers, so it can't touch memory.
        // The standard handles can change while we run (`SetStdHandle`, `CloseHandle`,
        // `FreeConsole`), so the value may be stale or already reused: then the call
        // fails, or it clears the inherit flag of another handle of our own, which only
        // keeps that handle out of children started later.
        if unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) } == 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

/// Makes `cmd` start suspended in a new console process group. [`Group::started`] puts it
/// in the Job Object and only then resumes it, so nothing it starts can run outside the
/// job.
pub(crate) fn prepare(cmd: &mut Command) {
    cmd.creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_SUSPENDED);
}

/// A Job Object for one command. Children it starts after joining are in the job too, so
/// ending the job ends the whole tree. Dropping the group closes the job, which ends
/// anything still in it.
#[derive(Debug)]
pub struct Group {
    job: Job,
    pid: Option<u32>,
    assigned: bool,
}

impl Group {
    /// Creates the group's Job Object (Go: `newProcessGroup`).
    ///
    /// # Errors
    ///
    /// [`StartError::Job`] if Windows can't create or set up the job.
    pub(crate) fn new() -> Result<Self, StartError> {
        let job = Job::new().map_err(StartError::Job)?;
        Ok(Self {
            job,
            pid: None,
            assigned: false,
        })
    }

    /// Puts the suspended command in the job, then resumes it (Go: `started`).
    ///
    /// # Errors
    ///
    /// - [`StartError::NoJobObject`] if `need_job` is set and Windows refused the job.
    ///   The command is still suspended and has run nothing: the caller must end it.
    ///   Without `need_job` it runs anyway, and [`Group::kill`] falls back to
    ///   `taskkill /T`.
    /// - [`StartError::Resume`] if it can't be resumed. It is then asked to stop.
    pub(crate) fn started(&mut self, child: &Child, need_job: bool) -> Result<(), StartError> {
        self.started_with(child, need_job, |job, child| job.assign(child))
    }

    /// [`Group::started`] with the job assignment passed in, so tests can make it fail.
    pub(super) fn started_with(
        &mut self,
        child: &Child,
        need_job: bool,
        assign: impl FnOnce(&Job, &Child) -> io::Result<()>,
    ) -> Result<(), StartError> {
        self.pid = Some(child.id());
        let assigned = assign(&self.job, child);
        self.assigned = assigned.is_ok();
        if need_job && let Err(source) = assigned {
            return Err(StartError::NoJobObject {
                source,
                cleanup: Vec::new(),
            });
        }
        if let Err(reason) = resume_process(child.id()) {
            let _sent = self.kill();
            return Err(StartError::Resume {
                reason,
                cleanup: Vec::new(),
            });
        }
        Ok(())
    }

    /// Ends the tree while the command may still be running, without waiting for it.
    /// Without the job it runs `taskkill /T /F` from the Windows system folder, never one
    /// found on `PATH`.
    ///
    /// # Errors
    ///
    /// [`Unconfirmed`] if that fails. Only [`Group::confirm_stopped`] proves anything.
    pub fn kill(&self) -> Result<(), Unconfirmed> {
        if self.assigned && self.job.terminate().is_ok() {
            return Ok(());
        }
        let Some(pid) = self.pid else {
            return Ok(());
        };
        let taskkill = system_program("taskkill.exe").map_err(|err| {
            Unconfirmed::because(format!("finding taskkill.exe: {}", os_message(&err)))
        })?;
        let mut cmd = Command::new(taskkill);
        cmd.args(["/T", "/F", "/PID", &pid.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        run_bounded(&mut cmd)
    }

    /// Ends everything left in the job and waits until it is empty. Without the job there
    /// is no reliable list of the command's processes (`taskkill` misses one whose parent
    /// has already exited), so that can never be confirmed.
    ///
    /// # Errors
    ///
    /// [`Unconfirmed`] if the job isn't empty within `timeout`, or there is no job.
    pub fn confirm_stopped(&self, timeout: Duration) -> Result<(), Unconfirmed> {
        if !self.assigned {
            return Err(Unconfirmed::because(
                "Windows did not let Orchestra put the command in a Job Object (another job \
                 on this computer may prevent it), so the processes it started cannot be \
                 checked",
            ));
        }
        self.job.kill(timeout)
    }
}

/// Runs `taskkill` for at most [`TIMEOUT`], then kills it, and gives up a second later if
/// it still hasn't ended (Go: a context time limit, plus a second limit for a `taskkill`
/// that can't be killed).
fn run_bounded(cmd: &mut Command) -> Result<(), Unconfirmed> {
    let mut child = cmd
        .spawn()
        .map_err(|err| Unconfirmed::because(os_message(&err)))?;
    let started = Instant::now();
    let mut killed = false;
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(status)) => {
                let code = status.code().unwrap_or(-1);
                return Err(Unconfirmed::because(format!("exit status {code}")));
            }
            Ok(None) => {}
            Err(err) => return Err(Unconfirmed::because(os_message(&err))),
        }
        if !killed && started.elapsed() >= TIMEOUT {
            let _sent = child.kill();
            killed = true;
        }
        if started.elapsed() >= TIMEOUT + Duration::from_secs(1) {
            return Err(Unconfirmed::because("taskkill did not finish"));
        }
        thread::sleep(POLL_INTERVAL);
    }
}

/// Resumes the threads of a process created suspended (it has one). The errors read like
/// Go's.
fn resume_process(pid: u32) -> Result<(), String> {
    // SAFETY: a thread snapshot of the whole system needs no process id (0) and no
    // pointers.
    let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
    if raw == INVALID_HANDLE_VALUE {
        let err = io::Error::last_os_error();
        return Err(format!("CreateToolhelp32Snapshot: {}", os_message(&err)));
    }
    // SAFETY: `raw` is a valid handle that was just returned to us and nothing else owns
    // it, so `OwnedHandle` may close it.
    let snapshot = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut entry = THREADENTRY32 {
        dwSize: u32::try_from(size_of::<THREADENTRY32>()).unwrap_or(u32::MAX),
        ..THREADENTRY32::default()
    };
    // SAFETY: the snapshot is open, and `entry` is writable with its size filled in, as
    // Thread32First requires.
    let mut more = unsafe { Thread32First(snapshot.as_raw_handle(), &raw mut entry) } != 0;
    if !more {
        let err = io::Error::last_os_error();
        return Err(format!("Thread32First: {}", os_message(&err)));
    }
    let mut resumed = 0;
    while more {
        if entry.th32OwnerProcessID == pid {
            resume_thread(entry.th32ThreadID)?;
            resumed += 1;
        }
        // SAFETY: as for Thread32First.
        more = unsafe { Thread32Next(snapshot.as_raw_handle(), &raw mut entry) } != 0;
    }
    if resumed == 0 {
        return Err("could not find the command's main thread".to_owned());
    }
    Ok(())
}

fn resume_thread(thread_id: u32) -> Result<(), String> {
    // SAFETY: asks for one access right, no handle inheritance (0), and a thread id; no
    // pointers.
    let raw = unsafe { OpenThread(THREAD_SUSPEND_RESUME, 0, thread_id) };
    if raw.is_null() {
        let err = io::Error::last_os_error();
        return Err(format!("OpenThread: {}", os_message(&err)));
    }
    // SAFETY: `raw` is a valid handle that was just returned to us and nothing else owns
    // it, so `OwnedHandle` may close it.
    let thread = unsafe { OwnedHandle::from_raw_handle(raw) };
    // SAFETY: the handle is open and has THREAD_SUSPEND_RESUME.
    if unsafe { ResumeThread(thread.as_raw_handle()) } == u32::MAX {
        let err = io::Error::last_os_error();
        return Err(format!("ResumeThread: {}", os_message(&err)));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io;
    use std::os::windows::process::CommandExt;
    use std::process::Command;
    use std::thread;
    use std::time::{Duration, Instant};

    use crate::proctree::TIMEOUT;
    use crate::proctree::windows::system_program;

    fn refuse(_: &Job, _: &std::process::Child) -> io::Result<()> {
        Err(io::Error::from_raw_os_error(5)) // ERROR_ACCESS_DENIED
    }

    /// A command that writes `marker` as soon as it runs.
    fn mark_now(marker: &std::path::Path) -> Command {
        let mut cmd = Command::new(system_program("cmd.exe").unwrap());
        cmd.raw_arg(format!("/c \"echo ran>\"{}\"\"", marker.display()));
        cmd
    }

    fn temp_marker(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("orchestra-{name}-{}", std::process::id()))
    }

    /// Go: `TestStreamRefusesToStartWithoutAJobObject`. A command that needs a job and
    /// can't have one is left suspended, so it never runs.
    #[test]
    fn a_command_that_needs_a_job_never_runs_without_one() {
        let marker = temp_marker("needs-job");
        let mut group = Group::new().unwrap();
        let mut cmd = mark_now(&marker);
        prepare(&mut cmd);
        let mut child = cmd.spawn().unwrap();
        let err = group.started_with(&child, true, refuse).unwrap_err();
        assert!(matches!(err, StartError::NoJobObject { .. }), "{err:?}");
        assert_eq!(
            err.to_string(),
            "Windows did not let Orchestra put the agent in a Job Object (another job on \
             this computer may prevent it), so the agent was not started: the processes it \
             starts could not be stopped or checked (Access is denied.)"
        );
        child.kill().unwrap();
        child.wait().unwrap();
        thread::sleep(Duration::from_millis(500));
        assert!(!marker.exists(), "the command ran");
    }

    /// Go: `StartStream` on `ErrNoJobObject`. `spawn` itself ends and reaps a command
    /// that couldn't join its job, so nothing is left suspended. If it didn't end it,
    /// the reap would time out and be reported.
    #[test]
    fn spawn_ends_a_command_that_could_not_join_its_job() {
        let marker = temp_marker("spawn-no-job");
        let mut cmd = mark_now(&marker);
        // The test's own job ends the command at the end of the test even if `spawn`
        // left it suspended. Without it, a broken `spawn` would hang the test run instead
        // of failing, because the command holds the run's output handles.
        let backstop = Job::new().unwrap();
        let started = Instant::now();
        prepare(&mut cmd);
        let err = super::super::spawn_with(&mut cmd, |group, child| {
            group.started_with(child, true, |job, child| {
                backstop.assign(child)?;
                refuse(job, child)
            })
        })
        .unwrap_err();
        let StartError::NoJobObject { cleanup, .. } = &err else {
            panic!("{err:?}");
        };
        assert!(cleanup.is_empty(), "{err}");
        assert!(
            started.elapsed() < TIMEOUT,
            "the suspended command was not ended"
        );
        thread::sleep(Duration::from_millis(500));
        assert!(!marker.exists(), "the command ran");
    }

    /// Go: `TestRunWithoutAJobObjectStillRunsButIsNeverClean`.
    #[test]
    fn a_command_without_a_job_runs_but_is_never_confirmed() {
        let marker = temp_marker("no-job");
        let mut group = Group::new().unwrap();
        let mut cmd = mark_now(&marker);
        prepare(&mut cmd);
        let mut child = cmd.spawn().unwrap();
        group.started_with(&child, false, refuse).unwrap();
        child.wait().unwrap();
        assert!(marker.exists(), "the command did not run");
        let _ = std::fs::remove_file(&marker);
        let err = group.confirm_stopped(TIMEOUT).unwrap_err();
        assert_eq!(
            err.to_string(),
            "could not confirm that all started processes have stopped: Windows did not let \
             Orchestra put the command in a Job Object (another job on this computer may \
             prevent it), so the processes it started cannot be checked"
        );
    }

    /// Without a job, kill falls back to `taskkill /T` from the system folder.
    #[test]
    fn without_a_job_kill_uses_taskkill_for_the_tree() {
        let mut group = Group::new().unwrap();
        let mut cmd = Command::new(system_program("ping.exe").unwrap());
        cmd.args(["-n", "60", "127.0.0.1"])
            .stdout(std::process::Stdio::null());
        prepare(&mut cmd);
        let mut child = cmd.spawn().unwrap();
        group.started_with(&child, false, refuse).unwrap();
        group.kill().unwrap();
        let deadline = Instant::now() + TIMEOUT;
        while child.try_wait().unwrap().is_none() {
            assert!(Instant::now() < deadline, "taskkill did not stop it");
            thread::sleep(Duration::from_millis(10));
        }
    }
}
