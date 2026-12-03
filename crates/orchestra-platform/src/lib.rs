//! Operating system calls for Agent Orchestra.
//!
//! Anything that depends on the operating system lives here, so that the rest of the
//! port stays portable. It is also the only crate where the owner may approve our own
//! `unsafe` code; so far nothing here needs it.

pub mod lock;
