//! The data endpoints of PR 3C-1, copied from Go's `players`, `projects`, `sessions`,
//! the search route and the attachment route (`internal/app/server.go`):
//! `GET /api/players`, `GET`/`POST /api/projects`, `GET`/`POST
//! /api/projects/<pid>/sessions`, `GET /api/projects/<pid>/search?q=` and
//! `GET /api/sessions/<sid>/attachments/<name>`.
//!
//! An isolated session (`"isolated": true` on a project with a commit) needs the
//! session manager's worktree (PR 3D) and answers 501 until then.

use std::path::PathBuf;
use std::sync::Arc;

use axum::body::{Body, Bytes};

use super::events::query_value;
use super::gitread::git_read;
use super::serve_content::{ModTime, serve_content};
use super::{
    ApiError, App, Call, MAX_BODY_BYTES, Response, blocking, lock_store, ordered_object, read_body,
    write_json,
};
use crate::gobytes::trim_space;
use crate::gojson::{self, Value};
use crate::store::{
    MAX_IMAGE_BYTES, NewSession, Project, ProjectFolder, SearchResult, SearchStop, Session,
    StoreError, check_query, py_strip, search_in,
};

/// Go's limit for the `rev-parse` output that names the base commit.
const HEAD_LIMIT: usize = 128;

/// One installed-player check (Go's `PlayerHealth`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PlayerHealth {
    /// The player id, such as `codex`.
    pub id: String,
    /// Its display name.
    pub name: String,
    /// Where its program is; `None`: not installed.
    pub path: Option<String>,
    /// Its version.
    pub version: Option<String>,
    /// Whether it is logged in; `None`: the program can't tell.
    pub logged_in: Option<bool>,
    /// What to do to make it ready.
    pub fix: Option<String>,
}

impl PlayerHealth {
    /// Go's `Ready`: installed and not known to be logged out.
    pub fn ready(&self) -> bool {
        self.path.is_some() && self.logged_in.unwrap_or(true)
    }
}

/// An id from the path. Go compares the raw bytes with the stored ids, which are
/// UTF-8, so bytes that aren't UTF-8 match nothing.
fn path_id(bytes: &[u8]) -> Option<String> {
    String::from_utf8(bytes.to_vec()).ok()
}

fn option_text(text: Option<&String>) -> Value {
    text.map_or(Value::Null, |t| Value::String(t.clone()))
}

fn encode_error(err: impl std::fmt::Display) -> ApiError {
    ApiError::Internal(err.to_string())
}

/// Go's `json.Marshal` of a struct field list, without HTML escaping (`writeJSON`).
struct Fields(String);

impl Fields {
    fn new() -> Self {
        Self(String::from("{"))
    }

    fn key(&mut self, key: &str) {
        if self.0.len() > 1 {
            self.0.push(',');
        }
        gojson::encode_string_compact(key, false, &mut self.0);
        self.0.push(':');
    }

    fn text(&mut self, key: &str, value: &str) {
        self.key(key);
        gojson::encode_string_compact(value, false, &mut self.0);
    }

    fn optional(&mut self, key: &str, value: Option<&str>) {
        match value {
            Some(value) => self.text(key, value),
            None => {
                self.key(key);
                self.0.push_str("null");
            }
        }
    }

    fn number(&mut self, key: &str, value: f64) -> Result<(), ApiError> {
        self.key(key);
        gojson::encode_number(value, &mut self.0).map_err(encode_error)
    }

    fn texts(&mut self, key: &str, values: &[String]) {
        self.key(key);
        self.0.push('[');
        for (i, value) in values.iter().enumerate() {
            if i > 0 {
                self.0.push(',');
            }
            gojson::encode_string_compact(value, false, &mut self.0);
        }
        self.0.push(']');
    }

    fn boolean(&mut self, key: &str, value: bool) {
        self.key(key);
        self.0.push_str(if value { "true" } else { "false" });
    }

    fn finish(mut self) -> String {
        self.0.push('}');
        self.0
    }
}

