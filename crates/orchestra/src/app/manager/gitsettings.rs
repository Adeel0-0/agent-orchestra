//! Git settings that worktrees share (Go: `internal/app/gitsettings.go`).
//!
//! A worktree has its own files and branch but its project's settings: what an agent changes
//! with `git remote set-url` or `git config` in a session is changed for the user and every
//! other session too, and stays changed after the session is gone. So Orchestra
//!
//! - remembers where a project pushes and opens pull requests before the first of its
//!   sessions can change that, and goes somewhere else only after the user agreed to it;
//! - says after each turn which of the shared settings changed.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use super::review::{load_config, remote_name};
use super::{ApiError, Manager, event, lock, with_store};
use crate::app::gitrun::{GIT_OUTPUT_LIMIT, GIT_TIMEOUT, git_run};
use crate::core::bus::retry_sharing;
use crate::core::config::{PathError, is_not_exist};
use crate::gitsync::Route;
use crate::gitsync::address::{clean_address, clean_name, list, places};
use crate::gitsync::route::read_route;
use crate::gojson::{self, Value};
use crate::players::NOTICE;
use crate::watcher::fnmatch::go_lower;

/// In the data folder: the route to each project's remote, by project id (Go:
/// `pushAddressFile`). Go and Rust read and write the same file.
pub(super) const PUSH_ADDRESS_FILE: &str = "push-addresses.json";
/// Changed settings recorded with one notice (Go: `maxSettingNames`).
const MAX_SETTING_NAMES: usize = 100;

/// The recorded routes, by project id.
type Routes = BTreeMap<String, Route>;
/// Every value of each setting, by name.
type Settings = BTreeMap<String, String>;

/// Reads where the project's configured remote is, how git gets there and where a pull
/// request opens (Go: `projectRoute`). The error is safe to show.
fn project_route(project: &str, remote: &str) -> Result<Route, String> {
    let git = |args: &[&str]| settings_git(project, args);
    let mut route = read_route(git, remote).map_err(|err| err.to_string())?;
    route.pull_requests = pull_request_target(git, remote)?;
    Ok(route)
}

/// Runs git in the project to read settings (Go: `settingsGit`). Output that was cut off is
/// an error: the setting that matters may be in the part that is missing.
fn settings_git(project: &str, args: &[&str]) -> Result<String, String> {
    let out = git_run(project, GIT_TIMEOUT, args).map_err(|err| err.to_string())?;
    if out.len() > GIT_OUTPUT_LIMIT {
        return Err("the project's Git settings are too long to read".to_owned());
    }
    Ok(out)
}

/// Where `gh pr create` opens a pull request for a branch pushed to `remote` (Go:
/// `pullRequestTarget`). When it cannot ask, gh takes the remote marked gh-resolved, else
/// upstream, github or origin, in that order, else the first one (`context/context.go` in
/// cli/cli). It passes over servers it has no login for, which Orchestra does not know, so
/// this names every remote that comes before the pushed one.
fn pull_request_target(
    git: impl Fn(&[&str]) -> Result<String, String>,
    remote: &str,
) -> Result<String, String> {
    let list = git(&["remote", "-v"])?;
    let settings = git(&["config", "--list", "-z"])?;
    let mut remotes: Vec<(&str, String)> = list
        .split('\n')
        .filter_map(|line| {
            let (name, rest) = line.split_once('\t')?;
            let end = rest.rfind(" (fetch)")?;
            Some((name, clean_address(&rest[..end])))
        })
        .collect();
    remotes.sort_by_key(|(name, _)| match go_lower(name).as_str() {
        "upstream" => 0,
        "github" => 1,
        "origin" => 2,
        _ => 3,
    });
    let resolved: BTreeMap<&str, &str> = settings
        .split('\0')
        .filter_map(|entry| {
            let (name, value) = entry.split_once('\n').unwrap_or((entry, ""));
            let key = name.strip_suffix(".gh-resolved")?;
            Some((key.strip_prefix("remote.").unwrap_or(key), value))
        })
        .collect();
    for (name, address) in &remotes {
        match resolved.get(name).copied().unwrap_or_default() {
            "" => {}
            "base" => return Ok(address.clone()),
            repository => return Ok(format!("{repository} through {address}")),
        }
    }
    let before = remotes.iter().position(|(name, _)| *name == remote);
    let preferred = match before {
        Some(0) => &remotes[..1], // the pushed one itself
        Some(n) => &remotes[..n],
        None => &remotes[..],
    };
    let addresses: Vec<&str> = preferred.iter().map(|(_, a)| a.as_str()).collect();
    Ok(addresses.join("\n"))
}

