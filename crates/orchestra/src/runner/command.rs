//! What to run, and how Go's `exec.Command` and `Cmd.Start` turn it into a process.

use std::collections::BTreeMap;
use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use orchestra_platform::find;
use orchestra_platform::gopath::{self, Style};
use orchestra_platform::{go_quote, os_message};

use crate::core::bus::StopSignal;

/// A shell string or a direct argument list (Go: `Command`).
///
/// Go's `ArgsCommand()` with no arguments at all quietly becomes an empty shell string;
/// no caller does that, and here an empty list is always "empty command", as Go's
/// `ArgsCommand(list...)` with an empty list is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// Runs through `cmd.exe /c` on Windows and `/bin/sh -c` elsewhere (Go:
    /// `ShellCommand`).
    Shell(String),
    /// Runs the first argument directly, with no shell (Go: `ArgsCommand`).
    Args(Vec<String>),
}

impl Command {
    /// Go: `ShellCommand`.
    #[must_use]
    pub fn shell(command: &str) -> Self {
        Self::Shell(command.to_owned())
    }

    /// Go: `ArgsCommand`.
    #[must_use]
    pub fn args<I, S>(args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self::Args(args.into_iter().map(Into::into).collect())
    }

    /// How the command is shown in results (Go: `display`).
    pub(crate) fn display(&self) -> String {
        match self {
            Self::Shell(command) => command.clone(),
            Self::Args(args) => args.join(" "),
        }
    }
}

/// What one run may change (Go: `Options`). Its debug text hides env values.
#[derive(Clone, Default)]
pub struct Options {
    /// The folder to run in; empty means the runner's own.
    pub cwd: String,
    /// Variables added to this process's environment. Like Go, a name repeated with
    /// another case (`Path` and `PATH`) on Windows leaves one of them; which one isn't
    /// defined in Go either.
    pub env: BTreeMap<String, String>,
    /// The time limit; zero means [`super::DEFAULT_TIMEOUT`].
    pub timeout: Duration,
    /// Stops the command, and everything it started, once it is given (Go: `Ctx`).
    pub stop: StopSignal,
}

impl std::fmt::Debug for Options {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Options")
            .field("cwd", &self.cwd)
            .field("env", &super::RedactedEnv(&self.env))
            .field("timeout", &self.timeout)
            .finish()
    }
}

/// A command ready to start, and the program path Go names when starting it fails.
pub(super) struct Prepared {
    pub(super) cmd: std::process::Command,
    pub(super) program: String,
}

impl Prepared {
    /// Go's text for a failed start: `fork/exec <program>: <reason>`.
    pub(super) fn start_error(&self, err: &std::io::Error) -> String {
        format!("fork/exec {}: {}", self.program, os_message(err))
    }
}

/// Builds `c` the way Go's `buildCommand`, `exec.Command` and `Cmd.Start` do, failing
/// with Go's text where Go fails before the process is created. Stdin is empty (Go's
/// nil `Stdin`); the caller sets up stdout and stderr.
///
/// With `shim_guard` (Go's `Run` on Windows), an argument list is refused after the
/// program is found and before anything else when cmd.exe would reinterpret it (Go:
/// `CheckShimCommand`).
pub(super) fn prepare(
    c: &Command,
    cwd: &str,
    env: &BTreeMap<String, String>,
    shim_guard: bool,
) -> Result<Prepared, String> {
    let (name, args): (String, &[String]) = match c {
        Command::Args(args) => match args.split_first() {
            None => return Err("empty command".to_owned()),
            Some((name, rest)) => (name.clone(), rest),
        },
        Command::Shell(_) => (shell_program(), &[]),
    };
    let (program, run_path) = program_path(&name, cwd)?;
    if shim_guard && matches!(c, Command::Args(_)) {
        // Go checks `cmd.Path` (the program as found) and `cmd.Args[0]` (the name).
        find::check_shim_command(std::path::Path::new(&program), &name, args)
            .map_err(|err| err.to_string())?;
    }
    if env
        .iter()
        .any(|(key, value)| key.contains('\0') || value.contains('\0'))
    {
        return Err("exec: environment variable contains NUL".to_owned());
    }
    let shell = match c {
        Command::Shell(command) => command.as_str(),
        Command::Args(_) => "",
    };
    if [program.as_str(), cwd, shell]
        .into_iter()
        .chain(args.iter().map(String::as_str))
        .any(|text| text.contains('\0'))
    {
        return Err(format!("fork/exec {program}: invalid argument"));
    }
    let mut cmd = std::process::Command::new(run_path);
    match c {
        Command::Args(_) => {
            cmd.args(args);
        }
        Command::Shell(command) => add_shell_arguments(&mut cmd, command),
    }
    if !cwd.is_empty() {
        cmd.current_dir(cwd);
    }
    cmd.envs(env).stdin(Stdio::null());
    Ok(Prepared { cmd, program })
}

