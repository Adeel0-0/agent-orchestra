//! Event, handoff and state types shared with the Python implementation, ported from
//! Go's `internal/model`.
//!
//! The JSON field names and the string values are an on-disk format: every
//! implementation reads and writes them. JSON values are the `float64`-only values of
//! [`crate::gojson`], so numbers behave as they do in Go. The helpers `py_str` and
//! `py_float` show a value the way Python's `str()` and `float()` would, as far as Go
//! copies that; where Go differs from Python, Rust copies Go.

use std::collections::BTreeMap;
use std::fmt::{self, Write as _};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::gojson::{self, DecodeError, Value};

mod gofloat;
pub use gofloat::{ParseFloatError, parse_go_float};

/// Go's `int64(f)` (and `int(f)` on 64-bit systems), which Go leaves to the hardware
/// when `f` doesn't fit. Measured with Go 1.27.2: on x86-64 (`CVTTSD2SQ`) NaN and
/// anything outside the range give `i64::MIN`; on ARM64 (`FCVTZS`) the result
/// saturates and NaN gives 0, as Rust's `as` does. In range, both drop the fraction.
///
/// 32-bit x86 (GOARCH=386) differs again: Go converts in software there, so `int64(1e300)`
/// is 0 and `int64(9.3e18)` wraps to -9146744073709551616 (measured). Neither Go
/// nor this port is built for it, so this follows the `as` rule there.
pub fn go_float_to_int(f: f64) -> i64 {
    /// 2^63, the first `f64` past `i64::MAX`.
    const LIMIT: f64 = 9_223_372_036_854_775_808.0;
    if cfg!(target_arch = "x86_64") && !(-LIMIT..LIMIT).contains(&f) {
        return i64::MIN;
    }
    // In range on x86-64, or ARM64's saturating conversion.
    f as i64
}

/// A JSON object, as Go's `map[string]any`: keys sorted, numbers `f64`.
pub type Map = BTreeMap<String, Value>;

/// The kind of an event. The text is written to `events.jsonl` verbatim.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EventType {
    /// `AGENT_CLAIM`.
    AgentClaim,
    /// `AGENT_HEARTBEAT`.
    AgentHeartbeat,
    /// `TASK_PROGRESS`.
    TaskProgress,
    /// `HANDOFF_REQUEST`.
    HandoffRequest,
    /// `REVIEW_REQUEST`.
    ReviewRequest,
    /// `REVIEW_VERDICT`.
    ReviewVerdict,
    /// `VERIFICATION_STARTED`.
    VerificationStarted,
    /// `VERIFICATION_RESULT`.
    VerificationResult,
    /// `GIT_COMMITTED`.
    GitCommitted,
    /// `GIT_SYNCED`.
    GitSynced,
    /// `GIT_SYNC_FAILED`.
    GitSyncFailed,
    /// `CI_UPDATE`.
    CiUpdate,
    /// `EMERGENCY_STOP`.
    EmergencyStop,
    /// `RESUME_WORK`.
    ResumeWork,
    /// `CUSTOM_EVENT`, which also stands for any unrecognized type.
    CustomEvent,
}

impl EventType {
    /// Every event type, once.
    pub const ALL: [Self; 15] = [
        Self::AgentClaim,
        Self::AgentHeartbeat,
        Self::TaskProgress,
        Self::HandoffRequest,
        Self::ReviewRequest,
        Self::ReviewVerdict,
        Self::VerificationStarted,
        Self::VerificationResult,
        Self::GitCommitted,
        Self::GitSynced,
        Self::GitSyncFailed,
        Self::CiUpdate,
        Self::EmergencyStop,
        Self::ResumeWork,
        Self::CustomEvent,
    ];

    /// The text written to disk.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AgentClaim => "AGENT_CLAIM",
            Self::AgentHeartbeat => "AGENT_HEARTBEAT",
            Self::TaskProgress => "TASK_PROGRESS",
            Self::HandoffRequest => "HANDOFF_REQUEST",
            Self::ReviewRequest => "REVIEW_REQUEST",
            Self::ReviewVerdict => "REVIEW_VERDICT",
            Self::VerificationStarted => "VERIFICATION_STARTED",
            Self::VerificationResult => "VERIFICATION_RESULT",
            Self::GitCommitted => "GIT_COMMITTED",
            Self::GitSynced => "GIT_SYNCED",
            Self::GitSyncFailed => "GIT_SYNC_FAILED",
            Self::CiUpdate => "CI_UPDATE",
            Self::EmergencyStop => "EMERGENCY_STOP",
            Self::ResumeWork => "RESUME_WORK",
            Self::CustomEvent => "CUSTOM_EVENT",
        }
    }

    /// The matching type, or `CUSTOM_EVENT` for anything unrecognized. Only the exact
    /// text matches: case and spaces count.
    pub fn parse(text: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|kind| kind.as_str() == text)
            .unwrap_or(Self::CustomEvent)
    }
}

