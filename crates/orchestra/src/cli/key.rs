//! `openrouter-key` (Go: `cmdOpenRouterKey` in `cmd/orchestra/openrouter_cmds.go` and
//! `SaveKeyInteractive` in `internal/openrouter/prompt.go`): asks for the key without showing
//! it and saves it in the OS keyring. The key is never printed, logged or part of an error.

use std::fmt;
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::Duration;

use orchestra_platform::keys::{self, KeyError};

use super::Io;

/// The prompt (Go: `keyPrompt`).
const PROMPT: &str = "OpenRouter API key (hidden): ";

/// How often Ctrl+C is looked for, and a terminal that has nothing to read yet.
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
    save(read_hidden, keys::set_key, io)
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

/// Shows the prompt at once: it doesn't end a line.
fn prompt(io: &mut Io<'_>) {
    let _ = write!(io.out, "{PROMPT}");
    let _ = io.out.flush();
}

/// Reads one line with the terminal's echo off, also putting it back after Ctrl+C.
#[cfg(unix)]
fn read_hidden(io: &mut Io<'_>) -> Result<String, PromptError> {
    use std::io::IsTerminal as _;

    if !std::io::stdin().is_terminal() {
        return Err(PromptError::NotInteractive);
    }
    // Before the echo is turned off: Ctrl+C must not end the program without putting the
    // terminal back.
    if !super::commands::stop_on_interrupt(io) {
        return Err(PromptError::NotInteractive);
    }
    let echo = orchestra_platform::terminal::EchoOff::new().ok_or(PromptError::NotInteractive)?;
    prompt(io);
    let (typed, line) = channel();
    let reader = std::thread::Builder::new().spawn(move || {
        let _ = typed.send(read_line());
    });
    let result = loop {
        if reader.is_err() || io.stop.is_stopped() {
            break Err(PromptError::Cancelled);
        }
        match line.recv_timeout(POLL) {
            Ok(line) => break line.ok_or(PromptError::Cancelled),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break Err(PromptError::Cancelled),
        }
    };
    let _ = writeln!(io.out);
    drop(echo);
    result
}

/// One line of stdin, byte by byte, so nothing after it is taken; `None` when it ends or
/// fails before the first byte.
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
            _ if line.is_empty() => return None,
            _ => break,
        }
    }
    Some(keys::text_from_bytes(&line))
}

/// Reads one line from the console character by character: Ctrl+C is one of them.
#[cfg(windows)]
fn read_hidden(io: &mut Io<'_>) -> Result<String, PromptError> {
    use orchestra_platform::terminal::{RawConsole, edited_line};

    let console = RawConsole::new().ok_or(PromptError::NotInteractive)?;
    prompt(io);
    let line = edited_line(|| console.next_unit());
    let _ = write!(io.out, "\r\n");
    drop(console);
    line.ok_or(PromptError::Cancelled)
}

#[cfg(not(any(unix, windows)))]
fn read_hidden(_: &mut Io<'_>) -> Result<String, PromptError> {
    Err(PromptError::NotInteractive)
}

#[cfg(test)]
#[path = "key_tests.rs"]
mod tests;
