//! Decides whether a handoff may be verified, committed and pushed.
//! Ported from Go's `internal/policy`, itself a port of `orchestra/policy.py::should_ship`.

use crate::core::model::{HandoffPayload, Map, lock_expires_at};
use crate::gojson::Value;

/// Whether the handoff is finished work released by the agent that held the writer lock,
/// before that lock's lease expired:
///
/// - the status is exactly `"complete"`;
/// - a lock was held at release time (`released_lock` is not empty; Go's `nil` map is an
///   empty one here);
/// - the lock's `agent_id` is the text of the handoff's agent (a number or list is not);
/// - the lock's `expires_at` (missing or unreadable means 0) is not before the handoff's
///   timestamp. The comparison is `expires < timestamp` as in Go, so a NaN on either
///   side does not fail the check.
///
/// Any missing field fails closed.
pub fn should_ship(handoff: &HandoffPayload, released_lock: &Map) -> bool {
    if handoff.status != "complete" {
        return false;
    }
    if released_lock.is_empty() {
        return false;
    }
    match released_lock.get("agent_id") {
        Some(Value::String(holder)) if *holder == handoff.agent_id => {}
        _ => return false,
    }
    // Not `expires >= timestamp`: with a NaN that is false, but Go's `<` check passes.
    let expired = lock_expires_at(released_lock) < handoff.timestamp;
    !expired
}

#[cfg(test)]
#[path = "policy_tests.rs"]
mod tests;