impl fmt::Display for EventType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The state of the orchestra. The text matches `OrchestraState` in Python.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum State {
    /// `IDLE_CLEAN`.
    IdleClean,
    /// `WRITER_ACTIVE`.
    WriterActive,
    /// `READY_NEEDS_VERIFY`.
    ReadyNeedsVerify,
    /// `VERIFYING`.
    Verifying,
    /// `READY_VERIFIED`.
    ReadyVerified,
    /// `SYNCING`.
    Syncing,
    /// `CI_MONITORING`.
    CiMonitoring,
    /// `PAUSED_CHECKPOINT`.
    PausedCheckpoint,
    /// `ERROR`.
    Error,
}

impl State {
    /// Every state, once.
    pub const ALL: [Self; 9] = [
        Self::IdleClean,
        Self::WriterActive,
        Self::ReadyNeedsVerify,
        Self::Verifying,
        Self::ReadyVerified,
        Self::Syncing,
        Self::CiMonitoring,
        Self::PausedCheckpoint,
        Self::Error,
    ];

    /// The text written to disk.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::IdleClean => "IDLE_CLEAN",
            Self::WriterActive => "WRITER_ACTIVE",
            Self::ReadyNeedsVerify => "READY_NEEDS_VERIFY",
            Self::Verifying => "VERIFYING",
            Self::ReadyVerified => "READY_VERIFIED",
            Self::Syncing => "SYNCING",
            Self::CiMonitoring => "CI_MONITORING",
            Self::PausedCheckpoint => "PAUSED_CHECKPOINT",
            Self::Error => "ERROR",
        }
    }
}

impl fmt::Display for State {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One line of `events.jsonl`.
#[derive(Clone, Debug, PartialEq)]
pub struct AgentEvent {
    /// The event's id (`evt_` and 12 hex digits when made by [`new_event_id`]).
    pub event_id: String,
    /// What kind of event it is.
    pub event_type: EventType,
    /// The agent that wrote it.
    pub source_agent: String,
    /// The event's own data.
    pub payload: Map,
    /// When it was written, in Unix seconds.
    pub timestamp: f64,
}

/// `"evt_"` and 12 lowercase hex digits, like Python's `uuid4().hex[:12]`.
pub fn new_event_id() -> String {
    format!("evt_{}", random_hex(6))
}

/// `2 * n` lowercase hex digits made from `n` random bytes from the operating system's
/// generator (Go: `RandomHex`, which uses `crypto/rand`).
///
/// # Panics
///
/// If the operating system can't give random bytes. Go's `crypto/rand.Read` crashes
/// the program in that case too; nothing safe can go on without random ids.
pub fn random_hex(n: usize) -> String {
    let mut bytes = vec![0_u8; n];
    if let Err(err) = getrandom::fill(&mut bytes) {
        panic!("crypto/rand: failed to read random data: {err}");
    }
    let mut out = String::with_capacity(2 * n);
    for byte in bytes {
        // Writing to a String can't fail.
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// The current time as float Unix seconds, like Python's `time.time()`.
pub fn now() -> f64 {
    let nanos = match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(after) => i64::try_from(after.as_nanos()).unwrap_or(i64::MAX),
        Err(before) => i64::try_from(before.duration().as_nanos()).map_or(i64::MIN, |n| -n),
    };
    // The same two steps as Go: float64(UnixNano()) / 1e9.
    nanos as f64 / 1e9
}

/// A line of `events.jsonl` that [`parse_event`] can't use. The line is skipped.
#[derive(Clone, Debug, PartialEq)]
pub enum ParseEventError {
    /// Not JSON, or JSON that Go's decoder rejects (Go's own text differs; see
    /// `docs/rust/PORTING.md`).
    Syntax(DecodeError),
    /// JSON, but an array, text, `true`/`false` or a number: the text is Go's
    /// `json: cannot unmarshal <kind> into Go value of type map[string]interface {}`.
    WrongKind(&'static str),
    /// The JSON text `null`.
    NotAnObject,
    /// A `payload` that is not an object (including `null`).
    PayloadNotObject,
    /// A `timestamp` that can't be read as a number.
    Timestamp(PyFloatError),
}

impl fmt::Display for ParseEventError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Syntax(err) => err.fmt(f),
            Self::WrongKind(kind) => write!(
                f,
                "json: cannot unmarshal {kind} into Go value of type map[string]interface {{}}"
            ),
            Self::NotAnObject => f.write_str("event is not a JSON object"),
            Self::PayloadNotObject => f.write_str("payload is not an object"),
            Self::Timestamp(err) => err.fmt(f),
        }
    }
}

