//! Makes git refuse to push anywhere but to the addresses that were checked (Go:
//! `internal/gitsync/pushguard.go`).

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write as _};
use std::process::{Command, Stdio};
use std::time::Duration;

use orchestra_platform::gopath::{self, Style};

use super::route::Route;
use super::snapshot::Scratch;
use crate::core::config::PathError;
use crate::runner::exit_text;

/// Makes git refuse to push anywhere but to the addresses that were checked (Go:
/// `PushGuard`).
///
/// Git reads the settings again for every command, so an address that was just checked could
/// be another one by the time git pushes. Git runs the pre-push hook with the address it is
/// about to push to, so a hook of ours can compare it. The remote keeps its name, which the
/// project's own hooks and Git LFS depend on; they run as usual after the check.
///
/// It guards against accidents: a program that looks for the hook in `.git` could change it.
/// Dropping it removes its files (Go: `Close`).
pub struct PushGuard {
    /// For the environment of the push. The addresses in it can hold passwords.
    env: BTreeMap<String, String>,
    dir: Scratch,
    /// The program that was checked for the other end.
    receive_pack: String,
}

/// The pre-push hook. git gives it the remote's name and the address (Go: `guardScript`).
const GUARD_SCRIPT: &str = r#"#!/bin/sh
case "$ORCHESTRA_PUSH_TO" in
*"
$2
"*) ;;
*)
  echo "the push address changed after it was checked; nothing was pushed" >&2
  exit 1
  ;;
esac
"#;

/// Runs the project's hook of the same name, if there is one, as git would: the guard must
/// not follow the git commands of that hook, which may push elsewhere itself (Go:
/// `passScript`).
const PASS_SCRIPT: &str = r#"hook="$ORCHESTRA_HOOKS/${0##*/}"
if [ -n "$ORCHESTRA_HOOKS" ] && [ -x "$hook" ]; then
  if [ -n "$ORCHESTRA_GIT_PARAMETERS" ]; then
    export GIT_CONFIG_PARAMETERS="$ORCHESTRA_GIT_PARAMETERS"
  else
    unset GIT_CONFIG_PARAMETERS
  fi
  unset ORCHESTRA_PUSH_TO ORCHESTRA_HOOKS ORCHESTRA_GIT_PARAMETERS
  exec "$hook" "$@"
fi
exit 0
"#;

/// How often the probe is started again while the new file is busy, and how long it waits.
const PROBE_TRIES: usize = 20;
const PROBE_WAIT: Duration = Duration::from_millis(10);

impl PushGuard {
    /// Makes a guard for a push along `route` (Go: `NewPushGuard`). Its files go into a new
    /// folder in `git_dir`, where hooks can run. `hooks` is the folder of the project's own
    /// hooks, "" to run none.
    ///
    /// # Errors
    ///
    /// Why there can be no guard, safe to show. Nothing may be pushed then.
    pub fn new(git_dir: &str, hooks: &str, route: &Route) -> Result<Self, String> {
        let checked = &route.checked;
        if checked.push_to.is_empty() {
            return Err("no push address was checked".to_owned());
        }
        if git_dir.is_empty() {
            return Err("could not find the repository's .git folder".to_owned());
        }
        let dir = Scratch::new_in(git_dir, "orchestra-push-").map_err(|err| err.to_string())?;
        // Where git passes on -c settings, such as our core.hooksPath.
        let parameters = std::env::var_os("GIT_CONFIG_PARAMETERS").unwrap_or_default();
        let guard = Self {
            env: BTreeMap::from([
                (
                    "ORCHESTRA_PUSH_TO".to_owned(),
                    format!("\n{}\n", checked.push_to.join("\n")),
                ),
                ("ORCHESTRA_HOOKS".to_owned(), hooks.to_owned()),
                (
                    "ORCHESTRA_GIT_PARAMETERS".to_owned(),
                    parameters.to_string_lossy().into_owned(),
                ),
            ]),
            dir,
            receive_pack: if checked.receive_pack.is_empty() {
                "git-receive-pack".to_owned()
            } else {
                checked.receive_pack.clone()
            },
        };
        guard.write("pre-push", &format!("{GUARD_SCRIPT}{PASS_SCRIPT}"))?;
        // The only other hook a push runs, when it notes what the remote has now.
        let noted = gopath::join(Style::NATIVE, hooks, "reference-transaction");
        if !hooks.is_empty() && fs::metadata(noted).is_ok() {
            guard.write(
                "reference-transaction",
                &format!("#!/bin/sh\n{PASS_SCRIPT}"),
            )?;
        }
        guard.probe()?;
        Ok(guard)
    }

    /// For the environment of the push.
    #[must_use]
    pub fn env(&self) -> &BTreeMap<String, String> {
        &self.env
    }

    /// The settings for the push, before its command name (Go: `Config`).
    #[must_use]
    pub fn config(&self) -> [String; 2] {
        [
            "-c".to_owned(),
            format!("core.hooksPath={}", self.dir.path()),
        ]
    }

    /// The push command up to its own options (Go: `Push`). The address says nothing about
    /// the program that git runs there, so the checked one is named here, where it wins over
    /// `remote.<name>.receivepack`.
    #[must_use]
    pub fn push(&self) -> [String; 2] {
        [
            "push".to_owned(),
            format!("--receive-pack={}", self.receive_pack),
        ]
    }

    /// Writes a new hook that only this user can read and run.
    fn write(&self, name: &str, script: &str) -> Result<(), String> {
        let path = self.dir.file(name);
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o700);
        let failed = |op, err| PathError::new(op, &path, err).to_string();
        let mut file = options.open(&path).map_err(|err| failed("open", err))?;
        file.write_all(script.as_bytes())
            .map_err(|err| failed("write", err))
    }

    /// Makes sure that the hook runs and refuses (Go: `probe`): git silently leaves out a hook
    /// it may not run, for example on a disk mounted without permission to. (Git for Windows
    /// runs every hook with its own shell.)
    fn probe(&self) -> Result<(), String> {
        if cfg!(windows) {
            return Ok(());
        }
        let path = self.dir.file("pre-push");
        let run = || {
            Command::new(&path)
                .args(["probe", "not an address"])
                .envs(&self.env)
                .env("ORCHESTRA_HOOKS", "")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
        };
        let mut ran = run();
        for _ in 1..PROBE_TRIES {
            // Another program that is just being started can hold the new file open.
            if !matches!(&ran, Err(err) if err.kind() == io::ErrorKind::ExecutableFileBusy) {
                break;
            }
            std::thread::sleep(PROBE_WAIT);
            ran = run();
        }
        let reason = match ran {
            Ok(status) if status.code() == Some(1) => return Ok(()),
            Ok(status) if status.success() => "it accepted another address".to_owned(),
            Ok(status) => exit_text(status),
            Err(err) => PathError::new("fork/exec", &path, err).to_string(),
        };
        Err(format!(
            "the check of the push address cannot run: {reason}"
        ))
    }
}
