//! The Windows console control handler behind [`super::on_interrupt`].
//!
//! This module calls Windows directly, so our own `unsafe` code is allowed here (owner,
//! 2026-12-08, PR 2F). Each `unsafe` block does one call and says why it is sound.
#![allow(unsafe_code)]

use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::OnceLock;

use windows_sys::Win32::System::Console::{
    CTRL_BREAK_EVENT, CTRL_C_EVENT, GenerateConsoleCtrlEvent, SetConsoleCtrlHandler,
};
use windows_sys::core::BOOL;

type Callback = Box<dyn Fn() + Send + Sync>;

/// The callback, set once before the handler is installed and never changed.
static CALLBACK: OnceLock<Callback> = OnceLock::new();

/// Runs the callback for Ctrl+C and Ctrl+Break and reports them handled (`TRUE`), so
/// Windows doesn't end the process. Other events (closing the console, logging off,
/// shutting down) go on to the default handler, which ends the process, as in Go.
fn handle(ctrl_type: u32) -> BOOL {
    if ctrl_type != CTRL_C_EVENT && ctrl_type != CTRL_BREAK_EVENT {
        return 0;
    }
    if let Some(callback) = CALLBACK.get() {
        // A panic must not unwind into Windows.
        let _ = catch_unwind(AssertUnwindSafe(callback));
    }
    1
}

/// The routine Windows calls, on a new thread, for each console control event.
unsafe extern "system" fn handler(ctrl_type: u32) -> BOOL {
    handle(ctrl_type)
}

pub(super) fn on_interrupt(f: Callback) -> io::Result<()> {
    // The callback is stored before the handler is installed, so the handler never
    // sees it unset. The cost: if `SetConsoleCtrlHandler` fails below, `CALLBACK` stays
    // set, so the install can't be retried; a second call reports "already installed".
    // The program installs it once per run and only warns on failure, so that is fine.
    CALLBACK
        .set(f)
        .map_err(|_| io::Error::other("an interrupt handler is already installed"))?;
    // SAFETY: `handler` is a plain function that lives for the whole program and has
    // the signature Windows expects (`PHANDLER_ROUTINE`). It only reads `CALLBACK`, a
    // `OnceLock` that was set above and is never changed, and calls a `Send + Sync`
    // closure, so running it on Windows's own thread at any time is sound.
    if unsafe { SetConsoleCtrlHandler(Some(handler), 1) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Sends Ctrl+Break to the process group `group` (a process started with
/// `CREATE_NEW_PROCESS_GROUP`; its id is the group id) on this process's console, as
/// pressing Ctrl+Break would. Only for tests, to stop `orchestra-rs` the way a user
/// does. Group 0 means every process on the console, the caller and its test runner
/// included, so it is refused.
///
/// # Errors
///
/// `InvalidInput` for group 0, else the system's error, for example when this process
/// has no console.
#[doc(hidden)]
pub fn send_ctrl_break(group: u32) -> io::Result<()> {
    if group == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "group 0 would reach every process on the console",
        ));
    }
    // SAFETY: the call takes two integers and no pointers, so it can't touch memory.
    // `group` is not 0 (which would mean every process on the console, refused above);
    // an unknown group fails or reaches no process.
    if unsafe { GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, group) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only Ctrl+C and Ctrl+Break are handled; the others keep Windows's default.
    #[test]
    fn only_ctrl_c_and_ctrl_break_are_handled() {
        assert_eq!(handle(CTRL_C_EVENT), 1);
        assert_eq!(handle(CTRL_BREAK_EVENT), 1);
        for other in [2, 5, 6] {
            // CTRL_CLOSE_EVENT, CTRL_LOGOFF_EVENT, CTRL_SHUTDOWN_EVENT
            assert_eq!(handle(other), 0, "{other}");
        }
    }

    /// Group 0 is every process on the console, this test runner included.
    #[test]
    fn ctrl_break_to_group_0_is_refused() {
        let err = send_ctrl_break(0).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
    }
}
