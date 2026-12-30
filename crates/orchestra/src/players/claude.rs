//! Claude Pro / Max through the official Claude Code CLI (`claude -p --output-format
//! stream-json`) (Go: `internal/players/claude.go`).
//!
//! Event shapes were recorded from Claude Code 2.1.319 (`testdata/claude_tool.jsonl`):
//! `system/init`, `assistant` (text, thinking, `tool_use`), `user` (`tool_result`) and
//! `result`.

use std::collections::BTreeMap;

use super::cliplayer::{BuiltCommand, CommandError};
use super::jsonvalues::{as_str, int_of, list_of, map_of, number, or_nil, py_str, str_of, truthy};
use super::{
    CliBackend, CliPlayer, Event, FILE_CHANGED, Image, Map, MapperBase, NOTICE, NewPlayerError,
    Options, REASONING_DELTA, SESSION_STARTED, TOOL_FINISHED, TOOL_OUTPUT, TOOL_STARTED, USAGE,
    data, permission_or_edit, text,
};
use crate::core::config::PathError;
use crate::gojson::{self, Value};

/// The registry id.
pub const CLAUDE_ID: &str = "claude";
/// The name shown to users.
pub const CLAUDE_DISPLAY_NAME: &str = "Claude Code";
/// The program looked up on `PATH`.
pub const CLAUDE_EXECUTABLE: &str = "claude";
/// How to install it.
pub const CLAUDE_INSTALL_HINT: &str = "npm install -g @anthropic-ai/claude-code";
/// How to log in.
pub const CLAUDE_LOGIN_HINT: &str = "claude  (then /login)";
/// Prints JSON with `loggedIn`.
pub const CLAUDE_LOGIN_CHECK: [&str; 3] = ["claude", "auth", "status"];

/// Claude Code's own word for the account's default model.
pub(super) const DEFAULT_MODEL: &str = "default";

/// `edit` is Claude Code's auto mode (owner decision, 2026-11-21; see the Go source).
fn claude_permission(p: &str) -> &'static str {
    match p {
        "read-only" => "plan",
        "edit" => "auto",
        "full" => "bypassPermissions",
        _ => "",
    }
}

fn is_edit_tool(name: &str) -> bool {
    matches!(name, "Edit" | "Write" | "MultiEdit" | "NotebookEdit")
}

/// Go's `claudeResultText`.
fn result_text(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|item| match item {
                Value::Object(m) => Some(str_of(m, "text", "")),
                _ => None,
            })
            .collect(),
        _ => String::new(),
    }
}

/// Maps Claude Code stream-json lines (Go: `ClaudeMapper`).
#[derive(Debug)]
pub struct ClaudeMapper {
    base: MapperBase,
    /// `tool_use` id to path, for `file.changed` on success.
    edits: BTreeMap<String, String>,
}

impl ClaudeMapper {
    /// A mapper rooted at `cwd`.
    #[must_use]
    pub fn new(cwd: &str) -> Self {
        Self {
            base: MapperBase::new(cwd),
            edits: BTreeMap::new(),
        }
    }

    fn content_blocks(obj: &Map) -> &[Value] {
        list_of(map_of(obj, "message"), "content")
    }

    fn assistant(&mut self, obj: &Map) -> Vec<Event> {
        let mut events = Vec::new();
        for block in Self::content_blocks(obj) {
            let Value::Object(block) = block else {
                continue;
            };
            match block.get("type") {
                Some(Value::String(t)) if t == "text" => {
                    events.extend(self.base.text(&str_of(block, "text", ""), true));
                }
                Some(Value::String(t)) if t == "thinking" => events.push(Event::new(
                    REASONING_DELTA,
                    data([("text", text(str_of(block, "thinking", "")))]),
                )),
                Some(Value::String(t)) if t == "tool_use" => {
                    let input = match block.get("input") {
                        Some(v) if truthy(Some(v)) => v.clone(),
                        _ => Value::Object(Map::new()),
                    };
                    let (id, name) = (str_of(block, "id", ""), str_of(block, "name", ""));
                    if is_edit_tool(&name)
                        && let Value::Object(input) = &input
                    {
                        let mut path = str_of(input, "file_path", "");
                        if path.is_empty() {
                            path = str_of(input, "notebook_path", "");
                        }
                        if !path.is_empty() {
                            self.edits.insert(id.clone(), path);
                        }
                    }
                    events.push(Event::new(
                        TOOL_STARTED,
                        data([("id", text(id)), ("name", text(name)), ("input", input)]),
                    ));
                }
                _ => {}
            }
        }
        events
    }

