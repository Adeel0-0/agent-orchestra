//! `orchestra.json`, with the same schema and defaults as the old `orchestra/config.py`
//! (Go: `internal/config`).
//!
//! Go's strict validation (phase 5) is halted: unknown keys are ignored, and there is no
//! `ConfigError` type. A file that exists but can't be read or parsed still fails; it
//! never silently means the defaults. `auto_push` defaults to `true` (owner decision).
//!
//! Go reads the file with `json.Unmarshal` twice, first into `any` and then into the
//! defaults, and this module copies what that does in Go 1.27 (see `config_json.rs`):
//! Go's error texts, keys matched in any case, `null` keeping a value, a repeated key
//! applied again, and a list read into the old one. Paths follow Go's `path/filepath`
//! rules (`orchestra_platform::gopath`).

use std::fmt;
use std::fs;
use std::io::{self, Read as _, Write as _};

use orchestra_platform::gopath::{self, Style};
use orchestra_platform::os_message;

use super::pyjson::{self, MarshalError, Value};

#[path = "config_json.rs"]
pub(crate) mod json;

use json::{Lexer, Token};

/// Git synchronization (Go: `GitSync`, Python: `GitSyncConfig`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitSync {
    /// `enabled`.
    pub enabled: bool,
    /// `main_branch`.
    pub main_branch: String,
    /// `sync_branches`. Go's `Load` never leaves it nil, so it is always a list.
    pub sync_branches: Vec<String>,
    /// `remote`.
    pub remote: String,
    /// `auto_commit`.
    pub auto_commit: bool,
    /// `auto_push`.
    pub auto_push: bool,
    /// `commit_prefix`.
    pub commit_prefix: String,
}

/// CI checks (Go: `CI`, Python: `CiConfig`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ci {
    /// `enabled`.
    pub enabled: bool,
    /// `provider`.
    pub provider: String,
    /// `workflow_name`.
    pub workflow_name: String,
    /// `poll_interval_seconds` (a Go `int`).
    pub poll_interval_seconds: i64,
    /// `timeout_seconds` (a Go `int`).
    pub timeout_seconds: i64,
}

/// Pipeline hooks (Go: `Pipeline`). `None` means the command is not configured.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Pipeline {
    /// `verify_command`.
    pub verify_command: Option<String>,
    /// `pre_claim_command`.
    pub pre_claim_command: Option<String>,
    /// `post_sync_command`.
    pub post_sync_command: Option<String>,
    /// `on_error_command`.
    pub on_error_command: Option<String>,
}

/// The whole configuration (Go: `Config`), in Go's field order, which is what `init`
/// writes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// `workspace_root`; absolute after [`load`].
    pub workspace_root: String,
    /// `orchestra_dir`.
    pub orchestra_dir: String,
    /// `coordination_file`.
    pub coordination_file: Option<String>,
    /// `watch_paths`. `None` is Go's nil slice (`null` in the file).
    pub watch_paths: Option<Vec<String>>,
    /// `ignore_patterns`. `None` is Go's nil slice (`null` in the file).
    pub ignore_patterns: Option<Vec<String>>,
    /// `debounce_ms` (a Go `int`).
    pub debounce_ms: i64,
    /// `lock_lease_seconds` (a Go `int`).
    pub lock_lease_seconds: i64,
    /// `git`.
    pub git: GitSync,
    /// `ci`.
    pub ci: Ci,
    /// `pipeline`.
    pub pipeline: Pipeline,
}

impl Default for Config {
    /// The same defaults as Go's `Default()` and Python's `OrchestraConfig()`.
    fn default() -> Self {
        let owned = |items: &[&str]| items.iter().map(|s| (*s).to_owned()).collect();
        Self {
            workspace_root: ".".to_owned(),
            orchestra_dir: ".orchestra".to_owned(),
            coordination_file: None,
            watch_paths: Some(owned(&["."])),
            ignore_patterns: Some(owned(&[
                ".git/*",
                ".orchestra/*",
                "node_modules/*",
                "__pycache__/*",
                "*.pyc",
                "*.log",
                ".next/*",
                "dist/*",
                "build/*",
            ])),
            debounce_ms: 400,
            lock_lease_seconds: 1800,
            git: GitSync {
                enabled: true,
                main_branch: "main".to_owned(),
                sync_branches: Vec::new(),
                remote: "origin".to_owned(),
                auto_commit: true,
                auto_push: true,
                commit_prefix: "chore(orchestra):".to_owned(),
            },
            ci: Ci {
                enabled: false,
                provider: "github_actions".to_owned(),
                workflow_name: "backend-verification.yml".to_owned(),
                poll_interval_seconds: 15,
                timeout_seconds: 600,
            },
            pipeline: Pipeline::default(),
        }
    }
}

