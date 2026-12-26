//! One turn of a run, followed to its end (Go: `runTurn` in `internal/app/runs.go`).

use std::future::{Future as _, poll_fn};
use std::pin::pin;
use std::sync::Arc;
use std::task::Poll;
use std::time::Duration;

use super::super::{ApiError, Manager, lock, with_store};
use super::RunError;
use super::prompts::cut_tail;
use crate::app::gitrun::go_seconds;
use crate::app::hub::{NextError, Subscription};
use crate::gojson::{self, Value};
use crate::players::{Context, ERROR, Map, PERMISSION_REQUESTED, TEXT_DELTA, TURN_COMPLETED};
use crate::store::Record;

/// How much of the assistant's text a coordinator keeps.
const REVIEW_TEXT_BYTES: usize = 16 * 1024;
/// How often a coordinator that fell behind subscribes again in one turn.
const MAX_RECONNECTS: usize = 20;

/// What a coordinator learns from one finished turn (Go: `turnResult`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct TurnResult {
    /// The `stop_reason` of `turn.completed`.
    pub(super) stop: String,
    /// The end of the assistant's text.
    pub(super) text: String,
    /// The kind of the last error event, if any.
    pub(super) err_kind: String,
    /// Its message.
    pub(super) error_text: String,
}

/// What came first: the next record, or a reason there is none.
enum Next {
    Record(Arc<Record>),
    Slow,
    Failed(ApiError),
    Cancelled,
    Idle,
}

/// Waits for the next record until `ctx` is cancelled or nothing came for `idle`.
async fn next_record(sub: &mut Subscription, ctx: &Context, idle: Duration) -> Next {
    let mut cancelled = pin!(ctx.cancelled());
    let mut next = pin!(sub.next());
    let first = poll_fn(|cx| {
        if cancelled.as_mut().poll(cx).is_ready() {
            return Poll::Ready(Next::Cancelled);
        }
        next.as_mut().poll(cx).map(|result| match result {
            Ok(rec) => Next::Record(rec),
            Err(NextError::Slow) => Next::Slow,
            Err(NextError::Store(err)) => Next::Failed(err),
        })
    });
    tokio::time::timeout(idle, first)
        .await
        .unwrap_or(Next::Idle)
}

/// The text of one of the event's members.
fn take_text(event: &mut Map, key: &str) -> Option<String> {
    match event.get_mut(key) {
        Some(Value::String(text)) => Some(std::mem::take(text)),
        _ => None,
    }
}

impl Manager {
    /// Starts one turn and follows it to its end. Permission requests are denied when
    /// `deny` is set (reviewers); otherwise the turn waits for the user to answer them
    /// in the session. Cancelling `ctx` cancels the turn. It blocks.
    pub(super) fn run_turn(
        self: &Arc<Self>,
        ctx: &Context,
        sid: &str,
        prompt: &str,
        deny: bool,
    ) -> Result<TurnResult, RunError> {
        // The coordinator is a plain thread; this drives the hub's async subscription
        // and the idle timer on it.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .map_err(|err| RunError(format!("could not follow session {sid}: {err}")))?;
        self.settle(sid); // a message sent by hand may just be ending
        if ctx.is_cancelled() {
            return Err(RunError("context canceled".to_owned()));
        }
        let mut after = with_store(&self.store, |s| s.last_seq(sid))?;
        let mut sub = self.hub.subscribe(&self.store, sid, after)?;
        let sent = self
            .start_turn(sid, &Value::String(prompt.to_owned()), &[])
            .map_err(|err| {
                RunError(format!(
                    "could not start the next turn in session {sid} (was it used or closed by hand?): {err}"
                ))
            })?;
        let Some(turn) = self.state().turns.get(sid).cloned() else {
            return Err(RunError(format!("session {sid} lost its turn")));
        };
        let mut res = TurnResult::default();
        let mut text = String::new();
        let mut reconnects = 0;
        loop {
            let rec = match runtime.block_on(next_record(&mut sub, ctx, self.run_idle)) {
                Next::Record(rec) => rec,
                Next::Slow if reconnects < MAX_RECONNECTS => {
                    reconnects += 1;
                    sub = self
                        .hub
                        .subscribe(&self.store, sid, after)
                        .map_err(|err| self.stop_if_cancelled(ctx, sid, err.to_string()))?;
                    continue;
                }
                Next::Slow => {
                    return Err(self.stop_if_cancelled(ctx, sid, NextError::Slow.to_string()));
                }
                Next::Failed(err) => {
                    return Err(self.stop_if_cancelled(ctx, sid, err.to_string()));
                }
                Next::Cancelled => {
                    self.stop_turn(sid);
                    return Err(RunError("context canceled".to_owned()));
                }
                Next::Idle => {
                    self.stop_turn(sid);
                    return Err(RunError(format!(
                        "session {sid} showed no activity for {} (an unanswered approval?); its turn was stopped",
                        go_seconds(self.run_idle)
                    )));
                }
            };
            after = rec.seq;
            if rec.seq <= sent {
                continue; // of a turn before this one, which ended after `last_seq` was read
            }
            let mut event = gojson::decode(rec.payload.as_bytes())
                .ok()
                .and_then(Value::into_object)
                .unwrap_or_default();
            match rec.kind.as_str() {
                TEXT_DELTA => text.push_str(&take_text(&mut event, "text").unwrap_or_default()),
                ERROR => {
                    res.err_kind = take_text(&mut event, "kind").unwrap_or_default();
                    res.error_text = take_text(&mut event, "message").unwrap_or_default();
                }
                PERMISSION_REQUESTED if deny => {
                    if let Some(rid) = take_text(&mut event, "request_id")
                        && let Err(err) = self.answer(sid, &rid, false)
                    {
                        self.log(&format!(
                            "orchestra app: auto-denying {rid} in session {sid}: {err}"
                        ));
                    }
                }
                TURN_COMPLETED => {
                    res.stop = take_text(&mut event, "stop_reason").unwrap_or_default();
                    res.text = cut_tail(&text, REVIEW_TEXT_BYTES).to_owned();
                    // The turn releases its folder after its terminal event, and a good
                    // last event is not enough: its cleanup comes after it.
                    turn.done.wait();
                    if lock(&turn.cleanup_err).is_some() {
                        return Err(RunError(format!(
                            "session {sid} could not confirm its cleanup; stop any leftover processes, then confirm it in that session"
                        )));
                    }
                    return Ok(res);
                }
                _ => {}
            }
        }
    }

    /// The error of a turn that can't be followed any more. As in Go, the turn itself is
    /// stopped only when the run was cancelled meanwhile.
    pub(super) fn stop_if_cancelled(&self, ctx: &Context, sid: &str, err: String) -> RunError {
        if ctx.is_cancelled() {
            self.stop_turn(sid);
        }
        RunError(err)
    }

    /// Cancels the session's turn and waits for its end.
    fn stop_turn(&self, sid: &str) {
        // Go ignores a failure here too: the turn is then waited for as it is.
        let _ = self.cancel(sid, false);
        self.wait(sid);
    }
}
