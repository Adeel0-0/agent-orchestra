//! Where git reaches a remote, and how (Go: `internal/gitsync/route.go`).
//!
//! All worktrees of a project share its Git settings, so an agent can change a remote from
//! any of them. Comparing the route with an earlier one tells whether a push still goes
//! where the user meant it to.

use std::collections::BTreeMap;
use std::fmt;

use super::Engine;
use super::address::{clean_addresses, clean_name, hide_credentials, list, places, short_hash};
use super::pin::{Pin, lines};

/// The route to a remote (Go: `Route`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Route {
    /// Where git fetches from, one address per line (see
    /// [`clean_address`](super::address::clean_address)).
    pub fetch: String,
    /// Where git pushes to; "" if there is no such remote.
    pub push: String,
    /// Where the GitHub CLI opens a pull request for a branch pushed here. The caller fills
    /// it in; "" if it does not matter to them.
    pub pull_requests: String,
    /// The other settings that can send a push elsewhere (see [`steers`]), by name. Values
    /// can hold credentials, so only a hash of them is kept.
    pub settings: BTreeMap<String, String>,
    /// How to use exactly this route; never stored or shown.
    pub checked: Checked,
}

/// What git needs to go exactly the way that was read. The addresses are as git has them, so
/// they can hold passwords.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Checked {
    /// For a fetch, see [`Route::fetch_from`].
    pub(super) pin: Option<Pin>,
    /// The push addresses, see [`PushGuard`](super::pushguard::PushGuard); none for a route
    /// that wasn't read from a repository.
    pub(super) push_to: Vec<String>,
    /// `remote.<name>.receivepack`, "" if it is not set.
    pub(super) receive_pack: String,
}

impl fmt::Debug for Checked {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Checked(..)")
    }
}

/// Why a route couldn't be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RouteError {
    /// Git knows no such remote (Go: `ErrNoRemote`), with git's text.
    NoRemote(String),
    /// Anything else.
    Failed(String),
}

impl fmt::Display for RouteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoRemote(text) => write!(f, "no such remote: {text}"),
            Self::Failed(text) => f.write_str(text),
        }
    }
}

impl std::error::Error for RouteError {}

/// Reads the route to a remote (Go: `ReadRoute`). `git` runs one git command in the
/// project, and fails with a text that is safe to show.
///
/// # Errors
///
/// [`RouteError::NoRemote`] only when git knows no such remote.
pub fn read_route(
    git: impl Fn(&[&str]) -> Result<String, String>,
    remote: &str,
) -> Result<Route, RouteError> {
    let push = git(&[
        "remote",
        "get-url",
        "--push",
        "--all",
        "--end-of-options",
        remote,
    ])
    .map_err(RouteError::NoRemote)?;
    let fetch = git(&["remote", "get-url", "--all", "--end-of-options", remote])
        .map_err(RouteError::Failed)?;
    let config = git(&["config", "--list", "-z", "--show-scope"]).map_err(RouteError::Failed)?;
    let mut values = BTreeMap::<String, String>::new();
    let program = format!("remote.{remote}.receivepack\n");
    let mut receive_pack = String::new();
    let mut fields = config.split('\0'); // scope, setting, scope, setting, ...
    while let (Some(scope), Some(setting)) = (fields.next(), fields.next()) {
        if let Some(value) = setting.strip_prefix(&program) {
            value.clone_into(&mut receive_pack); // the last one counts
        }
        // The system's settings are not an agent's to change, and "command" is what
        // Orchestra passes with -c.
        if scope == "system" || scope == "command" {
            continue;
        }
        let (name, value) = setting.split_once('\n').unwrap_or((setting, ""));
        if steers(name, value, remote) {
            // By the name that is shown, with all that is not shown in the value.
            let all = values.entry(clean_name(name)).or_default();
            all.push_str(setting);
            all.push('\0');
        }
    }
    Ok(Route {
        fetch: clean_addresses(&fetch),
        push: clean_addresses(&push),
        pull_requests: String::new(),
        settings: values
            .into_iter()
            .map(|(name, all)| (name, short_hash(&all)))
            .collect(),
        checked: Checked {
            pin: Pin::new(remote, &fetch, &config),
            push_to: lines(&push),
            receive_pack,
        },
    })
}

impl Engine {
    /// Reads the route to a remote of this repository (Go: `Route`).
    ///
    /// # Errors
    ///
    /// As [`read_route`].
    pub fn route(&self, remote: &str) -> Result<Route, RouteError> {
        let git = |args: &[&str]| {
            let res = self.run(args);
            if res.success {
                Ok(res.stdout)
            } else {
                Err(hide_credentials(res.stderr.trim()))
            }
        };
        read_route(git, remote)
    }
}

