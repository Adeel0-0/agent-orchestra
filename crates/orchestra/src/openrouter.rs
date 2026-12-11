//! The OpenRouter API player (Go: `internal/openrouter`): Orchestra itself runs the
//! agent loop against OpenRouter's public Chat Completions API and executes the project
//! tools.

mod client;
mod isprint;
mod proxy;
mod pyjson;
#[cfg(test)]
mod test_server;

pub use client::{Client, ClientError, DEFAULT_BASE_URL, Error, reset_catalog_cache};
