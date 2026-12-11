//! The OpenRouter player (Go: `internal/openrouter`): Orchestra runs the agent loop
//! against OpenRouter's Chat Completions API and executes the project tools itself.
//!
//! Requests go over HTTPS through [`https::HttpsTransport`]. The key is read from the
//! OS keyring through `orchestra_platform::keys` and never printed or logged.

pub mod client;
mod completion;
pub mod https;
pub mod images;
pub mod json;
pub mod player;
mod retry_after;
mod state;

pub use client::{
    Client, ClientError, DEFAULT_BASE_URL, Error, HttpRequest, HttpResponse, KeySource, Transport,
    TransportError, parse_sse, reset_catalog_cache,
};
pub use https::HttpsTransport;
pub use player::{Backend, MAX_STEPS, OpenRouterPlayer, PLAYER_ID};
pub use retry_after::parse_retry_after;

use std::sync::Arc;

use crate::players::registry::{self, Health, Spec};
use crate::players::{NewPlayerError, Options, Player};

/// The name shown to users (Go: `DisplayName`).
pub const DISPLAY_NAME: &str = "OpenRouter";
/// How to save a key (Go: `LoginHint`).
pub const LOGIN_HINT: &str = "orchestra openrouter-key";
/// The health check's path (Go: `openRouterPath` in `cmd/orchestra`).
const HEALTH_PATH: &str = "https://openrouter.ai/api/v1";
/// The health check's version text (Go: `openRouterVersion`).
const HEALTH_VERSION: &str =
    "Public HTTPS API (key presence only; credit/model access not checked)";

/// Builds an OpenRouter player that talks to OpenRouter over HTTPS and reads the key
/// from the OS keyring when it first needs it (Go: `NewPlayer`).
///
/// # Errors
///
/// The player's own option checks, with Go's texts.
pub fn new_player(opts: Options) -> Result<Box<dyn Player>, NewPlayerError> {
    let client = Client::new(Arc::new(HttpsTransport::new()));
    Ok(Box::new(OpenRouterPlayer::new(
        opts,
        Arc::new(client),
        MAX_STEPS,
    )?))
}

/// Key presence only, never credit or model access (Go: `openRouterHealth`).
#[must_use]
pub fn health() -> Health {
    health_from(
        orchestra_platform::keys::get_key()
            .map(|key| key.is_some_and(|k| !k.is_empty()))
            .map_err(|err| err.to_string()),
    )
}

/// [`health`] for a keyring answer: whether a key is saved, or the keyring's error.
fn health_from(present: Result<bool, String>) -> Health {
    let mut h = Health {
        id: PLAYER_ID.to_owned(),
        name: DISPLAY_NAME.to_owned(),
        ..Health::default()
    };
    match present {
        Err(err) => {
            h.logged_in = Some(false);
            h.fix = err;
        }
        Ok(present) => {
            HEALTH_PATH.clone_into(&mut h.path);
            HEALTH_VERSION.clone_into(&mut h.version);
            h.logged_in = Some(present);
            if !present {
                LOGIN_HINT.clone_into(&mut h.fix);
            }
        }
    }
    h
}

/// The registry entry (Go: the `registry.Spec` in `cmd/orchestra`'s `init`).
#[must_use]
pub fn spec() -> Spec {
    Spec {
        id: PLAYER_ID.to_owned(),
        display_name: DISPLAY_NAME.to_owned(),
        executable: String::new(),
        install_hint: String::new(),
        login_hint: LOGIN_HINT.to_owned(),
        login_check: None,
        new: new_player,
        health: Some(health),
    }
}

/// Adds OpenRouter to the registry, last, as Go's `cmd/orchestra` does at start-up.
pub fn register() {
    registry::register(spec());
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Go: `openRouterHealth`'s three answers.
    #[test]
    fn health_reports_key_presence_like_go() {
        let saved = health_from(Ok(true));
        assert_eq!(
            (saved.path.as_str(), saved.version.as_str()),
            (HEALTH_PATH, HEALTH_VERSION)
        );
        assert_eq!((saved.logged_in, saved.fix.as_str()), (Some(true), ""));
        assert!(saved.ready());

        let missing = health_from(Ok(false));
        assert_eq!(missing.path, HEALTH_PATH);
        assert_eq!(
            (missing.logged_in, missing.fix.as_str()),
            (Some(false), LOGIN_HINT)
        );

        let broken = health_from(Err("keyring locked".to_owned()));
        assert_eq!((broken.path.as_str(), broken.version.as_str()), ("", ""));
        assert_eq!(
            (broken.logged_in, broken.fix.as_str()),
            (Some(false), "keyring locked")
        );
        assert_eq!(
            (broken.id.as_str(), broken.name.as_str()),
            ("openrouter", "OpenRouter")
        );
    }

    /// Go: `New`'s checks run through the registry entry, before any network use.
    #[test]
    fn spec_builds_the_player_with_gos_checks() {
        let spec = spec();
        assert_eq!(
            (spec.id.as_str(), spec.login_hint.as_str()),
            ("openrouter", LOGIN_HINT)
        );
        let err = |opts: Options| match (spec.new)(opts) {
            Err(err) => err.to_string(),
            Ok(_) => panic!("player built"),
        };
        assert_eq!(
            err(Options::default()),
            "OpenRouter requires --model. List tool-capable models with: orchestra models"
        );
        assert_eq!(
            err(Options {
                model: "m".to_owned(),
                session_id: "s".to_owned(),
                ..Options::default()
            }),
            "OpenRouter --resume requires durable session storage (Phase 3); use an interactive conversation for now."
        );
        let dir = std::env::temp_dir();
        let built = (spec.new)(Options {
            model: "test/tools".to_owned(),
            cwd: dir.to_string_lossy().into_owned(),
            ..Options::default()
        });
        assert!(built.is_ok(), "{:?}", built.err());
    }
}
