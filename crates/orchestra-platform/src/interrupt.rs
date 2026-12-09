//! Ctrl+C and Ctrl+Break (Go: `signal.NotifyContext(ctx, os.Interrupt)`).
//!
//! On Windows, [`on_interrupt`] installs a console control handler, so Ctrl+C and
//! Ctrl+Break run a callback instead of ending the program, as Go's `os.Interrupt`
//! covers both. Linux and macOS have no handler yet (owner: later); there the
//! callback is never called and Ctrl+C ends the program, which is why `orchestra-rs
//! start` is turned off there for now.

#[cfg(windows)]
mod windows;

use std::io;

#[cfg(windows)]
#[doc(hidden)]
pub use windows::send_ctrl_break;

/// Calls `f` on each Ctrl+C or Ctrl+Break from now on, instead of ending the program
/// (Windows). It can be installed once per process. `f` runs on a thread Windows
/// starts for the event, so it must be quick and must not panic (a panic is caught and
/// ignored).
///
/// # Errors
///
/// A handler was already installed, or Windows refused it.
#[cfg(windows)]
pub fn on_interrupt(f: impl Fn() + Send + Sync + 'static) -> io::Result<()> {
    windows::on_interrupt(Box::new(f))
}

/// Does nothing on Linux and macOS yet: Ctrl+C ends the program there (see
/// `docs/rust/PORTING.md`).
///
/// # Errors
///
/// None.
#[cfg(unix)]
pub fn on_interrupt(f: impl Fn() + Send + Sync + 'static) -> io::Result<()> {
    drop(f);
    Ok(())
}
