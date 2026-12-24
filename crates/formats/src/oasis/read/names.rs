//! The `CELLNAME` and `TEXTSTRING` tables: names by number.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::rc::Rc;

use crate::findings::Place;

/// How a record names a cell or a string. The table can come later in the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Name {
    Number(u64),
    Text(Rc<str>),
}

#[derive(Default)]
pub(super) struct Table {
    by_number: BTreeMap<u64, (Rc<str>, Place)>,
    numbers: BTreeMap<Rc<str>, u64>,
    /// Whether the records have their number. A file may use only one of the two forms.
    has_numbers: Option<bool>,
}

impl Table {
    /// Add a record, with its number if it has one. Without numbers, the records count from 0.
    pub(super) fn add(&mut self, name: &str, number: Option<u64>, place: Place) -> Result<(), String> {
        if *self.has_numbers.get_or_insert(number.is_some()) != number.is_some() {
            return Err("some records of this kind have a number and others do not".to_owned());
        }
        let number = number.unwrap_or(self.by_number.len() as u64);
        let entry = match self.by_number.entry(number) {
            Entry::Vacant(entry) => entry,
            Entry::Occupied(entry) if *entry.get().0 == *name => return Ok(()),
            Entry::Occupied(entry) => return Err(format!("the number {number} stands for {:?} and {name:?}", entry.get().0)),
        };
        let name: Rc<str> = name.into();
        if let Some(earlier) = self.numbers.get(&name) {
            return Err(format!("{name:?} has the numbers {earlier} and {number}"));
        }
        self.numbers.insert(name.clone(), number);
        entry.insert((name, place));
        Ok(())
    }

    pub(super) fn get(&self, name: &Name) -> Option<Rc<str>> {
        match name {
            Name::Number(number) => self.by_number.get(number).map(|(name, _)| name.clone()),
            Name::Text(text) => Some(text.clone()),
        }
    }

    /// The number, the name and the place of each record.
    pub(super) fn records(&self) -> impl Iterator<Item = (&u64, &str, Place)> {
        self.by_number.iter().map(|(number, (name, place))| (number, &**name, *place))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_and_a_number_belong_together() -> Result<(), String> {
        let place = Place::from(0);
        let mut table = Table::default();
        table.add("A", None, place)?;
        table.add("B", None, place)?;
        assert_eq!(table.records().collect::<Vec<_>>(), [(&0, "A", place), (&1, "B", place)]);
        assert!(table.add("A", None, place).unwrap_err().contains("0 and 2"));
        assert!(table.add("C", Some(2), place).is_err());

        let mut table = Table::default();
        table.add("A", Some(7), place)?;
        table.add("A", Some(7), place)?;
        assert!(table.add("A", Some(8), place).unwrap_err().contains("7 and 8"));
        assert!(table.add("B", Some(7), place).unwrap_err().contains("\"A\" and \"B\""));
        assert!(table.add("C", None, place).is_err());
        assert_eq!(table.get(&Name::Number(7)).as_deref(), Some("A"));
        assert_eq!(table.get(&Name::Number(8)), None);
        assert_eq!(table.get(&Name::Text("Z".into())).as_deref(), Some("Z"));
        Ok(())
    }
}
