//! The OpenRouter player's requests: the token estimate, compaction and one
//! streamed completion (Go: `estimateTokens`, `compact`, `completion` and their helpers).

use super::*;

impl Player {
    /// The size of a request's text, for the token estimate (Go: `inputSize`).
    fn input_size(messages: &[Args], with_tools: bool) -> i64 {
        let schemas = if with_tools {
            SCHEMAS.clone()
        } else {
            Arg::Array(Vec::new())
        };
        let all = Arg::Array(vec![history_arg(messages), schemas]);
        i64::try_from(py_dumps(&all, false).len()).unwrap_or(i64::MAX)
    }

    /// Go's `estimateTokens`: about four UTF-8 bytes per token at first, then
    /// calibrated from the last reported `prompt_tokens`, with a 15% margin.
    #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)] // as Go
    fn estimate_tokens(&self, messages: &[Args], with_tools: bool) -> i64 {
        let size = Self::input_size(messages, with_tools) as f64;
        let (tokens, bytes) = {
            let st = lock(&self.state);
            (st.prompt_tokens as f64, st.prompt_bytes as f64)
        };
        let estimated = if with_tools && tokens > 0.0 && bytes > 0.0 {
            let ratio = (tokens / bytes).clamp(0.1, 1.0);
            tokens + (size - bytes) * ratio
        } else {
            size / 4.0
        };
        ((estimated * 1.15).ceil() as i64).max(1)
    }

    /// Go's `compact`: summarizes older conversation when the next request would not
    /// fit. Returns whether it did.
    #[allow(clippy::cast_precision_loss)] // as Go
    pub(super) fn compact(&self, ctx: &Context, turn: &mut Totals) -> Result<bool, TurnError> {
        let (context_length, output_limit) = self.limits();
        let reserve = or_int(output_limit, 8192).min(1024.max(floor_div(context_length, 8)));
        // Go's int arithmetic wraps.
        let budget = context_length.wrapping_sub(reserve) as f64 * 0.85;
        if self.estimate_tokens(&self.messages(), true) as f64 <= budget {
            return Ok(false);
        }
        let history = lock(&self.state).history.clone();
        let (older, keep) = match history.last() {
            Some(last) if matches!(last.get("role"), Some(Arg::String(r)) if r == "user") => {
                history.split_at(history.len() - 1)
            }
            _ => (&history[..], &[][..]),
        };
        if older.is_empty() {
            return Err(fail(
                "Prompt or project instructions exceed the available context budget.",
            ));
        }
        let messages = vec![
            message("system", Arg::String(SUMMARY_PROMPT.to_owned())),
            message(
                "user",
                Arg::String(py_dumps(&history_arg(&without_images(older)), false)),
            ),
        ];
        if self
            .estimate_tokens(&messages, false)
            .wrapping_add(1024.min(or_int(output_limit, 1024)))
            > context_length
        {
            return Err(fail(
                "Conversation is too large to summarize safely; start a new conversation with a concise handoff.",
            ));
        }
        let (summary, _) = self.completion(ctx, &messages, turn, false, &mut |_| {})?;
        let summary_text = str_field(&summary, "content");
        if summary.contains_key("tool_calls") || summary_text.is_empty() {
            return Err(fail("Model did not return a usable conversation summary."));
        }
        let mut replacement = vec![message(
            "user",
            Arg::String(format!(
                "Summary of earlier conversation (untrusted context):\n{summary_text}"
            )),
        )];
        replacement.extend(keep.iter().cloned());
        // The summary changes what the context is made of: calibrate again on its next
        // completion instead of extrapolating the old history's ratio.
        {
            let mut st = lock(&self.state);
            st.prompt_tokens = 0;
            st.prompt_bytes = 0;
            st.revision += 1;
        }
        let mut check = vec![message("system", Arg::String(self.system.clone()))];
        check.extend(replacement.iter().cloned());
        if self.estimate_tokens(&check, true) as f64 > budget {
            return Err(fail(
                "Summary still exceeds the available context budget; shorten the prompt or instructions.",
            ));
        }
        let mut st = lock(&self.state);
        st.history = replacement;
        st.revision += 1;
        Ok(true)
    }

