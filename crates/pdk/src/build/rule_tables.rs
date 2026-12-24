//! The design rules of a PDK: tables in Markdown with an ID, a sentence and a value, and the settings of its rule deck, a
//! JSON file with the limits by name.

use std::collections::BTreeMap;
use std::fmt;

use serde::Deserialize;
use serde::de::{DeserializeSeed, Deserializer, MapAccess, Visitor};
use serde_json::value::RawValue;

use super::{ByName, WHAT};
use crate::{Refusal, Result};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct TableRule {
    pub(super) id: String,
    /// With single blanks, and without the number of its section and its own ID at the start.
    pub(super) sentence: String,
    pub(super) value: String,
}

/// The rules of every table in a Markdown file, in its order.
pub(super) fn read_rule_table(text: &str) -> Result<Vec<TableRule>> {
    let mut rules = Vec::new();
    // Rows of the current table so far, with its header and the line below that.
    let mut rows = 0_u8;
    for (line, number) in text.lines().zip(1_usize..) {
        let refuse = |reason: &str| Refusal::invalid(WHAT, format!("line {number}: {reason}"));
        let line = line.trim();
        let Some(row) = line.strip_prefix('|') else {
            if rows > 0 && !line.is_empty() {
                return Err(refuse("a row of a table has to start with |"));
            }
            rows = 0;
            continue;
        };
        let cells: Vec<_> = row.strip_suffix('|').unwrap_or(row).split('|').map(str::trim).collect();
        let [id, sentence, value] = cells.as_slice() else {
            return Err(refuse(&format!("a row with {} cells instead of 3", cells.len())));
        };
        match rows {
            0 if *id == "Rule" => rows = 1,
            0 => return Err(refuse("a table has to start with a header Rule, Description and Value")),
            1 if cells.iter().all(|cell| cell.contains('-') && cell.bytes().all(|byte| byte == b'-')) => rows = 2,
            1 => return Err(refuse("a header needs a line of dashes below it")),
            _ if id.is_empty() || sentence.is_empty() || value.is_empty() => return Err(refuse("a row with an empty cell")),
            _ => rules.push(TableRule { id: (*id).to_owned(), sentence: plain_sentence(id, sentence), value: (*value).to_owned() }),
        }
    }
    if rules.is_empty() { Err(Refusal::invalid(WHAT, "it has no table of rules")) } else { Ok(rules) }
}

/// A sentence can start with `5.1. NW.b`. The ID there may be shorter than the one of the row.
fn plain_sentence(id: &str, sentence: &str) -> String {
    let words: Vec<_> = sentence.split_whitespace().collect();
    let is_section = |word: &str| word.ends_with('.') && word.bytes().all(|byte| byte.is_ascii_digit() || byte == b'.');
    let is_id = |word: &str| id.get(..word.len()).is_some_and(|start| start.eq_ignore_ascii_case(word));
    match words.as_slice() {
        [section, repeated, rest @ ..] if is_section(section) && is_id(repeated) && !rest.is_empty() => rest.join(" "),
        words => words.join(" "),
    }
}

/// The settings below `drc_rules`, each as its exact text. A text is without its quotes.
pub(super) fn read_values(text: &str) -> Result<ByName<String>> {
    #[derive(Deserialize)]
    struct Settings<'a> {
        #[serde(borrow)]
        drc_rules: &'a RawValue,
    }

    let invalid = |error: serde_json::Error| Refusal::invalid(WHAT, error.to_string());
    let settings: Settings<'_> = serde_json::from_str(text).map_err(invalid)?;
    let values = OnceEach.deserialize(&mut serde_json::Deserializer::from_str(settings.drc_rules.get())).map_err(invalid)?;
    values
        .into_iter()
        .map(|(key, value)| {
            let value = value.get();
            match value.bytes().next() {
                Some(b'"') => serde_json::from_str(value).map(|value| (key, value)).map_err(invalid),
                Some(b'-' | b'0'..=b'9') => Ok((key, value.to_owned())),
                _ => Err(Refusal::invalid(WHAT, format!("the setting {key:?} is neither a number nor a text"))),
            }
        })
        .collect()
}

/// An object whose keys are all different. The usual reading into a map keeps the last of two equal keys and says nothing.
struct OnceEach;

impl<'de> DeserializeSeed<'de> for OnceEach {
    type Value = BTreeMap<String, Box<RawValue>>;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> std::result::Result<Self::Value, D::Error> {
        deserializer.deserialize_map(self)
    }
}

