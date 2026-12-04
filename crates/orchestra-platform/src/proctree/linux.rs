//! Zombie checks on Linux (Go: `internal/proctree/zombies_linux.go`).

use std::fs;
use std::io;
use std::path::Path;

use rustix::io::Errno;

/// Whether every visible member of process group `pgid` has already died and is only
/// waiting to be reaped. Without this, a container whose first process never reaps
/// orphans would keep a dead group alive forever. Anything that can't be read or
/// understood counts as "still running".
pub(super) fn only_zombies(pgid: i32) -> bool {
    // A /proc mounted with hidepid hides other users' processes, so a live one (such as
    // a setuid child) could be missed. Process 1 belongs to root and is hidden then too.
    if fs::read("/proc/1/stat").is_err() {
        return false;
    }
    let Ok(entries) = fs::read_dir("/proc") else {
        return false;
    };
    let mut found = false;
    for entry in entries {
        let Ok(entry) = entry else {
            return false;
        };
        let name = entry.file_name();
        // Go's strconv.Atoi: an optional sign, then digits.
        if name.to_str().and_then(|n| n.parse::<i64>().ok()).is_none() {
            continue;
        }
        let data = match fs::read(Path::new("/proc").join(&name).join("stat")) {
            Ok(data) => data,
            Err(err) if process_gone(&err) => continue, // it ended during the scan
            Err(_) => return false,
        };
        let Some(stat) = parse_stat(&data) else {
            return false;
        };
        if stat.pgid != pgid {
            continue;
        }
        if !stat.dead {
            return false;
        }
        found = true;
    }
    found
}

/// What `only_zombies` needs from /proc/<pid>/stat.
#[derive(Debug, PartialEq, Eq)]
struct Stat {
    dead: bool,
    pgid: i32,
}

// Fields of /proc/<pid>/stat, counted from the state (proc(5) field 3).
const STAT_STATE: usize = 0;
const STAT_GROUP: usize = 2;
const STAT_THREADS: usize = 17;

/// Reads whether a process is dead, and its process group, from /proc/<pid>/stat. The
/// command name is in parentheses and can contain spaces and parentheses itself, so the
/// fields are read after the last one. A process whose main thread has ended shows as a
/// zombie even while its other threads still run, so it is only dead when no other thread
/// is left.
fn parse_stat(data: &[u8]) -> Option<Stat> {
    let end = data.iter().rposition(|&b| b == b')')?;
    let fields: Vec<&[u8]> = data[end + 1..]
        .split(u8::is_ascii_whitespace)
        .filter(|field| !field.is_empty())
        .collect();
    let field = |i: usize| fields.get(i).and_then(|f| std::str::from_utf8(f).ok());
    let pgid = field(STAT_GROUP)?.parse::<i32>().ok()?;
    let threads = field(STAT_THREADS)?.parse::<i64>().ok()?;
    let state = field(STAT_STATE)?;
    Some(Stat {
        dead: (state == "Z" || state == "X") && threads <= 1,
        pgid,
    })
}

/// Whether reading /proc/<pid>/stat failed because the process ended.
fn process_gone(err: &io::Error) -> bool {
    err.kind() == io::ErrorKind::NotFound || err.raw_os_error() == Some(Errno::SRCH.raw_os_error())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::process::CommandExt;
    use std::process::Command;
    use std::time::Duration;

    use crate::proctree::unix::kill_group;

    /// Go: `TestParseStatHandlesOddCommandNames`. After the group (77) come 14 other
    /// fields, then the thread count.
    #[test]
    fn parse_stat_handles_odd_command_names() {
        let stat = |state: &str, threads: &str| {
            format!(
                "42 (a) Z 1 (b) {state} 1 77{} {threads} 0\n",
                " 0".repeat(14)
            )
        };
        for (state, threads, dead) in [
            ("S", "1", false),
            ("Z", "1", true),
            ("X", "0", true),
            ("Z", "2", false),
            ("D", "1", false),
        ] {
            let parsed = parse_stat(stat(state, threads).as_bytes());
            assert_eq!(parsed, Some(Stat { dead, pgid: 77 }), "{state} {threads}");
        }
        for bad in [
            String::new(),
            "42 no parentheses".to_owned(),
            "42 (x) S".to_owned(),
            "42 (x) S 1 notanumber".to_owned(),
            stat("Z", "many"),
        ] {
            assert_eq!(parse_stat(bad.as_bytes()), None, "accepted {bad:?}");
        }
    }

    /// Go: `TestOnlyZombiesTellsDeadFromRunning`.
    #[test]
    fn only_zombies_tells_dead_from_running() {
        let mut child = Command::new("sleep")
            .arg("60")
            .process_group(0)
            .spawn()
            .unwrap();
        let pid = i32::try_from(child.id()).unwrap();
        assert!(
            !only_zombies(pid),
            "a running process was reported as a zombie"
        );
        // Not reaped yet, so after SIGKILL it stays a zombie.
        kill_group(pid, Duration::from_secs(5)).unwrap();
        assert!(
            only_zombies(pid),
            "the dead process was not recognized as a zombie"
        );
        child.wait().unwrap();
    }
}
