use std::collections::BTreeMap;

use super::*;
use crate::store::projects::tests::{Layout, text};
use crate::store::{MESSAGE_USER, SessionChange};

const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";

fn message(text_: &str) -> BTreeMap<String, Value> {
    BTreeMap::from([
        ("type".to_owned(), text(MESSAGE_USER)),
        ("text".to_owned(), text(text_)),
    ])
}

fn archive(f: &mut Layout, sid: &str, on: bool) -> bool {
    let sent = BTreeMap::from([("archived".to_owned(), Value::Bool(on))]);
    let change = SessionChange::parse("codex", &sent).unwrap();
    f.store().change_session(sid, &change).unwrap();
    f.store().session(sid).unwrap().archived
}

fn image() -> Value {
    Value::Array(vec![Value::Object(BTreeMap::from([
        ("media_type".to_owned(), text("image/png")),
        ("data".to_owned(), text(PNG)),
    ]))])
}

/// A folder link that needs no privilege: on Windows a junction.
fn link(to: &std::path::Path, at: &std::path::Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(to, at).unwrap();
    #[cfg(windows)]
    {
        let made = std::process::Command::new("cmd")
            .args(["/d", "/c", "mklink", "/J"])
            .args([at, to])
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
    }
}

/// Every table that names a session, and how many rows it has for this one.
fn rows(f: &mut Layout, sid: &str) -> i64 {
    [
        "events",
        "player_states",
        "cleanup_pending",
        "session_choices",
        "archived_sessions",
    ]
    .iter()
    .map(|table| {
        f.store()
            .connection()
            .query_row(
                &format!("SELECT COUNT(*) FROM {table} WHERE session_id=?"),
                [sid],
                |r| r.get::<_, i64>(0),
            )
            .unwrap()
    })
    .sum()
}

#[test]
fn an_archived_session_stays_so_until_it_gets_a_message() {
    let mut f = Layout::new("archive");
    let pid = f.add_project().id;
    let sid = f.session(&pid, "codex", &Value::Null).id;
    assert!(!f.store().session(&sid).unwrap().archived);
    assert!(archive(&mut f, &sid, true));
    f.reopen();
    let listed = f.store().sessions(&pid).unwrap();
    assert!(listed[0].archived, "it is still in the list, and marked");
    assert!(!archive(&mut f, &sid, false));
    assert!(archive(&mut f, &sid, true));
    f.store().append(&sid, &message("go on"), None).unwrap();
    assert!(!f.store().session(&sid).unwrap().archived);
    let wrong = BTreeMap::from([("archived".to_owned(), Value::Null)]);
    assert!(matches!(
        SessionChange::parse("codex", &wrong),
        Err(StoreError::Request("archived must be true or false"))
    ));
}

#[test]
fn a_deleted_session_leaves_nothing_behind() {
    let mut f = Layout::new("delete");
    let pid = f.add_project().id;
    let gone = f.session(&pid, "codex", &Value::Null).id;
    let kept = f.session(&pid, "codex", &Value::Null).id;
    for sid in [&gone, &kept] {
        let state = BTreeMap::from([("a".to_owned(), Value::Null)]);
        f.store().append(sid, &message("hi"), Some(&state)).unwrap();
        let effort = BTreeMap::from([("effort".to_owned(), text("low"))]);
        let change = SessionChange::parse("codex", &effort).unwrap();
        f.store().change_session(sid, &change).unwrap();
        archive(&mut f, sid, true);
        f.store().save_attachments(sid, &image()).unwrap();
    }
    let transcript = f.store().transcript_path(&gone);
    let pictures = f.store().root().join("attachments").join(&gone);
    assert!(transcript.exists() && pictures.is_dir());
    let before = rows(&mut f, &kept);
    assert!(rows(&mut f, &gone) >= 5);

    f.store().delete_session(&gone).unwrap();
    assert!(!transcript.exists() && !pictures.exists());
    assert_eq!(rows(&mut f, &gone), 0);
    let unknown = f.store().session(&gone);
    assert!(matches!(
        unknown,
        Err(StoreError::NotFound("Unknown session"))
    ));
    assert!(matches!(
        f.store().delete_session(&gone),
        Err(StoreError::NotFound(_))
    ));
    assert_eq!(rows(&mut f, &kept), before);
    assert!(f.store().transcript_path(&kept).exists());
    f.reopen();
    assert_eq!(f.store().sessions(&pid).unwrap().len(), 1);
}

