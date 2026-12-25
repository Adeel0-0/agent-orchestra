//! The Windows console.
//!
//! This module calls Windows directly, so our own `unsafe` code is allowed here (owner,
//! 2026-12-03). Each `unsafe` block does one call and says why it is sound.
#![allow(unsafe_code)]

use std::io;
use std::os::windows::io::AsRawHandle;
use std::ptr;

use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::System::Console::{
    CONSOLE_MODE, ENABLE_ECHO_INPUT, ENABLE_LINE_INPUT, ENABLE_PROCESSED_INPUT,
    ENABLE_VIRTUAL_TERMINAL_PROCESSING, FlushConsoleInputBuffer, GetConsoleMode, ReadConsoleW,
    SetConsoleMode,
};

/// Stdin's console with echo, line editing and Ctrl+C processing off until it is dropped.
///
/// What was typed before was visible, and what follows the line (the rest of a pasted text)
/// would be run by the shell, so both are dropped.
pub struct Hidden {
    before: CONSOLE_MODE,
}

/// Stdin's handle. The process owns it and nothing here closes it.
fn stdin() -> HANDLE {
    io::stdin().as_raw_handle()
}

/// The console's settings; `None` when `handle` isn't a console's: a pipe, a file, or a
/// mintty terminal.
fn mode_of(handle: HANDLE) -> Option<CONSOLE_MODE> {
    let mut mode: CONSOLE_MODE = 0;
    // SAFETY: `mode` is a local integer that outlives the call, which writes one
    // `CONSOLE_MODE` to it. A handle that isn't a console's makes it fail.
    (unsafe { GetConsoleMode(handle, &raw mut mode) } != 0).then_some(mode)
}

fn set_mode(handle: HANDLE, mode: CONSOLE_MODE) -> bool {
    // SAFETY: the call takes a handle and an integer and no pointers, so it can't touch
    // memory. A handle that isn't a console's makes it fail.
    unsafe { SetConsoleMode(handle, mode) != 0 }
}

impl Hidden {
    /// `None` when stdin is not a console: a pipe, a file, or a mintty terminal.
    #[must_use]
    pub fn new() -> Option<Self> {
        let before = mode_of(stdin())?;
        let raw = before & !(ENABLE_ECHO_INPUT | ENABLE_LINE_INPUT | ENABLE_PROCESSED_INPUT);
        if !set_mode(stdin(), raw) {
            return None;
        }
        let hidden = Self { before };
        drop_typed();
        Some(hidden)
    }
}

impl Drop for Hidden {
    fn drop(&mut self) {
        drop_typed();
        set_mode(stdin(), self.before);
    }
}

/// Drops what was typed on stdin's console and not read (Go: `dropTyped`). If that fails,
/// nothing else can be done.
pub fn drop_typed() {
    // SAFETY: the call takes a handle and no pointers, so it can't touch memory. A handle
    // that isn't a console's makes it fail.
    unsafe { FlushConsoleInputBuffer(stdin()) };
}

/// The next UTF-16 unit typed, or `None` when the console can't be read.
#[must_use]
pub fn next_unit() -> Option<u16> {
    loop {
        let (mut unit, mut read) = (0_u16, 0_u32);
        // SAFETY: the buffer is one local `u16` and the length says one unit, so the call
        // writes at most that; `read` is a local integer. Both outlive the call, and the
        // last argument may be null.
        let ok = unsafe {
            ReadConsoleW(
                stdin(),
                (&raw mut unit).cast(),
                1,
                &raw mut read,
                ptr::null(),
            )
        };
        if ok == 0 {
            return None;
        }
        if read > 0 {
            return Some(unit);
        }
    }
}

/// Whether `stream` is a console. A mintty terminal (Git Bash) is a pipe, as for Go.
#[must_use]
pub fn is_terminal(stream: &impl AsRawHandle) -> bool {
    mode_of(stream.as_raw_handle()).is_some()
}

/// Makes a console understand color codes (Go: `enableANSI`). One that refuses shows them
/// as they are.
pub fn enable_colors(stream: &impl AsRawHandle) {
    let handle = stream.as_raw_handle();
    if let Some(mode) = mode_of(handle) {
        set_mode(handle, mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING);
    }
}
