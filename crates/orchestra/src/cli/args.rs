//! The argument parser (Go: `cmd/orchestra/args.go`), copied with its quirks:
//!
//! - Flags may come before, between or after positionals; `--name value` and
//!   `--name=value` both work, and a value may start with `-`.
//! - There is no abbreviation matching: `--sta` is not `--status`.
//! - `-x` is a flag only when it is exactly a registered one-letter alias; `-`, `-abc`
//!   and `-a=codex` stay positional.
//! - After `stop_after` positionals, everything else is positional too (`run`), and
//!   everything after a literal `--` is positional.
//! - `int` values follow Go's `strconv.Atoi` and `float` values Go's
//!   `strconv.ParseFloat` (hex floats, `_` between digits, `inf`, `nan`).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use crate::core::model::{ParseFloatError, parse_go_float};

/// What a flag holds (Go: `flagSpec.Kind`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Any text.
    String,
    /// Text that Go's `strconv.Atoi` accepts.
    Int,
    /// Text that Go's `strconv.ParseFloat` accepts.
    Float,
    /// A switch with no value.
    Bool,
}

/// One `--flag` (Go: `flagSpec`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FlagSpec {
    /// The long name, without `--`.
    pub name: &'static str,
    /// A one-letter alias such as `a` for `-a`, or `""` for none.
    pub short: &'static str,
    /// What the flag holds.
    pub kind: Kind,
    /// The value when the flag isn't given (not used for [`Kind::Bool`]).
    pub default: &'static str,
    /// The only values allowed, or empty for any.
    pub choices: &'static [&'static str],
}

impl FlagSpec {
    /// A flag with no alias, default or choices.
    pub const fn new(name: &'static str, kind: Kind) -> Self {
        Self {
            name,
            short: "",
            kind,
            default: "",
            choices: &[],
        }
    }

    /// The same flag with a default value.
    pub const fn default(self, default: &'static str) -> Self {
        Self { default, ..self }
    }

    /// The same flag with a one-letter alias.
    pub const fn short(self, short: &'static str) -> Self {
        Self { short, ..self }
    }

    /// The same flag limited to `choices`.
    pub const fn choices(self, choices: &'static [&'static str]) -> Self {
        Self { choices, ..self }
    }
}

/// The result of parsing one subcommand's arguments (Go: `parsed`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Parsed {
    /// The positionals, in order.
    pub positional: Vec<String>,
    values: BTreeMap<String, String>,
    bools: BTreeSet<String>,
}

impl Parsed {
    /// A string flag's value, its default, or `""` (Go: `str`).
    pub fn str(&self, name: &str) -> &str {
        self.values.get(name).map_or("", String::as_str)
    }

    /// Whether a bool flag was given (Go: `bools[name]`).
    pub fn flag(&self, name: &str) -> bool {
        self.bools.contains(name)
    }

    /// A flag's value as Go's `strconv.ParseFloat` reads it, ignoring the error as Go's
    /// `num` does: text that isn't a number gives 0, and a number too large gives an
    /// infinity with its sign.
    pub fn num(&self, name: &str) -> f64 {
        match parse_go_float(self.str(name)) {
            Ok(n) => n,
            Err(ParseFloatError::Syntax(_)) => 0.0,
            Err(ParseFloatError::Range(text)) if text.starts_with('-') => f64::NEG_INFINITY,
            Err(ParseFloatError::Range(_)) => f64::INFINITY,
        }
    }
}

/// A usage error, reported like argparse with exit code 2 (Go: `usageError`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UsageError(pub String);

impl fmt::Display for UsageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for UsageError {}

