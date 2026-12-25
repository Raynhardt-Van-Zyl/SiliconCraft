//! All technology data here is made up. No number comes from a real process.

mod cells;
mod checker;
mod connect;
mod deck;
mod measuring;
mod names;
mod parameters;
mod properties;
mod refusals;
mod ring;
mod vias;

use siliconcraft_database::{Database, Geometry, ViewKind};
use siliconcraft_drc::{DrcReport, Engine, Status};
use siliconcraft_geometry::{Coord, Point, Rect};
use siliconcraft_pdk::{DesignRule, LayerId, Technology};

use crate::{GeneratedCell, Refusal, Result};

type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

const fn rect(x0: Coord, y0: Coord, x1: Coord, y1: Coord) -> Rect {
    Rect { min: Point { x: x0, y: y0 }, max: Point { x: x1, y: y1 } }
}

/// The shapes of a cell, which are all rectangles.
fn rectangles(cell: &GeneratedCell) -> Vec<(LayerId, Rect)> {
    cell.shapes
        .iter()
        .map(|(layer, geometry)| match geometry {
            Geometry::Rect(rect) => (*layer, *rect),
            other => panic!("{other:?} is not a rectangle"),
        })
        .collect()
}

/// What native DRC reports about these shapes in a cell of a design database.
fn drc(technology: &Technology, shapes: &[(LayerId, Rect)]) -> Result<DrcReport> {
    let mut database = Database::new()?;
    let library = database.create_library("generated")?;
    let cell = database.create_cell(library, "cell")?;
    let view = database.add_view(cell, ViewKind::Layout)?;
    for &(layer, rect) in shapes {
        database.insert_shape(view, layer, Geometry::Rect(rect))?;
    }
    siliconcraft_drc::run(&database, view, technology, Engine::Native)
}

/// Everything that the independent checker or native DRC has against a set of shapes. DRC has to check every rule
/// but density and the ones that the package only describes, so a rule that it leaves out is a fault as well.
fn faults(technology: &Technology, shapes: &[(LayerId, Rect)]) -> Vec<String> {
    let mut faults = checker::faults(technology, shapes);
    let report = match drc(technology, shapes) {
        Ok(report) => report,
        Err(refusal) => return vec![refusal.to_string()],
    };
    faults.extend(report.violations.iter().map(|violation| format!("DRC {}: {}", violation.rule_id, violation.message)));
    let checkable = technology.rules.iter().filter(|rule| !matches!(rule.rule, DesignRule::Density { .. } | DesignRule::Unsupported { .. }));
    let checkable: Vec<_> = checkable.map(|rule| &rule.id).collect();
    if report.coverage.checked.iter().ne(checkable.iter().copied()) {
        faults.push(format!("DRC checks {:?} and not {checkable:?}", report.coverage.checked));
    }
    let expected = if checkable.is_empty() { Status::NotVerified } else { Status::PassedCoveredRules };
    if faults.is_empty() && report.status() != expected {
        faults.push(format!("DRC says {:?}", report.status()));
    }
    faults
}

fn on_layer(cell: &GeneratedCell, layer: LayerId) -> Vec<Rect> {
    rectangles(cell).into_iter().filter(|(id, _)| *id == layer).map(|(_, rect)| rect).collect()
}

/// The reason of an `Unsupported` refusal. Anything else fails the test.
#[track_caller]
fn unsupported<T>(result: Result<T>) -> String {
    match result {
        Err(Refusal::Unsupported { reason, .. }) => reason,
        Err(other) => panic!("expected Unsupported, got {other:?}"),
        Ok(_) => panic!("expected Unsupported, got a result"),
    }
}

/// The reason of an `Invalid` refusal. Anything else fails the test.
#[track_caller]
fn invalid<T>(result: Result<T>) -> String {
    match result {
        Err(Refusal::Invalid { reason, .. }) => reason,
        Err(other) => panic!("expected Invalid, got {other:?}"),
        Ok(_) => panic!("expected Invalid, got a result"),
    }
}
