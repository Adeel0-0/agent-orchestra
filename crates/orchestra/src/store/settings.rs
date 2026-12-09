//! The `settings` table, copied from Go's `Store.Settings` and `Store.SetSettings`
//! (`internal/app/store.go`).

use std::collections::BTreeMap;

use orchestra_platform::go_quote;
use rusqlite::params;

use super::{Store, StoreError};
use crate::gojson::{self, Value};

/// The player ids Go's registry knows, in registry order (Go's `DefaultPlayers`). The
/// app always opens its store with these.
pub const DEFAULT_PLAYERS: [&str; 4] = ["codex", "antigravity", "claude", "openrouter"];

/// The permission modes (Go's `players.PermissionModes`).
pub const PERMISSION_MODES: [&str; 3] = ["read-only", "edit", "full"];

/// Settings in Go's order: `default_player` and `permission` first, then any other saved
/// key sorted by its bytes (Go's `orderedObject`).
pub type Settings = Vec<(String, Value)>;

/// Go's message when a setting other than the two known ones is sent.
const ONLY_TWO_SETTINGS: &str =
    "Settings accept only default_player and permission; credentials use the OS keyring";

/// Go's message when the player or permission mode is unknown or not a string.
const UNKNOWN_PLAYER_OR_MODE: &str = "Unknown player or permission mode";

impl Store {
    /// `default_player` and `permission` (with the defaults `codex` and `edit`), then
    /// any other saved key: Go's `Store.Settings`.
    ///
    /// # Errors
    ///
    /// [`StoreError::Sql`] if SQLite fails, and [`StoreError::Corrupt`] if a saved value
    /// isn't JSON (Go: `setting "<key>": <JSON error>`, an internal error).
    pub fn settings(&self) -> Result<Settings, StoreError> {
        let mut stored = BTreeMap::new();
        let mut statement = self.conn.prepare("SELECT key,value FROM settings")?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let key: String = row.get(0)?;
            let text: String = row.get(1)?;
            let value = gojson::decode(text.as_bytes())
                .map_err(|err| StoreError::Corrupt(format!("setting {}: {err}", go_quote(&key))))?;
            stored.insert(key, value);
        }
        let mut result: Settings = Vec::with_capacity(stored.len() + 2);
        for (key, default) in [("default_player", "codex"), ("permission", "edit")] {
            let value = stored
                .remove(key)
                .unwrap_or_else(|| Value::String(default.to_owned()));
            result.push((key.to_owned(), value));
        }
        result.extend(stored);
        Ok(result)
    }

    /// Saves `default_player` and/or `permission`, then returns [`Store::settings`]:
    /// Go's `Store.SetSettings`. Credentials are never settings.
    ///
    /// # Errors
    ///
    /// [`StoreError::Request`] for another key, or a player or mode that is unknown or
    /// not a string; [`StoreError::Sql`] if SQLite fails.
    pub fn set_settings(
        &mut self,
        values: &BTreeMap<String, Value>,
    ) -> Result<Settings, StoreError> {
        if values
            .keys()
            .any(|key| key != "default_player" && key != "permission")
        {
            return Err(StoreError::Request(ONLY_TWO_SETTINGS));
        }
        let player = match values.get("default_player") {
            None => Some("codex"),
            Some(Value::String(player)) => Some(player.as_str()),
            Some(_) => None,
        };
        let mode = match values.get("permission") {
            None => Some("edit"),
            Some(Value::String(mode)) => Some(mode.as_str()),
            Some(_) => None,
        };
        let known = player.is_some_and(|p| DEFAULT_PLAYERS.contains(&p))
            && mode.is_some_and(|m| PERMISSION_MODES.contains(&m));
        if !known {
            return Err(StoreError::Request(UNKNOWN_PLAYER_OR_MODE));
        }
        let tx = self.conn.transaction()?;
        // A BTreeMap iterates in sorted key order, as Go sorts the keys first.
        for (key, value) in values {
            let mut text = String::new();
            gojson::encode(value, &mut text)?;
            tx.execute(
                "INSERT INTO settings VALUES (?,?) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                params![key, text],
            )?;
        }
        tx.commit()?;
        self.settings()
    }
}

#[cfg(test)]
#[path = "settings_tests.rs"]
mod tests;
