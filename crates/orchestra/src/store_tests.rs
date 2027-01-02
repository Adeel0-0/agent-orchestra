//! Each test names the Go test in `internal/app` it matches. Go's tests make projects
//! and sessions with `AddProject` and `CreateSession`, which aren't ported yet, so these
//! insert the same rows directly.

use super::*;
use std::time::Duration;

/// How long a test waits for a just-closed store's lock to be free again.
const REOPEN_WAIT: Duration = Duration::from_secs(5);

/// Opens the store at `data`, trying again while the folder still reads as owned.
///
/// Tests run in parallel, and some start child processes (`mkfifo`). Once on macOS
/// CI, a store closed by one test was refused when it reopened right away while
/// another test was starting a child; the reopen alone failed. A lock the store
/// really keeps would still fail here after [`REOPEN_WAIT`]. The test of the lock
/// itself (`second_server_on_same_data_dir_is_refused`) never retries.
pub(crate) fn open_store(data: &Path) -> Store {
    let deadline = std::time::Instant::now() + REOPEN_WAIT;
    loop {
        match Store::open(data) {
            Ok(store) => return store,
            Err(StoreError::Owned) if std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(err) => panic!("opening the store failed: {err:?}"),
        }
    }
}

/// A temporary data folder that is removed when the test ends.
struct Fixture {
    root: PathBuf,
    data: PathBuf,
    store: Option<Store>,
}

impl Fixture {
    fn new(name: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("orchestra-store-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let data = root.join("data");
        let store = Some(open_store(&data));
        Self { root, data, store }
    }

    fn store(&mut self) -> &mut Store {
        self.store.as_mut().unwrap()
    }

    /// Closes the store and opens the folder again, as a restarted server would.
    fn reopen(&mut self) {
        self.store.take().unwrap().close().unwrap();
        self.store = Some(open_store(&self.data));
    }

    /// An idle "codex" session in a new project, with the columns `CreateSession` sets.
    fn session(&mut self) -> String {
        let project = self.root.join("project");
        fs::create_dir_all(&project).unwrap();
        // Session ids are lowercase hex, as `CreateSession` makes them (`RandomHex`).
        let (pid, sid) = (format!("p{:031}", 1), format!("{:032x}", 1));
        let conn = self.store().connection();
        conn.execute(
            "INSERT INTO projects VALUES (?,?,?,?)",
            params![pid, project.to_string_lossy(), "project", now()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO sessions VALUES (?,?,?,?,?,?,?,?,?,?,?,?)",
            params![
                sid,
                pid,
                "codex",
                None::<String>,
                "New session",
                None::<String>,
                None::<String>,
                "idle",
                now(),
                now(),
                "edit",
                None::<String>
            ],
        )
        .unwrap();
        sid
    }

    /// Another session like `from`, last updated at time 0.
    fn copy_session(&mut self, from: &str, sid: &str, worktree: Option<&str>, status: &str) {
        self.store()
            .connection()
            .execute(
                "INSERT INTO sessions SELECT ?,project_id,player,model,title,?,backend_session_id,?,created,0,permission,base_commit FROM sessions WHERE id=?",
                params![sid, worktree, status, from],
            )
            .unwrap();
    }

    fn status(&mut self, sid: &str) -> String {
        self.store().session(sid).unwrap().status
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        drop(self.store.take());
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn event(pairs: &[(&str, &str)]) -> BTreeMap<String, Value> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), Value::String((*v).to_owned())))
        .collect()
}

fn field(payload: &str, key: &str) -> Option<String> {
    match gojson::decode(payload.as_bytes()) {
        Ok(Value::Object(ref members)) => match members.get(key) {
            Some(Value::String(text)) => Some(text.clone()),
            _ => None,
        },
        _ => None,
    }
}

/// Go: `TestStoreEventsStateAndReplayOffsetAreDurable`.
#[test]
fn events_state_and_replay_offset_are_durable() {
    let mut f = Fixture::new("durable");
    let sid = f.session();
    let state = |text: &str| {
        BTreeMap::from([(
            "history".to_owned(),
            Value::Array(vec![Value::String(text.to_owned())]),
        )])
    };
    let s = f.store();
    let first = s
        .append(
            &sid,
            &event(&[("type", "text.delta"), ("text", "a")]),
            Some(&state("one")),
        )
        .unwrap();
    let second = s
        .append(
            &sid,
            &event(&[("type", "text.delta"), ("text", "b")]),
            Some(&state("two")),
        )
        .unwrap();
    assert_eq!((first.seq, second.seq), (1, 2));
    let after = s.events(&sid, 1, 1000).unwrap();
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].payload, second.payload);
    assert_eq!(after[0].kind, "text.delta");
    assert_eq!(
        s.player_state(&sid).unwrap(),
        Some(Value::Object(state("two")))
    );
    let data = fs::read_to_string(s.transcript_path(&sid)).unwrap();
    let texts: Vec<_> = data.lines().map(|line| field(line, "text")).collect();
    assert_eq!(texts, [Some("a".to_owned()), Some("b".to_owned())]);
    // Python's json.dumps layout: type first, ", " / ": " separators, then seq and
    // timestamp.
    assert!(
        first
            .payload
            .starts_with(r#"{"type": "text.delta", "text": "a", "seq": 1, "timestamp": "#),
        "{}",
        first.payload
    );
}

