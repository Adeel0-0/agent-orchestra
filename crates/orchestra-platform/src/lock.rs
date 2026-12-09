//! The three operating system file locks that Orchestra shares with the Go version.
//!
//! - The **guard lock** on `writer.lock.guard` is held while the project's writer lock
//!   is read and changed (Go: `internal/bus`, `LockManager.withGuard`).
//! - The **server lock** on `server.lock` stops two app servers from using the same data
//!   folder (Go: `internal/app`, `Store.takeServerLock`).
//! - The **daemon lock** on `daemon.lock` stops two daemons from running on the same
//!   workspace (Go: `internal/daemon`, `lockDaemon` with `bus.TryLockFile`).
//!
//! All three use the standard library's file locks: `LockFileEx` on Windows and `flock`
//! elsewhere, the same calls as Go. On Windows the standard library locks the whole file
//! while Go locks only its first byte. The two ranges overlap, so each language still
//! waits for the other; the comparison suite (`tests/parity/locks_test.go`) proves it in
//! both directions. `docs/rust/PORTING.md` lists this and every other difference.

use std::error::Error;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
#[cfg(windows)]
use std::time::{Duration, Instant};

use crate::text::os_message;

/// The guard lock's file in the project's `.orchestra` folder.
pub const GUARD_FILE: &str = "writer.lock.guard";

/// The server lock's file in the app's data folder.
pub const SERVER_LOCK_FILE: &str = "server.lock";

/// The daemon lock's file in the project's `.orchestra` folder.
pub const DAEMON_LOCK_FILE: &str = "daemon.lock";

/// How long Go waits between tries for the guard lock on Windows.
#[cfg(windows)]
const GUARD_RETRY: Duration = Duration::from_millis(10);

/// How long Go tries for the guard lock on Windows before giving up. Elsewhere it waits
/// as long as it takes, as `flock` does.
#[cfg(windows)]
const GUARD_TIMEOUT: Duration = Duration::from_secs(10);

/// An exclusive hold on `writer.lock.guard`, released by [`GuardLock::release`]. If the
/// value is dropped instead, closing the file releases the lock, but without reporting an
/// error.
#[derive(Debug)]
pub struct GuardLock {
    file: File,
    path: PathBuf,
}

impl GuardLock {
    /// Waits for the guard lock in `orchestra_dir`, creating the folder and the file if
    /// needed, as Go's `NewLockManager` and `withGuard` do. Like Go, it names the file by
    /// its absolute path in errors.
    ///
    /// # Errors
    ///
    /// [`GuardLockError::Mkdir`] or [`GuardLockError::Open`] if the folder or file can't
    /// be created or opened, [`GuardLockError::Lock`] if locking fails, and, on Windows
    /// only, [`GuardLockError::TimedOut`] after 10 seconds of waiting.
    pub fn acquire(orchestra_dir: &Path) -> Result<Self, GuardLockError> {
        Self::wait_for(open_guard(orchestra_dir, true)?)
    }

    /// [`GuardLock::acquire`] without creating the folder, as Go's `withGuard` opens the
    /// guard file of a `LockManager` whose folder `NewLockManager` already made. If the
    /// folder is gone, opening the file fails.
    ///
    /// # Errors
    ///
    /// As for [`GuardLock::acquire`], except that the folder is never created, so a
    /// missing folder is [`GuardLockError::Open`].
    pub fn acquire_existing(orchestra_dir: &Path) -> Result<Self, GuardLockError> {
        Self::wait_for(open_guard(orchestra_dir, false)?)
    }

    /// Waits for the lock on an open guard file.
    fn wait_for((file, path): (File, PathBuf)) -> Result<Self, GuardLockError> {
        #[cfg(windows)]
        {
            Self::wait_within(file, path, GUARD_TIMEOUT)
        }
        #[cfg(not(windows))]
        {
            match lock_blocking(&file) {
                Ok(()) => Ok(Self { file, path }),
                Err(source) => Err(GuardLockError::Lock { path, source }),
            }
        }
    }

