use super::*;

/// A line, and the token or the fault on it.
type Entry = (u64, String);

/// The tokens of a text, up to the end or the first fault.
fn tokens(text: &[u8]) -> (Vec<Entry>, Option<Entry>) {
    let (mut scanner, mut found) = (Scanner::new(text), Vec::new());
    loop {
        match scanner.token() {
            Ok(Token::End) => return (found, None),
            Ok(token) => found.push((scanner.line(), token.to_string())),
            Err(fault) => return (found, Some((fault.line, fault.reason))),
        }
    }
}

fn words(text: &[u8]) -> Vec<Entry> {
    let (found, fault) = tokens(text);
    assert_eq!(fault, None, "{}", text.escape_ascii());
    found
}

fn fault(text: &[u8]) -> Entry {
    tokens(text).1.unwrap_or_else(|| panic!("{} was accepted", text.escape_ascii()))
}

#[test]
fn spaces_line_ends_and_comments_separate_words() {
    let expected = [(1, "\"RECT\""), (1, "\"0\""), (3, "\"1\""), (3, "\";\""), (5, "\"END\"")].map(|(line, word)| (line, word.to_owned()));
    assert_eq!(words(b"RECT\t0  # 1 ; \"\n\n1 ;\n#END \xff\n END#".strip_suffix(b"#").unwrap_or_default()), expected);
    assert_eq!(words(b"RECT 0 # 1 ;\r\n\r\n1 ;\r\n#END\r\n END\r\n"), expected);
    assert_eq!(words(b" \t\r\n # only a comment"), []);
}

#[test]
fn a_semicolon_may_follow_a_word_or_string_directly() {
    let shown = |text: &[u8]| words(text).into_iter().map(|(_, word)| word).collect::<Vec<_>>();
    assert_eq!(shown(b"1; \"a b\"; ; x;"), ["\"1\"", "\";\"", "the string \"a b\"", "\";\"", "\";\"", "\"x\"", "\";\""]);
    for (text, what) in [(&b"1 ;RECT"[..], "\";RECT\" has a semicolon"), (b"1;; 2", "\"1;\" has a semicolon"), (b"\"a\";b", "right after it")] {
        assert!(fault(text).1.contains(what), "{:?}", fault(text));
    }
}

#[test]
fn a_string_ends_at_a_quote_without_a_backslash() {
    let scan = |text: &'static [u8]| {
        let mut scanner = Scanner::new(text);
        (scanner.token(), scanner.token(), scanner.line())
    };
    assert_eq!(scan(b"\"a \\\" ; # END\n\r\xff\" x"), (Ok(Token::Text(b"a \\\" ; # END\n\r\xff")), Ok(Token::Word("x")), 2));
    assert_eq!(scan(b"\"\"").0, Ok(Token::Text(b"")));
    assert_eq!(scan(b"\"[]\"").1, Ok(Token::End));
    for open in [&b"\n\"abc"[..], b"\n\"abc\\\"", b"\n\""] {
        let (line, reason) = fault(open);
        assert!(line == 2 && reason.contains("without a closing quote"), "{reason}");
    }
    // One, three and five backslashes keep the quote in the string, however they are read. Two and four may not.
    for (count, ends) in [(1, true), (2, false), (3, true), (4, false), (5, true)] {
        let text = [&b"\"a"[..], &vec![b'\\'; count], b"\" \\\\ b\""].concat();
        assert_eq!(tokens(&text).1.is_none(), ends, "{count}");
        assert_eq!(tokens(&text).0.len(), usize::from(ends));
    }
    assert!(fault(b"\n\"a\\\\\"").1.contains("two backslashes before a quote"));
    assert!(fault(b"\"a\"b").1.contains("right after it"));
    assert!(fault(b"\"a\"# comment").1.contains("right after it"));
}

#[test]
fn characters_that_other_readers_split_or_skip_are_refused() {
    let cases: [(&[u8], &str); 6] = [
        (b"A#B", "\"A#B\" has a # in it"),
        (b"A\"B\"", "has a quote in it"),
        (b"caf\xc3\xa9", "has a character that is not printable ASCII in it"),
        (b"\xef\xbb\xbfVERSION", "not printable ASCII"),
        (b"A\x0cB", "not printable ASCII"),
        (b"A\0", "not printable ASCII"),
    ];
    for (text, expected) in cases {
        assert!(fault(text).1.contains(expected), "{:?}", fault(text));
    }
}

#[test]
fn a_carriage_return_without_a_line_feed_is_refused_outside_strings() {
    for text in [&b"\nA\rB"[..], b"\nA \r", b"\n# A\rB", b"\n# A\rB\r\n", b"\n# A\r", b"\n# A\r\r\nB"] {
        let (line, reason) = fault(text);
        assert!(line == 2 && reason.contains("carriage return"), "{}: {line} {reason}", text.escape_ascii());
    }
}

#[test]
fn long_words_and_strings_are_refused() {
    let longest = [&vec![b'a'; MAX_WORD][..], b";"].concat();
    assert_eq!(words(&longest).len(), 2);
    let (_, reason) = fault(&vec![b'a'; MAX_WORD + 1]);
    assert_eq!(reason, "a word of 2049 characters, and the longest name has 2048");
    let quoted = |length: usize| [&b"\""[..], &vec![b'a'; length], b"\""].concat();
    assert!(tokens(&quoted(MAX_TEXT)).1.is_none());
    let (_, reason) = fault(&quoted(MAX_TEXT + 1));
    assert!(reason.contains("without a closing quote") && reason.len() < 100, "{reason}");
    // A refusal shows only the start of a long word.
    let (_, reason) = fault(&[&vec![b'a'; 1000][..], b"\xff"].concat());
    assert!(reason.len() < 300, "{reason}");
}

#[test]
fn an_extension_ends_at_its_own_word() {
    let after = |text: &'static [u8]| {
        let mut scanner = Scanner::new(text);
        scanner.skip_extension().map(|()| (scanner.token(), scanner.line()))
    };
    let next = Ok((Ok(Token::Word("END")), 3));
    assert_eq!(after(b" \"tag ENDEXT\" MACRO A;b#c \xff\x01 XENDEXT ENDEXT; #ENDEXT\n\n ENDEXT END"), next);
    assert_eq!(after(b"\"a\"b \"c\n#ENDEXT \\\" d\"\nENDEXT END"), next);
    for text in [&b" a b"[..], b"", b"ENDEXTRA", b"\"ENDEXT", b"# ENDEXT"] {
        let reason = Scanner::new(text).skip_extension().map_err(|fault| fault.reason);
        assert_eq!(reason, Err("the extension has no ENDEXT, so the file may be cut off".into()), "{}", text.escape_ascii());
    }
    // This string is what a quote without its partner looks like.
    let reached = Scanner::new(b"\"tag\" 5\n\" x\nENDEXT END BEGINEXT \"tag\" ENDEXT").skip_extension();
    let reason = "the word ENDEXT inside a string of the extension, so it is not clear where the extension ends";
    assert_eq!(reached, Err(Fault { line: 2, reason: reason.into() }));
    assert!(Scanner::new(b"\"a\\\\\" ENDEXT").skip_extension().is_err_and(|fault| fault.reason.contains("two backslashes")));
    let nested = Scanner::new(b"\n BEGINEXT ENDEXT").skip_extension();
    assert_eq!(nested, Err(Fault { line: 2, reason: "a BEGINEXT inside an extension".into() }));
}
