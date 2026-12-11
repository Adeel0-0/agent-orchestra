//! Starting a command in a new session (Go: `Setsid` for the commands models run,
//! `internal/tools/shell_unix.go`). The only module outside Windows code allowed
//! `unsafe` (owner, 2026-12-11, PR 3C-3): `pre_exec` is unsafe because its closure runs
//! in the child between `fork` and `exec`.

#![allow(unsafe_code)]

use std::io;
use std::os::unix::process::CommandExt as _;
use std::process::Command;

/// Makes `cmd` call `setsid` before it runs, so it leads a new session and process group
/// (both with its pid as id) and has no controlling terminal.
pub(crate) fn prepare_session(cmd: &mut Command) {
    // SAFETY: the closure runs in the forked child before `exec`. It only makes the
    // `setsid` system call, which is async-signal-safe, and builds an `io::Error` from
    // the error number without allocating; it touches no lock or shared state.
    unsafe {
        cmd.pre_exec(|| {
            rustix::process::setsid()
                .map(drop)
                .map_err(|err| io::Error::from_raw_os_error(err.raw_os_error()))
        });
    }
}