    /// [`GuardLock::acquire`] with a time limit, which tests can make short.
    #[cfg(all(windows, test))]
    fn acquire_within(orchestra_dir: &Path, timeout: Duration) -> Result<Self, GuardLockError> {
        let (file, path) = open_guard(orchestra_dir, true)?;
        Self::wait_within(file, path, timeout)
    }

    /// Waits for the lock on an open guard file for at most `timeout`.
    #[cfg(windows)]
    fn wait_within(file: File, path: PathBuf, timeout: Duration) -> Result<Self, GuardLockError> {
        let deadline = Instant::now() + timeout;
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(Self { file, path }),
                // Go also retries ERROR_IO_PENDING; Windows documents it only for
                // asynchronous handles, and these are synchronous. Not measured (see
                // PORTING.md).
                Err(fs::TryLockError::WouldBlock) => {}
                Err(fs::TryLockError::Error(source)) => {
                    return Err(GuardLockError::Lock { path, source });
                }
            }
            if Instant::now() > deadline {
                return Err(GuardLockError::TimedOut { path });
            }
            std::thread::sleep(GUARD_RETRY);
        }
    }

    /// Releases the lock and reports whether that worked, as Go's `withGuard` does.
    ///
    /// # Errors
    ///
    /// [`GuardLockError::Unlock`] if unlocking fails. The file is closed either way,
    /// which releases the lock too.
    pub fn release(self) -> Result<(), GuardLockError> {
        self.file.unlock().map_err(|source| GuardLockError::Unlock {
            path: self.path,
            source,
        })
    }
}

/// Opens `writer.lock.guard`: Go's `filepath.Abs`, `MkdirAll(dir, 0o755)` and
/// `OpenFile(O_RDWR|O_CREATE, 0o644)`. `MkdirAll` is skipped unless `make_dir`.
fn open_guard(orchestra_dir: &Path, make_dir: bool) -> Result<(File, PathBuf), GuardLockError> {
    let dir = std::path::absolute(orchestra_dir).map_err(|source| GuardLockError::Mkdir {
        path: orchestra_dir.to_path_buf(),
        source,
    })?;
    if make_dir {
        create_dir(&dir, 0o755).map_err(|source| GuardLockError::Mkdir {
            path: dir.clone(),
            source,
        })?;
    }
    let path = dir.join(GUARD_FILE);
    match open_read_write(&path, 0o644) {
        Ok(file) => Ok((file, path)),
        Err(source) => Err(GuardLockError::Open { path, source }),
    }
}

/// Waits for an exclusive lock, trying again when a signal interrupts the wait, as Go
/// does on Linux and macOS.
#[cfg(not(windows))]
fn lock_blocking(file: &File) -> io::Result<()> {
    loop {
        match file.lock() {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            other => return other,
        }
    }
}

/// Why taking or releasing the guard lock failed.
#[derive(Debug)]
#[non_exhaustive]
pub enum GuardLockError {
    /// The `.orchestra` folder couldn't be created.
    Mkdir {
        /// The folder.
        path: PathBuf,
        /// The operating system's error.
        source: io::Error,
    },
    /// The guard file couldn't be created or opened.
    Open {
        /// The guard file.
        path: PathBuf,
        /// The operating system's error.
        source: io::Error,
    },
    /// The operating system refused the lock for a reason other than another holder.
    Lock {
        /// The guard file.
        path: PathBuf,
        /// The operating system's error.
        source: io::Error,
    },
    /// Another holder kept the lock for the whole wait (Windows only).
    TimedOut {
        /// The guard file.
        path: PathBuf,
    },
    /// The lock couldn't be released.
    Unlock {
        /// The guard file.
        path: PathBuf,
        /// The operating system's error.
        source: io::Error,
    },
}

impl fmt::Display for GuardLockError {
    // Go's wording: "mkdir <dir>: …", "open <file>: …", "locking <file>: …",
    // "timed out waiting for <file>" and "unlocking <file>: …".
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Mkdir { path, source } => {
                write!(f, "mkdir {}: {}", path.display(), os_message(source))
            }
            Self::Open { path, source } => {
                write!(f, "open {}: {}", path.display(), os_message(source))
            }
            Self::Lock { path, source } => {
                write!(f, "locking {}: {}", path.display(), os_message(source))
            }
            Self::TimedOut { path } => write!(f, "timed out waiting for {}", path.display()),
            Self::Unlock { path, source } => {
                write!(f, "unlocking {}: {}", path.display(), os_message(source))
            }
        }
    }
}