impl Config {
    /// The value Go's encoder reads from the struct: fields in order, nil as `null`.
    pub fn to_value(&self) -> Value {
        let text = |s: &str| Value::String(s.to_owned());
        let optional = |s: &Option<String>| s.as_deref().map_or(Value::Null, text);
        let list = |items: &[String]| Value::Array(items.iter().map(|s| text(s)).collect());
        let optional_list =
            |items: &Option<Vec<String>>| items.as_deref().map_or(Value::Null, list);
        let object = |members: Vec<(&str, Value)>| {
            Value::Object(
                members
                    .into_iter()
                    .map(|(k, v)| (k.to_owned(), v))
                    .collect(),
            )
        };
        let git = &self.git;
        let ci = &self.ci;
        let pipeline = &self.pipeline;
        object(vec![
            ("workspace_root", text(&self.workspace_root)),
            ("orchestra_dir", text(&self.orchestra_dir)),
            ("coordination_file", optional(&self.coordination_file)),
            ("watch_paths", optional_list(&self.watch_paths)),
            ("ignore_patterns", optional_list(&self.ignore_patterns)),
            ("debounce_ms", Value::Int(self.debounce_ms)),
            ("lock_lease_seconds", Value::Int(self.lock_lease_seconds)),
            (
                "git",
                object(vec![
                    ("enabled", Value::Bool(git.enabled)),
                    ("main_branch", text(&git.main_branch)),
                    ("sync_branches", list(&git.sync_branches)),
                    ("remote", text(&git.remote)),
                    ("auto_commit", Value::Bool(git.auto_commit)),
                    ("auto_push", Value::Bool(git.auto_push)),
                    ("commit_prefix", text(&git.commit_prefix)),
                ]),
            ),
            (
                "ci",
                object(vec![
                    ("enabled", Value::Bool(ci.enabled)),
                    ("provider", text(&ci.provider)),
                    ("workflow_name", text(&ci.workflow_name)),
                    (
                        "poll_interval_seconds",
                        Value::Int(ci.poll_interval_seconds),
                    ),
                    ("timeout_seconds", Value::Int(ci.timeout_seconds)),
                ]),
            ),
            (
                "pipeline",
                object(vec![
                    ("verify_command", optional(&pipeline.verify_command)),
                    ("pre_claim_command", optional(&pipeline.pre_claim_command)),
                    ("post_sync_command", optional(&pipeline.post_sync_command)),
                    ("on_error_command", optional(&pipeline.on_error_command)),
                ]),
            ),
        ])
    }
}

/// Go's `Str`: the command, or "" when it is not configured.
pub fn command_text(command: &Option<String>) -> &str {
    command.as_deref().unwrap_or("")
}

/// The files [`load`] looks for, in order (Go: `Candidates`).
pub fn candidates() -> [String; 4] {
    [
        "orchestra.json".to_owned(),
        "orchestra.yaml".to_owned(),
        "orchestra.yml".to_owned(),
        gopath::join(Style::NATIVE, ".orchestra", "config.json"),
    ]
}

/// An operating system error with Go's `PathError` text: `open <path>: <message>`.
#[derive(Debug)]
pub struct PathError {
    op: &'static str,
    path: String,
    source: io::Error,
}

impl PathError {
    pub(crate) fn new(op: &'static str, path: &str, source: io::Error) -> Self {
        Self {
            op,
            path: path.to_owned(),
            source,
        }
    }
}

impl fmt::Display for PathError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = os_message(&self.source);
        match (self.op.is_empty(), self.path.is_empty()) {
            (true, _) => f.write_str(&message),
            (false, true) if self.op == "getwd" => write!(f, "{}: {message}", self.op),
            _ => write!(f, "{} {}: {message}", self.op, self.path),
        }
    }
}

