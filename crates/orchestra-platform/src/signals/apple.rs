//! Asks macOS how a signal is handled. It has no `/proc` to read that from.
//!
//! This module calls the system directly, so our own `unsafe` code is allowed here (owner,
//! 2026-12-26), for this one call that changes nothing.
#![allow(unsafe_code)]

use std::ffi::c_int;
use std::ptr;

/// `SIG_IGN` in `<sys/signal.h>`: `(void (*)(int))1`.
const SIG_IGN: usize = 1;

/// `struct sigaction` in `<sys/signal.h>`.
#[repr(C)]
struct SigAction {
    /// The handler's address, or a constant such as [`SIG_IGN`].
    handler: usize,
    /// `sigset_t`, an `unsigned int`.
    mask: u32,
    flags: c_int,
}

unsafe extern "C" {
    fn sigaction(signal: c_int, new: *const SigAction, old: *mut SigAction) -> c_int;
}

pub(super) fn is_ignored(signal: i32) -> bool {
    let mut now = SigAction {
        handler: 0,
        mask: 0,
        flags: 0,
    };
    // SAFETY: `new` is null, so nothing changes and the system only writes the current
    // `struct sigaction` to `now`, a local variable of that layout which outlives the call. A
    // wrong signal number makes the call fail.
    let failed = unsafe { sigaction(signal, ptr::null(), &raw mut now) } != 0;
    !failed && now.handler == SIG_IGN
}