/// The settings an isolated session shares with its project, as they were before a turn.
pub(super) struct Watch {
    project: String,
    before: Settings,
}

impl Manager {
    /// Records where the project pushes, before the first of its sessions can change that
    /// (Go: `rememberRoute`). Nothing already recorded is replaced: only the user does that,
    /// by agreeing to another address ([`Manager::check_route`]). Nor is anything recorded
    /// when an earlier session may have changed the address unseen; then the user is asked at
    /// the next push.
    pub(super) fn remember_route(&self, pid: &str) {
        let _routes = lock(&self.routes_mu);
        let mut routes = match self.known_routes() {
            Ok(routes) => routes,
            Err(err) => {
                self.log(&format!(
                    "orchestra app: reading where projects push: {err}"
                ));
                return;
            }
        };
        if routes.contains_key(pid) {
            return;
        }
        let project = with_store(&self.store, |s| {
            if s.project_started(pid)? {
                return Ok(None);
            }
            s.project(pid).map(Some)
        });
        let project = match project {
            Ok(None) => return,
            Ok(Some(project)) => project.path,
            Err(err) => {
                self.log(&format!(
                    "orchestra app: remembering where project {pid} pushes: {err}"
                ));
                return;
            }
        };
        // Without a remote the route is empty, so its first address is asked about.
        let remote = remote_name(load_config(&project).as_ref());
        let route = project_route(&project, &remote).unwrap_or_default();
        routes.insert(pid.to_owned(), route);
        self.save_routes(&routes);
    }

    /// Allows a push if nothing about the way there changed since the route was recorded, or
    /// if the user agreed to exactly this change ([`ApiError::Confirm`]), which is then
    /// recorded (Go: `checkRoute`, after the check in `OpenPR`). Returns the route it looked at.
    ///
    /// # Errors
    ///
    /// The question to ask, or a conflict when the settings can't be read.
    pub(super) fn check_route(
        &self,
        pid: &str,
        project: &str,
        remote: &str,
        agreed: &Value,
    ) -> Result<Route, ApiError> {
        let route = project_route(project, remote).map_err(|err| {
            ApiError::Conflict(format!("Could not read where the project pushes: {err}"))
        })?;
        let _routes = lock(&self.routes_mu);
        let mut routes = self.known_routes().unwrap_or_else(|err| {
            self.log(&format!(
                "orchestra app: reading where projects push: {err}"
            ));
            Routes::new() // ask again
        });
        let before = routes.get(pid).cloned().unwrap_or_default();
        let changes = route.changes(&before);
        if changes.is_empty() {
            return Ok(route);
        }
        let confirm = route.key(&before);
        if matches!(agreed, Value::String(agreed) if *agreed == confirm) {
            routes.insert(pid.to_owned(), route.clone());
            self.save_routes(&routes);
            return Ok(route);
        }
        let msg = if before.push.is_empty() {
            let place = places(&route.push);
            let details = match route.details() {
                details if details.is_empty() => details,
                details => format!(" The project also {details}."),
            };
            format!(
                "Orchestra has not pushed this project to {place} before.{details} Go ahead only if you expected this."
            )
        } else {
            format!(
                "This project now {changes}. A session can change this, because all worktrees share the project's Git settings. Go ahead only if you expected it."
            )
        };
        Err(ApiError::Confirm { msg, confirm })
    }

    fn routes_path(&self) -> Result<PathBuf, ApiError> {
        with_store(&self.store, |s| Ok(s.root().join(PUSH_ADDRESS_FILE)))
    }

