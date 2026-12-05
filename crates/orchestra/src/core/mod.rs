//! The core of Agent Orchestra, ported from Go's `internal` packages one at a time:
//! events, handoffs, states and the ship rule (`model`, `policy`), and the config file
//! with its Python-compatible JSON (`config`, `pyjson`).

pub mod config;
pub mod model;
pub mod policy;
pub mod pyjson;
