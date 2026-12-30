//! ChatGPT Plus / Pro through the official Codex CLI (`codex exec --json`) (Go:
//! `internal/players/codex.go`).
//!
//! Event shapes were recorded from codex-cli 0.166.0 (`testdata/codex_*.jsonl`):
//! `thread.started`, `turn.started`, `item.started` / `item.completed`,
//! `turn.completed`, `error` and `turn.failed`.

use super::cliplayer::BuiltCommand;
use super::jsonvalues::{as_str, int_of, list_of, map_of, number, or_nil, str_of, truthy};
use super::{
    CliBackend, CliPlayer, Event, FILE_CHANGED, Map, MapperBase, NOTICE, NewPlayerError, Options,
    REASONING_DELTA, SESSION_STARTED, TOOL_FINISHED, TOOL_OUTPUT, TOOL_STARTED, USAGE, data,
    permission_or_edit, text,
};
use crate::gojson::Value;

/// The registry id.
pub const CODEX_ID: &str = "codex";
/// The name shown to users.
pub const CODEX_DISPLAY_NAME: &str = "Codex (ChatGPT)";
/// The program looked up on `PATH`.
pub const CODEX_EXECUTABLE: &str = "codex";
/// How to install it.
pub const CODEX_INSTALL_HINT: &str = "npm install -g @openai/codex";
/// How to log in.
pub const CODEX_LOGIN_HINT: &str = "codex login";
/// Exit code 0 means logged in.
pub const CODEX_LOGIN_CHECK: [&str; 3] = ["codex", "login", "status"];

pub(crate) fn codex_sandbox(p: &str) -> &'static str {
    match p {
        "read-only" => "read-only",
        "edit" => "workspace-write",
        "full" => "danger-full-access",
        _ => "",
    }
}

/// RE2's `\s` (Perl class): tab, newline, form feed, carriage return and space.
fn is_re2_space(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\u{c}' | '\r' | ' ')
}

/// One character of a `(?i)` literal: RE2 folds case with Unicode's simple folding,
/// so `s` also matches `ſ` (U+017F) and `k` the Kelvin sign (U+212A).
fn fold_eq(c: char, lit: char) -> bool {
    c.eq_ignore_ascii_case(&lit)
        || (lit.eq_ignore_ascii_case(&'s') && c == '\u{17f}')
        || (lit.eq_ignore_ascii_case(&'k') && c == '\u{212a}')
}

/// Matches the `(?i)` literal `lit` at the start of `s`; returns the rest.
fn literal<'a>(s: &'a str, lit: &str) -> Option<&'a str> {
    let mut chars = s.char_indices();
    for l in lit.chars() {
        let (_, c) = chars.next()?;
        if !fold_eq(c, l) {
            return None;
        }
    }
    Some(chars.next().map_or("", |(i, _)| &s[i..]))
}

fn skip_spaces(s: &str) -> &str {
    s.trim_start_matches(is_re2_space)
}

/// `\s+`.
fn spaces1(s: &str) -> Option<&str> {
    let rest = skip_spaces(s);
    (rest.len() < s.len()).then_some(rest)
}

/// The tail of one wrapper pattern after the shell's name: for PowerShell
/// `(?:\.exe)?"?\s+(?:-NoProfile\s+)?-Command\s+<quote>`, for the others
/// `"?\s+-l?c\s+<quote>`. Every choice in it is decided by the next character, so
/// trying the greedy branch first finds RE2's match. Returns the text after the quote.
fn wrapper_tail(s: &str, powershell: bool, quote: char) -> Option<&str> {
    let mut s = s;
    if powershell && let Some(rest) = literal(s, ".exe") {
        s = rest;
    }
    s = s.strip_prefix('"').unwrap_or(s);
    s = spaces1(s)?;
    if powershell {
        if let Some(rest) = literal(s, "-NoProfile").and_then(spaces1) {
            s = rest;
        }
        s = literal(s, "-Command")?;
    } else {
        s = s.strip_prefix('-')?;
        if let Some(rest) = literal(s, "l") {
            s = rest;
        }
        s = literal(s, "c")?;
    }
    s = spaces1(s)?;
    s.strip_prefix(quote)
}

