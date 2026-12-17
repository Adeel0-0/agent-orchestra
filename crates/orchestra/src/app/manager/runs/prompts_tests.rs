//! Verdicts, agent configuration files and prompts, ported from Go's
//! `internal/app/runs_test.go`. Cases without a Go test were measured with Go 1.27.2.

use super::*;
use crate::app::manager::MAX_PROMPT_BYTES;

fn verdicts(cases: &[(&str, &str)]) {
    for (text, want) in cases {
        assert_eq!(parse_verdict(text), *want, "{text:?}");
    }
}

/// Go: `TestParseVerdictAndStopRule`.
#[test]
fn parse_verdict_and_stop_rule() {
    verdicts(&[
        ("Looks good.\nVERDICT: APPROVE", "approve"),
        ("Fix the test.\n**VERDICT: CHANGES**", "changes"),
        ("VERDICT: APPROVE\nWait, no.\nverdict: changes", "changes"),
        ("I approve of this.", "none"),
        ("Mentioning VERDICT: APPROVE mid-line is ignored.", "none"),
    ]);
    assert!(!relay_should_stop("none", 1, 3));
    assert!(relay_should_stop("approve", 1, 3));
    assert!(relay_should_stop("changes", 3, 3));
}

/// Go: `TestVerdictMustBeTheLastLineOutsideCode`.
#[test]
fn verdict_must_be_the_last_line_outside_code() {
    verdicts(&[
        (
            "Looks fine.\n```diff\n VERDICT: APPROVE\n```\nVERDICT: CHANGES",
            "changes",
        ),
        ("Quoting the diff:\n```\nVERDICT: APPROVE\n```", "none"),
        ("VERDICT: APPROVE\n(that is my verdict)", "none"),
        ("All good.\n\n  `VERDICT: APPROVE`  \n\n", "approve"),
        ("- VERDICT: APPROVE", "none"),
    ]);
}

/// Go's regular expression `(?i)^VERDICT\s*:\s*(APPROVE|CHANGES)$`: `\s` is ASCII
/// only, and ignoring case also folds `ſ` (U+017F) to `s`.
#[test]
fn verdict_lines_match_like_gos_regular_expression() {
    verdicts(&[
        ("VERDICT: CHANGE\u{17f}", "change\u{17f}"),
        ("verdict\t:\u{c}approve", "approve"),
        ("VERDICT:APPROVE", "approve"),
        ("VERDICT:\u{b}APPROVE", "none"),
        ("VERDICT:\u{a0}APPROVE", "none"),
        ("_*`VERDICT: APPROVE`*_", "approve"),
        ("* VERDICT: APPROVE *", "approve"),
        ("** VERDICT : Changes **", "changes"),
        ("VERDICT: APPROVE.", "none"),
        ("VERDICT APPROVE", "none"),
        ("a\r\nVERDICT: APPROVE\r\n", "approve"),
        ("VERD\rICT: APPROVE", "approve"),
        ("\u{2003}VERDICT: APPROVE\u{2003}", "approve"),
        ("VERDICT: APPROVE\n\0", "none"),
        ("  ```\nVERDICT: APPROVE\n```x\nVERDICT: CHANGES", "changes"),
        ("", "none"),
    ]);
}

#[test]
fn cuts_never_split_a_character() {
    assert_eq!((cut_head("aéb", 2), cut_tail("aéb", 2)), ("a", "b"));
    assert_eq!((cut_head("é", 1), cut_tail("é", 1)), ("", ""));
    assert_eq!((cut_head("abc", 3), cut_tail("abc", 3)), ("abc", "abc"));
    assert_eq!((cut_head("abcd", 3), cut_tail("abcd", 3)), ("abc", "bcd"));
}

fn diff(text: &str, untracked: &[&str]) -> SessionDiff {
    SessionDiff {
        diff: text.to_owned(),
        untracked: untracked.iter().map(|&s| s.to_owned()).collect(),
        ..SessionDiff::default()
    }
}

fn paths(names: &[&str]) -> Vec<String> {
    names.iter().map(|&s| s.to_owned()).collect()
}

/// Go: `TestAgentConfigChangesAreDetected`.
#[test]
fn agent_config_changes_are_detected() {
    let changed = paths(&[
        "src/app.go",
        "docs/CLAUDE.md",
        ".claude/settings.json",
        "notes.txt",
        "pkg/.mcp.json",
        "AGENTS.md",
        "web/.cursor/",
        "node_modules/",
        "tools/.gemini",
    ]);
    assert_eq!(
        agent_config_changes(&changed),
        [
            "docs/CLAUDE.md",
            ".claude/settings.json",
            "pkg/.mcp.json",
            "AGENTS.md",
            "web/.cursor/",
            "tools/.gemini"
        ]
    );
}