impl std::error::Error for ParseEventError {}

/// Reads one `events.jsonl` line the way `AgentEvent.from_dict` does: a missing
/// `event_id` is `""`, a missing `source_agent` is `"unknown"`, an unknown event type
/// becomes `CUSTOM_EVENT`, a missing `timestamp` means now, and a `payload` that is not
/// an object is an error (Python's `dict()` raises, and the line is skipped).
///
/// # Errors
///
/// [`ParseEventError`] for a line that isn't a JSON object, a `payload` that isn't an
/// object, or a `timestamp` that [`py_float`] rejects.
pub fn parse_event(line: &[u8]) -> Result<AgentEvent, ParseEventError> {
    let mut raw = decode_object(line)?;
    let mut event = AgentEvent {
        event_id: py_str(&raw, "event_id", ""),
        event_type: EventType::parse(&py_str(&raw, "event_type", EventType::CustomEvent.as_str())),
        source_agent: py_str(&raw, "source_agent", "unknown"),
        payload: Map::new(),
        timestamp: now(),
    };
    // The payload is moved out, not copied: copying a value nested 10000 deep would
    // recurse that far.
    // (`Value` has its own `Drop`, so its contents are taken, not matched by value.)
    match raw.remove("payload").as_mut() {
        None => {}
        Some(Value::Object(members)) => event.payload = std::mem::take(members),
        Some(_) => return Err(ParseEventError::PayloadNotObject),
    }
    if let Some(timestamp) = raw.get("timestamp") {
        event.timestamp = py_float(timestamp).map_err(ParseEventError::Timestamp)?;
    }
    Ok(event)
}

/// Go's `json.Unmarshal` of a line into `map[string]any`: the syntax is checked first,
/// then the kind of value decides.
fn decode_object(line: &[u8]) -> Result<Map, ParseEventError> {
    gojson::check_syntax(line).map_err(ParseEventError::Syntax)?;
    let kind = match line
        .iter()
        .find(|b| !matches!(b, b' ' | b'\t' | b'\r' | b'\n'))
    {
        Some(b'n') => return Err(ParseEventError::NotAnObject),
        Some(b'{') => {
            return gojson::decode(line)
                .map_err(ParseEventError::Syntax)?
                .into_object()
                .ok_or(ParseEventError::NotAnObject);
        }
        Some(b'[') => "array",
        Some(b'"') => "string",
        Some(b't' | b'f') => "bool",
        _ => "number",
    };
    Err(ParseEventError::WrongKind(kind))
}

/// The handoff an agent writes when it stops (`orchestra.models.HandoffPayload`).
#[derive(Clone, Debug, PartialEq)]
pub struct HandoffPayload {
    /// The task id.
    pub task_id: String,
    /// The agent that wrote the handoff.
    pub agent_id: String,
    /// `"complete"`, `"paused"`, `"failed"` or `"unknown"`.
    pub status: String,
    /// What the agent says it did.
    pub summary: String,
    /// The files it changed, as written (`None` when the field was missing or not a list).
    pub changed_files: Option<Vec<Value>>,
    /// Test results, as written (empty when missing or not an object).
    pub test_results: Map,
    /// When the handoff was written, in Unix seconds.
    pub timestamp: f64,
}

