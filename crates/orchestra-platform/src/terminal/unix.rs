//! The terminal's echo on Linux and macOS.

use std::io;

use rustix::termios::{LocalModes, OptionalActions, Termios, tcgetattr, tcsetattr};

/// Keeps what is typed on stdin's terminal from being shown until it is dropped. The
/// settings don't depend on this process: they stay as they are if it is killed.
pub struct EchoOff {
    before: Termios,
}

impl EchoOff {
    /// `None` when stdin is not a terminal whose echo can be turned off.
    #[must_use]
    pub fn new() -> Option<Self> {
        let before = tcgetattr(io::stdin()).ok()?;
        let mut hidden = before.clone();
        hidden.local_modes.remove(LocalModes::ECHO);
        tcsetattr(io::stdin(), OptionalActions::Now, &hidden).ok()?;
        Some(Self { before })
    }
}

impl Drop for EchoOff {
    fn drop(&mut self) {
        let _ = tcsetattr(io::stdin(), OptionalActions::Now, &self.before);
    }
}
