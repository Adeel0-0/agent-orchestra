//! What an agent offers: its models and their efforts, asked from the agent's own program.
//!
//! Only asking must not run anything of the user or of a project, and must leave nothing
//! behind. So the program runs in an empty folder of Orchestra's own, with flags that keep
//! hooks, MCP servers and plugins off, with the guards of a turn (no shell string, the cmd.exe
//! argument guard, its process tree stopped at the end), and with limits on time and output.
//! What it answers is not trusted: it is cut, cleaned and checked before anyone sees it.
//!
//! What each program starts by itself was counted on Windows with Claude Code 2.1.355,
//! codex-cli 0.166.0 and agy 1.5.14: with these flags no hook, MCP server or plugin.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use super::cliplayer::StartFailure;
use super::jsonvalues::{as_map, as_slice, as_str, list_of, map_of};
use super::registry::{self, Spec};
use super::{
    ANTIGRAVITY_EXECUTABLE, ANTIGRAVITY_ID, CLAUDE_EXECUTABLE, CLAUDE_ID, CODEX_EXECUTABLE,
    CODEX_ID, Context, Map, claude, data, text,
};
use crate::gojson::{self, Value};
use crate::runner::{self, Process, StartStreamError, StreamOptions, later};
use crate::store::{
    create_private_dir_all, efforts_of, is_bidi_control, is_plain_dir, valid_model,
};

/// One model an agent offers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OfferedModel {
    /// What is passed to the agent.
    pub id: String,
    /// Its name for people.
    pub name: String,
    /// What it is good for, or empty.
    pub about: String,
    /// The one the agent takes when none is chosen.
    pub default: bool,
    /// An older or rarer one, to be shown apart.
    pub more: bool,
    /// The efforts it can be used with, from the least to the most.
    pub efforts: Vec<String>,
    /// The effort it has when none is chosen, if the agent says so.
    pub default_effort: Option<String>,
    /// The agent lists it only together with an effort, so nothing says that it goes without.
    pub needs_effort: bool,
}

/// How long an agent may take to answer, and how much it may write.
#[derive(Clone, Copy, Debug)]
struct Limits {
    time: Duration,
    bytes: usize,
}

const LIMITS: Limits = Limits {
    time: Duration::from_secs(15),
    bytes: 4 * 1024 * 1024,
};

/// How often the time and the size of stderr are looked at.
const LOOK: Duration = Duration::from_millis(100);

/// More models than any agent has.
const MAX_MODELS: usize = 1000;
/// More pages than Codex has.
const MAX_PAGES: usize = 10;
/// In characters.
const MAX_NAME: usize = 100;
const MAX_ABOUT: usize = 300;
const MAX_DETAIL: usize = 300;

/// Why an agent named no models.
#[derive(Clone, Debug, PartialEq, Eq)]
enum AskError {
    NotInstalled,
    SignedOut,
    /// It couldn't be started, or not be talked to.
    Start(String),
    TimeOut(Duration),
    TooMuch,
    /// Orchestra is closing.
    Stopped,
    /// It ended without an answer; its last words.
    Ended(String),
    /// It answered with an error.
    Refused(String),
    NoModels,
    /// The folder it should run in can't be used.
    Folder(String),
    /// Something it started may still be running.
    LeftBehind(String),
}

impl AskError {
    /// For the user, with the agent's name and what helps.
    fn words(&self, spec: &Spec) -> String {
        let name = &spec.display_name;
        match self {
            Self::NotInstalled => {
                format!(
                    "{name} is not installed. Install it with: {}",
                    spec.install_hint
                )
            }
            Self::SignedOut => format!(
                "{name} says that nobody is signed in. Sign in with: {}",
                spec.login_hint
            ),
            Self::Start(why) => format!("{name} could not be asked for its models: {why}"),
            Self::TimeOut(limit) => {
                format!("{name} did not answer within {} seconds.", limit.as_secs())
            }
            Self::TooMuch => format!("{name} wrote too much and was stopped."),
            Self::Stopped => "Orchestra is closing.".to_owned(),
            Self::Ended(last) if last.is_empty() => {
                format!("{name} ended without naming its models.")
            }
            Self::Ended(last) => format!("{name} ended without naming its models: {last}"),
            Self::Refused(why) => format!("{name} could not name its models: {why}"),
            Self::NoModels => format!("{name} named no models."),
            Self::Folder(why) => why.clone(),
            Self::LeftBehind(why) => format!(
                "{name} was asked for its models, but something it started may still be running: {why}"
            ),
        }
    }
}

