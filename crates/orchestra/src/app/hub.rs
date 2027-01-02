//! Session event subscribers: the publish, subscribe and close parts of Go's `Manager`
//! (`internal/app/sessions.go`: `Publish`, `Subscribe`, `Subscription.Next`,
//! `Subscription.Close`, and the subscriber part of `Manager.Close`). Turns and player
//! snapshots are added by the manager (`manager.rs`, PR 3C-4) through [`Snapshots`].
//!
//! Each subscription first replays the journal after its seq, a page of 1000 at a
//! time, then follows live records from a bounded queue of 128. Publishing never waits
//! for a subscriber: one whose queue is full is dropped and told to reconnect with its
//! last received seq.
//!
//! The store is blocking, behind a std mutex: [`Hub::publish`] and [`Hub::subscribe`]
//! block and must run off the async runtime; [`Subscription::next`] reads the journal
//! through `spawn_blocking`. No std lock is held across an `.await`. A published record
//! is shared by every subscriber's queue (an [`Arc`]), not copied for each.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fmt;
#[cfg(test)]
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tokio::sync::Notify;
use tokio::task::JoinHandle;

use super::errors::ApiError;
use crate::gojson::Value;
use crate::store::{Record, SessionChange, Store};

/// Go's `subscriberBuffer`: how many live records may wait for one subscriber.
pub(crate) const SUBSCRIBER_BUFFER: usize = 128;

/// Go's page size for the replay (`store.Events(sid, after, 1000)`).
const REPLAY_PAGE: i64 = 1000;

/// The app's store: `None` once closed.
pub(crate) type SharedStore = Arc<Mutex<Option<Store>>>;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Runs `f` with the open store, or fails with Go's "store is closed".
pub(crate) fn with_store<T>(
    store: &SharedStore,
    f: impl FnOnce(&mut Store) -> Result<T, crate::store::StoreError>,
) -> Result<T, ApiError> {
    match lock(store).as_mut() {
        Some(store) => f(store).map_err(ApiError::from),
        None => Err(ApiError::Internal("store is closed".to_owned())),
    }
}

/// Where [`Hub::publish_with`] gets a player's state (Go: `Manager.snapshot`).
pub(crate) trait Snapshots {
    /// The player's state and its revision, when it changed since the last commit.
    fn take(&self, sid: &str) -> Option<(BTreeMap<String, Value>, i64)>;
    /// The snapshot of revision `rev` was journaled.
    fn committed(&self, sid: &str, rev: i64);
}

/// No player: nothing to snapshot.
struct NoSnapshots;

impl Snapshots for NoSnapshots {
    fn take(&self, _: &str) -> Option<(BTreeMap<String, Value>, i64)> {
        None
    }

    fn committed(&self, _: &str, _: i64) {}
}

/// Why [`Subscription::next`] returned no record.
#[derive(Debug)]
pub(crate) enum NextError {
    /// Go's `ErrSlowSubscriber`: the subscriber fell behind, or the app is closing.
    Slow,
    /// The journal couldn't be read.
    Store(ApiError),
}

impl fmt::Display for NextError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            // Go's ErrSlowSubscriber, word for word.
            Self::Slow => f.write_str("Subscriber fell behind; reconnect with last received seq"),
            Self::Store(err) => err.fmt(f),
        }
    }
}

/// One subscriber's live records (Go's `ch` and `slow`).
#[derive(Default)]
struct Queue {
    state: Mutex<QueueState>,
    notify: Notify,
    /// The subscription finished its replay (Go's `live`), for tests to wait on.
    live: AtomicBool,
}

#[derive(Default)]
struct QueueState {
    records: VecDeque<Arc<Record>>,
    /// Go's closed `slow` channel.
    dropped: bool,
}

impl Queue {
    /// Go's `select { case sub.ch <- rec: default: drop }`: false when the queue was
    /// full and the subscriber is now dropped.
    fn offer(&self, rec: &Arc<Record>) -> bool {
        let mut state = lock(&self.state);
        let kept = state.records.len() < SUBSCRIBER_BUFFER;
        if kept {
            state.records.push_back(Arc::clone(rec));
        } else {
            state.dropped = true;
        }
        drop(state);
        self.notify.notify_one();
        kept
    }

    /// Go's `drop`.
    fn drop_subscriber(&self) {
        lock(&self.state).dropped = true;
        self.notify.notify_one();
    }
}

#[derive(Default)]
struct HubState {
    closed: bool,
    next_id: u64,
    subs: HashMap<String, HashMap<u64, Arc<Queue>>>,
}

