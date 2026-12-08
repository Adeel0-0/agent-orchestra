//! Go's `OnFilesystemChange` and `CheckCoordinationFile`: what the daemon does with the
//! watcher's reports, on the watcher's thread as well as from the daemon itself.

use orchestra_platform::gopath::{self, Style};
use orchestra_platform::keys::text_from_bytes;

use crate::core::bus::{EventBus, LockManager};
use crate::core::model::{EventType, Map, py_str};
use crate::gojson::Value;
use crate::watcher::gorel;

/// Go's `filepath.Separator`.
const SEPARATOR: char = if cfg!(windows) { '\\' } else { '/' };

/// What both functions read from the daemon: the root, the lock, the log and the
/// coordination file setting.
pub(super) struct Workspace<'a> {
    pub(super) root: &'a str,
    pub(super) locks: &'a LockManager,
    pub(super) bus: &'a EventBus,
    pub(super) coordination_file: Option<&'a str>,
}

/// Go's `OnFilesystemChange`: emits `TASK_PROGRESS` and checks the coordination file.
pub(super) fn on_change(ws: &Workspace<'_>, paths: &[String]) {
    let parent = format!("..{SEPARATOR}");
    let rel: Vec<String> = paths
        .iter()
        .filter_map(|p| gorel::rel(ws.root, p))
        .filter(|r| r != ".." && !r.starts_with(&parent))
        .collect();
    let lock = ws.locks.current_lock();
    let (source, task_id) = match &lock {
        Some(lock) => (
            py_str(lock, "agent_id", "unknown"),
            lock.get("task_id").cloned().unwrap_or(Value::Null),
        ),
        None => ("untracked".to_owned(), Value::Null),
    };
    let sample = rel
        .iter()
        .take(5)
        .map(|r| Value::String(r.clone()))
        .collect();
    #[expect(clippy::cast_precision_loss, reason = "Go's encoder writes an int")]
    let count = rel.len() as f64;
    let _ = ws.bus.emit(
        EventType::TaskProgress.as_str(),
        &source,
        Map::from([
            ("changed_count".to_owned(), Value::Number(count)),
            ("sample_files".to_owned(), Value::Array(sample)),
            ("task_id".to_owned(), task_id),
        ]),
    );

    let coord = ws.coordination_file.unwrap_or("");
    if coord.is_empty() {
        return;
    }
    let want = coord.replace('\\', "/");
    if rel.iter().any(|r| r.replace('\\', "/") == want) {
        check(ws);
    }
}

/// Go's `CheckCoordinationFile`: mirrors the writer named in the coordination file into
/// the lock. "none" (in any case, as a prefix) releases a held lock and emits a
/// `HANDOFF_REQUEST` with status "unknown"; another name claims a free lock for the
/// part before the first comma and emits `AGENT_CLAIM`.
pub(super) fn check(ws: &Workspace<'_>) {
    let coord = ws.coordination_file.unwrap_or("");
    if coord.is_empty() {
        return;
    }
    let Ok(data) = std::fs::read(gopath::join(Style::NATIVE, ws.root, coord)) else {
        return;
    };
    // Go's regexp reads each byte that isn't UTF-8 as U+FFFD, and Go's encoder writes it
    // as U+FFFD wherever the text ends up.
    let Some(writer) = active_writer(&text_from_bytes(&data)) else {
        return;
    };
    if is_none(&writer) {
        if ws.locks.is_locked() {
            let current = ws.locks.current_lock();
            let _ = ws.locks.release("", true);
            let source = current
                .as_ref()
                .map_or_else(|| "agent".to_owned(), |c| py_str(c, "agent_id", "agent"));
            let _ = ws.bus.emit(
                EventType::HandoffRequest.as_str(),
                &source,
                Map::from([
                    (
                        "note".to_owned(),
                        Value::String("Writer released via coordination file".to_owned()),
                    ),
                    // The file says the writer left, not that the work is finished.
                    ("status".to_owned(), Value::String("unknown".to_owned())),
                    (
                        "released_lock".to_owned(),
                        current.map_or(Value::Null, Value::Object),
                    ),
                ]),
            );
        }
        return;
    }
    let agent = agent_of(&writer);
    if !ws.locks.is_locked() {
        let _ = ws.locks.acquire("auto_task", &agent, &writer, 1800, false);
        let _ = ws.bus.emit(
            EventType::AgentClaim.as_str(),
            &agent,
            Map::from([("scope".to_owned(), Value::String(writer))]),
        );
    }
}

/// Go's `\s`: tab, line feed, form feed, carriage return and space.
fn is_space(b: u8) -> bool {
    matches!(b, b'\t' | b'\n' | b'\x0c' | b'\r' | b' ')
}

/// The text Go's `(?m)-\s+\*\*Active writer:\*\*\s*(.+)$` captures, trimmed (Go's
/// `strings.TrimSpace`), or `None` when it doesn't match.
///
/// Go's regexp takes the leftmost match, and at a start the one a backtracking engine
/// finds first. After `-`, `\s+` can only take the whole run of spaces (the next
/// character must be `*`). After the label, `\s*` first takes the whole run of spaces,
/// line feeds included; if text follows, `(.+)` is that text up to the end of its line.
/// If the run reaches the end of the text, `\s*` gives back characters until `.` can
/// match one: `(.+)` is then the last character of the run that isn't a line feed (a
/// space, so the trimmed result is empty); with none, there is no match here.
pub(super) fn active_writer(text: &str) -> Option<String> {
    const LABEL: &[u8] = b"**Active writer:**";
    let b = text.as_bytes();
    for start in (0..b.len()).filter(|&i| b[i] == b'-') {
        let mut i = start + 1;
        while i < b.len() && is_space(b[i]) {
            i += 1;
        }
        if i == start + 1 || !b[i..].starts_with(LABEL) {
            continue;
        }
        let after = i + LABEL.len();
        let mut end = after;
        while end < b.len() && is_space(b[end]) {
            end += 1;
        }
        let from = if end < b.len() {
            end
        } else {
            match b[after..end].iter().rposition(|&c| c != b'\n') {
                Some(last) => after + last,
                None => continue,
            }
        };
        let to = b[from..]
            .iter()
            .position(|&c| c == b'\n')
            .map_or(b.len(), |n| from + n);
        // `from` follows ASCII bytes or is one, and `to` is a line feed or the end, so
        // both are character boundaries.
        return Some(text.get(from..to).unwrap_or_default().trim().to_owned());
    }
    None
}

/// Go's `strings.HasPrefix(strings.ToLower(writer), "none")`. Only `N`, `O` and `E`
/// lowercase to `n`, `o` and `e` in Go, so comparing ASCII bytes is exact.
pub(super) fn is_none(writer: &str) -> bool {
    writer
        .as_bytes()
        .get(..4)
        .is_some_and(|p| p.eq_ignore_ascii_case(b"none"))
}

/// Go's `strings.TrimSpace(strings.SplitN(writer, ",", 2)[0])`.
pub(super) fn agent_of(writer: &str) -> String {
    writer
        .split(',')
        .next()
        .unwrap_or_default()
        .trim()
        .to_owned()
}
