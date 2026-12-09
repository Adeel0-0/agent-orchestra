//! Tests with no Go counterpart that compare details with values measured from Go
//! 1.27.2: the status report, the cursor file, the active-writer line and the
//! debounce.

use super::*;

/// No Go test: the status report has Go's keys in Go's order (`orchestra status --json`).
#[test]
fn status_value_has_gos_shape() {
    let st = Status {
        state: State::IdleClean,
        is_locked: false,
        active_lock: None,
        git: None,
        latest_event: None,
    };
    assert_eq!(
        pyjson::marshal_indent(&st.to_value()).unwrap(),
        "{\n  \"state\": \"IDLE_CLEAN\",\n  \"is_locked\": false,\n  \"active_lock\": null,\n  \"git\": null,\n  \"latest_event\": null\n}"
    );
    let st = Status {
        state: State::WriterActive,
        is_locked: true,
        active_lock: Some(Map::from([
            ("b".to_owned(), Value::Number(1.5)),
            ("a".to_owned(), text("x")),
        ])),
        git: Some(GitInfo {
            branch: "main".to_owned(),
            head_sha: "abc1234".to_owned(),
            is_clean: false,
            changed_count: 2,
        }),
        latest_event: Some(AgentEvent {
            event_id: "evt_1".to_owned(),
            event_type: EventType::AgentClaim,
            source_agent: "claude".to_owned(),
            payload: Map::new(),
            timestamp: 1.25,
        }),
    };
    assert_eq!(
        pyjson::marshal(&st.to_value()).unwrap(),
        "{\"state\": \"WRITER_ACTIVE\", \"is_locked\": true, \"active_lock\": {\"a\": \"x\", \"b\": 1.5}, \
         \"git\": {\"branch\": \"main\", \"head_sha\": \"abc1234\", \"is_clean\": false, \"changed_count\": 2}, \
         \"latest_event\": {\"event_id\": \"evt_1\", \"event_type\": \"AGENT_CLAIM\", \"source_agent\": \"claude\", \
         \"payload\": {}, \"timestamp\": 1.25}}"
    );
}

/// No Go test: `GetStatus` on a repository reads the lock and git.
#[test]
fn get_status_reads_lock_and_git() {
    let _serial = serial();
    let f = new_repo();
    let d = f.daemon(LOCK_HELD);
    std::fs::write(f.repo.join("wip.py"), "x = 1\n").unwrap();
    claim(&d.locks, &d.bus, "T", "claude", "s", 1800, false).unwrap();
    let st = d.get_status();
    assert_eq!(st.state, State::IdleClean);
    assert!(st.is_locked);
    assert_eq!(
        st.active_lock.and_then(|l| l.get("agent_id").cloned()),
        Some(text("claude"))
    );
    let g = st.git.unwrap();
    assert_eq!(g.branch, "main");
    assert!(!g.is_clean);
    assert_eq!(g.changed_count, 1);
    assert_eq!(
        st.latest_event.map(|e| e.event_type),
        Some(EventType::AgentClaim)
    );
}

