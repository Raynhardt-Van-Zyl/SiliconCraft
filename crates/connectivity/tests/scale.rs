//! How long extraction takes on large layouts, with and without sloped edges.
//!
//! The ignored tests print times. Run them in one thread and by hand:
//!
//! ```sh
//! SCALE=1000000 cargo test --profile ci -p siliconcraft-connectivity --test scale -- --ignored --nocapture --test-threads 1
//! ```

use std::time::Instant;

use siliconcraft_connectivity::{Connectivity, Separation, extract, extract_separated};
use siliconcraft_database::{Database, Geometry, Result, ViewId, ViewKind};
use siliconcraft_geometry::{Point, Polygon, Rect};
use siliconcraft_pdk::{GdsLayer, LayerDef, LayerId, LayerPurpose, PdkLock, Qualification, Technology, ViaDef};

const LOWER: LayerId = LayerId(1);
const CUT: LayerId = LayerId(2);
const UPPER: LayerId = LayerId(3);
const PIN: LayerId = LayerId(4);

fn scale(otherwise: i64) -> i64 {
    std::env::var("SCALE").ok().and_then(|text| text.parse().ok()).unwrap_or(otherwise)
}

/// Run a step and print how long it took.
fn timed<T>(what: &str, step: impl FnOnce() -> Result<T>) -> Result<T> {
    let start = Instant::now();
    let result = step();
    let time = start.elapsed().as_secs_f64() * 1e3;
    match &result {
        Ok(_) => println!("{time:>9.1} ms  {what}"),
        Err(refusal) => println!("{time:>9.1} ms  {what}: {refusal}"),
    }
    result
}

fn technology() -> Technology {
    let layer = |id: LayerId, purpose, conducting, conductor| LayerDef {
        id,
        name: format!("layer{}", id.0),
        gds: GdsLayer { layer: id.0 as u16, datatype: 0 },
        purpose,
        conducting,
        conductor,
    };
    Technology {
        name: "synthetic".into(),
        process: "Synthetic process".into(),
        lock: PdkLock { name: "synthetic".into(), version: "1".into(), sha256: "0".repeat(64) },
        qualification: Qualification::Experimental,
        grid: 1,
        layers: vec![
            layer(LOWER, LayerPurpose::Drawing, true, None),
            layer(CUT, LayerPurpose::Drawing, false, None),
            layer(UPPER, LayerPurpose::Drawing, true, None),
            layer(PIN, LayerPurpose::Pin, false, Some(LOWER)),
        ],
        vias: vec![ViaDef { name: "via".into(), bottom: LOWER, cut: CUT, top: UPPER, cut_size: 1, cut_spacing: 1 }],
        rules: Vec::new(),
        devices: Vec::new(),
        corners: Vec::new(),
    }
}

fn p(x: i64, y: i64) -> Point {
    Point { x, y }
}

fn rect(left: i64, bottom: i64, right: i64, top: i64) -> Geometry {
    Geometry::Rect(Rect { min: p(left, bottom), max: p(right, top) })
}

fn polygon<const N: usize>(points: [(i64, i64); N]) -> Geometry {
    Geometry::Polygon(Polygon { points: points.map(|(x, y)| p(x, y)).to_vec() })
}

fn layout(shapes: impl IntoIterator<Item = (LayerId, Geometry)>) -> Result<(Database, ViewId)> {
    let mut database = Database::new()?;
    let library = database.create_library("lib")?;
    let cell = database.create_cell(library, "top")?;
    let view = database.add_view(cell, ViewKind::Layout)?;
    for (layer, geometry) in shapes {
        database.insert_shape(view, layer, geometry)?;
    }
    Ok((database, view))
}

fn named(database: &mut Database, view: ViewId, layer: LayerId, at: Point, text: &str) -> Result<()> {
    database.insert_shape(view, layer, Geometry::Label { at, text: text.into() }).map(|_| ())
}