/// Go's JSON for a `Project`.
fn project_json(p: &Project) -> Result<String, ApiError> {
    let mut f = Fields::new();
    f.text("id", &p.id);
    f.text("path", &p.path);
    f.text("name", &p.name);
    f.number("last_opened", p.last_opened)?;
    Ok(f.finish())
}

/// Go's JSON for a `Session`.
fn session_json(s: &Session) -> Result<String, ApiError> {
    let mut f = Fields::new();
    f.text("id", &s.id);
    f.text("project_id", &s.project_id);
    f.text("player", &s.player);
    f.optional("model", s.model.as_deref());
    f.text("title", &s.title);
    f.optional("worktree", s.worktree.as_deref());
    f.optional("backend_session_id", s.backend_session_id.as_deref());
    f.text("status", &s.status);
    f.number("created", s.created)?;
    f.number("updated", s.updated)?;
    f.text("permission", &s.permission);
    f.optional("base_commit", s.base_commit.as_deref());
    Ok(f.finish())
}

/// Go's JSON for a `SearchResult`.
fn search_json(res: &SearchResult) -> String {
    let hits: Vec<String> = res
        .hits
        .iter()
        .map(|hit| {
            let mut f = Fields::new();
            f.text("session_id", &hit.session_id);
            f.text("title", &hit.title);
            f.text("where", hit.place);
            f.text("snippet", &hit.snippet);
            f.finish()
        })
        .collect();
    format!(
        "{{\"hits\":[{}],\"partial\":{}}}",
        hits.join(","),
        res.partial
    )
}

/// A JSON array of encoded items.
fn json_list<T>(
    items: &[T],
    encode: fn(&T) -> Result<String, ApiError>,
) -> Result<String, ApiError> {
    let parts = items.iter().map(encode).collect::<Result<Vec<_>, _>>()?;
    Ok(format!("[{}]", parts.join(",")))
}

impl App {
    /// Go's `players`: each player's health, and the OpenRouter model catalog on the
    /// `openrouter` entry.
    pub(super) async fn players(&self, resp: &mut Response) -> Result<(), ApiError> {
        let health = match &self.inner.player_health {
            Some(check) => {
                let check = Arc::clone(check);
                blocking(move || check()).await?
            }
            None => Vec::new(),
        };
        let (mut catalog, mut catalog_error) = (Vec::new(), Value::Null);
        if let Some(models) = &self.inner.models {
            let models = Arc::clone(models);
            match blocking(move || models()).await? {
                Ok(Some(list)) => catalog = list,
                Ok(None) => {}
                Err(err) => catalog_error = Value::String(err.to_string()),
            }
        }
        let mut entries = Vec::with_capacity(health.len());
        for h in &health {
            let (models, models_error) = if h.id == "openrouter" {
                (Value::Array(catalog.clone()), catalog_error.clone())
            } else {
                (Value::Array(Vec::new()), Value::Null)
            };
            let members = [
                ("id", Value::String(h.id.clone())),
                ("name", Value::String(h.name.clone())),
                ("path", option_text(h.path.as_ref())),
                ("version", option_text(h.version.as_ref())),
                ("logged_in", h.logged_in.map_or(Value::Null, Value::Bool)),
                ("fix", option_text(h.fix.as_ref())),
                ("ready", Value::Bool(h.ready())),
                ("models", models),
                ("models_error", models_error),
            ]
            .map(|(k, v)| (k.to_owned(), v));
            entries.push(ordered_object(&members)?);
        }
        write_json(resp, 200, format!("[{}]", entries.join(",")));
        Ok(())
    }

    /// Go's `projects`: the list, or `POST {"path": ...}` adds (or reopens) one.
    pub(super) async fn projects(
        &self,
        call: &Call<'_>,
        body: Body,
        resp: &mut Response,
    ) -> Result<(), ApiError> {
        if call.method != "POST" {
            let list = self.with_store(|s| s.projects()).await?;
            write_json(resp, 200, json_list(&list, project_json)?);
            return Ok(());
        }
        let mut data = read_body(call.headers, body, &["path"], MAX_BODY_BYTES).await?;
        let path = data.remove("path").unwrap_or(Value::Null);
        // Go resolves the folder before it takes the database (`s.tx`).
        let folder = blocking(move || ProjectFolder::check(&path)).await??;
        let project = self.with_store(move |s| s.insert_project(&folder)).await?;
        write_json(resp, 201, project_json(&project)?);
        Ok(())
    }