impl std::error::Error for PathError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.source)
    }
}

/// What is wrong with a configuration file.
#[derive(Debug)]
pub enum FileProblem {
    /// `orchestra.yaml` or `orchestra.yml`: Go has no YAML reader.
    Yaml,
    /// The file couldn't be read.
    Io(PathError),
    /// The text isn't JSON, with Go's message.
    InvalidJson(String),
    /// The JSON isn't an object.
    NotObject,
    /// A value has the wrong type, with Go's message.
    InvalidConfiguration(String),
}

impl fmt::Display for FileProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Yaml => f.write_str(
                "YAML configuration is not supported by the Go binary; use orchestra.json",
            ),
            Self::Io(err) => err.fmt(f),
            Self::InvalidJson(message) => write!(f, "invalid JSON: {message}"),
            Self::NotObject => f.write_str("top level must be an object"),
            Self::InvalidConfiguration(message) => write!(f, "invalid configuration: {message}"),
        }
    }
}

/// [`load`] failed.
#[derive(Debug)]
pub enum LoadError {
    /// The folder to search couldn't be made absolute.
    Folder(PathError),
    /// A configuration file exists but can't be used: `<path>: <problem>`.
    File {
        /// The file.
        path: String,
        /// What is wrong with it.
        problem: FileProblem,
    },
}

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Folder(err) => err.fmt(f),
            Self::File { path, problem } => write!(f, "{path}: {problem}"),
        }
    }
}

impl std::error::Error for LoadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Folder(err)
            | Self::File {
                problem: FileProblem::Io(err),
                ..
            } => Some(err),
            Self::File { .. } => None,
        }
    }
}

/// [`save`] failed.
#[derive(Debug)]
pub enum SaveError {
    /// Go's encoder refused the value (can't happen for a [`Config`]).
    Encode(MarshalError),
    /// The folder or the file couldn't be written.
    Io(PathError),
}

impl fmt::Display for SaveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Encode(err) => err.fmt(f),
            Self::Io(err) => err.fmt(f),
        }
    }
}

impl std::error::Error for SaveError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Encode(err) => Some(err),
            Self::Io(err) => Some(err),
        }
    }
}

/// Finds the first configuration file in `root_dir` (the current folder if empty) and
/// returns it, or the defaults when there is none. `workspace_root` is made absolute
/// against `root_dir`, as Python's `load_config` does (Go: `Load`).
///
/// # Errors
///
/// [`LoadError`] with Go's text when the folder can't be made absolute, or when a file
/// exists but can't be read, isn't JSON, isn't an object, or has a value of the wrong
/// type. YAML files fail too.
pub fn load(root_dir: &str) -> Result<Config, LoadError> {
    let root_dir = if root_dir.is_empty() {
        go_getwd().map_err(LoadError::Folder)?
    } else {
        root_dir.to_owned()
    };
    let root = go_abs(&root_dir).map_err(LoadError::Folder)?;
    for name in candidates() {
        let path = gopath::join(Style::NATIVE, &root, &name);
        match fs::metadata(&path) {
            Err(err) if is_not_exist(&err) => continue,
            Ok(info) if info.is_dir() => continue,
            _ => {}
        }
        let mut cfg = load_file(&path).map_err(|problem| LoadError::File {
            path: path.clone(),
            problem,
        })?;
        if !gopath::is_abs(Style::NATIVE, &cfg.workspace_root) {
            cfg.workspace_root = gopath::join(Style::NATIVE, &root, &cfg.workspace_root);
        }
        cfg.workspace_root = gopath::clean(Style::NATIVE, &cfg.workspace_root);
        return Ok(cfg);
    }
    Ok(Config {
        workspace_root: root,
        ..Config::default()
    })
}

/// Go's `errors.Is(err, fs.ErrNotExist)`.
pub(crate) fn is_not_exist(err: &io::Error) -> bool {
    if cfg!(windows) {
        // ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND and ERROR_BAD_NETPATH.
        matches!(err.raw_os_error(), Some(2 | 3 | 53))
    } else {
        err.kind() == io::ErrorKind::NotFound
    }
}