impl Error for GuardLockError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Mkdir { source, .. }
            | Self::Open { source, .. }
            | Self::Lock { source, .. }
            | Self::Unlock { source, .. } => Some(source),
            Self::TimedOut { .. } => None,
        }
    }
}

/// An exclusive hold on a data folder's `server.lock`, kept until the value is dropped
/// (when the app server closes or the process ends).
#[derive(Debug)]
pub struct ServerLock {
    _file: File,
}

impl ServerLock {
    /// Takes the server lock in `data_dir`, which must already exist, following Go's
    /// steps exactly: open or create `server.lock` (mode 0o600), read its first byte,
    /// write `"0"` if the file is empty, then lock it without waiting.
    ///
    /// On Windows another holder's lock also makes the read fail. Like Go, any failure
    /// after the file is open is reported as another server owning the folder, even a
    /// failure with some other cause.
    ///
    /// # Errors
    ///
    /// [`ServerLockError::Open`] if the file can't be opened or created, and
    /// [`ServerLockError::Owned`] if another server holds the lock.
    pub fn take(data_dir: &Path) -> Result<Self, ServerLockError> {
        let path = data_dir.join(SERVER_LOCK_FILE);
        let mut file = match open_read_write(&path, 0o600) {
            Ok(file) => file,
            Err(source) => return Err(ServerLockError::Open { path, source }),
        };
        let mut first = [0_u8; 1];
        let read = loop {
            match file.read(&mut first) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                other => break other,
            }
        };
        match read {
            Ok(0) => {
                let written = file
                    .seek(SeekFrom::Start(0))
                    .and_then(|_| file.write_all(b"0"));
                if written.is_err() {
                    return Err(ServerLockError::Owned);
                }
            }
            Ok(_) => {}
            Err(_) => return Err(ServerLockError::Owned),
        }
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(Self { _file: file }),
                // Go's lockServerFile tries again when a signal interrupts it.
                Err(fs::TryLockError::Error(e)) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => return Err(ServerLockError::Owned),
            }
        }
    }
}

/// Why [`ServerLock::take`] failed.
#[derive(Debug)]
#[non_exhaustive]
pub enum ServerLockError {
    /// `server.lock` couldn't be opened or created.
    Open {
        /// The lock file.
        path: PathBuf,
        /// The operating system's error.
        source: io::Error,
    },
    /// Another server holds the lock on this data folder.
    Owned,
}

impl fmt::Display for ServerLockError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Open { path, source } => {
                write!(f, "open {}: {}", path.display(), os_message(source))
            }
            // Go's ErrServerOwned, word for word: the app shows it to the user.
            Self::Owned => f.write_str("Another Orchestra server owns this data directory."),
        }
    }
}

impl Error for ServerLockError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Open { source, .. } => Some(source),
            Self::Owned => None,
        }
    }
}

/// An exclusive hold on a workspace's `.orchestra/daemon.lock`, kept until the value is
/// dropped (when the daemon stops or its process ends). Only one daemon runs per
/// workspace (Go: `internal/daemon`, `lockDaemon`, with `bus.TryLockFile`).
#[derive(Debug)]
pub struct DaemonLock {
    _file: File,
}

