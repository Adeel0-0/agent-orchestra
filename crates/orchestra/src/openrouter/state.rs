//! Saving and restoring the OpenRouter conversation (Go: `SnapshotState`,
//! `RestoreState` and `repairHistory` in `internal/openrouter/player.go`).

use std::collections::HashMap;

use super::completion::Totals;
use super::json::{
    Object, as_object, from_value, number_value, obj, restore_int, s, str_of, to_value, truthy,
};
use super::player::OpenRouterPlayer;
use crate::gojson::Value;
use crate::players::{Map, Snapshotter};
use crate::tools::Arg;

pub(super) const INTERRUPTED_RESULT: &str =
    "Tool interrupted by server restart. It may have run; inspect current files before retrying.";

impl Snapshotter for OpenRouterPlayer {
    /// Only conversation data: never the client, key, processes or approvals.
    fn snapshot_state(&self) -> Map {
        let state = self.lock();
        let context = if state.context_length > 0 {
            Value::Number(state.context_length as f64)
        } else {
            Value::Null
        };
        Map::from([
            (
                "history".to_owned(),
                Value::Array(state.history.iter().map(to_value).collect()),
            ),
            ("totals".to_owned(), Value::Object(state.totals.fields(""))),
            ("context_length".to_owned(), context),
            (
                "prompt_measurement".to_owned(),
                Value::Object(Map::from([
                    (
                        "tokens".to_owned(),
                        Value::Number(state.prompt_tokens as f64),
                    ),
                    ("bytes".to_owned(), Value::Number(state.prompt_bytes as f64)),
                ])),
            ),
        ])
    }

    fn snapshot_revision(&self) -> i64 {
        self.lock().revision
    }

    /// Loads a snapshot. Tool calls that never got a result are answered as
    /// interrupted, so they are not run again.
    fn restore_state(&self, state: Map) -> Result<(), String> {
        if *self.running() {
            return Err("Cannot restore during a running turn".to_owned());
        }
        let restored = parse_state(&state)?;
        let mut current = self.lock();
        current.history = restored.history;
        current.totals = restored.totals;
        current.context_length = restored.context_length;
        current.prompt_tokens = restored.prompt_tokens;
        current.prompt_bytes = restored.prompt_bytes;
        current.revision += 1;
        Ok(())
    }
}

struct Restored {
    history: Vec<Arg>,
    totals: Totals,
    context_length: i64,
    prompt_tokens: i64,
    prompt_bytes: i64,
}

/// Go's checks in `RestoreState`, in Go's order.
fn parse_state(state: &Map) -> Result<Restored, String> {
    let invalid = || "Invalid saved OpenRouter state".to_owned();
    for key in ["history", "totals", "context_length"] {
        if !state.contains_key(key) {
            return Err(invalid());
        }
    }
    if state.keys().any(|k| {
        !matches!(
            k.as_str(),
            "history" | "totals" | "context_length" | "prompt_measurement"
        )
    }) {
        return Err(invalid());
    }
    let saved: Object = state
        .iter()
        .map(|(k, v)| (k.clone(), from_value(v)))
        .collect();

    let (mut prompt_tokens, mut prompt_bytes) = (0, 0);
    if let Some(raw) = saved.get("prompt_measurement") {
        let bad = || "Invalid saved prompt measurement".to_owned();
        let m = as_object(Some(raw))
            .filter(|m| m.len() == 2)
            .ok_or_else(bad)?;
        let tokens = restore_int(m.get("tokens"))
            .filter(|t| *t >= 0)
            .ok_or_else(bad)?;
        let bytes = restore_int(m.get("bytes"))
            .filter(|b| *b >= 0)
            .ok_or_else(bad)?;
        (prompt_tokens, prompt_bytes) = (tokens, bytes);
    }
    let Some(Arg::Array(raw_history)) = saved.get("history") else {
        return Err("Invalid saved conversation".to_owned());
    };
    for item in raw_history {
        let role = as_object(Some(item)).map(|m| str_of(m, "role"));
        if !matches!(role, Some("user" | "assistant" | "tool")) {
            return Err("Invalid saved conversation".to_owned());
        }
    }
    let bad_usage = || "Invalid saved usage".to_owned();
    let raw_totals = as_object(saved.get("totals"))
        .filter(|m| m.len() == 3)
        .ok_or_else(bad_usage)?;
    let read = |key: &str| {
        number_value(raw_totals.get(key), false)
            .filter(|f| f.is_finite() && *f >= 0.0)
            .ok_or_else(bad_usage)
    };
    let totals = Totals {
        input: read("input_tokens")?,
        output: read("output_tokens")?,
        cost: read("cost_usd")?,
    };
    let mut context_length = 0;
    match saved.get("context_length") {
        None | Some(Arg::Null) => {}
        raw => {
            context_length = restore_int(raw)
                .filter(|n| (1..=i64::from(i32::MAX)).contains(n))
                .ok_or_else(|| "Invalid saved context limit".to_owned())?;
        }
    }
    Ok(Restored {
        history: repair_history(raw_history)?,
        totals,
        context_length,
        prompt_tokens,
        prompt_bytes,
    })
}

/// Go's `repairHistory`: each tool call left without a result gets
/// [`INTERRUPTED_RESULT`] right after its assistant message's results.
fn repair_history(history: &[Arg]) -> Result<Vec<Arg>, String> {
    let mut repaired = Vec::with_capacity(history.len());
    let mut order: Vec<String> = Vec::new();
    let mut pending: HashMap<String, bool> = HashMap::new();
    let finish =
        |repaired: &mut Vec<Arg>, order: &mut Vec<String>, pending: &mut HashMap<String, bool>| {
            for id in order.drain(..) {
                if pending.get(&id).copied().unwrap_or(false) {
                    repaired.push(obj([
                        ("role", s("tool")),
                        ("tool_call_id", s(&id)),
                        ("content", s(INTERRUPTED_RESULT)),
                    ]));
                }
            }
            pending.clear();
        };
    for message in history {
        let Some(m) = as_object(Some(message)) else {
            continue;
        };
        let role = str_of(m, "role");
        if role != "tool" {
            finish(&mut repaired, &mut order, &mut pending);
        }
        repaired.push(message.clone());
        match role {
            "assistant" => {
                let calls: &[Arg] = match m.get("tool_calls") {
                    Some(Arg::Array(calls)) => calls,
                    Some(raw) if truthy(Some(raw)) => {
                        return Err("Invalid saved tool call".to_owned());
                    }
                    _ => &[],
                };
                for c in calls {
                    let Some(Arg::String(id)) = as_object(Some(c)).and_then(|c| c.get("id")) else {
                        return Err("Invalid saved tool call".to_owned());
                    };
                    if !pending.get(id).copied().unwrap_or(false) {
                        order.push(id.clone());
                    }
                    pending.insert(id.clone(), true);
                }
            }
            "tool" => {
                if let Some(Arg::String(id)) = m.get("tool_call_id") {
                    pending.remove(id);
                }
            }
            _ => {}
        }
    }
    finish(&mut repaired, &mut order, &mut pending);
    Ok(repaired)
}