    /// Reads the recorded routes (Go: `knownRoutes`). An error means the record is damaged or
    /// cannot be read, which is not the same as knowing nothing: see
    /// [`Manager::remember_route`].
    fn known_routes(&self) -> Result<Routes, String> {
        let path = self.routes_path().map_err(|err| err.to_string())?;
        match fs::read(&path) {
            Ok(data) => decode_routes(&data),
            Err(err) if is_not_exist(&err) => Ok(Routes::new()),
            Err(err) => Err(PathError::new("open", &path.to_string_lossy(), err).to_string()),
        }
    }

    /// Writes the record (Go: `saveRoutes`). If that fails the user is asked again next time,
    /// which is safe, so it only logs.
    fn save_routes(&self, routes: &Routes) {
        let saved = self
            .routes_path()
            .map_err(|err| err.to_string())
            .and_then(|path| {
                replace_file(&path, encode_routes(routes).as_bytes()).map_err(|err| err.to_string())
            });
        if let Err(err) = saved {
            self.log(&format!(
                "orchestra app: remembering where projects push: {err}"
            ));
        }
    }

    /// Reads the settings an isolated session shares with its project, before the agent can
    /// change any (Go: `watchGitSettings`). `None` for a session in the project folder.
    pub(super) fn watch_git_settings(&self, sid: &str) -> Option<Watch> {
        let session = with_store(&self.store, |s| s.session(sid)).ok()?;
        session.worktree.filter(|w| !w.is_empty())?;
        let project = with_store(&self.store, |s| s.project(&session.project_id))
            .ok()?
            .path;
        match shared_settings(&project) {
            Ok(before) => Some(Watch { project, before }),
            Err(err) => {
                self.log(&format!(
                    "orchestra app: reading the Git settings of {project}: {err}"
                ));
                None
            }
        }
    }

    /// Publishes a notice if some of the watched settings changed during the turn (Go: what
    /// `watchGitSettings` returns).
    pub(super) fn report_git_settings(&self, sid: &str, watch: &Watch) {
        let (names, message) = match shared_settings(&watch.project) {
            Ok(after) => {
                let names = changed_settings(&watch.before, &after);
                if names.is_empty() {
                    return;
                }
                let message = format!(
                    "Git settings that the whole project uses changed during this turn: {}. They stay changed after the session ends.",
                    list(&names)
                );
                (names, message)
            }
            Err(err) => (
                Vec::new(),
                format!("The project's Git settings can no longer be read after this turn: {err}"),
            ),
        };
        let names = names.into_iter().take(MAX_SETTING_NAMES);
        self.publish_quiet(
            sid,
            &event(
                NOTICE,
                vec![
                    (
                        "git_settings",
                        Value::Array(names.map(Value::String).collect()),
                    ),
                    ("message", Value::String(message)),
                ],
            ),
        );
    }
}

/// Reads the project's own settings (`.git/config` and the files it includes), every value
/// of each name (Go: `sharedSettings`).
fn shared_settings(project: &str) -> Result<Settings, String> {
    let args = ["config", "--local", "--includes", "--list", "-z"];
    let out = settings_git(project, &args)?;
    let mut settings = Settings::new();
    for entry in out.strip_suffix('\0').unwrap_or(&out).split('\0') {
        let (name, value) = entry.split_once('\n').unwrap_or((entry, ""));
        let all = settings.entry(name.to_owned()).or_default();
        all.push_str(value);
        all.push('\0');
    }
    Ok(settings)
}

/// Names what differs (Go: `changedSettings`). Only names are reported, never values: they
/// can hold credentials, and so can the URLs inside some names.
fn changed_settings(before: &Settings, after: &Settings) -> Vec<String> {
    let gone = before.keys().filter(|name| !after.contains_key(*name));
    let mut names: Vec<String> = after
        .keys()
        .chain(gone)
        .filter(|name| before.get(*name) != after.get(*name))
        .filter(|name| !is_routine(name, before, after))
        .map(|name| clean_name(name))
        .collect();
    names.sort_unstable();
    names
}