impl DaemonLock {
    /// Takes the daemon lock in `orchestra_dir`, which must already exist, without
    /// waiting: Go's `OpenFile(<dir>/daemon.lock, O_RDWR|O_CREATE, 0o644)`, then a
    /// non-blocking exclusive lock. The file is never deleted.
    ///
    /// # Errors
    ///
    /// [`DaemonLockError::Held`] if another holder has the lock,
    /// [`DaemonLockError::Open`] if the file can't be opened or created, and
    /// [`DaemonLockError::Lock`] if the operating system refuses the lock for another
    /// reason.
    pub fn take(orchestra_dir: &Path) -> Result<Self, DaemonLockError> {
        // Mirrors Go's `lockDaemon` (internal/daemon/daemon.go) and the `daemon` mode of
        // tests/parity/lockholder/main.go: change all three together.
        let path = orchestra_dir.join(DAEMON_LOCK_FILE);
        let file = match open_read_write(&path, 0o644) {
            Ok(file) => file,
            Err(source) => return Err(DaemonLockError::Open { path, source }),
        };
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(Self { _file: file }),
                // `ERROR_LOCK_VIOLATION` on Windows, `EWOULDBLOCK` elsewhere. Go also
                // counts `ERROR_IO_PENDING` as held; Windows documents it only for
                // asynchronous handles, and these are synchronous. Not measured (see
                // PORTING.md).
                Err(fs::TryLockError::WouldBlock) => return Err(DaemonLockError::Held),
                // Go's TryLockFile tries again when a signal interrupts `flock`.
                Err(fs::TryLockError::Error(e)) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(fs::TryLockError::Error(source)) => {
                    return Err(DaemonLockError::Lock { path, source });
                }
            }
        }
    }
}

/// Why [`DaemonLock::take`] failed.
#[derive(Debug)]
#[non_exhaustive]
pub enum DaemonLockError {
    /// `daemon.lock` couldn't be opened or created.
    Open {
        /// The lock file.
        path: PathBuf,
        /// The operating system's error.
        source: io::Error,
    },
    /// Another daemon holds the lock on this workspace.
    Held,
    /// The operating system refused the lock for a reason other than another holder.
    Lock {
        /// The lock file.
        path: PathBuf,
        /// The operating system's error.
        source: io::Error,
    },
}

impl fmt::Display for DaemonLockError {
    // Go's wording: "open <file>: …", `bus.ErrFileLocked` and "locking <file>: …". The
    // daemon turns `Held` into its own `ErrDaemonRunning` text.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Open { path, source } => {
                write!(f, "open {}: {}", path.display(), os_message(source))
            }
            Self::Held => f.write_str("file is locked by another process"),
            Self::Lock { path, source } => {
                write!(f, "locking {}: {}", path.display(), os_message(source))
            }
        }
    }
}

impl Error for DaemonLockError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Open { source, .. } | Self::Lock { source, .. } => Some(source),
            Self::Held => None,
        }
    }
}

/// Creates `dir` and its parents. On Linux and macOS a new folder gets `mode`.
fn create_dir(dir: &Path, mode: u32) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, mode);
    #[cfg(not(unix))]
    let _ = mode;
    builder.create(dir)
}

