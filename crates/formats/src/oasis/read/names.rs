//! The `CELLNAME` and `TEXTSTRING` tables: names by number.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::rc::Rc;

use siliconcraft_database::CellId;

use crate::Result;
use crate::findings::{Place, shown};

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
    pub(super) fn add(&mut self, name: &str, number: Option<u64>, place: Place) -> std::result::Result<(), String> {
        if *self.has_numbers.get_or_insert(number.is_some()) != number.is_some() {
            return Err("some records of this kind have a number and others do not".to_owned());
        }
        let number = number.unwrap_or(self.by_number.len() as u64);
        let entry = match self.by_number.entry(number) {
            Entry::Vacant(entry) => entry,
            Entry::Occupied(entry) if *entry.get().0 == *name => return Ok(()),
            Entry::Occupied(entry) => return Err(format!("the number {number} stands for {} and {}", shown(&entry.get().0), shown(name))),
        };
        let name: Rc<str> = name.into();
        if let Some(earlier) = self.numbers.get(&name) {
            return Err(format!("{} has the numbers {earlier} and {number}", shown(&name)));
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

/// The cells that placements name. A name can be very long, and a placement can use that of the last one again in two
/// bytes, so comparing names for each of them could take hours. Each number is looked up once, and so is each name that a
/// record has itself.
#[derive(Default)]
pub(super) struct Masters {
    by_number: BTreeMap<u64, CellId>,
    /// The last name that was not a number. Placements that use it again share its memory.
    last: Option<(Rc<str>, CellId)>,
}

impl Masters {
    pub(super) fn find(&mut self, name: &Name, look_up: impl FnOnce() -> Result<CellId>) -> Result<CellId> {
        let known = match (name, &self.last) {
            (Name::Number(number), _) => self.by_number.get(number).copied(),
            (Name::Text(text), Some((last, cell))) if Rc::ptr_eq(text, last) => Some(*cell),
            _ => None,
        };
        if let Some(cell) = known {
            return Ok(cell);
        }
        let cell = look_up()?;
        match name {
            Name::Number(number) => _ = self.by_number.insert(*number, cell),
            Name::Text(text) => self.last = Some((text.clone(), cell)),
        }
        Ok(cell)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Refusal;

    #[test]
    fn a_long_name_is_not_compared_again_for_each_placement() -> Result<()> {
        let mut masters = Masters::default();
        let never = || panic!("a second look");
        let (first, second) = (Name::Number(7), Name::Number(8));
        assert_eq!(masters.find(&first, || Ok(CellId(1)))?, CellId(1));
        assert_eq!(masters.find(&second, || Ok(CellId(2)))?, CellId(2));
        assert_eq!((masters.find(&first, never)?, masters.find(&second, never)?), (CellId(1), CellId(2)));
        let name = Name::Text("N".into());
        assert_eq!(masters.find(&name, || Ok(CellId(3)))?, CellId(3));
        assert_eq!((masters.find(&name.clone(), never)?, masters.find(&first, never)?), (CellId(3), CellId(1)));
        // A record with a name of its own, which has the bytes of the name in the file.
        assert_eq!(masters.find(&Name::Text("M".into()), || Ok(CellId(4)))?, CellId(4));
        assert_eq!(masters.find(&name, || Ok(CellId(3)))?, CellId(3));
        // Nothing is kept of a name without a cell.
        let missing = Name::Number(9);
        assert!(masters.find(&missing, || Err(Refusal::invalid("test", "no cell"))).is_err());
        assert_eq!(masters.find(&missing, || Ok(CellId(5)))?, CellId(5));
        Ok(())
    }

    #[test]
    fn a_name_and_a_number_belong_together() -> std::result::Result<(), String> {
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
