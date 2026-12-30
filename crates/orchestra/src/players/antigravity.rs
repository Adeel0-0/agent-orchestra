//! Google AI Pro / Ultra through the official Antigravity CLI (`agy`, headless
//! stream-json) (Go: `internal/players/antigravity.go`, which lists what the recorded
//! runs in `testdata/agy_*.jsonl` showed).

use std::collections::BTreeSet;

use super::cliplayer::BuiltCommand;
use super::jsonvalues::{
    as_str, dumps_json, int_of, list_of, map_of, number, or_nil, py_str, str_of, truthy,
};
use super::{
    CliBackend, CliPlayer, Event, FILE_CHANGED, Map, MapperBase, NOTICE, NewPlayerError, Options,
    SESSION_STARTED, TOOL_FINISHED, TOOL_OUTPUT, TOOL_STARTED, USAGE, data, permission_or_edit,
    text,
};
use crate::gojson::Value;

/// The registry id.
pub const ANTIGRAVITY_ID: &str = "antigravity";
/// The name shown to users.
pub const ANTIGRAVITY_DISPLAY_NAME: &str = "Antigravity (Google AI Pro)";
/// The program looked up on `PATH`.
pub const ANTIGRAVITY_EXECUTABLE: &str = "agy";
/// How to install it.
pub const ANTIGRAVITY_INSTALL_HINT: &str =
    "irm https://antigravity.google/cli/install.ps1 | iex   (PowerShell)";
/// How to log in.
pub const ANTIGRAVITY_LOGIN_HINT: &str =
    "agy   (sign in once with the Google account that has AI Pro)";

fn is_write_tool(name: &str) -> bool {
    matches!(
        name,
        "edit_file"
            | "write_file"
            | "write_to_file"
            | "replace_file_content"
            | "multi_replace_file_content"
            | "sed_file"
            | "notebook_edit"
    )
}

const PATH_KEYS: [&str; 6] = [
    "Path",
    "TargetFile",
    "AbsolutePath",
    "FilePath",
    "path",
    "file_path",
];

const DENIED_HINT: &str = "Antigravity stopped because it needed permission it cannot ask for in this mode. \
    Use --permission edit to let it run commands in its sandbox, or full for no limits.";

fn path_from(params: &Map) -> &str {
    PATH_KEYS
        .iter()
        .map(|key| as_str(params.get(*key)))
        .find(|s| !s.is_empty())
        .unwrap_or("")
}

