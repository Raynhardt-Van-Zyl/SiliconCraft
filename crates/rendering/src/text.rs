//! Lengths and names as text that says exactly what is stored.

/// The unit for coordinates in text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LengthUnit {
    Nanometres,
    #[default]
    Micrometres,
}

impl LengthUnit {
    pub fn symbol(self) -> &'static str {
        match self {
            Self::Nanometres => "nm",
            Self::Micrometres => "\u{b5}m",
        }
    }
}

/// A length without its unit, exactly.
pub fn length_number(nm: i128, unit: LengthUnit) -> String {
    match unit {
        LengthUnit::Nanometres => nm.to_string(),
        LengthUnit::Micrometres => {
            let sign = if nm < 0 { "-" } else { "" };
            format!("{sign}{}.{:03}", nm.unsigned_abs() / 1000, nm.unsigned_abs() % 1000)
        }
    }
}

/// A length with its unit, exactly: 12345 is `12.345 µm` or `12345 nm`.
pub fn length_text(nm: i128, unit: LengthUnit) -> String {
    format!("{} {}", length_number(nm, unit), unit.symbol())
}

/// The first 200 characters of a name for the screen, with an ellipsis if there are more. Names that differ there
/// look different: control characters, invisible ones and those without a glyph are written as escapes, and a
/// backslash as two.
pub fn shown_text(name: &str, has_glyph: impl FnMut(char) -> bool) -> String {
    let mut text = String::new();
    for character in shorten(name, NAME_LENGTH).chars() {
        if matches!(character, '\'' | '"') { text.push(character) } else { text.extend(character.escape_debug()) }
    }
    with_glyphs(&text, has_glyph)
}

/// A sentence for the screen, whose names are escaped already. Characters without a glyph are written as
/// escapes.
pub fn with_glyphs(text: &str, mut has_glyph: impl FnMut(char) -> bool) -> String {
    let mut shown = String::with_capacity(text.len());
    for character in text.chars() {
        if has_glyph(character) { shown.push(character) } else { shown.extend(character.escape_unicode()) }
    }
    shown
}

/// The most characters of a name in a sentence or a panel.
pub(crate) const NAME_LENGTH: usize = 200;

/// The first characters of a text, with an ellipsis if there are more.
pub(crate) fn shorten(text: &str, most: usize) -> String {
    match text.char_indices().nth(most) {
        Some((end, _)) => format!("{}\u{2026}", &text[..end]),
        None => text.to_owned(),
    }
}

/// A name in quotes, with everything in it that is not plain escaped.
pub(crate) fn quoted(name: &str) -> String {
    format!("{:?}", shorten(name, NAME_LENGTH))
}

/// A name, in quotes only if it could be mistaken for something else.
pub(crate) fn plain(name: &str) -> String {
    let simple = |character: char| character.is_ascii_alphanumeric() || "_-.$".contains(character);
    if !name.is_empty() && name.len() <= NAME_LENGTH && name.chars().all(simple) { name.to_owned() } else { quoted(name) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lengths_are_exact() {
        use LengthUnit::{Micrometres, Nanometres};
        for (nm, um) in [
            (0, "0.000 \u{b5}m"),
            (-5, "-0.005 \u{b5}m"),
            (1000, "1.000 \u{b5}m"),
            (12345, "12.345 \u{b5}m"),
            (i64::MIN.into(), "-9223372036854775.808 \u{b5}m"),
            (i64::MAX.into(), "9223372036854775.807 \u{b5}m"),
        ] {
            assert_eq!(length_text(nm, Micrometres), um);
            assert_eq!(length_text(nm, Nanometres), format!("{nm} nm"));
        }
        assert_eq!(length_number(i128::MIN, Nanometres), i128::MIN.to_string());
    }

    #[test]
    fn hidden_characters_are_shown() {
        let shown = |text: &str| shown_text(text, |character| character != '\u{4e2d}');
        assert_eq!(shown("M1 'a' \"b\" \u{b5}\u{e9}"), "M1 'a' \"b\" \u{b5}\u{e9}");
        assert_eq!(shown("a\nb\tc"), "a\\nb\\tc");
        assert_eq!(shown("x\u{202e}y"), "x\\u{202e}y");
        assert_eq!(shown("a\\nb"), "a\\\\nb", "not the same as a line break");
        assert_eq!(shown("\u{4e2d}"), "\\u{4e2d}");
        assert_eq!(shown(&"\n".repeat(200)), "\\n".repeat(200));
        let cut = shown(&"\n".repeat(1_000_000));
        assert_eq!(cut, "\\n".repeat(200) + "\u{2026}");
        assert_eq!(shown(&("a".repeat(200) + "\u{2026}")), "a".repeat(200) + "\u{2026}", "a name that was cut before is not cut again");
        assert_eq!(with_glyphs("\"a\\nb\"\u{4e2d}", |character| character.is_ascii()), "\"a\\nb\"\\u{4e2d}");
    }

    #[test]
    fn long_and_odd_names_are_cut_and_quoted() {
        assert_eq!(
            (plain("M1_a-b.$"), plain("a/b"), plain(""), quoted("a\"\n")),
            ("M1_a-b.$".into(), "\"a/b\"".into(), "\"\"".into(), "\"a\\\"\\n\"".into())
        );
        assert_eq!(plain(&"x".repeat(200)).len(), 200);
        assert_eq!(plain(&"x".repeat(201)).chars().count(), 203);
        assert_eq!(shorten("\u{e9}\u{e9}", 1), "\u{e9}\u{2026}");
    }
}
