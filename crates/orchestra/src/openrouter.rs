//! The OpenRouter API player (Go: `internal/openrouter`): Orchestra itself runs the
//! agent loop against OpenRouter's public Chat Completions API and executes the project
//! tools.

mod client;
mod images;
mod isprint;
mod player;
mod proxy;
mod pyjson;
#[cfg(test)]
mod test_server;
mod wiring;

pub use client::{Client, ClientError, DEFAULT_BASE_URL, Error, reset_catalog_cache};
pub use player::{
    Backend, Config, DISPLAY_NAME, LOGIN_HINT, MAX_STEPS, PLAYER_ID, Player, new_player,
};
pub use wiring::{health, register};