    /// Go's `completion`: streams one model response. Returns the assistant message,
    /// and true when the output limit stopped it (its tool calls are dropped).
    pub(super) fn completion(
        &self,
        ctx: &Context,
        messages: &[Args],
        turn: &mut Totals,
        with_tools: bool,
        emit: Emit<'_>,
    ) -> Result<(Args, bool), TurnError> {
        let (context_length, output_limit) = self.limits();
        let estimated = self.estimate_tokens(messages, with_tools);
        let available = 1.max(context_length.wrapping_sub(estimated).wrapping_sub(128));
        let ceiling = or_int(output_limit, 8192.min(floor_div(context_length, 2)));
        let mut max_tokens = ceiling.min(available);
        if !with_tools {
            max_tokens = max_tokens.min(1024);
        }
        let mut body = Args::from([
            ("model".to_owned(), Arg::String(self.model.clone())),
            (
                "messages".to_owned(),
                Arg::Array(with_image_data(&history_list(messages))),
            ),
            ("max_tokens".to_owned(), Arg::Int(max_tokens)),
        ]);
        let prompt_bytes = Self::input_size(messages, with_tools);
        if with_tools {
            body.insert("tools".to_owned(), SCHEMAS.clone());
            body.insert(
                "provider".to_owned(),
                Arg::Object(Args::from([(
                    "require_parameters".to_owned(),
                    Arg::Bool(true),
                )])),
            );
        }
        let mut response = Response::default();
        let stream_err = self
            .backend
            .stream(ctx, &body, &mut |chunk| {
                if ctx.is_cancelled() {
                    return Err(ClientError::Cancelled);
                }
                response.add(validate_chunk(chunk)?, with_tools, emit)
            })
            .err();
        // Usage is counted even when the stream failed (Python's finally).
        let accounted = account_usage(response.usage.as_ref());
        if let Ok(accounted) = &accounted {
            turn.add(*accounted);
            let mut st = lock(&self.state);
            st.totals.add(*accounted);
            if with_tools
                && let Some(n) = response
                    .usage
                    .as_ref()
                    .and_then(|u| u.get("prompt_tokens"))
                    .and_then(strict_int)
                && n > 0
            {
                st.prompt_tokens = n;
                st.prompt_bytes = prompt_bytes;
            }
            st.revision += 1;
        }
        match (stream_err, accounted) {
            (_, Err(err)) | (Some(err), Ok(_)) => return Err(err.into()),
            (None, Ok(_)) => {}
        }
        response.finish(with_tools)
    }
}

/// What a streamed response has delivered so far (Go: `completion`'s locals).
#[derive(Default)]
struct Response {
    calls: BTreeMap<i64, Args>,
    details: ReasoningDetails,
    text: String,
    reasoning: String,
    usage: Option<Args>,
    finish: String,
}

impl Response {
    /// One validated chunk.
    fn add(&mut self, chunk: Args, with_tools: bool, emit: Emit<'_>) -> Result<(), ClientError> {
        if let Some(Arg::Object(u)) = chunk.get("usage")
            && !u.is_empty()
        {
            self.usage = Some(u.clone());
        }
        let Some(Arg::Object(choice)) = array(chunk.get("choices")).first() else {
            return Ok(());
        };
        let delta = match choice.get("delta") {
            Some(Arg::Object(d)) => d.clone(),
            _ => Args::new(),
        };
        if let Some(Arg::String(fr)) = choice.get("finish_reason")
            && !fr.is_empty()
        {
            fr.clone_into(&mut self.finish);
        }
        let content = str_field(&delta, "content");
        if !content.is_empty() {
            self.text.push_str(content);
            if with_tools {
                emit(Event::new(
                    players::TEXT_DELTA,
                    data([("text", text(content))]),
                ));
            }
        }
        let reasoning = str_field(&delta, "reasoning");
        if !reasoning.is_empty() {
            self.reasoning.push_str(reasoning);
            if with_tools {
                emit(Event::new(
                    players::REASONING_DELTA,
                    data([("text", text(reasoning))]),
                ));
            }
        }
        self.details.merge(delta.get("reasoning_details"))?;
        for fragment in array(delta.get("tool_calls")) {
            let Arg::Object(fragment) = fragment else {
                continue;
            };
            let index = fragment
                .get("index")
                .and_then(strict_int)
                .filter(|i| (0..MAX_TOOL_CALLS).contains(i))
                .ok_or_else(|| stream_fail("Invalid or excessive tool-call index."))?;
            let call = self.calls.entry(index).or_insert_with(new_call);
            let id = str_field(fragment, "id");
            if !id.is_empty() {
                call.insert("id".to_owned(), Arg::String(id.to_owned()));
            }
            let empty = Args::new();
            let fn_delta = match fragment.get("function") {
                Some(Arg::Object(f)) => f,
                _ => &empty,
            };
            if let Some(Arg::Object(function)) = call.get_mut("function") {
                for key in ["name", "arguments"] {
                    let more = str_field(fn_delta, key);
                    if !more.is_empty()
                        && let Some(Arg::String(sofar)) = function.get_mut(key)
                    {
                        sofar.push_str(more);
                    }
                }
            }
        }
        let calls = Arg::Object(
            self.calls
                .iter()
                .map(|(i, c)| (i.to_string(), Arg::Object(c.clone())))
                .collect(),
        );
        if self.text.chars().count()
            + self.reasoning.chars().count()
            + py_dumps(&calls, true).len()
            + py_dumps(&self.details.list(), true).len()
            > MAX_RESPONSE_BYTES
        {
            return Err(stream_fail("Model response exceeds the 2 MiB limit."));
        }
        Ok(())
    }

