use proptest::prelude::*;

use super::*;

fn header(divider: char, delimiter: char, bus: &str) -> Header {
    Header { divider, delimiter, bus_delimiters: bus.into(), ..Header::new("") }
}

#[test]
fn a_backslash_stands_before_each_character_without_a_role() -> Result<()> {
    let usual = header('/', ':', "[]");
    for (text, name) in [
        ("u1/n_2", "u1/n_2"),
        ("/u1/n", "/u1/n"),
        (r"a\/b", r"a\/b"),
        ("bus[3]", "bus[3]"),
        (r"bus\[3\]", r"bus\[3\]"),
        ("a-b", r"a\-b"),
        (r"a\-b", r"a\-b"),
        ("x1.n", r"x1\.n"),
        (r"a\:b", r"a\:b"),
        (r"a\\/b", r"a\\/b"),
        ("n$1", r"n\$1"),
        ("a*", r"a\*"),
        ("a<3>", r"a\<3\>"),
    ] {
        assert_eq!(canonical(text, &usual)?, name, "{text}");
        assert_eq!(canonical(name, &usual)?, name, "{name}");
    }
    let other = header('.', '|', "<>");
    assert_eq!(canonical("x1.a<3>", &other)?, "x1.a<3>");
    assert_eq!(canonical("a/b[3]", &other)?, r"a\/b\[3\]");
    Ok(())
}

#[test]
fn text_that_is_not_one_name_is_refused() {
    let usual = header('/', ':', "[]");
    for text in ["", "a:b", "a//b", r"a\\//b", r"a\", r"\a", r"a\_b", "a b", "a\tb", "é", r"\é", "a\u{7f}"] {
        assert!(matches!(canonical(text, &usual), Err(Refusal::Invalid { .. })), "{text:?}");
    }
    assert_eq!(canonical(&"a".repeat(4096), &usual).map(|name| name.len()), Ok(4096));
    for text in ["a".repeat(4097), "-".repeat(2049), "a".repeat(1 << 24)] {
        let refusal = canonical(&text, &usual).expect_err("too long").to_string();
        assert!(refusal.contains("the limit is 4096") && refusal.len() < 200, "{refusal}");
    }
}

/// The same character for the divider and the delimiter is fine, because the last one is the delimiter.
#[test]
fn roles_that_make_a_name_ambiguous_are_a_problem() {
    for (divider, delimiter, bus, fine) in [
        ('/', ':', "[]", true),
        ('.', '.', "<>", true),
        ('/', '|', ":", true),
        ('/', ':', "[", true),
        ('/', ':', ":", false),
        ('.', ':', ".", false),
        ('/', ':', "[>", false),
        ('/', ':', "", false),
        ('-', ':', "[]", false),
        ('/', '*', "[]", false),
    ] {
        assert_eq!(role_problem(&header(divider, delimiter, bus)).is_none(), fine, "{divider} {delimiter} {bus}");
    }
}

#[test]
fn a_name_has_levels_and_a_pin_follows_the_last_delimiter() {
    assert_eq!(levels(r"X1/a\/b/n\[1\]", '/'), ["X1", "a/b", "n[1]"]);
    assert_eq!(levels(r"X1/a\\", '/'), ["X1", r"a\"]);
    assert_eq!(levels("/a", '/'), ["", "a"]);
    assert_eq!(split_last("a:b:c", ':'), Some(("a:b", "c")));
    assert_eq!(split_last(r"a\:b:c\:d", ':'), Some((r"a\:b", r"c\:d")));
    assert_eq!(split_last(r"a\:b", ':'), None);
    assert_eq!(split_last(":", ':'), Some(("", "")));
}

#[test]
fn an_index_has_one_spelling() {
    assert_eq!(["0", "7", "18446744073709551615"].map(index), [Some(0), Some(7), Some(u64::MAX)]);
    for text in ["", "01", "00", "+1", "-1", "1.0", "18446744073709551616", "１"] {
        assert_eq!(index(text), None, "{text:?}");
    }
}

proptest! {
    /// The kept spelling is a fixed point, and it means the same literal characters as the text.
    #[test]
    fn the_kept_spelling_is_stable(text in r"[ -~]{0,12}", same: bool) {
        let header = header('/', if same { '/' } else { ':' }, "[]");
        if let Ok(name) = canonical(&text, &header) {
            prop_assert_eq!(&canonical(&name, &header)?, &name);
            prop_assert_eq!(levels(&name, '/'), levels(&text, '/'));
        }
    }
}
