//! The subscriber hub, ported from Go's `internal/app/sessions_test.go` (the parts
//! that need no player; turns arrive in PR 3C).

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use super::*;
use crate::app::test_dir::{TestDir, add_session};
use crate::gojson::Value;

struct Fixture {
    hub: Arc<Hub>,
    store: SharedStore,
    sid: String,
    rt: tokio::runtime::Runtime,
    _dir: TestDir,
}

impl Fixture {
    fn new(name: &str) -> Self {
        let dir = TestDir::new(&format!("hub-{name}"));
        let store = Store::open(&dir.path().join("data")).unwrap();
        let sid = add_session(&store, &dir.path().join("project"));
        Self {
            hub: Arc::new(Hub::new()),
            store: Arc::new(Mutex::new(Some(store))),
            sid,
            rt: tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap(),
            _dir: dir,
        }
    }

    fn publish(&self, text: &str) -> Record {
        let event = BTreeMap::from([
            ("type".to_owned(), Value::String("text.delta".to_owned())),
            ("text".to_owned(), Value::String(text.to_owned())),
        ]);
        self.hub.publish(&self.store, &self.sid, &event).unwrap()
    }

    fn subscribe(&self, after: i64) -> Subscription {
        self.hub
            .subscribe(&self.store, &self.sid, after)
            .unwrap_or_else(|err| panic!("{err}"))
    }

    /// The next record, failing the test after 5 s.
    fn next(&self, sub: &mut Subscription) -> Result<Record, NextError> {
        self.rt.block_on(async {
            tokio::time::timeout(Duration::from_secs(5), sub.next())
                .await
                .expect("no record within 5 s")
                .map(Arc::unwrap_or_clone)
        })
    }

    /// Whether `next` waits for a live record: false if it returns something first.
    /// It waits until the replay is over (a slow journal read is not "waiting"),
    /// failing the test after 5 s.
    fn waits(&self, sub: &mut Subscription) -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        self.rt.block_on(async {
            loop {
                let next = tokio::time::timeout(Duration::from_millis(100), sub.next()).await;
                if next.is_ok() {
                    return false;
                }
                if sub.is_live() {
                    return true;
                }
                assert!(Instant::now() < deadline, "still replaying after 5 s");
            }
        })
    }
}

fn text(rec: &Record) -> String {
    let start = rec.payload.find(r#""text": ""#).unwrap() + 9;
    let end = rec.payload[start..].find('"').unwrap() + start;
    rec.payload[start..end].to_owned()
}

/// Opening a session repairs its transcript file, which a start leaves alone.
#[test]
fn subscribing_repairs_the_transcript() {
    let f = Fixture::new("repair");
    let rec = f.publish("a");
    let data = f._dir.path().join("data");
    let old = lock(&f.store).take().unwrap();
    let path = old.transcript_path(&f.sid);
    old.close().unwrap();
    std::fs::write(&path, "{partial").unwrap();
    *lock(&f.store) = Some(crate::store::tests::open_store(&data));
    let _sub = f.subscribe(0);
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        format!("{}\n", rec.payload)
    );
}

/// Go: `TestSessionSubscribeRejectsOffsetsBeyondJournal`.
#[test]
fn subscribe_rejects_offsets_beyond_journal() {
    let f = Fixture::new("offsets");
    let refused = |sid: &str, after| f.hub.subscribe(&f.store, sid, after).err();
    let beyond = "after must be a sequence between zero and the last stored event";
    assert_eq!(
        refused(&f.sid, 1),
        Some(ApiError::Request(beyond.to_owned()))
    );
    assert_eq!(
        refused(&f.sid, -1),
        Some(ApiError::Request(beyond.to_owned()))
    );
    assert_eq!(
        refused("missing", 0),
        Some(ApiError::NotFound("Unknown session".to_owned()))
    );
    f.publish("a");
    assert!(refused(&f.sid, 1).is_none());
    assert_eq!(
        refused(&f.sid, 2),
        Some(ApiError::Request(beyond.to_owned()))
    );
}

/// Go: `TestSessionDisconnectReconnectReplaysAndTurnContinues`, the replay part: a
/// subscriber that went away replays exactly what came after its last seq.
#[test]
fn reconnect_replays_after_the_last_seq() {
    let f = Fixture::new("reconnect");
    let mut sub = f.subscribe(0);
    let first = f.publish("first");
    assert_eq!(f.next(&mut sub).unwrap(), first);
    drop(sub); // the UI disappears
    f.publish("second");
    f.publish("third");
    let mut replay = f.subscribe(first.seq);
    let texts: Vec<_> = (0..2)
        .map(|_| text(&f.next(&mut replay).unwrap()))
        .collect();
    assert_eq!(texts, ["second", "third"]);
    assert!(f.waits(&mut replay));
    let live = f.publish("fourth");
    assert_eq!(f.next(&mut replay).unwrap(), live);
}

/// Replay reads the journal, then live records follow; a record that is both in the
/// journal and in the queue is sent once (Go's `rec.Seq > s.after`).
#[test]
fn records_published_during_replay_are_sent_once() {
    let f = Fixture::new("once");
    for i in 0..3 {
        f.publish(&format!("old{i}"));
    }
    let mut sub = f.subscribe(1);
    // Registered before the replay: these are in the journal and in the queue.
    f.publish("new0");
    f.publish("new1");
    let seqs: Vec<_> = (0..4).map(|_| f.next(&mut sub).unwrap().seq).collect();
    assert_eq!(seqs, [2, 3, 4, 5]);
    assert!(f.waits(&mut sub));
    assert_eq!(f.next_after_publish(&mut sub, "new2"), 6);
}

