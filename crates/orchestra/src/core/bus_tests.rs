//! Each test names the Go test in `internal/bus` (`bus_test.go`) it matches. Extra tests
//! check values printed by Go 1.27.2 on Windows.

use super::*;
use crate::gojson::Value;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;

static NEXT: AtomicUsize = AtomicUsize::new(0);

/// A new empty temporary folder, removed when the test ends.
pub(super) struct TempDir(pub(super) String);

impl TempDir {
    pub(super) fn new() -> Self {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("orchestra-bus-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(gopath::clean(Style::NATIVE, path.to_str().unwrap()))
    }

    pub(super) fn join(&self, name: &str) -> String {
        gopath::join(Style::NATIVE, &self.0, name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn payload(members: &[(&str, Value)]) -> Map {
    members
        .iter()
        .map(|(k, v)| ((*k).to_owned(), v.clone()))
        .collect()
}

fn append(path: &str, text: &str) {
    let mut f = fs::OpenOptions::new().append(true).open(path).unwrap();
    f.write_all(text.as_bytes()).unwrap();
}

/// Go: `TestEmitAndReadEvents`.
#[test]
fn emit_and_read_events() {
    let temp = TempDir::new();
    let b = EventBus::new(&temp.0).unwrap();
    let evt = b
        .emit(
            "AGENT_CLAIM",
            "claude",
            payload(&[("task_id", Value::String("T1".into()))]),
        )
        .unwrap();
    assert!(
        evt.event_id.starts_with("evt_")
            && evt.event_id.len() == 16
            && evt.event_id.to_lowercase() == evt.event_id,
        "bad event id {:?}",
        evt.event_id
    );
    let _ = b.emit("NOT_A_REAL_TYPE", "codex", Map::new());

    let events = b.read_events(0.0, 100);
    assert_eq!(events.len(), 2, "{events:?}");
    assert_eq!(
        events[0].payload.get("task_id"),
        Some(&Value::String("T1".into()))
    );
    assert_eq!(events[1].event_type, EventType::CustomEvent);
    let latest = b.latest().expect("no latest event");
    assert_eq!(latest.source_agent, "codex");
    let data = fs::read_to_string(&b.events_file).unwrap();
    assert!(
        data.ends_with("}\n") && !data.contains('\r'),
        "events must be \\n-terminated lines: {data:?}"
    );
}

/// Go: `TestReadFromLeavesHalfWrittenLineForNextRead`.
#[test]
fn read_from_leaves_half_written_line_for_next_read() {
    let temp = TempDir::new();
    let b = EventBus::new(&temp.0).unwrap();
    b.emit(
        "TASK_PROGRESS",
        "claude",
        payload(&[("n", Value::Number(1.0))]),
    )
    .unwrap();
    let (events, offset) = b.read_from(0).unwrap();
    assert_eq!(events.len(), 1, "first read: {events:?}");

    append(
        &b.events_file,
        r#"{"event_id": "evt_000000000002", "event_type": "TASK_PROGRESS", "source_agent": "codex", "payload": {"n": 2}, "timestamp": 1.0"#,
    );
    let (events, next) = b.read_from(offset).unwrap();
    assert!(
        events.is_empty() && next == offset,
        "half-written line was consumed: {events:?} next={next} offset={offset}"
    );

    append(&b.events_file, "}\n");
    let (events, _) = b.read_from(offset).unwrap();
    assert_eq!(events.len(), 1, "completed line not read: {events:?}");
    assert_eq!(events[0].payload.get("n"), Some(&Value::Number(2.0)));
}

/// Go: `TestReadFromAcceptsCRLFAndRestartsAfterTruncation`.
#[test]
fn read_from_accepts_crlf_and_restarts_after_truncation() {
    let temp = TempDir::new();
    let b = EventBus::new(&temp.0).unwrap();
    // What Python writes on Windows (text mode turns \n into \r\n).
    let crlf = "{\"event_id\": \"evt_aaaaaaaaaaaa\", \"event_type\": \"HANDOFF_REQUEST\", \"source_agent\": \"claude\", \"payload\": {}, \"timestamp\": 5.5}\r\n";
    fs::write(&b.events_file, format!("{crlf}{crlf}")).unwrap();
    let (events, offset) = b.read_from(0).unwrap();
    assert_eq!(events.len(), 2, "CRLF lines not parsed: {events:?}");
    assert_eq!(events[0].event_type, EventType::HandoffRequest);
    assert_eq!(events[0].timestamp, 5.5);
    fs::write(&b.events_file, crlf).unwrap(); // rotated: smaller than our offset
    let (events, _) = b.read_from(offset).unwrap();
    assert_eq!(
        events.len(),
        1,
        "did not restart after truncation: {events:?}"
    );
}

/// Go: `TestBadLinesAreSkipped`.
#[test]
fn bad_lines_are_skipped() {
    let temp = TempDir::new();
    let b = EventBus::new(&temp.0).unwrap();
    fs::write(
        &b.events_file,
        "garbage\n{\"payload\": 3}\n{\"event_type\": \"GIT_SYNCED\"}\n",
    )
    .unwrap();
    let (events, _) = b.read_from(0).unwrap();
    assert_eq!(events.len(), 1, "got {events:?}");
    assert_eq!(events[0].event_type, EventType::GitSynced);
    assert_eq!(events[0].source_agent, "unknown");
}

/// Go 1.27.2: the line Go appends and mirrors to `latest_event.json`, with Python's
/// separators, `\u` escapes and the payload's keys sorted.
#[test]
fn emitted_line_matches_go_s_text() {
    let temp = TempDir::new();
    let b = EventBus::new(&temp.join("deep/x")).unwrap();
    let evt = b
        .emit(
            "TASK_PROGRESS",
            "cl\u{e9}",
            payload(&[
                ("z", Value::Number(1.0)),
                ("a", Value::String("\u{2028}x".into())),
                ("n", Value::Null),
                (
                    "list",
                    Value::Array(vec![Value::Number(1.5), Value::Bool(true)]),
                ),
            ]),
        )
        .unwrap();
    let mut ts = String::new();
    crate::gojson::encode_number(evt.timestamp, &mut ts).unwrap();
    let want = format!(
        "{{\"event_id\": \"{}\", \"event_type\": \"TASK_PROGRESS\", \"source_agent\": \"cl\\u00e9\", \"payload\": {{\"a\": \"\\u2028x\", \"list\": [1.5, true], \"n\": null, \"z\": 1}}, \"timestamp\": {ts}}}\n",
        evt.event_id
    );
    assert_eq!(fs::read_to_string(&b.events_file).unwrap(), want);
    assert_eq!(fs::read_to_string(&b.latest_event).unwrap(), want);
    assert!(
        fs::read_dir(&b.dir).unwrap().all(|e| !e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .ends_with(".tmp")),
        "a temporary file was left behind"
    );
}

/// Go 1.27.2: `bytes.TrimSpace` drops Unicode spaces (NBSP, U+3000, NEL) around a line,
/// but not a byte that isn't valid UTF-8. Two of these three lines are read; 92 bytes.
#[test]
fn lines_are_trimmed_like_go_s_trim_space() {
    let temp = TempDir::new();
    let b = EventBus::new(&temp.0).unwrap();
    let mut data = Vec::new();
    data.extend_from_slice("\u{a0}{\"event_type\":\"GIT_SYNCED\"}\u{3000}\n".as_bytes());
    data.extend_from_slice("\u{85}{\"event_type\":\"GIT_SYNCED\"}\n".as_bytes());
    data.extend_from_slice(b"\xc2{\"event_type\":\"GIT_SYNCED\"}\n");
    fs::write(&b.events_file, &data).unwrap();
    let (events, offset) = b.read_from(0).unwrap();
    assert_eq!((events.len(), offset), (2, 92));

    for (input, want) in [
        (&b" \t\r\n\x0b\x0cx \x0b"[..], &b"x"[..]),
        (b"", b""),
        (b"   ", b""),
        ("\u{2000}a b\u{205f}".as_bytes(), b"a b"),
        (b"\xe3\x80x", b"\xe3\x80x"),
        (b"x\xe3\x80", b"x\xe3\x80"),
        ("\u{feff}x".as_bytes(), "\u{feff}x".as_bytes()),
    ] {
        assert_eq!(trim_space(input), want, "{input:?}");
    }
}

/// Go 1.27.2: a negative offset fails with `readat <file>: negative offset`, unless the
/// file is missing, which gives no events and offset 0.
#[test]
fn a_negative_offset_fails_like_go() {
    let temp = TempDir::new();
    let b = EventBus::new(&temp.0).unwrap();
    fs::write(&b.events_file, "{\"timestamp\": 1}\n").unwrap();
    let err = b.read_from(-1).unwrap_err();
    assert_eq!(
        err.to_string(),
        format!("readat {}: negative offset", b.events_file)
    );
    fs::remove_file(&b.events_file).unwrap();
    let (events, offset) = b.read_from(-1).unwrap();
    assert!(events.is_empty());
    assert_eq!(offset, 0);
    assert_eq!(b.end_offset(), 0);
}

/// Go 1.27.2: `ReadEvents` filters by timestamp and keeps the newest `limit`; a negative
/// limit keeps all. `Latest` falls back to the log.
#[test]
fn read_events_limits_and_latest_falls_back_to_the_log() {
    let temp = TempDir::new();
    let b = EventBus::new(&temp.0).unwrap();
    assert!(b.read_events(0.0, -1).is_empty());
    assert!(b.latest().is_none());
    fs::write(
        &b.events_file,
        "{\"timestamp\":1}\n{\"timestamp\":2}\n{\"timestamp\":3}\n",
    )
    .unwrap();
    assert_eq!(b.read_events(2.0, -1).len(), 2);
    assert_eq!(b.read_events(0.0, 0).len(), 0);
    assert_eq!(b.read_events(0.0, 2)[0].timestamp, 2.0);
    assert_eq!(b.latest().unwrap().timestamp, 3.0);
    fs::write(&b.latest_event, " {\"timestamp\":7}\r\n").unwrap();
    assert_eq!(b.latest().unwrap().timestamp, 7.0);
    fs::write(&b.latest_event, "nope").unwrap();
    assert_eq!(b.latest().unwrap().timestamp, 3.0);
}

/// Go 1.27.2: `NewEventBus` returns `MkdirAll`'s error, which names the folder.
#[test]
fn new_event_bus_reports_mkdir_errors_like_go() {
    let temp = TempDir::new();
    let file = temp.join("writer.lock");
    fs::write(&file, "x").unwrap();
    let err = EventBus::new(&gopath::join(Style::NATIVE, &file, "sub")).unwrap_err();
    let text = err.to_string();
    assert!(text.starts_with(&format!("mkdir {file}: ")), "{text}");
    if cfg!(windows) {
        assert_eq!(
            text,
            format!("mkdir {file}: The system cannot find the path specified.")
        );
    }
}

/// Go's `Stream`: events written before the call are skipped unless `from_start`; new
/// events arrive in order; a stop ends it with `Ok` after the current poll.
#[test]
fn stream_delivers_new_events_until_stopped() {
    let temp = TempDir::new();
    let b = EventBus::new(&temp.0).unwrap();
    b.emit("TASK_PROGRESS", "old", Map::new()).unwrap();

    let stop = StopSignal::new();
    let (sent, got) = mpsc::channel();
    let reader = {
        let b = b.clone();
        let stop = stop.clone();
        std::thread::spawn(move || {
            b.stream(&stop, Duration::from_millis(20), false, |evt| {
                sent.send(evt.source_agent).unwrap();
            })
        })
    };
    // Wait until the stream has read its starting offset.
    std::thread::sleep(Duration::from_millis(200));
    b.emit("TASK_PROGRESS", "new1", Map::new()).unwrap();
    b.emit("TASK_PROGRESS", "new2", Map::new()).unwrap();
    let first = got.recv_timeout(Duration::from_secs(5)).unwrap();
    let second = got.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!((first.as_str(), second.as_str()), ("new1", "new2"));
    stop.stop();
    reader.join().unwrap().unwrap();
    assert!(got.try_recv().is_err(), "an old event was delivered");

    // from_start: everything, then a stop that was already given ends it after one read.
    let mut all = Vec::new();
    let stopped = StopSignal::new();
    stopped.stop();
    b.stream(&stopped, Duration::from_secs(60), true, |evt| {
        all.push(evt.source_agent)
    })
    .unwrap();
    assert_eq!(all, ["old", "new1", "new2"]);
}

/// Go's `Stream` returns `ReadFrom`'s error. A folder in place of `events.jsonl` has a
/// size on Linux and macOS but can't be read (Windows reports size 0, so nothing is read).
#[cfg(unix)]
#[test]
fn stream_returns_read_errors() {
    let temp = TempDir::new();
    let b = EventBus::new(&temp.0).unwrap();
    fs::create_dir(&b.events_file).unwrap();
    if b.end_offset() == 0 {
        return;
    }
    let stop = StopSignal::new();
    let err = b
        .stream(&stop, Duration::from_millis(10), true, |_| {})
        .unwrap_err();
    assert!(
        err.to_string()
            .starts_with(&format!("read {}: ", b.events_file)),
        "{err}"
    );
}

/// Go's `os.Remove` on Windows reads the attributes of a link itself
/// (`GetFileAttributes` doesn't follow links), so a read-only link to a writable file is
/// made writable and deleted, and its target stays. Skipped without the symlink
/// privilege.
#[cfg(windows)]
#[test]
fn go_remove_deletes_a_read_only_link_itself() {
    let temp = TempDir::new();
    let target = temp.join("target.txt");
    let link = temp.join("link.txt");
    fs::write(&target, "keep").unwrap();
    if let Err(err) = std::os::windows::fs::symlink_file(&target, &link) {
        eprintln!("skipped: symlinks need a privilege here: {err}");
        return;
    }
    // `attrib /L` marks the link itself, not its target.
    let status = std::process::Command::new("attrib")
        .args(["+R", "/L", &link])
        .status()
        .unwrap();
    assert!(status.success(), "attrib failed");
    assert!(
        fs::symlink_metadata(&link)
            .unwrap()
            .permissions()
            .readonly()
    );
    assert!(!fs::metadata(&target).unwrap().permissions().readonly());

    go_remove(&link).unwrap();
    assert!(
        fs::symlink_metadata(&link).is_err(),
        "the link is still there"
    );
    assert_eq!(fs::read_to_string(&target).unwrap(), "keep");
}
