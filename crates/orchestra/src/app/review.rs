//! The review route, copied from Go's `review` handler (`internal/app/server.go`):
//! `GET /api/sessions/<sid>/review` is what the review buttons can do; `POST {action,
//! ...}` runs commit, discard, merge, pr or verify on the session. The body is read on
//! the runtime; everything else runs on a blocking thread.

use std::sync::Arc;

use super::body::read_body;
use super::errors::ApiError;
use super::manager::Manager;
use super::turns::path_id;
use super::{App, Call, MAX_BODY_BYTES, Response, blocking, write_json};
use crate::gojson::{self, Value};
use crate::players::Map;

/// Go's `writeJSON` of a map: sorted keys, no HTML escaping.
fn map_json(map: Map) -> Result<String, ApiError> {
    let mut text = String::new();
    gojson::encode_compact(&Value::Object(map), false, &mut text)
        .map_err(|err| ApiError::Internal(err.to_string()))?;
    Ok(text)
}

/// Runs the action a POST body asks for: the answer's status and JSON.
fn act(manager: &Arc<Manager>, sid: &str, data: &Map) -> Result<(u16, Map), ApiError> {
    let null = Value::Null;
    let get = |key: &str| data.get(key).unwrap_or(&null);
    let action = match get("action") {
        Value::String(action) => action.as_str(),
        _ => "",
    };
    let mut result = match action {
        "commit" => manager.commit(sid, get("message"))?,
        "discard" => {
            manager.discard(sid, get("confirm"))?;
            Map::new()
        }
        "merge" => manager.merge(sid)?,
        "pr" => manager.open_pr(sid, get("title"), get("body"), get("confirm"))?,
        "verify" => {
            manager.verify(sid)?;
            let status = Value::String("verifying".to_owned());
            return Ok((202, Map::from([("status".to_owned(), status)])));
        }
        _ => {
            return Err(ApiError::Request(
                "action must be commit, discard, merge, pr or verify".to_owned(),
            ));
        }
    };
    result.insert("ok".to_owned(), Value::Bool(true));
    Ok((200, result))
}

impl App {
    /// Go's `review`.
    pub(super) async fn review(
        &self,
        call: &Call<'_>,
        sid: &[u8],
        body: axum::body::Body,
        resp: &mut Response,
    ) -> Result<(), ApiError> {
        let sid = path_id(sid);
        let manager = Arc::clone(&self.inner.manager);
        if call.method != "POST" {
            let state = blocking(move || manager.review_state(&sid)).await??;
            write_json(resp, 200, map_json(state)?);
            return Ok(());
        }
        let fields = ["action", "message", "confirm", "title", "body"];
        let data = read_body(call.headers, body, &fields, MAX_BODY_BYTES).await?;
        let (status, answer) = blocking(move || act(&manager, &sid, &data)).await??;
        write_json(resp, status, map_json(answer)?);
        Ok(())
    }
}

#[cfg(test)]
#[path = "review_tests.rs"]
mod tests;
