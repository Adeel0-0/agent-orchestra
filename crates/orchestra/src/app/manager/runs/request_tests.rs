//! Run requests, ported from Go's `internal/app/runs_test.go`. The messages are Go's.

use super::*;
use crate::gojson;

fn parse(json: &str) -> Result<RunRequest, ApiError> {
    RunRequest::parse(
        &gojson::decode(json.as_bytes())
            .unwrap()
            .into_object()
            .unwrap(),
    )
}

#[track_caller]
fn refused(json: &str) -> String {
    match parse(json) {
        Err(ApiError::Request(text)) => text,
        other => panic!("{json}: {other:?}"),
    }
}

/// Go: `TestParseRunRequestValidates`.
#[test]
fn parse_run_request_validates() {
    for bad in [
        r#"{"kind":"race","prompt":"x","entrants":[{"player":"codex"}]}"#,
        r#"{"kind":"race","prompt":"","entrants":[{"player":"codex"},{"player":"claude"}]}"#,
        r#"{"kind":"relay","prompt":"x","implementer":{"player":"codex"}}"#,
        r#"{"kind":"relay","prompt":"x","implementer":{"player":"codex"},"reviewer":{"player":"claude"},"max_rounds":9}"#,
        r#"{"kind":"relay","prompt":"x","implementer":{"player":"codex","fallback":[{"player":"claude","fallback":[]}]},"reviewer":{"player":"claude"}}"#,
        r#"{"kind":"dance","prompt":"x"}"#,
    ] {
        refused(bad);
    }
    let req = parse(
        r#"{"kind":"relay","prompt":"Add a test","implementer":{"player":"codex","fallback":[{"player":"openrouter","model":"m/x"}]},"reviewer":{"player":"claude"}}"#,
    )
    .unwrap();
    let spec = |player: &str, model: Option<&str>| PlayerSpec {
        player: player.to_owned(),
        model: model.map(str::to_owned),
        effort: None,
        fallback: Vec::new(),
    };
    assert_eq!(req.prompt, "Add a test");
    assert_eq!(
        req.plan,
        Plan::Relay {
            implementer: PlayerSpec {
                fallback: vec![spec("openrouter", Some("m/x"))],
                ..spec("codex", None)
            },
            reviewer: spec("claude", None),
            max_rounds: 3,
        }
    );
}

/// Every slot can have an effort, also a fallback. One that its agent doesn't know is refused
/// before the run starts.
#[test]
fn agents_have_an_effort() {
    let req = parse(
        r#"{"kind":"relay","prompt":"x","implementer":{"player":"codex","effort":"ultra","fallback":[{"player":"claude","model":"opus","effort":"max"}]},"reviewer":{"player":"antigravity","effort":null}}"#,
    )
    .unwrap();
    let Plan::Relay {
        implementer,
        reviewer,
        ..
    } = req.plan
    else {
        panic!("a relay");
    };
    assert_eq!(implementer.effort.as_deref(), Some("ultra"));
    assert_eq!(implementer.fallback[0].effort.as_deref(), Some("max"));
    assert_eq!(reviewer.effort, None);
    for (player, effort, want) in [
        (
            "claude",
            r#""ultra""#,
            "effort must be null or one that this agent knows",
        ),
        (
            "codex",
            "1",
            "effort must be null or one that this agent knows",
        ),
        (
            "openrouter",
            r#""low""#,
            "OpenRouter has no effort to choose",
        ),
    ] {
        let body = format!(
            r#"{{"kind":"race","prompt":"x","entrants":[{{"player":"codex"}},{{"player":"{player}","effort":{effort}}}]}}"#
        );
        let err = parse(&body).unwrap_err().to_string();
        assert!(err.starts_with(want), "{player} {effort}: {err}");
    }
}

