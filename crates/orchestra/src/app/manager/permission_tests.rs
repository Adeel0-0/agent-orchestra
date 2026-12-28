//! Several permission requests in one session. Rust only: Go sets the session to
//! `running` after any answer (`docs/rust/PORTING.md`), and the page then no longer
//! lists the session as waiting for the user.

use super::*;

const WAITING: &str = "waiting_permission";

fn ask(rid: &str) -> Event {
    ev(
        PERMISSION_REQUESTED,
        vec![("request_id", s(rid)), ("tool", s("run_command"))],
    )
}

impl Fixture {
    /// Starts a turn that asks for all of `rids` at once, and waits until they are
    /// journaled. The turn goes on when `proceed` is set.
    fn start_asking(&self, rids: &'static [&'static str]) {
        let player = self.player();
        self.player().set_send(Box::new(move |ctx, _, emit| {
            for rid in rids {
                emit(ask(rid));
            }
            if !player.proceed.wait_or(ctx) {
                return Err(SendError::Cancelled);
            }
            emit(ev(TURN_COMPLETED, vec![("stop_reason", s("end_turn"))]));
            Ok(())
        }));
        let before = self.count(PERMISSION_REQUESTED);
        self.start("ask");
        eventually("the requests", || {
            self.count(PERMISSION_REQUESTED) == before + rids.len()
        });
        assert_eq!(self.status(), WAITING);
    }

    fn on_answer(&self, f: impl Fn(&str) -> Result<(), PermissionError> + Send + Sync + 'static) {
        *lock(&self.player().on_answer) = Some(Arc::new(f));
    }

    fn count(&self, kind: &str) -> usize {
        self.events().iter().filter(|e| e.kind == kind).count()
    }

    fn end_turn(&self) {
        self.player().proceed.set();
        self.manager.wait(&self.sid);
    }
}

/// The session waits until its last open request is answered.
#[test]
fn a_session_waits_while_any_request_is_open() {
    let f = Fixture::new("two-requests");
    f.on_answer(|_| Ok(()));
    f.start_asking(&["one", "two", "three"]);
    f.manager.answer(&f.sid, "two", true).unwrap();
    assert_eq!(f.status(), WAITING);
    f.manager.answer(&f.sid, "one", false).unwrap();
    assert_eq!(f.status(), WAITING);
    assert!(f.manager.pending(&f.sid, "three"));
    f.manager.answer(&f.sid, "three", true).unwrap();
    assert_eq!(f.status(), "running");
    assert_eq!(f.count("permission.answered"), 3);
    f.end_turn();
    assert_eq!(f.status(), "idle");
}

/// An agent may ask again as soon as it has an answer, before that answer is recorded,
/// and it may use the same id again.
#[test]
fn a_request_made_before_an_answer_is_recorded_keeps_the_session_waiting() {
    for next in ["two", "one"] {
        let f = Fixture::new(&format!("next-request-{next}"));
        let (answered, asked) = (Arc::<Gate>::default(), Arc::<Gate>::default());
        {
            let (player, answered, asked) = (f.player(), Arc::clone(&answered), Arc::clone(&asked));
            f.player().set_send(Box::new(move |ctx, _, emit| {
                emit(ask("one"));
                answered.wait_or(ctx);
                emit(ask(next));
                asked.set();
                player.proceed.wait_or(ctx);
                emit(ev(TURN_COMPLETED, vec![("stop_reason", s("end_turn"))]));
                Ok(())
            }));
        }
        f.on_answer(move |_| {
            answered.set();
            asked.wait();
            Ok(())
        });
        f.start("ask");
        eventually("the first request", || f.manager.pending(&f.sid, "one"));
        f.manager.answer(&f.sid, "one", true).unwrap();
        assert_eq!(f.status(), WAITING, "next request {next}");
        f.manager.answer(&f.sid, next, true).unwrap();
        assert_eq!(f.status(), "running", "next request {next}");
        f.end_turn();
        assert_eq!(f.status(), "idle");
    }
}

/// A request whose answer fails is open again. Until that is known, an answer to another
/// request must not set the session to `running`.
#[test]
fn a_request_whose_answer_fails_keeps_the_session_waiting() {
    let f = Fixture::new("failed-answer");
    let (reached, fail) = (Arc::<Gate>::default(), Arc::<Gate>::default());
    {
        let (reached, fail) = (Arc::clone(&reached), Arc::clone(&fail));
        f.on_answer(move |rid| {
            if rid == "one" && !reached.is_set() {
                reached.set();
                fail.wait_long();
                return Err(PermissionError::Write("broken pipe".to_owned()));
            }
            Ok(())
        });
    }
    f.start_asking(&["one", "two"]);
    let (manager, sid) = (Arc::clone(&f.manager), f.sid.clone());
    let first = std::thread::spawn(move || manager.answer(&sid, "one", true));
    reached.wait();
    // The same request can't be answered twice, and it is not answered yet.
    assert!(is_conflict(
        &f.manager.answer(&f.sid, "one", true).unwrap_err()
    ));
    f.manager.answer(&f.sid, "two", true).unwrap();
    assert_eq!(f.status(), WAITING);
    fail.set();
    assert_eq!(
        first.join().unwrap().unwrap_err(),
        ApiError::Internal("broken pipe".to_owned())
    );
    assert_eq!(f.status(), WAITING);
    assert_eq!(f.count("permission.answered"), 1);
    f.manager.answer(&f.sid, "one", true).unwrap();
    assert_eq!(f.status(), "running");
    f.end_turn();
    assert_eq!(f.status(), "idle");
}