impl Fixture {
    fn next_after_publish(&self, sub: &mut Subscription, text: &str) -> i64 {
        self.publish(text);
        self.next(sub).unwrap().seq
    }
}

/// The replay pages through the journal 1000 records at a time.
#[test]
fn replay_crosses_store_pages() {
    let f = Fixture::new("pages");
    for i in 0..1003 {
        f.publish(&i.to_string());
    }
    let mut sub = f.subscribe(1);
    for want in 2..=1003 {
        assert_eq!(f.next(&mut sub).unwrap().seq, want);
    }
    assert!(f.waits(&mut sub));
}

/// Go: `TestSessionSlowSubscriberCannotStallTurnAndCanReplay`: publishing never
/// waits for a subscriber; one that falls 128 records behind is dropped, told so
/// before any record still queued, and can replay everything.
#[test]
fn slow_subscriber_cannot_stall_publishing_and_can_replay() {
    let f = Fixture::new("slow");
    let mut sub = f.subscribe(0);
    assert!(f.waits(&mut sub)); // now live
    f.publish("start");
    assert_eq!(text(&f.next(&mut sub).unwrap()), "start");
    for _ in 0..200 {
        f.publish("x");
    }
    assert!(matches!(f.next(&mut sub), Err(NextError::Slow)));
    assert!(matches!(f.next(&mut sub), Err(NextError::Slow)));
    let mut replay = f.subscribe(0);
    let mut count = 0;
    while count < 200 {
        if text(&f.next(&mut replay).unwrap()) == "x" {
            count += 1;
        }
    }
}

/// Go's queue holds `subscriberBuffer` (128) records: the 129th undelivered one drops
/// the subscriber.
#[test]
fn the_queue_holds_128_records() {
    let f = Fixture::new("buffer");
    let mut full = f.subscribe(0);
    let mut over = f.subscribe(0);
    assert!(f.waits(&mut full) && f.waits(&mut over));
    for i in 0..SUBSCRIBER_BUFFER {
        f.publish(&i.to_string());
    }
    // `over` misses one more record than `full` can hold.
    for want in 1..=SUBSCRIBER_BUFFER {
        assert_eq!(f.next(&mut full).unwrap().seq, i64::try_from(want).unwrap());
    }
    f.publish("129");
    assert!(matches!(f.next(&mut over), Err(NextError::Slow)));
    assert_eq!(f.next(&mut full).unwrap().seq, 129);
}

/// A cancelled `next` keeps its journal read for the next call (security review of PR
/// 3B): the events stream cancels `next` whenever a client message arrives first, so a
/// client that never pauses must neither stop the replay nor start the same read again
/// and again (each read holds the store's lock). Each call here is polled once and
/// dropped, as a busy client would.
#[test]
fn a_cancelled_next_resumes_its_journal_read() {
    let f = Fixture::new("cancelled");
    for i in 0..1003 {
        f.publish(&i.to_string());
    }
    let mut sub = f.subscribe(1);
    let mut seqs = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(20);
    f.rt.block_on(async {
        while seqs.len() < 1002 {
            assert!(
                Instant::now() < deadline,
                "the replay stalled at {}",
                seqs.len()
            );
            // Polled once, then dropped if it isn't ready.
            match tokio::time::timeout(Duration::ZERO, sub.next()).await {
                Ok(rec) => seqs.push(rec.unwrap().seq),
                Err(_) => tokio::task::yield_now().await,
            }
        }
    });
    assert_eq!(seqs, (2..=1003).collect::<Vec<_>>());
    assert!(f.waits(&mut sub));
    // Pages after 1 (1000 records), after 1001 (2) and after 1003 (none): three reads.
    assert_eq!(f.hub.page_reads(), 3);
}

/// Go's `Manager.Close`: subscribers are dropped. A subscription made after the close
/// still replays the journal (Go only checks `slow` when live), then is told to
/// reconnect.
#[test]
fn close_drops_subscribers() {
    let f = Fixture::new("close");
    f.publish("a");
    let mut live = f.subscribe(1);
    assert!(f.waits(&mut live));
    f.hub.close();
    assert!(matches!(f.next(&mut live), Err(NextError::Slow)));
    let mut late = f.subscribe(0);
    assert_eq!(text(&f.next(&mut late).unwrap()), "a");
    assert!(matches!(f.next(&mut late), Err(NextError::Slow)));
    // Publishing still journals; nobody receives it.
    assert_eq!(f.publish("b").seq, 2);
}

/// A dropped subscription leaves the hub (Go's `Subscription.Close`).
#[test]
fn a_dropped_subscription_is_removed() {
    let f = Fixture::new("dropped");
    let sub = f.subscribe(0);
    assert_eq!(f.hub.subscribers(&f.sid), 1);
    drop(sub);
    assert_eq!(f.hub.subscribers(&f.sid), 0);
    f.publish("nobody");
}

/// A closed store fails the replay with Go's "store is closed" (the handler then ends
/// the connection without a close frame).
#[test]
fn a_closed_store_fails_the_replay() {
    let f = Fixture::new("closed-store");
    f.publish("a");
    let mut sub = f.subscribe(0);
    let store = f.store.lock().unwrap().take().unwrap();
    store.close().unwrap();
    match f.next(&mut sub) {
        Err(NextError::Store(ApiError::Internal(msg))) => assert_eq!(msg, "store is closed"),
        other => panic!("{other:?}"),
    }
}
