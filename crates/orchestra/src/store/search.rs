//! Session search, copied from Go's `Store.SearchSessions` (`internal/app/search.go`).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use rusqlite::types::ValueRef;

use super::{Session, Store, StoreError};
use crate::gojson;

/// Go's `maxSearchHits`.
const MAX_HITS: usize = 50;
/// Go's `snippetContext`: bytes of text kept on each side of a match.
const SNIPPET_CONTEXT: usize = 60;
/// Go's `minSearchQuery` and `maxSearchQuery`, in bytes.
const MIN_QUERY: usize = 2;
const MAX_QUERY: usize = 200;
/// Go's query for a session's prompts and replies, byte for byte.
const CONVERSATION_SQL: &str = r#"SELECT payload FROM events WHERE session_id=?
			AND (payload LIKE '{"type": "message.user"%' OR payload LIKE '{"type": "text.delta"%'
			  OR payload LIKE '{"type":"message.user"%' OR payload LIKE '{"type":"text.delta"%')
			ORDER BY seq LIMIT ?"#;
/// Go's `searchBudget`: the events one search reads across all sessions.
const BUDGET: usize = 200_000;
/// Go's `searchTimeout`.
pub(crate) const SEARCH_TIMEOUT: Duration = Duration::from_secs(3);
/// Go's `context.DeadlineExceeded` text.
const DEADLINE_EXCEEDED: &str = "context deadline exceeded";
/// Go's message for a query that is too short, too long or not UTF-8.
pub(crate) const QUERY_LENGTH: &str = "Search text must be 2 to 200 characters";

/// One session that matches (Go's `SearchHit`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchHit {
    /// The session id.
    pub session_id: String,
    /// Its title.
    pub title: String,
    /// Where it matched: `title`, `prompt` or `reply` (Go's `where`).
    pub place: &'static str,
    /// The text around the match, on one line.
    pub snippet: String,
}

/// The hits, newest sessions first (Go's `SearchResult`).
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct SearchResult {
    /// The matching sessions.
    pub hits: Vec<SearchHit>,
    /// The search stopped at its time or size budget before every session was read.
    pub partial: bool,
}

/// When a search stops (Go: the request's context with `searchTimeout`, and
/// `searchBudget`).
#[derive(Debug, Clone)]
pub struct SearchStop {
    /// Past this, the search returns what it found, marked partial.
    pub(crate) deadline: Instant,
    /// How many events it may read in all.
    pub(crate) budget: usize,
    cancelled: Arc<AtomicBool>,
}

impl SearchStop {
    /// Go's limits: 3 seconds from now and 200000 events.
    #[must_use]
    pub fn new() -> Self {
        Self {
            deadline: Instant::now() + SEARCH_TIMEOUT,
            budget: BUDGET,
            cancelled: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Stops the search as Go's cancelled request context does.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }

    /// A guard that cancels the search when it is dropped: the request holds it, so a
    /// client that goes away stops the search between sessions.
    #[must_use]
    pub fn guard(&self) -> CancelOnDrop {
        CancelOnDrop(Arc::clone(&self.cancelled))
    }

    /// Restarts the time limit, as Go's `context.WithTimeout` after the session list.
    pub(crate) fn start_clock(&mut self) {
        self.deadline = Instant::now() + SEARCH_TIMEOUT;
    }

    #[cfg(test)]
    pub(crate) fn cancel_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.cancelled)
    }

    /// Go's `ctx.Err()`.
    fn check(&self) -> Result<(), StoreError> {
        if self.cancelled.load(Ordering::SeqCst) {
            return Err(StoreError::Cancelled("context canceled"));
        }
        if Instant::now() >= self.deadline {
            return Err(StoreError::Cancelled(DEADLINE_EXCEEDED));
        }
        Ok(())
    }
}

impl Default for SearchStop {
    fn default() -> Self {
        Self::new()
    }
}