/// A turn that ends or is cancelled forgets its open requests: they neither keep the
/// session waiting nor count in its next turn.
#[test]
fn open_requests_end_with_their_turn() {
    let f = Fixture::new("requests-end");
    f.on_answer(|_| Ok(()));
    f.start_asking(&["one", "two"]);
    f.manager.answer(&f.sid, "one", true).unwrap();
    f.end_turn();
    assert_eq!(f.status(), "idle");
    assert!(is_conflict(
        &f.manager.answer(&f.sid, "two", true).unwrap_err()
    ));
    assert_eq!(f.status(), "idle");

    f.player().proceed.clear();
    f.start("ask again");
    eventually("the new requests", || f.manager.pending(&f.sid, "two"));
    f.manager.cancel(&f.sid, false).unwrap();
    assert_eq!(f.status(), "cancelled");
    assert!(!f.manager.pending(&f.sid, "one"));

    f.start_asking(&["three"]);
    f.manager.answer(&f.sid, "three", true).unwrap();
    assert_eq!(f.status(), "running");
    f.end_turn();
}

/// An answer whose turn ended meanwhile changes nothing in the next turn, whether it
/// worked or not, even when that turn asks with the same request id.
#[test]
fn a_late_answer_leaves_the_next_turn_alone() {
    late_answer("late-failure", false);
    late_answer("late-success", true);
}

fn late_answer(name: &str, late_works: bool) {
    let broken = || PermissionError::Write("broken pipe".to_owned());
    let f = Fixture::new(name);
    let (reached, results) = mpsc::channel();
    let reached = Mutex::new(reached);
    f.on_answer(move |_| {
        let (result, wait) = mpsc::channel();
        lock(&reached).send(result).unwrap();
        wait.recv_timeout(Duration::from_secs(30)).unwrap()
    });
    let answer = || {
        let (manager, sid) = (Arc::clone(&f.manager), f.sid.clone());
        let thread = std::thread::spawn(move || manager.answer(&sid, "same", true));
        let result = results.recv_timeout(Duration::from_secs(5)).unwrap();
        (thread, result)
    };
    f.start_asking(&["same"]);
    let (late, late_result) = answer();
    f.manager.cancel(&f.sid, false).unwrap();
    f.start_asking(&["same"]);
    let (next, next_result) = answer();
    let result = if late_works { Ok(()) } else { Err(broken()) };
    late_result.send(result).unwrap();
    assert_eq!(late.join().unwrap().is_ok(), late_works);
    assert_eq!(f.status(), WAITING);
    // The next turn's request is still being answered.
    assert!(is_conflict(
        &f.manager.answer(&f.sid, "same", true).unwrap_err()
    ));
    // When that answer fails, the request must still be there to answer again.
    next_result.send(Err(broken())).unwrap();
    assert!(next.join().unwrap().is_err());
    assert_eq!(f.status(), WAITING);
    assert!(f.manager.pending(&f.sid, "same"));
    let (again, again_result) = answer();
    again_result.send(Ok(())).unwrap();
    again.join().unwrap().unwrap();
    assert_eq!(f.status(), "running");
    f.end_turn();
}

/// The user stops the turn and answers its request before the agent has stopped: the
/// session stays `cancelling`. (Go: `running` until the turn's end.)
#[test]
fn an_answer_during_a_cancellation_leaves_it_cancelling() {
    let f = Fixture::new("answer-while-cancelling");
    let stop = Arc::<Gate>::default();
    {
        let stop = Arc::clone(&stop);
        f.player().set_send(Box::new(move |_, _, emit| {
            emit(ask("one"));
            stop.wait_long();
            Err(SendError::Cancelled)
        }));
    }
    f.on_answer(|_| Ok(()));
    f.start("ask");
    eventually("the request", || f.manager.pending(&f.sid, "one"));
    let (manager, sid) = (Arc::clone(&f.manager), f.sid.clone());
    let cancel = std::thread::spawn(move || manager.cancel(&sid, false));
    eventually("the cancellation", || f.status() == "cancelling");
    f.manager.answer(&f.sid, "one", true).unwrap();
    assert_eq!(f.status(), "cancelling");
    stop.set();
    cancel.join().unwrap().unwrap();
    assert_eq!(f.status(), "cancelled");
}

/// A request that comes while the turn is being cancelled is dropped, as every event
/// after a cancellation: `cancelling` stays.
#[test]
fn a_request_during_a_cancellation_is_dropped() {
    let f = Fixture::new("request-while-cancelling");
    let (go_on, emitted) = (Arc::<Gate>::default(), Arc::<Gate>::default());
    {
        let (go_on, emitted) = (Arc::clone(&go_on), Arc::clone(&emitted));
        f.player().set_send(Box::new(move |_, _, emit| {
            go_on.wait();
            emit(ask("one"));
            emitted.set();
            Err(SendError::Cancelled)
        }));
    }
    f.start("ask");
    let turn = f.manager.state().turns.get(&f.sid).cloned().unwrap();
    {
        // What `cancel` does under this lock, slowed down.
        let _status = lock(&turn.ended);
        go_on.set();
        std::thread::sleep(Duration::from_millis(50));
        // The request waits for the lock, so no status write can come in between.
        assert!(!f.manager.pending(&f.sid, "one"));
        f.with_store(|st| st.update_session_status(&f.sid, "cancelling"));
        turn.ctx.cancel();
    }
    emitted.wait();
    f.manager.wait(&f.sid);
    assert_eq!(f.count(PERMISSION_REQUESTED), 0);
    assert_eq!(f.status(), "cancelled");
}
