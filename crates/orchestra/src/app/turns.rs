//! The turn routes, copied from Go's `messages`, `cancel` and `permission` handlers
//! (`internal/app/server.go`): `POST /api/sessions/<sid>/messages`,
//! `POST /api/sessions/<sid>/cancel` and `POST /api/sessions/<sid>/permissions/<id>`.
//! The body is read on the runtime; everything else runs on a blocking thread, since
//! the store and the manager block.

use std::sync::Arc;

use super::body::read_body;
use super::data::session_json;
use super::errors::ApiError;
use super::manager::Manager;
use super::{App, Call, MAX_BODY_BYTES, Response, blocking, ordered_object, write_json};
use crate::gojson::Value;
use crate::store::{Attachment, SessionChange, py_strip};

/// Go's `maxMessageBytes`: a message body with images, base64 encoded.
pub(crate) const MAX_MESSAGE_BYTES: usize = 32 << 20;

/// An id from the path. Go compares the raw bytes with the stored ids, which are UTF-8,
/// so bytes that aren't UTF-8 match nothing; a replaced text matches nothing either.
pub(super) fn path_id(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// Go's `firstLine`: Python's `s.splitlines()[0]`.
pub(crate) fn first_line(s: &str) -> &str {
    let end = s
        .find([
            '\n', '\r', '\u{b}', '\u{c}', '\u{1c}', '\u{1d}', '\u{1e}', '\u{85}', '\u{2028}',
            '\u{2029}',
        ])
        .unwrap_or(s.len());
    &s[..end]
}

/// Go's `truncateRunes`: Python's `s[:n]`.
pub(crate) fn truncate_runes(s: &str, n: usize) -> &str {
    match s.char_indices().nth(n) {
        Some((i, _)) => &s[..i],
        None => s,
    }
}

impl App {
    /// Go's `messages`: stores the images (refusing early when the session is busy),
    /// starts the turn, names a new session after the prompt's first line, and answers
    /// 202.
    pub(super) async fn messages(
        &self,
        call: &Call<'_>,
        sid: &[u8],
        body: axum::body::Body,
        resp: &mut Response,
    ) -> Result<(), ApiError> {
        let data = read_body(call.headers, body, &["prompt", "images"], MAX_MESSAGE_BYTES).await?;
        let sid = path_id(sid);
        let manager = Arc::clone(&self.inner.manager);
        let store = self.store_handle();
        let answer = sid.clone();
        blocking(move || -> Result<(), ApiError> {
            let prompt = data.get("prompt").cloned().unwrap_or(Value::Null);
            let mut images: Vec<Attachment> = Vec::new();
            if let Some(raw) = data.get("images").filter(|v| **v != Value::Null) {
                // Refuse early, before decoding and writing up to 20 MB of images.
                manager.settle(&sid);
                if manager.busy(&sid) {
                    return Err(ApiError::Conflict(
                        "A turn is already running in this session".to_owned(),
                    ));
                }
                images = super::lock_store(&store, |s| s.save_attachments(&sid, raw))?;
            }
            if let Err(err) = manager.start(&sid, &prompt, &images) {
                // Go ignores a failure to remove them; so does `delete_attachments`.
                let _ = super::lock_store(&store, |s| {
                    s.delete_attachments(&images);
                    Ok(())
                });
                return Err(err);
            }
            let session = super::lock_store(&store, |s| s.session(&sid))?;
            if session.title == "New session"
                && let Value::String(text) = &prompt
            {
                let title = truncate_runes(first_line(py_strip(text)), 60).to_owned();
                super::lock_store(&store, |s| s.update_session_title(&sid, &title))?;
            }
            Ok(())
        })
        .await??;
        let body = ordered_object(&[
            ("session_id".to_owned(), Value::String(answer)),
            ("status".to_owned(), Value::String("running".to_owned())),
        ])?;
        write_json(resp, 202, body);
        Ok(())
    }

    /// `DELETE /api/sessions/<sid>`: for good, with its transcript and its pictures.
    pub(super) async fn delete_session(
        &self,
        sid: &[u8],
        resp: &mut Response,
    ) -> Result<(), ApiError> {
        let sid = path_id(sid);
        let manager = Arc::clone(&self.inner.manager);
        blocking(move || manager.delete_session(&sid)).await??;
        write_json(resp, 200, "{}".to_owned());
        Ok(())
    }

    /// `DELETE /api/projects/<pid>`: out of the list. Nothing of it is deleted.
    pub(super) async fn remove_project(
        &self,
        pid: &[u8],
        resp: &mut Response,
    ) -> Result<(), ApiError> {
        let pid = path_id(pid);
        let manager = Arc::clone(&self.inner.manager);
        blocking(move || manager.remove_project(&pid)).await??;
        write_json(resp, 200, "{}".to_owned());
        Ok(())
    }

    /// `PATCH /api/sessions/<sid>`: another model, effort or access from the next turn on,
    /// another title, or out of the list and back. The answer is the session.
    pub(super) async fn change_session(
        &self,
        call: &Call<'_>,
        sid: &[u8],
        body: axum::body::Body,
        resp: &mut Response,
    ) -> Result<(), ApiError> {
        let data = read_body(call.headers, body, &SessionChange::KEYS, MAX_BODY_BYTES).await?;
        let sid = path_id(sid);
        let manager = Arc::clone(&self.inner.manager);
        let session = blocking(move || manager.change_session(&sid, &data)).await??;
        write_json(resp, 200, session_json(&session)?);
        Ok(())
    }

    /// Go's `cancel`: a body is read only when a `Content-Type` is sent.
    pub(super) async fn cancel(
        &self,
        call: &Call<'_>,
        sid: &[u8],
        body: axum::body::Body,
        resp: &mut Response,
    ) -> Result<(), ApiError> {
        let data = if call.headers.get("content-type").is_empty() {
            Default::default()
        } else {
            read_body(call.headers, body, &["confirm_stopped"], MAX_BODY_BYTES).await?
        };
        let sid = path_id(sid);
        let manager = Arc::clone(&self.inner.manager);
        let store = self.store_handle();
        let status = blocking(move || -> Result<String, ApiError> {
            super::lock_store(&store, |s| s.session(&sid))?;
            let confirm = match data.get("confirm_stopped") {
                None => false,
                Some(Value::Bool(confirm)) => *confirm,
                Some(_) => {
                    return Err(ApiError::Request(
                        "confirm_stopped must be boolean".to_owned(),
                    ));
                }
            };
            manager.cancel(&sid, confirm)?;
            Ok(super::lock_store(&store, |s| s.session(&sid))?.status)
        })
        .await??;
        // Go writes a map[string]string with HTML escaping off.
        let mut text = String::from("{\"status\":");
        crate::gojson::encode_string_compact(&status, false, &mut text);
        text.push('}');
        write_json(resp, 200, text);
        Ok(())
    }

    /// Go's `permission`: answers a pending permission request.
    pub(super) async fn permission(
        &self,
        call: &Call<'_>,
        sid: &[u8],
        rid: &[u8],
        body: axum::body::Body,
        resp: &mut Response,
    ) -> Result<(), ApiError> {
        let data = read_body(call.headers, body, &["allow"], MAX_BODY_BYTES).await?;
        let sid = path_id(sid);
        // A request id that isn't UTF-8 can't be pending.
        let rid = String::from_utf8(rid.to_vec()).ok();
        let manager: Arc<Manager> = Arc::clone(&self.inner.manager);
        let store = self.store_handle();
        blocking(move || -> Result<(), ApiError> {
            super::lock_store(&store, |s| s.session(&sid))?;
            let Some(Value::Bool(allow)) = data.get("allow") else {
                return Err(ApiError::Request("allow must be boolean".to_owned()));
            };
            let Some(rid) = rid else {
                return Err(ApiError::Conflict(
                    "Permission request is not pending in this session".to_owned(),
                ));
            };
            manager.answer(&sid, &rid, *allow)
        })
        .await??;
        write_json(resp, 200, "{\"ok\":true}".to_owned());
        Ok(())
    }
}

#[cfg(test)]
#[path = "turns_tests.rs"]
mod tests;
