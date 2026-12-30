//! The coordinator of one run (Go: `runCtl` in `internal/app/runs.go`): the race and the
//! relay, fallbacks, and saving how the run goes.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, mpsc};

use orchestra_platform::gopath::{self, Style};

use super::follow::TurnResult;
use super::prompts::{
    APPROVE, NO_VERDICT, agent_config_changes, cut_tail, fix_prompt, parse_verdict,
    relay_should_stop, review_prompt,
};
use super::{
    Manager, Parked, Plan, PlayerSpec, RunError, RunRequest, lock, member, open_runtime_lock,
    panic_text, string, text_or_null, with_store,
};
use crate::core::bus::EventBus;
use crate::core::model::EventType;
use crate::gojson::Value;
use crate::players::{Context, Map};
use crate::store::{
    NewSession, RUN_CANCELLED, RUN_DONE, RUN_FAILED, RunMember, RunRound, RunState,
};

/// How much of a review is stored with its round.
const REVIEW_STORE_BYTES: usize = 4 * 1024;

/// A run in progress.
pub(super) struct Coordinator {
    pub(super) manager: Arc<Manager>,
    /// Cancelled to stop the run.
    pub(super) ctx: Context,
    pub(super) id: String,
    pub(super) pid: String,
    /// The project's folder.
    pub(super) project: String,
    pub(super) live: Mutex<Live>,
}

/// What changes while a run is going.
pub(super) struct Live {
    pub(super) status: &'static str,
    pub(super) state: RunState,
}

/// An unsuccessful turn as an error for the run (Go: `turnFailed`).
fn turn_failed(who: &str, res: &TurnResult) -> Result<(), RunError> {
    if res.stop == "end_turn" {
        return Ok(());
    }
    Err(RunError(if res.error_text.is_empty() {
        format!("{who} stopped ({})", res.stop)
    } else {
        format!("{who} stopped: {}", res.error_text)
    }))
}

impl Coordinator {
    /// Coordinates the run to its end and records how it ended. A panic (Go would
    /// crash) fails the run instead of leaving it running for ever.
    pub(super) fn run(self: &Arc<Self>, req: RunRequest, threads: Vec<Parked>) {
        let RunRequest { prompt, plan } = req;
        let result = catch_unwind(AssertUnwindSafe(|| match &plan {
            Plan::Race { entrants } => self.race(&prompt, entrants, threads),
            Plan::Relay {
                implementer,
                reviewer,
                max_rounds,
            } => self.relay(&prompt, implementer, reviewer, *max_rounds),
        }))
        .unwrap_or_else(|payload| Err(RunError(panic_text(&*payload))));
        self.finish(result);
    }

    /// Saves the run as it is now (Go: `save`).
    pub(super) fn save(&self) {
        let (status, state) = {
            let live = lock(&self.live);
            (live.status, live.state.clone())
        };
        let m = &self.manager;
        if let Err(err) = with_store(&m.store, |s| s.save_run(&self.id, status, &state)) {
            m.log(&format!("orchestra app: saving run {}: {err}", self.id));
        }
    }

    fn change(&self, f: impl FnOnce(&mut RunState)) {
        f(&mut lock(&self.live).state);
        self.save();
    }

    fn note(&self, text: String) {
        self.change(|state| state.notes.push(text));
    }

    fn member(&self, index: usize) -> RunMember {
        lock(&self.live).state.members[index].clone()
    }

    /// Records the final status (Go: `finish`): a cancelled run is cancelled, whatever
    /// else happened.
    fn finish(&self, result: Result<(), RunError>) {
        {
            let mut live = lock(&self.live);
            live.status = match result {
                _ if self.ctx.is_cancelled() => RUN_CANCELLED,
                Ok(()) => RUN_DONE,
                Err(err) => {
                    live.state.error = err.0;
                    RUN_FAILED
                }
            };
        }
        self.save();
    }