/// Go's `os.Getwd`. Elsewhere than Windows, Go returns `$PWD` when it names the current
/// folder, which keeps a path reached through a symbolic link.
pub(crate) fn go_getwd() -> Result<String, PathError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if let Some(pwd) = std::env::var_os("PWD")
            && pwd.as_encoded_bytes().first() == Some(&b'/')
        {
            let dot = fs::metadata(".").map_err(|err| PathError::new("stat", ".", err))?;
            if let Ok(named) = fs::metadata(&pwd)
                && named.dev() == dot.dev()
                && named.ino() == dot.ino()
            {
                return Ok(pwd.to_string_lossy().into_owned());
            }
        }
    }
    let dir = std::env::current_dir().map_err(|err| PathError::new("getwd", "", err))?;
    Ok(dir.to_string_lossy().into_owned())
}

/// Go's `filepath.Abs`: Windows asks the system (`GetFullPathNameW`, as Rust's
/// `std::path::absolute` does); elsewhere the path is joined to the current folder.
/// Either way the result is cleaned.
pub(crate) fn go_abs(path: &str) -> Result<String, PathError> {
    if cfg!(windows) {
        let path = if path.is_empty() { "." } else { path };
        let full = std::path::absolute(path).map_err(|err| PathError::new("", "", err))?;
        Ok(gopath::clean(Style::NATIVE, &full.to_string_lossy()))
    } else if gopath::is_abs(Style::NATIVE, path) {
        Ok(gopath::clean(Style::NATIVE, path))
    } else {
        Ok(gopath::join(Style::NATIVE, &go_getwd()?, path))
    }
}

/// Go's `loadFile`.
fn load_file(path: &str) -> Result<Config, FileProblem> {
    let ext = gopath::ext(Style::NATIVE, path);
    if ext == ".yaml" || ext == ".yml" {
        // Python reads these with PyYAML; Go has no YAML reader among its modules.
        return Err(FileProblem::Yaml);
    }
    let data = read_file(path).map_err(FileProblem::Io)?;
    json::check_syntax(&data).map_err(FileProblem::InvalidJson)?;
    json::check_numbers(&data).map_err(FileProblem::InvalidJson)?;
    if Lexer::new(&data).next_token() != Some(Token::ObjectStart) {
        return Err(FileProblem::NotObject);
    }
    // TODO(phase 5, halted): strict validation. Unknown keys are ignored on purpose;
    // Python rejects them. Keys that are left out keep their defaults.
    let draft = Decoder::new(&data)
        .config()
        .map_err(FileProblem::InvalidConfiguration)?;
    Ok(draft.finish())
}

/// Go's `os.ReadFile`.
pub(crate) fn read_file(path: &str) -> Result<Vec<u8>, PathError> {
    let mut file = fs::File::open(path).map_err(|err| PathError::new("open", path, err))?;
    let mut data = Vec::new();
    file.read_to_end(&mut data)
        .map_err(|err| PathError::new("read", path, err))?;
    Ok(data)
}

/// Writes `cfg` like Python's `json.dump(cfg.to_dict(), f, indent=2)`, creating the
/// folder first (Go: `Save`). The file is written in place, not renamed into place,
/// with permissions 0644 on Linux and macOS, as Go's `os.WriteFile` does.
///
/// # Errors
///
/// [`SaveError`] with Go's text (`mkdir <folder>: …`, `open <file>: …`,
/// `write <file>: …`).
pub fn save(cfg: &Config, path: &str) -> Result<(), SaveError> {
    let data = pyjson::marshal_indent(&cfg.to_value()).map_err(SaveError::Encode)?;
    // Go's `filepath.Dir` is never empty.
    mkdir_all(&gopath::dir(Style::NATIVE, path)).map_err(SaveError::Io)?;
    write_file(path, data.as_bytes()).map_err(SaveError::Io)
}

/// Go's `syscall.ENOTDIR`: on Windows Go uses `ERROR_PATH_NOT_FOUND`.
fn not_a_directory() -> io::Error {
    io::Error::from_raw_os_error(if cfg!(windows) { 3 } else { 20 })
}

