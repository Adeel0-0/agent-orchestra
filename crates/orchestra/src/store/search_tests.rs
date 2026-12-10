//! Each test names the Go test in `internal/app` it matches; the others check Go's
//! rules measured with Go 1.27.2 (`unicode.SimpleFold`, `regexp`, `strings.Fields`).

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use super::*;
use crate::gojson::Value;
use crate::store::projects::tests::{Layout, text};

fn event(pairs: &[(&str, &str)]) -> BTreeMap<String, Value> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), text(v)))
        .collect()
}

fn search(store: &Store, pid: &str, q: &str) -> Result<SearchResult, StoreError> {
    store.search_sessions(pid, q.as_bytes(), &SearchStop::new())
}

fn hits(store: &Store, pid: &str, q: &str) -> Vec<SearchHit> {
    search(store, pid, q).unwrap().hits
}

/// Go: `TestSearchSessionsFindsTitlesPromptsAndAssistantText`.
#[test]
fn search_sessions_finds_titles_prompts_and_assistant_text() {
    let mut f = Layout::new("search-find");
    let pid = f.add_project().id;
    let a = f.session(&pid, "codex", &text("Refactor the parser"));
    let b = f.session(&pid, "claude", &Value::Null);
    let c = f.session(&pid, "claude", &Value::Null);
    for ev in [
        event(&[
            ("type", "message.user"),
            ("text", "Why does the login fail on Windows?"),
        ]),
        // The answer arrives in chunks; a match can span them.
        event(&[
            ("type", "text.delta"),
            ("text", "The token cache uses a POSIX pa"),
        ]),
        event(&[
            ("type", "text.delta"),
            ("text", "th separator, so it breaks."),
        ]),
        event(&[
            ("type", "tool.output"),
            ("id", "t1"),
            ("chunk", "secret-ish build log mentioning separator"),
        ]),
    ] {
        f.store().append(&b.id, &ev, None).unwrap();
    }
    let unrelated = event(&[("type", "message.user"), ("text", "unrelated")]);
    f.store().append(&c.id, &unrelated, None).unwrap();

    let store = f.store();
    let found = hits(store, &pid, "PARSER");
    assert_eq!(found.len(), 1);
    assert_eq!(
        (found[0].session_id.as_str(), found[0].place),
        (a.id.as_str(), "title")
    );
    let found = hits(store, &pid, "login fail");
    assert_eq!(found.len(), 1);
    assert_eq!(
        (found[0].session_id.as_str(), found[0].place),
        (b.id.as_str(), "prompt")
    );
    assert!(found[0].snippet.contains("login fail"));
    let found = hits(store, &pid, "posix path separator");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].place, "reply");
    assert!(
        hits(store, &pid, "build log").is_empty(),
        "tool output is not searched"
    );
    for bad in ["", " x ", &"a".repeat(201)] {
        assert!(
            matches!(
                search(store, &pid, bad),
                Err(StoreError::Request(QUERY_LENGTH))
            ),
            "query {bad:?} accepted"
        );
    }
    assert!(matches!(
        search(store, "missing", "parser"),
        Err(StoreError::NotFound("Unknown project"))
    ));
}

/// Go: `TestSearchIsBoundedSafeAndCancellable`.
#[test]
fn search_is_bounded_safe_and_cancellable() {
    let mut f = Layout::new("search-bounded");
    let pid = f.add_project().id;
    for _ in 0..3 {
        let s = f.session(&pid, "codex", &Value::Null);
        let ev = event(&[
            ("type", "text.delta"),
            (
                "text",
                "before \u{1b}[31mred\u{202e}evil\u{0} match-me after",
            ),
        ]);
        f.store().append(&s.id, &ev, None).unwrap();
    }
    let store = f.store();
    let res = search(store, &pid, "match-me").unwrap();
    assert_eq!((res.hits.len(), res.partial), (3, false));
    for c in res.hits[0].snippet.chars() {
        assert!(c >= ' ' && c != '\u{202e}', "control character {c:?}");
    }
    assert!(matches!(
        store.search_sessions(&pid, b"\xff\xfe", &SearchStop::new()),
        Err(StoreError::Request(QUERY_LENGTH))
    ));
    let cancelled = SearchStop::new();
    cancelled.cancel();
    assert!(matches!(
        store.search_sessions(&pid, b"match-me", &cancelled),
        Err(StoreError::Cancelled(_))
    ));
    // One event in total across sessions.
    let mut tight = SearchStop::new();
    tight.budget = 1;
    let res = store
        .search_sessions(&pid, b"nothing matches this", &tight)
        .unwrap();
    assert!(res.partial);
}