fn report(found: &Connectivity) {
    println!(
        "              {} nets, {} dangling cuts, {} uncovered pins, {} labels on no net",
        found.nets().len(),
        found.dangling_cuts().len(),
        found.uncovered_pins().len(),
        found.unattached_labels().len()
    );
}

/// Tiles of two crossing wires with two vias, a bent polygon and a pin: 10 of the pieces that extraction counts.
#[test]
#[ignore = "prints times"]
fn axis_parallel_wires_cuts_polygons_and_pins() -> Result<()> {
    let side = (scale(1_000_000) / 10).isqrt().max(1);
    let tiles = (0..side).flat_map(|row| (0..side).map(move |column| (100 * column, 100 * row)));
    let shapes = tiles.flat_map(|(x, y)| {
        [
            (LOWER, rect(x, y, x + 100, y + 20)),
            (UPPER, rect(x, y, x + 20, y + 90)),
            (CUT, rect(x + 5, y + 5, x + 15, y + 15)),
            (CUT, rect(x + 5, y + 65, x + 15, y + 75)),
            (LOWER, polygon([(x, y + 60), (x + 60, y + 60), (x + 60, y + 70), (x + 30, y + 70), (x + 30, y + 80), (x, y + 80)])),
            (PIN, rect(x + 40, y + 2, x + 90, y + 18)),
        ]
    });
    let (mut database, view) = layout(shapes)?;
    named(&mut database, view, LOWER, p(1, 1), "a")?;
    named(&mut database, view, UPPER, p(100 * (side - 1) + 1, 100 * (side - 1) + 1), "b")?;
    named(&mut database, view, UPPER, p(1, 100 * (side - 1) + 1), "c")?;
    let technology = technology();
    let found = timed("extract", || extract(&database, view, &technology))?;
    report(&found);
    timed("shorts", || found.shorts())?;
    timed("a net at 100000 points", || {
        (0..100_000).try_fold(0, |sum, at| Ok(sum + found.nets_at(LOWER, p(7 * at % (100 * side), 13 * at % (100 * side)))?.len()))
    })?;
    timed("100000 unit squares", || {
        (0..100_000).try_fold(0, |sum, at| Ok(sum + found.net_on_square(LOWER, p(7 * at % (100 * side), 13 * at % (100 * side)))?.unwrap_or(1)))
    })?;
    let separations = [Separation { conductor: LOWER, by: UPPER }];
    report(&timed("extract with the lower wires cut", || extract_separated(&database, view, &technology, &separations))?);
    Ok(())
}

/// Wires at 45 degrees side by side, from one end of the layout to the other. The box of each covers almost all others.
#[test]
#[ignore = "prints times"]
fn parallel_wires_at_45_degrees() -> Result<()> {
    let count = scale(100_000);
    let wires = (0..count).map(|wire| {
        let (x, length) = (40 * wire, 20 * count);
        (LOWER, polygon([(x, 0), (x + 20, 0), (x + 20 + length, length), (x + length, length)]))
    });
    let (mut database, view) = layout(wires)?;
    named(&mut database, view, LOWER, p(1, 0), "a")?;
    let technology = technology();
    let found = timed("extract", || extract(&database, view, &technology))?;
    report(&found);
    timed("a net at 100000 points", || (0..100_000).try_fold(0, |sum, at| Ok(sum + found.nets_at(LOWER, p(41 * at, at))?.len())))?;
    timed("100000 unit squares", || (0..100_000).try_fold(0, |sum, at| Ok(sum + found.net_on_square(LOWER, p(41 * at, at))?.unwrap_or(1))))?;
    Ok(())
}

/// Wires at 26.6 degrees, which is neither of the directions that the index of slabs knows.
#[test]
#[ignore = "prints times"]
fn a_bus_at_26_degrees() -> Result<()> {
    let (most, technology) = (scale(100_000), technology());
    for count in [most / 100, most / 30, most / 10, most / 3, most] {
        let wires = (0..count).map(|wire| {
            let (x, length) = (60 * wire, 20 * count);
            (LOWER, polygon([(x, 0), (x + 20, 0), (x + 20 + 2 * length, length), (x + 2 * length, length)]))
        });
        let (database, view) = layout(wires)?;
        let _ = timed(&format!("extract {count} wires"), || extract(&database, view, &technology));
    }
    Ok(())
}