/// The program to ask, which tests replace.
struct Program {
    path: String,
    env: BTreeMap<String, String>,
}

/// Asks the agent `player` for its models. `root` is a folder that only this uses; it is
/// made if it is missing. Cancelling `stop` ends the program. It blocks, for 15 s and the time
/// that stopping takes at most.
///
/// # Errors
///
/// Why there is no list, in words for the user.
pub fn offered(player: &str, root: &Path, stop: &Context) -> Result<Vec<OfferedModel>, String> {
    let spec = registry::get(player).map_err(|err| err.to_string())?;
    let program = Program {
        path: match player {
            CLAUDE_ID => CLAUDE_EXECUTABLE,
            CODEX_ID => CODEX_EXECUTABLE,
            ANTIGRAVITY_ID => ANTIGRAVITY_EXECUTABLE,
            _ => return Err(AskError::NoModels.words(&spec)),
        }
        .to_owned(),
        env: BTreeMap::new(),
    };
    ask(player, program, root, stop, LIMITS).map_err(|err| err.words(&spec))
}

fn ask(
    player: &str,
    program: Program,
    root: &Path,
    stop: &Context,
    limits: Limits,
) -> Result<Vec<OfferedModel>, AskError> {
    let folder = own_folder(root, player)?;
    if std::fs::read_dir(&folder).map_or(true, |mut inside| inside.next().is_some()) {
        // Its hooks and settings would be a project's.
        return Err(AskError::Folder(format!(
            "The folder {} has to be empty, so that nothing in it runs. Delete what is in it.",
            folder.display()
        )));
    }
    let mut env = program.env;
    // An agent looks for a git repository around its folder, whose settings can name
    // programs. Git doesn't look in or above this one.
    env.insert("GIT_CEILING_DIRECTORIES".to_owned(), path_text(root)?);
    let start = |args: &[&str], env: BTreeMap<String, String>, interactive: bool| {
        let mut argv = vec![program.path.clone()];
        argv.extend(args.iter().map(|arg| (*arg).to_owned()));
        let opts = StreamOptions {
            cwd: path_text(&folder)?,
            env,
            stdin: None,
            interactive,
        };
        Talk::start(&argv, &opts, stop, limits)
    };
    match player {
        CLAUDE_ID => {
            let talk = start(&CLAUDE_ARGS, env, true)?;
            let answer = ask_claude(&talk);
            talk.end().and(answer)
        }
        CODEX_ID => {
            let talk = start(&CODEX_ARGS, env, true)?;
            let answer = ask_codex(&talk);
            talk.end().and(answer)
        }
        ANTIGRAVITY_ID => {
            // It has no flag against the user's MCP servers, so it gets a home folder of its
            // own. The sign-in is in the system's credential store.
            let home = path_text(&own_folder(root, "antigravity-home")?)?;
            env.insert("HOME".to_owned(), home.clone());
            env.insert("USERPROFILE".to_owned(), home);
            env.insert("AGY_CLI_DISABLE_AUTO_UPDATE".to_owned(), "1".to_owned());
            let talk = start(&["models"], env, false)?;
            let answer = ask_antigravity(&talk);
            talk.end().and(answer)
        }
        _ => Err(AskError::NoModels),
    }
}

fn path_text(path: &Path) -> Result<String, AskError> {
    path.to_str().map(str::to_owned).ok_or_else(|| {
        AskError::Folder(format!(
            "The folder {} has a name that is not Unicode.",
            path.display()
        ))
    })
}

