//! Saving and restoring the OpenRouter conversation (Go: `SnapshotState`,
//! `RestoreState` and `repairHistory`).

use super::*;

impl Snapshotter for Player {
    /// Only conversation data: never the client, key, processes or pending approvals.
    fn snapshot_state(&self) -> Map {
        let state = {
            let st = lock(&self.state);
            let context = if st.context_length > 0 {
                Arg::Int(st.context_length)
            } else {
                Arg::Null
            };
            Args::from([
                ("history".to_owned(), history_arg(&st.history)),
                (
                    "totals".to_owned(),
                    Arg::Object(st.totals.fields("").into_iter().collect()),
                ),
                ("context_length".to_owned(), context),
                (
                    "prompt_measurement".to_owned(),
                    Arg::Object(Args::from([
                        ("tokens".to_owned(), Arg::Int(st.prompt_tokens)),
                        ("bytes".to_owned(), Arg::Int(st.prompt_bytes)),
                    ])),
                ),
            ])
        };
        state
            .iter()
            .map(|(k, v)| (k.clone(), arg_to_value(v)))
            .collect()
    }

    fn snapshot_revision(&self) -> i64 {
        lock(&self.state).revision
    }

    /// Loads a snapshot (saved by Python, Go or Rust). Tool calls that never got a
    /// result are answered as interrupted, so they are not run again.
    fn restore_state(&self, state: Map) -> Result<(), String> {
        if *lock(&self.running) {
            return Err("Cannot restore during a running turn".to_owned());
        }
        let invalid = || "Invalid saved OpenRouter state".to_owned();
        const KEYS: [&str; 4] = ["history", "totals", "context_length", "prompt_measurement"];
        if KEYS[..3].iter().any(|k| !state.contains_key(*k))
            || state.keys().any(|k| !KEYS.contains(&k.as_str()))
        {
            return Err(invalid());
        }
        // Go's deepCopy: numbers come back as their JSON text.
        let Arg::Object(saved) = value_to_arg(&Value::Object(state)) else {
            return Err(invalid());
        };
        let (tokens, bytes) = restore_measurement(saved.get("prompt_measurement"))?;
        let conversation = || "Invalid saved conversation".to_owned();
        let Some(Arg::Array(raw_history)) = saved.get("history") else {
            return Err(conversation());
        };
        let mut history = Vec::with_capacity(raw_history.len());
        for item in raw_history {
            match item {
                Arg::Object(m) if matches!(m.get("role"), Some(Arg::String(r)) if ["user", "assistant", "tool"].contains(&r.as_str())) =>
                {
                    history.push(m.clone());
                }
                _ => return Err(conversation()),
            }
        }
        let totals = restore_totals(saved.get("totals"))?;
        let mut context_length = 0;
        if let Some(raw) = saved.get("context_length").filter(|v| **v != Arg::Null) {
            context_length = restore_int(raw)
                .filter(|n| (1..=i64::from(i32::MAX)).contains(n))
                .ok_or_else(|| "Invalid saved context limit".to_owned())?;
        }
        let repaired = repair_history(history)?;
        let mut st = lock(&self.state);
        st.history = repaired;
        st.totals = totals;
        st.context_length = context_length;
        st.prompt_tokens = tokens;
        st.prompt_bytes = bytes;
        st.revision += 1;
        Ok(())
    }
}

fn restore_measurement(raw: Option<&Arg>) -> Result<(i64, i64), String> {
    let Some(raw) = raw else { return Ok((0, 0)) };
    let bad = || "Invalid saved prompt measurement".to_owned();
    let Arg::Object(m) = raw else {
        return Err(bad());
    };
    if m.len() != 2 {
        return Err(bad());
    }
    let get = |k: &str| m.get(k).and_then(restore_int).filter(|n| *n >= 0);
    match (get("tokens"), get("bytes")) {
        (Some(t), Some(b)) => Ok((t, b)),
        _ => Err(bad()),
    }
}

fn restore_totals(raw: Option<&Arg>) -> Result<Totals, String> {
    let bad = || "Invalid saved usage".to_owned();
    let Some(Arg::Object(m)) = raw else {
        return Err(bad());
    };
    if m.len() != 3 {
        return Err(bad());
    }
    let get = |k: &str| {
        m.get(k)
            .and_then(|v| number_value(v, false))
            .filter(|f| f.is_finite() && *f >= 0.0)
            .ok_or_else(bad)
    };
    Ok(Totals {
        input: get("input_tokens")?,
        output: get("output_tokens")?,
        cost: get("cost_usd")?,
    })
}

/// Go's `repairHistory`: every assistant tool call without a result gets an
/// "interrupted" result, placed right after the calls' tool results.
fn repair_history(history: Vec<Args>) -> Result<Vec<Args>, String> {
    let bad = || "Invalid saved tool call".to_owned();
    let mut repaired = Vec::with_capacity(history.len());
    let mut order: Vec<String> = Vec::new();
    let mut pending: HashMap<String, bool> = HashMap::new();
    let finish =
        |repaired: &mut Vec<Args>, order: &mut Vec<String>, pending: &mut HashMap<String, bool>| {
            for id in order.drain(..) {
                if pending.get(&id).copied().unwrap_or(false) {
                    repaired.push(tool_message(Arg::String(id), INTERRUPTED_RESULT));
                }
            }
            pending.clear();
        };
    for m in history {
        let role = str_field(&m, "role").to_owned();
        if role != "tool" {
            finish(&mut repaired, &mut order, &mut pending);
        }
        match role.as_str() {
            "assistant" => match m.get("tool_calls") {
                Some(Arg::Array(calls)) => {
                    for c in calls {
                        let Arg::Object(call) = c else {
                            return Err(bad());
                        };
                        let Some(Arg::String(id)) = call.get("id") else {
                            return Err(bad());
                        };
                        if !pending.get(id).copied().unwrap_or(false) {
                            order.push(id.clone());
                        }
                        pending.insert(id.clone(), true);
                    }
                }
                raw @ Some(_) if truthy(raw) => return Err(bad()),
                _ => {}
            },
            "tool" => {
                if let Some(Arg::String(id)) = m.get("tool_call_id") {
                    pending.remove(id);
                }
            }
            _ => {}
        }
        repaired.push(m);
    }
    finish(&mut repaired, &mut order, &mut pending);
    Ok(repaired)
}