/// Go's `LastSeq` (used by `Manager.Subscribe`, PR 3B): 0 for an empty journal, the
/// highest seq after appends, kept after a restart, and "Unknown session" first.
#[test]
fn last_seq_follows_the_journal_and_survives_reopen() {
    let mut f = Fixture::new("last-seq");
    let sid = f.session();
    assert_eq!(f.store().last_seq(&sid).unwrap(), 0);
    for text in ["a", "b", "c"] {
        f.store()
            .append(
                &sid,
                &event(&[("type", "text.delta"), ("text", text)]),
                None,
            )
            .unwrap();
    }
    assert_eq!(f.store().last_seq(&sid).unwrap(), 3);
    f.reopen();
    assert_eq!(f.store().last_seq(&sid).unwrap(), 3);
    match f.store().last_seq("missing") {
        Err(StoreError::NotFound(msg)) => assert_eq!(msg, "Unknown session"),
        other => panic!("{other:?}"),
    }
}

/// Go: `TestStorePartialTranscriptMirrorIsRepairedFromJournal`.
#[test]
fn partial_transcript_mirror_is_repaired_from_journal() {
    let mut f = Fixture::new("repair");
    let sid = f.session();
    let path = f.store().transcript_path(&sid);
    f.store()
        .append(
            &sid,
            &event(&[("type", "text.delta"), ("text", "durable")]),
            None,
        )
        .unwrap();
    f.store.take().unwrap().close().unwrap();
    fs::write(&path, "{partial").unwrap();
    f.store = Some(open_store(&f.data));
    f.store().check_mirror(&sid);
    let data = fs::read_to_string(&path).unwrap();
    assert_eq!(field(data.trim_end(), "text").as_deref(), Some("durable"));
    assert!(!path.with_extension("tmp").exists());
}

/// Rust only: a start looks at the transcripts of the sessions that were running, and at no
/// others: with many long conversations that took long. The others wait until they are used.
#[test]
fn a_start_repairs_only_what_was_running() {
    for (status, repaired) in [
        ("running", true),
        ("waiting_permission", true),
        ("cancelling", true),
        ("idle", false),
        ("interrupted", false),
        ("merged", false),
    ] {
        let mut f = Fixture::new("repair-running");
        let sid = f.session();
        f.store().append(&sid, &text_event("one"), None).unwrap();
        f.store().update_session_status(&sid, status).unwrap();
        let path = f.store().transcript_path(&sid);
        fs::write(&path, "{partial").unwrap();
        f.reopen();
        assert_eq!(mirrors_the_journal(&mut f, &sid), repaired, "{status}");
    }
}

/// Whether the transcript file holds exactly what the journal does.
fn mirrors_the_journal(f: &mut Fixture, sid: &str) -> bool {
    let events = f.store().events(sid, 0, 1000).unwrap();
    let journal: String = events.iter().map(|e| format!("{}\n", e.payload)).collect();
    fs::read_to_string(f.store().transcript_path(sid)).is_ok_and(|mirror| mirror == journal)
}

/// Rust only: a damaged or missing transcript is whole again after the next event, too, not
/// only after the session was opened.
#[test]
fn a_new_event_repairs_the_transcript_first() {
    for damaged in [Some("{partial"), None] {
        let mut f = Fixture::new("repair-append");
        let sid = f.session();
        f.store().append(&sid, &text_event("one"), None).unwrap();
        let path = f.store().transcript_path(&sid);
        match damaged {
            Some(text) => fs::write(&path, text).unwrap(),
            None => fs::remove_file(&path).unwrap(),
        }
        f.reopen();
        f.store().append(&sid, &text_event("two"), None).unwrap();
        assert!(mirrors_the_journal(&mut f, &sid), "{damaged:?}");
        assert!(f.store().take_warnings().is_empty());
    }
}

