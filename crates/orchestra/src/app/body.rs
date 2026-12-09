//! Request bodies, copied from Go's `readBody` (`internal/app/server.go`).

use std::collections::BTreeMap;
use std::future::poll_fn;
use std::pin::Pin;

use axum::body::{Body, HttpBody};

use super::errors::ApiError;
use super::gohttp::Headers;
use crate::gojson::{self, Value};

/// Go's "Invalid JSON body".
const INVALID_JSON: &str = "Invalid JSON body";

/// Go's "Unexpected request fields".
const UNEXPECTED_FIELDS: &str = "Unexpected request fields";

/// Reads a JSON object of at most `max` bytes whose keys are all in `allowed`.
///
/// As in Go: the `Content-Type` (its first value, up to any `;`) must be exactly
/// `application/json`; at most `max + 1` bytes are read, and more than `max` is
/// [`ApiError::BodyTooLarge`]; a read error, text that isn't UTF-8, or JSON Go's
/// `json.Unmarshal` refuses is "Invalid JSON body"; anything but an object, or an
/// unknown key, is "Unexpected request fields".
pub(crate) async fn read_body(
    headers: &Headers,
    body: Body,
    allowed: &[&str],
    max: usize,
) -> Result<BTreeMap<String, Value>, ApiError> {
    let content_type = headers.get("content-type");
    let main_type = content_type
        .split(|&b| b == b';')
        .next()
        .unwrap_or_default();
    if main_type != b"application/json" {
        return Err(ApiError::Request("Expected application/json".to_owned()));
    }
    let data = read_limited(body, max + 1)
        .await
        .map_err(|()| ApiError::Request(INVALID_JSON.to_owned()))?;
    if data.len() > max {
        return Err(ApiError::BodyTooLarge(max));
    }
    if std::str::from_utf8(&data).is_err() {
        return Err(ApiError::Request(INVALID_JSON.to_owned()));
    }
    let value = gojson::decode(&data).map_err(|_| ApiError::Request(INVALID_JSON.to_owned()))?;
    let object = value
        .into_object()
        .ok_or_else(|| ApiError::Request(UNEXPECTED_FIELDS.to_owned()))?;
    if object.keys().any(|key| !allowed.contains(&key.as_str())) {
        return Err(ApiError::Request(UNEXPECTED_FIELDS.to_owned()));
    }
    Ok(object)
}

/// Go's `io.ReadAll(io.LimitReader(body, limit))`: the first `limit` bytes, leaving
/// the rest unread. `Err` is a read error.
pub(crate) async fn read_limited(mut body: Body, limit: usize) -> Result<Vec<u8>, ()> {
    let mut data = Vec::new();
    while data.len() < limit {
        let frame = poll_fn(|cx| Pin::new(&mut body).poll_frame(cx)).await;
        match frame {
            None => break,
            Some(Err(_)) => return Err(()),
            Some(Ok(frame)) => {
                if let Ok(chunk) = frame.into_data() {
                    let room = limit - data.len();
                    data.extend_from_slice(&chunk[..chunk.len().min(room)]);
                }
            }
        }
    }
    Ok(data)
}
