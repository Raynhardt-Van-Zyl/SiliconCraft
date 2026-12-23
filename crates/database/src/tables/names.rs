//! Finding objects by name without searching all of them or storing their names again.

use std::collections::BTreeSet;
use std::hash::{DefaultHasher, Hasher};

/// The identifiers of named objects, by a hash of the name. Different names can have the same hash,
/// so whoever looks up a name compares it with the name in the table.
#[derive(Clone, Default)]
pub(crate) struct Names(BTreeSet<(u64, u64)>);

fn hash(name: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    hasher.write(name.as_bytes());
    hasher.finish()
}

impl Names {
    pub(super) fn insert(&mut self, name: &str, id: u64) {
        self.0.insert((hash(name), id));
    }

    pub(super) fn remove(&mut self, name: &str, id: u64) {
        self.0.remove(&(hash(name), id));
    }

    /// The identifiers that may have this name: all that have it, and rarely another.
    pub(super) fn ids(&self, name: &str) -> impl Iterator<Item = u64> + '_ {
        let hash = hash(name);
        self.0.range((hash, 0)..=(hash, u64::MAX)).map(|&(_, id)| id)
    }
}

impl<'a> FromIterator<(&'a str, u64)> for Names {
    fn from_iter<I: IntoIterator<Item = (&'a str, u64)>>(named: I) -> Self {
        Self(named.into_iter().map(|(name, id)| (hash(name), id)).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    impl Names {
        /// Check that the index has these names and no others.
        pub(crate) fn assert_only(&self, named: Vec<(&str, u64)>) {
            for &(name, id) in &named {
                assert!(self.ids(name).any(|found| found == id), "{name:?} does not lead to {id}");
            }
            assert_eq!(self.0.len(), named.len());
        }
    }

    #[test]
    fn a_name_leads_to_every_object_that_has_it() {
        let mut names: Names = [("a", 1), ("b", 2), ("a", 3)].into_iter().collect();
        assert_eq!(names.ids("a").collect::<Vec<_>>(), [1, 3]);
        names.insert("b", u64::MAX);
        assert_eq!(names.ids("b").collect::<Vec<_>>(), [2, u64::MAX]);
        names.remove("a", 1);
        names.remove("b", 7);
        assert_eq!(names.ids("a").collect::<Vec<_>>(), [3]);
        assert_eq!(names.ids("b").count(), 2);
        assert_eq!(names.ids("c").count(), 0);
    }
}