/// Go's `os.MkdirAll(path, 0o755)`, step for step, so its errors name the same folder.
pub(crate) fn mkdir_all(path: &str) -> Result<(), PathError> {
    if let Ok(info) = fs::metadata(path) {
        if info.is_dir() {
            return Ok(());
        }
        return Err(PathError::new("mkdir", path, not_a_directory()));
    }
    // The parent: drop trailing separators, then the last part and its separator.
    let bytes = path.as_bytes();
    let is_sep = |c: u8| std::path::is_separator(char::from(c));
    let mut i = bytes.len();
    while i > 0 && is_sep(bytes[i - 1]) {
        i -= 1;
    }
    while i > 0 && !is_sep(bytes[i - 1]) {
        i -= 1;
    }
    let parent = &path[..i.saturating_sub(1)];
    if parent.len() > gopath::volume_name(Style::NATIVE, path).len() {
        mkdir_all(parent)?;
    }
    #[cfg(unix)]
    let builder = {
        let mut builder = fs::DirBuilder::new();
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o755);
        builder
    };
    #[cfg(not(unix))]
    let builder = fs::DirBuilder::new();
    if let Err(err) = builder.create(path) {
        // Handles paths like "foo/." by checking that the folder isn't there now.
        if fs::symlink_metadata(path).is_ok_and(|info| info.is_dir()) {
            return Ok(());
        }
        return Err(PathError::new("mkdir", path, err));
    }
    Ok(())
}

/// Go's `os.WriteFile(path, data, 0o644)`: create or truncate, then write. Rust's `File`
/// can't report an error from closing it, which Go would return (see PORTING.md).
pub(crate) fn write_file(path: &str, data: &[u8]) -> Result<(), PathError> {
    if cfg!(windows) && path.is_empty() {
        // Go's `syscall.Open` refuses an empty name with ERROR_FILE_NOT_FOUND.
        return Err(PathError::new(
            "open",
            path,
            io::Error::from_raw_os_error(2),
        ));
    }
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o644);
    let mut file = options.open(path).map_err(|err| {
        // Go reports "is a directory" when Windows refuses to open a folder for writing.
        if cfg!(windows)
            && err.kind() == io::ErrorKind::PermissionDenied
            && fs::metadata(path).is_ok_and(|info| info.is_dir())
        {
            return PathError::new("open", path, io::Error::other("is a directory"));
        }
        PathError::new("open", path, err)
    })?;
    file.write_all(data)
        .map_err(|err| PathError::new("write", path, err))
}

/// A list while Go decodes into it: Go reuses the old elements, so `null` in a later
/// copy of the same key keeps what an earlier one wrote. `slots` holds every element
/// written so far (Go's backing array); the first `len` are the list.
#[derive(Clone, Debug)]
struct GoSlice {
    slots: Vec<String>,
    len: usize,
}

impl GoSlice {
    fn from_vec(items: Vec<String>) -> Self {
        let len = items.len();
        Self { slots: items, len }
    }

    fn into_vec(mut self) -> Vec<String> {
        self.slots.truncate(self.len);
        self.slots
    }
}

/// A [`Config`] while it is decoded, with Go's slices.
struct Draft {
    cfg: Config,
    watch_paths: Option<GoSlice>,
    ignore_patterns: Option<GoSlice>,
    sync_branches: Option<GoSlice>,
}

impl Draft {
    fn new() -> Self {
        let mut cfg = Config::default();
        Self {
            watch_paths: cfg.watch_paths.take().map(GoSlice::from_vec),
            ignore_patterns: cfg.ignore_patterns.take().map(GoSlice::from_vec),
            sync_branches: Some(GoSlice::from_vec(std::mem::take(
                &mut cfg.git.sync_branches,
            ))),
            cfg,
        }
    }

    fn finish(self) -> Config {
        let mut cfg = self.cfg;
        cfg.watch_paths = self.watch_paths.map(GoSlice::into_vec);
        cfg.ignore_patterns = self.ignore_patterns.map(GoSlice::into_vec);
        // Go: a nil `sync_branches` becomes an empty list.
        cfg.git.sync_branches = self
            .sync_branches
            .map(GoSlice::into_vec)
            .unwrap_or_default();
        cfg
    }
}