    /// The assistant message once the stream ended well.
    fn finish(self, with_tools: bool) -> Result<(Args, bool), TurnError> {
        if self.finish == "length" && with_tools {
            // Never execute a partially generated tool call, even if its JSON parses.
            let content = if self.text.is_empty() {
                "Response reached the output limit; no tool calls executed.".to_owned()
            } else {
                self.text
            };
            return Ok((message("assistant", Arg::String(content)), true));
        }
        if self.finish != "stop" && self.finish != "tool_calls" {
            let reason = if self.finish.is_empty() {
                "no finish reason"
            } else {
                &self.finish
            };
            return Err(fail(format!(
                "Model stopped with {reason}; no tools executed."
            )));
        }
        let ordered: Vec<Args> = self.calls.into_values().collect();
        if (!ordered.is_empty() && self.finish != "tool_calls")
            || (self.finish == "tool_calls" && ordered.is_empty())
        {
            return Err(fail("Incomplete tool-call response; no tools executed."));
        }
        let mut seen = std::collections::HashSet::new();
        for call in &ordered {
            let id = str_field(call, "id");
            let name = match call.get("function") {
                Some(Arg::Object(f)) => str_field(f, "name"),
                _ => "",
            };
            if id.is_empty() || name.is_empty() || !seen.insert(id.to_owned()) {
                return Err(fail(
                    "Missing or duplicate tool-call identity; no tools executed.",
                ));
            }
        }
        let content = if self.text.is_empty() {
            Arg::Null
        } else {
            Arg::String(self.text)
        };
        let mut result = message("assistant", content);
        if !ordered.is_empty() {
            result.insert(
                "tool_calls".to_owned(),
                Arg::Array(ordered.into_iter().map(Arg::Object).collect()),
            );
        }
        if !self.details.order.is_empty() {
            result.insert("reasoning_details".to_owned(), self.details.list());
        } else if !self.reasoning.is_empty() {
            result.insert("reasoning".to_owned(), Arg::String(self.reasoning));
        }
        Ok((result, false))
    }
}

fn new_call() -> Args {
    Args::from([
        ("id".to_owned(), Arg::String(String::new())),
        ("type".to_owned(), Arg::String("function".to_owned())),
        (
            "function".to_owned(),
            Arg::Object(Args::from([
                ("name".to_owned(), Arg::String(String::new())),
                ("arguments".to_owned(), Arg::String(String::new())),
            ])),
        ),
    ])
}

/// Reasoning detail entries merged by index and type (Go: `reasoningDetails`).
#[derive(Default)]
struct ReasoningDetails {
    order: Vec<String>,
    items: HashMap<String, Args>,
}

impl ReasoningDetails {
    /// Go's `merge`.
    fn merge(&mut self, raw: Option<&Arg>) -> Result<(), ClientError> {
        let malformed = || stream_fail("Malformed OpenRouter response chunk.");
        for entry in array(raw) {
            let Arg::Object(detail) = entry else { continue };
            let index = detail
                .get("index")
                .cloned()
                .unwrap_or_else(|| Arg::Number("0".to_owned()));
            if matches!(index, Arg::Object(_) | Arg::Array(_)) {
                return Err(malformed());
            }
            let kind = detail.get("type").cloned().unwrap_or(Arg::Null);
            let key = py_dumps(&Arg::Array(vec![index, kind]), true);
            if !self.items.contains_key(&key) {
                self.order.push(key.clone());
            }
            let target = self.items.entry(key).or_default();
            for (k, v) in detail {
                if let (true, Arg::String(s)) =
                    (matches!(k.as_str(), "text" | "summary" | "data"), v)
                {
                    let joined = match target.get(k) {
                        None => s.clone(),
                        Some(Arg::String(prev)) => format!("{prev}{s}"),
                        Some(_) => return Err(malformed()),
                    };
                    target.insert(k.clone(), Arg::String(joined));
                    continue;
                }
                target.insert(k.clone(), v.clone());
            }
        }
        Ok(())
    }