    /// Runs a turn on a member, moving to the slot's fallbacks when a turn ends with a
    /// quota error (Go: `turnWithFallback`). Returns the member that ran last, and its
    /// result.
    fn turn_with_fallback(
        &self,
        mut index: usize,
        spec: &PlayerSpec,
        prompt: &str,
        deny: bool,
    ) -> Result<(usize, TurnResult), RunError> {
        let mut fallbacks = spec.fallback.iter();
        loop {
            let sid = self.member(index).session_id;
            let res = self.manager.run_turn(&self.ctx, &sid, prompt, deny)?;
            if res.err_kind != "quota" {
                return Ok((index, res));
            }
            let Some(next) = fallbacks.next() else {
                return Ok((index, res));
            };
            index = self.replace(index, next)?;
        }
    }

    /// Gives a member's slot to a fallback, in a new session on the same worktree.
    /// Returns the new member.
    fn replace(&self, index: usize, next: &PlayerSpec) -> Result<usize, RunError> {
        self.guard_folder(index, &format!("the fallback agent ({})", next.player))?;
        let old = self.member(index);
        let store = &self.manager.store;
        let session = with_store(store, |s| s.session(&old.session_id))?;
        let new = NewSession {
            player: &string(next.player.as_str()),
            model: &text_or_null(next.model.as_ref()),
            effort: &text_or_null(next.effort.as_ref()),
            permission: &string(session.permission),
            title: &string(format!("{} ({})", session.title, next.player)),
        };
        let (base, worktree) = (session.base_commit.as_deref(), session.worktree.as_deref());
        // Until the run is saved with it, nobody else may change the new session's access.
        let _start = lock(&self.manager.start_mu);
        let created = with_store(store, |s| {
            s.create_session_in(&self.pid, &new, base, worktree)
        })?;
        let replacement = member(created.id, &old.role, old.slot, next, old.worktree);
        let added = {
            let state = &mut lock(&self.live).state;
            state.members[index].active = false;
            state.members.push(replacement);
            state.members.len() - 1
        };
        self.note(format!(
            "{} hit a usage limit; continuing with {} in the same worktree.",
            old.player, next.player
        ));
        Ok(added)
    }

    /// Refuses to start another agent in a member's folder when the work so far changed
    /// agent configuration files (Go: `guardFolder`).
    fn guard_folder(&self, index: usize, next: &str) -> Result<(), RunError> {
        let paths = self.manager.guard_paths(&self.member(index).session_id)?;
        let hits = agent_config_changes(&paths);
        if hits.is_empty() {
            return Ok(());
        }
        Err(RunError(format!(
            "the work changed agent configuration files ({}), which {next} would load and obey; \
             Orchestra will not start it in that folder. Check those files yourself",
            hits.join(", ")
        )))
    }

    /// Verifies a member's session if the project has a verify command (Go:
    /// `verifyMember`). A cancelled run skips it; a verification already running
    /// finishes, bounded by the verify timeout.
    fn verify_member(&self, index: usize) {
        if self.ctx.is_cancelled() {
            return;
        }
        let sid = self.member(index).session_id;
        if !self.manager.verify_configured(&sid) {
            return;
        }
        match self.manager.verify_now(&sid) {
            Ok(outcome) => self.change(|state| {
                state.verify.insert(sid, outcome);
            }),
            Err(err) => self.note(format!("Could not verify {sid}: {err}")),
        }
    }

    /// Every entrant works at once, each on its own thread; then the finished ones are
    /// verified in order (Go: `race`).
    fn race(
        self: &Arc<Self>,
        prompt: &str,
        entrants: &[PlayerSpec],
        threads: Vec<Parked>,
    ) -> Result<(), RunError> {
        let (tx, rx) = mpsc::channel();
        for ((index, spec), thread) in entrants.iter().cloned().enumerate().zip(threads) {
            let (c, tx, prompt) = (Arc::clone(self), tx.clone(), prompt.to_owned());
            // The parked thread is waiting, so sending cannot fail.
            let _ = thread.send(Box::new(move || {
                let entered = catch_unwind(AssertUnwindSafe(|| c.enter(index, &spec, &prompt)))
                    .unwrap_or_else(|payload| Err(RunError(panic_text(&*payload))));
                let _ = tx.send((index, entered));
            }));
        }
        drop(tx);
        let mut results: Vec<_> = rx.iter().collect();
        results.sort_by_key(|(index, _)| *index);
        if self.ctx.is_cancelled() {
            return Ok(()); // `finish` records it as cancelled
        }
        let mut finished = 0;
        for (_, result) in results {
            match result {
                Ok(index) => {
                    finished += 1;
                    self.verify_member(index);
                }
                Err(err) => self.note(err.0),
            }
        }
        if finished == 0 {
            return Err(RunError("no entrant finished its turn".to_owned()));
        }
        Ok(())
    }

