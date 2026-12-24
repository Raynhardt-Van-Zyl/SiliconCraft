//! Writing the declaration files of a package. The same data always gives the same bytes, because they are part of the
//! package's hash.

use std::fmt::{Display, Write as _};

/// A TOML file of tables, one key per line.
pub(super) struct TomlText(String);

impl TomlText {
    /// `comment` holds lines without the `#`.
    pub(super) fn new(comment: &str) -> Self {
        Self(comment.lines().fold(String::new(), |text, line| text + "# " + line + "\n"))
    }

    /// Start a table. `header` has its brackets.
    pub(super) fn table(&mut self, header: &str) {
        self.0 += "\n";
        self.0 += header;
        self.0 += "\n";
    }

    /// A number, a truth value or an array. `key` is a bare key.
    pub(super) fn plain(&mut self, key: &str, value: impl Display) {
        self.0 += &format!("{key} = {value}\n");
    }

    pub(super) fn text(&mut self, key: &str, value: &str) {
        self.plain(key, quoted(value));
    }

    pub(super) fn finish(self) -> String {
        self.0
    }
}

/// A TOML basic string that reads back as this text.
pub(super) fn quoted(text: &str) -> String {
    let mut quoted = String::with_capacity(text.len() + 2);
    quoted.push('"');
    for character in text.chars() {
        match character {
            '"' | '\\' => quoted.extend(['\\', character]),
            '\0'..='\u{1f}' | '\u{7f}' => {
                // Writing to a string cannot fail.
                let _ = write!(quoted, "\\u{:04X}", u32::from(character));
            }
            _ => quoted.push(character),
        }
    }
    quoted.push('"');
    quoted
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn writes_tables_in_order() {
        let mut text = TomlText::new("one\ntwo");
        text.plain("grid", 5);
        text.table("[[rules]]");
        text.text("id", "a \"b\" \\ \u{b5}\n");
        assert_eq!(text.finish(), "# one\n# two\ngrid = 5\n\n[[rules]]\nid = \"a \\\"b\\\" \\\\ \u{b5}\\u000A\"\n");
    }

    proptest! {
        #[test]
        fn every_text_reads_back(value in any::<String>()) {
            let mut text = TomlText::new("");
            text.text("value", &value);
            let table: toml::Table = toml::from_str(&text.finish()).map_err(|error| TestCaseError::fail(error.to_string()))?;
            prop_assert_eq!(table.get("value").and_then(toml::Value::as_str), Some(value.as_str()));
        }
    }
}
