//! Errors a request handler returns, copied from Go's `internal/app/errors.go`.

use std::fmt;

use crate::gojson::UnsupportedNumber;
use crate::store::StoreError;

/// What a handler can fail with. Each explicit kind becomes a JSON `{"error": ...}` with
/// its status (Go's `statusFor`); [`ApiError::Internal`] is an implementation defect,
/// logged and answered with a plain `500 Internal Server Error` that leaks nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApiError {
    /// A client mistake (Go's `RequestError`): 400.
    Request(String),
    /// An unknown project or session (Go's `NotFoundError`): 404.
    NotFound(String),
    /// A conflicting turn, or a recovery step still needed (Go's `ConflictError`): 409.
    Conflict(String),
    /// A conflict the user can settle (Go's `ConfirmError`): the same request goes ahead when
    /// it repeats `confirm`, which names exactly what is being agreed to. 409.
    Confirm {
        /// The question.
        msg: String,
        /// What the request has to repeat.
        confirm: String,
    },
    /// A body over the limit (Go's `BodyTooLargeError`): 413.
    BodyTooLarge(usize),
    /// Anything else (Go: any other error): 500, logged with this text.
    Internal(String),
}

impl ApiError {
    /// The status code and whether it is explicit (Go's `statusFor`).
    pub fn status(&self) -> (u16, bool) {
        match self {
            Self::Request(_) => (400, true),
            Self::NotFound(_) => (404, true),
            Self::Conflict(_) | Self::Confirm { .. } => (409, true),
            Self::BodyTooLarge(_) => (413, true),
            Self::Internal(_) => (500, false),
        }
    }
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Request(msg)
            | Self::NotFound(msg)
            | Self::Conflict(msg)
            | Self::Confirm { msg, .. }
            | Self::Internal(msg) => f.write_str(msg),
            Self::BodyTooLarge(limit) => write!(f, "Request body exceeds {limit} bytes"),
        }
    }
}

impl std::error::Error for ApiError {}

impl From<StoreError> for ApiError {
    fn from(err: StoreError) -> Self {
        match err {
            StoreError::Request(msg) => Self::Request(msg.to_owned()),
            StoreError::NotFound(msg) => Self::NotFound(msg.to_owned()),
            other => Self::Internal(other.to_string()),
        }
    }
}

/// Go's encoder fails on NaN and the infinities: an internal error.
impl From<UnsupportedNumber> for ApiError {
    fn from(err: UnsupportedNumber) -> Self {
        Self::Internal(err.to_string())
    }
}