    fn user(&mut self, obj: &Map) -> Vec<Event> {
        let mut events = Vec::new();
        for block in Self::content_blocks(obj) {
            let Value::Object(block) = block else {
                continue;
            };
            if as_str(block.get("type")) != "tool_result" {
                continue;
            }
            let tid = str_of(block, "tool_use_id", "");
            let success = !truthy(block.get("is_error"));
            let output = result_text(block.get("content"));
            if !output.is_empty() {
                events.push(Event::new(
                    TOOL_OUTPUT,
                    data([("id", text(&tid)), ("chunk", text(&output))]),
                ));
            }
            if success && let Some(path) = self.edits.remove(&tid) {
                // Claude's Write reports "File created successfully at: ..." for a new file.
                let kind = if go_lower_starts_with(output.trim_start(), "file created") {
                    "add"
                } else {
                    "update"
                };
                events.push(Event::new(
                    FILE_CHANGED,
                    data([
                        ("path", text(self.base.rel_path(&path))),
                        ("kind", text(kind)),
                    ]),
                ));
            }
            events.push(Event::new(
                TOOL_FINISHED,
                data([("id", text(tid)), ("ok", Value::Bool(success))]),
            ));
        }
        events
    }

    fn result(&mut self, obj: &Map) -> Vec<Event> {
        let u = map_of(obj, "usage");
        let input = int_of(u.get("input_tokens"))
            .wrapping_add(int_of(u.get("cache_creation_input_tokens")))
            .wrapping_add(int_of(u.get("cache_read_input_tokens")));
        let mut events = vec![Event::new(
            USAGE,
            data([
                ("input_tokens", number(input)),
                (
                    "cached_input_tokens",
                    number(int_of(u.get("cache_read_input_tokens"))),
                ),
                ("output_tokens", number(int_of(u.get("output_tokens")))),
                // What the run would cost at API prices; a subscription does not bill it.
                (
                    "cost_usd",
                    obj.get("total_cost_usd").cloned().unwrap_or(Value::Null),
                ),
            ]),
        )];
        for denial in list_of(obj, "permission_denials") {
            let empty = Map::new();
            let denial = match denial {
                Value::Object(m) => m,
                _ => &empty,
            };
            events.push(Event::new(
                NOTICE,
                data([(
                    "message",
                    text(format!(
                        "Permission denied: {}",
                        str_of(denial, "tool_name", "tool")
                    )),
                )]),
            ));
        }
        if truthy(obj.get("is_error")) {
            let msg = if truthy(obj.get("result")) {
                py_str(obj.get("result").unwrap_or(&Value::Null))
            } else if truthy(obj.get("subtype")) {
                py_str(obj.get("subtype").unwrap_or(&Value::Null))
            } else {
                "Claude reported an error".to_owned()
            };
            events.extend(self.base.err(&msg));
            events.extend(self.base.complete("error"));
            return events;
        }
        let reason = match obj.get("stop_reason") {
            Some(v) if truthy(Some(v)) => py_str(v),
            _ => "end_turn".to_owned(),
        };
        events.extend(self.base.complete(&reason));
        events
    }
}