/// One of Go's `codexWrappers`:
/// `(?is)^\s*"?[^"]*?(?:<shells>)<tail>(.*)<quote>\s*$`. The closing quote is the last
/// character before the trailing spaces; the lazy `[^"]*?` makes the first shell name
/// whose tail matches win.
fn match_wrapper<'a>(
    command: &'a str,
    shells: &[&str],
    powershell: bool,
    quote: char,
) -> Option<&'a str> {
    let body_end = command.trim_end_matches(is_re2_space);
    let close = body_end.strip_suffix(quote)?.len();
    let mut start = skip_spaces(command);
    start = start.strip_prefix('"').unwrap_or(start);
    for (offset, c) in start.char_indices() {
        let at = &start[offset..];
        for shell in shells {
            if let Some(after) = literal(at, shell).and_then(|r| wrapper_tail(r, powershell, quote))
            {
                let open = command.len() - after.len();
                if open <= close {
                    return Some(&command[open..close]);
                }
            }
        }
        if c == '"' {
            break;
        }
    }
    None
}

/// Go's `DisplayCommand`: unwraps Codex's PowerShell or bash wrapper, so the command the
/// model wrote is shown.
#[must_use]
pub fn display_command(command: &str) -> String {
    let wrappers: [(&[&str], bool, char); 4] = [
        (&["powershell", "pwsh"], true, '\''),
        (&["powershell", "pwsh"], true, '"'),
        (&["bash", "sh", "zsh"], false, '\''),
        (&["bash", "sh", "zsh"], false, '"'),
    ];
    for (shells, powershell, quote) in wrappers {
        if let Some(inner) = match_wrapper(command, shells, powershell, quote) {
            // PowerShell doubles a quote to escape it inside a same-quoted string.
            return if quote == '\'' {
                inner.replace("''", "'")
            } else {
                inner.replace("\\\"", "\"")
            };
        }
    }
    command.to_owned()
}

/// Maps `codex exec --json` lines (Go: `CodexMapper`).
#[derive(Debug)]
pub struct CodexMapper {
    base: MapperBase,
}

impl CodexMapper {
    /// A mapper rooted at `cwd`.
    #[must_use]
    pub fn new(cwd: &str) -> Self {
        Self {
            base: MapperBase::new(cwd),
        }
    }

    fn item(&mut self, item: &Map, done: bool) -> Vec<Event> {
        let itype = as_str(item.get("type"));
        let iid = str_of(item, "id", "");
        match itype {
            "agent_message" => {
                if !done {
                    return Vec::new();
                }
                return self.base.text(&str_of(item, "text", ""), true);
            }
            "reasoning" => {
                if !done {
                    return Vec::new();
                }
                return vec![Event::new(
                    REASONING_DELTA,
                    data([("text", text(str_of(item, "text", "")))]),
                )];
            }
            "command_execution" => {
                if !done {
                    let raw = str_of(item, "command", "");
                    return vec![Event::new(
                        TOOL_STARTED,
                        data([
                            ("id", text(iid)),
                            ("name", text("shell")),
                            (
                                "input",
                                Value::Object(data([
                                    ("command", text(display_command(&raw))),
                                    ("raw_command", text(raw)),
                                ])),
                            ),
                        ]),
                    )];
                }
                let mut events = Vec::new();
                if truthy(item.get("aggregated_output")) {
                    events.push(Event::new(
                        TOOL_OUTPUT,
                        data([
                            ("id", text(&iid)),
                            ("chunk", text(str_of(item, "aggregated_output", ""))),
                        ]),
                    ));
                }
                let ok = matches!(item.get("exit_code"), Some(Value::Number(code)) if *code == 0.0);
                events.push(Event::new(
                    TOOL_FINISHED,
                    data([("id", text(iid)), ("ok", Value::Bool(ok))]),
                ));
                return events;
            }
            "file_change" => return self.file_change(item, &iid, done),
            "error" => {
                // Item-level errors are warnings; the turn goes on.
                if !done {
                    return Vec::new();
                }
                return vec![Event::new(
                    NOTICE,
                    data([("message", text(str_of(item, "message", "")))]),
                )];
            }
            _ => {}
        }
        // mcp_tool_call, web_search, todo_list and anything newer: show it generically.
        if !done {
            let name = if itype.is_empty() { "tool" } else { itype };
            return vec![Event::new(
                TOOL_STARTED,
                data([
                    ("id", text(iid)),
                    ("name", text(name)),
                    ("input", Value::Object(Map::new())),
                ]),
            )];
        }
        let ok = str_of(item, "status", "") != "failed";
        vec![Event::new(
            TOOL_FINISHED,
            data([("id", text(iid)), ("ok", Value::Bool(ok))]),
        )]
    }

