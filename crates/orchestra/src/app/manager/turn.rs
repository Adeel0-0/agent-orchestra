//! One turn's threads (Go's `run`, `safeSend`, `safeCleanup` and `AwaitSend`).

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::gitsettings::Watch;
use super::{
    BLOCKED_LEASE_SECONDS, Latch, Lease, Manager, Outcome, Parked, Request, Turn,
    WRITER_LEASE_SECONDS, error_map, event, lock, panic_text, with_store,
};
use crate::gojson::Value;
use crate::players::{
    self, Context, ERROR, Event, Image, PERMISSION_REQUESTED, Player, SendError, TURN_COMPLETED,
};

/// Go's `renewLease`: a failure or a panic means not renewed.
pub(super) fn renew_lease(ls: &Lease, seconds: i64) -> bool {
    catch_unwind(AssertUnwindSafe(|| ls.lock.heartbeat(&ls.owner, seconds)))
        .is_ok_and(|renewed| renewed == Ok(true))
}

/// Everything one turn's threads need.
pub(super) struct TurnJob {
    pub(super) manager: Arc<Manager>,
    pub(super) sid: String,
    pub(super) prompt: String,
    pub(super) images: Vec<Image>,
    pub(super) player: Arc<dyn Player>,
    pub(super) lease: Lease,
    pub(super) turn: Arc<Turn>,
    pub(super) sender: Parked,
    pub(super) heartbeat: Parked,
}

/// The send's result, shared with the coordinator.
type Sent = Arc<Mutex<Option<Result<(), SendError>>>>;

impl TurnJob {
    /// Go's `run`, on the coordinator thread. A panic here would leave `done` unset
    /// and every later cancel, close or wait blocked, so it is caught: the turn is
    /// marked ended and `done` is always set (Go's coordinator would crash the
    /// program instead).
    pub(super) fn run(self) {
        let (m, sid, t) = (
            Arc::clone(&self.manager),
            self.sid.clone(),
            Arc::clone(&self.turn),
        );
        let result = catch_unwind(AssertUnwindSafe(|| self.run_turn()));
        if result.is_err() {
            *lock(&t.ended) = true;
        }
        t.done.cancel();
        if let Err(payload) = result {
            // The log itself may be what panicked.
            let text = panic_text(&*payload);
            let _ = catch_unwind(AssertUnwindSafe(|| {
                m.log(&format!(
                    "orchestra app: the turn of session {sid} failed: {text}"
                ));
            }));
        }
    }

    fn run_turn(self) {
        let Self {
            manager: m,
            sid,
            prompt,
            images,
            player,
            lease: ls,
            turn: t,
            sender,
            heartbeat,
        } = self;
        let hb_ctx = Context::new();
        let hb_done = Latch::new();
        {
            let (m, sid, ls, hb_ctx, hb_done, stop) = (
                Arc::clone(&m),
                sid.clone(),
                ls.clone(),
                hb_ctx.clone(),
                hb_done.clone(),
                t.ctx.clone(),
            );
            let _ = heartbeat.send(Box::new(move || {
                m.heartbeat(&hb_ctx, &sid, &ls, &|| stop.cancel());
                hb_done.cancel();
            }));
        }
        let watch = m.watch_git_settings(&sid); // before the agent can change any
        let run = t.ctx.child();
        let out = Arc::new(Mutex::new(Outcome {
            status: "idle".to_owned(),
            ..Outcome::default()
        }));
        let sent: Sent = Arc::new(Mutex::new(None));
        // Wakes the coordinator when the send returns or the run is cancelled.
        let woken = run.child();
        {
            let (m, sid, run, out, sent, woken, returned, player) = (
                Arc::clone(&m),
                sid.clone(),
                run.clone(),
                Arc::clone(&out),
                Arc::clone(&sent),
                woken.clone(),
                t.returned.clone(),
                Arc::clone(&player),
            );
            let _ = sender.send(Box::new(move || {
                let mut emit = |e: Event| m.handle_event(&run, &sid, &e, &out);
                let result = safe_send(&*player, &run, &prompt, &images, &mut emit);
                *lock(&sent) = Some(result);
                returned.cancel();
                woken.cancel();
            }));
        }
        let send_err = await_send(&woken, &t.returned, &sent, m.send_stop_limit).err();
        if send_err.as_ref().is_some_and(SendError::is_unconfirmed) {
            let (m2, sid2, returned, player) = (
                Arc::clone(&m),
                sid.clone(),
                t.returned.clone(),
                Arc::clone(&player),
            );
            let waited = (m.spawn)(Box::new(move || {
                returned.wait();
                let result = match safe_cleanup(&*player) {
                    Ok(()) => "<nil>".to_owned(),
                    Err(err) => err,
                };
                m2.log(&format!("orchestra app: the stuck agent of session {sid2} has returned; its cleanup result: {result}"));
            }));
            if let Err(err) = waited {
                m.log(&format!(
                    "orchestra app: could not watch the stuck agent of session {sid}: {err}"
                ));
            }
        }

        let ending = Ending {
            send_err,
            hb_ctx,
            hb_done,
            watch,
        };
        finish(&m, &sid, &t, &ls, &*player, &run, &out, ending);
    }
}