/// Rust only: a transcript that can't be repaired is said, and the session still works.
#[test]
fn a_transcript_that_cannot_be_repaired_is_only_a_warning() {
    let mut f = Fixture::new("repair-fails");
    let sid = f.session();
    let path = f.store().transcript_path(&sid);
    fs::create_dir(&path).unwrap();
    fs::write(path.join("in the way"), "x").unwrap();
    f.store().check_mirror(&sid);
    let warnings = f.store().take_warnings();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0].starts_with(&format!(
            "orchestra app: transcript repair failed for session {sid}: "
        )),
        "{warnings:?}"
    );
    f.store().append(&sid, &text_event("x"), None).unwrap();
    assert_eq!(f.store().events(&sid, 0, 10).unwrap().len(), 1);
    // Nor does it keep the app from starting after a crash.
    f.store().update_session_status(&sid, "running").unwrap();
    f.reopen();
    assert_eq!(f.status(&sid), "interrupted");
}

/// Go: `TestStoreStartupKeepsCompleteTranscriptFileUntouched`.
#[test]
fn startup_keeps_complete_transcript_file_untouched() {
    let mut f = Fixture::new("untouched");
    let sid = f.session();
    f.store()
        .append(
            &sid,
            &event(&[("type", "text.delta"), ("text", "keep ü")]),
            None,
        )
        .unwrap();
    let path = f.store().transcript_path(&sid);
    let old = SystemTime::now() - Duration::from_secs(3600);
    let old = UNIX_EPOCH + Duration::from_secs(old.duration_since(UNIX_EPOCH).unwrap().as_secs());
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(old)
        .unwrap();
    f.reopen();
    f.store().check_mirror(&sid);
    assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), old);
}

/// Go: `TestStoreRestartMarksRunningSessionInterruptedOnce`.
#[test]
fn restart_marks_running_session_interrupted_once() {
    let mut f = Fixture::new("interrupted");
    let sid = f.session();
    f.store().update_session_status(&sid, "running").unwrap();
    f.reopen();
    assert_eq!(f.status(&sid), "interrupted");
    let events = f.store().events(&sid, 0, 1000).unwrap();
    let last = events.last().unwrap();
    assert_eq!(
        field(&last.payload, "stop_reason").as_deref(),
        Some("interrupted")
    );
    assert!(
        last.payload.starts_with(
            r#"{"type": "turn.completed", "stop_reason": "interrupted", "seq": 1, "timestamp": "#
        ),
        "{}",
        last.payload
    );
    f.reopen();
    assert_eq!(f.store().events(&sid, 0, 1000).unwrap().len(), 1);
}

/// Go: `TestStoreTerminalEventAndStatusAreAtomicAcrossRestart`.
#[test]
fn terminal_event_and_status_are_atomic_across_restart() {
    let mut f = Fixture::new("atomic");
    let sid = f.session();
    f.store().update_session_status(&sid, "running").unwrap();
    f.store()
        .append(
            &sid,
            &event(&[("type", "turn.completed"), ("stop_reason", "end_turn")]),
            None,
        )
        .unwrap();
    f.reopen();
    assert_eq!(f.status(&sid), "idle");
    let events = f.store().events(&sid, 0, 1000).unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(
        field(&events[0].payload, "stop_reason").as_deref(),
        Some("end_turn")
    );
}

/// Go: `TestStoreSecondServerOnSameDataDirIsRefused`.
#[test]
fn second_server_on_same_data_dir_is_refused() {
    let mut f = Fixture::new("second");
    let err = Store::open(&f.data).unwrap_err();
    assert!(matches!(err, StoreError::Owned), "{err:?}");
    assert_eq!(
        err.to_string(),
        "Another Orchestra server owns this data directory."
    );
    f.store.take().unwrap().close().unwrap();
    // Closing released the OS lock.
    open_store(&f.data).close().unwrap();
    f.store = Some(open_store(&f.data));
}

/// Go: `TestEveryTurnEndingStaysBlockedUntilCleanupIsSaved`, all 4 cases.
#[test]
fn every_turn_ending_stays_blocked_until_cleanup_is_saved() {
    for reason in ["end_turn", "error", "cancelled", "something new"] {
        let mut f = Fixture::new(&format!("ending-{}", reason.replace(' ', "-")));
        let sid = f.session();
        f.store()
            .append(
                &sid,
                &event(&[("type", "message.user"), ("text", "hi")]),
                None,
            )
            .unwrap();
        f.store()
            .append(
                &sid,
                &event(&[("type", "turn.completed"), ("stop_reason", reason)]),
                None,
            )
            .unwrap();
        f.reopen();
        f.reopen(); // the block must also survive a second restart
        let blocked = f.store().blocked_sessions().unwrap();
        assert_eq!(blocked.len(), 1, "{reason}");
        assert_eq!(blocked[0].session.id, sid, "{reason}");
        assert_eq!(f.status(&sid), "cleanup_failed", "{reason}");
    }
}