    /// Go's `sessions`: a project's sessions, or `POST` creates one. The base commit
    /// is the project's `HEAD`, read with git outside the store lock.
    pub(super) async fn sessions(
        &self,
        call: &Call<'_>,
        pid: &[u8],
        body: Body,
        resp: &mut Response,
    ) -> Result<(), ApiError> {
        let pid = path_id(pid);
        if call.method != "POST" {
            let list = self
                .with_store(move |s| s.sessions(&pid.ok_or(UNKNOWN_PROJECT)?))
                .await?;
            write_json(resp, 200, json_list(&list, session_json)?);
            return Ok(());
        }
        let allowed = ["player", "model", "permission", "title", "isolated"];
        let mut data = read_body(call.headers, body, &allowed, MAX_BODY_BYTES).await?;
        let (defaults, project) = self
            .with_store(move |s| {
                let defaults = s.settings()?;
                Ok((defaults, s.project(&pid.ok_or(UNKNOWN_PROJECT)?)?))
            })
            .await?;
        let folder = project.path.clone();
        let head =
            blocking(move || git_read(&folder, HEAD_LIMIT, &["rev-parse", "--verify", "HEAD"]))
                .await??;
        let base = head
            .filter(|h| !trim_space(h.text.as_bytes()).is_empty())
            .map(|h| py_strip(&h.text).to_owned());
        let isolated = match data.get("isolated") {
            None => false,
            Some(Value::Bool(b)) => *b,
            Some(_) => {
                return Err(ApiError::Request(
                    "isolated must be true or false".to_owned(),
                ));
            }
        };
        let setting = |key: &str| {
            defaults
                .iter()
                .find(|(k, _)| k == key)
                .map_or(Value::Null, |(_, v)| v.clone())
        };
        let player = data
            .remove("player")
            .unwrap_or_else(|| setting("default_player"));
        let permission = data
            .remove("permission")
            .unwrap_or_else(|| setting("permission"));
        let title = data
            .remove("title")
            .unwrap_or_else(|| Value::String("New session".to_owned()));
        let model = data.remove("model").unwrap_or(Value::Null);
        if isolated {
            if base.is_none() {
                return Err(ApiError::Request(
                    "Isolated sessions need a git project with at least one commit".to_owned(),
                ));
            }
            let manager = Arc::clone(&self.inner.manager);
            let session = blocking(move || {
                let new = NewSession {
                    player: &player,
                    model: &model,
                    permission: &permission,
                    title: &title,
                };
                manager.create_isolated_session(&project.id, &new, base.as_deref().unwrap_or(""))
            })
            .await??;
            write_json(resp, 201, session_json(&session)?);
            return Ok(());
        }
        let session = self
            .with_store(move |s| {
                let new = NewSession {
                    player: &player,
                    model: &model,
                    permission: &permission,
                    title: &title,
                };
                s.create_session(&project.id, &new, base.as_deref())
            })
            .await?;
        write_json(resp, 201, session_json(&session)?);
        Ok(())
    }

    /// Go's `diff` route: the session's changes against its base commit.
    pub(super) async fn diff(&self, sid: &[u8], resp: &mut Response) -> Result<(), ApiError> {
        // Go compares the raw bytes with the stored ids, which are UTF-8, so a
        // replaced text matches nothing, as bytes that aren't UTF-8 do in Go.
        let sid = String::from_utf8_lossy(sid).into_owned();
        let manager = Arc::clone(&self.inner.manager);
        let d = blocking(move || manager.session_diff(&sid)).await??;
        let mut f = Fields::new();
        f.optional(
            "base_commit",
            Some(d.base.as_str()).filter(|b| !b.is_empty()),
        );
        f.text("diff", &d.diff);
        f.texts("untracked", &d.untracked);
        f.boolean("truncated", d.truncated);
        write_json(resp, 200, f.finish());
        Ok(())
    }

