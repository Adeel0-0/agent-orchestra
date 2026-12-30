use std::sync::atomic::{AtomicUsize, Ordering};

use super::super::tests::{Fixture, Reply};
use super::*;

fn offered(id: &str) -> OfferedModel {
    OfferedModel {
        id: id.to_owned(),
        name: format!("Model {id}"),
        ..OfferedModel::default()
    }
}

/// An app whose agents answer as `ask` says, and how often they were asked.
fn fixture(
    name: &str,
    ask: impl Fn(&str, usize, &Context) -> Result<Vec<OfferedModel>, String> + Send + Sync + 'static,
) -> (Fixture, Arc<AtomicUsize>) {
    let count = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&count);
    let f = Fixture::new(name, |c| {
        c.agent_options = Some(Arc::new(move |player, _folder, stop| {
            let nth = counted.fetch_add(1, Ordering::SeqCst) + 1;
            ask(player, nth, stop)
        }));
    });
    (f, count)
}

fn options(f: &Fixture, target: &str) -> Reply {
    f.get(&format!("/api/players/{target}"), &[])
}

#[test]
fn an_offer_is_answered_as_agreed() {
    let (f, _) = fixture("options-json", |player, _, _| {
        assert_eq!(player, "codex");
        Ok(vec![
            OfferedModel {
                id: "opus".to_owned(),
                name: "Opus <5>".to_owned(),
                about: "For complex work".to_owned(),
                default: true,
                more: false,
                efforts: vec!["low".to_owned(), "max".to_owned()],
                default_effort: Some("low".to_owned()),
                needs_effort: false,
            },
            OfferedModel {
                more: true,
                ..offered("old")
            },
        ])
    });
    let r = options(&f, "codex/options");
    assert_eq!(r.code, 200);
    assert_eq!(r.header("Content-Type"), "application/json");
    assert_eq!(
        r.body,
        concat!(
            r#"{"models":[{"id":"opus","name":"Opus <5>","about":"For complex work","default":true,"more":false,"efforts":["low","max"],"default_effort":"low","needs_effort":false},"#,
            r#"{"id":"old","name":"Model old","about":"","default":false,"more":true,"efforts":[],"default_effort":null,"needs_effort":false}],"error":null}"#
        )
    );
}

#[test]
fn an_answer_is_kept_until_a_fresh_one_is_wanted() {
    let (f, count) = fixture("options-kept", |player, nth, _| {
        Ok(vec![offered(&format!("{player}-{nth}"))])
    });
    for _ in 0..3 {
        assert!(options(&f, "codex/options").body.contains("codex-1"));
    }
    // Each agent has its own.
    assert!(options(&f, "claude/options").body.contains("claude-2"));
    assert!(
        options(&f, "codex/options?fresh=0")
            .body
            .contains("codex-1")
    );
    assert!(
        options(&f, "codex/options?fresh=1")
            .body
            .contains("codex-3")
    );
    assert!(options(&f, "codex/options").body.contains("codex-3"));
    assert_eq!(count.load(Ordering::SeqCst), 3);
}

#[test]
fn an_old_answer_is_not_used_again() {
    let asked = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&asked);
    let mut offers = Offers::new(
        Some(Arc::new(move |_, _, _| {
            let nth = counted.fetch_add(1, Ordering::SeqCst);
            Ok(vec![offered(&nth.to_string())])
        })),
        None,
        std::path::Path::new("data"),
    );
    offers.kept = Duration::from_millis(20);
    offers.get("codex", false);
    std::thread::sleep(Duration::from_millis(40));
    let offer = offers.get("codex", false).unwrap();
    assert_eq!(offer.models[0].id, "1");
}