/// Go's `strconv.Atoi` for a step index: optional sign and decimal digits that fit.
fn atoi(s: &str) -> Option<i64> {
    let digits = s.strip_prefix(['+', '-']).unwrap_or(s);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

/// Maps agy stream-json lines (Go: `AntigravityMapper`).
#[derive(Debug)]
pub struct AntigravityMapper {
    base: MapperBase,
    tools_started: BTreeSet<i64>,
    tools_done: BTreeSet<i64>,
    /// `agent_response` steps that have produced text.
    text_steps: BTreeSet<i64>,
}

impl AntigravityMapper {
    /// A mapper rooted at `cwd`.
    #[must_use]
    pub fn new(cwd: &str) -> Self {
        Self {
            base: MapperBase::new(cwd),
            tools_started: BTreeSet::new(),
            tools_done: BTreeSet::new(),
            text_steps: BTreeSet::new(),
        }
    }

    fn result(&mut self, res: &Map) -> Vec<Event> {
        let u = map_of(res, "usage");
        let cached = int_of(u.get("cache_read_tokens"));
        let mut events = vec![Event::new(
            USAGE,
            data([
                (
                    "input_tokens",
                    number(int_of(u.get("input_tokens")).wrapping_add(cached)),
                ),
                ("cached_input_tokens", number(cached)),
                // Already includes thinking tokens.
                ("output_tokens", number(int_of(u.get("output_tokens")))),
                ("cost_usd", Value::Null), // covered by the subscription
            ]),
        )];
        if self.base.session.is_empty() {
            as_str(res.get("conversation_id")).clone_into(&mut self.base.session);
        }
        let mut denied = 0;
        for d in list_of(res, "denied_actions") {
            let empty = Map::new();
            let dm = match d {
                Value::Object(m) => m,
                _ => &empty,
            };
            let name = if truthy(dm.get("display_name")) {
                py_str(dm.get("display_name").unwrap_or(&Value::Null))
            } else if truthy(dm.get("action")) {
                py_str(dm.get("action").unwrap_or(&Value::Null))
            } else {
                "tool".to_owned()
            };
            denied += 1;
            events.push(Event::new(
                NOTICE,
                data([("message", text(format!("Permission denied: {name}")))]),
            ));
        }
        let status = go_to_upper(&str_of(res, "status", "SUCCESS"));
        match status.as_str() {
            "SUCCESS" => {
                if !self.base.text_started() {
                    let response = str_of(res, "response", "");
                    if !response.is_empty() {
                        events.extend(self.base.text(&response, false));
                    } else if denied > 0 {
                        // Headless agy stops the turn when it is refused; say why.
                        events.push(Event::new(NOTICE, data([("message", text(DENIED_HINT))])));
                    }
                }
                events.extend(self.base.complete("end_turn"));
                return events;
            }
            "CANCELED" | "CANCELLED" | "INTERRUPTED" => {
                events.extend(self.base.complete("cancelled"));
                return events;
            }
            _ => {}
        }
        let msg = match res.get("error") {
            Some(e) if truthy(Some(e)) => py_str(e),
            _ => format!("Antigravity run ended with status {status}"),
        };
        events.extend(self.base.err(&msg));
        events.extend(self.base.complete("error"));
        events
    }

    fn step(&mut self, step: &Map) -> Vec<Event> {
        let index = match step.get("step_index") {
            Some(Value::Number(x)) => super::jsonvalues::go_int64(*x),
            Some(Value::String(s)) => atoi(s).unwrap_or(-1),
            _ => -1,
        };
        let state = str_of(step, "state", "");
        let finished = state == "DONE" || state == "ERROR";
        match as_str(step.get("step_type")) {
            "agent_response" => {
                let delta = str_of(step, "text_delta", "");
                if delta.is_empty() {
                    return Vec::new();
                }
                let first = self.text_steps.insert(index);
                self.base.text(&delta, first)
            }
            "tool" => self.tool(step, index, &state, finished),
            _ => Vec::new(),
        }
    }

    fn tool(&mut self, step: &Map, index: i64, state: &str, finished: bool) -> Vec<Event> {
        let info = map_of(step, "tool_info");
        let mut name = str_of(step, "tool_name", "");
        if name.is_empty() {
            name = str_of(info, "name", "");
        }
        if name.is_empty() {
            "tool".clone_into(&mut name);
        }
        let params = map_of(info, "parameters");
        let tid = index.to_string();
        let mut events = Vec::new();
        if self.tools_started.insert(index) {
            events.push(Event::new(
                TOOL_STARTED,
                data([
                    ("id", text(&tid)),
                    ("name", text(&name)),
                    ("input", Value::Object(params.clone())),
                ]),
            ));
        }
        if finished && self.tools_done.insert(index) {
            let err_val = info.get("error");
            let ok = state == "DONE" && !truthy(err_val);
            if truthy(info.get("output")) {
                let out = py_str(info.get("output").unwrap_or(&Value::Null));
                events.push(Event::new(
                    TOOL_OUTPUT,
                    data([("id", text(&tid)), ("chunk", text(out))]),
                ));
            } else if let Some(Value::Object(em)) = err_val
                && truthy(em.get("message"))
            {
                let out = py_str(em.get("message").unwrap_or(&Value::Null));
                events.push(Event::new(
                    TOOL_OUTPUT,
                    data([("id", text(&tid)), ("chunk", text(out))]),
                ));
            }
            let path = path_from(params);
            if ok && is_write_tool(&name) && !path.is_empty() {
                events.push(Event::new(
                    FILE_CHANGED,
                    data([
                        ("path", text(self.base.rel_path(path))),
                        ("kind", text("update")),
                    ]),
                ));
            }
            events.push(Event::new(
                TOOL_FINISHED,
                data([("id", text(tid)), ("ok", Value::Bool(ok))]),
            ));
        }
        events
    }
}

/// Go's `strings.ToUpper`: each character on its own (`unicode.ToUpper`, Unicode's
/// simple mapping), so `ß` stays. Rust only has the full mapping; where that gives
/// several characters, the simple one is the Greek letters with ypogegrammeni below
/// (the only ones with a single-character simple mapping), else none.
fn go_to_upper(s: &str) -> String {
    s.chars()
        .map(|c| {
            let simple = match u32::from(c) {
                n @ (0x1f80..=0x1f87 | 0x1f90..=0x1f97 | 0x1fa0..=0x1fa7) => char::from_u32(n + 8),
                0x1fb3 => Some('\u{1fbc}'),
                0x1fc3 => Some('\u{1fcc}'),
                0x1ff3 => Some('\u{1ffc}'),
                _ => None,
            };
            if let Some(simple) = simple {
                return simple;
            }
            let mut u = c.to_uppercase();
            match (u.next(), u.next()) {
                (Some(one), None) => one,
                _ => c,
            }
        })
        .collect()
}

impl super::Mapper for AntigravityMapper {
    fn feed(&mut self, obj: &Map) -> Vec<Event> {
        match as_str(obj.get("event")) {
            "init" => {
                as_str(obj.get("conversation_id")).clone_into(&mut self.base.session);
                vec![Event::new(
                    SESSION_STARTED,
                    data([
                        ("backend_session_id", or_nil(&self.base.session)),
                        (
                            "model",
                            map_of(obj, "init")
                                .get("model")
                                .cloned()
                                .unwrap_or(Value::Null),
                        ),
                    ]),
                )]
            }
            "step_update" => self.step(map_of(obj, "step_update")),
            "result" => self.result(map_of(obj, "result")),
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

/// Builds headless `agy` commands (Go: `AntigravityBackend`).
#[derive(Clone, Copy, Debug, Default)]
pub struct AntigravityBackend;

impl CliBackend for AntigravityBackend {
    /// The prompt goes on stdin as one stream-json message: no command-line length
    /// limit, and nothing in the prompt can be read as a flag.
    fn build_command(&self, prompt: &str, opts: &Options) -> BuiltCommand {
        let mut argv: Vec<String> = [
            "agy",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
        ]
        .map(str::to_owned)
        .to_vec();
        match permission_or_edit(&opts.permission) {
            "read-only" => argv.extend(["--mode".to_owned(), "plan".to_owned()]),
            // Default mode + sandbox: edits and sandboxed commands.
            "edit" => argv.push("--sandbox".to_owned()),
            _ => argv.push("--dangerously-skip-permissions".to_owned()),
        }
        if !opts.model.is_empty() {
            argv.extend(["--model".to_owned(), opts.model.clone()]);
        }
        if !opts.effort.is_empty() {
            argv.extend(["--effort".to_owned(), opts.effort.clone()]);
        }
        if !opts.session_id.is_empty() {
            argv.extend(["--conversation".to_owned(), opts.session_id.clone()]);
        }
        // Built by hand to keep Python's key order.
        let stdin = format!(
            "{{\"event\": \"user\", \"message\": {{\"content\": {}}}}}\n",
            dumps_json(&text(prompt))
        );
        (argv, Some(stdin))
    }

    fn new_mapper(&self, cwd: &str) -> Box<dyn super::Mapper> {
        Box::new(AntigravityMapper::new(cwd))
    }
}

/// Go's `NewAntigravity`.
///
/// # Errors
///
/// As [`CliPlayer::new`].
pub fn new_antigravity(opts: Options) -> Result<CliPlayer, NewPlayerError> {
    CliPlayer::new(ANTIGRAVITY_ID, Box::new(AntigravityBackend), opts)
}