impl<'de> Visitor<'de> for OnceEach {
    type Value = BTreeMap<String, Box<RawValue>>;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("an object with settings")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> std::result::Result<Self::Value, A::Error> {
        let mut values = BTreeMap::new();
        while let Some((key, value)) = map.next_entry::<String, Box<RawValue>>()? {
            if values.contains_key(&key) {
                return Err(serde::de::Error::custom(format!("the setting {key:?} is there twice")));
            }
            values.insert(key, value);
        }
        Ok(values)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADER: &str = "| Rule | Description | Value |\n|---|----|--|\n";

    fn refused<T: fmt::Debug>(result: Result<T>) -> String {
        match result {
            Err(Refusal::Invalid { reason, .. }) => reason,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn reads_the_rows_of_every_table() {
        let text = format!(
            "# Title\n\nSome words\n\n{HEADER}|A.a  |5.1.  A.a Min.  width |0.12 |\n| B.f_M2|7.4. b.f Cover   |0 |\n\n## More\n\n|Rule |Description|Value \n|---|---|---\n| A.b1|No section |-\n|A.c|5.1. A.d Other|1|\n"
        );
        let rules = read_rule_table(&text).expect("rules");
        let rows: Vec<_> = rules.iter().map(|rule| (rule.id.as_str(), rule.sentence.as_str(), rule.value.as_str())).collect();
        let expected = [("A.a", "Min. width", "0.12"), ("B.f_M2", "Cover", "0"), ("A.b1", "No section", "-"), ("A.c", "5.1. A.d Other", "1")];
        assert_eq!(rows, expected);
    }

    #[test]
    fn refuses_a_table_of_another_form() {
        for (body, reason) in [
            (format!("{HEADER}|A.a|text|1|2|\n"), "line 3: a row with 4 cells instead of 3"),
            (format!("{HEADER}|A.a|a \\| b|1|\n"), "4 cells"),
            (format!("{HEADER}|A.a|text|\n"), "2 cells"),
            (format!("{HEADER}|A.a|text\n"), "2 cells"),
            (format!("{HEADER}|A.a|text|1|\nA.b | text | 1\n"), "line 4: a row of a table has to start with |"),
            (format!("{HEADER}|A.a||1|\n"), "an empty cell"),
            ("|A.a|text|1|\n".to_owned(), "line 1: a table has to start with a header"),
            ("|Rule|Description|Value|\n|A.a|text|1|\n".to_owned(), "line 2: a header needs a line of dashes"),
            (HEADER.to_owned(), "no table of rules"),
            ("words\n".to_owned(), "no table of rules"),
        ] {
            let found = refused(read_rule_table(&body));
            assert!(found.contains(reason), "{body}: {found}");
        }
    }

    #[test]
    fn values_keep_their_exact_text() {
        let text = r#"{"other": [1, {"a": 2}], "drc_rules": {"a": 0.12, "b": 0.1200000000000000001, "c": "No \"value\"", "d": 5, "e": -1e3}}"#;
        let values = read_values(text).expect("values");
        let expected = [("a", "0.12"), ("b", "0.1200000000000000001"), ("c", "No \"value\""), ("d", "5"), ("e", "-1e3")];
        assert_eq!(values, expected.map(|(key, value)| (key.to_owned(), value.to_owned())).into());
    }

    #[test]
    fn refuses_settings_that_are_not_clear() {
        for (text, reason) in [
            (r#"{"drc_rules": {"a": 1, "b": 2, "a": 1}}"#, "the setting \"a\" is there twice"),
            (r#"{"drc_rules": {"a": 1}, "drc_rules": {}}"#, "duplicate field `drc_rules`"),
            (r#"{"drc_rules": {"a": [1]}}"#, "the setting \"a\" is neither a number nor a text"),
            (r#"{"drc_rules": {"a": null}}"#, "neither a number nor a text"),
            (r#"{"drc_rules": [1]}"#, "an object with settings"),
            (r#"{"rules": {}}"#, "missing field `drc_rules`"),
            (r#"{"drc_rules": {"a": 1}} x"#, "trailing characters"),
            ("", "EOF"),
        ] {
            let found = refused(read_values(text));
            assert!(found.contains(reason), "{text}: {found}");
        }
        assert!(refused(read_values(&format!("{{\"drc_rules\": {{\"a\": {}", "[".repeat(100_000)))).contains("EOF"));
    }
}
