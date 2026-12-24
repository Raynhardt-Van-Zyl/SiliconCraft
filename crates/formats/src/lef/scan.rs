//! Words, strings and semicolons, with the line that each one starts on.

use std::fmt;

use super::shown;

/// The longest word, which is the longest name the format allows.
pub(super) const MAX_WORD: usize = 2048;
pub(super) const MAX_TEXT: usize = 1 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Token<'a> {
    Word(&'a str),
    /// What is between two quotes, escapes included.
    Text(&'a [u8]),
    Semicolon,
    /// The end of the file.
    End,
}

impl fmt::Display for Token<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Word(word) => write!(f, "{}", shown(word)),
            Self::Text(text) => write!(f, "the string {}", shown(&String::from_utf8_lossy(text.get(..MAX_WORD).unwrap_or(text)))),
            Self::Semicolon => f.write_str("\";\""),
            Self::End => f.write_str("the end of the file"),
        }
    }
}

/// What is wrong with the text itself, and where.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Fault {
    pub(super) line: u64,
    pub(super) reason: String,
}

fn is_space(byte: &u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\r' | b'\n')
}

/// Splits the text of a file. Spaces, tabs, CR LF and LF separate words. `#` at the start of a word starts
/// a comment that runs to the end of the line.
pub(super) struct Scanner<'a> {
    text: &'a [u8],
    at: usize,
    /// The line at `at`, from 1.
    current: u64,
    /// The line of the last token.
    line: u64,
    /// Whether a semicolon was attached to the last word. It is the next token.
    semicolon: bool,
}

impl<'a> Scanner<'a> {
    pub(super) fn new(text: &'a [u8]) -> Self {
        Self { text, at: 0, current: 1, line: 1, semicolon: false }
    }

    /// The line that the last token starts on.
    pub(super) fn line(&self) -> u64 {
        self.line
    }

