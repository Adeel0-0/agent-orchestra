//! What a relay tells its agents and reads from their answers (Go: `parseVerdict`,
//! `agentConfigChanges`, `reviewPrompt`, `fixPrompt` in `internal/app/runs.go`).

use std::collections::HashSet;

use super::super::isolated::SessionDiff;
use crate::app::gitread::decode_replace;
use crate::watcher::fnmatch::go_lower;

const REVIEW_DIFF_BYTES: usize = 60 * 1024;
const REVIEW_TASK_BYTES: usize = 32 * 1024;
const REVIEW_FILE_NAMES: usize = 200;

pub(super) const APPROVE: &str = "approve";
pub(super) const NO_VERDICT: &str = "none";

/// The verdict on the reviewer's very last line outside code blocks: `approve`,
/// `changes`, or `none` (Go: `parseVerdict`). Only the last line counts, so a VERDICT
/// line quoted from the diff, or from a file the implementer wrote, can't decide it.
/// The verdict is advice to the relay, never permission to merge.
pub(super) fn parse_verdict(text: &str) -> String {
    let text = text.replace('\r', "");
    let mut fenced = false;
    let mut last = "";
    for line in text.split('\n').map(str::trim) {
        if line.starts_with("```") {
            fenced = !fenced;
        } else if !fenced && !line.is_empty() {
            last = line;
        }
    }
    let last = last.trim_matches(['*', '_', '`']).trim();
    verdict_word(last).map_or_else(|| NO_VERDICT.to_owned(), go_lower)
}

/// Go's `(?i)^VERDICT\s*:\s*(APPROVE|CHANGES)$`: the last group.
fn verdict_word(line: &str) -> Option<&str> {
    let space = |c| matches!(c, '\t' | '\n' | '\u{c}' | '\r' | ' ');
    let (name, rest) = line.split_once(':')?;
    let word = rest.trim_start_matches(space);
    let matches = same_letters(name.trim_end_matches(space), "VERDICT")
        && (same_letters(word, "APPROVE") || same_letters(word, "CHANGES"));
    matches.then_some(word)
}

/// Whether `text` is `upper` in any case, as Go's `(?i)` compares: `ſ` is an `S`.
fn same_letters(text: &str, upper: &str) -> bool {
    text.chars()
        .map(|c| match c {
            '\u{17f}' => 'S',
            c => c.to_ascii_uppercase(),
        })
        .eq(upper.chars())
}

/// The first `n` bytes of `s` at most, without splitting a character (Go: `cutHead`).
pub(super) fn cut_head(s: &str, n: usize) -> &str {
    if s.len() <= n {
        return s;
    }
    let end = (0..=n).rev().find(|&i| s.is_char_boundary(i)).unwrap_or(0);
    &s[..end]
}

/// The last `n` bytes of `s` at most, without splitting a character (Go: `cutTail`).
pub(super) fn cut_tail(s: &str, n: usize) -> &str {
    if s.len() <= n {
        return s;
    }
    let start = (s.len() - n..=s.len())
        .find(|&i| s.is_char_boundary(i))
        .unwrap_or(s.len());
    &s[start..]
}

/// Files and folders that agent CLIs load as settings, hooks, tool servers or trusted
/// instructions when they start in a folder, in lowercase.
const AGENT_CONFIG_NAMES: [&str; 6] = [
    "claude.md",
    "claude.local.md",
    "agents.md",
    "agents.override.md",
    "gemini.md",
    ".mcp.json",
];
const AGENT_CONFIG_DIRS: [&str; 7] = [
    ".claude",
    ".codex",
    ".gemini",
    ".agents",
    ".agent",
    ".antigravity",
    ".cursor",
];

/// Picks, from the changed paths, the files that another agent's CLI would load from
/// this folder (Go: `agentConfigChanges`). An agent that writes them could take over the
/// next agent started there (a reviewer, a fallback), whatever that agent's own sandbox
/// says. A folder listed as "dir/" counts by its own name, and so does a file or link
/// named like a settings folder. Names are Git's bytes: matched and returned decoded
/// (each bad byte one U+FFFD, as Go's lowercase copy and its JSON show them), and kept
/// once per name as Go keeps them, by their bytes.
pub(super) fn agent_config_changes<P: AsRef<[u8]>>(paths: &[P]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut hits: Vec<String> = Vec::new();
    for path in paths {
        let text = decode_replace(path.as_ref());
        if is_agent_config(&text) && seen.insert(path.as_ref()) {
            hits.push(text);
        }
    }
    hits
}

