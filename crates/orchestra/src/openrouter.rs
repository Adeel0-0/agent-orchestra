//! The OpenRouter player (Go: `internal/openrouter`): Orchestra runs the agent loop
//! against OpenRouter's Chat Completions API and executes the project tools itself.
//!
//! Not wired into the app yet: the HTTPS transport needs a crate the owner hasn't
//! approved (see `docs/rust/PORTING.md`). The key is read from the OS keyring through
//! `orchestra_platform::keys` and never printed or logged.

pub mod client;
mod completion;
pub mod images;
pub mod json;
pub mod player;
mod retry_after;
mod state;

pub use client::{
    Client, ClientError, DEFAULT_BASE_URL, Error, HttpRequest, HttpResponse, KeySource, Transport,
    TransportError, parse_sse, reset_catalog_cache,
};
pub use player::{Backend, MAX_STEPS, OpenRouterPlayer, PLAYER_ID};
pub use retry_after::parse_retry_after;
