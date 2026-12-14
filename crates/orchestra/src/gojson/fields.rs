//! A JSON object written member by member, in the order Go's `json.Marshal` writes a
//! struct's fields. [`super::Value::Object`] sorts its keys, as Go does for a map.

use super::{UnsupportedNumber, encode_number, encode_string_compact};

/// An object being written.
pub(crate) struct Fields {
    text: String,
    escape_html: bool,
}

impl Fields {
    /// `escape_html` is Go's `SetEscapeHTML`: on in `json.Marshal`, off in the app's
    /// `writeJSON`.
    pub(crate) fn new(escape_html: bool) -> Self {
        Self {
            text: String::from("{"),
            escape_html,
        }
    }

    fn key(&mut self, key: &str) {
        if self.text.len() > 1 {
            self.text.push(',');
        }
        encode_string_compact(key, self.escape_html, &mut self.text);
        self.text.push(':');
    }

    pub(crate) fn text(&mut self, key: &str, value: &str) {
        self.key(key);
        encode_string_compact(value, self.escape_html, &mut self.text);
    }

    pub(crate) fn optional(&mut self, key: &str, value: Option<&str>) {
        match value {
            Some(value) => self.text(key, value),
            None => self.raw(key, "null"),
        }
    }

    pub(crate) fn number(&mut self, key: &str, value: f64) -> Result<(), UnsupportedNumber> {
        self.key(key);
        encode_number(value, &mut self.text)
    }

    pub(crate) fn integer(&mut self, key: &str, value: i64) {
        self.raw(key, &value.to_string());
    }

    pub(crate) fn boolean(&mut self, key: &str, value: bool) {
        self.raw(key, if value { "true" } else { "false" });
    }

    pub(crate) fn texts(&mut self, key: &str, values: &[String]) {
        self.key(key);
        self.text.push('[');
        for (i, value) in values.iter().enumerate() {
            if i > 0 {
                self.text.push(',');
            }
            encode_string_compact(value, self.escape_html, &mut self.text);
        }
        self.text.push(']');
    }

    /// A value that is already JSON.
    pub(crate) fn raw(&mut self, key: &str, json: &str) {
        self.key(key);
        self.text.push_str(json);
    }

    pub(crate) fn finish(mut self) -> String {
        self.text.push('}');
        self.text
    }
}
