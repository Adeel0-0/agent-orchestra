//! The local app server, ported from Go's `internal/app` (Go reference: see
//! `CHECKPOINT.md`).
//!
//! PR 3A has the core: the checks Go's `net/http` server makes before a handler runs,
//! the loopback and launch-token checks (`security.go`), routing with Go's 404 and 405
//! answers, the security headers and CSP, the embedded UI (`ui.go`), and the endpoints
//! that need no sessions, runs or players: `GET /api/capabilities`,
//! `GET`/`PUT /api/settings`, `POST /api/folders/pick` and `POST /api/bootstrap`.
//! [`server`] has the listener and Go's server timeouts.
//!
//! PR 3B adds the session event stream over WebSocket (`events.rs`, `hub.rs`):
//! `/api/sessions/<sid>/events?after=<seq>` replays the journal, then sends live
//! records, and closes a slow subscriber (and every stream at shutdown) with 1013.
//!
//! PR 3C-1 adds the data endpoints (`data.rs`): players, projects, listing and
//! creating sessions (without starting a turn), search and attachments.
//!
//! PR 3C-4 adds the session manager (`manager.rs`) and the turn routes (`turns.rs`):
//! sending a message, cancelling a turn (or confirming a blocked session's leftover
//! processes are stopped) and answering a permission request.
//!
//! PR 3D-1 adds isolated sessions and the diff route; PR 3D-2 the review route
//! (`review.rs`): commit, discard, merge, pull request and verify.
//!
//! PR 3D-3 adds runs (`runs.rs`, `manager/runs.rs`): races and relays of several
//! sessions, with fallbacks for usage limits.
//!
//! PR 3E adds the launcher (`launcher.rs`): `orchestra serve` and `orchestra ui`.
//!
//! The store and the other ported modules stay blocking: handlers call them through
//! `tokio::task::spawn_blocking`, never on the async runtime.

mod body;
mod data;
mod errors;
mod events;
mod gh;
mod gitread;
mod gitrun;
mod gohttp;
mod httptime;
mod hub;
pub mod launcher;
mod manager;
mod options;
mod review;
mod routes;
mod runs;
mod security;
mod serve_content;
pub mod server;
#[cfg(test)]
mod test_dir;
mod turns;
mod ui;
mod worktree;

use std::fmt;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use axum::body::Bytes;

use crate::gojson::{self, Value};
use crate::players::Context;
use crate::players::offer::OfferedModel;
use crate::store::{Store, StoreError};

pub use data::PlayerHealth;
pub use errors::ApiError;
pub use gohttp::{Headers, Request, Response};
pub use manager::Factory;
pub use ui::{
    BOOTSTRAP_TTL, BootstrapTokens, MAX_BOOTSTRAP_NONCES, RandomError, UiAssetsMissing, Web,
    content_type, token_urlsafe,
};

use body::read_body;
use events::{Streams, Upgrade};
use hub::Hub;
use manager::Manager;
use options::Offers;
use routes::{Route, match_route, method_allowed};
use security::{Head, Security, is_websocket};

/// The largest JSON body most endpoints take (Go's `maxBodyBytes`).
pub const MAX_BODY_BYTES: usize = 1024 * 1024;

/// The largest bootstrap exchange body (Go's `maxBootstrapBytes`).
pub const MAX_BOOTSTRAP_BYTES: usize = 1024;

/// How long closing the app waits for background review jobs (Go's `jobsShutdownWait`).
const JOBS_SHUTDOWN_WAIT: Duration = Duration::from_secs(15);

/// A blocking error from a callback, shown only in the log.
pub type CallbackError = Box<dyn std::error::Error + Send + Sync>;

/// Opens a native folder dialog; `Ok("")` means the user cancelled. It blocks, so the
/// server runs it on a blocking thread.
pub type FolderPicker = Arc<dyn Fn() -> Result<String, CallbackError> + Send + Sync>;

/// Says whether an OpenRouter key is in the OS keyring. It blocks, and must never
/// return or log the key.
pub type KeyPresent = Arc<dyn Fn() -> bool + Send + Sync>;

/// Checks the local players for `GET /api/players` (Go's `PlayerHealth`). It blocks.
pub type PlayerHealthCheck = Arc<dyn Fn() -> Vec<PlayerHealth> + Send + Sync>;

