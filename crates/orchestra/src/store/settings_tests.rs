//! Tests for the settings table. Each names the Go test in `internal/app` it matches.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use crate::gojson::Value;
use crate::store::{Store, StoreError};

/// A store in a new temporary data folder, removed when dropped.
struct Fixture {
    root: PathBuf,
    store: Option<Store>,
}

impl Fixture {
    fn new(name: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("orchestra-settings-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let store = Some(Store::open(&root.join("data")).unwrap());
        Self { root, store }
    }

    fn store(&mut self) -> &mut Store {
        self.store.as_mut().unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Some(store) = self.store.take() {
            let _ = store.close();
        }
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn values(pairs: &[(&str, Value)]) -> BTreeMap<String, Value> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), v.clone()))
        .collect()
}

fn text(s: &str) -> Value {
    Value::String(s.to_owned())
}

fn get<'a>(settings: &'a [(String, Value)], key: &str) -> Option<&'a Value> {
    settings.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

/// Go: `TestStoreSettingsRejectUnknownKeysAndNeverAcceptSecrets`.
#[test]
fn settings_reject_unknown_keys_and_never_accept_secrets() {
    let mut f = Fixture::new("reject");
    f.store()
        .set_settings(&values(&[
            ("default_player", text("claude")),
            ("permission", text("read-only")),
        ]))
        .unwrap();
    let settings = f.store().settings().unwrap();
    assert_eq!(get(&settings, "default_player"), Some(&text("claude")));
    for bad in [
        values(&[("api_key", text("never-store"))]),
        values(&[("permission", text("bad"))]),
        values(&[("default_player", text("fake"))]),
    ] {
        let err = f.store().set_settings(&bad).unwrap_err();
        assert!(matches!(err, StoreError::Request(_)), "{bad:?}: {err:?}");
    }
    let saved: i64 = f
        .store()
        .connection()
        .query_row(
            "SELECT count(*) FROM settings WHERE key='api_key'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(saved, 0);
}

/// Go's defaults and order (`Store.Settings`): the two known keys first, with
/// `codex` and `edit` when nothing is saved.
#[test]
fn settings_have_defaults_in_order() {
    let mut f = Fixture::new("defaults");
    assert_eq!(
        f.store().settings().unwrap(),
        vec![
            ("default_player".to_owned(), text("codex")),
            ("permission".to_owned(), text("edit")),
        ]
    );
}

/// Keys saved by another program (the Python server) come after the two known ones,
/// sorted, with whatever JSON value they hold.
#[test]
fn other_saved_keys_follow_sorted() {
    let mut f = Fixture::new("extra");
    f.store()
        .connection()
        .execute_batch(
            r#"INSERT INTO settings VALUES ('zeta','[1, 2]'),('alpha','{"b": null}'),('permission','"full"')"#,
        )
        .unwrap();
    let keys: Vec<String> = f
        .store()
        .settings()
        .unwrap()
        .into_iter()
        .map(|(k, _)| k)
        .collect();
    assert_eq!(keys, ["default_player", "permission", "alpha", "zeta"]);
    assert_eq!(
        get(&f.store().settings().unwrap(), "permission"),
        Some(&text("full"))
    );
}

/// A saved value that isn't JSON is an internal error naming the key (Go:
/// `setting "x": ...`).
#[test]
fn a_saved_value_that_is_not_json_is_corrupt() {
    let mut f = Fixture::new("corrupt");
    f.store()
        .connection()
        .execute_batch("INSERT INTO settings VALUES ('x','not json')")
        .unwrap();
    match f.store().settings().unwrap_err() {
        StoreError::Corrupt(msg) => assert!(msg.starts_with("setting \"x\": "), "{msg}"),
        other => panic!("{other:?}"),
    }
}

/// Values are saved with Python's spacing (Go's `pyDumps`), only the keys sent, and
/// a missing key keeps its saved value. `null` or a list is refused like an unknown
/// name, and a refused call saves nothing.
#[test]
fn set_settings_saves_only_the_keys_sent() {
    let mut f = Fixture::new("save");
    f.store()
        .set_settings(&values(&[("permission", text("full"))]))
        .unwrap();
    f.store()
        .set_settings(&values(&[("default_player", text("claude"))]))
        .unwrap();
    for bad in [
        values(&[("permission", Value::Null)]),
        values(&[("permission", Value::Array(vec![]))]),
        values(&[
            ("default_player", text("claude")),
            ("permission", text("x")),
        ]),
    ] {
        assert!(matches!(
            f.store().set_settings(&bad),
            Err(StoreError::Request("Unknown player or permission mode"))
        ));
    }
    let rows: Vec<(String, String)> = {
        let conn = f.store().connection();
        let mut st = conn
            .prepare("SELECT key,value FROM settings ORDER BY key")
            .unwrap();
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    assert_eq!(
        rows,
        [
            ("default_player".to_owned(), "\"claude\"".to_owned()),
            ("permission".to_owned(), "\"full\"".to_owned())
        ]
    );
    assert!(matches!(
        f.store().set_settings(&values(&[
            ("api_key", text("x")),
            ("permission", text("edit"))
        ])),
        Err(StoreError::Request(
            "Settings accept only default_player and permission; credentials use the OS keyring"
        ))
    ));
}
