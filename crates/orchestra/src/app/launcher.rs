//! `orchestra serve` and `orchestra ui` (Go: `internal/app/launcher.go`): they open the
//! data folder, serve on a random 127.0.0.1 port until stopped, and clean up. The server
//! itself is in [`super::server`].

use std::fmt;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use orchestra_platform::gopath::{self, Style};
use orchestra_platform::os_message;

use super::server::{Running, reserve_listener, start};
use super::{
    App, AppConfig, BOOTSTRAP_TTL, Factory, FolderPicker, KeyPresent, Log, ModelCatalog,
    NewAppError, PlayerHealthCheck, RandomError, UiAssetsMissing, Web,
};
use crate::core::bus::StopSignal;
use crate::players::offer;
use crate::store::{Store, StoreError};

/// How often a server waiting for its stop signal wakes up; the signal itself wakes it at
/// once.
const WAIT_STEP: Duration = Duration::from_secs(3600);

/// Opens an address in the user's browser (Go: `LaunchConfig.OpenBrowser`).
pub type OpenBrowser = Box<dyn Fn(&str) -> io::Result<()>>;

/// What the server needs from the rest of the program (Go: `LaunchConfig`, with the parts
/// of `Config` that the launcher doesn't fill in itself). The launch token is always a new
/// one.
#[derive(Default)]
pub struct LaunchConfig {
    /// The data folder; "" is `~/.orchestra`.
    pub data_dir: String,
    /// Builds each turn's player.
    pub factory: Option<Factory>,
    /// Checks the local players.
    pub player_health: Option<PlayerHealthCheck>,
    /// The OpenRouter catalog.
    pub models: Option<ModelCatalog>,
    /// Checks the keyring for a saved key.
    pub key_present: Option<KeyPresent>,
    /// The system's folder dialog, for a program with a window (`desktop/`); in the
    /// browser there is none.
    pub folder_picker: Option<FolderPicker>,
    /// The UI, for [`run_ui`]; [`serve`] never uses it.
    pub web: Option<Web>,
    /// Where failures are logged.
    pub log: Option<Log>,
    /// Opens the browser, for [`run_ui`]; `None` is the system's default browser.
    pub open_browser: Option<OpenBrowser>,
}

/// Why the server couldn't run. The text follows `[FAILED] ` on the command line.
#[derive(Debug)]
pub enum LaunchError {
    /// No home folder to put the data folder in, with Go's text.
    NoHome(&'static str),
    /// No local port could be reserved.
    Listen(io::Error),
    /// The data folder couldn't be opened, or another server has it.
    Store(StoreError),
    /// The app refused its configuration.
    App(NewAppError),
    /// The UI isn't in this build (Go: `ErrUIAssetsMissing`).
    UiAssetsMissing(UiAssetsMissing),
    /// The random generator failed while making the page's one-use code.
    Random(RandomError),
    /// The server couldn't start, failed, or couldn't close its store.
    Server(io::Error),
}

impl fmt::Display for LaunchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoHome(text) => f.write_str(text),
            Self::Listen(err) => write!(f, "listen tcp4 127.0.0.1:0: {}", os_message(err)),
            Self::Store(err) => err.fmt(f),
            Self::App(err) => err.fmt(f),
            Self::UiAssetsMissing(err) => err.fmt(f),
            Self::Random(err) => err.fmt(f),
            Self::Server(err) => f.write_str(&os_message(err)),
        }
    }
}

impl std::error::Error for LaunchError {}

/// `~/.orchestra` (Go: `DefaultDataDir`).
fn default_data_dir() -> Result<PathBuf, LaunchError> {
    let (name, missing) = if cfg!(windows) {
        ("USERPROFILE", "%userprofile% is not defined")
    } else {
        ("HOME", "$HOME is not defined")
    };
    match std::env::var_os(name) {
        Some(home) if !home.is_empty() => Ok(match home.to_str() {
            Some(home) => gopath::join(Style::NATIVE, home, ".orchestra").into(),
            // Changing a name that isn't Unicode would open another folder.
            None => PathBuf::from(home).join(".orchestra"),
        }),
        _ => Err(LaunchError::NoHome(missing)),
    }
}

/// Reserves a loopback port, opens the store and starts serving (Go: `StartRuntime`).
///
/// # Errors
///
/// [`LaunchError`]; nothing is left running or locked.
pub fn start_runtime(cfg: LaunchConfig) -> Result<Running, LaunchError> {
    let listener = reserve_listener().map_err(LaunchError::Listen)?;
    let port = listener.local_addr().map_err(LaunchError::Listen)?.port();
    let root = if cfg.data_dir.is_empty() {
        default_data_dir()?
    } else {
        PathBuf::from(cfg.data_dir)
    };
    // Agents are asked for their models in a folder under it, which becomes their home folder:
    // a relative one would mean another place there.
    let root = std::path::absolute(&root).unwrap_or(root);
    let mut store = Store::open(&root).map_err(LaunchError::Store)?;
    let warnings = store.take_warnings();
    if let Some(log) = &cfg.log {
        for warning in warnings {
            log(&warning);
        }
    }
    let app = App::new(AppConfig {
        store,
        port,
        token: String::new(), // always a new one
        player_health: cfg.player_health,
        models: cfg.models,
        agent_options: Some(Arc::new(offer::offered)),
        key_present: cfg.key_present,
        folder_picker: cfg.folder_picker,
        web: cfg.web,
        log: cfg.log,
        factory: cfg.factory,
    })
    .map_err(LaunchError::App)?;
    start(listener, app).map_err(LaunchError::Server)
}