/// The parts of [`Manager`] that run during a turn.
impl Manager {
    /// Go's `heartbeat`: renews the lease every `heartbeat_every` until `ctx` is
    /// cancelled; a renewal that fails reports it and calls `stop`.
    pub(crate) fn heartbeat(&self, ctx: &Context, sid: &str, ls: &Lease, stop: &dyn Fn()) {
        loop {
            if ctx.wait_timeout(self.heartbeat_every) {
                return;
            }
            if renew_lease(ls, WRITER_LEASE_SECONDS) {
                continue;
            }
            // Reporting must not prevent stopping the turn.
            let _ = catch_unwind(AssertUnwindSafe(|| {
                self.publish_quiet(
                    sid,
                    &error_map("Project writer lease was lost; turn stopped."),
                );
            }));
            stop();
            return;
        }
    }

    /// Go's `handleEvent`: the turn's emit callback. Events after the turn was
    /// cancelled or its send returned are dropped.
    pub(super) fn handle_event(&self, run: &Context, sid: &str, e: &Event, out: &Mutex<Outcome>) {
        let mut out = lock(out);
        if out.finished || run.is_cancelled() {
            return;
        }
        match e.kind.as_str() {
            PERMISSION_REQUESTED => {
                // Held until the status is saved, as in `answer` and `cancel`: otherwise
                // an answer that just found no open request could save `running` over it.
                let turn = self.state().turns.get(sid).cloned();
                let _status = turn.as_ref().map(|turn| lock(&turn.ended));
                if run.is_cancelled() {
                    return; // while this waited for the lock
                }
                if let Some(Value::String(rid)) = e.data.get("request_id") {
                    self.state()
                        .permissions
                        .entry(sid.to_owned())
                        .or_default()
                        .insert(rid.clone(), Request::Pending);
                }
                let owned = sid.to_owned();
                if let Err(err) = with_store(&self.store, move |store| {
                    store.update_session_status(&owned, "waiting_permission")
                }) {
                    out.failure = Some(err);
                    run.cancel();
                    return;
                }
            }
            ERROR => out.errored = true,
            TURN_COMPLETED => {
                let reason = e.str("stop_reason");
                out.status = if reason == "error" || out.errored {
                    "error"
                } else if reason == "cancelled" {
                    "cancelled"
                } else {
                    "idle"
                }
                .to_owned();
                if let Some(turn) = self.state().turns.get(sid) {
                    turn.announced.cancel();
                }
            }
            _ => {}
        }
        if let Err(err) = self.publish(sid, &e.to_map()) {
            out.failure = Some(err);
            run.cancel();
            return;
        }
        if e.kind == TURN_COMPLETED {
            // Only a stored terminal event counts: otherwise the turn's cleanup writes
            // one, so anyone following the journal always sees an end.
            out.completed = true;
        }
    }
}

/// What the end of a turn needs besides the turn itself.
struct Ending {
    send_err: Option<SendError>,
    hb_ctx: Context,
    hb_done: Latch,
    /// The shared Git settings before the turn.
    watch: Option<Watch>,
}