/// The tools-capable OpenRouter catalog (Go's `Models`): `Ok(None)` is Go's nil list,
/// and an error's text is shown to the user as `models_error`. It blocks.
pub type ModelCatalog = Arc<dyn Fn() -> Result<Option<Vec<Value>>, CallbackError> + Send + Sync>;

/// Asks an agent's program for its models (`players::offer::offered`): the player's id, a
/// folder that only this uses, and a context that is cancelled when the app closes. The error
/// is shown to the user. It blocks.
pub type AgentOptions =
    Arc<dyn Fn(&str, &Path, &Context) -> Result<Vec<OfferedModel>, String> + Send + Sync>;

/// Receives the log lines Go prints with `log.Printf` (handler failures). They never
/// hold the launch token.
pub type Log = Arc<dyn Fn(&str) + Send + Sync>;

/// Everything the server needs (Go's `Config`, for the parts ported so far).
pub struct AppConfig {
    /// The data folder's store. The app closes it.
    pub store: Store,
    /// The bound 127.0.0.1 port.
    pub port: u16,
    /// The launch token; empty makes a new one.
    pub token: String,
    /// Checks the local players; `None` lists none.
    pub player_health: Option<PlayerHealthCheck>,
    /// The OpenRouter catalog; `None` is an empty list without an error.
    pub models: Option<ModelCatalog>,
    /// Asks the agents for their models; `None` can't ask.
    pub agent_options: Option<AgentOptions>,
    /// Checks the keyring for `GET /api/settings`; `None` means no key.
    pub key_present: Option<KeyPresent>,
    /// The native folder picker; `None` in browser mode.
    pub folder_picker: Option<FolderPicker>,
    /// The UI; `None` serves the API only.
    pub web: Option<Web>,
    /// Where handler failures are logged; `None` drops them.
    pub log: Option<Log>,
    /// Builds each turn's player (Go's `Factory`); `None` makes every turn fail with
    /// an internal error.
    pub factory: Option<Factory>,
}

/// Why [`App::new`] refused its configuration.
#[derive(Debug)]
pub enum NewAppError {
    /// Go's `RequestError`: a port of 0, or a token that is short or not ASCII.
    Config(&'static str),
    /// Go's `ErrUIAssetsMissing`.
    UiAssetsMissing(UiAssetsMissing),
    /// The random generator failed while making a token.
    Random(RandomError),
}

impl fmt::Display for NewAppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Config(msg) => f.write_str(msg),
            Self::UiAssetsMissing(err) => err.fmt(f),
            Self::Random(err) => err.fmt(f),
        }
    }
}

impl std::error::Error for NewAppError {}

/// The local API: the request handler and the store it owns (Go's `App`). Cloning it
/// is cheap; every clone serves the same app.
#[derive(Clone)]
pub struct App {
    inner: Arc<Inner>,
}

struct Inner {
    /// `None` once closed. A std mutex: it is only locked on blocking threads.
    store: Arc<Mutex<Option<Store>>>,
    /// The session event subscribers.
    hub: Arc<Hub>,
    /// The turns.
    manager: Arc<Manager>,
    /// The open event streams.
    streams: Streams,
    token: String,
    port: u16,
    bootstrap: BootstrapTokens,
    security: Security,
    player_health: Option<PlayerHealthCheck>,
    models: Option<ModelCatalog>,
    /// What the agents offer.
    offers: Arc<Offers>,
    key_present: Option<KeyPresent>,
    folder_picker: Option<FolderPicker>,
    /// Held while a folder dialog is open.
    picking: Arc<tokio::sync::Mutex<()>>,
    web: Option<Web>,
    log: Option<Log>,
}

