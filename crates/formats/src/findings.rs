//! What the import of a layout changed or could not keep.

use std::collections::BTreeMap;
use std::fmt::{self, Display};

use crate::UnsupportedRecord;

/// The longest part of a cell name that a report shows. A name can be very long, and every kind of finding
/// shows one. The byte offset still says where to look.
const SHOWN_NAME_BYTES: usize = 200;

/// Where something is in a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Place {
    pub(crate) byte: u64,
    /// The byte in the data that a compressed record at `byte` expands to, if it is in one.
    pub(crate) inside: Option<u64>,
}

impl From<u64> for Place {
    fn from(byte: u64) -> Self {
        Self { byte, inside: None }
    }
}

impl Display for Place {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.inside {
            Some(inside) => write!(f, "at byte {inside} of the data in the CBLOCK at byte {}", self.byte),
            None => write!(f, "at byte {}", self.byte),
        }
    }
}

/// One kind of remark about the file. Each format has a fixed number of kinds, and each is counted
/// instead of listed, so the report stays small however large the file is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Finding {
    /// A record, or part of one, without a native field.
    NotKept { record: &'static str, element: Option<&'static str> },
    /// Something that the design holds in another way, with the same geometry, and what that is.
    Changed(&'static str),
}

/// The start of a name, quoted, for a message.
pub(crate) fn shown(name: &str) -> String {
    match name.get(..SHOWN_NAME_BYTES) {
        Some(start) if start.len() < name.len() => format!("{start:?}..."),
        _ => format!("{name:?}"),
    }
}

struct Seen {
    first: Place,
    location: String,
    count: u64,
}

pub(crate) struct Findings {
    format: &'static str,
    seen: BTreeMap<Finding, Seen>,
}

impl Findings {
    pub(crate) fn new(format: &'static str) -> Self {
        Self { format, seen: BTreeMap::new() }
    }

    /// Count a remark. `within` says in which cell it is, if in any, and what the format calls a cell.
    pub(crate) fn add(&mut self, finding: Finding, place: impl Into<Place>, within: Option<&str>) {
        let seen = self.seen.entry(finding).or_insert_with(|| {
            let first = place.into();
            let location = within.map_or_else(|| first.to_string(), |within| format!("{first} in {within}"));
            Seen { first, location, count: 0 }
        });
        seen.count = seen.count.saturating_add(1);
    }

    /// Warnings and records that were not kept, each in the order they first occurred.
    pub(crate) fn report(self) -> (Vec<String>, Vec<UnsupportedRecord>) {
        let mut found: Vec<_> = self.seen.into_iter().collect();
        found.sort_by_key(|&(finding, Seen { first, .. })| (first, finding));
        let (mut warnings, mut unsupported) = (Vec::new(), Vec::new());
        for (finding, Seen { location, count, .. }) in found {
            match finding {
                Finding::NotKept { record, element } => unsupported.push(UnsupportedRecord {
                    format: self.format,
                    record: element.map_or_else(|| record.to_owned(), |element| format!("{record} on {element}")),
                    count,
                    location,
                    preserved: false,
                }),
                Finding::Changed(what) => warnings.push(format!("{what}: {count}, first {location}")),
            }
        }
        (warnings, unsupported)
    }
}