/// The folder `name` in `root`, both made if they are missing and neither of them a link.
fn own_folder(root: &Path, name: &str) -> Result<PathBuf, AskError> {
    let folder = root.join(name);
    create_private_dir_all(&folder)
        .map_err(|err| AskError::Folder(format!("The folder {}: {err}", folder.display())))?;
    if !is_plain_dir(root) || !is_plain_dir(&folder) {
        return Err(AskError::Folder(format!(
            "The folder {} is a link. Remove it.",
            folder.display()
        )));
    }
    Ok(folder)
}

/// A program that is being asked. Its process tree is stopped by [`Talk::end`], when this is
/// dropped, when its time is up, when it writes too much on stderr and when Orchestra closes.
struct Talk {
    proc: Arc<Process>,
    /// Set when the answer is there. It is also set when Orchestra closes.
    done: Context,
    /// Why the watcher stopped the program.
    stopped: Arc<Mutex<Option<AskError>>>,
    limits: Limits,
}

impl Talk {
    fn start(
        argv: &[String],
        opts: &StreamOptions,
        stop: &Context,
        limits: Limits,
    ) -> Result<Self, AskError> {
        let proc = runner::start_stream(argv, opts).map_err(|err| {
            if matches!(err, StartStreamError::NotFound(_)) {
                return AskError::NotInstalled;
            }
            let failure = StartFailure::from(err);
            if failure.unconfirmed {
                AskError::LeftBehind(clean(&failure.message, MAX_DETAIL))
            } else {
                AskError::Start(clean(&failure.message, MAX_DETAIL))
            }
        })?;
        let talk = Self {
            proc: Arc::new(proc),
            done: stop.child(),
            stopped: Arc::default(),
            limits,
        };
        let (proc, done, stop) = (Arc::clone(&talk.proc), talk.done.clone(), stop.clone());
        let stopped = Arc::clone(&talk.stopped);
        let watcher = std::thread::Builder::new().spawn(move || {
            if let Some(why) = watch(&proc, &done, &stop, limits) {
                *stopped.lock().unwrap_or_else(PoisonError::into_inner) = Some(why);
                let _kept = proc.kill(); // `end` gets the same result
            }
        });
        match watcher {
            Ok(_) => Ok(talk),
            Err(err) => {
                talk.end()?;
                Err(AskError::Start(err.to_string()))
            }
        }
    }

    fn send(&self, message: &Value) -> Result<(), AskError> {
        let mut line = String::new();
        gojson::encode_compact(message, true, &mut line)
            .map_err(|err| AskError::Start(err.to_string()))?;
        self.proc.write_line(line.as_bytes()).map_err(|err| {
            self.why()
                .unwrap_or_else(|| AskError::Ended(self.last_words(&err.to_string())))
        })
    }

    /// Calls `f` for each line until it returns an answer or an error. `None`: the output
    /// ended first.
    fn read<T>(
        &self,
        mut f: impl FnMut(&str) -> Result<Option<T>, AskError>,
    ) -> Result<Option<T>, AskError> {
        let mut got = Ok(None);
        let mut bytes = 0;
        let read = self.proc.lines(|line| {
            bytes += line.len();
            got = if bytes > self.limits.bytes {
                Err(AskError::TooMuch)
            } else {
                f(line)
            };
            matches!(got, Ok(None))
        });
        if matches!(got, Ok(None)) {
            if let Some(why) = self.why() {
                return Err(why);
            }
            read.map_err(|err| AskError::Start(err.to_string()))?;
        }
        got
    }

    /// As [`Talk::read`] for a conversation in JSON: other lines are passed over, and a
    /// program that ends without the answer is an error.
    fn read_json<T>(
        &self,
        mut f: impl FnMut(&Map) -> Result<Option<T>, AskError>,
    ) -> Result<T, AskError> {
        let got = self.read(|line| {
            match gojson::decode(line.as_bytes())
                .ok()
                .and_then(Value::into_object)
            {
                Some(message) => f(&message),
                None => Ok(None),
            }
        })?;
        got.ok_or_else(|| {
            let _code = self.proc.wait();
            self.why()
                .unwrap_or_else(|| AskError::Ended(self.last_words("")))
        })
    }