/// The user signs in and opens the picker again.
#[test]
fn an_error_is_not_kept() {
    let (f, _) = fixture("options-error", |_, nth, _| {
        if nth == 1 {
            Err("Codex says \"no\"".to_owned())
        } else {
            Ok(vec![offered("m")])
        }
    });
    let r = options(&f, "codex/options");
    assert_eq!(
        (r.code, r.body.as_str()),
        (200, r#"{"models":[],"error":"Codex says \"no\""}"#)
    );
    assert!(
        options(&f, "codex/options")
            .body
            .contains(r#""error":null"#)
    );
}

/// Two windows, or an impatient click: one program.
#[test]
fn requests_at_the_same_time_start_one_program() {
    let go = Arc::new(Context::new());
    let wait = Arc::clone(&go);
    let (f, count) = fixture("options-once", move |_, nth, _| {
        assert!(wait.wait_timeout(Duration::from_secs(10)));
        Ok(vec![offered(&format!("m{nth}"))])
    });
    let offers = &f.app.inner.offers;
    let answers: Vec<_> = std::thread::scope(|scope| {
        let first = scope.spawn(|| offers.get("codex", false));
        let until = Instant::now() + Duration::from_secs(10);
        while count.load(Ordering::SeqCst) == 0 {
            assert!(Instant::now() < until, "never asked");
            std::thread::sleep(Duration::from_millis(2));
        }
        // Also one that wants a fresh answer: this one is.
        let others =
            [false, true, false].map(|fresh| scope.spawn(move || offers.get("codex", fresh)));
        std::thread::sleep(Duration::from_millis(100));
        go.cancel();
        let all = std::iter::once(first).chain(others);
        all.map(|asked| asked.join().unwrap().unwrap()).collect()
    });
    assert!(
        answers.iter().all(|offer| offer.models[0].id == "m1"),
        "{answers:?}"
    );
    assert_eq!(count.load(Ordering::SeqCst), 1);
}

/// A panic while asking doesn't leave everybody waiting.
#[test]
fn a_panic_lets_the_next_one_ask() {
    let (f, count) = fixture("options-panic", |_, nth, _| {
        assert!(nth > 1, "the first one panics");
        Ok(vec![offered("m")])
    });
    assert_eq!(options(&f, "codex/options").code, 500);
    assert!(options(&f, "codex/options").body.contains("Model m"));
    assert_eq!(count.load(Ordering::SeqCst), 2);
}

#[test]
fn closing_stops_the_program_and_waits_for_its_end() {
    let ended = Arc::new(AtomicUsize::new(0));
    let done = Arc::clone(&ended);
    let (f, count) = fixture("options-close", move |_, _, stop| {
        assert!(stop.wait_timeout(Duration::from_secs(10)), "not stopped");
        std::thread::sleep(Duration::from_millis(100)); // ending its processes
        done.fetch_add(1, Ordering::SeqCst);
        Err("Orchestra is closing.".to_owned())
    });
    let offers = Arc::clone(&f.app.inner.offers);
    let asked = std::thread::spawn(move || offers.get("claude", false));
    while count.load(Ordering::SeqCst) == 0 {
        std::thread::sleep(Duration::from_millis(2));
    }
    f.app.close().unwrap();
    assert_eq!(ended.load(Ordering::SeqCst), 1, "closing did not wait");
    assert!(asked.join().unwrap().unwrap().error.is_some());
    // And no other is asked.
    let late = f.app.inner.offers.get("codex", true).unwrap();
    assert_eq!(late.error.as_deref(), Some("Orchestra is closing."));
    assert_eq!(count.load(Ordering::SeqCst), 1);
}

#[test]
fn openrouter_gives_its_list() {
    let model = |id: &str, name: &str| {
        Value::Object(
            [
                ("id", id),
                ("name", name),
                ("description", "Fast\nand small"),
            ]
            .map(|(k, v)| (k.to_owned(), Value::String(v.to_owned())))
            .into(),
        )
    };
    let f = Fixture::new("options-openrouter", |c| {
        c.models = Some(Arc::new(move || {
            Ok(Some(vec![
                model("a/b:free", "A B"),
                Value::Null,
                model("--x", "Bad"),
            ]))
        }));
    });
    assert_eq!(
        options(&f, "openrouter/options").body,
        r#"{"models":[{"id":"a/b:free","name":"A B","about":"Fast and small","default":false,"more":false,"efforts":[],"default_effort":null,"needs_effort":false}],"error":null}"#
    );
    let f = Fixture::new("options-openrouter-error", |c| {
        c.models = Some(Arc::new(|| Err("no network".into())));
    });
    assert_eq!(
        options(&f, "openrouter/options").body,
        r#"{"models":[],"error":"no network"}"#
    );
}

#[test]
fn only_known_agents_and_only_with_the_token() {
    let (f, count) = fixture("options-guard", |_, _, _| Ok(vec![offered("m")]));
    let r = options(&f, "nobody/options");
    assert_eq!(
        (r.code, r.body.as_str()),
        (404, r#"{"error":"Unknown player"}"#)
    );
    let r = f.get("/api/players/codex/options", &[("Authorization", "")]);
    assert_eq!(r.code, 401);
    let r = f.get(
        "/api/players/codex/options",
        &[("Origin", "https://evil.test")],
    );
    assert_eq!(r.code, 403);
    let r = f.call("POST", "/api/players/codex/options", Some("{}"), &[]);
    assert_eq!(r.code, 405);
    assert_eq!(count.load(Ordering::SeqCst), 0);
    let f = Fixture::new("options-none", |_| {});
    let r = options(&f, "claude/options");
    assert!(
        r.code == 200 && r.body.starts_with(r#"{"models":[],"error":"#),
        "{}",
        r.body
    );
}
