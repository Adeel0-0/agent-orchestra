//! The file-based event bus (`events.jsonl`) and the writer lock (Go: `internal/bus`),
//! sharing the on-disk format with Go and the old `orchestra/bus.py`, so all of them can
//! run on the same `.orchestra` folder at once.
//!
//! - [`EventBus`] appends one JSON line per event to `<dir>/events.jsonl` and mirrors the
//!   newest to `latest_event.json`.
//! - [`LockManager`] is the lease-based single-writer lock in `<dir>/writer.lock`, changed
//!   only while holding the operating system lock on `writer.lock.guard`
//!   ([`orchestra_platform::lock::GuardLock`]).
//!
//! Paths are text cleaned the way Go's `path/filepath` does, as in `core::config`.

use std::fmt;
use std::fs;
use std::io::{self, Read as _, Seek as _, SeekFrom, Write as _};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use orchestra_platform::gopath::{self, Style};

use super::config::{PathError, go_abs, is_not_exist, mkdir_all, write_file};
use super::model::{self, AgentEvent, EventType, Map};
use super::pyjson::{self, MarshalError};

mod lock;

pub use lock::{GuardedError, LockError, LockManager};

/// How many times an operation Windows refused with a sharing error is tried.
const SHARING_RETRIES: usize = 5;

/// How long to wait between those tries.
const SHARING_RETRY_INTERVAL: Duration = Duration::from_millis(50);

/// The event log of one `.orchestra` folder (Go: `EventBus`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EventBus {
    /// The folder, absolute.
    pub dir: String,
    /// `<dir>/events.jsonl`, one event per line.
    pub events_file: String,
    /// `<dir>/latest_event.json`, a copy of the newest line.
    pub latest_event: String,
}

/// Why [`EventBus::emit`] failed.
#[derive(Debug)]
pub enum EmitError {
    /// The event couldn't be written as JSON (NaN, an infinity or nesting deeper than
    /// 10000 in the payload).
    Encode(MarshalError),
    /// `events.jsonl` couldn't be opened or written: `open <file>: …`, `write <file>: …`.
    Io(PathError),
}

impl fmt::Display for EmitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Encode(err) => err.fmt(f),
            Self::Io(err) => err.fmt(f),
        }
    }
}

impl std::error::Error for EmitError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Encode(err) => Some(err),
            Self::Io(err) => Some(err),
        }
    }
}

impl EventBus {
    /// Makes `dir` absolute and creates it if needed (Go: `NewEventBus`).
    ///
    /// # Errors
    ///
    /// [`PathError`] with Go's text if the folder can't be made absolute or created
    /// (`mkdir <folder>: …`, naming the folder Go's `MkdirAll` names).
    pub fn new(dir: &str) -> Result<Self, PathError> {
        let abs = go_abs(dir)?;
        mkdir_all(&abs)?;
        Ok(Self {
            events_file: gopath::join(Style::NATIVE, &abs, "events.jsonl"),
            latest_event: gopath::join(Style::NATIVE, &abs, "latest_event.json"),
            dir: abs,
        })
    }

    /// Appends one event and returns it (Go: `Emit`). An unrecognized type becomes
    /// `CUSTOM_EVENT`; Go's `nil` payload is an empty map here. The line is written with
    /// a single append, so concurrent writers never interleave. Then the line is copied
    /// to `latest_event.json` through a temporary file, as a best effort: the log is the
    /// source of truth, so failures there are ignored.
    ///
    /// # Errors
    ///
    /// [`EmitError`]. Go also returns the event with its error; no Go caller uses it.
    pub fn emit(
        &self,
        event_type: &str,
        source: &str,
        payload: Map,
    ) -> Result<AgentEvent, EmitError> {
        let evt = AgentEvent {
            event_id: model::new_event_id(),
            event_type: EventType::parse(event_type),
            source_agent: source.to_owned(),
            payload,
            timestamp: model::now(),
        };
        let mut line = pyjson::marshal(&event_value(&evt)).map_err(EmitError::Encode)?;
        line.push('\n');

        let mut file = open_append(&self.events_file).map_err(EmitError::Io)?;
        file.write_all(line.as_bytes())
            .map_err(|err| EmitError::Io(PathError::new("write", &self.events_file, err)))?;
        // Rust's `File` can't report an error from closing it (see PORTING.md).
        drop(file);

        let tmp = gopath::join(
            Style::NATIVE,
            &self.dir,
            &format!(".latest_{}.tmp", model::random_hex(3)),
        );
        let renamed = write_file(&tmp, line.as_bytes()).is_ok()
            && retry_sharing(|| fs::rename(&tmp, &self.latest_event)).is_ok();
        if !renamed {
            let _ = go_remove(&tmp);
        }
        Ok(evt)
    }