/// Points on a circle around a centre, counter-clockwise. Neighbours are at least 2 nm apart in one direction.
fn circle(centre: i64, radius: i64, corners: i64) -> Vec<Point> {
    let angle = |at: i64| std::f64::consts::TAU * at as f64 / corners as f64;
    let around = |value: f64| centre + (radius as f64 * value).round() as i64;
    (0..corners).map(|at| p(around(angle(at).cos()), around(angle(at).sin()))).collect()
}

/// A disc with many corners, and as many squares with a corner over its edge.
#[test]
#[ignore = "prints times"]
fn a_round_plate_with_many_corners() -> Result<()> {
    let corners = scale(100_000);
    let radius = 1000 * corners;
    let disc = circle(0, radius, corners);
    let squares = disc.iter().map(|at| (LOWER, rect(at.x - 5, at.y - 5, at.x + 5, at.y + 5))).collect::<Vec<_>>();
    let (mut database, view) = layout(std::iter::once((LOWER, Geometry::Polygon(Polygon { points: disc }))).chain(squares))?;
    named(&mut database, view, LOWER, p(0, 0), "a")?;
    named(&mut database, view, LOWER, p(radius, 0), "b")?;
    let technology = technology();
    let found = timed("extract", || extract(&database, view, &technology))?;
    report(&found);
    timed("shorts", || found.shorts())?;
    Ok(())
}

/// A pin over a plate with a round cutout, which another plate fills or not.
#[test]
#[ignore = "prints times"]
fn a_pin_over_a_round_cutout() -> Result<()> {
    let corners = scale(10_000);
    let (radius, edge) = (1000 * corners, 1200 * corners);
    let hole = circle(0, radius, corners);
    // The plate is cut open from the hole to its right side.
    let mut plate = vec![p(radius, 0), p(edge, 0), p(edge, edge), p(-edge, edge), p(-edge, -edge), p(edge, -edge), p(edge, -1)];
    let first = hole[corners as usize - 1];
    plate.push(p(first.x, -1));
    plate.extend(hole.iter().rev().take(corners as usize - 1).copied());
    let filled = |radius: i64| (LOWER, rect(-radius, -radius, radius, radius));
    let technology = technology();
    for (what, more) in [("with a hole", None), ("with the hole filled", Some(filled(radius))), ("with a slit left", Some(filled(radius * 7 / 10)))] {
        let shapes = [(LOWER, Geometry::Polygon(Polygon { points: plate.clone() })), (PIN, rect(-edge, -edge, edge, edge))];
        let (database, view) = layout(shapes.into_iter().chain(more))?;
        let found = timed(&format!("a pin over a plate {what}"), || extract(&database, view, &technology));
        if let Ok(found) = found {
            println!("              the gap is at {:?}", found.uncovered_pins().first().map(|pin| pin.gap));
        }
    }
    Ok(())
}

/// Triangles that all have a corner at one point, and 100000 labels there. No two of them connect, and their boxes all have
/// the point in common.
#[test]
#[ignore = "prints times"]
fn many_corners_at_one_point() -> Result<()> {
    let count = scale(100_000) / 10;
    let wedges = (0..count).map(|wedge| (LOWER, polygon([(0, 0), (10 * count, 2 * wedge), (10 * count, 2 * wedge + 1)])));
    let labels = (0..100_000).map(|_| (LOWER, Geometry::Label { at: p(0, 0), text: "a".into() }));
    let (database, view) = layout(wedges.chain(labels))?;
    let technology = technology();
    let found = timed("extract", || extract(&database, view, &technology))?;
    report(&found);
    let nets = timed("the nets at the point", || found.nets_at(LOWER, p(0, 0)))?;
    println!("              {} nets", nets.len());
    Ok(())
}
