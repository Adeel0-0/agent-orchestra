//! The macOS login keychain through `/usr/bin/security`: read the way go-keyring v0.2.8
//! does (`keyring_darwin.go`), saved the way Go does (`credentials_darwin.go`, plain
//! text so Python can read it), deleted the way go-keyring does.

use std::io::{self, Read, Write};
use std::process::{Command, ExitStatus, Stdio};

use super::StoreError;
use super::keychain_text::{add_command, decode_output};
use crate::text::os_message;

/// The `security` program, by full path as in Go.
const SECURITY: &str = "/usr/bin/security";
/// What `security` says when there is no such entry.
const NOT_FOUND: &[u8] = b"could not be found";

fn io_error(err: &io::Error) -> StoreError {
    StoreError::Other(os_message(err))
}

/// Go's text for a failed exit.
fn exit_error(status: ExitStatus) -> StoreError {
    StoreError::Other(match status.code() {
        Some(code) => format!("exit status {code}"),
        None => status.to_string(),
    })
}

pub(super) fn get(service: &str, account: &str) -> Result<Option<String>, StoreError> {
    let mut cmd = Command::new(SECURITY);
    cmd.args(["find-generic-password", "-s", service, "-wa", account]);
    let (status, out) = combined_output(cmd).map_err(|err| io_error(&err))?;
    if !status.success() {
        if contains(&out, NOT_FOUND) {
            return Ok(None);
        }
        return Err(exit_error(status));
    }
    match decode_output(&out) {
        Some(value) => Ok(Some(value)),
        None => Err(StoreError::Other(
            "the saved value does not decode".to_owned(),
        )),
    }
}

pub(super) fn set(service: &str, account: &str, value: &str) -> Result<(), StoreError> {
    // Checked before `security` starts, as in Go; the caller reports any failure here
    // as the save error.
    let Some(line) = add_command(service, account, value) else {
        return Err(StoreError::Other(
            "a line break or NUL cannot be saved".to_owned(),
        ));
    };
    let mut child = Command::new(SECURITY)
        .arg("-i")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|err| io_error(&err))?;
    // The key goes to `security -i` on stdin, never on a command line.
    let written = match child.stdin.take() {
        Some(mut stdin) => stdin.write_all(line.as_bytes()),
        None => Err(io::Error::from(io::ErrorKind::BrokenPipe)),
    };
    // Go checks the exit first, then the write.
    let status = child.wait().map_err(|err| io_error(&err))?;
    if !status.success() {
        return Err(exit_error(status));
    }
    written.map_err(|err| io_error(&err))
}

#[cfg(all(test, feature = "keyring-tests"))]
pub(super) fn delete(service: &str, account: &str) -> Result<(), StoreError> {
    let mut cmd = Command::new(SECURITY);
    cmd.args(["delete-generic-password", "-s", service, "-a", account]);
    let (status, out) = combined_output(cmd).map_err(|err| io_error(&err))?;
    if status.success() || contains(&out, NOT_FOUND) {
        return Ok(());
    }
    Err(exit_error(status))
}

/// Runs `cmd` with stdout and stderr in one pipe, in the order written (Go:
/// `CombinedOutput`), and stdin empty.
fn combined_output(mut cmd: Command) -> io::Result<(ExitStatus, Vec<u8>)> {
    let (mut reader, writer) = io::pipe()?;
    cmd.stdin(Stdio::null())
        .stdout(writer.try_clone()?)
        .stderr(writer);
    let mut child = cmd.spawn()?;
    // Close our copies of the pipe's write end, so the read ends with the program.
    drop(cmd);
    let mut out = Vec::new();
    let read = reader.read_to_end(&mut out);
    let status = child.wait()?;
    read?;
    Ok((status, out))
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}
