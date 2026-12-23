//! Ctrl+C and Ctrl+Break (Go: `signal.NotifyContext(ctx, os.Interrupt)`).
//!
//! [`on_interrupt`] installs a console control handler, so Ctrl+C and Ctrl+Break run a
//! callback instead of ending the program, as Go's `os.Interrupt` covers both. Linux and
//! macOS don't need this crate for it: the app waits for SIGINT with tokio.

mod windows;

use std::io;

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
pub fn on_interrupt(f: impl Fn() + Send + Sync + 'static) -> io::Result<()> {
    windows::on_interrupt(Box::new(f))
}
