//! Single characters from the Windows console.
//!
//! This module calls Windows directly, so our own `unsafe` code is allowed here (owner,
//! 2026-12-03). Each `unsafe` block does one call and says why it is sound.
#![allow(unsafe_code)]

use std::io;
use std::os::windows::io::AsRawHandle as _;
use std::ptr;

use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::System::Console::{
    CONSOLE_MODE, ENABLE_ECHO_INPUT, ENABLE_LINE_INPUT, ENABLE_PROCESSED_INPUT,
    FlushConsoleInputBuffer, GetConsoleMode, ReadConsoleW, SetConsoleMode,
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

fn set_mode(mode: CONSOLE_MODE) -> bool {
    // SAFETY: the call takes a handle and an integer and no pointers, so it can't touch
    // memory. A handle that isn't a console's makes it fail.
    unsafe { SetConsoleMode(stdin(), mode) != 0 }
}

impl Hidden {
    /// `None` when stdin is not a console: a pipe, a file, or a mintty terminal.
    #[must_use]
    pub fn new() -> Option<Self> {
        let mut before: CONSOLE_MODE = 0;
        // SAFETY: `before` is a local integer that outlives the call, which writes one
        // `CONSOLE_MODE` to it. A handle that isn't a console's makes it fail.
        if unsafe { GetConsoleMode(stdin(), &raw mut before) } == 0 {
            return None;
        }
        let raw = before & !(ENABLE_ECHO_INPUT | ENABLE_LINE_INPUT | ENABLE_PROCESSED_INPUT);
        if !set_mode(raw) {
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
        set_mode(self.before);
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