/// Go: the store part of `TestPendingCleanupNeverReopensAClosedSession` (both cases).
/// The confirmation through the session manager is in `app/manager/recovery_tests.rs`;
/// here `end_turn` with the same status confirms it, as the manager does.
#[test]
fn pending_cleanup_never_reopens_a_closed_session() {
    for status in ["merged", "discarded"] {
        let mut f = Fixture::new(&format!("closed-{status}"));
        let sid = f.session();
        f.store()
            .append(
                &sid,
                &event(&[("type", "message.user"), ("text", "hi")]),
                None,
            )
            .unwrap();
        f.store().update_session_status(&sid, status).unwrap();
        f.reopen();
        assert_eq!(f.status(&sid), status);
        assert!(
            f.store().blocked(&sid).unwrap(),
            "{status}: the record was removed"
        );
        f.store().end_turn(&sid, status, true).unwrap();
        assert_eq!(f.status(&sid), status);
        assert!(!f.store().blocked(&sid).unwrap(), "{status}: still blocked");
    }
}

/// `end_turn` keeps the record unless cleanup was confirmed, and `begin_cleanup` adds
/// one without changing the status (Go: `EndTurn` and `BeginCleanup`, used by the
/// cleanup tests in `cleanup_recovery_test.go`).
#[test]
fn only_a_clean_end_removes_the_cleanup_record() {
    let mut f = Fixture::new("records");
    let sid = f.session();
    assert!(!f.store().blocked(&sid).unwrap());
    f.store().begin_cleanup(&sid).unwrap();
    f.store().begin_cleanup(&sid).unwrap();
    assert_eq!(f.status(&sid), "idle");
    assert!(f.store().blocked(&sid).unwrap());
    f.store().end_turn(&sid, "idle", false).unwrap();
    assert!(f.store().blocked(&sid).unwrap());
    f.store().end_turn(&sid, "idle", true).unwrap();
    assert!(!f.store().blocked(&sid).unwrap());
    assert!(f.store().begin_cleanup("unknown").is_err());
}

/// Go: `EndCleanup` removes only this session's record and keeps the status, also when
/// the status alone still blocks the session.
#[test]
fn end_cleanup_removes_the_record_and_keeps_the_status() {
    let mut f = Fixture::new("end-cleanup");
    let sid = f.session();
    f.store().begin_cleanup(&sid).unwrap();
    f.store().end_cleanup("unknown").unwrap();
    assert!(f.store().blocked(&sid).unwrap());
    f.store().end_cleanup(&sid).unwrap();
    f.store().end_cleanup(&sid).unwrap();
    assert!(!f.store().blocked(&sid).unwrap());
    assert_eq!(f.status(&sid), "idle");
    f.store().end_turn(&sid, "cleanup_failed", false).unwrap();
    f.store().end_cleanup(&sid).unwrap();
    assert_eq!(f.status(&sid), "cleanup_failed");
    assert!(f.store().blocked(&sid).unwrap());
}

/// Go: `EndCleanup` and `EndTurn` unblock one session, never another one.
#[test]
fn ending_one_cleanup_keeps_the_others() {
    let mut f = Fixture::new("other-cleanup");
    let sid = f.session();
    for other in ["second", "third"] {
        f.copy_session(&sid, other, None, "idle");
        f.store().begin_cleanup(other).unwrap();
    }
    f.store().begin_cleanup(&sid).unwrap();
    f.store().end_cleanup(&sid).unwrap();
    assert!(f.store().blocked("second").unwrap());
    f.store().end_turn("second", "idle", true).unwrap();
    assert!(!f.store().blocked("second").unwrap());
    assert!(f.store().blocked("third").unwrap());
}

/// Go: `CloseSessionsIn` closes the open sessions of one worktree, and never changes a
/// session that is already merged or discarded.
#[test]
fn close_sessions_in_closes_only_open_sessions_of_the_worktree() {
    let mut f = Fixture::new("close-sessions");
    let first = f.session();
    f.copy_session(&first, "open", Some("/wt/a"), "idle");
    f.copy_session(&first, "failed", Some("/wt/a"), "cleanup_failed");
    f.copy_session(&first, "merged", Some("/wt/a"), "merged");
    f.copy_session(&first, "elsewhere", Some("/wt/b"), "idle");
    f.copy_session(&first, "plain", None, "idle");
    f.store().close_sessions_in("/wt/a", "discarded").unwrap();
    for (sid, want, changed) in [
        ("open", "discarded", true),
        ("failed", "discarded", true),
        ("merged", "merged", false),
        ("elsewhere", "idle", false),
        ("plain", "idle", false),
    ] {
        let session = f.store().session(sid).unwrap();
        assert_eq!(session.status, want, "{sid}");
        assert_eq!(session.updated > 0.0, changed, "{sid}");
    }
}

