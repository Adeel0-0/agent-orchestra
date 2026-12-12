//! Small helpers of the OpenRouter player: message builders, argument decoding,
//! Go's number rules, and conversions between request and stored values.

use super::*;

/// The tool schemas as request values (Go: `tools.Schemas()`).
pub(super) static SCHEMAS: LazyLock<Arg> =
    LazyLock::new(|| Arg::Array(tools::schemas().iter().map(value_to_arg).collect()));

pub(super) fn message(role: &str, content: Arg) -> Args {
    Args::from([
        ("role".to_owned(), Arg::String(role.to_owned())),
        ("content".to_owned(), content),
    ])
}

pub(super) fn tool_message(id: Arg, content: &str) -> Args {
    Args::from([
        ("role".to_owned(), Arg::String("tool".to_owned())),
        ("tool_call_id".to_owned(), id),
        ("content".to_owned(), Arg::String(content.to_owned())),
    ])
}

pub(super) fn notice(message: &str) -> Event {
    Event::new(players::NOTICE, data([("message", text(message))]))
}

pub(super) fn turn_completed(reason: &str) -> Event {
    Event::new(
        players::TURN_COMPLETED,
        data([("stop_reason", text(reason))]),
    )
}

pub(super) fn output_only(output: String) -> ToolResult {
    ToolResult {
        output,
        ..ToolResult::default()
    }
}

pub(super) fn str_field<'a>(m: &'a Args, key: &str) -> &'a str {
    match m.get(key) {
        Some(Arg::String(s)) => s,
        _ => "",
    }
}

pub(super) fn history_list(msgs: &[Args]) -> Vec<Arg> {
    msgs.iter().cloned().map(Arg::Object).collect()
}

/// Go's `historyAny`.
pub(super) fn history_arg(msgs: &[Args]) -> Arg {
    Arg::Array(history_list(msgs))
}

/// Go's `decodeArguments`: numbers keep their text so integers and floats are told
/// apart like Python's `json.loads`. As Go's `Decoder.More`, a `]` or `}` after the
/// value is not "extra data".
pub(super) fn decode_arguments(arguments: &str) -> Result<Args, String> {
    let (value, used) = tools::decode_first(arguments.as_bytes())
        .map_err(|err| format!("Invalid tool arguments: {err}"))?;
    let rest = arguments[used..].trim_start_matches([' ', '\t', '\n', '\r']);
    if !rest.is_empty() && !rest.starts_with([']', '}']) {
        return Err("Invalid tool arguments: extra data".to_owned());
    }
    match value {
        Arg::Object(m) => Ok(m),
        _ => Err("Tool arguments must be an object".to_owned()),
    }
}