impl App {
    /// Builds the app (Go's `New`).
    ///
    /// # Errors
    ///
    /// [`NewAppError`] for a port of 0 ("Expected a bound loopback port"), a token
    /// shorter than 24 characters or not ASCII, a UI without `index.html` or `assets`,
    /// or a random generator failure.
    pub fn new(cfg: AppConfig) -> Result<Self, NewAppError> {
        if cfg.port == 0 {
            return Err(NewAppError::Config("Expected a bound loopback port"));
        }
        let token = if cfg.token.is_empty() {
            token_urlsafe(32).map_err(NewAppError::Random)?
        } else {
            cfg.token
        };
        if !token.is_ascii() || token.len() < 24 {
            return Err(NewAppError::Config(
                "Launch token must contain at least 24 ASCII characters",
            ));
        }
        if let Some(web) = &cfg.web {
            web.check().map_err(NewAppError::UiAssetsMissing)?;
        }
        let offers = Offers::new(cfg.agent_options, cfg.models.clone(), cfg.store.root());
        let store = Arc::new(Mutex::new(Some(cfg.store)));
        let hub = Arc::new(Hub::new());
        let manager = Arc::new(Manager::new(
            Arc::clone(&store),
            Arc::clone(&hub),
            cfg.factory,
            cfg.log.clone(),
        ));
        Ok(Self {
            inner: Arc::new(Inner {
                store,
                hub,
                manager,
                streams: Streams::new(),
                security: Security::new(cfg.port, &token, cfg.web.is_some()),
                token,
                port: cfg.port,
                bootstrap: BootstrapTokens::new(),
                player_health: cfg.player_health,
                models: cfg.models,
                offers: Arc::new(offers),
                key_present: cfg.key_present,
                folder_picker: cfg.folder_picker,
                picking: Arc::new(tokio::sync::Mutex::new(())),
                web: cfg.web,
                log: cfg.log,
            }),
        })
    }

    /// The launch token. Never log it or put it in a URL.
    pub fn token(&self) -> &str {
        &self.inner.token
    }

    /// The port the app was built for.
    pub fn port(&self) -> u16 {
        self.inner.port
    }

    /// The bootstrap nonces.
    pub fn bootstrap(&self) -> &BootstrapTokens {
        &self.inner.bootstrap
    }

    /// Closes the store (Go's `Close`, for the parts ported so far): running turns are
    /// cancelled and waited for, then subscribers are dropped and new event streams
    /// refused, without waiting for open ones
    /// ([`App::close_streams`] waits), and a running Verify gets 15 s to record its
    /// result. Later requests that need the store fail with a
    /// 500. It blocks: call it off the async runtime.
    ///
    /// # Errors
    ///
    /// The store's close error. Closing twice is fine.
    pub fn close(&self) -> Result<(), StoreError> {
        // At once, but waited for last: the turns' cleanup takes longer.
        self.inner.offers.stop();
        // Go: Manager.Close first, which cancels running turns and waits for their
        // cleanup.
        self.inner.manager.close();
        self.close_hub();
        // A Verify that is still running then can't save its end, so its folder stays
        // blocked until the user confirms.
        if !self.inner.manager.wait_jobs(JOBS_SHUTDOWN_WAIT)
            && let Some(log) = &self.inner.log
        {
            log("orchestra app: background jobs still running at shutdown");
        }
        if !self.inner.offers.wait_stopped()
            && let Some(log) = &self.inner.log
        {
            log("orchestra app: a program asked for its models is still running at shutdown");
        }
        let store = self
            .inner
            .store
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        store.map_or(Ok(()), Store::close)
    }

    /// Stops the programs that are being asked for their models. [`App::close`] waits for
    /// their end.
    pub(crate) fn stop_asking(&self) {
        self.inner.offers.stop();
    }

    /// Answers one request: Go's `net/http` checks, then the security check, then the
    /// route.
    pub async fn handle(&self, req: Request) -> Response {
        let Request {
            method,
            target,
            http10,
            headers,
            body,
            extensions,
        } = req;
        let (path, host, raw_query) = match server_checks(&method, &target, http10, &headers) {
            Ok(parts) => parts,
            Err(resp) => return resp,
        };
        if target == "*" && method == "OPTIONS" {
            // Go's globalOptionsHandler runs instead of the app's handler.
            let mut resp = Response::default();
            resp.set_header("Content-Length", "0");
            return resp;
        }
        let head = Head {
            method: &method,
            path: &path,
            host: &host,
            headers: &headers,
        };
        let mut resp = Response::default();
        if let Err(rejected) = self.inner.security.check(&head, &mut resp) {
            return rejected;
        }
        let websocket = is_websocket(&headers);
        let route = match_route(&path, websocket, self.inner.web.is_some());
        if let Route::Events(sid) = route {
            let up = Upgrade {
                method: &method,
                http10,
                headers: &headers,
                raw_query: &raw_query,
                extensions,
            };
            return self.events(sid, up, resp).await;
        }
        let call = Call {
            method: &method,
            path: &path,
            headers: &headers,
            raw_query: &raw_query,
        };
        self.route(route, call, body, &mut resp).await;
        resp
    }