/// Cancels a search when dropped (see [`SearchStop::guard`]).
#[derive(Debug)]
pub struct CancelOnDrop(Arc<AtomicBool>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

impl Store {
    /// Finds a project's sessions whose title, prompts or assistant replies contain `q`,
    /// ignoring case as Go's `regexp` `(?i)` does (Go's `SearchSessions`). Tool output
    /// is not searched.
    ///
    /// # Errors
    ///
    /// [`StoreError::Request`] for a query that, trimmed, isn't 2 to 200 bytes of
    /// UTF-8; [`StoreError::NotFound`] for an unknown project; [`StoreError::Cancelled`]
    /// when `stop` was cancelled, or ran out of time while a session was being read;
    /// [`StoreError::Sql`].
    pub fn search_sessions(
        &self,
        pid: &str,
        q: &[u8],
        stop: &SearchStop,
    ) -> Result<SearchResult, StoreError> {
        let q = check_query(q)?;
        let sessions = self.sessions(pid)?;
        search_in(q, sessions, stop, |sid, limit| {
            self.conversation_text(sid, limit, stop)
        })
    }

    /// Go's `conversationText`: a session's prompts and its assistant replies (one per
    /// turn, its streamed chunks joined), reading at most `limit` events. `stop` is
    /// checked before every row, as Go's query stops when its context ends.
    ///
    /// # Errors
    ///
    /// [`StoreError::Cancelled`] when `stop` ends while rows are read;
    /// [`StoreError::Sql`].
    pub(crate) fn conversation_text(
        &self,
        sid: &str,
        limit: usize,
        stop: &SearchStop,
    ) -> Result<Conversation, StoreError> {
        let (mut prompts, mut replies, mut read) = (Vec::new(), Vec::new(), 0);
        let mut reply = String::new();
        let mut stmt = self.conn.prepare(CONVERSATION_SQL)?;
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let mut rows = stmt.query(rusqlite::params![sid, limit])?;
        loop {
            stop.check()?;
            let Some(row) = rows.next()? else {
                break;
            };
            read += 1;
            // Go scans the payload as bytes, whatever they are.
            let payload = match row.get_ref(0)? {
                ValueRef::Text(b) | ValueRef::Blob(b) => b,
                _ => &[],
            };
            let Some((kind, text)) = gojson::type_and_text(payload) else {
                continue;
            };
            match kind.as_str() {
                "message.user" => {
                    if !reply.is_empty() {
                        replies.push(std::mem::take(&mut reply));
                    }
                    prompts.push(text);
                }
                "text.delta" => reply.push_str(&text),
                _ => {}
            }
        }
        if !reply.is_empty() {
            replies.push(reply);
        }
        Ok((prompts, replies, read))
    }
}

/// The query Go searches for: trimmed with `strings.TrimSpace`, and 2 to 200 bytes of
/// UTF-8. Go checks it before looking up the project.
///
/// # Errors
///
/// [`StoreError::Request`] with Go's message.
pub(crate) fn check_query(q: &[u8]) -> Result<&str, StoreError> {
    match std::str::from_utf8(crate::gobytes::trim_space(q)) {
        Ok(q) if (MIN_QUERY..=MAX_QUERY).contains(&q.len()) => Ok(q),
        _ => Err(StoreError::Request(QUERY_LENGTH)),
    }
}

/// A session's prompts, its replies, and how many events were read for them.
pub(crate) type Conversation = (Vec<String>, Vec<String>, usize);

/// The loop of Go's `SearchSessions` over a project's sessions, newest first.
/// `conversation` reads one session's texts (Go's `conversationText`, one `s.query`
/// each): the app takes the store lock only for that call, and matches outside it.
///
/// `stop` is checked between sessions as Go does, and also while a long text is
/// matched: past the deadline the search returns what it found before that session,
/// marked partial, where Go would finish the match first.
///
/// # Errors
///
/// What `conversation` returns, and [`StoreError::Cancelled`] when `stop` is cancelled.
pub(crate) fn search_in<E: From<StoreError>>(
    q: &str,
    sessions: Vec<Session>,
    stop: &SearchStop,
    mut conversation: impl FnMut(&str, usize) -> Result<Conversation, E>,
) -> Result<SearchResult, E> {
    let mut res = SearchResult::default();
    let pattern: Vec<char> = q.chars().map(fold_key).collect();
    let mut budget = stop.budget;
    for session in sessions {
        if res.hits.len() >= MAX_HITS {
            break;
        }
        let found = match search_session(&pattern, &session, &mut budget, stop, &mut conversation) {
            Ok(found) => found,
            // Go: past the deadline, what was found so far (its hits are never nil).
            Err(Stopped::Store(StoreError::Cancelled(DEADLINE_EXCEEDED))) => {
                res.partial = true;
                return Ok(res);
            }
            Err(Stopped::Store(err)) => return Err(err.into()),
            Err(Stopped::Read(err)) => return Err(err),
        };
        match found {
            Found::Hit(hit) => res.hits.push(hit),
            Found::Nothing => {}
            Found::OutOfBudget => {
                res.partial = true;
                break;
            }
        }
    }
    Ok(res)
}

/// What one session gave.
enum Found {
    Hit(SearchHit),
    Nothing,
    OutOfBudget,
}

/// Why one session's search stopped.
enum Stopped<E> {
    /// `stop` ended (or a check failed) outside the read.
    Store(StoreError),
    /// The read failed.
    Read(E),
}

/// One step of Go's loop: the `ctx.Err()` check, the title, then the conversation.
fn search_session<E>(
    pattern: &[char],
    session: &Session,
    budget: &mut usize,
    stop: &SearchStop,
    conversation: &mut impl FnMut(&str, usize) -> Result<Conversation, E>,
) -> Result<Found, Stopped<E>> {
    stop.check().map_err(Stopped::Store)?;
    if find_folded_until(&session.title, pattern, Some(stop))
        .map_err(Stopped::Store)?
        .is_some()
    {
        return Ok(Found::Hit(SearchHit {
            snippet: clean(&session.title),
            session_id: session.id.clone(),
            title: session.title.clone(),
            place: "title",
        }));
    }
    if *budget == 0 {
        return Ok(Found::OutOfBudget);
    }
    let (prompts, replies, read) = conversation(&session.id, *budget).map_err(Stopped::Read)?;
    #[cfg(test)]
    matching_started::tell(pattern);
    *budget = budget.saturating_sub(read);
    let hit = match first_match(pattern, &prompts, "prompt", stop).map_err(Stopped::Store)? {
        Some(hit) => Some(hit),
        None => first_match(pattern, &replies, "reply", stop).map_err(Stopped::Store)?,
    };
    Ok(match hit {
        Some((place, snippet)) => Found::Hit(SearchHit {
            session_id: session.id.clone(),
            title: session.title.clone(),
            place,
            snippet,
        }),
        None => Found::Nothing,
    })
}

/// Go's `firstMatch`: the first text that matches, with its snippet.
fn first_match(
    pattern: &[char],
    texts: &[String],
    place: &'static str,
    stop: &SearchStop,
) -> Result<Option<(&'static str, String)>, StoreError> {
    for text in texts {
        if let Some((start, end)) = find_folded_until(text, pattern, Some(stop))? {
            return Ok(Some((place, snippet(text, start, end))));
        }
    }
    Ok(None)
}

/// Characters that Go's `unicode.SimpleFold` folds only to themselves but Rust's case
/// mappings join with another: dotless `ı` (U+0131), and capitals whose lowercase Rust
/// 1.100 knows but Go 1.27.2 doesn't (the list in `watcher::fnmatch`). Found by
/// comparing every character's class with Go's.
const FOLDS_ONLY_TO_ITSELF: [u32; 21] = [
    0x131, 0xA7DD, 0xA7E2, 0xAB6C, 0xAB6D, 0x1DF40, 0x1DF48, 0x1DF4A, 0x1DF4D, 0x1DF51, 0x1DF68,
    0x1DF6A, 0x1DF6C, 0x1DF6E, 0x1DF72, 0x1DF74, 0x1DF76, 0x1DF78, 0x1DF7A, 0x1DF7C, 0x1DF7E,
];

/// The one character a case mapping gives, or `c` itself when it gives several.
fn single(mut mapped: impl Iterator<Item = char>, c: char) -> char {
    match (mapped.next(), mapped.next()) {
        (Some(one), None) => one,
        _ => c,
    }
}

/// A key that two characters share exactly when Go's `unicode.SimpleFold` puts them in
/// the same case class, which is how Go's `regexp` matches `(?i)` text. Checked against
/// Go 1.27.2 for every character (see `docs/rust/PORTING.md`).
pub(crate) fn fold_key(c: char) -> char {
    match u32::from(c) {
        n if FOLDS_ONLY_TO_ITSELF.contains(&n) => c,
        // Classes that the case mappings alone don't join.
        0x1FD3 => '\u{390}',
        0x1FE3 => '\u{3b0}',
        0xFB06 => '\u{fb05}',
        _ => {
            let upper = single(c.to_uppercase(), c);
            single(upper.to_lowercase(), upper)
        }
    }
}

/// Go's `regexp.MustCompile("(?i)" + regexp.QuoteMeta(pattern)).FindStringIndex(text)`:
/// the byte range of the leftmost match. Each pattern character matches exactly one
/// text character of its case class.
#[cfg(test)]
pub(crate) fn find_folded(text: &str, pattern: &str) -> Option<(usize, usize)> {
    let wanted: Vec<char> = pattern.chars().map(fold_key).collect();
    find_folded_until(text, &wanted, None).unwrap_or_default()
}

/// How many start positions are tried between two checks of `stop`.
const STOP_EVERY: usize = 4096;

/// [`find_folded`] for an already folded pattern: the text is folded once, then the
/// folded characters are compared. `stop`, if given, is checked every
/// [`STOP_EVERY`] start positions.
fn find_folded_until(
    text: &str,
    pattern: &[char],
    stop: Option<&SearchStop>,
) -> Result<Option<(usize, usize)>, StoreError> {
    if pattern.is_empty() {
        return Ok(Some((0, 0)));
    }
    let mut folded = Vec::with_capacity(text.len());
    for (i, c) in text.chars().enumerate() {
        if let Some(stop) = stop.filter(|_| i % STOP_EVERY == 0) {
            stop.check()?;
        }
        folded.push(fold_key(c));
    }
    if folded.len() < pattern.len() {
        return Ok(None);
    }
    for start in 0..=folded.len() - pattern.len() {
        if let Some(stop) = stop.filter(|_| start % STOP_EVERY == 0) {
            stop.check()?;
        }
        if folded[start..start + pattern.len()] == *pattern {
            // Byte offsets of the match's first character and of the one after it.
            let mut offsets = text.char_indices().map(|(i, _)| i).skip(start);
            let from = offsets.next().unwrap_or(text.len());
            let to = offsets.nth(pattern.len() - 1).unwrap_or(text.len());
            return Ok(Some((from, to)));
        }
    }
    Ok(None)
}

/// Go's `snippet`: the text around `start..end`, cut on character boundaries, on one
/// line, with `…` where it was cut.
pub(crate) fn snippet(text: &str, start: usize, end: usize) -> String {
    let mut from = start.saturating_sub(SNIPPET_CONTEXT);
    let mut to = (end + SNIPPET_CONTEXT).min(text.len());
    while from > 0 && !text.is_char_boundary(from) {
        from -= 1;
    }
    while to < text.len() && !text.is_char_boundary(to) {
        to += 1;
    }
    let mut out = clean(&text[from..to]);
    if from > 0 {
        out.insert(0, '…');
    }
    if to < text.len() {
        out.push('…');
    }
    out
}

/// Go's `clean`: control and bidirectional formatting characters become spaces, then
/// the words are joined by single spaces (`strings.Fields`).
pub(crate) fn clean(text: &str) -> String {
    let mapped: String = text
        .chars()
        .map(|c| {
            if c.is_control() || is_bidi_control(c) {
                ' '
            } else {
                c
            }
        })
        .collect();
    mapped.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Go's `unicode.Bidi_Control`.
pub(crate) fn is_bidi_control(c: char) -> bool {
    matches!(
        c,
        '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
    )
}

#[cfg(test)]
#[path = "search_tests.rs"]
mod tests;

/// A test hook: holds a search for a test's query where it has read a session's texts
/// and is about to match them, outside the store lock, until the test lets it go on.
#[cfg(test)]
pub(crate) mod matching_started {
    use std::sync::mpsc::{Receiver, Sender, channel};
    use std::sync::{Mutex, PoisonError};

    /// Dropping it lets the search go on.
    pub(crate) type Held = Sender<()>;

    static WATCHERS: Mutex<Vec<(Vec<char>, Sender<Held>)>> = Mutex::new(Vec::new());

    /// Gives a [`Held`] each time a search for `q` is about to match a session.
    pub(crate) fn watch(q: &str) -> Receiver<Held> {
        let (tx, rx) = channel();
        let key = q.chars().map(super::fold_key).collect();
        WATCHERS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((key, tx));
        rx
    }

    pub(super) fn tell(pattern: &[char]) {
        let watcher = WATCHERS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .find(|(key, _)| key.as_slice() == pattern)
            .map(|(_, tx)| tx.clone());
        // Waits without the lock, so other tests' searches go on. A test that has ended
        // holds nothing.
        if let Some(tx) = watcher {
            let (held, let_go) = channel();
            if tx.send(held).is_ok() {
                let _ = let_go.recv();
            }
        }
    }
}
