//! The JSON body that starts a run (Go: `ParseRunRequest` in `internal/app/runs.go`).

use super::super::{ApiError, MAX_PROMPT_BYTES};
use crate::gojson::Value;
use crate::players::Map;
use crate::store::{DEFAULT_PLAYERS, check_effort, py_strip, valid_model};

const MAX_ENTRANTS: usize = 4;
const MAX_ROUNDS: i64 = 5;
const DEFAULT_ROUNDS: i64 = 3;
const MAX_FALLBACKS: usize = 3;
const MAX_MODEL_BYTES: usize = 256;

/// One agent slot: a player, an optional model and effort, and the slots to fall back to, in
/// order, when a turn ends because of a quota or rate limit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PlayerSpec {
    pub(crate) player: String,
    pub(crate) model: Option<String>,
    pub(crate) effort: Option<String>,
    pub(crate) fallback: Vec<PlayerSpec>,
}

/// What a run does with its prompt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Plan {
    /// Every entrant works on the prompt in its own worktree.
    Race { entrants: Vec<PlayerSpec> },
    /// The implementer works, the reviewer checks, for up to `max_rounds` rounds.
    Relay {
        implementer: PlayerSpec,
        reviewer: PlayerSpec,
        max_rounds: i64,
    },
}

impl Plan {
    /// The kind as stored and shown.
    pub(super) fn kind(&self) -> &'static str {
        match self {
            Self::Race { .. } => "race",
            Self::Relay { .. } => "relay",
        }
    }
}

/// A checked request to start a race or a relay.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RunRequest {
    pub(crate) prompt: String,
    pub(crate) plan: Plan,
}

fn refuse<T>(message: &str) -> Result<T, ApiError> {
    Err(ApiError::Request(message.to_owned()))
}

impl RunRequest {
    /// Checks the body of `POST /api/projects/<pid>/runs`.
    ///
    /// # Errors
    ///
    /// [`ApiError::Request`] with Go's message for the first mistake.
    pub(crate) fn parse(data: &Map) -> Result<Self, ApiError> {
        let null = Value::Null;
        let get = |key: &str| data.get(key).unwrap_or(&null);
        let prompt = match get("prompt") {
            Value::String(p) if !py_strip(p).is_empty() && p.len() <= MAX_PROMPT_BYTES => p.clone(),
            _ => return refuse("prompt must contain 1 to 262144 UTF-8 bytes"),
        };
        let kind = match get("kind") {
            Value::String(kind) => kind.as_str(),
            _ => "",
        };
        let plan = match kind {
            "race" => {
                let Value::Array(list) = get("entrants") else {
                    return refuse("A race needs 2 to 4 entrants");
                };
                if !(2..=MAX_ENTRANTS).contains(&list.len()) {
                    return refuse("A race needs 2 to 4 entrants");
                }
                let entrants = list.iter().map(|item| parse_spec(item, false));
                Plan::Race {
                    entrants: entrants.collect::<Result<_, _>>()?,
                }
            }
            "relay" => Plan::Relay {
                implementer: parse_spec(get("implementer"), false)?,
                reviewer: parse_spec(get("reviewer"), false)?,
                max_rounds: parse_rounds(get("max_rounds"))?,
            },
            _ => return refuse("kind must be race or relay"),
        };
        Ok(Self { prompt, plan })
    }
}

fn parse_rounds(value: &Value) -> Result<i64, ApiError> {
    if *value == Value::Null {
        return Ok(DEFAULT_ROUNDS);
    }
    (1..=MAX_ROUNDS)
        .find(|&n| *value == Value::Number(n as f64))
        .map_or_else(
            || refuse("max_rounds must be a whole number from 1 to 5"),
            Ok,
        )
}

/// One agent; `nested` is true for a fallback, which can't have its own.
fn parse_spec(value: &Value, nested: bool) -> Result<PlayerSpec, ApiError> {
    let Value::Object(obj) = value else {
        return refuse("Each agent must be an object with a player");
    };
    if obj
        .keys()
        .any(|k| !["player", "model", "effort", "fallback"].contains(&k.as_str()))
    {
        return refuse("Agent objects accept player, model, effort and fallback");
    }
    let player = match obj.get("player") {
        Some(Value::String(player)) if !player.is_empty() => player.clone(),
        _ => return refuse("Each agent needs a player"),
    };
    let model = match obj.get("model") {
        None | Some(Value::Null) => None,
        Some(Value::String(m)) if valid_model(m) && m.len() <= MAX_MODEL_BYTES => Some(m.clone()),
        Some(_) => return refuse("model must be a non-empty string or null"),
    };
    // Checked here too: a fallback's session is only made in the middle of the run. An
    // unknown player is refused later, by name.
    let effort = match obj.get("effort") {
        None | Some(Value::Null) => None,
        Some(Value::String(effort)) if !DEFAULT_PLAYERS.contains(&player.as_str()) => {
            Some(effort.clone())
        }
        Some(effort) => check_effort(&player, effort)?.map(str::to_owned),
    };
    let fallback = match obj.get("fallback") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(list)) if list.len() <= MAX_FALLBACKS && !nested => list
            .iter()
            .map(|item| parse_spec(item, true))
            .collect::<Result<_, _>>()?,
        Some(_) => {
            return refuse("fallback must be a list of up to 3 agents (no nested fallbacks)");
        }
    };
    Ok(PlayerSpec {
        player,
        model,
        effort,
        fallback,
    })
}

#[cfg(test)]
#[path = "request_tests.rs"]
mod tests;