/// The end of Go's `run`: the turn's status, the player's cleanup, the closing events,
/// and releasing (or keeping) the writer lease.
#[allow(clippy::too_many_arguments)]
fn finish(
    m: &Arc<Manager>,
    sid: &str,
    t: &Turn,
    ls: &Lease,
    player: &dyn Player,
    run: &Context,
    out: &Mutex<Outcome>,
    ending: Ending,
) {
    let Ending {
        send_err,
        hb_ctx,
        hb_done,
        watch,
    } = ending;
    let (failure, completed, out_status) = {
        let mut out = lock(out);
        out.finished = true;
        (out.failure.take(), out.completed, out.status.clone())
    };
    let cancelled = t.ctx.is_cancelled();
    run.cancel();
    *lock(&t.ended) = true;

    let mut status = out_status;
    if let Some(failure) = &failure {
        status = "error".to_owned();
        m.publish_quiet(sid, &error_map(&format!("Turn failed: {failure}")));
    } else if cancelled {
        status = "cancelled".to_owned();
    } else if let Some(err) = &send_err {
        status = "error".to_owned();
        m.publish_quiet(sid, &error_map(&format!("Turn failed: {err}")));
    }

    // An error means the agent's processes may still be running: the session
    // becomes cleanup_failed and its project stays blocked until the user confirms.
    let mut cleanup_err: Option<String> = match &send_err {
        Some(err) if err.is_unconfirmed() => Some(err.to_string()),
        _ => safe_cleanup(player).err(),
    };
    hb_ctx.cancel();
    hb_done.wait();
    if cleanup_err.is_some() {
        status = "cleanup_failed".to_owned();
    }
    if !completed {
        if status != "cancelled" && status != "cleanup_failed" {
            status = "error".to_owned();
        }
        let reason = if status == "cancelled" {
            "cancelled"
        } else {
            "error"
        };
        t.announced.cancel();
        m.publish_quiet(
            sid,
            &event(
                TURN_COMPLETED,
                vec![("stop_reason", Value::String(reason.to_owned()))],
            ),
        );
    }
    if let Some(watch) = &watch {
        m.report_git_settings(sid, watch);
    }
    if cleanup_err.is_none() {
        // If this cannot be saved, the project is still recorded as not cleaned
        // up, so it must stay blocked here too.
        let saved = with_store(&m.store, |store| store.end_turn(sid, &status, true));
        if let Err(err) = saved {
            cleanup_err = Some(format!("saving the end of the turn: {err}"));
        }
    }
    if let Some(err) = cleanup_err {
        m.log(&format!(
            "orchestra app: cleanup failed for session {sid}: {err}"
        ));
        *lock(&t.cleanup_err) = Some(err);
        if let Err(err) = with_store(&m.store, |store| {
            store.end_turn(sid, "cleanup_failed", false)
        }) {
            m.log(&format!(
                "orchestra app: status update failed for session {sid}: {err}"
            ));
        }
        m.publish_quiet(sid, &error_map("Player cleanup failed; project is blocked until leftover processes are stopped and confirmed."));
        m.state().permissions.remove(sid);
        // Keep (and extend) the writer lease so no other agent writes over the
        // leftovers.
        if !renew_lease(ls, BLOCKED_LEASE_SECONDS) {
            m.log(&format!("orchestra app: could not extend the writer lease of blocked session {sid}; only Orchestra itself still blocks its folder"));
        }
    } else {
        m.release(sid);
    }
}

/// Go's `AwaitSend` for a send on another thread: once `woken` is set, the result if
/// the send returned; otherwise (the run was cancelled) the send gets `limit` to
/// return, then it counts as stuck.
fn await_send(
    woken: &Context,
    returned: &Latch,
    sent: &Sent,
    limit: Duration,
) -> Result<(), SendError> {
    woken.wait();
    if let Some(result) = lock(sent).take() {
        return result;
    }
    if !returned.wait_timeout(limit) {
        return Err(SendError::Stuck);
    }
    lock(sent).take().unwrap_or(Err(SendError::Lost))
}

/// Go's `safeSend`: a panic is a failure (`panic: <value>`).
fn safe_send(
    player: &dyn Player,
    ctx: &Context,
    prompt: &str,
    images: &[Image],
    emit: players::Emit<'_>,
) -> Result<(), SendError> {
    catch_unwind(AssertUnwindSafe(|| match player.image_sender() {
        Some(sender) if !images.is_empty() => sender.send_with_images(ctx, prompt, images, emit),
        _ => player.send(ctx, prompt, emit),
    }))
    .unwrap_or_else(|payload| Err(SendError::Failed(panic_text(&*payload))))
}

/// Go's `safeCleanup`: whether everything the player started stopped; a panic counts
/// as a failure.
fn safe_cleanup(player: &dyn Player) -> Result<(), String> {
    match catch_unwind(AssertUnwindSafe(|| player.cleanup())) {
        Ok(result) => result.map_err(|err| err.to_string()),
        Err(payload) => Err(panic_text(&*payload)),
    }
}