    /// Why the watcher stopped the program, if it did.
    fn why(&self) -> Option<AskError> {
        self.stopped
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// What the program said last on stderr, or else `other`: the last line that begins with
    /// "error", or the last one of all.
    fn last_words(&self, other: &str) -> String {
        let said = without_colors(&self.proc.stderr());
        let lines = || said.lines().map(str::trim).filter(|line| !line.is_empty());
        let error = |line: &&str| {
            line.get(..5)
                .is_some_and(|start| start.eq_ignore_ascii_case("error"))
        };
        let last = lines().rfind(error).or_else(|| lines().next_back());
        clean(last.unwrap_or(other), MAX_DETAIL)
    }

    /// Stops the program and everything it started.
    fn end(self) -> Result<(), AskError> {
        self.done.cancel();
        self.proc
            .kill()
            .map_err(|err| AskError::LeftBehind(clean(&err.to_string(), MAX_DETAIL)))
    }
}

impl Drop for Talk {
    fn drop(&mut self) {
        self.done.cancel();
        let _kept = self.proc.kill(); // the result of the first call, which `end` returns
    }
}

/// Waits until the answer is there (`None`) or the program has to be stopped.
fn watch(proc: &Process, done: &Context, stop: &Context, limits: Limits) -> Option<AskError> {
    let until = later(Instant::now(), limits.time);
    loop {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Some(AskError::TimeOut(limits.time));
        }
        if done.wait_timeout(left.min(LOOK)) {
            return stop.is_cancelled().then_some(AskError::Stopped);
        }
        if proc.stderr_len() > limits.bytes {
            return Some(AskError::TooMuch);
        }
    }
}

/// `--safe-mode` keeps hooks, MCP servers, plugins and CLAUDE.md off, and an older Claude Code
/// that doesn't know it ends with an error. The others say the same again for what they know:
/// no settings of the user or a project (with a key helper, a program of the user), no MCP
/// servers, no tools, nothing saved.
const CLAUDE_ARGS: [&str; 11] = [
    "-p",
    "--input-format",
    "stream-json",
    "--output-format",
    "stream-json",
    "--verbose",
    "--no-session-persistence",
    "--safe-mode",
    "--strict-mcp-config",
    "--setting-sources=",
    "--tools=",
];

fn ask_claude(talk: &Talk) -> Result<Vec<OfferedModel>, AskError> {
    talk.send(&object([
        ("type", text("control_request")),
        ("request_id", text("1")),
        ("request", object([("subtype", text("initialize"))])),
    ]))?;
    talk.read_json(|message| {
        let answer = map_of(message, "response");
        if as_str(message.get("type")) != "control_response"
            || as_str(answer.get("request_id")) != "1"
        {
            return Ok(None);
        }
        if as_str(answer.get("subtype")) == "error" {
            let why = clean(as_str(answer.get("error")), MAX_DETAIL);
            return Err(AskError::Refused(why));
        }
        // It also has the account's address and organization, which nobody needs here.
        let answer = map_of(answer, "response");
        if as_str(map_of(answer, "account").get("tokenSource")) == "none" {
            return Err(AskError::SignedOut);
        }
        let models = list_of(answer, "models").iter().filter_map(claude_model);
        checked(models).map(Some)
    })
}

fn claude_model(model: &Value) -> Option<OfferedModel> {
    let model = as_map(Some(model))?;
    let id = as_str(model.get("value"));
    Some(OfferedModel {
        id: id.to_owned(),
        name: as_str(model.get("displayName")).to_owned(),
        about: as_str(model.get("description")).to_owned(),
        default: id == claude::DEFAULT_MODEL,
        more: model.get("overflow") == Some(&Value::Bool(true)),
        efforts: known_efforts(
            CLAUDE_ID,
            list_of(model, "supportedEffortLevels")
                .iter()
                .map(|level| as_str(Some(level))),
        ),
        default_effort: None,
        needs_effort: false,
    })
}

/// The app server starts MCP servers and hooks only with a thread, and this starts none. With
/// plugins on it would also run git to update their catalog.
const CODEX_ARGS: [&str; 7] = [
    "app-server",
    "-c",
    "features.plugins=false",
    "-c",
    "features.hooks=false",
    "-c",
    "features.apps=false",
];

