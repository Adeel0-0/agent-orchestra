//! A test tool that takes one of Orchestra's three OS locks with the Rust code and holds
//! it until stdin closes. It is the Rust match for `tests/parity/lockholder` (Go): the
//! comparison suite starts one of each to prove that the two languages exclude each
//! other. As an example, it is never built into a release.
//!
//! ```text
//! lock_holder guard <orchestra-folder>   prints "waiting", waits for writer.lock.guard,
//!                                        then prints "locked"
//! lock_holder server <data-folder>       prints "locked", or "owned" if another server
//!                                        holds server.lock (then it exits at once)
//! lock_holder daemon <orchestra-folder>  prints "locked", or "running" if another daemon
//!                                        holds daemon.lock (then it exits at once)
//! ```
//!
//! After printing "locked" it keeps the lock until stdin closes, then releases it and
//! exits 0. Errors go to stderr with exit code 1, and wrong arguments, including an
//! empty folder, exit with 2.

use std::io::{self, Write};
use std::path::Path;
use std::process::ExitCode;

use orchestra_platform::lock::{
    DaemonLock, DaemonLockError, GuardLock, ServerLock, ServerLockError,
};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [kind, folder] = args.as_slice() else {
        eprintln!("usage: lock_holder guard|server|daemon <folder>");
        return ExitCode::from(2);
    };
    if folder.is_empty() {
        // Never fall back to a default folder: that could be the user's real data.
        eprintln!("usage: lock_holder guard|server|daemon <folder>");
        return ExitCode::from(2);
    }
    match run(kind, Path::new(folder)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run(kind: &str, folder: &Path) -> Result<(), Box<dyn std::error::Error>> {
    match kind {
        "guard" => {
            say("waiting")?;
            let lock = GuardLock::acquire(folder)?;
            hold_until_stdin_closes()?;
            lock.release()?;
            Ok(())
        }
        "server" => {
            // Go's OpenStore creates the data folder before it takes the lock.
            std::fs::create_dir_all(folder)?;
            match ServerLock::take(folder) {
                Ok(lock) => {
                    hold_until_stdin_closes()?;
                    drop(lock);
                    Ok(())
                }
                Err(ServerLockError::Owned) => Ok(say("owned")?),
                Err(err) => Err(err.into()),
            }
        }
        "daemon" => {
            // Go's daemon.New creates the folder before Start takes the lock.
            std::fs::create_dir_all(folder)?;
            match DaemonLock::take(folder) {
                Ok(lock) => {
                    hold_until_stdin_closes()?;
                    drop(lock);
                    Ok(())
                }
                Err(DaemonLockError::Held) => Ok(say("running")?),
                Err(err) => Err(err.into()),
            }
        }
        other => Err(format!("unknown lock {other:?}").into()),
    }
}

fn hold_until_stdin_closes() -> io::Result<()> {
    say("locked")?;
    io::copy(&mut io::stdin().lock(), &mut io::sink())?;
    Ok(())
}

fn say(line: &str) -> io::Result<()> {
    let mut out = io::stdout().lock();
    writeln!(out, "{line}")?;
    out.flush()
}
