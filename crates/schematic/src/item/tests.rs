use siliconcraft_database::{NetId, ShapeId};
use siliconcraft_geometry::Polygon;

use super::*;
use crate::testing::{p, wire};

fn stored(layer: LayerId, geometry: Geometry) -> Shape {
    Shape { id: ShapeId(7), layer, geometry, net: None }
}

fn path(points: &[(i64, i64)], width: i64, end: PathEnd) -> Geometry {
    Geometry::Path(Path { points: points.iter().map(|&(x, y)| p(x, y)).collect(), width, end })
}

fn text(name: &str) -> Geometry {
    Geometry::Label { at: p(1, 2), text: name.into() }
}

/// Project files hold these numbers and shapes, so a change here needs a new schema version.
#[test]
fn the_stored_form_is_fixed() -> Result<()> {
    let label = Item::Label { at: p(1, 2), name: "Y".into() };
    let pin = Item::Pin { at: p(1, 2), name: "Y".into() };
    let expected = [
        (Item::Wire(wire((0, 5), (9, 5))), 4_000_000_001, path(&[(0, 5), (9, 5)], 10, PathEnd::HalfWidth)),
        (Item::Junction(p(3, 4)), 4_000_000_002, Geometry::Rect(Rect { min: p(3, 4), max: p(3, 4) })),
        (label, 4_000_000_003, text("Y")),
        (pin, 4_000_000_004, text("Y")),
        (Item::Graphic(text("any text!")), 4_000_000_005, text("any text!")),
    ];
    for (item, layer, geometry) in expected {
        assert_eq!(item.to_shape()?, (LayerId(layer), geometry.clone()));
        let kind = if matches!(item, Item::Pin { .. }) { ViewKind::Symbol } else { ViewKind::Schematic };
        assert_eq!(Item::from_shape(kind, &stored(LayerId(layer), geometry))?, item);
    }
    Ok(())
}

#[test]
fn both_kinds_of_view_hold_any_graphic() -> Result<()> {
    let polygon = Geometry::Polygon(Polygon { points: vec![p(0, 0), p(3, 0), p(0, 4)] });
    for geometry in [polygon, text("[ ]"), path(&[(0, 0), (3, 4), (0, 0)], 0, PathEnd::Round)] {
        for kind in [ViewKind::Schematic, ViewKind::Symbol] {
            assert_eq!(Item::from_shape(kind, &stored(layers::GRAPHIC, geometry.clone()))?, Item::Graphic(geometry.clone()));
        }
    }
    Ok(())
}

#[test]
fn other_shapes_are_refused_by_id() {
    use ViewKind::{Layout, Schematic, Symbol};
    let line = path(&[(0, 0), (9, 0)], 10, PathEnd::HalfWidth);
    let point = Geometry::Rect(Rect { min: p(0, 0), max: p(0, 0) });
    let square = Geometry::Rect(Rect { min: p(0, 0), max: p(1, 0) });
    let half = PathEnd::HalfWidth;
    let cases = [
        (Schematic, LayerId(1), line.clone(), "layer 1 has no meaning there"),
        (Schematic, layers::PIN, text("a"), "has no meaning there"),
        (Symbol, layers::WIRE, line.clone(), "has no meaning there"),
        (Symbol, layers::JUNCTION, point, "has no meaning there"),
        (Symbol, layers::LABEL, text("a"), "has no meaning there"),
        (Layout, layers::GRAPHIC, text("a"), "has no meaning there"),
        (Schematic, layers::WIRE, path(&[(0, 0), (5, 0), (9, 0)], 10, half), "two points, not 3"),
        (Schematic, layers::WIRE, path(&[(0, 0)], 10, half), "two points, not 1"),
        (Schematic, layers::WIRE, path(&[(0, 0), (3, 4)], 10, half), "neither horizontal nor vertical"),
        (Schematic, layers::WIRE, path(&[(3, 4), (3, 4)], 10, half), "no length"),
        (Schematic, layers::WIRE, path(&[(0, 0), (9, 0)], 0, half), "10 wide"),
        (Schematic, layers::WIRE, path(&[(0, 0), (9, 0)], 40, half), "10 wide"),
        (Schematic, layers::WIRE, path(&[(0, 0), (9, 0)], 10, PathEnd::Flush), "half-width ends"),
        (Schematic, layers::WIRE, text("a"), "a wire is a path"),
        (Schematic, layers::JUNCTION, square, "no size"),
        (Schematic, layers::LABEL, line.clone(), "a text label"),
        (Symbol, layers::PIN, line.clone(), "a text label"),
        (Schematic, layers::LABEL, text("_a"), "starts with _"),
        (Schematic, layers::LABEL, text("d[3]"), "write d3 for d[3]"),
        (Symbol, layers::PIN, text("a b"), "is not a name"),
    ];
    for (kind, layer, geometry, reason) in cases {
        let refusal = Item::from_shape(kind, &stored(layer, geometry)).expect_err(reason).to_string();
        assert!(refusal.contains("ShapeId(7)") && refusal.contains(reason), "{reason:?} gave {refusal}");
    }
    let tied = Shape { net: Some(NetId(3)), ..stored(layers::WIRE, line) };
    assert!(Item::from_shape(Schematic, &tied).is_err_and(|refusal| refusal.to_string().contains("tied to a net record")));
}

#[test]
fn what_cannot_be_read_back_is_not_encoded() {
    for item in [
        Item::Wire(wire((0, 0), (0, 0))),
        Item::Wire(wire((0, 0), (1, 1))),
        Item::Label { at: p(0, 0), name: "_n1_Y".into() },
        Item::Label { at: p(0, 0), name: "vdd!".into() },
        Item::Pin { at: p(0, 0), name: String::new() },
    ] {
        assert!(item.to_shape().is_err_and(|refusal| refusal.to_string().starts_with("schematic::Item::to_shape")), "{item:?}");
    }
}

#[test]
fn names_are_one_word_of_ascii_letters_digits_and_underscores() {
    let longest = "a".repeat(128);
    for name in ["A", "d3", "net_1", "VDD", "0", longest.as_str()] {
        assert_eq!(check_name(name, "test"), Ok(()));
        assert_eq!(check_net_name(name, "test"), Ok(()));
    }
    let too_long = "a".repeat(129);
    for name in ["", "d[3]", "d[3:0]", "M1<3:0>", "vdd!", "in+", "my net", "a\nb", "\u{391}", "é", too_long.as_str()] {
        assert!(matches!(check_name(name, "test"), Err(Refusal::Unsupported { .. })), "{name:?}");
        assert!(matches!(check_net_name(name, "test"), Err(Refusal::Unsupported { .. })), "{name:?}");
    }
    // Instances and symbol pins can start with an underscore. What names a net cannot.
    assert_eq!(check_name("_x", "test"), Ok(()));
    assert!(matches!(check_net_name("_x", "test"), Err(Refusal::Invalid { .. })));
}