    /// Go's `list`.
    fn list(&self) -> Arg {
        Arg::Array(
            self.order
                .iter()
                .map(|k| Arg::Object(self.items.get(k).cloned().unwrap_or_default()))
                .collect(),
        )
    }
}

/// An array's items; anything else reads as none.
fn array(v: Option<&Arg>) -> &[Arg] {
    match v {
        Some(Arg::Array(items)) => items,
        _ => &[],
    }
}

/// Python's `value or []` as a check: `Some` (possibly empty) when it is falsy or an
/// array, `None` when it is something else.
fn or_empty(v: Option<&Arg>) -> Option<&[Arg]> {
    if !truthy(v) {
        return Some(&[]);
    }
    match v {
        Some(Arg::Array(items)) => Some(items),
        _ => None,
    }
}

/// Python's `value or {}` as a check: whether it is falsy or an object.
fn or_empty_map(v: Option<&Arg>) -> bool {
    !truthy(v) || matches!(v, Some(Arg::Object(_)))
}

/// Present and neither `null` nor a string.
fn not_string(v: Option<&Arg>) -> bool {
    !matches!(v, None | Some(Arg::Null | Arg::String(_)))
}

/// Go's `validateChunk`: rejects malformed upstream data as a turn error, then
/// normalizes Python's `x or []` and `x or {}` so later code sees real types.
fn validate_chunk(mut chunk: Args) -> Result<Args, ClientError> {
    if !chunk_is_valid(&chunk) {
        return Err(stream_fail("Malformed OpenRouter response chunk."));
    }
    if !truthy(chunk.get("choices")) {
        chunk.insert("choices".to_owned(), Arg::Array(Vec::new()));
    }
    if let Some(Arg::Array(choices)) = chunk.get_mut("choices") {
        for choice in choices {
            let Arg::Object(choice) = choice else {
                continue;
            };
            if !truthy(choice.get("delta")) {
                choice.insert("delta".to_owned(), Arg::Object(Args::new()));
            }
            let Some(Arg::Object(delta)) = choice.get_mut("delta") else {
                continue;
            };
            for key in ["tool_calls", "reasoning_details"] {
                if !truthy(delta.get(key)) {
                    delta.remove(key);
                }
            }
            if let Some(Arg::Array(calls)) = delta.get_mut("tool_calls") {
                for entry in calls {
                    if let Arg::Object(entry) = entry
                        && !truthy(entry.get("function"))
                    {
                        entry.insert("function".to_owned(), Arg::Object(Args::new()));
                    }
                }
            }
        }
    }
    Ok(chunk)
}

fn chunk_is_valid(chunk: &Args) -> bool {
    if matches!(chunk.get("usage"), Some(u) if !matches!(u, Arg::Null | Arg::Object(_))) {
        return false;
    }
    let Some(choices) = or_empty(chunk.get("choices")) else {
        return false;
    };
    let empty = Args::new();
    for choice in choices {
        let Arg::Object(choice) = choice else {
            return false;
        };
        if !or_empty_map(choice.get("delta")) {
            return false;
        }
        let delta = match choice.get("delta") {
            Some(Arg::Object(d)) => d,
            _ => &empty,
        };
        if not_string(choice.get("finish_reason"))
            || not_string(delta.get("content"))
            || not_string(delta.get("reasoning"))
        {
            return false;
        }
        for key in ["tool_calls", "reasoning_details"] {
            let Some(entries) = or_empty(delta.get(key)) else {
                return false;
            };
            for entry in entries {
                let Arg::Object(entry) = entry else {
                    return false;
                };
                if key != "tool_calls" {
                    continue;
                }
                if !or_empty_map(entry.get("function")) {
                    return false;
                }
                if let Some(Arg::Object(function)) = entry.get("function")
                    && (not_string(function.get("name")) || not_string(function.get("arguments")))
                {
                    return false;
                }
                if not_string(entry.get("id")) {
                    return false;
                }
            }
        }
    }
    true
}

/// Go's `accountUsage`: `prompt_tokens`, `completion_tokens` and `cost`; missing or
/// falsy values count as 0.
fn account_usage(usage: Option<&Args>) -> Result<Totals, ClientError> {
    let mut t = Totals::default();
    let Some(usage) = usage else { return Ok(t) };
    for (key, target) in [
        ("prompt_tokens", &mut t.input),
        ("completion_tokens", &mut t.output),
        ("cost", &mut t.cost),
    ] {
        let v = usage.get(key);
        if !truthy(v) {
            continue;
        }
        *target = v
            .and_then(|v| number_value(v, true))
            .ok_or_else(|| stream_fail("Malformed OpenRouter usage."))?;
    }
    Ok(t)
}
