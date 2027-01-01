//! One app-server turn: the messages read and written while it runs (Go: `codexTurn`
//! in `internal/players/codexapp.go`).

use super::*;

/// The state of one turn while its messages are read (Go: `codexTurn`).
pub(super) struct Turn<'a> {
    pub(super) p: &'a CodexAppPlayer,
    pub(super) conn: &'a dyn RpcConn,
    pub(super) emit: Emit<'a>,
    pub(super) cwd: String,
    pub(super) next_id: i64,
    pub(super) waiting: HashMap<i64, String>,
    /// The thread and turn ids, read by the cancel thread.
    pub(super) ids: Arc<Mutex<(String, String)>>,
    pub(super) thread_id: String,
    /// Thread and `fileChange` item id to paths.
    pub(super) files: HashMap<(String, String), Vec<String>>,
    /// Input, output and cached input tokens of this turn.
    pub(super) usage: [i64; 3],
    /// Makes approval ids unique across turns (server ids restart at 0).
    pub(super) nonce: String,
    pub(super) images: &'a [Image],
    pub(super) done: bool,
    pub(super) failure: String,
}

impl Turn<'_> {
    fn write(&self, msg: &Value) -> Result<(), String> {
        write_rpc(self.conn, msg)
    }

    pub(super) fn request(&mut self, method: &str, params: Map) -> Result<(), String> {
        self.next_id += 1;
        self.waiting.insert(self.next_id, method.to_owned());
        self.write(&Value::Object(data([
            ("jsonrpc", text("2.0")),
            ("id", number(self.next_id)),
            ("method", text(method)),
            ("params", Value::Object(params)),
        ])))
    }

    pub(super) fn emit(&mut self, e: Event) {
        (self.emit)(e);
    }

    /// Reacts to one message from the app server.
    pub(super) fn handle(&mut self, prompt: &str, msg: &Map) {
        let method = as_str(msg.get("method"));
        let params = map_of(msg, "params");
        match (method.is_empty(), msg.get("id")) {
            (false, Some(id)) => self.server_request(method, id, params),
            (false, None) => self.notification(method, params),
            (true, Some(id)) => self.response(id, msg, prompt),
            (true, None) => {}
        }
    }

    fn response(&mut self, raw_id: &Value, msg: &Map, prompt: &str) {
        let Value::Number(id) = raw_id else { return };
        let method = self.waiting.remove(&go_int64(*id)).unwrap_or_default();
        let failed = as_map(msg.get("error"));
        if failed.is_some() && matches!(method.as_str(), "config/read" | "model/list") {
            // An older Codex. The turn itself can go on.
            let opts = self.p.opts();
            let policy = approval_policy(permission_or_edit(&opts.permission));
            self.own_model_unknown();
            self.open_thread(&opts, policy, "");
            return;
        }
        if let Some(err) = failed {
            self.failure = format!(
                "codex app-server {method} failed: {}",
                go_v(err.get("message").unwrap_or(&Value::Null))
            );
            return;
        }
        let result = map_of(msg, "result");
        let opts = self.p.opts();
        let policy = approval_policy(permission_or_edit(&opts.permission));
        match method.as_str() {
            "initialize" => {
                let _sent = self.write(&Value::Object(data([
                    ("jsonrpc", text("2.0")),
                    ("method", text("initialized")),
                ])));
                // A resumed thread keeps its last model and effort when no model is named
                // (tried with codex-cli 0.166.0). To go back to Codex's own, its name has to
                // be found out first; the effort then starts anew by itself.
                let reset = opts.model_reset || opts.effort_reset;
                if reset && opts.model.is_empty() && !opts.session_id.is_empty() {
                    self.ask("config/read", data([("cwd", text(&opts.cwd))]));
                } else {
                    self.open_thread(&opts, policy, &opts.model);
                }
            }
            "config/read" => match as_str(map_of(result, "config").get("model")) {
                "" => self.ask("model/list", Map::new()),
                own => self.open_thread(&opts, policy, own),
            },
            "model/list" => {
                let own = as_slice(result.get("data"))
                    .iter()
                    .filter_map(|model| as_map(Some(model)))
                    .find(|model| model.get("isDefault") == Some(&Value::Bool(true)))
                    .map_or("", |model| as_str(model.get("id")));
                if own.is_empty() {
                    self.own_model_unknown();
                }
                self.open_thread(&opts, policy, own);
            }
            "thread/start" | "thread/resume" => self.thread_started(result, policy, prompt),
            "turn/start" => {
                let id = as_str(map_of(result, "turn").get("id")).to_owned();
                self.ids.lock().unwrap_or_else(PoisonError::into_inner).1 = id;
            }
            _ => {}
        }
    }

    /// Sends a request whose failure to be written ends the turn.
    fn ask(&mut self, method: &str, params: Map) {
        if let Err(err) = self.request(method, params) {
            self.failure = err;
        }
    }

    /// Starts or resumes the thread with `model`, or with none if it is empty.
    fn open_thread(&mut self, opts: &Options, policy: [&str; 3], model: &str) {
        let mut params = data([
            ("cwd", text(&opts.cwd)),
            ("sandbox", text(policy[0])),
            ("approvalPolicy", text(policy[1])),
        ]);
        if !model.is_empty() {
            params.insert("model".to_owned(), text(model));
        }
        let mut next = "thread/start";
        if !opts.session_id.is_empty() {
            next = "thread/resume";
            params.insert("threadId".to_owned(), text(&opts.session_id));
        }
        self.ask(next, params);
    }

    /// Says that the conversation goes on with the model it had.
    fn own_model_unknown(&mut self) {
        self.emit(Event::new(
            NOTICE,
            data([(
                "message",
                text("Codex did not say which model is its own, so this conversation keeps the last one. Choose a model to change it."),
            )]),
        ));
    }

    fn thread_started(&mut self, result: &Map, policy: [&str; 3], prompt: &str) {
        // Codex falls back to ~/.codex/config.toml for anything it ignores, so check it
        // really applied the sandbox and approval policy Orchestra asked for.
        let got_policy = as_str(result.get("approvalPolicy"));
        let got_sandbox = as_str(map_of(result, "sandbox").get("type"));
        if got_policy != policy[1] || got_sandbox != policy[2] {
            self.failure = format!(
                "Codex did not apply the requested permissions (asked for {}/{}, got {}/{}); the turn was not started",
                policy[0],
                policy[1],
                orchestra_platform::go_quote(got_sandbox),
                orchestra_platform::go_quote(got_policy)
            );
            return;
        }
        let id = as_str(map_of(result, "thread").get("id"));
        if id.is_empty() || !valid_session_id(id) {
            "codex app-server returned no usable thread id".clone_into(&mut self.failure);
            return;
        }
        id.clone_into(&mut self.thread_id);
        id.clone_into(&mut self.ids.lock().unwrap_or_else(PoisonError::into_inner).0);
        id.clone_into(
            &mut self
                .p
                .opts
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .session_id,
        );
        let model = match as_str(result.get("model")) {
            "" => Value::Null,
            m => text(m),
        };
        let thread_id = self.thread_id.clone();
        self.emit(Event::new(
            SESSION_STARTED,
            data([("backend_session_id", text(&thread_id)), ("model", model)]),
        ));
        let input = self.input(prompt);
        let mut params = data([
            ("threadId", text(thread_id)),
            ("input", Value::Array(input)),
        ]);
        let effort = self.p.opts().effort;
        if !effort.is_empty() {
            params.insert("effort".to_owned(), text(effort));
        }
        self.ask("turn/start", params);
    }

    /// The turn's user input: the prompt, then each image as a local file.
    fn input(&self, prompt: &str) -> Vec<Value> {
        let mut input = vec![Value::Object(data([
            ("type", text("text")),
            ("text", text(prompt)),
        ]))];
        for img in self.images {
            input.push(Value::Object(data([
                ("type", text("localImage")),
                ("path", text(&img.path)),
            ])));
        }
        input
    }

    fn server_request(&mut self, method: &str, raw_id: &Value, params: &Map) {
        let mut id_text = String::new();
        let _ = gojson::encode_compact(raw_id, true, &mut id_text);
        if method != "item/commandExecution/requestApproval"
            && method != "item/fileChange/requestApproval"
        {
            // Requests Orchestra has no UI for (user input forms, MCP elicitation, token
            // refresh): refuse them, so Codex carries on without them.
            let _sent = self.write(&Value::Object(data([
                ("jsonrpc", text("2.0")),
                ("id", raw_id.clone()),
                (
                    "error",
                    Value::Object(data([
                        ("code", Value::Number(-32601.0)),
                        (
                            "message",
                            text(format!("Agent Orchestra does not support {method}")),
                        ),
                    ])),
                ),
            ])));
            return;
        }
        // The JSON text keeps a string id "0" distinct from a numeric 0.
        let rid = format!("codex-{}-{}", self.nonce, id_text.replace('"', "s"));
        let mut reason = as_str(params.get("reason")).to_owned();
        let field = |key: &str| params.get(key).cloned().unwrap_or(Value::Null);
        let mut tool = "run_command";
        let mut input = data([("command", field("command")), ("cwd", field("cwd"))]);
        if let Some(network) = params.get("networkApprovalContext")
            && *network != Value::Null
        {
            // The command also asks for network access.
            input.insert("network".to_owned(), network.clone());
        }
        if method == "item/fileChange/requestApproval" {
            let paths = self.files.get(&self.item_key(params, "itemId", params));
            tool = "edit_file";
            input = data([(
                "paths",
                paths.map_or(Value::Null, |p| Value::Array(p.iter().map(text).collect())),
            )]);
            if paths.is_none_or(Vec::is_empty) {
                go_trim(&format!("{reason} (Codex did not say which files.)"))
                    .clone_into(&mut reason);
            }
            let root = as_str(params.get("grantRoot"));
            if !root.is_empty() {
                // A request to write anywhere under root for the rest of the session.
                if !inside_folder(&self.cwd, root) {
                    let _sent = self.write(&Value::Object(data([
                        ("jsonrpc", text("2.0")),
                        ("id", raw_id.clone()),
                        (
                            "result",
                            Value::Object(data([("decision", text("decline"))])),
                        ),
                    ])));
                    self.emit(Event::new(
                        NOTICE,
                        data([(
                            "message",
                            text(format!(
                                "Declined Codex's request to write outside the project: {root}"
                            )),
                        )]),
                    ));
                    return;
                }
                input.insert("grant_root".to_owned(), text(root));
            }
        }
        if reason.is_empty() {
            "Codex asks before running this.".clone_into(&mut reason);
        }
        self.p.shared().pending.insert(
            rid.clone(),
            PendingApproval {
                rpc_id: raw_id.clone(),
            },
        );
        self.emit(Event::new(
            PERMISSION_REQUESTED,
            data([
                ("request_id", text(rid)),
                ("tool", text(tool)),
                ("input", Value::Object(input)),
                ("reason", text(reason)),
            ]),
        ));
    }

    /// Whether a message comes from a helper agent: Codex runs each in a thread of its own,
    /// on the same connection. One that names no thread is ours.
    fn is_helpers(&self, params: &Map) -> bool {
        let thread = as_str(params.get("threadId"));
        !thread.is_empty() && !self.thread_id.is_empty() && thread != self.thread_id
    }

    /// The key in `files` of the item whose id `holder` has under `name`.
    fn item_key(&self, params: &Map, name: &str, holder: &Map) -> (String, String) {
        let thread = match as_str(params.get("threadId")) {
            "" => self.thread_id.as_str(),
            thread => thread,
        };
        (thread.to_owned(), as_str(holder.get(name)).to_owned())
    }

    /// Whether `turn` is a turn of our thread other than the one we started.
    fn another_turn(&self, turn: &Map) -> bool {
        let id = as_str(turn.get("id"));
        let ours = &self.ids.lock().unwrap_or_else(PoisonError::into_inner).1;
        !id.is_empty() && !ours.is_empty() && id != ours
    }

    fn notification(&mut self, method: &str, params: &Map) {
        // A helper agent's words, tokens and end are not our turn's: our agent says what came
        // of it. What it runs and changes is done to the project, so that is shown as ours.
        let helper = self.is_helpers(params);
        if helper
            && matches!(
                method,
                "item/agentMessage/delta"
                    | "item/reasoning/summaryTextDelta"
                    | "item/reasoning/textDelta"
                    | "thread/tokenUsage/updated"
                    | "turn/completed"
            )
        {
            return;
        }
        let delta = as_str(params.get("delta")).to_owned();
        match method {
            "item/agentMessage/delta" if !delta.is_empty() => {
                self.emit(Event::new(TEXT_DELTA, data([("text", text(delta))])));
            }
            "item/reasoning/summaryTextDelta" | "item/reasoning/textDelta" if !delta.is_empty() => {
                self.emit(Event::new(REASONING_DELTA, data([("text", text(delta))])));
            }
            "item/commandExecution/outputDelta" if !delta.is_empty() => {
                let id = params.get("itemId").cloned().unwrap_or(Value::Null);
                self.emit(Event::new(
                    TOOL_OUTPUT,
                    data([("id", id), ("chunk", text(delta))]),
                ));
            }
            "item/started" => self.item_started(params),
            "item/completed" => self.item_completed(map_of(params, "item")),
            "thread/tokenUsage/updated" => {
                let last = map_of(map_of(params, "tokenUsage"), "last");
                self.usage[0] = self.usage[0].wrapping_add(int_of(last.get("inputTokens")));
                self.usage[1] = self.usage[1].wrapping_add(int_of(last.get("outputTokens")));
                self.usage[2] = self.usage[2].wrapping_add(int_of(last.get("cachedInputTokens")));
            }
            "error" => self.error(params, helper),
            "turn/completed" => {
                let turn = map_of(params, "turn");
                if !self.another_turn(turn) {
                    self.turn_completed(turn);
                }
            }
            _ => {}
        }
    }

    /// An error event marks the whole turn as failed and holds the queue, so an error that
    /// Codex tries again after, or that only a helper agent had, is a notice.
    fn error(&mut self, params: &Map, helper: bool) {
        let message = as_str(map_of(params, "error").get("message"));
        if message.is_empty() {
            return;
        }
        let notice = if helper {
            format!("A helper agent of Codex reported an error: {message}")
        } else if params.get("willRetry") == Some(&Value::Bool(true)) {
            message.to_owned()
        } else {
            self.emit(error_event(message));
            return;
        };
        self.emit(Event::new(NOTICE, data([("message", text(notice))])));
    }

    fn turn_completed(&mut self, turn: &Map) {
        let usage = data([
            ("input_tokens", number(self.usage[0])),
            ("cached_input_tokens", number(self.usage[2])),
            ("output_tokens", number(self.usage[1])),
            ("cost_usd", Value::Null), // covered by the subscription
        ]);
        self.emit(Event::new(USAGE, usage));
        let stop = match as_str(turn.get("status")) {
            "interrupted" => "cancelled",
            "failed" => {
                let msg = match as_str(map_of(turn, "error").get("message")) {
                    "" => "Codex turn failed",
                    m => m,
                };
                self.emit(error_event(msg));
                "error"
            }
            _ => "end_turn",
        };
        self.emit(turn_completed(stop));
        self.done = true;
    }

    fn item_started(&mut self, params: &Map) {
        let item = map_of(params, "item");
        let id = as_str(item.get("id")).to_owned();
        match as_str(item.get("type")) {
            "commandExecution" => {
                let command = item.get("command").cloned().unwrap_or(Value::Null);
                self.emit(Event::new(
                    TOOL_STARTED,
                    data([
                        ("id", text(id)),
                        ("name", text("run_command")),
                        ("input", Value::Object(data([("command", command)]))),
                    ]),
                ));
            }
            "fileChange" => {
                let paths = self.change_paths(item);
                let key = self.item_key(params, "id", item);
                self.files.insert(key, paths.clone());
                let paths = Value::Array(paths.into_iter().map(text).collect());
                self.emit(Event::new(
                    TOOL_STARTED,
                    data([
                        ("id", text(id)),
                        ("name", text("edit_file")),
                        ("input", Value::Object(data([("paths", paths)]))),
                    ]),
                ));
            }
            _ => {}
        }
    }

    fn item_completed(&mut self, item: &Map) {
        let id = as_str(item.get("id")).to_owned();
        let completed = as_str(item.get("status")) == "completed";
        match as_str(item.get("type")) {
            "commandExecution" => {
                let ok = completed && int_of(item.get("exitCode")) == 0;
                self.emit(Event::new(
                    TOOL_FINISHED,
                    data([("id", text(id)), ("ok", Value::Bool(ok))]),
                ));
            }
            "fileChange" => {
                if completed {
                    for c in as_slice(item.get("changes")) {
                        let change = as_map(Some(c));
                        let get = |key: &str| change.and_then(|m| m.get(key));
                        let path = as_str(get("path"));
                        let kind = match as_str(as_map(get("kind")).and_then(|k| k.get("type"))) {
                            k @ ("add" | "delete") => k,
                            _ => "update",
                        };
                        if !path.is_empty() {
                            let shown = relative_to(&self.cwd, path);
                            self.emit(Event::new(
                                FILE_CHANGED,
                                data([("path", text(shown)), ("kind", text(kind))]),
                            ));
                        }
                    }
                }
                self.emit(Event::new(
                    TOOL_FINISHED,
                    data([("id", text(id)), ("ok", Value::Bool(completed))]),
                ));
            }
            _ => {}
        }
    }

    fn change_paths(&self, item: &Map) -> Vec<String> {
        as_slice(item.get("changes"))
            .iter()
            .map(|c| as_str(as_map(Some(c)).and_then(|m| m.get("path"))))
            .filter(|path| !path.is_empty())
            .map(|path| relative_to(&self.cwd, path))
            .collect()
    }
}
