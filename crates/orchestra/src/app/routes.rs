//! Which handler a path goes to and which methods it takes, copied from Go's
//! `App.route`, `App.sessionRoute` and `methodAllowed` (`internal/app/server.go`).

use super::gohttp::Response;

/// Where a request goes. Ids are the raw path segments (decoded bytes).
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Route<'a> {
    Capabilities,
    FoldersPick,
    Players,
    Projects,
    Settings,
    Project(&'a [u8]),
    ProjectSessions(&'a [u8]),
    ProjectSearch(&'a [u8]),
    ProjectRuns(&'a [u8]),
    Run(&'a [u8]),
    /// `cancel` or `keep`.
    RunAction(&'a [u8], &'a [u8]),
    PlayerOptions(&'a [u8]),
    Session(&'a [u8]),
    SessionMessages(&'a [u8]),
    SessionCancel(&'a [u8]),
    SessionAttachment(&'a [u8], &'a [u8]),
    SessionReview(&'a [u8]),
    SessionDiff(&'a [u8]),
    SessionPermission(&'a [u8], &'a [u8]),
    /// `/` with the UI.
    Shell,
    /// `/api/bootstrap` with the UI.
    Bootstrap,
    /// `/assets/...` with the UI: the file name below the UI root (`assets/...`).
    Asset(Vec<u8>),
    /// A WebSocket upgrade to `/api/sessions/<sid>/events`.
    Events(&'a [u8]),
    /// A WebSocket upgrade anywhere else: refused.
    WebSocketElsewhere,
    NotFound,
}

/// Go's `route` switch. `websocket` is Go's `isWebSocket(r)`; `web` says whether the UI
/// is served.
pub(crate) fn match_route(path: &[u8], websocket: bool, web: bool) -> Route<'_> {
    let trimmed = path.strip_prefix(b"/").unwrap_or(path);
    let parts: Vec<&[u8]> = trimmed.split(|&b| b == b'/').collect();
    let api = |n: usize, second: &[u8]| {
        parts.len() == n && parts[0] == b"api" && parts[1] == second && !parts[2].is_empty()
    };
    if websocket {
        if api(4, b"sessions") && parts[3] == b"events" {
            return Route::Events(parts[2]);
        }
        return Route::WebSocketElsewhere;
    }
    match path {
        b"/api/capabilities" => return Route::Capabilities,
        b"/api/folders/pick" => return Route::FoldersPick,
        b"/api/players" => return Route::Players,
        b"/api/projects" => return Route::Projects,
        b"/api/settings" => return Route::Settings,
        _ => {}
    }
    if api(3, b"projects") {
        return Route::Project(parts[2]);
    }
    if api(4, b"projects") {
        match parts[3] {
            b"sessions" => return Route::ProjectSessions(parts[2]),
            b"search" => return Route::ProjectSearch(parts[2]),
            b"runs" => return Route::ProjectRuns(parts[2]),
            _ => {}
        }
    }
    if api(4, b"players") && parts[3] == b"options" {
        return Route::PlayerOptions(parts[2]);
    }
    if api(3, b"sessions") {
        return Route::Session(parts[2]);
    }
    if api(3, b"runs") {
        return Route::Run(parts[2]);
    }
    if api(4, b"runs") && (parts[3] == b"cancel" || parts[3] == b"keep") {
        return Route::RunAction(parts[2], parts[3]);
    }
    if parts.len() >= 4 && parts[0] == b"api" && parts[1] == b"sessions" && !parts[2].is_empty() {
        return session_route(parts[2], &parts[3..]);
    }
    if web && path == b"/" {
        return Route::Shell;
    }
    if web && path == b"/api/bootstrap" {
        return Route::Bootstrap;
    }
    if web && let Some(rest) = path.strip_prefix(b"/assets/") {
        return Route::Asset([b"assets/".as_slice(), rest].concat());
    }
    Route::NotFound
}

/// Go's `sessionRoute`.
fn session_route<'a>(sid: &'a [u8], rest: &[&'a [u8]]) -> Route<'a> {
    match rest {
        [b"messages"] => Route::SessionMessages(sid),
        [b"cancel"] => Route::SessionCancel(sid),
        [b"attachments", name] if !name.is_empty() => Route::SessionAttachment(sid, name),
        [b"review"] => Route::SessionReview(sid),
        [b"diff"] => Route::SessionDiff(sid),
        [b"permissions", rid] if !rid.is_empty() => Route::SessionPermission(sid, rid),
        // The events route only accepts WebSocket upgrades; plain HTTP finds no route.
        _ => Route::NotFound,
    }
}

impl Route<'_> {
    /// The methods the route takes, in Go's order (`GET` also allows `HEAD`). Routes
    /// that answer without a method check have none.
    pub(crate) fn methods(&self) -> &'static [&'static str] {
        match self {
            Route::Capabilities
            | Route::Players
            | Route::PlayerOptions(_)
            | Route::ProjectSearch(_)
            | Route::Run(_)
            | Route::SessionAttachment(..)
            | Route::SessionDiff(_)
            | Route::Shell
            | Route::Asset(_) => &["GET"],
            Route::FoldersPick
            | Route::RunAction(..)
            | Route::SessionMessages(_)
            | Route::SessionCancel(_)
            | Route::SessionPermission(..)
            | Route::Bootstrap => &["POST"],
            Route::Projects
            | Route::ProjectSessions(_)
            | Route::ProjectRuns(_)
            | Route::SessionReview(_) => &["GET", "POST"],
            Route::Settings => &["GET", "PUT"],
            Route::Session(_) => &["PATCH", "DELETE"],
            Route::Project(_) => &["DELETE"],
            Route::Events(_) | Route::WebSocketElsewhere | Route::NotFound => &[],
        }
    }
}

/// Go's `methodAllowed`: true if `method` is listed (`GET` implies `HEAD`); otherwise
/// it answers 405 with an `Allow` header.
pub(crate) fn method_allowed(method: &str, methods: &[&str], resp: &mut Response) -> bool {
    if methods
        .iter()
        .any(|&m| method == m || (m == "GET" && method == "HEAD"))
    {
        return true;
    }
    let mut allow = methods.join(", ");
    for &m in methods {
        if m == "GET" {
            allow.push_str(", HEAD");
        }
    }
    resp.set_header("Allow", allow);
    resp.error("Method Not Allowed", 405);
    false
}

#[cfg(test)]
#[path = "routes_tests.rs"]
mod tests;