/// Whether this is what git and editors note down when someone starts or stops working on a
/// branch (Go: `routineSetting`): which branch it follows, on a remote the project already
/// had, and notes that git itself does not use.
fn is_routine(name: &str, before: &Settings, after: &Settings) -> bool {
    let Some((_branch, key)) = name
        .strip_prefix("branch.")
        .and_then(|rest| rest.rsplit_once('.'))
    else {
        return false; // not a setting of one branch
    };
    match key {
        // They change what merging or pulling does.
        "mergeoptions" | "rebase" => false,
        "merge" | "remote" | "pushremote" => {
            let value = after.get(name).map_or("", String::as_str);
            let value = value.strip_suffix('\0').unwrap_or(value);
            if value.is_empty() {
                return true; // the branch is gone
            }
            let known = before.contains_key(&format!("remote.{value}.url"));
            !before.contains_key(name) && (known || value == "." || key == "merge")
        }
        _ => true,
    }
}

/// Writes `data` through a temporary file, for this user only.
fn replace_file(path: &Path, data: &[u8]) -> Result<(), PathError> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let (tmp, name) = (PathBuf::from(&tmp), tmp.to_string_lossy().into_owned());
    let write = || -> io::Result<()> {
        let mut options = fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        options.open(&tmp)?.write_all(data)
    };
    write().map_err(|err| PathError::new("open", &name, err))?;
    retry_sharing(|| fs::rename(&tmp, path))
        .map_err(|err| PathError::new("rename", &format!("{name} {}", path.display()), err))
}

/// The record as Go's `json.MarshalIndent(routes, "", "  ")` writes it.
fn encode_routes(routes: &Routes) -> String {
    let quote = |text: &str| {
        let mut out = String::new();
        gojson::encode_string_compact(text, true, &mut out);
        out
    };
    let object = |members: Vec<(String, String)>, indent: &str| {
        if members.is_empty() {
            return "{}".to_owned();
        }
        let lines: Vec<String> = members
            .into_iter()
            .map(|(name, value)| format!("{indent}  {}: {value}", quote(&name)))
            .collect();
        format!("{{\n{}\n{indent}}}", lines.join(",\n"))
    };
    let route = |route: &Route| {
        let mut members = vec![
            ("fetch".to_owned(), quote(&route.fetch)),
            ("push".to_owned(), quote(&route.push)),
        ];
        if !route.pull_requests.is_empty() {
            members.push(("pull_requests".to_owned(), quote(&route.pull_requests)));
        }
        if !route.settings.is_empty() {
            let settings = route.settings.iter();
            let settings = settings.map(|(k, v)| (k.clone(), quote(v))).collect();
            members.push(("settings".to_owned(), object(settings, "    ")));
        }
        object(members, "  ")
    };
    let projects = routes.iter().map(|(pid, r)| (pid.clone(), route(r)));
    object(projects.collect(), "")
}

/// Reads the record as Go's `json.Unmarshal` does into its map of routes: a member may be
/// `null`, its name may be in any case, and unknown ones are ignored.
fn decode_routes(data: &[u8]) -> Result<Routes, String> {
    let damaged = |why: &str| format!("{PUSH_ADDRESS_FILE}: {why}");
    let value = gojson::decode(data).map_err(|err| damaged(&err.to_string()))?;
    if value == Value::Null {
        return Err(format!("{PUSH_ADDRESS_FILE} holds no routes"));
    }
    let projects = value
        .into_object()
        .ok_or_else(|| damaged("it is not a JSON object"))?;
    projects
        .into_iter()
        .map(|(pid, value)| {
            let route = decode_route(value).ok_or_else(|| damaged("a route has another form"))?;
            Ok((pid, route))
        })
        .collect()
}

fn decode_route(value: Value) -> Option<Route> {
    let mut route = Route::default();
    if value == Value::Null {
        return Some(route);
    }
    let text = |value: &Value| match value {
        Value::Null => Some(String::new()),
        Value::String(text) => Some(text.clone()),
        _ => None,
    };
    for (name, value) in value.into_object()? {
        match name.to_ascii_lowercase().as_str() {
            "fetch" => route.fetch = text(&value)?,
            "push" => route.push = text(&value)?,
            "pull_requests" => route.pull_requests = text(&value)?,
            "settings" if value != Value::Null => {
                for (name, value) in value.into_object()? {
                    route.settings.insert(name, text(&value)?);
                }
            }
            _ => {}
        }
    }
    Some(route)
}

#[cfg(test)]
#[path = "gitsettings_tests.rs"]
mod tests;
