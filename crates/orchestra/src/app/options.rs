//! `GET /api/players/<id>/options`: the models an agent offers and their efforts.
//!
//! The agent's own program is asked (`players/offer.rs`), which takes up to 15 s. An answer is
//! kept for ten minutes; `?fresh=1` asks again. Requests that come while a program is asked
//! wait for its answer instead of starting another one. An error isn't kept: signing in helps
//! at once.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use super::events::query_value;
use super::manager::Jobs;
use super::{AgentOptions, ApiError, App, Call, ModelCatalog, Response, blocking, write_json};
use crate::gojson::{Fields, Value};
use crate::players::Context;
use crate::players::offer::{OfferedModel, sound_models};
use crate::store::DEFAULT_PLAYERS;

/// How long an answer is used again.
const KEPT: Duration = Duration::from_secs(10 * 60);
/// How long closing waits for programs that are being asked. They are stopped at once; this
/// is for a computer that is slow to end them.
const CLOSE_WAIT: Duration = Duration::from_secs(20);
/// The folder in the data folder where the programs run.
const FOLDER: &str = "ask";

/// What one agent answered.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Offer {
    models: Vec<OfferedModel>,
    /// Why there are none.
    error: Option<String>,
}

impl Offer {
    fn json(&self) -> String {
        let models: Vec<String> = self.models.iter().map(model_json).collect();
        let mut f = Fields::new(false);
        f.raw("models", &format!("[{}]", models.join(",")));
        f.optional("error", self.error.as_deref());
        f.finish()
    }
}

fn model_json(model: &OfferedModel) -> String {
    let mut f = Fields::new(false);
    f.text("id", &model.id);
    f.text("name", &model.name);
    f.text("about", &model.about);
    f.boolean("default", model.default);
    f.boolean("more", model.more);
    f.texts("efforts", &model.efforts);
    f.optional("default_effort", model.default_effort.as_deref());
    f.boolean("needs_effort", model.needs_effort);
    f.finish()
}

/// One agent's last answer.
#[derive(Default)]
struct Slot {
    state: Mutex<SlotState>,
    answered: Condvar,
}

#[derive(Default)]
struct SlotState {
    asking: bool,
    /// How many answers there were, so that whoever waits sees the next one.
    count: u64,
    last: Option<(Instant, Arc<Offer>)>,
}

impl Slot {
    fn state(&self) -> MutexGuard<'_, SlotState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Lets the others go on when asking ended without an answer (a panic).
struct Asking<'a>(&'a Slot);

impl Drop for Asking<'_> {
    fn drop(&mut self) {
        self.0.state().asking = false;
        self.0.answered.notify_all();
    }
}

/// The agents' offers.
pub(super) struct Offers {
    ask: Option<AgentOptions>,
    catalog: Option<ModelCatalog>,
    folder: PathBuf,
    kept: Duration,
    slots: HashMap<&'static str, Slot>,
    closing: Context,
    jobs: Arc<Jobs>,
}

impl Offers {
    /// `data` is the data folder.
    pub(super) fn new(
        ask: Option<AgentOptions>,
        catalog: Option<ModelCatalog>,
        data: &std::path::Path,
    ) -> Self {
        Self {
            ask,
            catalog,
            folder: data.join(FOLDER),
            kept: KEPT,
            slots: DEFAULT_PLAYERS.map(|id| (id, Slot::default())).into(),
            closing: Context::new(),
            jobs: Arc::default(),
        }
    }

    /// The agent's offer, from the last answer or by asking. `None`: no such agent. It blocks.
    /// No lock is held while a program is asked.
    fn get(&self, player: &str, fresh: bool) -> Option<Arc<Offer>> {
        let slot = self.slots.get(player)?;
        let mut state = slot.state();
        if state.asking {
            let count = state.count;
            while state.asking && state.count == count {
                state = slot
                    .answered
                    .wait(state)
                    .unwrap_or_else(PoisonError::into_inner);
            }
            if state.count != count
                && let Some((_, offer)) = &state.last
            {
                return Some(Arc::clone(offer));
            }
        }
        if let Some((at, offer)) = &state.last
            && !fresh
            && offer.error.is_none()
            && at.elapsed() < self.kept
        {
            return Some(Arc::clone(offer));
        }
        state.asking = true;
        drop(state);
        let asking = Asking(slot);
        // Counted before the look at `closing`, so that closing either waits for this or is
        // seen here.
        let job = self.jobs.start();
        let answer = self.ask(player);
        drop(job);
        let offer = Arc::new(match answer {
            Ok(models) => Offer {
                models,
                error: None,
            },
            Err(why) => Offer {
                models: Vec::new(),
                error: Some(why),
            },
        });
        {
            let mut state = slot.state();
            state.count += 1;
            state.last = Some((Instant::now(), Arc::clone(&offer)));
        }
        drop(asking);
        Some(offer)
    }

    fn ask(&self, player: &str) -> Result<Vec<OfferedModel>, String> {
        if self.closing.is_cancelled() {
            return Err("Orchestra is closing.".to_owned());
        }
        if player == "openrouter" {
            return self.catalog_models();
        }
        match &self.ask {
            Some(ask) => ask(player, &self.folder, &self.closing),
            None => Err("This agent cannot be asked for its models here.".to_owned()),
        }
    }

    /// OpenRouter's list is public: it needs no key and no program.
    fn catalog_models(&self) -> Result<Vec<OfferedModel>, String> {
        let catalog = match &self.catalog {
            Some(catalog) => catalog().map_err(|err| err.to_string())?,
            None => None,
        };
        let offered = catalog.unwrap_or_default().into_iter().filter_map(|model| {
            let model = model.into_object()?;
            let part = |key: &str| match model.get(key) {
                Some(Value::String(text)) => text.clone(),
                _ => String::new(),
            };
            Some(OfferedModel {
                id: part("id"),
                name: part("name"),
                about: part("description"),
                ..OfferedModel::default()
            })
        });
        let models = sound_models(offered);
        if models.is_empty() {
            return Err("OpenRouter named no models.".to_owned());
        }
        Ok(models)
    }

    /// Stops the programs that are being asked and refuses to ask others.
    pub(super) fn stop(&self) {
        self.closing.cancel();
    }

    /// Waits until the programs stopped by [`Offers::stop`] have ended; whether they have.
    pub(super) fn wait_stopped(&self) -> bool {
        self.jobs.wait(CLOSE_WAIT)
    }
}

impl App {
    /// `GET /api/players/<id>/options`. A reason why there is no list is part of a good
    /// answer: the page then lets the user type a model.
    pub(super) async fn player_options(
        &self,
        call: &Call<'_>,
        id: &[u8],
        resp: &mut Response,
    ) -> Result<(), ApiError> {
        let id = String::from_utf8_lossy(id).into_owned();
        let fresh = query_value(call.raw_query, "fresh").is_some_and(|value| value == b"1");
        let offers = Arc::clone(&self.inner.offers);
        let offer = blocking(move || offers.get(&id, fresh))
            .await?
            .ok_or_else(|| ApiError::NotFound("Unknown player".to_owned()))?;
        write_json(resp, 200, offer.json());
        Ok(())
    }
}

#[cfg(test)]
#[path = "options_tests.rs"]
mod tests;