/// The shell: `COMSPEC`, or `cmd.exe` when it isn't set (Windows); `/bin/sh` elsewhere.
fn shell_program() -> String {
    if cfg!(windows) {
        match std::env::var("COMSPEC") {
            Ok(comspec) if !comspec.is_empty() => comspec,
            _ => "cmd.exe".to_owned(),
        }
    } else {
        "/bin/sh".to_owned()
    }
}

/// Go runs shell strings as Python's `subprocess(shell=True)` does on Windows:
/// `<COMSPEC> /c "<command>"`, passed as the raw command line, so no quoting that
/// `cmd.exe` doesn't understand is applied. Rust puts the program's name in quotes at
/// the start of that line, where Go doesn't; `cmd.exe` reads only what follows `/c`.
#[cfg(windows)]
fn add_shell_arguments(cmd: &mut std::process::Command, command: &str) {
    use std::os::windows::process::CommandExt as _;
    cmd.raw_arg(format!("/c \"{command}\""));
}

#[cfg(not(windows))]
fn add_shell_arguments(cmd: &mut std::process::Command, command: &str) {
    cmd.arg("-c").arg(command);
}

/// The program as Go names it in errors, and the path to start. Go's `exec.Command`
/// looks a bare name up on `PATH`; on Windows it also adds a `PATHEXT` extension to a
/// path that has none, and starts a relative path from the command's folder.
fn program_path(name: &str, cwd: &str) -> Result<(String, String), String> {
    let style = Style::NATIVE;
    if name.is_empty() {
        return Err("exec: no command".to_owned());
    }
    if gopath::base(style, name) == name {
        return match find::resolve(name) {
            Some(path) => {
                let path = path.to_string_lossy().into_owned();
                Ok((path.clone(), path))
            }
            None => Err(format!(
                "exec: {}: executable file not found in {}",
                go_quote(name),
                if cfg!(windows) { "%PATH%" } else { "$PATH" }
            )),
        };
    }
    if cfg!(windows) {
        windows_path(name, cwd)
    } else if gopath::is_abs(style, name) || cwd.is_empty() {
        Ok((name.to_owned(), name.to_owned()))
    } else {
        // Go starts the program after changing to `cwd`, so a relative path is inside it.
        Ok((name.to_owned(), gopath::join(style, cwd, name)))
    }
}

/// Go's Windows `lookExtensions` and `joinExeDirAndFName`, for a name with a separator.
fn windows_path(name: &str, cwd: &str) -> Result<(String, String), String> {
    let style = Style::Windows;
    let absolute = gopath::is_abs(style, name);
    let full = if absolute || cwd.is_empty() {
        name.to_owned()
    } else {
        gopath::join(style, cwd, name)
    };
    let ext = gopath::ext(style, name).to_lowercase();
    let program = if !ext.is_empty() && path_exts().contains(&ext) {
        name.to_owned()
    } else {
        let Some(found) = find::resolve(&full) else {
            return Err(format!("exec: {}: file does not exist", go_quote(&full)));
        };
        let found = found.to_string_lossy().into_owned();
        // Go assumes that the lookup only adds an extension.
        let added = found.strip_prefix(full.as_str()).unwrap_or_default();
        format!("{name}{added}")
    };
    let run_path = if absolute || cwd.is_empty() {
        program.clone()
    } else {
        gopath::join(style, cwd, &program)
    };
    Ok((program, run_path))
}

/// Go's Windows `pathExt`: the lowercased `PATHEXT` extensions, each starting with `.`,
/// or Go's default list when `PATHEXT` isn't set.
fn path_exts() -> Vec<String> {
    let value = std::env::var("PATHEXT").unwrap_or_default();
    if value.is_empty() {
        return [".com", ".exe", ".bat", ".cmd"].map(str::to_owned).to_vec();
    }
    value
        .to_lowercase()
        .split(';')
        .filter(|ext| !ext.is_empty())
        .map(|ext| {
            if ext.starts_with('.') {
                ext.to_owned()
            } else {
                format!(".{ext}")
            }
        })
        .collect()
}

/// Go's `ExitError.Error`.
pub(crate) fn exit_text(status: ExitStatus) -> String {
    if let Some(code) = status.code() {
        return format!("exit status {code}");
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            let name = match signal {
                2 => "interrupt".to_owned(),
                6 => "aborted".to_owned(),
                9 => "killed".to_owned(),
                11 => "segmentation fault".to_owned(),
                15 => "terminated".to_owned(),
                n => format!("signal {n}"),
            };
            return format!("signal: {name}");
        }
    }
    status.to_string()
}