    /// One entrant's part of a race: the member that finished it.
    fn enter(&self, index: usize, spec: &PlayerSpec, prompt: &str) -> Result<usize, RunError> {
        let (member, res) = self.turn_with_fallback(index, spec, prompt, false)?;
        turn_failed(&format!("Entrant {} ({})", index + 1, spec.player), &res)?;
        Ok(member)
    }

    /// Implement, review, and again with the review, until the reviewer approves or the
    /// rounds are used up (Go: `relay`).
    fn relay(
        &self,
        task: &str,
        implementer: &PlayerSpec,
        reviewer: &PlayerSpec,
        max_rounds: i64,
    ) -> Result<(), RunError> {
        let (mut implementing, mut reviewing) = (0, 1);
        let mut prompt = task.to_owned();
        let mut verdict = NO_VERDICT.to_owned();
        for round in 1..=max_rounds {
            let (index, res) =
                self.turn_with_fallback(implementing, implementer, &prompt, false)?;
            implementing = index;
            turn_failed("The implementer", &res)?;
            let worker = self.member(implementing).session_id;
            let diff = self.manager.session_diff(&worker)?;
            self.guard_folder(implementing, "the reviewer")?;
            let request = [("session_id", string(worker.as_str()))];
            self.emit_bus(EventType::ReviewRequest, round, request);

            let question = review_prompt(task, round, &diff);
            let (index, res) = self.turn_with_fallback(reviewing, reviewer, &question, true)?;
            reviewing = index;
            turn_failed("The reviewer", &res)?;
            verdict = parse_verdict(&res.text);
            let judge = self.member(reviewing).session_id;
            self.change(|state| {
                state.rounds.push(RunRound {
                    round,
                    implementer: worker,
                    reviewer: judge.clone(),
                    verdict: verdict.clone(),
                    review: cut_tail(&res.text, REVIEW_STORE_BYTES).to_owned(),
                });
            });
            let answer = [
                ("accepted", Value::Bool(verdict == APPROVE)),
                ("reviewer", string(judge)),
            ];
            self.emit_bus(EventType::ReviewVerdict, round, answer);
            if relay_should_stop(&verdict, round, max_rounds) {
                break;
            }
            prompt = fix_prompt(task, &res.text);
        }
        if verdict != APPROVE {
            self.note(format!(
                "The reviewer did not approve within {max_rounds} round(s); review the changes yourself."
            ));
        }
        self.verify_member(implementing);
        Ok(())
    }

    /// Posts a coordination event to the project's engine bus, so other agents and
    /// scripts watching `.orchestra/events.jsonl` see relay reviews (Go: `emitBus`).
    fn emit_bus<const N: usize>(&self, kind: EventType, round: i64, pairs: [(&str, Value); N]) {
        let mut payload = Map::from(pairs.map(|(k, v)| (k.to_owned(), v)));
        payload.insert("run_id".to_owned(), string(self.id.as_str()));
        #[expect(clippy::cast_precision_loss, reason = "a round is 5 at most")]
        payload.insert("round".to_owned(), Value::Number(round as f64));
        if let Err(err) = self.try_emit(kind, payload) {
            self.manager
                .log(&format!("orchestra app: relay bus event: {err}"));
        }
    }

    fn try_emit(&self, kind: EventType, payload: Map) -> Result<(), RunError> {
        // Makes `.orchestra` ignore itself.
        open_runtime_lock(&self.project, |line| self.manager.log(line))?;
        let dir = gopath::join(Style::NATIVE, &self.project, ".orchestra");
        let bus = EventBus::new(&dir).map_err(|err| RunError(err.to_string()))?;
        bus.emit(kind.as_str(), "orchestra-relay", payload)
            .map(drop)
            .map_err(|err| RunError(err.to_string()))
    }
}
