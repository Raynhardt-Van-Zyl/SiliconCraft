//! What a file says that the abstracts do not, or say in another way.

use std::collections::BTreeMap;

use super::shown;
use crate::UnsupportedRecord;

/// How many `LEF57_` and `LEF58_` properties are reported under their own name. A file can have any number of
/// names, and the report has to stay small.
const NAMED_PROPERTIES: usize = 64;

/// One kind of remark about the file. Each kind is counted instead of listed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Finding<'a> {
    /// A statement that has no place in the design, and the block it is in.
    NotKept {
        statement: &'static str,
        on: Option<&'static str>,
    },
    /// A property that carries the syntax of a later version. It can change what the block means.
    LaterSyntax {
        property: &'a str,
        on: &'static str,
    },
    /// The same, after the first [`NAMED_PROPERTIES`] names.
    OtherLaterSyntax {
        on: &'static str,
    },
    /// A geometry statement on a layer that the caller leaves out.
    LeftOut {
        layer: &'a str,
        on: &'static str,
    },
    NoVersion,
    NoDirection,
    NoGeometry,
    /// A `POLYGON` lost repeated points or zero-width spikes.
    Cleaned,
    /// An axis-parallel `POLYGON` that touches itself became rectangles.
    Split,
    /// An `ITERATE` statement became one shape for each copy.
    Copied,
}

struct Seen {
    line: u64,
    /// How many kinds were found before this one, for those that are first on the same line.
    order: usize,
    count: u64,
    first: String,
}

#[derive(Default)]
pub(super) struct Findings<'a> {
    seen: BTreeMap<Finding<'a>, Seen>,
    properties: usize,
}

impl<'a> Findings<'a> {
    /// Count one. `place` says where it is, and is only called for the first of a kind.
    pub(super) fn add(&mut self, finding: Finding<'a>, line: u64, place: impl FnOnce() -> String) {
        let mut finding = finding;
        if let Finding::LaterSyntax { on, .. } = finding
            && !self.seen.contains_key(&finding)
        {
            if self.properties < NAMED_PROPERTIES {
                self.properties += 1;
            } else {
                finding = Finding::OtherLaterSyntax { on };
            }
        }
        let order = self.seen.len();
        let seen = self.seen.entry(finding).or_insert_with(|| Seen { line, order, count: 0, first: place() });
        seen.count = seen.count.saturating_add(1);
    }

    /// Warnings and what was not kept, each by the line of the first one.
    pub(super) fn report(self) -> (Vec<String>, Vec<UnsupportedRecord>) {
        let mut found: Vec<_> = self.seen.into_iter().collect();
        found.sort_by_key(|(_, seen)| (seen.line, seen.order));
        let (mut warnings, mut unsupported) = (Vec::new(), Vec::new());
        for (finding, Seen { count, first, .. }) in found {
            let record = match finding {
                Finding::NotKept { statement, on: None } => Ok(statement.to_owned()),
                Finding::NotKept { statement, on: Some(on) } => Ok(format!("{statement} on {on}")),
                Finding::LaterSyntax { property, on } => Ok(format!("PROPERTY {} on {on}, which can change what the {on} means", shown(property))),
                Finding::OtherLaterSyntax { on } => Ok(format!("PROPERTY with more LEF57_ or LEF58_ names on {on}")),
                Finding::LeftOut { layer, on } => Ok(format!("geometry on layer {} in {on}", shown(layer))),
                Finding::NoVersion => Err("the file has no VERSION and was read as version 5.8"),
                Finding::NoDirection => Err("pins without a DIRECTION, which are read as INPUT"),
                Finding::NoGeometry => Err("pins without geometry on a layer that is kept"),
                Finding::Cleaned => Err("POLYGON statements that lost repeated points or zero-width spikes, with the same area"),
                Finding::Split => Err("POLYGON statements that touch themselves and became rectangles, with the same area"),
                Finding::Copied => Err("ITERATE statements that became separate shapes"),
            };
            match record {
                Ok(record) => unsupported.push(UnsupportedRecord { format: "LEF", record, count, location: first, preserved: false }),
                Err(warning) if finding == Finding::NoVersion => warnings.push(warning.to_owned()),
                Err(warning) => warnings.push(format!("{warning}: {count}, first {first}")),
            }
        }
        (warnings, unsupported)
    }
}
