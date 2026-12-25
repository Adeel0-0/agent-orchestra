//! Agent Orchestra, being ported from Go to Rust.
//!
//! The Go program in this repository is still the one that ships. Code arrives here one
//! tested part at a time, and each part must behave exactly like the Go reference named
//! in `CHECKPOINT.md`. Operating system calls live in the `orchestra-platform` crate.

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
