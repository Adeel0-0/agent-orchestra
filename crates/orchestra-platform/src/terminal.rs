//! The terminal: whether there is one (Go: `internal/chat/term_{other,windows}.go`), and
//! reading a secret from it without showing it (Go: `readHiddenLine` in
//! `internal/openrouter/term_{unix,windows}.go`).
//!
//! [`Hidden`] stops the echo until it is dropped. Linux and macOS keep line editing; the
//! caller reads the line. Windows gives single characters (`next_unit`) and [`edited_line`]
//! does the editing.

#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(unix)]
pub use unix::{
    Hidden, PROMPT_SIGNALS, drop_typed, enable_colors, ends_saving, is_gone, is_terminal,
};
#[cfg(windows)]
pub use windows::{Hidden, drop_typed, enable_colors, is_terminal, next_unit};

/// Ctrl+C and Ctrl+Z as characters. Neither is a part of a key.
const CTRL_C: u16 = 3;
const CTRL_Z: u16 = 26;

/// The line typed on a console that gives single UTF-16 units: Enter ends it, Backspace
/// deletes a character, Ctrl+C and Ctrl+Z cancel (`None`), and so does `next` when it has no
/// more.
#[cfg_attr(not(windows), allow(dead_code, reason = "tested on every system"))]
pub fn edited_line(mut next: impl FnMut() -> Option<u16>) -> Option<String> {
    let mut units: Vec<u16> = Vec::new();
    loop {
        match next()? {
            0x0d | 0x0a => return Some(String::from_utf16_lossy(&units)),
            CTRL_C | CTRL_Z => return None,
            0x08 => {
                units.pop();
                // The other half of a character outside the basic plane.
                if units
                    .last()
                    .is_some_and(|unit| (0xd800..=0xdbff).contains(unit))
                {
                    units.pop();
                }
            }
            unit => units.push(unit),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(text: &str) -> Option<String> {
        let mut units = text.encode_utf16();
        edited_line(|| units.next())
    }

    /// Go: the loop of `readHiddenLine` on Windows.
    #[test]
    fn a_line_is_edited_like_go() {
        for (text, want) in [
            ("sk-key\r", Some("sk-key")),
            ("sk-key\nmore", Some("sk-key")),
            ("\r", Some("")),
            ("ab\u{8}c\r", Some("ac")),
            ("\u{8}\u{8}a\r", Some("a")),
            ("a😀\u{8}b\r", Some("ab")),
            ("ab\u{3}c\r", None),
            ("ab\u{1a}c\r", None),
            ("no end", None),
        ] {
            assert_eq!(typed(text).as_deref(), want, "{text:?}");
        }
        let mut half = [0xd83d, 0x0d].into_iter();
        assert_eq!(edited_line(|| half.next()).as_deref(), Some("\u{fffd}"));
    }
}