impl Running {
    /// The server's address, such as `http://127.0.0.1:50123` (Go: `Origin`).
    #[must_use]
    pub fn origin(&self) -> String {
        format!("http://127.0.0.1:{}", self.port())
    }

    /// The page's address with a fresh one-use code after `#`, so it isn't sent to any
    /// server. It never holds the launch token (Go: `BootstrapURL`).
    ///
    /// # Errors
    ///
    /// The random generator failed.
    pub fn bootstrap_url(&self) -> Result<String, RandomError> {
        let nonce = self.app().bootstrap().issue(BOOTSTRAP_TTL)?;
        Ok(format!("{}/#bootstrap={nonce}", self.origin()))
    }
}

/// `orchestra serve`: the API only, printing its address and launch token, until `stop`
/// is given (Go: `Serve`).
///
/// # Errors
///
/// [`LaunchError`].
pub fn serve(
    mut cfg: LaunchConfig,
    stop: &StopSignal,
    out: &mut dyn Write,
) -> Result<(), LaunchError> {
    cfg.web = None;
    let running = start_runtime(cfg)?;
    // Write errors are ignored, as Go ignores what `fmt.Fprintf` returns. The token is
    // meant for this terminal's user, and is never written anywhere else.
    let _ = write!(
        out,
        "Orchestra API: {}\nAuthorization: Bearer {}\nKeep this launch token private. Ctrl+C \
         stops the server. This command serves the API only.\n",
        running.origin(),
        running.app().token()
    );
    finish(running, stop, out)
}

/// `orchestra ui`: serves the page, opens it in the browser and runs until `stop` is given
/// (Go: `RunUI`).
///
/// # Errors
///
/// [`LaunchError`]. A browser that doesn't open isn't one: the address is printed instead.
pub fn run_ui(
    mut cfg: LaunchConfig,
    stop: &StopSignal,
    out: &mut dyn Write,
) -> Result<(), LaunchError> {
    if cfg.web.is_none() {
        return Err(LaunchError::UiAssetsMissing(UiAssetsMissing));
    }
    let open = cfg
        .open_browser
        .take()
        .unwrap_or_else(|| Box::new(open_browser));
    let running = start_runtime(cfg)?;
    let url = running.bootstrap_url().map_err(LaunchError::Random)?;
    let _ = match open(&url) {
        // The code works once and for 60 seconds; this terminal is local.
        Err(err) => writeln!(
            out,
            "Could not open a browser ({}). Open this address within 60 seconds:\n{url}",
            os_message(&err)
        ),
        Ok(()) => writeln!(
            out,
            "Orchestra is open in your browser. Ctrl+C stops the local server."
        ),
    };
    finish(running, stop, out)
}

/// Waits for `stop`, then stops the server: running turns are cancelled and cleaned up
/// before this returns.
fn finish(running: Running, stop: &StopSignal, out: &mut dyn Write) -> Result<(), LaunchError> {
    let _ = out.flush();
    while !stop.wait(WAIT_STEP) {}
    running.stop().map_err(LaunchError::Server)
}

/// The program that opens addresses in the default browser, and its arguments before the
/// address. No shell is involved.
#[cfg(windows)]
fn browser_command() -> io::Result<(PathBuf, &'static [&'static str])> {
    let root = std::env::var_os("SystemRoot").filter(|root| !root.is_empty());
    let root = root.map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
    let program = root.join("System32").join("rundll32.exe");
    Ok((program, &["url.dll,FileProtocolHandler"]))
}

/// The program that opens addresses in the default browser. No shell is involved.
#[cfg(unix)]
fn browser_command() -> io::Result<(PathBuf, &'static [&'static str])> {
    let name = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let program = orchestra_platform::find::resolve(name).ok_or_else(|| {
        let text = format!("exec: \"{name}\": executable file not found in $PATH");
        io::Error::new(io::ErrorKind::NotFound, text)
    })?;
    Ok((program, &[]))
}

/// Hands `url` to the default browser without waiting for it (Go: `openBrowser`). The
/// caller checks where an address that isn't its own leads.
///
/// # Errors
///
/// The browser couldn't be started.
pub fn open_browser(url: &str) -> io::Result<()> {
    let (program, args) = browser_command()?;
    let mut child = Command::new(program)
        .args(args)
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    // Only collects its exit; without the thread it is collected when the program ends.
    let _ = std::thread::Builder::new().spawn(move || child.wait());
    Ok(())
}

#[cfg(test)]
#[path = "launcher_tests.rs"]
mod tests;