    async fn route(
        &self,
        route: Route<'_>,
        call: Call<'_>,
        body: axum::body::Body,
        resp: &mut Response,
    ) {
        match route {
            Route::Events(_) | Route::WebSocketElsewhere => reject_websocket(resp),
            Route::NotFound => resp.not_found(),
            route => {
                if !method_allowed(call.method, route.methods(), resp) {
                    return;
                }
                let result = match &route {
                    Route::Capabilities => {
                        let picker = self.inner.folder_picker.is_some();
                        write_json(resp, 200, format!("{{\"native_folder_picker\":{picker}}}"));
                        Ok(())
                    }
                    Route::FoldersPick => self.pick_folder(&call, body, resp).await,
                    Route::Settings => self.settings(&call, body, resp).await,
                    Route::Bootstrap => self.exchange(&call, body, resp).await,
                    Route::Players => self.players(resp).await,
                    Route::PlayerOptions(id) => self.player_options(&call, id, resp).await,
                    Route::Session(sid) if call.method == "DELETE" => {
                        self.delete_session(sid, resp).await
                    }
                    Route::Session(sid) => self.change_session(&call, sid, body, resp).await,
                    Route::Project(pid) => self.remove_project(pid, resp).await,
                    Route::Projects => self.projects(&call, body, resp).await,
                    Route::ProjectSessions(pid) => self.sessions(&call, pid, body, resp).await,
                    Route::ProjectSearch(pid) => self.search(&call, pid, resp).await,
                    Route::SessionAttachment(sid, name) => {
                        self.attachment(&call, sid, name, resp).await
                    }
                    Route::SessionMessages(sid) => self.messages(&call, sid, body, resp).await,
                    Route::SessionCancel(sid) => self.cancel(&call, sid, body, resp).await,
                    Route::SessionDiff(sid) => self.diff(sid, resp).await,
                    Route::SessionReview(sid) => self.review(&call, sid, body, resp).await,
                    Route::SessionPermission(sid, rid) => {
                        self.permission(&call, sid, rid, body, resp).await
                    }
                    Route::Shell => {
                        resp.set_header("Content-Type", "text/html; charset=utf-8");
                        self.serve_file(&call, b"index.html", resp);
                        Ok(())
                    }
                    Route::Asset(name) => {
                        self.serve_file(&call, name, resp);
                        Ok(())
                    }
                    Route::ProjectRuns(pid) => self.runs(&call, pid, body, resp).await,
                    Route::Run(id) => self.run(id, resp).await,
                    Route::RunAction(id, action) => {
                        self.run_action(&call, id, action, body, resp).await
                    }
                    // Answered above.
                    Route::Events(_) | Route::WebSocketElsewhere | Route::NotFound => Ok(()),
                };
                if let Err(err) = result {
                    self.fail(&call, &err, resp);
                }
            }
        }
    }

    /// Go's `serve`: an explicit error becomes `{"error": ...}` with its status;
    /// anything else is logged and answered with a bare 500.
    fn fail(&self, call: &Call<'_>, err: &ApiError, resp: &mut Response) {
        let (status, explicit) = err.status();
        if !explicit {
            if let Some(log) = &self.inner.log {
                log(&format!(
                    "orchestra app: {} {} failed: {err}",
                    call.method,
                    String::from_utf8_lossy(call.path)
                ));
            }
            resp.error("Internal Server Error", 500);
            return;
        }
        let mut json = error_json(&err.to_string());
        if let ApiError::Confirm { confirm, .. } = err {
            // Go's map: sorted keys.
            let mut text = String::from("{\"confirm\":");
            gojson::encode_string_compact(confirm, false, &mut text);
            text.push(',');
            json.replace_range(..1, &text);
        }
        write_json(resp, status, json);
    }

    /// Runs `f` with the store on a blocking thread.
    async fn with_store<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Store) -> Result<T, StoreError> + Send + 'static,
    ) -> Result<T, ApiError> {
        let store = self.store_handle();
        blocking(move || lock_store(&store, f)).await?
    }

    /// The shared store, for a blocking task that takes the lock more than once (see
    /// [`lock_store`]).
    fn store_handle(&self) -> Arc<Mutex<Option<Store>>> {
        Arc::clone(&self.inner.store)
    }
}

