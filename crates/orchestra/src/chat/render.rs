//! Prints events for a human (Go: `internal/chat/render.go`).

use crate::gojson::Value;
use crate::players::{
    self, ERROR, Event, FILE_CHANGED, Map, NOTICE, PERMISSION_REQUESTED, TEXT_DELTA, TOOL_FINISHED,
    TOOL_OUTPUT, TOOL_STARTED, TURN_COMPLETED, USAGE, dumps_json, py_str, truthy,
};
use crate::watcher::gorel;

/// Keys that name what a tool works on, in the order they are looked for.
const PATH_KEYS: [&str; 6] = [
    "file_path",
    "Path",
    "path",
    "TargetFile",
    "AbsolutePath",
    "notebook_path",
];
const TEXT_KEYS: [&str; 4] = ["command", "CommandLine", "pattern", "url"];

/// The longest tool summary, in characters.
const SUMMARY_WIDTH: usize = 100;
/// Tool output lines shown (the last ones).
const OUTPUT_LINES: usize = 4;
/// Characters shown per tool output line.
const OUTPUT_LINE_MAX: usize = 160;

/// Lays out events as text (Go: `Renderer`). It keeps nothing but what it needs to lay out
/// lines; the caller writes what it returns.
#[derive(Debug, Default)]
pub(super) struct Renderer {
    color: bool,
    login_hint: String,
    /// "" means paths are shown as given.
    cwd: String,
    mid_line: bool,
    usage: Map,
}

impl Renderer {
    /// `cwd`, when set, makes project paths relative to it (Go: `NewRenderer`).
    pub(super) fn new(color: bool, login_hint: &str, cwd: &str) -> Self {
        let cwd = if cwd.is_empty() {
            String::new()
        } else {
            crate::core::config::go_abs(cwd).unwrap_or_else(|_| cwd.to_owned())
        };
        Self {
            color,
            login_hint: login_hint.to_owned(),
            cwd,
            ..Self::default()
        }
    }

    fn paint(&self, code: &str, text: &str) -> String {
        if self.color {
            format!("\x1b[{code}m{text}\x1b[0m")
        } else {
            text.to_owned()
        }
    }

    fn line(&mut self, out: &mut String, text: &str) {
        if std::mem::take(&mut self.mid_line) {
            out.push('\n');
        }
        out.push_str(text);
        out.push('\n');
    }

    fn painted(&mut self, out: &mut String, code: &str, text: &str) {
        let text = self.paint(code, text);
        self.line(out, &text);
    }

    /// Shows project files relative to the project; long paths keep their end, where the
    /// file name is.
    fn short_path(&self, value: &str) -> String {
        let mut value = value.to_owned();
        if !self.cwd.is_empty()
            && let Ok(abs) = crate::core::config::go_abs(&value)
            && let Some(rel) = gorel::rel(&self.cwd, &abs)
            && rel != ".."
            && !rel.starts_with(&format!("..{}", std::path::MAIN_SEPARATOR))
        {
            value = rel;
        }
        let count = value.chars().count();
        if count > SUMMARY_WIDTH {
            let end: String = value.chars().skip(count - (SUMMARY_WIDTH - 3)).collect();
            value = format!("...{end}");
        }
        value
    }

    fn summary(&self, data: &Map) -> String {
        let empty = Value::Object(Map::new());
        let raw = data
            .get("input")
            .filter(|v| truthy(Some(v)))
            .unwrap_or(&empty);
        let Value::Object(input) = raw else {
            return short_text(&py_str(raw));
        };
        let known = |key: &&str| input.get(*key).filter(|v| truthy(Some(v)));
        if let Some(value) = TEXT_KEYS.iter().find_map(known) {
            return short_text(&py_str(value));
        }
        for key in PATH_KEYS {
            if let Some(Value::String(path)) = input.get(key)
                && !path.is_empty()
            {
                return self.short_path(path);
            }
        }
        if let Some(paths) = known(&"paths") {
            let paths = match paths {
                Value::Array(items) => items.as_slice(),
                one => std::slice::from_ref(one),
            };
            let shown: Vec<String> = paths.iter().map(|p| self.short_path(&py_str(p))).collect();
            return short_text(&shown.join(", "));
        }
        match dumps_json(raw) {
            text if text == "{}" => String::new(),
            text => short_text(&text),
        }
    }

