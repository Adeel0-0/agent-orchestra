//! The terminal on Linux and macOS.

use std::io;
use std::os::fd::AsFd;

use rustix::process::Signal;
use rustix::termios::{LocalModes, OptionalActions, Termios, tcgetattr, tcgetwinsize, tcsetattr};

/// The signals that cancel a hidden prompt, so that the terminal is always put back (Go:
/// `endPrompt`): those that end a program, and Ctrl+Z and its like.
///
/// Ctrl+Z (SIGTSTP) must not stop the program: the shell would show what is typed again, and
/// after `fg` the key too. Nor may it be ignored: the terminal then drops what was typed so
/// far, and the rest would be saved as the key. SIGCONT means the program was stopped all the
/// same, by the SIGSTOP that can't be caught. SIGPIPE comes from writing to a reader that is
/// gone, as in `openrouter-key | tee log` after Ctrl+C.
pub const PROMPT_SIGNALS: [i32; 7] = [
    Signal::INT.as_raw(),
    Signal::TERM.as_raw(),
    Signal::HUP.as_raw(),
    Signal::QUIT.as_raw(),
    Signal::TSTP.as_raw(),
    Signal::CONT.as_raw(),
    Signal::PIPE.as_raw(),
];

/// Whether `signal` also ends the saving after the prompt.
#[must_use]
pub fn ends_saving(signal: i32) -> bool {
    [Signal::INT, Signal::TERM, Signal::HUP, Signal::QUIT]
        .iter()
        .any(|ends| ends.as_raw() == signal)
}

/// Keeps what is typed on stdin's terminal from being shown until it is dropped. The
/// settings don't depend on this process: they stay as they are if it is killed.
///
/// What was typed before was visible, and what follows the line (the rest of a pasted text)
/// would be run by the shell, so both are dropped.
pub struct Hidden {
    before: Termios,
}

/// Changes the settings, and drops what was typed and not read.
fn set(settings: &Termios) -> bool {
    tcsetattr(io::stdin(), OptionalActions::Flush, settings).is_ok()
}

impl Hidden {
    /// `None` when stdin is not a terminal whose echo can be turned off.
    #[must_use]
    pub fn new() -> Option<Self> {
        let before = tcgetattr(io::stdin()).ok()?;
        let mut hidden = before.clone();
        hidden.local_modes.remove(LocalModes::ECHO);
        set(&hidden).then_some(Self { before })
    }
}

impl Drop for Hidden {
    fn drop(&mut self) {
        set(&self.before);
    }
}

/// Drops what was typed on stdin's terminal and not read (Go: `dropTyped`).
pub fn drop_typed() {
    if let Ok(now) = tcgetattr(io::stdin()) {
        set(&now);
    }
}

/// Whether stdin's terminal is gone: a closed window, a lost connection. That also ends the
/// input, but what was typed until then is not a whole line.
#[must_use]
pub fn is_gone() -> bool {
    tcgetattr(io::stdin()).is_err()
}

/// Whether `stream` is a terminal: only terminals have a window size.
#[must_use]
pub fn is_terminal(stream: &impl AsFd) -> bool {
    tcgetwinsize(stream).is_ok()
}

/// Nothing to do: terminals here handle color codes already.
pub fn enable_colors(_stream: &impl AsFd) {}