const CONFIG_FIELDS: [&str; 10] = [
    "workspace_root",
    "orchestra_dir",
    "coordination_file",
    "watch_paths",
    "ignore_patterns",
    "debounce_ms",
    "lock_lease_seconds",
    "git",
    "ci",
    "pipeline",
];
const GIT_FIELDS: [&str; 7] = [
    "enabled",
    "main_branch",
    "sync_branches",
    "remote",
    "auto_commit",
    "auto_push",
    "commit_prefix",
];
const CI_FIELDS: [&str; 5] = [
    "enabled",
    "provider",
    "workflow_name",
    "poll_interval_seconds",
    "timeout_seconds",
];
const PIPELINE_FIELDS: [&str; 4] = [
    "verify_command",
    "pre_claim_command",
    "post_sync_command",
    "on_error_command",
];

/// The field a member name sets: the same name, or else one equal to it in any case
/// (Go's `strings.EqualFold`, which also matches `ſ` to `s` and the Kelvin sign to `k`).
/// Dashes and underscores must match.
fn field_index(fields: &[&str], name: &str) -> Option<usize> {
    fields
        .iter()
        .position(|field| *field == name)
        .or_else(|| fields.iter().position(|field| equal_fold(name, field)))
}

/// Go's `strings.EqualFold` for a field name made of `a`-`z` and `_`.
fn equal_fold(name: &str, field: &str) -> bool {
    name.chars().count() == field.chars().count()
        && name.chars().zip(field.chars()).all(|(c, f)| {
            c == f
                || (c.is_ascii() && c.to_ascii_lowercase() == f)
                || (f == 's' && c == '\u{17f}')
                || (f == 'k' && c == '\u{212a}')
        })
}

/// Go's second read, into the defaults, with `encoding/json`'s v1 rules in Go 1.27:
/// after a value of the wrong type it goes on, and reports the first error.
struct Decoder<'a> {
    lexer: Lexer<'a>,
    path: Vec<String>,
    error: Option<String>,
}

impl<'a> Decoder<'a> {
    fn new(input: &'a [u8]) -> Self {
        Self {
            lexer: Lexer::new(input),
            path: Vec::new(),
            error: None,
        }
    }