/// Past its time, a search returns what it found so far, marked partial, as Go does
/// when its context's deadline passes between sessions.
#[test]
fn a_search_past_its_time_is_partial() {
    let mut f = Layout::new("search-late");
    let pid = f.add_project().id;
    f.session(&pid, "codex", &text("match"));
    let mut late = SearchStop::new();
    late.deadline = Instant::now().checked_sub(Duration::from_secs(1)).unwrap();
    let res = f.store().search_sessions(&pid, b"match", &late).unwrap();
    assert!(res.partial);
    assert!(res.hits.is_empty());
}

/// A long reply and a query that almost matches everywhere: the matching itself stops
/// at the deadline (review M1), instead of running on after it. The answer is what was
/// found before the session being matched, marked partial.
#[test]
fn a_pathological_match_stops_at_the_deadline() {
    let mut f = Layout::new("search-slow-match");
    let pid = f.add_project().id;
    f.session(&pid, "codex", &Value::Null);
    let sessions = f.store().sessions(&pid).unwrap();
    let reply = "a".repeat(4 << 20);
    let query = format!("{}b", "a".repeat(199));
    // The texts come straight from memory, so the time goes to matching only: folding
    // 4 Mi characters alone takes longer than this in a debug build.
    let mut stop = SearchStop::new();
    stop.deadline = Instant::now() + Duration::from_millis(100);
    let started = Instant::now();
    let res = search_in::<StoreError>(&query, sessions, &stop, |_, _| {
        Ok((Vec::new(), vec![reply.clone()], 1))
    })
    .unwrap();
    let took = started.elapsed();
    assert!(res.partial, "the search ran to the end");
    assert!(res.hits.is_empty());
    assert!(took < Duration::from_secs(2), "took {took:?}");
}

/// Go stops after 50 hits.
#[test]
fn at_most_fifty_hits() {
    let mut f = Layout::new("search-fifty");
    let pid = f.add_project().id;
    for _ in 0..52 {
        f.session(&pid, "codex", &text("same title"));
    }
    let res = search(f.store(), &pid, "title").unwrap();
    assert_eq!((res.hits.len(), res.partial), (50, false));
}

/// Go trims the query with `strings.TrimSpace` and counts bytes, not characters.
#[test]
fn queries_are_trimmed_and_measured_in_bytes() {
    let mut f = Layout::new("search-query");
    let pid = f.add_project().id;
    f.session(&pid, "codex", &text("é title"));
    let store = f.store();
    assert_eq!(hits(store, &pid, "\u{3000} é \n").len(), 1, "é is 2 bytes");
    assert!(search(store, &pid, &"é".repeat(100)).is_ok());
    assert!(matches!(
        search(store, &pid, &format!("{}a", "é".repeat(100))),
        Err(StoreError::Request(QUERY_LENGTH))
    ));
    // Python's extra spaces (U+001C) are not Go's.
    assert!(matches!(
        search(store, &pid, "\u{1c}"),
        Err(StoreError::Request(QUERY_LENGTH))
    ));
}