/// Go: `Append` records the backend session id only for a non-empty string, and an
/// unknown stop reason or a missing one is an error status.
#[test]
fn events_that_change_a_session() {
    let mut f = Fixture::new("changes");
    let sid = f.session();
    let s = f.store();
    s.append(
        &sid,
        &event(&[("type", "session.started"), ("backend_session_id", "")]),
        None,
    )
    .unwrap();
    assert_eq!(s.session(&sid).unwrap().backend_session_id, None);
    s.append(
        &sid,
        &event(&[("type", "session.started"), ("backend_session_id", "b-1")]),
        None,
    )
    .unwrap();
    assert_eq!(
        s.session(&sid).unwrap().backend_session_id.as_deref(),
        Some("b-1")
    );
    s.append(&sid, &event(&[("type", "turn.completed")]), None)
        .unwrap();
    assert_eq!(s.session(&sid).unwrap().status, "error");
    let record = s
        .append(&sid, &event(&[("seq", "x"), ("timestamp", "y")]), None)
        .unwrap();
    assert_eq!(record.kind, "");
    assert!(
        record.payload.starts_with(r#"{"seq": 4, "timestamp": "#),
        "{}",
        record.payload
    );
    assert!(matches!(
        s.append("missing", &event(&[("type", "notice")]), None),
        Err(StoreError::NotFound("Unknown session"))
    ));
}

/// Go: `interruptRuns` marks running runs interrupted and a cut-short Keep done.
#[test]
fn restart_interrupts_running_runs() {
    let mut f = Fixture::new("runs");
    f.session();
    for (id, status) in [("r1", "running"), ("r2", "keeping"), ("r3", "done")] {
        f.store()
            .connection()
            .execute(
                "INSERT INTO runs VALUES (?,?,?,?,?,?,?)",
                params![id, format!("p{:031}", 1), "race", status, "{}", 1.0, 1.0],
            )
            .unwrap();
    }
    f.reopen();
    let mut stmt = f
        .store()
        .connection()
        .prepare("SELECT status, updated > 1 FROM runs ORDER BY id")
        .unwrap();
    let rows: Vec<(String, bool)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        rows,
        [
            ("interrupted".to_owned(), true),
            ("done".to_owned(), true),
            ("done".to_owned(), false)
        ]
    );
}

/// Opening runs Go's PRAGMAs: WAL journal and foreign keys on.
#[test]
fn opening_uses_go_s_pragmas() {
    let mut f = Fixture::new("pragmas");
    let conn = f.store().connection();
    let mode: String = conn
        .query_row("PRAGMA journal_mode", [], |r| r.get(0))
        .unwrap();
    let keys: i64 = conn
        .query_row("PRAGMA foreign_keys", [], |r| r.get(0))
        .unwrap();
    let timeout: i64 = conn
        .query_row("PRAGMA busy_timeout", [], |r| r.get(0))
        .unwrap();
    assert_eq!((mode.as_str(), keys, timeout), ("wal", 1, 5000));
    assert!(f.data.join("sessions").is_dir());
    assert!(f.data.join("server.lock").is_file());
}

/// A player snapshot nested almost as deep as Go allows is saved and read back on a
/// thread with Windows' default 1 MB stack: nothing in the store recurses per level.
#[test]
fn a_deeply_nested_player_state_needs_no_deep_stack() {
    let mut f = Fixture::new("deep-state");
    let sid = f.session();
    let mut store = f.store.take().unwrap();
    let worker = std::thread::Builder::new()
        .stack_size(1 << 20)
        .spawn(move || {
            // The object is level 1, so 9998 arrays make 9999 levels, inside Go's 10000.
            let mut inner = Value::Null;
            for _ in 0..9998 {
                inner = Value::Array(vec![inner]);
            }
            let state = BTreeMap::from([("history".to_owned(), inner)]);
            store
                .append(&sid, &event(&[("type", "text.delta")]), Some(&state))
                .unwrap();
            let mut want = String::new();
            gojson::encode_object(&state, &mut want).unwrap();
            drop(state);
            let saved = store.player_state(&sid).unwrap().unwrap();
            let mut got = String::new();
            gojson::encode(&saved, &mut got).unwrap();
            drop(saved);
            assert!(got == want, "the snapshot changed");
            store
        })
        .unwrap();
    f.store = Some(worker.join().unwrap());
}