/// Reads a handoff like `HandoffPayload.from_dict`. A missing status is `"unknown"`: a
/// handoff that doesn't say it's complete is never treated as complete. A missing or
/// unreadable timestamp means now.
///
/// `data` is consumed: the lists and objects inside it move into the handoff instead of
/// being copied (a copy of a value nested 10000 deep would recurse that far).
pub fn handoff_from_dict(mut data: Map) -> HandoffPayload {
    let mut handoff = HandoffPayload {
        task_id: py_str(&data, "task_id", ""),
        agent_id: py_str(&data, "agent_id", ""),
        status: py_str(&data, "status", "unknown"),
        summary: py_str(&data, "summary", ""),
        changed_files: None,
        test_results: Map::new(),
        timestamp: now(),
    };
    if let Some(Value::Array(files)) = data.remove("changed_files").as_mut() {
        handoff.changed_files = Some(std::mem::take(files));
    }
    if let Some(Value::Object(results)) = data.remove("test_results").as_mut() {
        handoff.test_results = std::mem::take(results);
    }
    if let Some(Ok(timestamp)) = data.get("timestamp").map(py_float) {
        handoff.timestamp = timestamp;
    }
    handoff
}

/// `str(data.get(key, default))` the way Python formats common JSON values: `None`,
/// `True` and `False`; a number with no fraction below 1e16 as an integer (Go can't
/// tell a JSON integer from a float, so Python's `7.0` is `7` here and `-0.0` is `0`);
/// other numbers as Go's `%g`; and a list or object as Go's compact JSON with `<`, `>`
/// and `&` escaped (Python would print its own repr). A value Go's encoder refuses (NaN
/// or an infinity inside a list or object) gives `""`.
pub fn py_str(data: &Map, key: &str, default: &str) -> String {
    match data.get(key) {
        None => default.to_owned(),
        Some(Value::Null) => "None".to_owned(),
        Some(Value::String(text)) => text.clone(),
        Some(Value::Bool(true)) => "True".to_owned(),
        Some(Value::Bool(false)) => "False".to_owned(),
        Some(Value::Number(n)) => number_text(*n),
        Some(other) => marshal_html(other),
    }
}

/// A number as `PyStr` shows it.
fn number_text(n: f64) -> String {
    if n == n.trunc() && n.abs() < 1e16 {
        // |n| < 1e16 fits an i64, and -0.0 becomes 0.
        return format!("{}", n as i64);
    }
    format_g_shortest(n)
}

/// Go's `strconv.FormatFloat(n, 'g', -1, 64)`: the shortest digits that read back the
/// same, in exponent form below 1e-4 or from 1e6 up (`1e-05`, `1.2345675e+06`: at least
/// two exponent digits), otherwise in plain form.
fn format_g_shortest(n: f64) -> String {
    if n.is_nan() {
        return "NaN".to_owned();
    }
    if n.is_infinite() {
        return if n > 0.0 { "+Inf" } else { "-Inf" }.to_owned();
    }
    let sign = if n.is_sign_negative() { "-" } else { "" };
    if n == 0.0 {
        return format!("{sign}0");
    }
    // Rust's `{:e}` also writes the shortest digits that read back the same.
    let scientific = format!("{:e}", n.abs());
    let (mantissa, exponent) = scientific.split_once('e').unwrap_or((&scientific, "0"));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    let (first, rest) = digits.split_at(1);
    let mut out = sign.to_owned();
    if !(-4..6).contains(&exponent) {
        out.push_str(first);
        if !rest.is_empty() {
            out.push('.');
            out.push_str(rest);
        }
        // Writing to a String can't fail.
        let _ = write!(
            out,
            "e{}{:02}",
            if exponent < 0 { '-' } else { '+' },
            exponent.unsigned_abs()
        );
    } else if exponent < 0 {
        out.push_str("0.");
        out.push_str(&"0".repeat(exponent.unsigned_abs() as usize - 1));
        out.push_str(&digits);
    } else {
        let whole = exponent.unsigned_abs() as usize + 1;
        if digits.len() <= whole {
            out.push_str(&digits);
            out.push_str(&"0".repeat(whole - digits.len()));
        } else {
            let (int_part, fraction) = digits.split_at(whole);
            out.push_str(int_part);
            out.push('.');
            out.push_str(fraction);
        }
    }
    out
}