fn ask_codex(talk: &Talk) -> Result<Vec<OfferedModel>, AskError> {
    const HELLO: f64 = 1.0;
    const ACCOUNT: f64 = 2.0;
    const LIST: f64 = 3.0;
    let request = |id: f64, method: &str, params: Map| {
        talk.send(&object([
            ("jsonrpc", text("2.0")),
            ("id", Value::Number(id)),
            ("method", text(method)),
            ("params", Value::Object(params)),
        ]))
    };
    let client = object([
        ("name", text("agent-orchestra")),
        ("version", text("0.1.0")),
    ]);
    request(HELLO, "initialize", data([("clientInfo", client)]))?;
    let mut models = Vec::new();
    let mut pages = 0;
    talk.read_json(|message| {
        let Some(Value::Number(id)) = message.get("id") else {
            return Ok(None);
        };
        if message.contains_key("method") {
            return Ok(None); // a request of its own
        }
        let error = as_map(message.get("error"));
        let result = map_of(message, "result");
        if let Some(error) = error.filter(|_| *id != ACCOUNT) {
            let why = clean(as_str(error.get("message")), MAX_DETAIL);
            return Err(AskError::Refused(why));
        }
        if *id == HELLO {
            talk.send(&object([
                ("jsonrpc", text("2.0")),
                ("method", text("initialized")),
            ]))?;
            request(ACCOUNT, "account/read", Map::new())?;
        } else if *id == ACCOUNT {
            // An older Codex doesn't know the question: then only the list is asked for.
            let needed = result.get("requiresOpenaiAuth") == Some(&Value::Bool(true));
            if needed && as_map(result.get("account")).is_none() {
                return Err(AskError::SignedOut);
            }
            request(LIST, "model/list", Map::new())?;
        } else if *id == LIST {
            let page = as_slice(result.get("data"));
            models.extend(page.iter().filter_map(codex_model));
            pages += 1;
            let next = as_str(result.get("nextCursor"));
            if next.is_empty() || pages >= MAX_PAGES || models.len() >= MAX_MODELS {
                return checked(models.drain(..)).map(Some);
            }
            request(LIST, "model/list", data([("cursor", text(next))]))?;
        }
        Ok(None)
    })
}

fn codex_model(model: &Value) -> Option<OfferedModel> {
    let model = as_map(Some(model))?;
    if model.get("hidden") == Some(&Value::Bool(true)) {
        return None;
    }
    let efforts = known_efforts(
        CODEX_ID,
        list_of(model, "supportedReasoningEfforts")
            .iter()
            .map(|effort| as_str(as_map(Some(effort)).and_then(|e| e.get("reasoningEffort")))),
    );
    let default_effort = as_str(model.get("defaultReasoningEffort"));
    Some(OfferedModel {
        id: as_str(model.get("id")).to_owned(),
        name: as_str(model.get("displayName")).to_owned(),
        about: as_str(model.get("description")).to_owned(),
        default: model.get("isDefault") == Some(&Value::Bool(true)),
        more: false,
        default_effort: efforts
            .iter()
            .find(|effort| *effort == default_effort)
            .cloned(),
        efforts,
        needs_effort: false,
    })
}

fn ask_antigravity(talk: &Talk) -> Result<Vec<OfferedModel>, AskError> {
    let mut lines = Vec::new();
    let mut other = String::new();
    talk.read(|line| {
        match line.split_once('\t') {
            Some((id, name)) if lines.len() < MAX_MODELS => {
                lines.push((id.to_owned(), name.to_owned()));
            }
            Some(_) => {}
            None => line.clone_into(&mut other),
        }
        Ok(None::<()>)
    })?;
    let code = talk.proc.wait();
    if let Some(why) = talk.why() {
        return Err(why);
    }
    if code != 0 || lines.is_empty() {
        return Err(AskError::Ended(talk.last_words(&other)));
    }
    checked(by_effort(&lines).into_iter())
}

