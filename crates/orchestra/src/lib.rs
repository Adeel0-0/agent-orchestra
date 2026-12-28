//! Agent Orchestra.
//!
//! It was ported from Go: comments that say `Go: ...` name the code a part was copied from, in
//! commit `f85da0c` (`docs/rust/`). Operating system calls live in the `orchestra-platform` crate.

#![forbid(unsafe_code)]

pub mod app;
mod chat;
pub mod cli;
pub mod core;
pub mod daemon;
pub mod gitsync;
mod gobytes;
pub mod gojson;
mod interrupt;
pub mod openrouter;
pub mod players;
pub mod runner;
mod sha256;
pub mod store;
#[cfg(test)]
mod test_child;
pub mod tools;
pub mod watcher;