/// Go's `json.Marshal` of a value: compact, with `<`, `>` and `&` escaped inside text.
/// `""` when Go's encoder refuses the value (`PyStr` ignores that error).
///
/// This takes the text [`gojson::encode`] writes (Go's encoder with `", "` and `": "`
/// separators) and removes the separators' spaces outside strings. It works without
/// recursion, so a value nested 10000 deep is fine.
fn marshal_html(value: &Value) -> String {
    let mut spaced = String::new();
    if gojson::encode(value, &mut spaced).is_err() {
        return String::new();
    }
    let mut out = String::with_capacity(spaced.len());
    let (mut in_string, mut escaped) = (false, false);
    for c in spaced.chars() {
        if !in_string {
            // The only spaces outside strings are the separators' spaces.
            if c != ' ' {
                in_string = c == '"';
                out.push(c);
            }
            continue;
        }
        match c {
            '<' => out.push_str("\\u003c"),
            '>' => out.push_str("\\u003e"),
            '&' => out.push_str("\\u0026"),
            _ => out.push(c),
        }
        if escaped {
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if c == '"' {
            in_string = false;
        }
    }
    out
}

/// Go's `%v` of a value, as it appears in `not a number: ...`: `<nil>`, `true`, `%g`
/// numbers, text as it is, a list as `[a b]` and an object as `map[k:v k2:v2]` with
/// sorted keys. It works without recursion.
fn format_v(value: &Value) -> String {
    enum Work<'a> {
        Value(&'a Value),
        Key(&'a str),
        Text(&'static str),
    }
    let mut out = String::new();
    let mut work = vec![Work::Value(value)];
    while let Some(next) = work.pop() {
        match next {
            Work::Text(text) => out.push_str(text),
            Work::Key(key) => {
                out.push_str(key);
                out.push(':');
            }
            Work::Value(Value::Null) => out.push_str("<nil>"),
            Work::Value(Value::Bool(b)) => out.push_str(if *b { "true" } else { "false" }),
            Work::Value(Value::Number(n)) => out.push_str(&format_g_shortest(*n)),
            Work::Value(Value::String(text)) => out.push_str(text),
            Work::Value(Value::Array(items)) => {
                out.push('[');
                work.push(Work::Text("]"));
                for (i, item) in items.iter().enumerate().rev() {
                    work.push(Work::Value(item));
                    if i > 0 {
                        work.push(Work::Text(" "));
                    }
                }
            }
            Work::Value(Value::Object(members)) => {
                out.push_str("map[");
                work.push(Work::Text("]"));
                for (i, (key, item)) in members.iter().enumerate().rev() {
                    work.push(Work::Value(item));
                    work.push(Work::Key(key));
                    if i > 0 {
                        work.push(Work::Text(" "));
                    }
                }
            }
        }
    }
    out
}

/// Why [`py_float`] couldn't read a value as a number.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PyFloatError {
    /// Text that Go's `strconv.ParseFloat` rejects.
    Text(ParseFloatError),
    /// A value that is neither a number, text nor a boolean: Go's `%v` of it.
    NotANumber(String),
}

impl fmt::Display for PyFloatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Text(err) => err.fmt(f),
            Self::NotANumber(shown) => write!(f, "not a number: {shown}"),
        }
    }
}

impl std::error::Error for PyFloatError {}

/// A JSON number, a numeric text or a boolean as Python's `float()` reads it, with Go's
/// rules for the text (`ParseFloat`: no surrounding spaces, `_` separators and
/// hexadecimal floats accepted).
///
/// # Errors
///
/// [`PyFloatError`] for anything else, including text that is out of range (`"1e999"`):
/// Go returns an infinity with that error and callers treat it as a failure.
pub fn py_float(value: &Value) -> Result<f64, PyFloatError> {
    match value {
        Value::Number(n) => Ok(*n),
        Value::String(text) => parse_go_float(text).map_err(PyFloatError::Text),
        Value::Bool(b) => Ok(if *b { 1.0 } else { 0.0 }),
        other => Err(PyFloatError::NotANumber(format_v(other))),
    }
}

/// `lock["expires_at"]` as a number, with a missing or non-numeric value as 0, like
/// `current.get("expires_at", 0)` in Python.
pub fn lock_expires_at(lock: &Map) -> f64 {
    lock.get("expires_at")
        .and_then(|value| py_float(value).ok())
        .unwrap_or(0.0)
}

#[cfg(test)]
#[path = "model_tests.rs"]
mod tests;
