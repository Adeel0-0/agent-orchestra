//! A probe that proves the two hardest dependencies build and work on every target:
//! bundled SQLite (a C library compiled by `cc`) and HTTPS with rustls and the
//! operating system's certificate verifier. CI builds it for all six targets in
//! `.github/workflows/rust-builds.yml` and runs it where it can. As an example, it is
//! never part of the app and is never built into a release of it.
//!
//! ```text
//! build_probe             SQLite check, then one HTTPS GET to https://example.com
//! build_probe --offline   SQLite check only
//! ```
//!
//! On success it prints `sqlite <version>` and, unless `--offline`, `tls ok <status>`.
//! Any failure prints `build_probe: <message>` on stderr and exits with 1; wrong
//! arguments exit with 2.
//!
//! The SQLite settings and the HTTP settings below are the ones the app is planned to
//! use, so this probe also checks that they are accepted on every target.

use std::fmt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use rusqlite::Connection;
use ureq::Agent;
use ureq::tls::{RootCerts, TlsConfig};

/// The page fetched to prove TLS works.
const PROBE_URL: &str = "https://example.com";
/// Every network wait is this long. There is deliberately no limit on the whole call.
const NETWORK_WAIT: Duration = Duration::from_secs(30);
/// How long SQLite waits for a lock held by another connection.
const BUSY_TIMEOUT: Duration = Duration::from_millis(5000);
/// Text that is not ASCII, to prove the database stores UTF-8 unchanged.
const NON_ASCII_TEXT: &str = "héllo wörld ✓ 日本語 🚀";

/// What can go wrong in the probe. The message says which check failed.
#[derive(Debug)]
enum ProbeError {
    /// A SQLite check failed.
    Sqlite(String),
    /// The HTTPS request failed or returned something unexpected.
    Tls(String),
}

impl fmt::Display for ProbeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Sqlite(message) => write!(f, "sqlite check failed: {message}"),
            Self::Tls(message) => write!(f, "tls check failed: {message}"),
        }
    }
}

impl From<rusqlite::Error> for ProbeError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Sqlite(error.to_string())
    }
}

/// A database file in the temporary folder that is removed, with its WAL files, when
/// this value is dropped.
struct TempDatabase {
    path: PathBuf,
}

impl TempDatabase {
    fn new() -> Self {
        let name = format!("orchestra-build-probe-{}.db", std::process::id());
        let database = Self {
            path: std::env::temp_dir().join(name),
        };
        // A file left by an earlier crashed run with the same process id would hide mistakes.
        database.remove_files();
        database
    }

    fn remove_files(&self) {
        for suffix in ["", "-wal", "-shm"] {
            let mut name = self.path.clone().into_os_string();
            name.push(suffix);
            // The files may not exist (SQLite removes the WAL files on a clean close).
            let _ = std::fs::remove_file(PathBuf::from(name));
        }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDatabase {
    fn drop(&mut self) {
        self.remove_files();
    }
}

/// Opens a temporary database with the app's settings, stores a row with non-ASCII
/// text, reads it back, and returns the SQLite version.
fn check_sqlite() -> Result<String, ProbeError> {
    let database = TempDatabase::new();
    let connection = Connection::open(database.path())?;

    let mode: String = connection.query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))?;
    if !mode.eq_ignore_ascii_case("wal") {
        return Err(ProbeError::Sqlite(format!(
            "journal_mode is {mode:?}, expected \"wal\""
        )));
    }
    connection.pragma_update(None, "foreign_keys", "ON")?;
    let foreign_keys: i64 = connection.query_row("PRAGMA foreign_keys", [], |row| row.get(0))?;
    if foreign_keys != 1 {
        return Err(ProbeError::Sqlite("foreign_keys did not turn on".into()));
    }
    connection.busy_timeout(BUSY_TIMEOUT)?;
    let busy: i64 = connection.query_row("PRAGMA busy_timeout", [], |row| row.get(0))?;
    if busy != 5000 {
        return Err(ProbeError::Sqlite(format!(
            "busy_timeout is {busy}, expected 5000"
        )));
    }

    connection.execute_batch("CREATE TABLE note (id INTEGER PRIMARY KEY, body TEXT NOT NULL)")?;
    connection.execute("INSERT INTO note (body) VALUES (?1)", [NON_ASCII_TEXT])?;
    let stored: String = connection.query_row("SELECT body FROM note", [], |row| row.get(0))?;
    if stored != NON_ASCII_TEXT {
        return Err(ProbeError::Sqlite(format!(
            "stored text came back as {stored:?}"
        )));
    }
    Ok(rusqlite::version().to_string())
}

/// Makes one HTTPS GET with the operating system's certificate verifier and returns the
/// status code. A redirect or an error status is a failure: the probe expects a 2xx.
fn check_tls() -> Result<u16, ProbeError> {
    let tls = TlsConfig::builder()
        .root_certs(RootCerts::PlatformVerifier)
        .build();
    let config = Agent::config_builder()
        .tls_config(tls)
        .timeout_connect(Some(NETWORK_WAIT))
        .timeout_recv_response(Some(NETWORK_WAIT))
        .timeout_per_read(Some(NETWORK_WAIT))
        .timeout_global(None)
        .max_redirects(0)
        .max_redirects_will_error(false)
        .http_status_as_error(false)
        .build();
    let agent = Agent::new_with_config(config);
    let response = agent
        .get(PROBE_URL)
        .call()
        .map_err(|error| ProbeError::Tls(format!("GET {PROBE_URL}: {error}")))?;
    let status = response.status().as_u16();
    if !(200..300).contains(&status) {
        return Err(ProbeError::Tls(format!(
            "GET {PROBE_URL} returned status {status}, expected 2xx"
        )));
    }
    Ok(status)
}

fn run(offline: bool) -> Result<(), ProbeError> {
    println!("sqlite {}", check_sqlite()?);
    if !offline {
        println!("tls ok {}", check_tls()?);
    }
    Ok(())
}

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let offline = match arguments.as_slice() {
        [] => false,
        [flag] if flag == "--offline" => true,
        _ => {
            eprintln!("usage: build_probe [--offline]");
            return ExitCode::from(2);
        }
    };
    match run(offline) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("build_probe: {error}");
            ExitCode::FAILURE
        }
    }
}