/// `agy models` has one line for each model and effort, such as `gemini-x-high` with
/// `Gemini X (High)`. Its `--effort` is refused beside such an id, so these become one model
/// `gemini-x` with its efforts. A line that ends otherwise is a model without them.
fn by_effort(lines: &[(String, String)]) -> Vec<OfferedModel> {
    let mut models: Vec<OfferedModel> = Vec::new();
    for (id, name) in lines {
        let with_effort = efforts_of(ANTIGRAVITY_ID).iter().find_map(|effort| {
            let id = id.strip_suffix(effort)?.strip_suffix('-')?;
            let (name, said) = name.trim_end().strip_suffix(')')?.rsplit_once(" (")?;
            (!id.is_empty() && said.eq_ignore_ascii_case(effort)).then_some((id, name, *effort))
        });
        let (id, name, effort) = match with_effort {
            Some((id, name, effort)) => (id, name, Some(effort)),
            None => (id.as_str(), name.as_str(), None),
        };
        let effort = effort.map(str::to_owned);
        match models.iter_mut().find(|model| model.id == id) {
            Some(model) => model.efforts.extend(effort),
            None => models.push(OfferedModel {
                id: id.to_owned(),
                name: name.to_owned(),
                needs_effort: effort.is_some(),
                efforts: effort.into_iter().collect(),
                ..OfferedModel::default()
            }),
        }
    }
    for model in &mut models {
        let efforts = std::mem::take(&mut model.efforts);
        model.efforts = known_efforts(ANTIGRAVITY_ID, efforts.iter().map(String::as_str));
    }
    models
}

/// The efforts of `said` that `player` is known to have, in order.
fn known_efforts<'a>(player: &str, said: impl Iterator<Item = &'a str>) -> Vec<String> {
    let said: Vec<&str> = said.collect();
    let known = efforts_of(player).iter();
    known
        .filter(|effort| said.contains(effort))
        .map(|effort| (*effort).to_owned())
        .collect()
}

/// The models that can be shown and passed on: an id that is safe as an argument and appears
/// once, names and descriptions without control characters and not too long.
pub(crate) fn sound_models(models: impl Iterator<Item = OfferedModel>) -> Vec<OfferedModel> {
    let mut sound: Vec<OfferedModel> = Vec::new();
    for model in models {
        let id_is_sound = valid_model(&model.id)
            && model.id.trim() == model.id
            && !model.id.chars().any(is_hidden);
        if !id_is_sound || sound.iter().any(|other| other.id == model.id) {
            continue;
        }
        let name = clean(&model.name, MAX_NAME);
        sound.push(OfferedModel {
            name: if name.is_empty() {
                clean(&model.id, MAX_NAME)
            } else {
                name
            },
            about: clean(&model.about, MAX_ABOUT),
            ..model
        });
        if sound.len() >= MAX_MODELS {
            break;
        }
    }
    sound
}

fn checked(models: impl Iterator<Item = OfferedModel>) -> Result<Vec<OfferedModel>, AskError> {
    let models = sound_models(models);
    if models.is_empty() {
        return Err(AskError::NoModels);
    }
    Ok(models)
}

fn object<const N: usize>(pairs: [(&str, Value); N]) -> Value {
    Value::Object(data(pairs))
}

/// A character that isn't seen but changes what is: directions of writing and zero widths.
fn is_hidden(c: char) -> bool {
    is_bidi_control(c) || matches!(c, '\u{200b}'..='\u{200d}' | '\u{2060}' | '\u{feff}')
}

/// One line without control and hidden characters, cut to `max` characters.
fn clean(said: &str, max: usize) -> String {
    let words: String = said
        .chars()
        .filter(|c| !is_hidden(*c))
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let line = words.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(max) {
        Some((end, _)) => format!("{}…", line[..end].trim_end()),
        None => line,
    }
}

/// Without the escape sequences that color a terminal.
fn without_colors(said: &str) -> String {
    let mut out = String::with_capacity(said.len());
    let mut rest = said;
    while let Some((before, after)) = rest.split_once("\u{1b}[") {
        out.push_str(before);
        let end = after.find(|c: char| ('@'..='~').contains(&c));
        rest = end.map_or("", |at| &after[at + 1..]);
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
#[path = "offer_tests.rs"]
mod tests;
