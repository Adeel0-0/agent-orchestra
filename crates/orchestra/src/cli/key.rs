//! `openrouter-key` (Go: `cmdOpenRouterKey` in `cmd/orchestra/openrouter_cmds.go` and
//! `SaveKeyInteractive` in `internal/openrouter/prompt.go`): asks for the key without showing
//! it and saves it in the OS keyring. The key is never printed, logged or part of an error.

use std::fmt;
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::Duration;

use orchestra_platform::keys::{self, KeyError};
use orchestra_platform::terminal::{self, Hidden};

use super::Io;
use crate::core::bus::StopSignal;

/// The prompt (Go: `keyPrompt`).
const PROMPT: &str = "OpenRouter API key (hidden): ";

/// How often a signal is looked for, and a terminal that has nothing to read yet.
const POLL: Duration = Duration::from_millis(25);
/// The exit code after Ctrl+C.
const INTERRUPTED_EXIT: i32 = 130;

/// Why no key was typed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PromptError {
    /// Stdin is not a terminal that can hide input (Go: `ErrNotInteractive`).
    NotInteractive,
    /// Ctrl+C or the end of input at the prompt (Go: `ErrCancelled`).
    Cancelled,
}

impl fmt::Display for PromptError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NotInteractive => {
                "Run orchestra openrouter-key in an interactive terminal; the key is entered hidden."
            }
            Self::Cancelled => "Key setup cancelled.",
        })
    }
}

pub(super) fn cmd_openrouter_key(io: &mut Io<'_>) -> i32 {
    let set = |key: &str| {
        let saved = keys::set_key(key);
        // The keyring may have taken its time (a locked one asks the user). A key pasted
        // again meanwhile must not reach the shell.
        terminal::drop_typed();
        saved
    };
    save(read_hidden, set, io)
}