    /// The size of `events.jsonl`, or 0 if it can't be read (Go: `EndOffset`).
    pub fn end_offset(&self) -> i64 {
        fs::metadata(&self.events_file)
            .map_or(0, |info| i64::try_from(info.len()).unwrap_or(i64::MAX))
    }

    /// The complete events after byte `offset`, and the offset to resume from (Go:
    /// `ReadFrom`). A last line with no newline yet (a writer is mid-write) is left for
    /// the next call. If the file shrank, reading restarts from 0. Both `\n` and `\r\n`
    /// endings are accepted. Lines that aren't events are skipped.
    ///
    /// # Errors
    ///
    /// [`PathError`] with Go's text: `open <file>: …`, `read <file>: …`, or, for a
    /// negative offset, `readat <file>: negative offset`. A file that disappears before
    /// it is opened gives no events and offset 0.
    pub fn read_from(&self, offset: i64) -> Result<(Vec<AgentEvent>, i64), PathError> {
        let size = self.end_offset();
        let offset = if size < offset { 0 } else { offset };
        if size == offset {
            return Ok((Vec::new(), offset));
        }
        let mut file = match fs::File::open(&self.events_file) {
            Ok(file) => file,
            Err(err) if is_not_exist(&err) => return Ok((Vec::new(), 0)),
            Err(err) => return Err(PathError::new("open", &self.events_file, err)),
        };
        let Ok(start) = u64::try_from(offset) else {
            return Err(PathError::new(
                "readat",
                &self.events_file,
                io::Error::other("negative offset"),
            ));
        };
        // `size > offset >= 0` here.
        let want = usize::try_from(size - offset).unwrap_or(usize::MAX);
        let chunk = read_at(&mut file, start, want)
            .map_err(|err| PathError::new("read", &self.events_file, err))?;
        let complete = chunk.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
        let consumed = i64::try_from(complete).unwrap_or(i64::MAX);
        Ok((parse_lines(&chunk[..complete]), offset + consumed))
    }

    /// Up to `limit` of the newest events with `timestamp >= since`; a negative `limit`
    /// means all (Go: `ReadEvents`). A log that can't be read gives none.
    pub fn read_events(&self, since: f64, limit: i64) -> Vec<AgentEvent> {
        let Ok(data) = fs::read(&self.events_file) else {
            return Vec::new();
        };
        let mut events: Vec<AgentEvent> = parse_lines(&data)
            .into_iter()
            .filter(|evt| evt.timestamp >= since)
            .collect();
        if let Ok(limit) = usize::try_from(limit)
            && events.len() > limit
        {
            events.drain(..events.len() - limit);
        }
        events
    }

    /// The newest event, from `latest_event.json` or else the log (Go: `Latest`).
    pub fn latest(&self) -> Option<AgentEvent> {
        if let Ok(data) = fs::read(&self.latest_event)
            && let Ok(evt) = model::parse_event(trim_space(&data))
        {
            return Some(evt);
        }
        self.read_events(0.0, 1).into_iter().next()
    }

    /// Calls `f` for each new event until `stop` is signalled (Go: `Stream`).
    ///
    /// Go takes a `context.Context`; here a [`StopSignal`] plays its part, and the loop
    /// blocks the calling thread (no async runtime is approved). The steps are Go's: start
    /// at the end of the log, or at 0 when `from_start`; then read, hand each event to
    /// `f`, and wait `poll` or until the signal, whichever comes first. A stop ends the
    /// loop with `Ok(())` (Go returns `nil` when the context is done), and a stop given
    /// before the call still lets the first read happen, as in Go. While `f` runs, a stop
    /// is noticed after the current read's events. One difference in timing only: with a
    /// `poll` of zero and a stop already given, Go's `select` picks one of the two ready
    /// cases at random, so it may read a few more times; Rust stops at once.
    ///
    /// # Errors
    ///
    /// The [`PathError`] of the read that failed, as [`EventBus::read_from`] reports it.
    pub fn stream(
        &self,
        stop: &StopSignal,
        poll: Duration,
        from_start: bool,
        mut f: impl FnMut(AgentEvent),
    ) -> Result<(), PathError> {
        let mut offset = if from_start { 0 } else { self.end_offset() };
        loop {
            let (events, next) = self.read_from(offset)?;
            offset = next;
            for evt in events {
                f(evt);
            }
            if stop.wait(poll) {
                return Ok(());
            }
        }
    }
}