    pub(super) fn token(&mut self) -> Result<Token<'a>, Fault> {
        if std::mem::take(&mut self.semicolon) {
            return Ok(Token::Semicolon);
        }
        self.skip_space()?;
        self.line = self.current;
        match self.text.get(self.at) {
            None => Ok(Token::End),
            Some(b'"') => self.string(),
            Some(_) => self.word(),
        }
    }

    /// Go to the end of an extension: past the word `ENDEXT`. What is before it can be anything, except
    /// for another `BEGINEXT`, and for a string with the word `ENDEXT` in it. That is what a quote without
    /// its partner looks like, and the string would take the cells after the extension with it.
    pub(super) fn skip_extension(&mut self) -> Result<(), Fault> {
        let start = self.line;
        let endless = || Fault { line: start, reason: "the extension has no ENDEXT, so the file may be cut off".into() };
        loop {
            self.skip_space()?;
            self.line = self.current;
            if self.text.get(self.at) == Some(&b'"') {
                let end = self.closing_quote(self.text.len())?.ok_or_else(endless)?;
                let mut words = self.text.get(self.at + 1..end).unwrap_or_default().split(is_space);
                // These two are attached to the quotes, so they are not `ENDEXT` either way.
                words.next();
                words.next_back();
                if words.any(|word| word == b"ENDEXT") {
                    return Err(self.fault("the word ENDEXT inside a string of the extension, so it is not clear where the extension ends"));
                }
                self.pass(end + 1);
                continue;
            }
            match self.to_space() {
                [] => return Err(endless()),
                b"ENDEXT" => {
                    self.at += b"ENDEXT".len();
                    return Ok(());
                }
                b"BEGINEXT" => return Err(self.fault("a BEGINEXT inside an extension")),
                word => self.at += word.len(),
            }
        }
    }

    fn fault(&self, reason: impl Into<String>) -> Fault {
        Fault { line: self.line, reason: reason.into() }
    }

    /// Go on to `end`, counting lines.
    fn pass(&mut self, end: usize) {
        let passed = self.text.get(self.at..end).unwrap_or_default();
        self.current += passed.iter().filter(|&&byte| byte == b'\n').count() as u64;
        self.at = end;
    }

    /// The bytes from here to the next space or the end of the file.
    fn to_space(&self) -> &'a [u8] {
        let rest = self.text.get(self.at..).unwrap_or_default();
        let end = rest.iter().position(is_space).unwrap_or(rest.len());
        rest.get(..end).unwrap_or_default()
    }

    fn skip_space(&mut self) -> Result<(), Fault> {
        // In a file with old line ends, a comment on the first line would hide everything after it.
        let lone_return = |line| Fault { line, reason: "a carriage return without a line feed after it".into() };
        while let Some(&byte) = self.text.get(self.at) {
            match byte {
                b' ' | b'\t' => self.at += 1,
                b'\n' => {
                    self.at += 1;
                    self.current += 1;
                }
                b'\r' if self.text.get(self.at + 1) == Some(&b'\n') => self.at += 1,
                b'\r' => return Err(lone_return(self.current)),
                b'#' => {
                    let rest = self.text.get(self.at..).unwrap_or_default();
                    let line = rest.iter().position(|&byte| byte == b'\n').map_or(rest, |end| &rest[..end]);
                    let ends = line.len() < rest.len();
                    if line.iter().position(|&byte| byte == b'\r').is_some_and(|at| !ends || at + 1 < line.len()) {
                        return Err(lone_return(self.current));
                    }
                    self.at += line.len();
                }
                _ => break,
            }
        }
        Ok(())
    }

    fn word(&mut self) -> Result<Token<'a>, Fault> {
        let whole = self.to_space();
        self.at += whole.len();
        let word = whole.strip_suffix(b";").unwrap_or(whole);
        if word.is_empty() {
            return Ok(Token::Semicolon);
        }
        self.semicolon = word.len() < whole.len();
        if word.len() > MAX_WORD {
            return Err(self.fault(format!("a word of {} characters, and the longest name has {MAX_WORD}", word.len())));
        }
        if let Some(&byte) = word.iter().find(|&&byte| !byte.is_ascii_graphic() || matches!(byte, b';' | b'#' | b'"')) {
            let what = match byte {
                b';' => "a semicolon",
                b'#' => "a #",
                b'"' => "a quote",
                _ => "a character that is not printable ASCII",
            };
            return Err(self.fault(format!("the word {} has {what} in it", shown(&String::from_utf8_lossy(word)))));
        }
        std::str::from_utf8(word).map(Token::Word).map_err(|error| self.fault(error.to_string()))
    }

    /// Where the string that starts here ends: at the next quote without a backslash before it. An even number
    /// of them is refused: they could escape each other or the quote.
    fn closing_quote(&self, limit: usize) -> Result<Option<usize>, Fault> {
        let first = self.at + 1;
        let text = self.text.get(first..).unwrap_or_default();
        let text = text.get(..limit.saturating_add(1)).unwrap_or(text);
        let mut backslashes = 0;
        for (index, byte) in text.iter().enumerate() {
            match byte {
                b'\\' => {
                    backslashes += 1;
                    continue;
                }
                b'"' if backslashes == 0 => return Ok(Some(first + index)),
                b'"' if backslashes % 2 == 0 => {
                    return Err(self.fault("a string with two backslashes before a quote, so it is not clear whether the string ends there"));
                }
                _ => {}
            }
            backslashes = 0;
        }
        Ok(None)
    }

    fn string(&mut self) -> Result<Token<'a>, Fault> {
        let Some(end) = self.closing_quote(MAX_TEXT)? else {
            return Err(self.fault(format!("a string without a closing quote in its first {MAX_TEXT} bytes")));
        };
        let text = self.text.get(self.at + 1..end).unwrap_or_default();
        self.pass(end + 1);
        self.semicolon = match self.to_space() {
            [] => false,
            b";" => true,
            _ => return Err(self.fault("a string with something other than a space or a semicolon right after it")),
        };
        self.at += usize::from(self.semicolon);
        Ok(Token::Text(text))
    }
}

#[cfg(test)]
mod tests;