/// Runs `f` with the store locked, on the calling (blocking) thread; the lock is
/// released when `f` returns.
fn lock_store<T>(
    store: &Mutex<Option<Store>>,
    f: impl FnOnce(&mut Store) -> Result<T, StoreError>,
) -> Result<T, ApiError> {
    let mut guard = store.lock().unwrap_or_else(PoisonError::into_inner);
    match guard.as_mut() {
        Some(store) => f(store).map_err(ApiError::from),
        // Go: "store is closed", an internal error.
        None => Err(ApiError::Internal("store is closed".to_owned())),
    }
}

impl App {
    /// Go's `settings`: `PUT` saves, then both methods answer with the settings and
    /// `openrouter_key_present`.
    async fn settings(
        &self,
        call: &Call<'_>,
        body: axum::body::Body,
        resp: &mut Response,
    ) -> Result<(), ApiError> {
        let update = if call.method == "PUT" {
            Some(
                read_body(
                    call.headers,
                    body,
                    &["default_player", "permission"],
                    MAX_BODY_BYTES,
                )
                .await?,
            )
        } else {
            None
        };
        let values = self
            .with_store(move |store| {
                if let Some(update) = update {
                    store.set_settings(&update)?;
                }
                store.settings()
            })
            .await?;
        let present = match &self.inner.key_present {
            Some(check) => {
                let check = Arc::clone(check);
                blocking(move || check()).await?
            }
            None => false,
        };
        let mut members = values;
        members.push(("openrouter_key_present".to_owned(), Value::Bool(present)));
        write_json(resp, 200, ordered_object(&members)?);
        Ok(())
    }

    /// Go's `pickFolder`.
    async fn pick_folder(
        &self,
        call: &Call<'_>,
        body: axum::body::Body,
        resp: &mut Response,
    ) -> Result<(), ApiError> {
        read_body(call.headers, body, &[], MAX_BODY_BYTES).await?;
        let Some(picker) = &self.inner.folder_picker else {
            return Err(ApiError::Request(
                "Native folder picker is unavailable; enter the folder path.".to_owned(),
            ));
        };
        let picker = Arc::clone(picker);
        // One dialog at a time: a second pick waits for the first dialog to close. The
        // guard moves into the blocking task, so it is held exactly as long as the
        // dialog is open, even if this request is dropped while it waits; no lock is
        // held across an await in this handler. Go has no such limit (PORTING.md).
        let open = Arc::clone(&self.inner.picking).lock_owned().await;
        let path = blocking(move || {
            let _open = open;
            picker()
        })
        .await?
        .map_err(|err| ApiError::Internal(err.to_string()))?;
        let value = if path.is_empty() {
            Value::Null
        } else {
            Value::String(path)
        };
        let mut text = String::from("{\"path\":");
        gojson::encode_compact(&value, false, &mut text)
            .map_err(|err| ApiError::Internal(err.to_string()))?;
        text.push('}');
        write_json(resp, 200, text);
        Ok(())
    }

    /// Go's `exchange`: trades a live nonce for the launch token, for the page served
    /// from this exact origin only.
    async fn exchange(
        &self,
        call: &Call<'_>,
        body: axum::body::Body,
        resp: &mut Response,
    ) -> Result<(), ApiError> {
        if call.headers.get("origin") != self.inner.security.origin().as_bytes() {
            write_json(resp, 403, error_json("Local browser Origin required"));
            return Ok(());
        }
        let data = read_body(call.headers, body, &["nonce"], MAX_BOOTSTRAP_BYTES).await?;
        if !self.inner.bootstrap.consume(data.get("nonce")) {
            write_json(
                resp,
                401,
                error_json(
                    "Bootstrap expired or already used. Reopen Orchestra from the launcher.",
                ),
            );
            return Ok(());
        }
        let mut text = String::from("{\"token\":");
        gojson::encode_string_compact(&self.inner.token, false, &mut text);
        text.push('}');
        write_json(resp, 200, text);
        Ok(())
    }

    /// Go's `serveFile`: one regular UI file, or 404.
    fn serve_file(&self, call: &Call<'_>, name: &[u8], resp: &mut Response) {
        let Some(content) = self.inner.web.as_ref().and_then(|web| web.file(name)) else {
            resp.not_found();
            return;
        };
        resp.set_header("Content-Type", content_type(name));
        serve_content::serve_content(resp, call.method, call.headers, &content, None);
    }
}