/// Go's `PlayerState` returns its JSON error for a snapshot that isn't an object; it is
/// not a request error. The texts for the wrong kinds are Go 1.27.2's.
#[test]
fn a_corrupt_player_state_is_reported_like_go() {
    let mut f = Fixture::new("corrupt-state");
    let sid = f.session();
    let cases = [
        (
            "[1]",
            Some("json: cannot unmarshal array into Go value of type map[string]interface {}"),
        ),
        (
            "\"x\"",
            Some("json: cannot unmarshal string into Go value of type map[string]interface {}"),
        ),
        (
            "1",
            Some("json: cannot unmarshal number into Go value of type map[string]interface {}"),
        ),
        (
            "true",
            Some("json: cannot unmarshal bool into Go value of type map[string]interface {}"),
        ),
        (
            "[1e400]",
            Some("json: cannot unmarshal array into Go value of type map[string]interface {}"),
        ),
        ("{bad", None),
        ("{\"a\":1e400}", None),
    ];
    for (payload, want) in cases {
        f.store()
            .connection()
            .execute(
                "INSERT INTO player_states VALUES (?,?) ON CONFLICT(session_id) DO UPDATE SET payload=excluded.payload",
                params![sid, payload],
            )
            .unwrap();
        let err = f.store().player_state(&sid).unwrap_err();
        assert!(matches!(err, StoreError::Corrupt(_)), "{payload}: {err:?}");
        if let Some(want) = want {
            assert_eq!(err.to_string(), want, "{payload}");
        }
    }
    f.store()
        .connection()
        .execute("UPDATE player_states SET payload='null'", [])
        .unwrap();
    assert_eq!(f.store().player_state(&sid).unwrap(), None);
}