fn save(
    read: impl FnOnce(&mut Io<'_>) -> Result<String, PromptError>,
    set: impl FnOnce(&str) -> Result<(), KeyError> + Send + 'static,
    io: &mut Io<'_>,
) -> i32 {
    let key = match read(io) {
        Ok(key) => key,
        Err(err) => {
            let _ = writeln!(io.err, "{err}");
            return match err {
                PromptError::NotInteractive => 2,
                PromptError::Cancelled => INTERRUPTED_EXIT,
            };
        }
    };
    // The keyring may wait for ever (a locked one asks the user), and Ctrl+C is still caught
    // from the prompt, so it must be looked for here.
    let (saved, outcome) = channel();
    let started = std::thread::Builder::new().spawn(move || {
        let _ = saved.send(set(&key));
    });
    if started.is_err() {
        let _ = writeln!(io.err, "{}", KeyError::Save);
        return 2;
    }
    let outcome = loop {
        match outcome.recv_timeout(POLL) {
            Ok(outcome) => break outcome,
            Err(RecvTimeoutError::Timeout) if io.stop.is_stopped() => return INTERRUPTED_EXIT,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break Err(KeyError::Save),
        }
    };
    match outcome {
        Ok(()) => {
            let _ = writeln!(io.out, "OpenRouter key saved in the OS keyring.");
            0
        }
        Err(err) => {
            let _ = writeln!(io.err, "{err}");
            2
        }
    }
}

/// Shows the prompt at once: it doesn't end a line. Errors are ignored as in Go: on Linux
/// and macOS a reader that is gone gives SIGPIPE, which cancels the prompt.
fn prompt(io: &mut Io<'_>) {
    let _ = write!(io.out, "{PROMPT}");
    let _ = io.out.flush();
}

/// Reads one line with the terminal's echo off, and puts the terminal back however that ends
/// (Go: `readHiddenLine`).
fn read_hidden(io: &mut Io<'_>) -> Result<String, PromptError> {
    use std::io::IsTerminal as _;

    if !std::io::stdin().is_terminal() {
        return Err(PromptError::NotInteractive);
    }
    // First: nothing may end the program while the echo is off.
    let cancelled = StopSignal::new();
    if let Err(err) = catch(&io.stop, &cancelled) {
        let _ = writeln!(
            io.err,
            "orchestra-rs: warning: Ctrl+C can't be caught: {err}"
        );
        return Err(PromptError::NotInteractive);
    }
    let hidden = Hidden::new().ok_or(PromptError::NotInteractive)?;
    prompt(io);
    // On a thread of its own, which nothing can wake if no more is typed.
    let (typed, line) = channel();
    let reader = std::thread::Builder::new().spawn(move || {
        let _ = typed.send(read_line());
    });
    let result = match reader {
        Ok(_) => wait_for_line(&line, &cancelled),
        Err(_) => Err(PromptError::Cancelled),
    };
    drop(hidden); // before the new line: writing can fail or wait
    let _ = write!(io.out, "{NEW_LINE}");
    result
}

/// What ends the prompt's line.
const NEW_LINE: &str = if cfg!(windows) { "\r\n" } else { "\n" };

/// The typed line, unless something cancels the prompt.
fn wait_for_line(
    line: &Receiver<Option<String>>,
    cancelled: &StopSignal,
) -> Result<String, PromptError> {
    let line = loop {
        if cancelled.is_stopped() {
            return Err(PromptError::Cancelled);
        }
        match line.recv_timeout(POLL) {
            Ok(line) => break line,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Err(PromptError::Cancelled),
        }
    };
    // A signal that came first may be noticed later than the line. The terminal then dropped
    // what was typed before it, so the line is only the rest of the key.
    if cancelled.wait(POLL) {
        return Err(PromptError::Cancelled);
    }
    line.ok_or(PromptError::Cancelled)
}

/// From now on `cancelled` is given by everything that must cancel the prompt, and `stop` by
/// what would have ended the program: that also ends the saving after it.
#[cfg(unix)]
fn catch(stop: &StopSignal, cancelled: &StopSignal) -> std::io::Result<()> {
    use orchestra_platform::terminal::{PROMPT_SIGNALS, ends_saving};

    let (stop, cancelled) = (stop.clone(), cancelled.clone());
    crate::interrupt::on_signals(&PROMPT_SIGNALS, move |signal| {
        if ends_saving(signal) {
            stop.stop();
        }
        cancelled.stop();
    })
}

/// Ctrl+Break, and Ctrl+C while the key is saved: at the prompt that is a character.
#[cfg(not(unix))]
fn catch(stop: &StopSignal, cancelled: &StopSignal) -> std::io::Result<()> {
    let (stop, cancelled) = (stop.clone(), cancelled.clone());
    crate::interrupt::on_interrupt(move || {
        stop.stop();
        cancelled.stop();
    })
}

/// One line of stdin, byte by byte, so nothing after it is taken; `None` when it ends or
/// fails before the first byte, or because the terminal is gone.
#[cfg(unix)]
fn read_line() -> Option<String> {
    use std::io::{ErrorKind, Read as _};
    use std::os::fd::AsFd as _;

    let stdin = std::io::stdin().as_fd().try_clone_to_owned().ok()?;
    let mut stdin = std::fs::File::from(stdin);
    let (mut line, mut byte) = (Vec::new(), [0_u8]);
    loop {
        match stdin.read(&mut byte) {
            Ok(1) if byte[0] == b'\n' => break,
            Ok(1) => line.push(byte[0]),
            Err(err) if err.kind() == ErrorKind::Interrupted => {}
            // Another program left the terminal in non-blocking mode: Go waits too.
            Err(err) if err.kind() == ErrorKind::WouldBlock => std::thread::sleep(POLL),
            _ if line.is_empty() || terminal::is_gone() => return None,
            _ => break,
        }
    }
    Some(keys::text_from_bytes(&line))
}

/// One line of the console, character by character.
#[cfg(windows)]
fn read_line() -> Option<String> {
    terminal::edited_line(terminal::next_unit)
}

#[cfg(test)]
#[path = "key_tests.rs"]
mod tests;
