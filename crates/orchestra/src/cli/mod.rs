//! The `orchestra` command line (Go: `cmd/orchestra`), run by the `orchestra-rs` binary.
//!
//! The parser, the dispatch, the usage text and the messages are Go's, quirks included;
//! see [`args`]. The coordination commands (`init`, `status`, `claim`, `release`,
//! `emit`, `listen`, `run`, `start`, `version`) are ported; `status`, `claim`,
//! `release` and `start` call [`crate::daemon`]. So are `serve` and `ui`
//! ([`crate::app::launcher`]), `doctor`, `models`, `shortcut` and
//! `openrouter-key`.
//! Every other Go command parses exactly as in Go, then reports that it isn't available
//! yet.
//!
//! Exit codes are Go's: 0 success, 1 refused or failed, 2 usage error.

use std::ffi::OsString;
use std::fmt;
use std::io::Write;

use crate::core::bus::StopSignal;

mod agents;
pub mod args;
pub mod commands;
mod key;
mod launch;
mod shortcut;
pub mod usage;

use args::parse_args;
use usage::{COMMANDS, check_positionals};

/// The exit code of a usage error.
pub const USAGE_EXIT: i32 = 2;

/// Where a command writes, and the signal that stops `listen`, `start`, `serve`, `ui` and
/// `models` (Go: the interrupt that cancels their context).
pub struct Io<'a> {
    /// Go's `out`: normal output.
    pub out: &'a mut dyn Write,
    /// Go's `errOut`: errors and usage.
    pub err: &'a mut dyn Write,
    /// Stops `listen`, which then prints `Stopped.` and exits with 0, and `start`, `serve`
    /// and `ui`, which exit with 0. `models` prints `context canceled` and exits with 2.
    pub stop: StopSignal,
    /// Whether those commands make Ctrl+C give `stop` (Go: `signal.NotifyContext`).
    /// `openrouter-key` catches it whenever stdin is a terminal.
    /// The program sets it; tests that run commands in their own process don't, as the
    /// handler is the whole process's and can be installed once.
    pub catch_interrupt: bool,
}

/// Runs the command line `args` (without the program name) and returns the exit code
/// (Go: `run`).
pub fn run(args: &[String], io: &mut Io<'_>) -> i32 {
    // Go: `cmd/orchestra`'s `init` registers OpenRouter, last, for every command.
    crate::openrouter::register();
    // Like Python: no arguments (or a leading --browser) opens the workspace.
    let mut args = args.to_vec();
    if args.first().is_none_or(|a| a == "--browser") {
        args.insert(0, "ui".to_owned());
    }
    if args[0] == "--version" {
        args = vec!["version".to_owned()];
    }
    if args[0] == "-h" || args[0] == "--help" {
        usage::usage(io.out);
        return 0;
    }
    let Some(c) = COMMANDS.iter().find(|c| c.name == args[0]) else {
        usage::usage(io.err);
        let _ = writeln!(
            io.err,
            "orchestra: error: argument command: invalid choice: '{}'",
            args[0]
        );
        return USAGE_EXIT;
    };
    let rest = &args[1..];
    for a in rest {
        if a == "-h" || a == "--help" {
            let _ = write!(io.out, "usage: orchestra {}\n\n{}\n", c.usage, c.help);
            return 0;
        }
        if a == "--" {
            break;
        }
    }
    let parsed = parse_args(rest, c.flags, c.stop_after)
        .and_then(|p| check_positionals(c.name, &p).map(|()| p));
    match parsed {
        Ok(p) => commands::dispatch(c, &p, io),
        Err(err) => {
            let _ = write!(
                io.err,
                "usage: orchestra {}\norchestra {}: error: {err}\n",
                c.usage, c.name
            );
            USAGE_EXIT
        }
    }
}

/// An argument that isn't valid Unicode, on Linux or macOS.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotUnicode {
    /// Its position after the program name, from 1.
    pub position: usize,
}

impl fmt::Display for NotUnicode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "argument {} is not valid UTF-8; orchestra-rs needs text arguments",
            self.position
        )
    }
}

impl std::error::Error for NotUnicode {}

/// Turns the arguments from [`std::env::args_os`] (without the program name) into text
/// as Go reads them.
///
/// On Windows, Go decodes the command line from UTF-16 and turns each unpaired
/// surrogate into U+FFFD, which is what [`OsString::to_string_lossy`] does there. On
/// Linux and macOS, Go keeps the raw bytes; Rust's text can't, so an argument that isn't
/// valid UTF-8 is refused rather than changed (see `docs/rust/PORTING.md`).
///
/// # Errors
///
/// [`NotUnicode`] on Linux and macOS for an argument that isn't valid UTF-8.
pub fn text_args(args: impl IntoIterator<Item = OsString>) -> Result<Vec<String>, NotUnicode> {
    args.into_iter()
        .enumerate()
        .map(|(i, arg)| {
            if cfg!(windows) {
                Ok(arg.to_string_lossy().into_owned())
            } else {
                arg.into_string()
                    .map_err(|_| NotUnicode { position: i + 1 })
            }
        })
        .collect()
}

#[cfg(test)]
#[path = "cli_tests.rs"]
mod tests;