    fn next(&mut self) -> Token<'a> {
        // The syntax was checked, so a value is always there.
        self.lexer.next_token().unwrap_or(Token::Null)
    }

    /// Keeps the first error, and skips the rest of the value.
    fn wrong_type(&mut self, token: &Token<'_>, value: String, ty: &str) {
        if self.error.is_none() {
            self.error = Some(json::type_error(&value, "Config", &self.path, ty));
        }
        self.lexer.skip_rest(token);
    }

    fn mismatch(&mut self, token: &Token<'_>, ty: &str) {
        self.wrong_type(token, token.kind().to_owned(), ty);
    }

    fn config(mut self) -> Result<Draft, String> {
        let mut draft = Draft::new();
        // The caller checked that the text is an object.
        let _ = self.next();
        while let Token::String(name) = self.next() {
            let field = field_index(&CONFIG_FIELDS, &name);
            self.path.push(name);
            let cfg = &mut draft.cfg;
            match field {
                Some(0) => self.string(&mut cfg.workspace_root),
                Some(1) => self.string(&mut cfg.orchestra_dir),
                Some(2) => self.optional_string(&mut cfg.coordination_file),
                Some(3) => self.slice(&mut draft.watch_paths),
                Some(4) => self.slice(&mut draft.ignore_patterns),
                Some(5) => self.int(&mut cfg.debounce_ms),
                Some(6) => self.int(&mut cfg.lock_lease_seconds),
                Some(7) => self.git(&mut draft.cfg.git, &mut draft.sync_branches),
                Some(8) => self.ci(&mut draft.cfg.ci),
                Some(9) => self.pipeline(&mut draft.cfg.pipeline),
                _ => {
                    let token = self.next();
                    self.lexer.skip_rest(&token);
                }
            }
            self.path.pop();
        }
        match self.error {
            Some(message) => Err(message),
            None => Ok(draft),
        }
    }

    /// Reads an object into a struct: `null` keeps it, any other kind is an error.
    /// `member` reads one field, given its index and the member's name.
    fn object(&mut self, ty: &str, fields: &[&str], mut member: impl FnMut(&mut Self, usize)) {
        let token = self.next();
        match token {
            Token::Null => return,
            Token::ObjectStart => {}
            _ => return self.mismatch(&token, ty),
        }
        while let Token::String(name) = self.next() {
            let field = field_index(fields, &name);
            self.path.push(name);
            match field {
                Some(i) => member(self, i),
                None => {
                    let token = self.next();
                    self.lexer.skip_rest(&token);
                }
            }
            self.path.pop();
        }
    }

    fn git(&mut self, git: &mut GitSync, sync_branches: &mut Option<GoSlice>) {
        self.object("config.GitSync", &GIT_FIELDS, |d, i| match i {
            0 => d.bool(&mut git.enabled),
            1 => d.string(&mut git.main_branch),
            2 => d.slice(sync_branches),
            3 => d.string(&mut git.remote),
            4 => d.bool(&mut git.auto_commit),
            5 => d.bool(&mut git.auto_push),
            _ => d.string(&mut git.commit_prefix),
        });
    }

    fn ci(&mut self, ci: &mut Ci) {
        self.object("config.CI", &CI_FIELDS, |d, i| match i {
            0 => d.bool(&mut ci.enabled),
            1 => d.string(&mut ci.provider),
            2 => d.string(&mut ci.workflow_name),
            3 => d.int(&mut ci.poll_interval_seconds),
            _ => d.int(&mut ci.timeout_seconds),
        });
    }

    fn pipeline(&mut self, pipeline: &mut Pipeline) {
        self.object("config.Pipeline", &PIPELINE_FIELDS, |d, i| match i {
            0 => d.optional_string(&mut pipeline.verify_command),
            1 => d.optional_string(&mut pipeline.pre_claim_command),
            2 => d.optional_string(&mut pipeline.post_sync_command),
            _ => d.optional_string(&mut pipeline.on_error_command),
        });
    }

    /// A Go `string`: `null` keeps it.
    fn string(&mut self, out: &mut String) {
        match self.next() {
            Token::String(text) => *out = text,
            Token::Null => {}
            token => self.mismatch(&token, "string"),
        }
    }

    /// A Go `*string`: `null` makes it nil.
    fn optional_string(&mut self, out: &mut Option<String>) {
        match self.next() {
            Token::String(text) => *out = Some(text),
            Token::Null => *out = None,
            token => self.mismatch(&token, "string"),
        }
    }

    /// A Go `bool`: `null` keeps it.
    fn bool(&mut self, out: &mut bool) {
        match self.next() {
            Token::Bool(b) => *out = b,
            Token::Null => {}
            token => self.mismatch(&token, "bool"),
        }
    }

    /// A Go `int` (64 bits): only an integer that fits, as Go's `strconv.ParseInt` reads
    /// it; `null` keeps it.
    fn int(&mut self, out: &mut i64) {
        match self.next() {
            Token::Number(text) => match text.parse::<i64>() {
                Ok(n) => *out = n,
                Err(_) => {
                    let token = Token::Number(text);
                    self.wrong_type(&token, format!("number {text}"), "int");
                }
            },
            Token::Null => {}
            token => self.mismatch(&token, "int"),
        }
    }

    /// A Go `[]string`: `null` makes it nil, and an array is read into the old elements.
    /// `[]` gives a new empty list.
    fn slice(&mut self, out: &mut Option<GoSlice>) {
        let token = self.next();
        match token {
            Token::Null => {
                *out = None;
                return;
            }
            Token::ArrayStart => {}
            _ => return self.mismatch(&token, "[]string"),
        }
        let mut slice = out.take().unwrap_or_else(|| GoSlice::from_vec(Vec::new()));
        let mut i = 0;
        loop {
            match self.next() {
                Token::End => break,
                token => {
                    if i == slice.slots.len() {
                        slice.slots.push(String::new());
                    }
                    self.path.push(i.to_string());
                    match token {
                        Token::String(text) => slice.slots[i] = text,
                        Token::Null => {}
                        other => self.mismatch(&other, "string"),
                    }
                    self.path.pop();
                    i += 1;
                }
            }
        }
        *out = Some(if i == 0 {
            GoSlice::from_vec(Vec::new())
        } else {
            slice.len = i;
            slice
        });
    }
}

#[cfg(test)]
#[path = "config_tests.rs"]
mod tests;