/// Opens `path` for reading and writing, creating it if needed. On Linux and macOS a new
/// file gets `mode`. On Windows the file is shared for reading and writing but not for
/// deleting, as Go's `os.OpenFile` shares it, so nobody can delete or rename a held
/// lock file and lock a new one in its place (the standard library would also allow
/// deleting).
fn open_read_write(path: &Path, mode: u32) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, mode);
    #[cfg(not(unix))]
    let _ = mode;
    #[cfg(windows)]
    {
        use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};
        std::os::windows::fs::OpenOptionsExt::share_mode(
            &mut options,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
        );
    }
    options.open(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    /// A temporary folder that is removed when the test ends.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("orchestra-lock-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// Go: `internal/bus` `TestLockHasOneOwnerWhenProcessesRace` and the comparison
    /// suite's guard test. A second holder waits until the first releases.
    #[test]
    fn a_second_guard_holder_waits_for_the_first() {
        let temp = TempDir::new("guard");
        let dir = temp.0.join(".orchestra");
        let first = GuardLock::acquire(&dir).unwrap();
        let (sent, got) = mpsc::channel();
        let waiting = dir.clone();
        let second = std::thread::spawn(move || {
            let lock = GuardLock::acquire(&waiting);
            sent.send(()).unwrap();
            lock
        });
        assert!(
            got.recv_timeout(Duration::from_millis(500)).is_err(),
            "the second holder got the lock while it was held"
        );
        first.release().unwrap();
        got.recv_timeout(Duration::from_secs(10))
            .expect("the second holder never got the lock");
        second.join().unwrap().unwrap().release().unwrap();
        assert!(dir.join(GUARD_FILE).is_file());
    }

    /// Go's `withGuard` opens the guard file without creating its folder.
    #[test]
    fn acquire_existing_never_creates_the_folder() {
        let temp = TempDir::new("guard-existing");
        let dir = temp.0.join(".orchestra");
        let err = GuardLock::acquire_existing(&dir).unwrap_err();
        assert!(matches!(err, GuardLockError::Open { .. }), "{err:?}");
        let file = std::path::absolute(dir.join(GUARD_FILE)).unwrap();
        assert!(
            err.to_string()
                .starts_with(&format!("open {}: ", file.display())),
            "{err}"
        );
        assert!(!dir.exists());
        fs::create_dir(&dir).unwrap();
        GuardLock::acquire_existing(&dir)
            .unwrap()
            .release()
            .unwrap();
    }

    #[test]
    fn dropping_a_guard_lock_releases_it() {
        let temp = TempDir::new("guard-drop");
        drop(GuardLock::acquire(&temp.0).unwrap());
        GuardLock::acquire(&temp.0).unwrap().release().unwrap();
    }

    /// Go: `internal/bus/guard_windows.go` gives up after 10 seconds.
    #[cfg(windows)]
    #[test]
    fn waiting_for_the_guard_lock_times_out_on_windows() {
        let temp = TempDir::new("guard-timeout");
        let held = GuardLock::acquire(&temp.0).unwrap();
        let err = GuardLock::acquire_within(&temp.0, Duration::from_millis(50)).unwrap_err();
        assert!(matches!(err, GuardLockError::TimedOut { .. }), "{err:?}");
        let file = std::path::absolute(temp.0.join(GUARD_FILE)).unwrap();
        assert_eq!(
            err.to_string(),
            format!("timed out waiting for {}", file.display())
        );
        held.release().unwrap();
    }

    /// Go's errors: `mkdir <absolute folder>: <message>` and `open <file>: <message>`,
    /// with no " (os error N)".
    #[test]
    fn errors_use_go_s_wording_and_absolute_paths() {
        let temp = TempDir::new("guard-errors");
        let in_the_way = temp.0.join("not-a-folder");
        fs::write(&in_the_way, "x").unwrap();
        let err = GuardLock::acquire(&in_the_way.join(".orchestra")).unwrap_err();
        assert!(matches!(err, GuardLockError::Mkdir { .. }), "{err:?}");
        let text = err.to_string();
        let dir = std::path::absolute(in_the_way.join(".orchestra")).unwrap();
        assert!(
            text.starts_with(&format!("mkdir {}: ", dir.display())),
            "{text}"
        );
        assert!(!text.contains("(os error"), "{text}");
        assert!(err.source().is_some());

        let missing = temp.0.join("missing");
        let err = ServerLock::take(&missing).unwrap_err();
        assert!(matches!(err, ServerLockError::Open { .. }), "{err:?}");
        let text = err.to_string();
        assert!(
            text.starts_with(&format!(
                "open {}: ",
                missing.join(SERVER_LOCK_FILE).display()
            )),
            "{text}"
        );
        assert!(!text.contains("(os error"), "{text}");
    }

    /// Go: `internal/app` `TestStoreSecondServerOnSameDataDirIsRefused`.
    #[test]
    fn a_second_server_is_refused_until_the_first_closes() {
        let temp = TempDir::new("server");
        let first = ServerLock::take(&temp.0).unwrap();
        let err = ServerLock::take(&temp.0).unwrap_err();
        assert!(matches!(err, ServerLockError::Owned), "{err:?}");
        assert_eq!(
            err.to_string(),
            "Another Orchestra server owns this data directory."
        );
        drop(first);
        drop(ServerLock::take(&temp.0).unwrap());
    }

    #[test]
    fn server_lock_file_contents_match_go() {
        for (start, want) in [
            (None, "0"),
            (Some(""), "0"),
            (Some("x"), "x"),
            (Some("0"), "0"),
            (Some("12"), "12"),
        ] {
            let temp = TempDir::new("server-contents");
            if let Some(text) = start {
                fs::write(temp.0.join(SERVER_LOCK_FILE), text).unwrap();
            }
            drop(ServerLock::take(&temp.0).unwrap());
            assert_eq!(
                fs::read_to_string(temp.0.join(SERVER_LOCK_FILE)).unwrap(),
                want,
                "starting with {start:?}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn new_lock_files_and_folders_get_go_s_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let temp = TempDir::new("modes");
        let guard_dir = temp.0.join(".orchestra");
        GuardLock::acquire(&guard_dir).unwrap().release().unwrap();
        drop(ServerLock::take(&temp.0).unwrap());
        drop(DaemonLock::take(&guard_dir).unwrap());
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        // The process umask can only remove bits, never add them.
        assert_eq!(mode(&guard_dir) & !0o755, 0);
        assert_eq!(mode(&guard_dir.join(GUARD_FILE)) & !0o644, 0);
        assert_eq!(mode(&temp.0.join(SERVER_LOCK_FILE)) & !0o600, 0);
        assert_eq!(mode(&guard_dir.join(DAEMON_LOCK_FILE)) & !0o644, 0);
    }

    /// Go: `internal/bus` `TestTryLockFileRefusesASecondHolderUntilTheFirstCloses`, with
    /// the file Go's `lockDaemon` opens. Two holders in one process still exclude each
    /// other, as two open files do in Go.
    #[test]
    fn daemon_lock_refuses_a_second_holder_until_the_first_closes() {
        let temp = TempDir::new("daemon");
        let first = DaemonLock::take(&temp.0).unwrap();
        let err = DaemonLock::take(&temp.0).unwrap_err();
        assert!(matches!(err, DaemonLockError::Held), "{err:?}");
        assert_eq!(err.to_string(), "file is locked by another process");
        drop(first); // closing the holder frees the lock
        drop(DaemonLock::take(&temp.0).unwrap());
        // The file stays, as in Go.
        assert!(temp.0.join(DAEMON_LOCK_FILE).is_file());
    }

    /// Go's `os.OpenFile` on Windows shares a file for reading and writing only, so
    /// while Go holds a lock file nobody can delete it (measured with Go 1.27.2:
    /// `os.Remove` of a held `daemon.lock` fails with "being used by another
    /// process"). Deleting it would let a second holder create a new file and lock
    /// that one. All three locks open their file the same way, in both languages.
    #[cfg(windows)]
    #[test]
    fn held_lock_files_cannot_be_deleted_on_windows() {
        let temp = TempDir::new("no-delete");
        let dir = temp.0.join(".orchestra");
        fs::create_dir_all(&dir).unwrap();
        let daemon = DaemonLock::take(&dir).unwrap();
        let guard = GuardLock::acquire(&dir).unwrap();
        let server = ServerLock::take(&temp.0).unwrap();
        for file in [
            dir.join(DAEMON_LOCK_FILE),
            dir.join(GUARD_FILE),
            temp.0.join(SERVER_LOCK_FILE),
        ] {
            let err = fs::remove_file(&file).expect_err("a held lock file was deleted");
            // ERROR_SHARING_VIOLATION, as Go gets.
            assert_eq!(err.raw_os_error(), Some(32), "{}: {err}", file.display());
        }
        drop(daemon);
        guard.release().unwrap();
        drop(server);
        fs::remove_file(dir.join(DAEMON_LOCK_FILE)).unwrap();
    }

    /// Go's `lockDaemon` opens the file without creating its folder; the error names it.
    #[test]
    fn daemon_lock_needs_its_folder() {
        let temp = TempDir::new("daemon-missing");
        let dir = temp.0.join(".orchestra");
        let err = DaemonLock::take(&dir).unwrap_err();
        assert!(matches!(err, DaemonLockError::Open { .. }), "{err:?}");
        let file = dir.join(DAEMON_LOCK_FILE);
        assert!(
            err.to_string()
                .starts_with(&format!("open {}: ", file.display())),
            "{err}"
        );
        assert!(!dir.exists());
    }
}