    /// Go's search route: `q` from the query, the project's sessions searched in the
    /// store. Dropping the request cancels the search.
    pub(super) async fn search(
        &self,
        call: &Call<'_>,
        pid: &[u8],
        resp: &mut Response,
    ) -> Result<(), ApiError> {
        let q = query_value(call.raw_query, "q").unwrap_or_default();
        let pid = path_id(pid);
        let mut stop = SearchStop::new();
        let _cancel_on_drop = stop.guard();
        let store = self.store_handle();
        // Go's `SearchSessions`: the store is taken for the session list and then for
        // each session's texts (one `s.query` each); matching runs without it.
        let res = blocking(move || {
            let q = check_query(&q)?;
            let pid = pid.ok_or(UNKNOWN_PROJECT)?;
            let sessions = lock_store(&store, |s| s.sessions(&pid))?;
            stop.start_clock();
            search_in(q, sessions, &stop, |sid, limit| {
                lock_store(&store, |s| s.conversation_text(sid, limit, &stop))
            })
        })
        .await??;
        write_json(resp, 200, search_json(&res));
        Ok(())
    }

    /// Go's attachment route: the stored image of a session, served with Go's
    /// `http.ServeFile` (its `..` check, its open errors, and `serveContent` with the
    /// file's time).
    pub(super) async fn attachment(
        &self,
        call: &Call<'_>,
        sid: &[u8],
        name: &[u8],
        resp: &mut Response,
    ) -> Result<(), ApiError> {
        let sid = path_id(sid);
        let name = name.to_vec();
        let (path, media) = self
            .with_store(move |s| s.attachment_path(&sid.ok_or(UNKNOWN_SESSION)?, &name))
            .await?;
        resp.set_header("Content-Type", media);
        resp.set_header("Content-Disposition", "inline");
        if contains_dot_dot(call.path) {
            resp.error("invalid URL path", 400);
            return Ok(());
        }
        match blocking(move || read_file(path)).await? {
            Ok((content, modtime)) => {
                serve_content(resp, call.method, call.headers, &content, Some(modtime));
            }
            Err(err) => {
                let (text, status) = match err.kind() {
                    std::io::ErrorKind::NotFound => ("404 page not found", 404),
                    std::io::ErrorKind::PermissionDenied => ("403 Forbidden", 403),
                    _ => ("500 Internal Server Error", 500),
                };
                resp.error(text, status);
            }
        }
        Ok(())
    }
}

const UNKNOWN_PROJECT: StoreError = StoreError::NotFound("Unknown project");
const UNKNOWN_SESSION: StoreError = StoreError::NotFound("Unknown session");

/// Go's `os.Open` and `Stat` in `serveFile`, reading the whole file. Unlike Go, the
/// file is opened without following a link at its name and checked on the open
/// handle (review L1), and one larger than the upload limit is not read: both are
/// errors that answer as Go does for a file it can't open (500).
fn read_file(path: PathBuf) -> std::io::Result<(Bytes, ModTime)> {
    let mut file = orchestra_platform::nofollow::open_read_no_follow(&path)?;
    let meta = file.metadata()?;
    let too_large = || std::io::Error::other("attachment is larger than the upload limit");
    let limit = u64::try_from(MAX_IMAGE_BYTES).unwrap_or(u64::MAX);
    if meta.len() > limit {
        return Err(too_large());
    }
    let mut content = Vec::new();
    std::io::Read::read_to_end(&mut std::io::Read::take(&mut file, limit + 1), &mut content)?;
    if content.len() > MAX_IMAGE_BYTES {
        return Err(too_large());
    }
    Ok((Bytes::from(content), ModTime::of(meta.modified()?)))
}

/// Go's `containsDotDot`: a `..` element between `/` or `\`.
fn contains_dot_dot(path: &[u8]) -> bool {
    path.split(|&b| b == b'/' || b == b'\\')
        .any(|part| part == b"..")
}

#[cfg(test)]
#[path = "data_tests.rs"]
mod tests;