    /// The text for one event (Go: `Show`).
    pub(super) fn show(&mut self, evt: &Event) -> String {
        let mut out = String::new();
        let d = &evt.data;
        let field = |key: &str| d.get(key).map_or_else(|| "None".to_owned(), py_str);
        match evt.kind.as_str() {
            TEXT_DELTA => {
                let text = evt.str("text");
                out.push_str(text);
                self.mid_line = !text.ends_with('\n');
            }
            TOOL_STARTED => {
                let mut head = self.paint("36", &format!("  > {}", field("name")));
                let summary = self.summary(d);
                if !summary.is_empty() {
                    head = format!("{head} {}", self.paint("2", &summary));
                }
                self.line(&mut out, &head);
            }
            TOOL_OUTPUT => self.tool_output(&mut out, d),
            TOOL_FINISHED => {
                if !truthy(d.get("ok")) {
                    self.painted(&mut out, "31", "    x failed");
                }
            }
            FILE_CHANGED => {
                let text = format!("  ~ {} ({})", field("path"), field("kind"));
                self.painted(&mut out, "33", &text);
            }
            NOTICE => self.painted(&mut out, "33", &format!("  ! {}", field("message"))),
            PERMISSION_REQUESTED => {
                let input = d.get("input").map_or_else(|| "null".to_owned(), dumps_json);
                self.line(&mut out, &format!("  ? {}: {input}", field("tool")));
            }
            ERROR => {
                self.painted(&mut out, "31", &format!("error: {}", field("message")));
                if evt.str("kind") == "auth" && !self.login_hint.is_empty() {
                    let fix = format!("  fix: {}", self.login_hint);
                    self.line(&mut out, &fix);
                }
            }
            USAGE => self.usage.clone_from(d),
            TURN_COMPLETED => self.turn_completed(&mut out, d),
            _ => {}
        }
        out
    }

    fn tool_output(&mut self, out: &mut String, d: &Map) {
        let chunk = d.get("chunk").map(py_str).unwrap_or_default();
        let lines = split_lines(chunk.trim_end());
        let hidden = lines.len().saturating_sub(OUTPUT_LINES);
        if hidden > 0 {
            self.painted(out, "2", &format!("    | ... {hidden} more lines"));
        }
        for line in &lines[hidden..] {
            let line: String = line.chars().take(OUTPUT_LINE_MAX).collect();
            self.painted(out, "2", &format!("    | {line}"));
        }
    }

    fn turn_completed(&mut self, out: &mut String, d: &Map) {
        let mut parts = Vec::new();
        let usage = std::mem::take(&mut self.usage);
        if !usage.is_empty() {
            let count = |key: &str| usage.get(key).map_or_else(|| "0".to_owned(), py_str);
            parts.push(format!(
                "{} in / {} out tokens",
                count("input_tokens"),
                count("output_tokens")
            ));
            if let Some(Value::Number(cost)) = usage.get("cost_usd") {
                parts.push(format!("${cost:.6}"));
            }
        }
        match d.get("stop_reason") {
            None | Some(Value::Null) => {}
            Some(Value::String(reason)) if reason == "end_turn" => {}
            Some(reason) => parts.push(py_str(reason)),
        }
        if parts.is_empty() {
            self.line(out, "");
        } else {
            self.painted(out, "2", &format!("[{}]", parts.join(", ")));
        }
    }

    /// The marker for a turn the user interrupted.
    pub(super) fn stopped(&mut self) -> String {
        let mut out = String::new();
        self.painted(&mut out, "2", "[stopped]");
        out
    }
}

/// Keeps a summary on one line: a multi-line command would otherwise break the layout.
fn short_text(value: &str) -> String {
    let parts: Vec<&str> = split_lines(value)
        .into_iter()
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect();
    let value = parts.join(" ; ");
    if value.chars().count() > SUMMARY_WIDTH {
        let start: String = value.chars().take(SUMMARY_WIDTH - 3).collect();
        return format!("{start}...");
    }
    value
}

/// Python's `str.splitlines()`: every line boundary Python knows, and no empty last element
/// for a trailing newline.
fn split_lines(s: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut start = 0;
    let mut chars = s.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        let mut end = at + c.len_utf8();
        match c {
            '\n' | '\u{b}' | '\u{c}' | '\u{1c}' | '\u{1d}' | '\u{1e}' | '\u{85}' | '\u{2028}'
            | '\u{2029}' => {}
            '\r' => {
                if chars.next_if(|&(_, next)| next == '\n').is_some() {
                    end += 1;
                }
            }
            _ => continue,
        }
        lines.push(&s[start..at]);
        start = end;
    }
    if start < s.len() {
        lines.push(&s[start..]);
    }
    lines
}

/// One `--json` output line: Python's `json.dumps(evt.to_dict(), ensure_ascii=False)` with
/// "type" first, then the data fields in sorted order (Go: `EventJSON`).
pub(super) fn event_json(evt: &Event) -> String {
    let quoted = |s: &str| dumps_json(&players::text(s));
    let mut out = format!(r#"{{"type": {}"#, quoted(&evt.kind));
    for (key, value) in evt.data.iter().filter(|(key, _)| *key != "type") {
        out.push_str(&format!(", {}: {}", quoted(key), dumps_json(value)));
    }
    out.push('}');
    out
}

#[cfg(test)]
#[path = "render_tests.rs"]
mod tests;