/// No Go test: `daemon_cursor.json` is read the way Go's `json.Unmarshal` into
/// `struct{ Offset *float64 }` reads it, then turned into an offset by Go's
/// `cursorOffset` (PR #41) with the log's end at `i64::MAX`, so only the offset's own
/// rules apply. Every expected value was printed by Go 1.27.2 on Windows (amd64); `None`
/// is "start at the end of the log".
#[test]
fn cursor_file_is_read_like_go() {
    let read = |data: &[u8]| cursor::parse(data).and_then(|f| cursor::offset(f, i64::MAX));
    let cases: &[(&str, Option<i64>)] = &[
        (r#"{"offset": 12}"#, Some(12)),
        (r#"{"offset": 12.9}"#, Some(12)),
        (r#"{"offset": -3.5}"#, None),
        (r#"{"offset": -0.5}"#, Some(0)),
        (r#"{"OFFSET": 7}"#, Some(7)),
        ("{\"off\u{17f}et\": 7}", Some(7)),
        (r#"{"OffSet": 3}"#, Some(3)),
        (r#"{"offset": 1, "OFFSET": 2}"#, Some(2)),
        (r#"{"OFFSET": 2, "offset": 1}"#, Some(1)),
        (r#"{"offset":3,"offset":4}"#, Some(4)),
        (r#"{"offset": null}"#, None),
        (r#"{"offset": 5, "offset": null}"#, None),
        (r#"{"offset": 5, "OFFSET": null}"#, None),
        (r#"{"offset": "5"}"#, None),
        (r#"{"offset": 5, "offset": "x"}"#, None),
        (r#"{"offset": "x", "offset": 5}"#, None),
        (r#"{"offset": true}"#, None),
        (r#"{"Offset": {"a":1}}"#, None),
        (r#"{"offset": 5, "x": [1,2,{"a":3}]}"#, Some(5)),
        (r#"{"offset": 5, "a": 1, "a": "x"}"#, Some(5)),
        (r#"{"offset": 1e400}"#, None),
        (r#"{"offset": 5, "other": 1e400}"#, Some(5)),
        (r#"{"offset": 1e300}"#, None),
        (r#"{"offset": -1e300}"#, None),
        (r#"{"offset": 9223372036854775807}"#, None),
        (
            r#"{"offset": 9.2233720368547748e18}"#,
            Some(9_223_372_036_854_774_784),
        ),
        (r#"{"offset": -9.3e18}"#, None),
        (r#"{"offset": -9223372036854775808}"#, None),
        (r#"{"offset": -9.2233720368547748e18}"#, None),
        (r#"{"offset": 1e19}"#, None),
        (
            r#"{"offset": 9007199254740993}"#,
            Some(9_007_199_254_740_992),
        ),
        (r#"{"offset": -0}"#, Some(0)),
        (r#"{"off_set": 3}"#, None),
        (r#"{}"#, None),
        ("  {\"offset\": 3}  ", Some(3)),
        ("null", None),
        ("[1]", None),
        ("\"x\"", None),
        ("3", None),
        ("", None),
        (r#"{"offset": 5} x"#, None),
        ("\u{feff}{\"offset\": 3}", None),
    ];
    for (input, want) in cases {
        assert_eq!(read(input.as_bytes()), *want, "{input:?}");
    }
    let raw: &[(&[u8], Option<i64>)] = &[
        (b"{\"offset\": 3, \"a\": \"\xff\"}", Some(3)),
        (b"{\"offset\": 3, \"\xff\": 1}", Some(3)),
    ];
    for (input, want) in raw {
        assert_eq!(read(input), *want, "{input:?}");
    }
}

/// No Go test: Go's `cursorOffset` against a log that ends at byte 12: an offset up to
/// the end is kept, one past it is not. The values for 12.9, the two large numbers,
/// -0.5 and -0 were printed by Go 1.27.2; the others follow directly from its code.
#[test]
fn cursor_offset_stays_within_the_log() {
    let cases: &[(f64, Option<i64>)] = &[
        (0.0, Some(0)),
        (12.0, Some(12)),
        (12.9, Some(12)),
        (13.0, None),
        (9_223_372_036_854_774_784.0, None),
        (9_007_199_254_740_993.0, None),
        (-0.5, Some(0)),
        (-0.0, Some(0)),
        (-1.0, None),
    ];
    for (f, want) in cases {
        assert_eq!(cursor::offset(*f, 12), *want, "{f}");
    }
}

/// No Go test: `SaveCursor` writes Go's exact text and leaves no temporary file.
#[test]
fn save_cursor_writes_gos_text() {
    let _serial = serial();
    let f = new_repo();
    let d = f.daemon(LOCK_HELD);
    d.bus.emit("AGENT_CLAIM", "x", Map::new()).unwrap();
    let d = f.daemon(LOCK_HELD);
    d.save_cursor().unwrap();
    let dir = Path::new(&d.dir);
    let saved = std::fs::read_to_string(dir.join("daemon_cursor.json")).unwrap();
    assert_eq!(saved, format!("{{\"offset\": {}}}", d.bus.end_offset()));
    assert!(!dir.join("daemon_cursor.tmp").exists());
}

/// No Go test: the active-writer line is found as Go's
/// `(?m)-\s+\*\*Active writer:\*\*\s*(.+)$` finds it, then trimmed. Expected values were
/// printed by Go 1.27.2.
#[test]
fn active_writer_line_matches_gos_regexp() {
    let cases: &[(&str, Option<&str>)] = &[
        (
            "- **Active writer:** claude, auth work\r\n",
            Some("claude, auth work"),
        ),
        ("- **Active writer:** none\n", Some("none")),
        ("-  **Active writer:**\n\n  codex  \n", Some("codex")),
        ("- **Active writer:**   \n", Some("")),
        ("- **Active writer:**   ", Some("")),
        ("- **Active writer:**", None),
        ("- **Active writer:**\n", None),
        ("- **Active writer:** \n\n", Some("")),
        ("-\n**Active writer:** x", Some("x")),
        ("x- **Active writer:** a\n- **Active writer:** b", Some("a")),
        ("-- **Active writer:** a", Some("a")),
        ("- - **Active writer:** a", Some("a")),
        ("-**Active writer:** a", None),
        ("- **Active writer:**\t\r\n", Some("")),
        ("- **Active writer:** None yet", Some("None yet")),
        ("- **Active writer:** \u{a0}x\u{a0}", Some("x")),
        (
            "- **Active writer:**\n- **Active writer:** b",
            Some("- **Active writer:** b"),
        ),
        ("- **active writer:** a", None),
        ("- **Active writer:** a\rb\n", Some("a\rb")),
        ("- **Active writer:** \u{fffd}ab", Some("\u{fffd}ab")),
        ("- x\n- **Active writer:** later", Some("later")),
    ];
    for (input, want) in cases {
        assert_eq!(
            coordination::active_writer(input).as_deref(),
            *want,
            "{input:?}"
        );
    }
}

/// No Go test: what Go does with the writer it found (printed by Go 1.27.2): a writer
/// starting with "none" in any case releases; the agent is the part before the first
/// comma, trimmed.
#[test]
fn writer_text_is_split_like_go() {
    assert!(coordination::is_none("None yet"));
    assert!(coordination::is_none("NONE"));
    assert!(coordination::is_none("nonexistent"));
    assert!(!coordination::is_none("non"));
    assert!(!coordination::is_none("\u{130}none"));
    assert!(!coordination::is_none(""));
    assert_eq!(coordination::agent_of(",x"), "");
    assert_eq!(coordination::agent_of("claude, auth work"), "claude");
    assert_eq!(coordination::agent_of(" a b ,c,d"), "a b");
}

/// No Go test: Go's `time.Duration(ms) * time.Millisecond`, which wraps on overflow
/// (a zero or negative timer fires at once).
#[test]
fn debounce_converts_like_go() {
    assert_eq!(debounce(400), Duration::from_millis(400));
    assert_eq!(debounce(0), Duration::ZERO);
    assert_eq!(debounce(-5), Duration::ZERO);
    // 1e13 ms is 1e19 ns, past i64: Go's product wraps to a negative duration.
    assert_eq!(debounce(10_000_000_000_000), Duration::ZERO);
    assert_eq!(
        debounce(9_223_372_036_854),
        Duration::from_nanos(9_223_372_036_854_000_000)
    );
}
