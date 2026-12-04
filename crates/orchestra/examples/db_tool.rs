//! A test tool that opens an Orchestra data folder with the Rust store code. It is the
//! Rust match for `tests/parity/dbtool` (Go): the comparison suite's database tests
//! (`tests/parity/db_test.go`) run both on the same folders. As an example, it is never
//! built into a release, and it only ever sees made-up data.
//!
//! ```text
//! db_tool add-event <dir> <session-id> <json-object>     prints "added <seq>"
//! db_tool blocked <dir>                                  prints "blocked <sid> <status> <project-id>"
//!                                                        lines sorted by session id, or "none"
//! db_tool begin-cleanup <dir> <session-id>               prints "ok"
//! db_tool end-turn <dir> <session-id> <status> clean|unclean   prints "ok"
//! db_tool hold <dir>                                     prints "locked", keeps the folder
//!                                                        open until stdin closes
//! ```
//!
//! Every `<dir>` must be a full path, so the tool can never reach the user's real data
//! folder. When another program holds the folder, a command prints "owned" and exits
//! with 3. Other failures, such as an unknown session, print "error: ..." on stderr and
//! exit with 1; wrong arguments and an event that isn't a JSON object exit with 2.
//!
//! Arguments that aren't valid Unicode are handled as in Go's tool. On Windows each lone
//! UTF-16 surrogate becomes U+FFFD. On Linux and macOS `<dir>` and `<session-id>` keep
//! their raw bytes; a session id that isn't UTF-8 can't match a saved one, so it is an
//! unknown session, as in Go. Only `<status>` differs: Go saves its raw bytes, while the
//! Rust store takes text, so each bad byte becomes U+FFFD (see `docs/rust/PORTING.md`).

use std::collections::BTreeMap;
use std::io::{self, Write as _};
use std::path::Path;
use std::process::ExitCode;

use orchestra::gojson::{self, Value};
use orchestra::store::{Store, StoreError};

const EXIT_ERROR: u8 = 1;
const EXIT_USAGE: u8 = 2;
const EXIT_OWNED: u8 = 3;

/// Why the tool stopped.
enum Failure {
    Usage(String),
    Store(StoreError),
    Io(io::Error),
    /// The command and closing the store both failed (Go's `errors.Join`).
    Joined(Box<Failure>, StoreError),
}

impl Failure {
    /// The text after "error: ". Joined errors are one per line, as Go prints them.
    fn message(&self) -> String {
        match self {
            Self::Usage(msg) => msg.clone(),
            Self::Store(err) => err.to_string(),
            Self::Io(err) => err.to_string(),
            Self::Joined(first, second) => format!("{}\n{second}", first.message()),
        }
    }
}

impl From<StoreError> for Failure {
    fn from(err: StoreError) -> Self {
        Self::Store(err)
    }
}

impl From<io::Error> for Failure {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

fn main() -> ExitCode {
    let args: Vec<Vec<u8>> = std::env::args_os().skip(1).map(arg_bytes).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(Failure::Store(StoreError::Owned)) => {
            // Exit code 3 alone would do, but Go's tool prints this too.
            let _ = say("owned");
            ExitCode::from(EXIT_OWNED)
        }
        Err(Failure::Usage(msg)) => {
            eprintln!("usage: {msg}");
            ExitCode::from(EXIT_USAGE)
        }
        Err(failure) => {
            eprintln!("error: {}", failure.message());
            ExitCode::from(EXIT_ERROR)
        }
    }
}

/// An argument's bytes. On Linux and macOS these are the raw bytes, which the JSON reader
/// checks itself, as Go's does. On Windows each lone UTF-16 surrogate becomes U+FFFD,
/// as Go's argument decoding does.
fn arg_bytes(arg: std::ffi::OsString) -> Vec<u8> {
    #[cfg(unix)]
    {
        std::os::unix::ffi::OsStringExt::into_vec(arg)
    }
    #[cfg(not(unix))]
    {
        arg.to_string_lossy().into_owned().into_bytes()
    }
}

/// Text for the store, with U+FFFD for each byte that isn't UTF-8 (see the module docs).
fn text(arg: &[u8]) -> String {
    String::from_utf8_lossy(arg).into_owned()
}