/// What a handler needs from the request besides its body.
struct Call<'a> {
    method: &'a str,
    path: &'a [u8],
    headers: &'a Headers,
    /// Go's `r.URL.RawQuery`.
    raw_query: &'a str,
}

/// Runs blocking work on tokio's blocking threads.
async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> T + Send + 'static,
) -> Result<T, ApiError> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|err| ApiError::Internal(format!("blocking task failed: {err}")))
}

/// Go's `writeJSON` with a body already encoded.
fn write_json(resp: &mut Response, status: u16, json: String) {
    resp.set_header("Content-Type", "application/json");
    resp.status = status;
    resp.body = Bytes::from(json);
}

/// `{"error": msg}` as Go's `writeJSON` writes a `map[string]string` (no HTML escaping).
fn error_json(msg: &str) -> String {
    let mut text = String::from("{\"error\":");
    gojson::encode_string_compact(msg, false, &mut text);
    text.push('}');
    text
}

/// Go's `orderedObject.MarshalJSON`: each key and value goes through `json.Marshal`,
/// so `<`, `>` and `&` are escaped even though `writeJSON` turns HTML escaping off.
fn ordered_object(members: &[(String, Value)]) -> Result<String, ApiError> {
    let mut text = String::from("{");
    for (i, (key, value)) in members.iter().enumerate() {
        if i > 0 {
            text.push(',');
        }
        gojson::encode_string_compact(key, true, &mut text);
        text.push(':');
        gojson::encode_compact(value, true, &mut text)
            .map_err(|err| ApiError::Internal(err.to_string()))?;
    }
    text.push('}');
    Ok(text)
}

/// Go's `reject`: a WebSocket that may not be accepted.
fn reject_websocket(resp: &mut Response) {
    resp.set_header("Content-Type", "application/json");
    resp.status = 403;
    resp.body = Bytes::from_static(br#"{"error":"WebSocket rejected"}"#);
}

/// Go's bare error answers from its connection code: no `Date`, `Connection: close`.
/// `reason` is Go's status text after the code, as also written in the body.
fn connection_error(reason: &str) -> Response {
    let mut resp = Response::default();
    resp.status = 400;
    resp.set_header("Content-Type", "text/plain; charset=utf-8");
    resp.set_header("Connection", "close");
    resp.body = Bytes::from(format!("400 {reason}"));
    resp
}

/// The checks Go's server makes before any handler runs, in Go's order: the request
/// target parses, one `Host` at most, `Host` present on HTTP/1.1 (except `CONNECT`) and
/// well formed, header values without control bytes, and no `Expect` but
/// `100-continue`. `Ok` gives Go's `r.URL.Path`, `r.Host` and `r.URL.RawQuery`.
fn server_checks(
    method: &str,
    target: &str,
    http10: bool,
    headers: &Headers,
) -> Result<(Vec<u8>, Vec<u8>, String), Response> {
    let Some(parsed) = gohttp::parse_request_target(method, target) else {
        return Err(connection_error("Bad Request"));
    };
    let hosts = headers.count("host");
    if hosts > 1 {
        return Err(connection_error("Bad Request"));
    }
    if !http10 && hosts == 0 && method != "CONNECT" {
        return Err(connection_error(
            "Bad Request: missing required Host header",
        ));
    }
    if hosts == 1
        && !headers
            .get("host")
            .iter()
            .all(|&b| gohttp::valid_host_byte(b))
    {
        return Err(connection_error("Bad Request: malformed Host header"));
    }
    // Header values with control bytes never get here: hyper refuses them first.
    let expect = headers.get("expect");
    if !gohttp::has_token(expect, "100-continue") && !expect.is_empty() {
        let mut resp = Response::default();
        resp.status = 417;
        resp.set_header("Connection", "close");
        return Err(resp);
    }
    let host = match parsed.host {
        Some(host) if !host.is_empty() => host.into_bytes(),
        _ => headers.get("host").to_vec(),
    };
    Ok((parsed.path, host, parsed.raw_query))
}

#[cfg(test)]
#[path = "app/app_tests.rs"]
pub(crate) mod tests;