/// Where a project pushes is trusted only when nothing had run in it yet. Without its sessions
/// it would look new, and what an agent changed would be trusted.
#[test]
fn a_project_whose_sessions_are_deleted_has_still_been_used() {
    let mut f = Layout::new("delete-started");
    let pid = f.add_project().id;
    let empty = f.session(&pid, "codex", &Value::Null).id;
    f.store().delete_session(&empty).unwrap();
    assert!(!f.store().project_started(&pid).unwrap());
    let used = f.session(&pid, "codex", &Value::Null).id;
    f.store().append(&used, &message("hi"), None).unwrap();
    f.store().delete_session(&used).unwrap();
    assert!(f.store().project_started(&pid).unwrap());
    f.reopen();
    assert!(f.store().project_started(&pid).unwrap());
}

/// Nothing outside the session's own folder is touched, and a session whose files can't be
/// removed is still there.
#[test]
fn files_that_are_not_ours_stop_the_deletion() {
    let mut f = Layout::new("delete-files");
    let pid = f.add_project().id;
    let sid = f.session(&pid, "codex", &Value::Null).id;
    f.store().save_attachments(&sid, &image()).unwrap();
    let inner = f.store().root().join("attachments").join(&sid).join("sub");
    std::fs::create_dir(&inner).unwrap();
    std::fs::write(inner.join("x.txt"), "mine").unwrap();
    assert!(matches!(
        f.store().delete_session(&sid),
        Err(StoreError::Io { .. })
    ));
    assert!(inner.join("x.txt").exists());
    assert!(f.store().session(&sid).is_ok());
}

/// A link in place of the folder is removed itself; what it leads to stays.
#[test]
fn a_link_in_place_of_the_pictures_is_not_followed() {
    let mut f = Layout::new("delete-link");
    let pid = f.add_project().id;
    let sid = f.session(&pid, "codex", &Value::Null).id;
    let elsewhere = f.project.join("precious");
    std::fs::create_dir(&elsewhere).unwrap();
    std::fs::write(elsewhere.join("a.png"), "mine").unwrap();
    let attachments = f.store().root().join("attachments");
    std::fs::create_dir_all(&attachments).unwrap();
    let link_path = attachments.join(&sid);
    link(&elsewhere, &link_path);
    f.store().delete_session(&sid).unwrap();
    assert!(elsewhere.join("a.png").exists());
    assert!(std::fs::symlink_metadata(&link_path).is_err());
}

#[test]
fn a_removed_project_comes_back_with_its_sessions() {
    let mut f = Layout::new("project-remove");
    let project = f.add_project();
    let sid = f.session(&project.id, "codex", &Value::Null).id;
    f.store().remove_project(&project.id).unwrap();
    assert_eq!(f.store().projects().unwrap(), []);
    f.reopen();
    assert_eq!(f.store().projects().unwrap(), []);
    assert!(f.project.is_dir());
    let again = f.add_project();
    assert_eq!(again.id, project.id);
    assert_eq!(f.store().projects().unwrap().len(), 1);
    assert_eq!(f.store().sessions(&project.id).unwrap()[0].id, sid);
    assert!(matches!(
        f.store().remove_project("nope"),
        Err(StoreError::NotFound("Unknown project"))
    ));
}

/// An older window may still show it. Nothing may run where the user doesn't see it.
#[test]
fn new_work_puts_a_removed_project_back_into_the_list() {
    let mut f = Layout::new("project-work");
    let pid = f.add_project().id;
    let sid = f.session(&pid, "codex", &Value::Null).id;
    for work in 0..3 {
        f.store().remove_project(&pid).unwrap();
        assert_eq!(f.store().projects().unwrap(), []);
        match work {
            0 => drop(f.session(&pid, "codex", &Value::Null)),
            1 => drop(f.store().append(&sid, &message("hi"), None).unwrap()),
            _ => f.store().begin_cleanup(&sid).unwrap(),
        }
        assert_eq!(f.store().projects().unwrap().len(), 1, "{work}");
    }
}

/// The user is told that the pictures are gone, so they must be.
#[test]
fn pictures_behind_a_link_stop_the_deletion() {
    let mut f = Layout::new("delete-root-link");
    let pid = f.add_project().id;
    let sid = f.session(&pid, "codex", &Value::Null).id;
    f.store().save_attachments(&sid, &image()).unwrap();
    let attachments = f.store().root().join("attachments");
    let moved = f.project.join("moved");
    std::fs::rename(&attachments, &moved).unwrap();
    link(&moved, &attachments);
    assert!(matches!(
        f.store().delete_session(&sid),
        Err(StoreError::Io { .. })
    ));
    assert!(f.store().session(&sid).is_ok());
    assert!(moved.join(&sid).is_dir());
}
