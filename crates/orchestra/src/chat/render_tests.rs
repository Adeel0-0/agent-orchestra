//! Go: the renderer tests of `internal/chat/chat_test.go`.

use super::*;
use crate::gojson;
use crate::players::mappers_tests::fixture_lines;
use crate::players::{CodexMapper, Mapper as _};

/// An event from its type and its data as JSON.
fn event(kind: &str, data: &str) -> Event {
    let data = gojson::decode(data.as_bytes())
        .ok()
        .and_then(Value::into_object)
        .unwrap_or_else(|| panic!("not an object: {data}"));
    Event::new(kind, data)
}

/// The folder the recordings were made in.
fn project() -> &'static str {
    if cfg!(windows) {
        r"C:\project"
    } else {
        "/project"
    }
}

fn plain() -> Renderer {
    Renderer::new(false, "", "")
}

/// The path `parts` as one, with this system's separators.
fn path(parts: &[&str]) -> String {
    parts.join(std::path::MAIN_SEPARATOR_STR)
}

/// Go: `toolLine`.
fn tool_line(input: Value) -> String {
    let data = players::data([
        ("id", players::text("1")),
        ("name", players::text("t")),
        ("input", input),
    ]);
    let shown = Renderer::new(false, "", project()).show(&Event::new(TOOL_STARTED, data));
    shown.trim_end_matches('\n').to_owned()
}

fn tool_with(key: &str, value: &str) -> String {
    tool_line(Value::Object(players::data([(key, players::text(value))])))
}

/// Go: `TestRendersATurnWithoutColor`.
#[test]
fn renders_a_turn_without_color() {
    let (mut mapper, mut renderer) = (CodexMapper::new(project()), plain());
    let text: String = fixture_lines("codex_edit.jsonl")
        .iter()
        .flat_map(|line| mapper.feed(line))
        .map(|evt| renderer.show(&evt))
        .collect();
    for want in ["> shell", "~ a.txt (update)", "167 out tokens"] {
        assert!(text.contains(want), "missing {want:?} in:\n{text}");
    }
    assert!(!text.contains('\x1b'), "color codes without color");
}

/// Go: `TestToolPathsAreRelativeToTheProject`.
#[test]
fn tool_paths_are_relative_to_the_project() {
    let calc = path(&[project(), "calc.py"]);
    assert_eq!(tool_with("Path", &calc), "  > t calc.py");
    let inner = path(&["src", "x.py"]);
    let full = path(&[project(), &inner]);
    assert_eq!(tool_with("file_path", &full), format!("  > t {inner}"));
}

/// Go: `TestLongOutsidePathKeepsTheFileName`.
#[test]
fn long_outside_path_keeps_the_file_name() {
    let root = if cfg!(windows) { "C:" } else { "" };
    let line = tool_with(
        "file_path",
        &path(&[root, &"d".repeat(150), "important.py"]),
    );
    assert!(
        line.ends_with("important.py") && line.contains("..."),
        "{line:?}"
    );
    assert_eq!(line.chars().count(), "  > t ".len() + SUMMARY_WIDTH);
}

/// Go: `TestMultiLineCommandStaysOnOneLine`.
#[test]
fn multi_line_command_stays_on_one_line() {
    assert_eq!(
        tool_with("command", "Get-Content calc.py\nGet-ChildItem -Name"),
        "  > t Get-Content calc.py ; Get-ChildItem -Name"
    );
    let long = tool_with("command", &"é".repeat(101));
    assert_eq!(long, format!("  > t {}...", "é".repeat(97)));
}

/// Go: `TestToolSummaryFallbacks`.
#[test]
fn tool_summary_fallbacks() {
    let paths = Value::Array(vec![
        players::text(path(&[project(), "a.txt"])),
        players::text("b.txt"),
    ]);
    let input = Value::Object(players::data([("paths", paths)]));
    assert_eq!(tool_line(input), "  > t a.txt, b.txt");
    assert_eq!(tool_with("query", "x"), r#"  > t {"query": "x"}"#);
    assert_eq!(tool_line(Value::Object(Map::new())), "  > t");
}

/// Go: `TestToolOutputShowsTheLastFourLines`.
#[test]
fn tool_output_shows_the_last_four_lines() {
    let evt = event(
        TOOL_OUTPUT,
        r#"{"id": "1", "chunk": "1\n2\n3\n4\n5\n6\n\n"}"#,
    );
    assert_eq!(
        plain().show(&evt),
        "    | ... 2 more lines\n    | 3\n    | 4\n    | 5\n    | 6\n"
    );
}

/// Go: `TestAuthErrorShowsFix`.
#[test]
fn auth_error_shows_fix() {
    let evt = event(ERROR, r#"{"message": "not logged in", "kind": "auth"}"#);
    let shown = Renderer::new(false, "codex login", "").show(&evt);
    assert_eq!(shown, "error: not logged in\n  fix: codex login\n");
}

/// Go: `TestTextThenToolBreaksTheLineAndUsageLine`.
#[test]
fn text_then_tool_breaks_the_line_and_usage_line() {
    let mut renderer = plain();
    let shown: String = [
        event(TEXT_DELTA, r#"{"text": "hi"}"#),
        event(NOTICE, r#"{"message": "careful"}"#),
        event(
            USAGE,
            r#"{"input_tokens": 5, "output_tokens": 7.0, "cost_usd": 0.5}"#,
        ),
        event(TURN_COMPLETED, r#"{"stop_reason": "error"}"#),
        event(TURN_COMPLETED, r#"{"stop_reason": "end_turn"}"#),
    ]
    .iter()
    .map(|evt| renderer.show(evt))
    .collect();
    assert_eq!(
        shown,
        "hi\n  ! careful\n[5 in / 7 out tokens, $0.500000, error]\n\n"
    );
}

/// Go: `TestColorWrapsText`.
#[test]
fn color_wraps_text() {
    let evt = event(NOTICE, r#"{"message": "x"}"#);
    let shown = Renderer::new(true, "", "").show(&evt);
    assert_eq!(shown, "\x1b[33m  ! x\x1b[0m\n");
}

/// Every line end Python knows (Go: `splitLines`).
#[test]
fn lines_end_like_pythons() {
    let text = "a\r\nb\rc\u{b}d\u{c}e\u{1c}f\u{1d}g\u{1e}h\u{85}i\u{2028}j\u{2029}\nk\n";
    assert_eq!(
        split_lines(text),
        ["a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "", "k"]
    );
    assert_eq!(split_lines(""), [""; 0]);
}