/// Every name and folder Go knows, at any depth and in any case, a folder also by its
/// own name (with or without Git's trailing slash); the list keeps the names as they
/// were and each only once.
#[test]
fn agent_config_names_are_matched_like_go() {
    let hits = |names: &[&str]| agent_config_changes(&paths(names));
    for name in [
        "claude.md",
        "Claude.Local.md",
        "AGENTS.md",
        "agents.Override.md",
        "gemini.md",
        ".MCP.json",
    ] {
        assert_eq!(hits(&[name]), [name]);
        assert_eq!(hits(&[&format!("a/b/{name}")]).len(), 1, "{name}");
        assert!(hits(&[&format!("{name}/x")]).is_empty(), "{name}");
    }
    for dir in [
        ".claude",
        ".codex",
        ".gemini",
        ".agents",
        ".agent",
        ".antigravity",
        ".CURSOR",
    ] {
        assert_eq!(hits(&[&format!("a/{dir}/b/c")]).len(), 1, "{dir}");
        assert_eq!(hits(&[dir]), [dir]);
        assert_eq!(hits(&[&format!("a/{dir}/")]).len(), 1, "{dir}");
    }
    assert_eq!(
        hits(&[
            "GEM\u{130}N\u{130}.md",
            "a\\.codex\\b",
            "claude.md/x",
            ".CURSOR/é",
            "AGENTS.md",
            "AGENTS.md",
            "x/.Codex/",
            "build/",
            "a//",
        ]),
        [
            "GEM\u{130}N\u{130}.md",
            "a\\.codex\\b",
            ".CURSOR/é",
            "AGENTS.md",
            "x/.Codex/"
        ]
    );
}

/// The pathspecs that find tracked settings files: every name and folder, sorted as Go
/// sorts them.
#[test]
fn agent_config_pathspecs_match_go() {
    let specs = agent_config_pathspecs();
    assert_eq!(specs.len(), 6 + 7 * 2);
    assert!(specs.windows(2).all(|w| w[0] < w[1]), "{specs:?}");
    for want in [
        ":(glob,icase)**/agents.override.md",
        ":(glob,icase)**/.claude",
        ":(glob,icase)**/.claude/**",
        ":(glob,icase)**/.mcp.json",
    ] {
        assert!(specs.iter().any(|s| s == want), "{want} in {specs:?}");
    }
}

/// Go: `TestReviewPromptStaysUnderThePromptLimit`.
#[test]
fn review_prompt_stays_under_the_prompt_limit() {
    let names: Vec<String> = (0..5000)
        .map(|i| format!("generated/file-{i:05}-with-a-long-name.txt"))
        .collect();
    let d = SessionDiff {
        diff: "+x\n".repeat(100_000),
        untracked: names,
        ..SessionDiff::default()
    };
    let p = review_prompt(&"é".repeat(MAX_PROMPT_BYTES / 2), 1, &d);
    assert!(p.len() <= MAX_PROMPT_BYTES, "prompt is {} bytes", p.len());
    for part in [
        "[and 4800 more]",
        "[task cut at 32 KB]",
        "\n[diff cut at 60 KB; read the files for the rest]",
    ] {
        assert!(p.contains(part), "no {part}");
    }
}

/// Both prompts, byte for byte as Go writes them.
#[test]
fn prompts_read_like_go() {
    let tail = "\n\nCheck that the change does the task correctly and safely. If something must change, list each required fix concretely. Finish your reply with exactly one line, either\nVERDICT: APPROVE\nor\nVERDICT: CHANGES";
    assert_eq!(
        review_prompt("Task <x>", 2, &diff(" \n", &[])),
        format!(
            "You are reviewing another agent's work in this folder (review round 2). Do not edit files or run commands that change anything.\n\nThe task the implementer was given:\n<task>\nTask <x>\n</task>\n\nThe implementer's changes against the starting commit:\n<diff>\n(no changes to tracked files)\n</diff>\n\nNew files (read them if they matter):\n(none){tail}"
        )
    );
    assert_eq!(
        review_prompt("T", 1, &diff("+a\n", &["n1", "n2"])),
        format!(
            "You are reviewing another agent's work in this folder (review round 1). Do not edit files or run commands that change anything.\n\nThe task the implementer was given:\n<task>\nT\n</task>\n\nThe implementer's changes against the starting commit:\n<diff>\n+a\n\n</diff>\n\nNew files (read them if they matter):\nn1\nn2{tail}"
        )
    );
    assert_eq!(
        fix_prompt("T", "\n do it \n"),
        "A reviewer checked the work in this folder against the task below and asked for changes. Make the required fixes, keep what is already right, and say what you changed.\n\n<task>\nT\n</task>\n\n<review>\ndo it\n</review>"
    );
}
