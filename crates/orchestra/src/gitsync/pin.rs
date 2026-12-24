//! Names a remote for one fetch (Go: `internal/gitsync/pin.go`).

use std::collections::BTreeMap;

use super::route::Route;
use crate::core::model::random_hex;

/// Names a remote for one fetch (Go: `Pin`).
///
/// Git reads the settings again for every command, so an address that was just checked could
/// be another one by the time git fetches. [`Route::fetch_from`] therefore describes the
/// checked remote under a new name, in the environment of that command only. Not for a push:
/// hooks and Git LFS depend on the remote's name (see
/// [`PushGuard`](super::pushguard::PushGuard)).
#[derive(Clone, PartialEq, Eq)]
pub struct Pin {
    /// The name to give git.
    pub(super) remote: String,
    /// For the environment of the fetch; empty for a remote as the project's settings have
    /// it. The addresses in it can hold passwords.
    pub(super) env: BTreeMap<String, String>,
}

impl Pin {
    /// The remote by its name, as the project's settings have it.
    pub(super) fn by_name(remote: &str) -> Self {
        Self {
            remote: remote.to_owned(),
            env: BTreeMap::new(),
        }
    }

    /// Describes the remote that was read (Go: `newPin`): `fetch` are the addresses git
    /// printed, one per line, with all rewriting rules (`url.<base>.insteadOf`) applied;
    /// `config` is what `git config --list -z --show-scope` printed. `None` for a remote that
    /// is not in the settings but in a file of an old kind (`.git/remotes`), which would lose
    /// the rest of it.
    ///
    /// The addresses are given as one-time words that stand for them. Git rewrites an address
    /// once, so no other rule, not even one for the whole address, can change it again.
    pub(super) fn new(remote: &str, fetch: &str, config: &str) -> Option<Self> {
        // After what this program's own environment already gives git.
        let given = std::env::var("GIT_CONFIG_COUNT").unwrap_or_default();
        let mut settings = Settings {
            count: given.parse::<i64>().unwrap_or(0).max(0),
            env: BTreeMap::new(),
        };
        let name = format!("orchestra-{}", random_hex(8));
        for (i, address) in lines(fetch).into_iter().enumerate() {
            let word = format!("{name}-{i}:");
            settings.set(&format!("remote.{name}.url"), &word);
            settings.set(&format!("url.{address}.insteadOf"), &word);
        }
        let ours = format!("remote.{remote}.");
        let mut in_settings = false;
        let mut fields = config.split('\0'); // scope, setting, scope, setting, ...
        while let (Some(_), Some(setting)) = (fields.next(), fields.next()) {
            // A name alone means "true".
            let (key, value) = setting.split_once('\n').unwrap_or((setting, "true"));
            match key.strip_prefix(&ours) {
                Some("url") => in_settings = true,
                None | Some("pushurl") => {}
                Some(key) => settings.set(&format!("remote.{name}.{key}"), value),
            }
        }
        if !in_settings {
            return None;
        }
        // Or a fetch may note the new name's HEAD.
        settings.set(&format!("remote.{name}.followRemoteHEAD"), "never");
        let count = settings.count.to_string();
        settings.env.insert("GIT_CONFIG_COUNT".to_owned(), count);
        Some(Self {
            remote: name,
            env: settings.env,
        })
    }
}

/// Settings for one git command, through its environment.
struct Settings {
    count: i64,
    env: BTreeMap<String, String>,
}

impl Settings {
    fn set(&mut self, name: &str, value: &str) {
        let n = self.count;
        self.env
            .insert(format!("GIT_CONFIG_KEY_{n}"), name.to_owned());
        self.env
            .insert(format!("GIT_CONFIG_VALUE_{n}"), value.to_owned());
        self.count += 1;
    }
}

impl Route {
    /// The remote as this route describes it, for the fetch the route was checked for; just
    /// its name if that is all there is (Go: `FetchFrom`).
    #[must_use]
    pub fn fetch_from(&self, remote: &str) -> Pin {
        let pin = self.checked.pin.clone();
        pin.unwrap_or_else(|| Pin::by_name(remote))
    }
}

/// What git printed, one address per line (Go: `lines`).
pub(super) fn lines(out: &str) -> Vec<String> {
    let out = out.replace("\r\n", "\n");
    let lines = out.trim_end_matches('\n').split('\n');
    lines.map(str::to_owned).collect()
}

#[cfg(test)]
#[path = "pin_tests.rs"]
mod tests;