impl super::Mapper for ClaudeMapper {
    fn feed(&mut self, obj: &Map) -> Vec<Event> {
        match as_str(obj.get("type")) {
            "system" if as_str(obj.get("subtype")) == "init" => {
                as_str(obj.get("session_id")).clone_into(&mut self.base.session);
                vec![Event::new(
                    SESSION_STARTED,
                    data([
                        ("backend_session_id", or_nil(&self.base.session)),
                        ("model", obj.get("model").cloned().unwrap_or(Value::Null)),
                    ]),
                )]
            }
            "assistant" => self.assistant(obj),
            "user" => self.user(obj),
            "result" => self.result(obj),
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

/// Builds `claude -p` commands (Go: `ClaudeBackend`).
#[derive(Clone, Copy, Debug, Default)]
pub struct ClaudeBackend;

impl CliBackend for ClaudeBackend {
    fn build_command(&self, prompt: &str, opts: &Options) -> BuiltCommand {
        let mut argv: Vec<String> = [
            "claude",
            "-p",
            "--output-format",
            "stream-json",
            "--verbose",
            "--permission-mode",
            claude_permission(permission_or_edit(&opts.permission)),
        ]
        .map(str::to_owned)
        .to_vec();
        if !opts.model.is_empty() {
            argv.extend(["--model".to_owned(), opts.model.clone()]);
        } else if opts.model_reset && !opts.session_id.is_empty() {
            // Without it a resumed conversation keeps the model it had last (tried with
            // Claude Code 2.1.355). The effort needs no such word: it starts anew.
            argv.extend(["--model".to_owned(), DEFAULT_MODEL.to_owned()]);
        }
        if !opts.effort.is_empty() {
            argv.extend(["--effort".to_owned(), opts.effort.clone()]);
        }
        if !opts.session_id.is_empty() {
            argv.extend(["--resume".to_owned(), opts.session_id.clone()]);
        }
        (argv, Some(prompt.to_owned()))
    }

    fn new_mapper(&self, cwd: &str) -> Box<dyn super::Mapper> {
        Box::new(ClaudeMapper::new(cwd))
    }

    fn accepts_images(&self) -> bool {
        true
    }

    /// The prompt and images as one stream-json user message, the input format Claude
    /// Code accepts for images in print mode. The images go on stdin as base64.
    fn build_image_command(
        &self,
        prompt: &str,
        images: &[Image],
        opts: &Options,
    ) -> Result<BuiltCommand, CommandError> {
        let (mut argv, _) = self.build_command(prompt, opts);
        argv.extend(["--input-format".to_owned(), "stream-json".to_owned()]);
        let mut content = vec![Value::Object(data([
            ("type", text("text")),
            ("text", text(prompt)),
        ]))];
        for img in images {
            let bytes = std::fs::read(&img.path)
                .map_err(|err| CommandError(PathError::new("open", &img.path, err).to_string()))?;
            content.push(Value::Object(data([
                ("type", text("image")),
                (
                    "source",
                    Value::Object(data([
                        ("type", text("base64")),
                        ("media_type", text(&img.media_type)),
                        ("data", text(base64(&bytes))),
                    ])),
                ),
            ])));
        }
        let message = Value::Object(data([
            ("type", text("user")),
            (
                "message",
                Value::Object(data([
                    ("role", text("user")),
                    ("content", Value::Array(content)),
                ])),
            ),
        ]));
        // Go's json.Marshal: compact, HTML characters escaped.
        let mut line = String::new();
        gojson::encode_compact(&message, true, &mut line)
            .map_err(|err| CommandError(err.to_string()))?;
        line.push('\n');
        Ok((argv, Some(line)))
    }
}

/// Go's `strings.HasPrefix(strings.ToLower(s), prefix)` for an ASCII lowercase prefix.
/// Go lowers each character on its own (`unicode.ToLower`), so `İ` becomes `i`.
fn go_lower_starts_with(s: &str, prefix: &str) -> bool {
    let mut lowered = s.chars().map(super::jsonvalues::go_lower_char);
    prefix.chars().all(|p| lowered.next() == Some(p))
}

/// Go's `base64.StdEncoding.EncodeToString`.
pub(crate) fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for (i, shift) in [18, 12, 6, 0].into_iter().enumerate() {
            if i <= chunk.len() {
                out.push(char::from(ALPHABET[((n >> shift) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Go's `NewClaude`.
///
/// # Errors
///
/// As [`CliPlayer::new`].
pub fn new_claude(opts: Options) -> Result<CliPlayer, NewPlayerError> {
    CliPlayer::new(CLAUDE_ID, Box::new(ClaudeBackend), opts)
}