/// A session id as given. One that isn't UTF-8 can't name a saved session, whose ids are
/// text, so looking it up fails the way Go's lookup of its raw bytes does.
fn session_id(arg: &[u8]) -> Result<&str, StoreError> {
    std::str::from_utf8(arg).map_err(|_| StoreError::NotFound("Unknown session"))
}

fn run(args: &[Vec<u8>]) -> Result<(), Failure> {
    let [command, dir, rest @ ..] = args else {
        return Err(Failure::Usage(
            "dbtool make|dump|add-event|blocked|begin-cleanup|end-turn|hold <dir> ...".into(),
        ));
    };
    let command = text(command);
    let dir = path_arg(dir);
    // An empty folder would make Go's OpenStore use the user's real data folder.
    if dir.as_os_str().is_empty() || !dir.is_absolute() {
        return Err(Failure::Usage("<dir> must be a full path".into()));
    }
    let need = |n: usize| {
        if rest.len() == n {
            Ok(())
        } else {
            Err(Failure::Usage(format!(
                "{command} takes {n} arguments after <dir>"
            )))
        }
    };
    match command.as_str() {
        "add-event" => {
            need(2)?;
            let Some(event) = gojson::decode(&rest[1]).ok().and_then(Value::into_object) else {
                return Err(Failure::Usage("the event must be a JSON object".into()));
            };
            with_store(&dir, |store| {
                add_event(store, session_id(&rest[0])?, &event)
            })
        }
        "blocked" => {
            need(0)?;
            with_store(&dir, print_blocked)
        }
        "begin-cleanup" => {
            need(1)?;
            with_store(&dir, |store| {
                let sid = session_id(&rest[0])?;
                store.session(sid)?;
                store.begin_cleanup(sid)?;
                Ok(say("ok")?)
            })
        }
        "end-turn" => {
            need(3)?;
            let clean = match rest[2].as_slice() {
                b"clean" => true,
                b"unclean" => false,
                _ => return Err(Failure::Usage("end-turn needs clean or unclean".into())),
            };
            let status = text(&rest[1]);
            with_store(&dir, |store| {
                let sid = session_id(&rest[0])?;
                store.session(sid)?;
                store.end_turn(sid, &status, clean)?;
                Ok(say("ok")?)
            })
        }
        "hold" => {
            need(0)?;
            with_store(&dir, |_| {
                say("locked")?;
                io::copy(&mut io::stdin().lock(), &mut io::sink())?;
                Ok(())
            })
        }
        // "make" and "dump" are only needed from the Go reference.
        _ => Err(Failure::Usage(format!("unknown command {command:?}"))),
    }
}

/// The folder argument, as the operating system gave it on Linux and macOS.
fn path_arg(arg: &[u8]) -> std::path::PathBuf {
    #[cfg(unix)]
    {
        std::path::PathBuf::from(<std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(arg))
    }
    #[cfg(not(unix))]
    {
        std::path::PathBuf::from(text(arg))
    }
}

/// Opens the data folder the way the app does, runs `f` and closes it. Like Go's
/// `errors.Join(f(s), s.Close())`, the store is closed even when `f` fails.
fn with_store(
    dir: &Path,
    f: impl FnOnce(&mut Store) -> Result<(), Failure>,
) -> Result<(), Failure> {
    let mut store = Store::open(dir)?;
    let result = f(&mut store);
    for warning in store.take_warnings() {
        eprintln!("{warning}");
    }
    match (result, store.close()) {
        (Ok(()), closed) => Ok(closed?),
        (Err(failure), Ok(())) => Err(failure),
        (Err(failure), Err(closed)) => Err(Failure::Joined(Box::new(failure), closed)),
    }
}

fn add_event(store: &mut Store, sid: &str, event: &BTreeMap<String, Value>) -> Result<(), Failure> {
    let record = store.append(sid, event, None)?;
    Ok(say(&format!("added {}", record.seq))?)
}

fn print_blocked(store: &mut Store) -> Result<(), Failure> {
    let mut blocked = store.blocked_sessions()?;
    if blocked.is_empty() {
        return Ok(say("none")?);
    }
    blocked.sort_by(|a, b| a.session.id.cmp(&b.session.id));
    for b in blocked {
        say(&format!(
            "blocked {} {} {}",
            b.session.id, b.session.status, b.session.project_id
        ))?;
    }
    Ok(())
}

fn say(line: &str) -> io::Result<()> {
    let mut out = io::stdout().lock();
    writeln!(out, "{line}")?;
    out.flush()
}
