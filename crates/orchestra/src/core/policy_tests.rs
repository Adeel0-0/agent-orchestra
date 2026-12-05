//! Each test names the Go test in `internal/policy/policy_test.go` it matches. The
//! tests marked "extra" cover behavior the Go tests don't check, with values measured by
//! running Go 1.27.2 on a copy of `ShouldShip`.

use super::*;
use crate::core::model::{HandoffPayload, Map};
use crate::gojson::Value;

const NOW: f64 = 1_000_000.0;

fn handoff(status: &str, agent: &str) -> HandoffPayload {
    HandoffPayload {
        task_id: "TASK-1".to_owned(),
        agent_id: agent.to_owned(),
        status: status.to_owned(),
        summary: String::new(),
        changed_files: None,
        test_results: Map::new(),
        timestamp: NOW,
    }
}

fn held_by(agent: &str, expires_in: f64) -> Map {
    Map::from([
        ("task_id".to_owned(), Value::String("TASK-1".to_owned())),
        ("agent_id".to_owned(), Value::String(agent.to_owned())),
        ("claimed_at".to_owned(), Value::Number(NOW - 60.0)),
        ("expires_at".to_owned(), Value::Number(NOW + expires_in)),
    ])
}

/// Go: `TestCompleteFromTheLockHolderShips`.
#[test]
fn complete_from_the_lock_holder_ships() {
    assert!(should_ship(
        &handoff("complete", "claude"),
        &held_by("claude", 600.0)
    ));
}

/// Go: `TestPausedNeverShips`.
#[test]
fn paused_never_ships() {
    assert!(!should_ship(
        &handoff("paused", "claude"),
        &held_by("claude", 600.0)
    ));
}

/// Go: `TestFailedNeverShips`.
#[test]
fn failed_never_ships() {
    assert!(!should_ship(
        &handoff("failed", "claude"),
        &held_by("claude", 600.0)
    ));
}

/// Go: `TestUnknownStatusNeverShips`.
#[test]
fn unknown_status_never_ships() {
    assert!(!should_ship(
        &handoff("unknown", "claude"),
        &held_by("claude", 600.0)
    ));
}

/// Go: `TestCompleteWithoutAHeldLockDoesNotShip`. Go passes `nil`; a lock that doesn't
/// exist is an empty map here.
#[test]
fn complete_without_a_held_lock_does_not_ship() {
    assert!(!should_ship(&handoff("complete", "claude"), &Map::new()));
}

/// Go: `TestCompleteFromAnotherAgentDoesNotShip`.
#[test]
fn complete_from_another_agent_does_not_ship() {
    assert!(!should_ship(
        &handoff("complete", "codex"),
        &held_by("claude", 600.0)
    ));
}

/// Go: `TestCompleteAfterLeaseExpiredDoesNotShip`.
#[test]
fn complete_after_lease_expired_does_not_ship() {
    assert!(!should_ship(
        &handoff("complete", "claude"),
        &held_by("claude", -1.0)
    ));
}

/// Go: `TestLockMissingExpiryDoesNotShip`.
#[test]
fn lock_missing_expiry_does_not_ship() {
    let mut lock = held_by("claude", 600.0);
    lock.remove("expires_at");
    assert!(!should_ship(&handoff("complete", "claude"), &lock));
}

/// Extra: the status must be exactly `complete` (Go compares the text).
#[test]
fn status_must_be_exactly_complete() {
    for status in ["Complete", "complete ", ""] {
        assert!(
            !should_ship(&handoff(status, "claude"), &held_by("claude", 600.0)),
            "{status:?}"
        );
    }
}

/// Extra: only a text `agent_id` equal to the handoff's agent counts. Go compares
/// `any` values, so a number `7` never equals the text "7", and a list never equals
/// anything.
#[test]
fn the_lock_holder_must_be_the_same_text() {
    let mut numeric = held_by("7", 600.0);
    numeric.insert("agent_id".to_owned(), Value::Number(7.0));
    assert!(!should_ship(&handoff("complete", "7"), &numeric));

    let mut list = held_by("a", 600.0);
    list.insert(
        "agent_id".to_owned(),
        Value::Array(vec![Value::String("a".to_owned())]),
    );
    assert!(!should_ship(&handoff("complete", "a"), &list));

    let mut missing = held_by("a", 600.0);
    missing.remove("agent_id");
    assert!(!should_ship(&handoff("complete", "a"), &missing));
}

/// Extra: the lease may end exactly at the handoff's time, and the expiry may be text
/// (`"20"`, `"inf"`), as `LockExpiresAt` reads it. Go measured: all of these ship.
#[test]
fn the_lease_boundary_and_text_expiries_match_go() {
    let at = |expires: Value| {
        let mut lock = held_by("a", 0.0);
        lock.insert("expires_at".to_owned(), expires);
        should_ship(&handoff("complete", "a"), &lock)
    };
    assert!(at(Value::Number(NOW)));
    assert!(!at(Value::Number(NOW - 0.001)));
    assert!(at(Value::String("1000001".to_owned())));
    assert!(!at(Value::String("999999".to_owned())));
    assert!(!at(Value::String("soon".to_owned())));
    assert!(at(Value::String("inf".to_owned())));
}

/// Extra: Go measured that a `NaN` compares false with everything, so a NaN timestamp
/// or a NaN expiry (`"nan"`) does not fail the lease check and the work ships.
#[test]
fn nan_never_fails_the_lease_check() {
    let mut late = handoff("complete", "a");
    late.timestamp = f64::NAN;
    assert!(should_ship(&late, &held_by("a", 600.0)));

    let mut lock = held_by("a", 0.0);
    lock.insert("expires_at".to_owned(), Value::String("nan".to_owned()));
    assert!(should_ship(&handoff("complete", "a"), &lock));
}
