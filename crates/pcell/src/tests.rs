//! All technology data here is made up. No number comes from a real process.

mod cells;
mod checker;
mod connect;
mod deck;
mod measuring;
mod parameters;
mod properties;
mod refusals;
mod ring;
mod vias;

use siliconcraft_database::Geometry;
use siliconcraft_geometry::{Coord, Point, Rect};
use siliconcraft_pdk::LayerId;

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