/// Tells [`EventBus::stream`] to stop, as cancelling a Go context does. Clones share one
/// signal; once given it stays given.
#[derive(Clone, Debug, Default)]
pub struct StopSignal(Arc<(Mutex<bool>, Condvar)>);

impl StopSignal {
    /// A signal that hasn't been given.
    pub fn new() -> Self {
        Self::default()
    }

    /// Gives the signal and wakes every waiting stream at once.
    pub fn stop(&self) {
        let (stopped, changed) = &*self.0;
        *stopped.lock().unwrap_or_else(PoisonError::into_inner) = true;
        changed.notify_all();
    }

    /// Whether the signal has been given.
    pub fn is_stopped(&self) -> bool {
        *self.0.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Waits up to `timeout` for the signal and reports whether it was given.
    pub(crate) fn wait(&self, timeout: Duration) -> bool {
        let (stopped, changed) = &*self.0;
        let deadline = Instant::now().checked_add(timeout);
        let mut given = stopped.lock().unwrap_or_else(PoisonError::into_inner);
        while !*given {
            let left = match deadline {
                Some(deadline) => deadline.saturating_duration_since(Instant::now()),
                None => Duration::MAX,
            };
            if left.is_zero() {
                return false;
            }
            given = changed
                .wait_timeout(given, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        true
    }
}

/// The event as Go's encoder sees `model.AgentEvent`: its fields in order, the payload
/// a map with sorted keys.
pub(crate) fn event_value(evt: &AgentEvent) -> pyjson::Value {
    let payload = evt
        .payload
        .iter()
        .map(|(key, value)| (key.clone(), pyjson::Value::from(value)))
        .collect();
    pyjson::Value::Object(vec![
        (
            "event_id".into(),
            pyjson::Value::String(evt.event_id.clone()),
        ),
        (
            "event_type".into(),
            pyjson::Value::String(evt.event_type.as_str().to_owned()),
        ),
        (
            "source_agent".into(),
            pyjson::Value::String(evt.source_agent.clone()),
        ),
        // `payload` is a BTreeMap, already sorted by the keys' bytes, as Go sorts.
        ("payload".into(), pyjson::Value::Object(payload)),
        ("timestamp".into(), pyjson::Value::Float(evt.timestamp)),
    ])
}

/// Go's `os.OpenFile(path, O_WRONLY|O_APPEND|O_CREATE, 0o644)`.
fn open_append(path: &str) -> Result<fs::File, PathError> {
    let mut options = fs::OpenOptions::new();
    options.append(true).create(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o644);
    options.open(path).map_err(|err| {
        // Go reports "is a directory" when Windows refuses to open a folder for writing.
        if cfg!(windows)
            && err.kind() == io::ErrorKind::PermissionDenied
            && fs::metadata(path).is_ok_and(|info| info.is_dir())
        {
            return PathError::new("open", path, io::Error::other("is a directory"));
        }
        PathError::new("open", path, err)
    })
}

/// Go's `File.ReadAt` into a buffer of `want` bytes: reads until it is full or the file
/// ends, and returns what was read.
fn read_at(file: &mut fs::File, start: u64, want: usize) -> io::Result<Vec<u8>> {
    file.seek(SeekFrom::Start(start))?;
    let mut chunk = vec![0_u8; want];
    let mut filled = 0;
    while filled < want {
        match file.read(&mut chunk[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
            Err(err) => return Err(err),
        }
    }
    chunk.truncate(filled);
    Ok(chunk)
}

/// Go's `parseLines`: split on `\n`, trim each line (which also drops the `\r` of Windows
/// endings), and keep the lines that are events.
fn parse_lines(data: &[u8]) -> Vec<AgentEvent> {
    data.split(|&b| b == b'\n')
        .map(trim_space)
        .filter(|line| !line.is_empty())
        .filter_map(|line| model::parse_event(line).ok())
        .collect()
}

/// Go's `bytes.TrimSpace`: drops leading and trailing Unicode white space (Go's
/// `unicode.IsSpace`, the same set as Rust's `char::is_whitespace`). Trimming stops at a
/// byte that isn't valid UTF-8.
fn trim_space(mut s: &[u8]) -> &[u8] {
    while let Some((c, len)) = first_char(s)
        && c.is_whitespace()
    {
        s = &s[len..];
    }
    while let Some((c, len)) = last_char(s)
        && c.is_whitespace()
    {
        s = &s[..s.len() - len];
    }
    s
}

/// The first character of `s` and its length, or `None` if `s` is empty or starts with
/// a byte that isn't valid UTF-8 (Go's `utf8.DecodeRune` gives `RuneError` then).
fn first_char(s: &[u8]) -> Option<(char, usize)> {
    let len = match *s.first()? {
        0x00..=0x7f => 1,
        0xc2..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf4 => 4,
        _ => return None,
    };
    let c = std::str::from_utf8(s.get(..len)?).ok()?.chars().next()?;
    Some((c, len))
}

/// The last character of `s` and its length, as Go's `utf8.DecodeLastRune` finds it.
fn last_char(s: &[u8]) -> Option<(char, usize)> {
    let lowest = s.len().saturating_sub(4);
    let start = (lowest..s.len()).rev().find(|&i| s[i] & 0xc0 != 0x80)?;
    match first_char(&s[start..]) {
        Some((c, len)) if start + len == s.len() => Some((c, len)),
        _ => None,
    }
}

/// Go's `retrySharing`: tries `op` again while Windows briefly refuses it because another
/// process has the file open. Other errors, and every error elsewhere, return at once.
/// Like Go, it also waits after the last refused try.
pub(crate) fn retry_sharing(mut op: impl FnMut() -> io::Result<()>) -> io::Result<()> {
    let mut result = Ok(());
    for _ in 0..SHARING_RETRIES {
        result = op();
        match &result {
            Err(err) if is_sharing_violation(err) => std::thread::sleep(SHARING_RETRY_INTERVAL),
            _ => return result,
        }
    }
    result
}

/// Go's `isSharingViolation`: `ERROR_SHARING_VIOLATION`, `ERROR_ACCESS_DENIED` or
/// `ERROR_LOCK_VIOLATION` on Windows; never elsewhere.
fn is_sharing_violation(err: &io::Error) -> bool {
    cfg!(windows) && matches!(err.raw_os_error(), Some(32 | 5 | 33))
}

/// Go's `os.Remove`: a file, or else an empty folder. On Windows a read-only file is
/// made writable and deleted, as Go does.
pub(crate) fn go_remove(path: &str) -> io::Result<()> {
    let err = match fs::remove_file(path) {
        Ok(()) => return Ok(()),
        Err(err) => err,
    };
    let dir_err = match fs::remove_dir(path) {
        Ok(()) => return Ok(()),
        Err(dir_err) => dir_err,
    };
    if cfg!(windows) {
        // Go's `GetFileAttributes`, which reads a link's own attributes, never its
        // target's: so `symlink_metadata`, and the directory bit as Windows stores it
        // (a link to a folder has it too).
        if let Ok(info) = fs::symlink_metadata(path)
            && !has_directory_attribute(&info)
            && info.permissions().readonly()
        {
            let mut writable = info.permissions();
            #[allow(clippy::permissions_set_readonly_false)]
            writable.set_readonly(false);
            if fs::set_permissions(path, writable).is_ok() {
                return fs::remove_file(path);
            }
        }
        return Err(err);
    }
    // Go keeps the unlink error only when rmdir says "not a directory".
    if dir_err.raw_os_error() == Some(20) {
        Err(err)
    } else {
        Err(dir_err)
    }
}

/// Whether Windows marks the entry itself as a folder (`FILE_ATTRIBUTE_DIRECTORY`).
#[cfg(windows)]
fn has_directory_attribute(info: &fs::Metadata) -> bool {
    /// `FILE_ATTRIBUTE_DIRECTORY`.
    const DIRECTORY: u32 = 0x10;
    std::os::windows::fs::MetadataExt::file_attributes(info) & DIRECTORY != 0
}

/// Only used on Windows.
#[cfg(not(windows))]
fn has_directory_attribute(info: &fs::Metadata) -> bool {
    info.is_dir()
}

#[cfg(test)]
#[path = "bus_tests.rs"]
mod tests;