/// Each of Go's messages, and what is checked first.
#[test]
fn each_mistake_has_gos_message() {
    let prompt = "prompt must contain 1 to 262144 UTF-8 bytes";
    let entrants = "A race needs 2 to 4 entrants";
    let object = "Each agent must be an object with a player";
    let keys = "Agent objects accept player, model, effort and fallback";
    let player = "Each agent needs a player";
    let model = "model must be a non-empty string or null";
    let fallback = "fallback must be a list of up to 3 agents (no nested fallbacks)";
    let rounds = "max_rounds must be a whole number from 1 to 5";
    for (json, want) in [
        (r#"{"kind":"dance"}"#, prompt),
        (r#"{"kind":"race","prompt":1}"#, prompt),
        (r#"{"kind":"race","prompt":" \n\t"}"#, prompt),
        (r#"{"prompt":"x"}"#, "kind must be race or relay"),
        (r#"{"prompt":"x","kind":1}"#, "kind must be race or relay"),
        (r#"{"prompt":"x","kind":"race"}"#, entrants),
        (r#"{"prompt":"x","kind":"race","entrants":{}}"#, entrants),
        (
            r#"{"prompt":"x","kind":"race","entrants":[1,2,3,4,5]}"#,
            entrants,
        ),
        (r#"{"prompt":"x","kind":"race","entrants":[1,2]}"#, object),
        (
            r#"{"prompt":"x","kind":"race","entrants":[{"player":"a"},null]}"#,
            object,
        ),
        (r#"{"prompt":"x","kind":"relay"}"#, object),
        (
            r#"{"prompt":"x","kind":"relay","implementer":{"player":"a"}}"#,
            object,
        ),
        (
            r#"{"prompt":"x","kind":"relay","implementer":{"player":"","x":1}}"#,
            keys,
        ),
        (r#"{"prompt":"x","kind":"relay","implementer":{}}"#, player),
        (
            r#"{"prompt":"x","kind":"relay","implementer":{"player":""}}"#,
            player,
        ),
        (
            r#"{"prompt":"x","kind":"relay","implementer":{"player":7}}"#,
            player,
        ),
        (
            r#"{"prompt":"x","kind":"relay","implementer":{"player":"a","model":""}}"#,
            model,
        ),
        (
            r#"{"prompt":"x","kind":"relay","implementer":{"player":"a","model":1}}"#,
            model,
        ),
        (
            r#"{"prompt":"x","kind":"relay","implementer":{"player":"a","fallback":{}}}"#,
            fallback,
        ),
        (
            r#"{"prompt":"x","kind":"relay","implementer":{"player":"a","fallback":[1,2,3,4]}}"#,
            fallback,
        ),
        (
            r#"{"prompt":"x","kind":"relay","implementer":{"player":"a","fallback":[{"player":"b","fallback":[]}]}}"#,
            fallback,
        ),
    ] {
        assert_eq!(refused(json), want, "{json}");
    }
    let relay = |n: &str| {
        format!(
            r#"{{"prompt":"x","kind":"relay","implementer":{{"player":"a"}},"reviewer":{{"player":"b"}},"max_rounds":{n}}}"#
        )
    };
    for n in ["0", "-1", "1.5", "6", "1e300", r#""3""#, "true"] {
        assert_eq!(refused(&relay(n)), rounds, "{n}");
    }
    for (n, want) in [("1", 1), ("5", 5), ("2.0", 2), ("null", 3)] {
        let Plan::Relay { max_rounds, .. } = parse(&relay(n)).unwrap().plan else {
            panic!("not a relay");
        };
        assert_eq!(max_rounds, want, "{n}");
    }
}

/// Go counts the prompt and the model in bytes.
#[test]
fn limits_are_in_bytes() {
    let race = |prompt: &str, model: &str| {
        parse(&format!(
            r#"{{"kind":"race","prompt":"{prompt}","entrants":[{{"player":"a","model":"{model}","fallback":null}},{{"player":"b","model":null}}]}}"#
        ))
    };
    assert!(race(&"é".repeat(131_072), &"é".repeat(128)).is_ok());
    assert!(race(&"é".repeat(131_073), "m").is_err());
    assert!(race("x", &"é".repeat(129)).is_err());
}