/// Go reads an event's type into `struct{ Type string }` (see `gojson::type_field`).
#[test]
fn an_event_s_type_is_read_like_go() {
    let mut f = Fixture::new("event-type");
    let sid = f.session();
    let payloads = [
        (r#"{"TYPE": "a", "type": 1}"#, "a"),
        (r#"{"type": "a", "Type": "b"}"#, "b"),
        (r#"{"type": "a", "x": 1e400}"#, "a"),
        (r#"{"type": "a", "x": }"#, ""),
    ];
    for (seq, (payload, _)) in payloads.iter().enumerate() {
        f.store()
            .connection()
            .execute(
                "INSERT INTO events VALUES (?,?,?)",
                params![sid, i64::try_from(seq).unwrap() + 1, payload],
            )
            .unwrap();
    }
    let kinds: Vec<_> = f
        .store()
        .events(&sid, 0, 1000)
        .unwrap()
        .into_iter()
        .map(|r| r.kind)
        .collect();
    let want: Vec<_> = payloads
        .iter()
        .map(|(_, kind)| (*kind).to_owned())
        .collect();
    assert_eq!(kinds, want);
}

/// Mirror warnings are capped at `MAX_WARNINGS`, keeping the newest.
#[test]
fn only_the_newest_warnings_are_kept() {
    let mut f = Fixture::new("warnings");
    let sid = f.session();
    let other = format!("{:032x}", 2);
    f.store()
        .connection()
        .execute(
            "INSERT INTO sessions SELECT ?,project_id,player,model,title,worktree,backend_session_id,status,created,updated,permission,base_commit FROM sessions WHERE id=?",
            params![other, sid],
        )
        .unwrap();
    // A folder where the mirror should be makes every mirror write fail.
    for id in [&sid, &other] {
        f.store().check_mirror(id);
        let path = f.store().transcript_path(id);
        let _ = fs::remove_file(&path);
        fs::create_dir(&path).unwrap();
    }
    for _ in 0..MAX_WARNINGS {
        f.store()
            .append(&sid, &event(&[("type", "notice")]), None)
            .unwrap();
    }
    f.store()
        .append(&other, &event(&[("type", "notice")]), None)
        .unwrap();
    let warnings = f.store().take_warnings();
    assert_eq!(warnings.len(), MAX_WARNINGS);
    assert!(
        warnings[MAX_WARNINGS - 1].ends_with(&other),
        "{:?}",
        warnings.last()
    );
    assert_eq!(
        warnings.iter().filter(|w| w.ends_with(&sid)).count(),
        MAX_WARNINGS - 1
    );
    assert!(f.store().take_warnings().is_empty());
}

/// Writes a session row with a chosen id straight into the database, the way a damaged
/// or edited database would hold one (Go: `plantSessionRow`).
fn plant_session_row(f: &mut Fixture, sid: &str) {
    let pid: String = f
        .store()
        .connection()
        .query_row("SELECT id FROM projects LIMIT 1", [], |r| r.get(0))
        .unwrap();
    f.store()
        .connection()
        .execute(
            "INSERT INTO sessions VALUES (?,?,?,?,?,?,?,?,?,?,?,?)",
            params![
                sid,
                pid,
                "codex",
                None::<String>,
                "planted",
                None::<String>,
                None::<String>,
                "idle",
                1.0,
                1.0,
                "edit",
                None::<String>
            ],
        )
        .unwrap();
}

/// Plants `link` pointing at the file `target`; false where symlinks need a privilege
/// (Go: `symlinkOrSkip`).
fn symlink_or_skip(target: &Path, link: &Path) -> bool {
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(target, link);
    #[cfg(windows)]
    let made = std::os::windows::fs::symlink_file(target, link);
    if made.is_err() {
        eprintln!("skipped: creating symlinks requires permission on this machine");
    }
    made.is_ok()
}

fn text_event(text: &str) -> BTreeMap<String, Value> {
    event(&[("type", "text.delta"), ("text", text)])
}

/// Go: `TestTranscriptSessionIDMustBeAPlainName`.
#[test]
fn transcript_session_id_must_be_a_plain_name() {
    for sid in ["0123456789abcdef0123456789abcdef", "a", "deadbeef"] {
        assert!(plain_session_id(sid), "{sid:?}");
    }
    for sid in [
        "", ".", "..", "../x", "..\\x", "a/b", "a\\b", "a:b", "ABCDEF", "a.b", "a b", "a\0b",
        "con", "x\n", "abcdeg",
    ] {
        assert!(!plain_session_id(sid), "{sid:?}");
    }
}

/// Go: `TestStoreStartupSkipsSessionIDThatLeavesTranscriptFolder`.
#[test]
fn startup_skips_session_id_that_leaves_transcript_folder() {
    let mut f = Fixture::new("skip-startup");
    f.session();
    plant_session_row(&mut f, "../escaped");
    f.reopen();
    f.store().check_mirror("../escaped");
    for name in ["escaped.jsonl", "escaped.tmp"] {
        assert!(
            fs::symlink_metadata(f.data.join(name)).is_err(),
            "{name} was written outside the sessions folder"
        );
    }
    f.store().session("../escaped").unwrap();
    let warnings = f.store().take_warnings();
    assert_eq!(
        warnings,
        [
            "orchestra app: transcript repair skipped for session id \"../escaped\", which is not a plain name"
        ]
    );
}

/// Go: `TestStoreAppendDoesNotFollowHardlinkedTranscript`.
#[test]
fn append_does_not_follow_hardlinked_transcript() {
    let mut f = Fixture::new("hardlink");
    let sid = f.session();
    let victim = f.root.join("victim.txt");
    fs::write(&victim, "keep").unwrap();
    let path = f.store().transcript_path(&sid);
    f.store().check_mirror(&sid); // else the append repairs it first
    let _ = fs::remove_file(&path);
    if let Err(err) = fs::hard_link(&victim, &path) {
        eprintln!("skipped: hard links unavailable: {err}");
        return;
    }
    f.store().append(&sid, &text_event("x"), None).unwrap();
    assert_eq!(fs::read_to_string(&victim).unwrap(), "keep");
}

/// Go: `TestStoreAppendDoesNotMirrorOutsideTranscriptFolder`.
#[test]
fn append_does_not_mirror_outside_transcript_folder() {
    let mut f = Fixture::new("skip-append");
    f.session();
    plant_session_row(&mut f, "../escaped");
    f.store()
        .append("../escaped", &text_event("x"), None)
        .unwrap();
    assert!(fs::symlink_metadata(f.data.join("escaped.jsonl")).is_err());
    assert_eq!(
        f.store().take_warnings(),
        [
            "orchestra app: transcript mirror skipped for a session id that is not a plain name; durable journal retained"
        ]
    );
}

/// Go: `TestStoreRepairDoesNotFollowPlantedTempSymlink`.
#[test]
fn repair_does_not_follow_planted_temp_symlink() {
    let mut f = Fixture::new("temp-link");
    let sid = f.session();
    f.store()
        .append(&sid, &text_event("durable"), None)
        .unwrap();
    f.store.take().unwrap().close().unwrap();
    let victim = f.root.join("victim.txt");
    fs::write(&victim, "keep").unwrap();
    let sessions = f.data.join("sessions");
    if !symlink_or_skip(&victim, &sessions.join(format!("{sid}.tmp"))) {
        return;
    }
    let path = sessions.join(format!("{sid}.jsonl"));
    fs::write(&path, "{partial").unwrap();
    f.store = Some(open_store(&f.data));
    f.store().check_mirror(&sid);
    assert_eq!(fs::read_to_string(&victim).unwrap(), "keep");
    assert!(fs::read_to_string(&path).unwrap().contains("\"durable\""));
}

/// Go: `TestStoreAppendDoesNotFollowPlantedTranscriptSymlink`.
#[test]
fn append_does_not_follow_planted_transcript_symlink() {
    let mut f = Fixture::new("mirror-link");
    let sid = f.session();
    let victim = f.root.join("victim.txt");
    fs::write(&victim, "keep").unwrap();
    let path = f.store().transcript_path(&sid);
    f.store().check_mirror(&sid); // else the append repairs it first
    let _ = fs::remove_file(&path);
    if !symlink_or_skip(&victim, &path) {
        return;
    }
    f.store().append(&sid, &text_event("x"), None).unwrap();
    assert_eq!(fs::read_to_string(&victim).unwrap(), "keep");
    // Opening it after the next start replaces the link with a real file rebuilt from the journal.
    f.reopen();
    f.store().check_mirror(&sid);
    assert!(fs::symlink_metadata(&path).unwrap().is_file());
    assert_eq!(fs::read_to_string(&victim).unwrap(), "keep");
}

/// Go: `TestStoreRepairReplacesSymlinkEvenWhenTargetSizeMatches`.
#[test]
fn repair_replaces_symlink_even_when_target_size_matches() {
    let mut f = Fixture::new("same-size-link");
    let sid = f.session();
    f.store().append(&sid, &text_event("same"), None).unwrap();
    let path = f.store().transcript_path(&sid);
    let data = fs::read(&path).unwrap();
    f.store.take().unwrap().close().unwrap();
    let victim = f.root.join("victim.txt");
    fs::write(&victim, data).unwrap();
    fs::remove_file(&path).unwrap();
    if !symlink_or_skip(&victim, &path) {
        return;
    }
    f.store = Some(open_store(&f.data));
    f.store().check_mirror(&sid);
    assert!(fs::symlink_metadata(&path).unwrap().is_file());
}

/// Go: `TestStoreAppendDoesNotBlockOnPlantedTranscriptFIFO` (Linux and macOS).
#[cfg(unix)]
#[test]
fn append_does_not_block_on_planted_transcript_fifo() {
    let mut f = Fixture::new("fifo");
    let sid = f.session();
    let path = f.store().transcript_path(&sid);
    f.store().check_mirror(&sid); // else the append repairs it first
    let _ = fs::remove_file(&path);
    let made = std::process::Command::new("mkfifo")
        .arg(&path)
        .status()
        .is_ok_and(|status| status.success());
    if !made {
        eprintln!("skipped: mkfifo failed");
        return;
    }
    let mut store = f.store.take().unwrap();
    let (done, finished) = std::sync::mpsc::channel();
    let writer = std::thread::spawn(move || {
        let result = store.append(&sid, &text_event("x"), None).map(|_| ());
        let _ = done.send(result.is_ok());
        store
    });
    match finished.recv_timeout(Duration::from_secs(10)) {
        Ok(ok) => assert!(ok, "journal write failed"),
        Err(_) => panic!("append blocked on a FIFO at the transcript path"),
    }
    f.store = Some(writer.join().unwrap());
}

/// Go's `os.Remove` also removes an empty folder (or, on Windows, a junction) planted
/// at `<sid>.tmp`, so repair goes on and the store opens.
#[test]
fn repair_removes_a_folder_planted_at_the_temp_name() {
    let mut f = Fixture::new("temp-folder");
    let sid = f.session();
    f.store()
        .append(&sid, &text_event("durable"), None)
        .unwrap();
    f.store.take().unwrap().close().unwrap();
    let sessions = f.data.join("sessions");
    fs::create_dir(sessions.join(format!("{sid}.tmp"))).unwrap();
    let path = sessions.join(format!("{sid}.jsonl"));
    fs::write(&path, "{partial").unwrap();
    f.store = Some(open_store(&f.data));
    f.store().check_mirror(&sid);
    assert!(fs::read_to_string(&path).unwrap().contains("\"durable\""));
}

/// As above, with a junction to a folder that must survive (Windows).
#[cfg(windows)]
#[test]
fn repair_removes_a_junction_planted_at_the_temp_name() {
    let mut f = Fixture::new("temp-junction");
    let sid = f.session();
    f.store()
        .append(&sid, &text_event("durable"), None)
        .unwrap();
    f.store.take().unwrap().close().unwrap();
    let victim = f.root.join("victim");
    fs::create_dir(&victim).unwrap();
    fs::write(victim.join("keep.txt"), "keep").unwrap();
    let sessions = f.data.join("sessions");
    let made = std::process::Command::new("cmd")
        .args(["/d", "/c", "mklink", "/J"])
        .arg(sessions.join(format!("{sid}.tmp")))
        .arg(&victim)
        .output()
        .is_ok_and(|out| out.status.success());
    assert!(made, "mklink /J failed");
    let path = sessions.join(format!("{sid}.jsonl"));
    fs::write(&path, "{partial").unwrap();
    f.store = Some(open_store(&f.data));
    f.store().check_mirror(&sid);
    assert!(fs::read_to_string(&path).unwrap().contains("\"durable\""));
    assert_eq!(fs::read_to_string(victim.join("keep.txt")).unwrap(), "keep");
}