    fn file_change(&mut self, item: &Map, iid: &str, done: bool) -> Vec<Event> {
        let empty = Map::new();
        let changes: Vec<&Map> = list_of(item, "changes")
            .iter()
            .map(|c| match c {
                Value::Object(m) => m,
                _ => &empty,
            })
            .collect();
        if !done {
            let paths = changes
                .iter()
                .map(|c| text(self.base.rel_path(&str_of(c, "path", ""))))
                .collect();
            return vec![Event::new(
                TOOL_STARTED,
                data([
                    ("id", text(iid)),
                    ("name", text("edit")),
                    (
                        "input",
                        Value::Object(data([("paths", Value::Array(paths))])),
                    ),
                ]),
            )];
        }
        let ok = str_of(item, "status", "") == "completed";
        let mut events = Vec::new();
        if ok {
            for c in changes {
                events.push(Event::new(
                    FILE_CHANGED,
                    data([
                        ("path", text(self.base.rel_path(&str_of(c, "path", "")))),
                        ("kind", text(str_of(c, "kind", "update"))),
                    ]),
                ));
            }
        }
        events.push(Event::new(
            TOOL_FINISHED,
            data([("id", text(iid)), ("ok", Value::Bool(ok))]),
        ));
        events
    }
}

impl super::Mapper for CodexMapper {
    fn feed(&mut self, obj: &Map) -> Vec<Event> {
        let kind = as_str(obj.get("type"));
        match kind {
            "thread.started" => {
                as_str(obj.get("thread_id")).clone_into(&mut self.base.session);
                vec![Event::new(
                    SESSION_STARTED,
                    data([
                        ("backend_session_id", or_nil(&self.base.session)),
                        ("model", Value::Null),
                    ]),
                )]
            }
            "item.started" | "item.completed" => {
                self.item(map_of(obj, "item"), kind == "item.completed")
            }
            "turn.completed" => {
                let u = map_of(obj, "usage");
                let mut events = vec![Event::new(
                    USAGE,
                    data([
                        ("input_tokens", number(int_of(u.get("input_tokens")))),
                        (
                            "cached_input_tokens",
                            number(int_of(u.get("cached_input_tokens"))),
                        ),
                        ("output_tokens", number(int_of(u.get("output_tokens")))),
                        ("cost_usd", Value::Null), // covered by the subscription
                    ]),
                )];
                events.extend(self.base.complete("end_turn"));
                events
            }
            "error" => self
                .base
                .err(&str_of(obj, "message", "Codex reported an error")),
            "turn.failed" => {
                let mut events = Vec::new();
                if !self.base.errored {
                    events = self
                        .base
                        .err(&str_of(map_of(obj, "error"), "message", "Turn failed"));
                }
                events.extend(self.base.complete("error"));
                events
            }
            _ => Vec::new(),
        }
    }

    fn finish(&mut self, exit_code: i64, stderr: &str) -> Vec<Event> {
        self.base.finish(exit_code, stderr)
    }

    fn session_id(&self) -> &str {
        &self.base.session
    }
}

/// Builds `codex exec` commands (Go: `CodexBackend`).
#[derive(Clone, Copy, Debug, Default)]
pub struct CodexBackend;

impl CliBackend for CodexBackend {
    fn build_command(&self, prompt: &str, opts: &Options) -> BuiltCommand {
        let sandbox = codex_sandbox(permission_or_edit(&opts.permission));
        let mut common = vec!["--json".to_owned(), "--skip-git-repo-check".to_owned()];
        if !opts.model.is_empty() {
            common.extend(["-m".to_owned(), opts.model.clone()]);
        }
        if !opts.effort.is_empty() {
            let effort = format!("model_reasoning_effort={}", opts.effort);
            common.extend(["-c".to_owned(), effort]);
        }
        let mut argv: Vec<String> = vec!["codex".to_owned(), "exec".to_owned()];
        if opts.session_id.is_empty() {
            argv.extend(common);
            argv.extend(["-s".to_owned(), sandbox.to_owned(), "-".to_owned()]);
        } else {
            // `exec resume` has no -s or -C: the sandbox goes through config, the folder
            // is our cwd.
            argv.push("resume".to_owned());
            argv.extend(common);
            argv.extend([
                "-c".to_owned(),
                format!("sandbox_mode={sandbox}"),
                opts.session_id.clone(),
                "-".to_owned(),
            ]);
        }
        (argv, Some(prompt.to_owned()))
    }

    fn new_mapper(&self, cwd: &str) -> Box<dyn super::Mapper> {
        Box::new(CodexMapper::new(cwd))
    }
}

/// Go's `NewCodex`: the `codex exec` player.
///
/// # Errors
///
/// As [`CliPlayer::new`].
pub fn new_codex(opts: Options) -> Result<CliPlayer, NewPlayerError> {
    CliPlayer::new(CODEX_ID, Box::new(CodexBackend), opts)
}