/// Go's case folding is `unicode.SimpleFold` (measured on every character with Go
/// 1.27.2): `K` (Kelvin) and `k`, `ſ` and `s`, `ẞ` and `ß`, `ς` and `σ` match;
/// dotless `ı` and dotted `İ` match nothing else.
#[test]
fn case_folding_follows_go() {
    let same = [
        ('k', '\u{212a}'),
        ('K', '\u{212a}'),
        ('s', '\u{17f}'),
        ('\u{df}', '\u{1e9e}'),
        ('\u{3c2}', '\u{3a3}'),
        ('\u{3c3}', '\u{3c2}'),
        ('\u{390}', '\u{1fd3}'),
        ('\u{3b0}', '\u{1fe3}'),
        ('\u{fb05}', '\u{fb06}'),
        ('é', 'É'),
    ];
    for (a, b) in same {
        assert_eq!(fold_key(a), fold_key(b), "{a:?} {b:?}");
    }
    let different = [
        ('i', '\u{131}'),
        ('I', '\u{131}'),
        ('i', '\u{130}'),
        ('\u{277}', '\u{a7dd}'),
        ('\u{1df40}', '\u{1df41}'),
        ('s', 'ß'),
    ];
    for (a, b) in different {
        assert_ne!(fold_key(a), fold_key(b), "{a:?} {b:?}");
    }
    assert_eq!(find_folded("x \u{212a}elvin", "kelvin"), Some((2, 10)));
    assert_eq!(find_folded("ıI", "i"), Some((2, 3)));
    assert_eq!(find_folded("abc", "abd"), None);
    assert_eq!(find_folded("aab", "ab"), Some((1, 3)));
}

/// Go's `snippet`: 60 bytes each side, moved to character starts, one line, and `…`
/// where text was cut.
#[test]
fn snippets_are_cut_like_go() {
    let text = format!("{}MATCH{}", "a".repeat(100), "b".repeat(100));
    assert_eq!(
        snippet(&text, 100, 105),
        format!("…{}MATCH{}…", "a".repeat(60), "b".repeat(60))
    );
    let text = format!("{}aq", "é".repeat(50));
    assert_eq!(snippet(&text, 101, 102), format!("…{}aq", "é".repeat(30)));
    let text = format!("q{}", "é".repeat(50));
    assert_eq!(snippet(&text, 0, 1), format!("q{}…", "é".repeat(30)));
    assert_eq!(snippet("short q text", 6, 7), "short q text");
    assert_eq!(
        clean(" a\t\u{85}b\u{200e}c\u{7f}d\u{2066}\u{3000}e "),
        "a b c d e"
    );
    assert_eq!(clean("\u{1c}x"), "x", "U+001C is a control character");
}

/// Only events stored as `message.user` and `text.delta` count, read the way Go's
/// `json.Unmarshal` fills `struct{ Type, Text string }`.
#[test]
fn events_are_read_like_go() {
    let mut f = Layout::new("search-events");
    let pid = f.add_project().id;
    let s = f.session(&pid, "codex", &Value::Null);
    let other = f.session(&pid, "codex", &Value::Null);
    let raw = [
        // Upper-case names match Go's struct fields.
        (
            s.id.as_str(),
            r#"{"type": "message.user", "TEXT": "upper key"}"#,
        ),
        // A text that isn't a string skips the event.
        (
            s.id.as_str(),
            r#"{"type": "message.user", "text": 5, "x": "number text"}"#,
        ),
        // A null text is empty, not an error.
        (s.id.as_str(), r#"{"type": "message.user", "text": null}"#),
        // The compact spelling counts; a later "text" wins.
        (
            s.id.as_str(),
            r#"{"type":"text.delta","text":"first","Text":"second"}"#,
        ),
        // SQLite's LIKE ignores ASCII case, but the type must still be exact.
        (
            other.id.as_str(),
            r#"{"TYPE": "MESSAGE.USER", "text": "shouted"}"#,
        ),
    ];
    {
        let conn = f.store().connection();
        for (seq, (sid, payload)) in raw.iter().enumerate() {
            conn.execute(
                "INSERT INTO events VALUES (?,?,?)",
                rusqlite::params![sid, i64::try_from(seq).unwrap() + 1, payload],
            )
            .unwrap();
        }
    }
    let store = f.store();
    assert_eq!(hits(store, &pid, "upper key")[0].place, "prompt");
    assert!(hits(store, &pid, "number text").is_empty());
    assert!(hits(store, &pid, "first").is_empty());
    assert_eq!(hits(store, &pid, "second")[0].place, "reply");
    assert!(hits(store, &pid, "shouted").is_empty());
}

/// A stop shared with the request: dropping the request's guard cancels the search.
#[test]
fn a_dropped_guard_cancels() {
    let stop = SearchStop::new();
    let flag: Arc<AtomicBool> = stop.cancel_flag();
    drop(stop.guard());
    assert!(flag.load(std::sync::atomic::Ordering::SeqCst));
}
