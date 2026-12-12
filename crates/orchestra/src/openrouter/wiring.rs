//! OpenRouter's registry entry and its health check (Go: the `init` and
//! `openRouterHealth` of `cmd/orchestra/openrouter_cmds.go`). The command-line wiring
//! calls [`register`] once at start-up.

use orchestra_platform::keys::{self, KeyError};

use super::player::{DISPLAY_NAME, LOGIN_HINT, PLAYER_ID, new_player};
use crate::players::registry::{self, Health, Spec};

const PATH: &str = "https://openrouter.ai/api/v1";
const VERSION: &str = "Public HTTPS API (key presence only; credit/model access not checked)";

/// Adds OpenRouter to the registry, last as in Python's `PLAYERS` (Go: `init`).
pub fn register() {
    registry::register(Spec {
        id: PLAYER_ID.to_owned(),
        display_name: DISPLAY_NAME.to_owned(),
        executable: String::new(),
        install_hint: String::new(),
        login_hint: LOGIN_HINT.to_owned(),
        login_check: None,
        new: new_player,
        health: Some(health),
    });
}

/// Key presence only, not credit or model access (Go: `openRouterHealth`).
#[must_use]
pub fn health() -> Health {
    health_from(keys::get_key())
}

fn health_from(key: Result<Option<String>, KeyError>) -> Health {
    let mut h = Health {
        id: PLAYER_ID.to_owned(),
        name: DISPLAY_NAME.to_owned(),
        ..Health::default()
    };
    match key {
        Err(err) => {
            h.logged_in = Some(false);
            h.fix = err.to_string();
        }
        Ok(key) => {
            let present = key.is_some_and(|k| !k.is_empty());
            PATH.clone_into(&mut h.path);
            VERSION.clone_into(&mut h.version);
            h.logged_in = Some(present);
            if !present {
                LOGIN_HINT.clone_into(&mut h.fix);
            }
        }
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn health_reports_key_presence_like_go() {
        // Never the real keyring: the key readings are given.
        let present = health_from(Ok(Some("sk-or-test-fake".to_owned())));
        assert_eq!(
            (
                present.path.as_str(),
                present.version.as_str(),
                present.logged_in,
                present.fix.as_str()
            ),
            (PATH, VERSION, Some(true), "")
        );
        for missing in [Ok(None), Ok(Some(String::new()))] {
            let h = health_from(missing);
            assert_eq!(
                (h.path.as_str(), h.logged_in, h.fix.as_str()),
                (PATH, Some(false), LOGIN_HINT)
            );
            assert!(!h.ready());
        }
        let failed = health_from(Err(KeyError::Read));
        assert_eq!(
            (
                failed.path.as_str(),
                failed.version.as_str(),
                failed.logged_in
            ),
            ("", "", Some(false))
        );
        assert_eq!(failed.fix, KeyError::Read.to_string());
        assert_eq!(
            (failed.id.as_str(), failed.name.as_str()),
            ("openrouter", "OpenRouter")
        );
    }

    #[test]
    fn register_puts_openrouter_last_and_constructs_it() {
        register();
        assert_eq!(registry::ids().last().map(String::as_str), Some(PLAYER_ID));
        let spec = registry::all()
            .into_iter()
            .find(|s| s.id == PLAYER_ID)
            .unwrap_or_else(|| panic!("not registered"));
        let err = (spec.new)(crate::players::Options::default())
            .err()
            .map(|e| e.to_string());
        assert_eq!(
            err.as_deref(),
            Some("OpenRouter requires --model. List tool-capable models with: orchestra models")
        );
    }
}