/// Go's `requestID`: a random version 4 UUID as 32 hex digits.
pub(super) fn request_id() -> String {
    let mut b = [0u8; 16];
    let _ = getrandom::fill(&mut b);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Go's `osName`: `runtime.GOOS` capitalized.
pub(super) fn os_name() -> String {
    match std::env::consts::OS {
        "windows" => "Windows".to_owned(),
        "linux" => "Linux".to_owned(),
        "macos" => "Darwin".to_owned(),
        "freebsd" => "FreeBSD".to_owned(),
        os => {
            let mut chars = os.chars();
            chars
                .next()
                .map(|c| c.to_uppercase().chain(chars).collect())
                .unwrap_or_default()
        }
    }
}

// ------------------------------------------------------------------ numbers

/// Go's `strictInt`: Python's `type(v) is int` for decoded JSON.
pub(super) fn strict_int(v: &Arg) -> Option<i64> {
    match v {
        Arg::Number(s) if !s.contains(['.', 'e', 'E']) => s.parse().ok(),
        Arg::Int(i) => Some(*i),
        _ => None,
    }
}

/// Go's `restoreInt`: also an integral float below 2^53, as a snapshot decoded
/// without `json.Number` has.
#[allow(clippy::cast_possible_truncation)] // integral and below 2^53
pub(super) fn restore_int(v: &Arg) -> Option<i64> {
    strict_int(v).or(match v {
        Arg::Float(f) if *f == f.trunc() && f.abs() < 9_007_199_254_740_992.0 => Some(*f as i64),
        _ => None,
    })
}

/// Go's `numberValue`: any JSON number; with `allow_bool`, true counts as 1 like
/// Python.
#[allow(clippy::cast_precision_loss)] // Go's float64(n)
pub(super) fn number_value(v: &Arg, allow_bool: bool) -> Option<f64> {
    match v {
        Arg::Number(s) => go_parse_float(s),
        Arg::Float(f) => Some(*f),
        Arg::Int(i) => Some(*i as f64),
        Arg::Bool(b) if allow_bool => Some(if *b { 1.0 } else { 0.0 }),
        _ => None,
    }
}

/// Go's `pyInt`: Python's `int()` of a catalog value. Numbers are clamped to the
/// 32-bit range.
#[allow(clippy::cast_possible_truncation)] // clamped first
pub(super) fn py_int(v: &Arg) -> Result<i64, String> {
    let bad = || "Invalid context_length in the model catalog.".to_owned();
    let clamp = |f: f64| f.trunc().clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i64;
    match v {
        Arg::Number(_) => {
            if let Some(i) = strict_int(v) {
                return Ok(i.clamp(i64::from(i32::MIN), i64::from(i32::MAX)));
            }
            match number_value(v, false) {
                Some(f) if f.is_finite() => Ok(clamp(f)),
                _ => Err(bad()),
            }
        }
        Arg::Float(f) => Ok(clamp(*f)),
        Arg::Int(i) => Ok(*i),
        Arg::Bool(b) => Ok(i64::from(*b)),
        // Go's strconv.Atoi(strings.TrimSpace(s)).
        Arg::String(s) => s.trim().parse().map_err(|_| bad()),
        _ => Err(bad()),
    }
}

/// Python's `//` for integers.
pub(super) fn floor_div(a: i64, b: i64) -> i64 {
    let q = a / b;
    if a % b != 0 && ((a < 0) != (b < 0)) {
        q - 1
    } else {
        q
    }
}

/// Python's `a or b` for integers.
pub(super) fn or_int(a: i64, b: i64) -> i64 {
    if a == 0 { b } else { a }
}

/// A request or snapshot value as an event or store value: numbers become `f64`.
pub(super) fn arg_to_value(v: &Arg) -> Value {
    match v {
        Arg::Null => Value::Null,
        Arg::Bool(b) => Value::Bool(*b),
        // A number past f64's range: Go keeps its text; here it is clamped to the
        // largest finite value so events and snapshots stay encodable (PORTING.md).
        Arg::Number(s) => Value::Number(
            go_parse_float(s)
                .or_else(|| s.parse::<f64>().ok())
                .map_or(0.0, |f| f.clamp(-f64::MAX, f64::MAX)),
        ),
        #[allow(clippy::cast_precision_loss)] // Go's float64(n)
        Arg::Int(i) => Value::Number(*i as f64),
        Arg::Float(f) => Value::Number(*f),
        Arg::String(s) => Value::String(s.clone()),
        Arg::Array(items) => Value::Array(items.iter().map(arg_to_value).collect()),
        Arg::Object(m) => Value::Object(
            m.iter()
                .map(|(k, v)| (k.clone(), arg_to_value(v)))
                .collect(),
        ),
    }
}

/// A stored value as Go's `deepCopy` gives it: numbers as Go's encoder writes them,
/// kept as JSON text.
pub(super) fn value_to_arg(v: &Value) -> Arg {
    match v {
        Value::Null => Arg::Null,
        Value::Bool(b) => Arg::Bool(*b),
        Value::Number(f) => {
            let mut out = String::new();
            match gojson::encode_number(*f, &mut out) {
                Ok(()) => Arg::Number(out),
                Err(_) => Arg::Float(*f),
            }
        }
        Value::String(s) => Arg::String(s.clone()),
        Value::Array(items) => Arg::Array(items.iter().map(value_to_arg).collect()),
        Value::Object(m) => Arg::Object(
            m.iter()
                .map(|(k, v)| (k.clone(), value_to_arg(v)))
                .collect(),
        ),
    }
}