/// The subscribers of every session.
#[derive(Default)]
pub(crate) struct Hub {
    /// Go's `pubMu`: one publish at a time, so journal order is delivery order.
    publishing: Mutex<()>,
    state: Mutex<HubState>,
    /// How many journal pages subscriptions started to read.
    #[cfg(test)]
    page_reads: AtomicUsize,
}

impl Hub {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Go's `Publish` without a player: journals `event` and queues the record for each
    /// subscriber of `sid`, dropping those whose queue is full. It blocks.
    pub(crate) fn publish(
        &self,
        store: &SharedStore,
        sid: &str,
        event: &BTreeMap<String, Value>,
    ) -> Result<Record, ApiError> {
        self.publish_with(store, sid, event, &NoSnapshots)
    }

    /// Go's `Publish`: like [`Hub::publish`], with the player snapshot `snapshots` gives
    /// journaled in the same transaction. The snapshot is taken, and its revision
    /// committed, while this publish holds the publishing lock, as in Go.
    pub(crate) fn publish_with(
        &self,
        store: &SharedStore,
        sid: &str,
        event: &BTreeMap<String, Value>,
        snapshots: &dyn Snapshots,
    ) -> Result<Record, ApiError> {
        let _one = lock(&self.publishing);
        let snap = snapshots.take(sid);
        let state = snap.as_ref().map(|(state, _)| state);
        let rec = with_store(store, |store| store.append(sid, event, state))?;
        if let Some((_, rev)) = snap {
            snapshots.committed(sid, rev);
        }
        Ok(self.deliver(sid, rec))
    }

    /// Changes a session ([`Store::change_session`]) and delivers the event that says so. It
    /// blocks.
    pub(crate) fn publish_change(
        &self,
        store: &SharedStore,
        sid: &str,
        change: &SessionChange,
    ) -> Result<(), ApiError> {
        // As above: the order of the journal is the order of delivery.
        let _one = lock(&self.publishing);
        if let Some(rec) = with_store(store, |store| store.change_session(sid, change))? {
            self.deliver(sid, rec);
        }
        Ok(())
    }

    /// Deletes a session ([`Store::delete_session`]) and lets go of who follows it. It blocks.
    pub(crate) fn delete_session(&self, store: &SharedStore, sid: &str) -> Result<(), ApiError> {
        // No event of it is on its way while it goes.
        let _one = lock(&self.publishing);
        with_store(store, |store| store.delete_session(sid))?;
        if let Some(subs) = lock(&self.state).subs.remove(sid) {
            for queue in subs.values() {
                queue.drop_subscriber();
            }
        }
        Ok(())
    }

    /// Queues a journaled record for every subscriber; the publishing lock is held.
    fn deliver(&self, sid: &str, rec: Record) -> Record {
        let rec = Arc::new(rec);
        let mut state = lock(&self.state);
        if let Some(subs) = state.subs.get_mut(sid) {
            subs.retain(|_, queue| queue.offer(&rec));
        }
        drop(state);
        Arc::unwrap_or_clone(rec)
    }

    /// Go's `Subscribe`: follows `sid` after seq `after` (0 replays everything). It
    /// blocks. After [`Hub::close`] the subscription still replays, then is dropped.
    pub(crate) fn subscribe(
        self: &Arc<Self>,
        store: &SharedStore,
        sid: &str,
        after: i64,
    ) -> Result<Subscription, ApiError> {
        let latest = with_store(store, |store| {
            let latest = store.last_seq(sid)?;
            store.check_mirror(sid);
            Ok(latest)
        })?;
        if after < 0 || after > latest {
            return Err(ApiError::Request(
                "after must be a sequence between zero and the last stored event".to_owned(),
            ));
        }
        let queue = Arc::new(Queue::default());
        let mut state = lock(&self.state);
        let id = state.next_id;
        state.next_id += 1;
        if state.closed {
            queue.drop_subscriber();
        } else {
            state
                .subs
                .entry(sid.to_owned())
                .or_default()
                .insert(id, Arc::clone(&queue));
        }
        drop(state);
        Ok(Subscription {
            hub: Arc::clone(self),
            store: Arc::clone(store),
            sid: sid.to_owned(),
            id,
            after,
            queue,
            pending: VecDeque::new(),
            reading: None,
            live: false,
        })
    }

    /// The subscriber part of Go's `Manager.Close`: every subscriber is dropped and
    /// later ones are dropped at once.
    pub(crate) fn close(&self) {
        let mut state = lock(&self.state);
        state.closed = true;
        for (_, subs) in state.subs.drain() {
            for queue in subs.values() {
                queue.drop_subscriber();
            }
        }
    }