/// Parses one subcommand's arguments (Go: `parseArgs`). After `stop_after` positionals,
/// everything else is positional too; `None` disables that.
///
/// # Errors
///
/// [`UsageError`] with Go's text for an unknown flag, a bool flag given a value, a
/// missing value, or a value of the wrong kind or not among the choices.
pub fn parse_args(
    args: &[String],
    specs: &[FlagSpec],
    stop_after: Option<usize>,
) -> Result<Parsed, UsageError> {
    let mut p = Parsed::default();
    for s in specs {
        if s.kind != Kind::Bool {
            p.values.insert(s.name.to_owned(), s.default.to_owned());
        }
    }
    let by_name = |name: &str| specs.iter().find(|s| s.name == name);
    let by_short = |short: &str| {
        specs
            .iter()
            .find(|s| !s.short.is_empty() && s.short == short)
    };
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if stop_after.is_some_and(|n| p.positional.len() >= n) {
            p.positional.extend(args[i..].iter().cloned());
            break;
        }
        if a == "--" {
            p.positional.extend(args[i + 1..].iter().cloned());
            break;
        }
        let (spec, value) = if let Some(rest) = a.strip_prefix("--")
            && !rest.is_empty()
        {
            let (name, value) = match rest.split_once('=') {
                Some((name, value)) => (name, Some(value)),
                None => (rest, None),
            };
            (by_name(name), value)
        } else if a.len() == 2
            && let Some(short) = a.strip_prefix('-')
            && let Some(spec) = by_short(short)
        {
            // A one-letter alias such as -a; "-" alone stays positional (it means stdin).
            (Some(spec), None)
        } else {
            p.positional.push(a.clone());
            i += 1;
            continue;
        };
        let Some(spec) = spec else {
            return Err(UsageError(format!("unrecognized arguments: {a}")));
        };
        if spec.kind == Kind::Bool {
            if let Some(value) = value {
                return Err(UsageError(format!(
                    "argument --{}: ignored explicit argument '{value}'",
                    spec.name
                )));
            }
            p.bools.insert(spec.name.to_owned());
            i += 1;
            continue;
        }
        let value = match value {
            Some(value) => value.to_owned(),
            None => {
                let Some(next) = args.get(i + 1) else {
                    return Err(UsageError(format!(
                        "argument --{}: expected one argument",
                        spec.name
                    )));
                };
                i += 1;
                next.clone()
            }
        };
        check_value(spec, &value)?;
        p.values.insert(spec.name.to_owned(), value);
        i += 1;
    }
    Ok(p)
}

/// Checks a flag's value against its kind and choices (Go: `checkValue`).
fn check_value(spec: &FlagSpec, value: &str) -> Result<(), UsageError> {
    match spec.kind {
        Kind::Int if atoi(value).is_none() => {
            return Err(UsageError(format!(
                "argument --{}: invalid int value: '{value}'",
                spec.name
            )));
        }
        Kind::Float if parse_go_float(value).is_err() => {
            return Err(UsageError(format!(
                "argument --{}: invalid float value: '{value}'",
                spec.name
            )));
        }
        _ => {}
    }
    if spec.choices.is_empty() || spec.choices.contains(&value) {
        return Ok(());
    }
    Err(UsageError(format!(
        "argument --{}: invalid choice: '{value}' (choose from {})",
        spec.name,
        quoted_list(spec.choices)
    )))
}

/// Go's `strconv.Atoi` on a 64-bit system: an optional `+` or `-`, then one or more
/// ASCII digits, fitting an `i64`. No spaces, `_`, base prefixes or other digits.
pub fn atoi(text: &str) -> Option<i64> {
    // Rust's `i64::from_str` accepts exactly this, measured against Go 1.27.2 in the
    // tests.
    text.parse().ok()
}

/// Go's `int(f)` for a `float64` on this processor, which Go leaves to the hardware
/// when `f` doesn't fit: x86-64 (`CVTTSD2SQ`) gives `i64::MIN` for NaN and anything
/// outside the range, ARM64 (`FCVTZS`) saturates and gives 0 for NaN, as Rust's `as`
/// does. In range, both drop the fraction.
pub fn go_float_to_int(f: f64) -> i64 {
    /// 2^63, the first `f64` past `i64::MAX`.
    const LIMIT: f64 = 9_223_372_036_854_775_808.0;
    if cfg!(target_arch = "x86_64") && !(-LIMIT..LIMIT).contains(&f) {
        return i64::MIN;
    }
    // In range on x86-64, or ARM64's saturating conversion.
    f as i64
}

/// Formats a list like Python's repr without brackets: `'a', 'b'` (Go: `quotedList`).
pub fn quoted_list<S: AsRef<str>>(items: &[S]) -> String {
    items
        .iter()
        .map(|s| format!("'{}'", s.as_ref().replace('\'', "\\'")))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Formats a list like Python's repr: `['a', 'b']` (Go: `pyList`).
pub fn py_list<S: AsRef<str>>(items: &[S]) -> String {
    format!("[{}]", quoted_list(items))
}

#[cfg(test)]
#[path = "args_tests.rs"]
mod tests;