fn is_agent_config(path: &str) -> bool {
    let path = go_lower(&path.replace('\\', "/"));
    let path = path.strip_suffix('/').unwrap_or(&path);
    let name = path.rsplit('/').next().unwrap_or_default();
    AGENT_CONFIG_NAMES.contains(&name) || path.split('/').any(|p| AGENT_CONFIG_DIRS.contains(&p))
}

/// The pathspecs that match the tracked files [`agent_config_changes`] would flag, at
/// any depth and in any case, sorted (Go: `agentConfigPathspecs`).
pub(crate) fn agent_config_pathspecs() -> Vec<String> {
    let mut specs: Vec<String> = AGENT_CONFIG_NAMES
        .iter()
        .map(|name| format!(":(glob,icase)**/{name}"))
        .chain(AGENT_CONFIG_DIRS.iter().flat_map(|dir| {
            [
                format!(":(glob,icase)**/{dir}"),
                format!(":(glob,icase)**/{dir}/**"),
            ]
        }))
        .collect();
    specs.sort();
    specs
}

/// Whether the relay ends after a review (Go: `relayShouldStop`). A missing verdict
/// counts as a request for changes, so a confused reviewer can't approve by silence.
pub(super) fn relay_should_stop(verdict: &str, round: i64, max: i64) -> bool {
    verdict == APPROVE || round >= max
}

/// What the reviewer is asked (Go: `reviewPrompt`).
pub(super) fn review_prompt(task: &str, round: i64, d: &SessionDiff) -> String {
    let diff = if d.diff.len() > REVIEW_DIFF_BYTES {
        let head = cut_head(&d.diff, REVIEW_DIFF_BYTES);
        format!("{head}\n[diff cut at 60 KB; read the files for the rest]")
    } else {
        d.diff.clone()
    };
    let diff = if diff.trim().is_empty() {
        "(no changes to tracked files)"
    } else {
        &diff
    };
    let untracked = match d.untracked.len() {
        0 => "(none)".to_owned(),
        n if n > REVIEW_FILE_NAMES => format!(
            "{}\n[and {} more]",
            d.untracked[..REVIEW_FILE_NAMES].join("\n"),
            n - REVIEW_FILE_NAMES
        ),
        _ => d.untracked.join("\n"),
    };
    let task = task_copy(task);
    format!(
        "You are reviewing another agent's work in this folder (review round {round}). \
Do not edit files or run commands that change anything.

The task the implementer was given:
<task>
{task}
</task>

The implementer's changes against the starting commit:
<diff>
{diff}
</diff>

New files (read them if they matter):
{untracked}

Check that the change does the task correctly and safely. If something must change, \
list each required fix concretely. Finish your reply with exactly one line, either
VERDICT: APPROVE
or
VERDICT: CHANGES"
    )
}

/// The task as repeated inside later prompts, capped so those prompts stay well under
/// the turn prompt limit (Go: `taskCopy`).
fn task_copy(task: &str) -> String {
    if task.len() > REVIEW_TASK_BYTES {
        let head = cut_head(task, REVIEW_TASK_BYTES);
        return format!("{head}\n[task cut at 32 KB]");
    }
    task.to_owned()
}

/// Carries the review back to the implementer (Go: `fixPrompt`). It repeats the task,
/// because a fallback agent taking over in a later round has not seen it.
pub(super) fn fix_prompt(task: &str, review: &str) -> String {
    format!(
        "A reviewer checked the work in this folder against the task below and asked for \
changes. Make the required fixes, keep what is already right, and say what you \
changed.\n\n<task>\n{}\n</task>\n\n<review>\n{}\n</review>",
        task_copy(task),
        review.trim()
    )
}

#[cfg(test)]
#[path = "prompts_tests.rs"]
mod tests;