    /// How many subscribers `sid` has, for tests.
    #[cfg(test)]
    pub(crate) fn subscribers(&self, sid: &str) -> usize {
        lock(&self.state).subs.get(sid).map_or(0, HashMap::len)
    }

    /// How many subscribers of `sid` finished their replay, for tests.
    #[cfg(test)]
    pub(crate) fn live_subscribers(&self, sid: &str) -> usize {
        lock(&self.state).subs.get(sid).map_or(0, |subs| {
            subs.values()
                .filter(|queue| queue.live.load(Ordering::SeqCst))
                .count()
        })
    }

    /// How many journal pages subscriptions started to read, for tests.
    #[cfg(test)]
    pub(crate) fn page_reads(&self) -> usize {
        self.page_reads.load(Ordering::SeqCst)
    }
}

/// A journal page being read on a blocking thread.
type PageRead = JoinHandle<Result<Vec<Record>, ApiError>>;

/// Follows one session's journal: replay after a seq, then live records. Dropping it
/// unsubscribes (Go's `Subscription.Close`).
pub(crate) struct Subscription {
    hub: Arc<Hub>,
    store: SharedStore,
    sid: String,
    id: u64,
    after: i64,
    queue: Arc<Queue>,
    pending: VecDeque<Record>,
    /// The page read in progress. It outlives a cancelled [`Subscription::next`], so
    /// the next call resumes it rather than starting the same read again.
    reading: Option<PageRead>,
    live: bool,
}

impl fmt::Debug for Subscription {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Subscription")
            .field("sid", &self.sid)
            .field("after", &self.after)
            .field("live", &self.live)
            .finish_non_exhaustive()
    }
}

impl Subscription {
    /// Go's `Next`: the next record, or [`NextError::Slow`] once the subscriber fell
    /// behind (checked only when live, as in Go). Cancel-safe: dropping the future
    /// loses no record and wastes no read (a journal read in progress is kept and
    /// resumed by the next call).
    pub(crate) async fn next(&mut self) -> Result<Arc<Record>, NextError> {
        loop {
            if !self.live {
                if self.pending.is_empty() {
                    let page = self.page().await?;
                    if page.is_empty() {
                        self.live = true;
                        self.queue.live.store(true, Ordering::SeqCst);
                        continue;
                    }
                    self.pending = page.into();
                }
                if let Some(rec) = self.pending.pop_front() {
                    self.after = rec.seq;
                    return Ok(Arc::new(rec));
                }
                continue;
            }
            if let Some(found) = self.take_live() {
                return found;
            }
            self.queue.notify.notified().await;
        }
    }

    /// One replay page after `after`, read on a blocking thread: the read in progress,
    /// or a new one. `after` doesn't change while a read is in progress (`pending` is
    /// empty and the subscription is not live).
    async fn page(&mut self) -> Result<Vec<Record>, NextError> {
        let reading = self.reading.get_or_insert_with(|| {
            #[cfg(test)]
            self.hub.page_reads.fetch_add(1, Ordering::SeqCst);
            let store = Arc::clone(&self.store);
            let (sid, after) = (self.sid.clone(), self.after);
            tokio::task::spawn_blocking(move || {
                with_store(&store, |store| store.events(&sid, after, REPLAY_PAGE))
            })
        });
        // Cancelled here, the read stays in `self.reading`.
        let done = reading.await;
        self.reading = None;
        done.map_err(|err| {
            NextError::Store(ApiError::Internal(format!("blocking task failed: {err}")))
        })?
        .map_err(NextError::Store)
    }

    /// Whether the replay is over, for tests.
    #[cfg(test)]
    pub(crate) fn is_live(&self) -> bool {
        self.live
    }

    /// A queued record newer than `after`, `Slow`, or `None` to wait.
    fn take_live(&mut self) -> Option<Result<Arc<Record>, NextError>> {
        let mut state = lock(&self.queue.state);
        if state.dropped {
            return Some(Err(NextError::Slow));
        }
        while let Some(rec) = state.records.pop_front() {
            if rec.seq > self.after {
                self.after = rec.seq;
                return Some(Ok(rec));
            }
        }
        None
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        let mut state = lock(&self.hub.state);
        if let Some(subs) = state.subs.get_mut(&self.sid) {
            subs.remove(&self.id);
            if subs.is_empty() {
                state.subs.remove(&self.sid);
            }
        }
    }
}

#[cfg(test)]
#[path = "hub_tests.rs"]
mod tests;
