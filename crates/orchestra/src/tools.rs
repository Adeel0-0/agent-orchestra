//! The small project-scoped tools that API models use (Go: `internal/tools`).
//!
//! [`FileTools`] reads, lists, searches and writes text files. Every path the model
//! gives is resolved and confined to the project, and writes never reach `.git` or
//! `.orchestra` metadata. [`Shell`] runs approved commands in the project with a
//! deadline and bounded output; each command's whole process tree is stopped when it
//! ends, times out or is cancelled. Commands are NOT an OS sandbox. [`needs_permission`]
//! is the approval policy and [`schemas`] the JSON schemas sent to the model.
//!
//! Results and error texts are Go's, word for word, because the model reads them.
//! Concurrent filesystem changes by another process are not guarded against, as in Go
//! (see `docs/rust/PORTING.md`).

mod args;
mod fs;
mod goos;
mod paths;
mod policy;
mod realpath;
mod schemas;
mod shell;
#[cfg(test)]
mod test_support;
mod text;

use std::fmt;

pub use args::{Arg, Args, DecodeError, decode, decode_first, decode_prefix};
pub use fs::FileTools;
pub use policy::needs_permission;
pub use schemas::schemas;
pub use shell::{Cancel, DEFAULT_OUTPUT_LIMIT, Shell, ShellError};

/// Caps text returned to the model, in characters (Go: `OutputLimit`).
pub const OUTPUT_LIMIT: usize = 16000;
/// Caps files read or written by the text tools, in bytes (Go: `FileLimit`).
pub const FILE_LIMIT: usize = 1024 * 1024;
/// Bounds the files glob and grep visit (Go: `DefaultScanLimit`).
pub const DEFAULT_SCAN_LIMIT: usize = 10000;

/// One tool outcome (Go: `Result`). `path` and `kind` are set when a file changed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ToolResult {
    /// What the model reads.
    pub output: String,
    /// Whether the tool succeeded.
    pub ok: bool,
    /// The changed file, relative to the project with `/`, or empty.
    pub path: String,
    /// `"add"` or `"update"` when a file changed, else empty.
    pub kind: String,
}

/// A tool failure, reported to the model as a failed result. The text is Go's error
/// text: either a tool message (Go: `ToolError`) or an operating system error such as
/// `open <path>: The system cannot find the file specified.`
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolError {
    message: String,
}

impl ToolError {
    pub(crate) fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for ToolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ToolError {}

/// Cuts `text` to `limit` characters and marks the cut (Go: `Bounded`).
pub fn bounded(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_owned();
    }
    format!("{}\n[output truncated]", first_chars(text, limit))
}

/// The first `n` characters of `s` (Go: `firstRunes`).
fn first_chars(s: &str, n: usize) -> &str {
    match s.char_indices().nth(n) {
        Some((at, _)) => &s[..at],
        None => s,
    }
}

/// `args[name]` as a string, or `default` when it is missing and a default is given
/// (Go: `StringArg`).
///
/// # Errors
///
/// `<name> must be a string` when the value is missing (without a default) or isn't a
/// string.
pub fn string_arg(args: &Args, name: &str, default: Option<&str>) -> Result<String, ToolError> {
    match (args.get(name), default) {
        (None, Some(default)) => Ok(default.to_owned()),
        (Some(Arg::String(s)), _) => Ok(s.clone()),
        _ => Err(ToolError::new(format!("{name} must be a string"))),
    }
}

/// Whether `v` is a JSON integer (Go: `intArg`, Python's `type(v) is int`): a number
/// written without `.`, `e` or `E`, or an integer. Floats and booleans are not.
/// Values too large for `i64` saturate.
fn int_arg(v: &Arg) -> Option<i64> {
    match v {
        Arg::Number(s) => {
            if s.contains(['.', 'e', 'E']) {
                return None;
            }
            match s.parse::<i64>() {
                Ok(i) => Some(i),
                Err(err)
                    if matches!(
                        err.kind(),
                        std::num::IntErrorKind::PosOverflow | std::num::IntErrorKind::NegOverflow
                    ) =>
                {
                    Some(if s.starts_with('-') {
                        i64::MIN
                    } else {
                        i64::MAX
                    })
                }
                Err(_) => None,
            }
        }
        Arg::Int(i) => Some(*i),
        _ => None,
    }
}

/// Any number (not a bool or string), with Python's `repr` of it for messages (Go:
/// `numberArg`).
fn number_arg(v: &Arg) -> Option<(f64, String)> {
    match v {
        Arg::Number(s) => {
            // Go's ParseFloat gives ±Inf with a range error, and Rust gives the same
            // value without one; anything else that doesn't parse isn't a number.
            let f = parse_go_float(s)?;
            if s.contains(['.', 'e', 'E']) {
                Some((f, py_float_repr(f)))
            } else {
                Some((f, s.strip_prefix('+').unwrap_or(s).to_owned()))
            }
        }
        Arg::Float(f) => Some((*f, py_float_repr(*f))),
        #[allow(clippy::cast_precision_loss)] // Go's float64(n) rounds the same way
        Arg::Int(i) => Some((*i as f64, i.to_string())),
        _ => None,
    }
}

/// Go's `strconv.ParseFloat(s, 64)` for decimal number text, keeping ±Inf for values out
/// of range. Rust also reads words such as `inf` and `NaN`, which Go reads too.
fn parse_go_float(s: &str) -> Option<f64> {
    if s.is_empty() || s.contains('_') {
        return None;
    }
    s.parse::<f64>().ok()
}

/// Formats `f` like Python's `repr(float)` for ordinary magnitudes (Go: `pyFloatRepr`).
pub(crate) fn py_float_repr(f: f64) -> String {
    if f.is_nan() {
        return "nan".to_owned();
    }
    if f.is_infinite() {
        return if f > 0.0 { "inf" } else { "-inf" }.to_owned();
    }
    let abs = f.abs();
    if abs != 0.0 && !(1e-4..1e16).contains(&abs) {
        // Rust writes the shortest digits like Go's 'e' format; Python wants at least two
        // exponent digits and a sign.
        let s = format!("{f:e}");
        let (mant, exp) = s.split_once('e').unwrap_or((&s, "0"));
        let (sign, digits) = match exp.strip_prefix('-') {
            Some(d) => ("-", d),
            None => ("+", exp),
        };
        let digits = if digits.len() < 2 {
            format!("0{digits}")
        } else {
            digits.to_owned()
        };
        return format!("{mant}e{sign}{digits}");
    }
    let mut s = format!("{f}");
    if !s.contains('.') {
        s.push_str(".0");
    }
    s
}

#[cfg(test)]
#[path = "tools/tools_tests.rs"]
mod tests;
