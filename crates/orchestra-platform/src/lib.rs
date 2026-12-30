//! Operating system calls for Agent Orchestra.
//!
//! Anything that depends on the operating system lives here, so that the rest of the
//! port stays portable. It is also the only crate where our own `unsafe` code is allowed
//! (owner, 2026-12-03), and only in the Windows modules that call the system directly.
//! Every `unsafe` block there says why it is sound.

pub mod dialog;
pub mod find;
pub mod gopath;
#[cfg(windows)]
pub mod interrupt;
pub mod keys;
#[cfg(windows)]
pub mod links;
pub mod lock;
pub mod net;
pub mod nofollow;
pub mod process;
pub mod proctree;
#[cfg(unix)]
pub mod signals;
pub mod terminal;
mod text;

pub use text::{go_duration, go_quote, os_message};