/// Whether a setting, besides the addresses, can change which server or repository git ends
/// up at, or what it runs to get there (Go: `steers`).
fn steers(name: &str, value: &str, remote: &str) -> bool {
    let of_remote = name
        .strip_prefix("remote.")
        .and_then(|rest| rest.strip_prefix(remote))
        .and_then(|rest| rest.strip_prefix('.'));
    if let Some(key) = of_remote {
        return match key {
            // Compared as addresses.
            "url" | "pushurl" | "gh-resolved" => false,
            // No part of the way.
            "prune" | "prunetags" | "tagopt" | "promisor" | "partialclonefilter"
            | "followremotehead" | "glab-resolved" => false,
            // What `git remote add` writes.
            "fetch" => value != format!("+refs/heads/*:refs/remotes/{remote}/*"),
            _ => true,
        };
    }
    if matches!(
        name,
        "core.sshcommand" | "core.gitproxy" | "core.askpass"
            // "only" leaves the branch out, and git reports success.
            | "push.recursesubmodules"
            // Where a pre-push hook sends large files.
            | "lfs.url" | "lfs.pushurl"
    ) {
        return true;
    }
    let key = name.rsplit('.').next().unwrap_or_default();
    if name.starts_with("credential.") {
        return key == "helper"; // git hands it the password that worked
    }
    name.starts_with("http.")
        && matches!(
            key,
            "proxy"
                | "sslverify"
                | "sslcainfo"
                | "sslcapath"
                | "curloptresolve"
                | "followredirects"
        )
}

impl Route {
    /// How the route differs from an earlier one, "" if it does not (Go: `Changes`).
    #[must_use]
    pub fn changes(&self, before: &Self) -> String {
        let mut parts = Vec::new();
        let mut moved = |what: &str, now: &str, was: &str| {
            if now != was {
                let now = places(&new_first(now, was));
                parts.push(format!("{what} {now} instead of {}", places(was)));
            }
        };
        moved("pushes to", &self.push, &before.push);
        // The other two are normally the same address, and then move with it.
        if self.fetch != self.push || before.fetch != before.push {
            moved("fetches from", &self.fetch, &before.fetch);
        }
        if self.pull_requests != self.push || before.pull_requests != before.push {
            let (now, was) = (&self.pull_requests, &before.pull_requests);
            moved("opens pull requests in", now, was);
        }
        let names = self.changed_settings(before);
        if names.is_empty() {
            return join_and(&parts);
        }
        if parts.is_empty() {
            parts.push(format!("reaches {}", places(&self.push)));
        }
        format!(
            "{} with changed Git settings ({})",
            join_and(&parts),
            list(&names)
        )
    }

    /// What decides where a push ends up besides its address, "" if nothing does: for
    /// someone who has no earlier route to compare this one with (Go: `Details`).
    #[must_use]
    pub fn details(&self) -> String {
        let mut parts = Vec::new();
        if self.fetch != self.push {
            parts.push(format!("fetches from {}", places(&self.fetch)));
        }
        if !self.pull_requests.is_empty() && self.pull_requests != self.push {
            let place = places(&self.pull_requests);
            parts.push(format!("opens pull requests in {place}"));
        }
        let nothing = Self::default();
        let names = self.changed_settings(&nothing);
        if !names.is_empty() {
            let names = list(&names);
            parts.push(format!(
                "uses Git settings that can change the way there ({names})"
            ));
        }
        join_and(&parts)
    }

    /// Identifies the route and what changed since `before`, so that someone can agree to
    /// exactly that and to nothing that changes later (Go: `Key`). It is the push address if
    /// that is all.
    #[must_use]
    pub fn key(&self, before: &Self) -> String {
        let mut parts = vec![self.push.clone()];
        if self.fetch != self.push {
            parts.push(format!("fetch {}", self.fetch));
        }
        if !self.pull_requests.is_empty() && self.pull_requests != self.push {
            parts.push(format!("pull requests {}", self.pull_requests));
        }
        for name in self.changed_settings(before) {
            let value = self.settings.get(name).map_or("", String::as_str);
            parts.push(format!("{name} {value}"));
        }
        // Every part but the first contains a space. A hash after a hidden address does not,
        // so it cannot be taken for one.
        parts.join("\0")
    }

    /// The settings that differ, sorted (Go: `changedSettings`). Without a remote they lead
    /// nowhere.
    fn changed_settings<'a>(&'a self, before: &'a Self) -> Vec<&'a str> {
        if self.push.is_empty() {
            return Vec::new();
        }
        // Go reads a missing name as "", which no hash is.
        let changed = self
            .settings
            .iter()
            .filter(|(name, value)| {
                before.settings.get(*name).map_or("", String::as_str) != value.as_str()
            })
            .map(|(name, _)| name);
        let gone = before
            .settings
            .keys()
            .filter(|name| !self.settings.contains_key(*name));
        let mut names: Vec<&str> = changed.chain(gone).map(String::as_str).collect();
        names.sort_unstable();
        names
    }
}

/// Go's `joinAnd`: `a, b and c`.
fn join_and(parts: &[String]) -> String {
    match parts {
        [] => String::new(),
        [one] => one.clone(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

/// Puts the addresses that are not in `was` first, where a long list still shows them (Go:
/// `newFirst`).
fn new_first(now: &str, was: &str) -> String {
    let known: Vec<&str> = was.split('\n').collect();
    let (kept, mut added): (Vec<&str>, Vec<&str>) =
        now.split('\n').partition(|address| known.contains(address));
    added.extend(kept);
    added.join("\n")
}

#[cfg(test)]
#[path = "route_tests.rs"]
mod tests;
