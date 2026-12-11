//! The state and helpers every CLI mapper shares (Go: `Mapper` and `MapperBase` in
//! `internal/players/base.go`).

use super::{Event, Map, TEXT_DELTA, data, error_event, text, turn_completed};
use crate::core::config::go_abs;
use crate::gobytes::trim_space;
use crate::watcher::gorel;

/// Turns one CLI's parsed JSON lines into events (Go: `Mapper`).
pub trait Mapper: Send {
    /// Maps one JSON object line.
    fn feed(&mut self, obj: &Map) -> Vec<Event>;
    /// Ends the turn: guarantees one turn-completed event, reporting a failed exit.
    fn finish(&mut self, exit_code: i64, stderr: &str) -> Vec<Event>;
    /// The backend session id seen so far.
    fn session_id(&self) -> &str;
}

/// Go's `MapperBase`. Embed it and implement `feed`.
#[derive(Clone, Debug, Default)]
pub struct MapperBase {
    /// The project folder, absolute when it could be made so.
    pub cwd: String,
    /// The backend session id seen so far.
    pub session: String,
    /// Whether the turn-completed event was emitted.
    pub completed: bool,
    /// Whether an error was emitted.
    pub errored: bool,
    text_started: bool,
}

/// Go's `strings.TrimSpace`.
pub(crate) fn go_trim(s: &str) -> &str {
    std::str::from_utf8(trim_space(s.as_bytes())).unwrap_or_default()
}

impl MapperBase {
    /// Go's `NewMapperBase`: a base rooted at `cwd`.
    #[must_use]
    pub fn new(cwd: &str) -> Self {
        Self {
            cwd: go_abs(cwd).unwrap_or_else(|_| cwd.to_owned()),
            ..Self::default()
        }
    }

    /// Whether any assistant text was emitted this turn.
    #[must_use]
    pub fn text_started(&self) -> bool {
        self.text_started
    }

    /// Emits assistant text; `new_block` separates whole messages with a blank line.
    pub fn text(&mut self, text_value: &str, new_block: bool) -> Vec<Event> {
        if text_value.is_empty() {
            return Vec::new();
        }
        let shown = if new_block && self.text_started {
            format!("\n\n{text_value}")
        } else {
            text_value.to_owned()
        };
        self.text_started = true;
        vec![Event::new(TEXT_DELTA, data([("text", text(shown))]))]
    }

    /// Emits an error and remembers that the turn failed.
    pub fn err(&mut self, message: &str) -> Vec<Event> {
        self.errored = true;
        vec![error_event(message)]
    }

    /// Emits the turn-completed event once.
    pub fn complete(&mut self, stop_reason: &str) -> Vec<Event> {
        if self.completed {
            return Vec::new();
        }
        self.completed = true;
        vec![turn_completed(stop_reason)]
    }

    /// Shows paths inside the project relative to it (Go: `RelPath`).
    #[must_use]
    pub fn rel_path(&self, path: &str) -> String {
        let Ok(abs) = go_abs(path) else {
            return path.to_owned();
        };
        let up = format!("..{}", std::path::MAIN_SEPARATOR);
        match gorel::rel(&self.cwd, &abs) {
            Some(rel) if rel != ".." && !rel.starts_with(&up) => rel,
            _ => path.to_owned(),
        }
    }

    /// Guarantees every turn ends with a turn-completed event, reporting a failed exit
    /// (Go: `Finish`).
    pub fn finish(&mut self, exit_code: i64, stderr: &str) -> Vec<Event> {
        let mut events = Vec::new();
        if exit_code != 0 && !self.errored {
            let lines: Vec<&str> = go_trim(stderr).split('\n').collect();
            let tail = lines[lines.len().saturating_sub(5)..].join("\n");
            let mut tail = go_trim(&tail).to_owned();
            if tail.is_empty() {
                tail = format!("exited with code {exit_code}");
            }
            events.extend(self.err(&tail));
        }
        if !self.completed {
            let reason = if exit_code != 0 || self.errored {
                "error"
            } else {
                "end_turn"
            };
            events.extend(self.complete(reason));
        }
        events
    }
}

#[cfg(test)]
pub(crate) fn kinds(events: &[Event]) -> Vec<&str> {
    events.iter().map(|e| e.kind.as_str()).collect()
}
