//! What an import changed or could not keep.

use std::collections::BTreeMap;

use crate::UnsupportedRecord;

/// The longest part of a structure name that a report shows. A name can take a whole record, and every
/// kind of finding shows one. The byte offset still says where to look.
const SHOWN_NAME_BYTES: usize = 200;

/// One kind of remark about the stream. There is a fixed number of kinds, and each is counted
/// instead of listed, so the report stays small however large the stream is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Finding {
    /// A record, or part of one, without a native field.
    NotKept { record: &'static str, element: Option<&'static str> },
    /// A `BOUNDARY` lost repeated points or zero-width spikes.
    Cleaned,
    /// An axis-parallel `BOUNDARY` that touches itself became rectangles.
    Split,
    /// A `BOUNDARY` with sloped edges that touches itself became simple polygons.
    SplitSloped,
    /// A `BOX` became a rectangle.
    BoxAsRectangle,
}

struct Seen {
    count: u64,
    first: String,
}

#[derive(Default)]
pub(super) struct Findings {
    seen: BTreeMap<Finding, (u64, Seen)>,
}

impl Findings {
    pub(super) fn add(&mut self, finding: Finding, offset: u64, structure: Option<&str>) {
        let new = || {
            let first = match structure {
                None => format!("at byte {offset}"),
                Some(name) => match name.get(..SHOWN_NAME_BYTES) {
                    Some(shown) if shown.len() < name.len() => format!("at byte {offset} in structure {shown:?}..."),
                    _ => format!("at byte {offset} in structure {name:?}"),
                },
            };
            (offset, Seen { count: 0, first })
        };
        let (_, seen) = self.seen.entry(finding).or_insert_with(new);
        seen.count = seen.count.saturating_add(1);
    }

    /// Warnings and records that were not kept, each in the order they first occurred.
    pub(super) fn report(self) -> (Vec<String>, Vec<UnsupportedRecord>) {
        let mut found: Vec<_> = self.seen.into_iter().map(|(finding, (offset, seen))| (offset, finding, seen)).collect();
        found.sort_by_key(|&(offset, finding, _)| (offset, finding));
        let (mut warnings, mut unsupported) = (Vec::new(), Vec::new());
        for (_, finding, Seen { count, first }) in found {
            let mut warn = |what: &str| warnings.push(format!("{what}: {count}, first {first}"));
            match finding {
                Finding::NotKept { record, element } => unsupported.push(UnsupportedRecord {
                    format: "GDSII",
                    record: element.map_or_else(|| record.to_owned(), |element| format!("{record} on {element}")),
                    count,
                    location: first,
                    preserved: false,
                }),
                Finding::Cleaned => warn("BOUNDARY elements that lost repeated points or zero-width spikes, with the same area"),
                Finding::Split => warn("BOUNDARY elements that touch themselves and became rectangles, with the same area"),
                Finding::SplitSloped => {
                    warn("BOUNDARY elements with sloped edges that touch themselves and became simple polygons, with the same area")
                }
                Finding::BoxAsRectangle => warn("BOX elements that became rectangles, which an export writes as BOUNDARY elements"),
            }
        }
        (warnings, unsupported)
    }
}
