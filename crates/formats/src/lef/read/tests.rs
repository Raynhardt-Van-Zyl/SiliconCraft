use std::io;

use super::super::tests::{EXAMPLE, M1, M2, V1, area, bare, example, layers, pin, polygon, read, rect, refused, wire};
use super::*;
use crate::UnsupportedRecord;

fn file(macros: &str) -> String {
    format!("VERSION 5.8 ;\n{macros}\nEND LIBRARY\n")
}

/// A cell of 10 by 10 micrometres. What is given starts on line 4.
fn cell(body: &str) -> String {
    file(&format!("MACRO A\nSIZE 10 BY 10 ;\n{body}\nEND A"))
}

/// A cell with one pin. The rest of the pin starts on line 6.
fn pinned(body: &str) -> String {
    cell(&format!("PIN P\nDIRECTION INPUT ;\n{body}\nEND P"))
}

/// The shapes that these statements give in an `OBS`. They start on line 6, with `M1` on line 5.
#[track_caller]
fn drawn(statements: &str) -> Vec<Geometry> {
    blocked(read(blocking(statements)))
}

fn blocking(statements: &str) -> String {
    cell(&format!("OBS\nLAYER M1 ;\n{statements}\nEND"))
}

fn blocked(library: LefLibrary) -> Vec<Geometry> {
    library.macros.into_iter().flat_map(|definition| definition.obstructions).map(|(_, geometry)| geometry).collect()
}

/// What was not kept, as (record, count, first position).
fn not_kept(library: &LefLibrary) -> Vec<(&str, u64, &str)> {
    assert!(library.unsupported.iter().all(|record| record.format == "LEF" && !record.preserved));
    library.unsupported.iter().map(|UnsupportedRecord { record, count, location, .. }| (record.as_str(), *count, location.as_str())).collect()
}

#[test]
fn a_file_gives_the_abstracts_of_its_cells() {
    let library = read(EXAMPLE);
    assert_eq!(library, LefLibrary { macros: example(), warnings: vec![], unsupported: vec![] });
    assert_eq!(read(EXAMPLE.replace('\n', "\r\n")), library);
}

/// `docs/lef-abstracts.md` has a file that can be read, and names every statement that is counted.
#[test]
fn the_documentation_matches_the_reader() {
    let page = include_str!("../../../../../docs/lef-abstracts.md");
    let text = page.split("```lef\n").nth(1).and_then(|rest| rest.split("```").next()).unwrap_or_default();
    let layers = BTreeMap::from([("met1".to_owned(), LefLayer::Native(M1))]);
    let library = read_lef(text.as_bytes(), &layers).unwrap_or_else(|refusal| panic!("{refusal}"));
    let expected = AbstractDefinition {
        outline: area(0, 0, 960, 2720),
        foreign: Some("INV".into()),
        class: Some(CellClass::Core),
        pins: vec![pin("A", PinDirection::Input, vec![vec![(M1, rect(100, 1000, 300, 1400))]])],
        obstructions: vec![(M1, rect(500, 400, 700, 2300))],
        ..bare("INV")
    };
    assert_eq!(library, LefLibrary { macros: vec![expected], warnings: vec![], unsupported: vec![] });

    let row = |start: &str| page.lines().find(|line| line.starts_with(start)).and_then(|line| line.split('|').nth(3)).unwrap_or_default();
    let names = |table: &'static [Form]| table.iter().map(|(name, _)| *name).collect::<Vec<_>>();
    let technology = [names(IN_TECHNOLOGY), BLOCKS.iter().map(|(kind, ..)| *kind).collect()].concat();
    let tables = [("| Technology", technology), ("| `MACRO`", names(COUNTED_ON_MACRO)), ("| `PIN`", names(COUNTED_ON_PIN))];
    for (start, words) in tables {
        assert!(words.iter().all(|word| row(start).contains(&format!("`{word}`"))), "{start}: {words:?}");
    }
}

#[test]
fn a_foreign_statement_without_a_point_only_counts_beside_an_origin_of_zero() {
    let with = |statements: &str| {
        let library = read(cell(&format!("{statements}\nOBS LAYER M1 ; RECT -0.1 0 0.1 0.2 ; END")));
        (library.macros[0].clone(), library.unsupported)
    };
    let shape = vec![(M1, rect(-100, 0, 100, 200))];
    let expected = AbstractDefinition { foreign: Some("INV".into()), obstructions: shape.clone(), ..bare("A") };
    for statements in ["FOREIGN INV ;", "ORIGIN 0 0 ; FOREIGN INV ;", "FOREIGN INV ; ORIGIN -0 0.000 ;", "FOREIGN INV 0 0 ;"] {
        assert_eq!(with(statements), (expected.clone(), vec![]));
    }

    // The layout can start at the corner of the cell or at -ORIGIN, and programs disagree on it.
    let expected = AbstractDefinition { outline: area(-200, -100, 9800, 9900), obstructions: shape, ..bare("A") };
    assert_eq!(with("ORIGIN 0.2 0.1 ;"), (expected.clone(), vec![]));
    let library = read(cell("ORIGIN 0.2 0.1 ;\nFOREIGN INV ;\nOBS LAYER M1 ; RECT -0.1 0 0.1 0.2 ; END"));
    assert_eq!(library.macros, [expected]);
    let record = "FOREIGN without a point beside an ORIGIN that is not 0 0 on MACRO";
    assert_eq!(not_kept(&library), [(record, 1, "at line 5 in macro \"A\"")]);
}

#[test]
fn the_units_of_the_technology_part_do_not_scale_coordinates() {
    let plain = read(EXAMPLE);
    for units in [100, 1000, 2000, 20_000] {
        let block = format!("UNITS\n  DATABASE MICRONS {units} ;\nEND UNITS\nMACRO INV_X1");
        let library = read(EXAMPLE.replace("MACRO INV_X1", &block));
        assert_eq!(library.macros, plain.macros);
        assert_eq!(not_kept(&library), [("UNITS", 1, "at line 6")]);
    }
}

#[test]
fn coordinates_reach_the_ends_of_the_range() {
    let (low, high) = ("-9223372036854775.808", "9223372036854775.807");
    let ends = drawn(&format!("RECT {low} {low} {high} {high} ;"));
    assert_eq!(ends, [rect(i64::MIN, i64::MIN, i64::MAX, i64::MAX)]);
    assert_eq!(drawn(&format!("WIDTH {high} ; PATH {low} 0 {high} 0 ;")), [wire(&[(i64::MIN, 0), (i64::MAX, 0)], i64::MAX)]);

    let outside = "at line 5 in macro \"A\": the area that SIZE gives does not fit the coordinate range";
    let bare = |statements: &str| refused(file(&format!("\n\n\nMACRO A\n{statements}\nEND A")));
    assert!(bare(&format!("SIZE 1 BY 1 ; ORIGIN {low} 0 ;")).starts_with(outside));
    assert!(bare(&format!("ORIGIN 0 {low} ; SIZE 1 BY 1 ;")).starts_with(outside));
    assert!(bare(&format!("SIZE 0.001 BY 1 ; FOREIGN A {high} 0 ;")).starts_with(outside));
    let last = read(cell("FOREIGN A 9223372036854765.807 0 ;"));
    assert_eq!(last.macros[0].outline, area(i64::MAX - 10_000, 0, i64::MAX, 10_000));

    // A shape that only leaves the range when ORIGIN and FOREIGN move it is refused with its own line.
    let moved = |foreign: &str, x: &str| {
        cell(&format!("ORIGIN 0 0 ;\nPIN P\nPORT LAYER M1 ; RECT 0 0 1 1 ;\n\nRECT\n0 0 {x} 1 ;\nEND\nEND P\nFOREIGN A {foreign} 0 ;"))
    };
    assert_eq!(read(moved("0", high)).macros[0].pins[0].ports[0][1], (M1, rect(0, 0, i64::MAX, 1000)));
    let reason = refused(moved("0.001", high));
    assert!(reason.starts_with("at line 8 in macro \"A\", pin \"P\": the shape does not fit the coordinate range"), "{reason}");
    assert!(refused(moved("-0.001", low)).starts_with("at line 8 in macro \"A\", pin \"P\": the shape does not fit"));
    // Both together may stay inside.
    let both = cell(&format!("ORIGIN 5 0 ; FOREIGN A -5 0 ; OBS LAYER M1 ; RECT 0 0 {high} 1 ; END"));
    assert_eq!(blocked(read(both)), [rect(0, 0, i64::MAX, 1000)]);

    let step = refused(blocking(&format!("RECT ITERATE 0 0 1 {high} DO 1 BY 2 STEP 0 0.001 ;")));
    assert_eq!(step, "at line 6 in macro \"A\": RECT: a copy lies outside the coordinate range");
}

#[test]
fn a_length_that_is_not_kept_exactly_is_refused_with_its_place() {
    let place = "at line 7 in macro \"A\", pin \"P\": RECT: ";
    let with = |x: &str| pinned(&format!("PORT LAYER M1 ;\nRECT {x} 0 1 1 ;\nEND"));
    assert_eq!(refused(with("0.0005")), format!("{place}0.0005 is not a whole number of nanometres"));
    assert_eq!(refused(with("1e20")), format!("{place}1e20 is too large for a coordinate in nanometres"));
    assert_eq!(refused(with("1,5")), format!("{place}\"1,5\" is not a number"));
    assert_eq!(refused(with("(")), format!("{place}\"(\" is not a number"));
    for statement in ["SIZE 1.0001 BY 1 ;", "ORIGIN 0 1e-4 ;", "FOREIGN A 0.00001 0 ;"] {
        let reason = refused(file(&format!("MACRO A\n{statement}\nEND A")));
        assert!(reason.starts_with("at line 3 in macro \"A\"") && reason.ends_with("is not a whole number of nanometres"), "{reason}");
    }
    for statement in ["WIDTH 0.0001 ;", "RECT ITERATE 0 0 1 1 DO 1 BY 1 STEP 0.0001 0 ;", "PATH 0 0.0001 1 1 ;", "POLYGON 0 0.0001 1 1 ;"] {
        assert!(refused(blocking(statement)).ends_with("is not a whole number of nanometres"));
    }
}

#[test]
fn a_rectangle_has_two_opposite_corners() {
    for corners in ["1 2 3 5", "3 5 1 2", "1 5 3 2", "3 2 1 5"] {
        assert_eq!(drawn(&format!("RECT {corners} ;")), [rect(1000, 2000, 3000, 5000)]);
    }
    for (corners, expected) in [
        ("1 2 1 5", "the rectangle has no area"),
        ("1 2 3 2", "the rectangle has no area"),
        ("1 2", "a rectangle has two corners, and this has 1 points"),
        ("1 2 3 4 5 6", "this has 3 points"),
        ("", "this has 0 points"),
        ("1 2 3", "expected a number, found \";\""),
    ] {
        let reason = refused(blocking(&format!("RECT {corners} ;")));
        assert!(reason.starts_with("at line 6 in macro \"A\": RECT: ") && reason.ends_with(expected), "{reason}");
    }
}

#[test]
fn a_wire_has_the_width_that_was_set_after_its_layer() {
    let library = read(blocking("WIDTH 0.14 ;\nPATH 0.2 0.5 1.2 0.5 ;\nRECT 0 0 1 1 ;\nPATH 0 0 0 1 1 1 ;\nWIDTH 0.005 ;\nPATH 0 0 0 1 ;"));
    let expected = [wire(&[(200, 500), (1200, 500)], 140), rect(0, 0, 1000, 1000), wire(&[(0, 0), (0, 1000), (1000, 1000)], 140)];
    let shapes = blocked(library);
    assert_eq!(shapes[..3], expected);
    assert_eq!(shapes[3], wire(&[(0, 0), (0, 1000)], 5));
    // The wire ends half its width after its last point.
    let Geometry::Path(path) = &shapes[0] else { panic!("{shapes:?}") };
    assert_eq!(path.to_polygon().and_then(|polygon| polygon.bounding_box()), Ok(area(130, 430, 1270, 570)));

    let no_width = "PATH: there is no WIDTH after the last LAYER, and the default width of the layer is technology";
    for statements in ["PATH 0 0 1 0 ;", "WIDTH 1 ;\nLAYER M2 ;\nPATH 0 0 1 0 ;", "WIDTH 1 ;\nLAYER M1 ;\nPATH 0 0 1 0 ;"] {
        assert!(refused(blocking(statements)).ends_with(no_width));
    }
    // A width does not reach the next block.
    let next = pinned("PORT LAYER M1 ; WIDTH 1 ; PATH 0 0 1 0 ; END\nPORT LAYER M1 ; PATH 0 0 1 0 ; END");
    assert!(refused(next).ends_with(no_width));
    for (statements, expected) in [
        ("WIDTH 1 ; PATH 0 0 ;", "PATH: a wire needs two points"),
        ("WIDTH 1 ; PATH ;", "PATH: a wire needs two points"),
        ("WIDTH 1 ; PATH 0 0 0 0 ;", "PATH: a segment that is sloped or has no length"),
        ("WIDTH 1 ; PATH 0 0 1 0 2 1 ;", "PATH: a segment that is sloped or has no length"),
        ("WIDTH 0 ;", "WIDTH: the width has to be more than 0"),
        ("WIDTH -1 ;", "WIDTH: the width has to be more than 0"),
    ] {
        assert!(refused(blocking(statements)).ends_with(expected));
    }
}

#[test]
fn geometry_needs_a_layer_in_its_own_block() {
    for statement in ["RECT 0 0 1 1 ;", "PATH 0 0 1 1 ;", "POLYGON 0 0 1 0 1 1 ;", "WIDTH 1 ;"] {
        for block in [format!("OBS {statement} END"), format!("OBS LAYER M1 ; END OBS {statement} END")] {
            assert!(refused(cell(&block)).ends_with("there is no LAYER before it in this block"));
        }
        assert!(refused(pinned(&format!("PORT LAYER M1 ; END PORT {statement} END"))).ends_with("there is no LAYER before it in this block"));
    }
}

#[test]
fn a_repeated_shape_becomes_one_shape_for_each_copy() {
    let library = read(blocking("RECT ITERATE 0 0 0.1 0.2 DO 3 BY 2 STEP 0.5 1 ;"));
    let corner = |x, y| rect(x, y, x + 100, y + 200);
    let expected = [corner(0, 0), corner(500, 0), corner(1000, 0), corner(0, 1000), corner(500, 1000), corner(1000, 1000)];
    assert_eq!(library.warnings, ["ITERATE statements that became separate shapes: 1, first at line 6 in macro \"A\""]);
    assert_eq!(blocked(library), expected);

    assert_eq!(drawn("RECT ITERATE 0 0 1 1 DO 1 BY 1 STEP 0 0 ;"), [rect(0, 0, 1000, 1000)]);
    assert_eq!(drawn("RECT ITERATE 1 1 0 0 DO 2 BY 1 STEP -3 0 ;"), [rect(0, 0, 1000, 1000), rect(-3000, 0, -2000, 1000)]);
    let wires = drawn("WIDTH 0.1 ; PATH ITERATE 0 0 0 1 DO 1 BY 2 STEP 0 5 ;");
    assert_eq!(wires, [wire(&[(0, 0), (0, 1000)], 100), wire(&[(0, 5000), (0, 6000)], 100)]);
    let triangles = drawn("POLYGON ITERATE 0 0 1 0 0 1 DO 2 BY 1 STEP 2 0 ;");
    assert_eq!(triangles, [polygon(&[(0, 0), (1000, 0), (0, 1000)]), polygon(&[(2000, 0), (3000, 0), (2000, 1000)])]);

    for (pattern, expected) in [
        ("DO 0 BY 1 STEP 1 1", "RECT: \"0\" is not a count from 1 to 4294967295"),
        ("DO 1 BY +2 STEP 1 1", "\"+2\" is not a count"),
        ("DO 1.0 BY 1 STEP 1 1", "\"1.0\" is not a count"),
        ("DO 4294967296 BY 1 STEP 1 1", "\"4294967296\" is not a count"),
        ("DO 2 BY 1 STEP 0 1", "a step of 0 puts several copies on each other"),
        ("DO 1 BY 2 STEP 1 0", "a step of 0 puts several copies on each other"),
        ("DO 2 BY 1", "expected STEP, found \";\""),
        ("DO 2 STEP 1 1", "expected BY, found \"STEP\""),
        ("DO 2 BY 1 STEP 1 1 0", "expected \";\", found \"0\""),
        ("", "expected a number or DO, found \";\""),
    ] {
        let reason = refused(blocking(&format!("RECT ITERATE 0 0 1 1 {pattern} ;")));
        assert!(reason.contains(expected), "{reason}");
    }
    assert!(refused(blocking("RECT 0 0 1 1 DO 2 BY 1 STEP 1 1 ;")).ends_with("\"DO\" is not a number"));
}

#[test]
fn copies_are_counted_before_any_is_made() {
    // Without the limits, the second copy would be refused for its place, before there are many.
    let huge = blocking("RECT ITERATE 0 0 1 9223372036854775 DO 4294967295 BY 4294967295 STEP 9223372036854775 1 ;");
    let reason = refused(huge);
    assert!(reason.contains("more than 1048576 shapes and points made by ITERATE"), "{reason}");

    let small = Limits { iterated: 100, ..LIMITS };
    let count = |statement: &str, layer: &str| {
        let text = cell(&format!("OBS LAYER {layer} ; WIDTH 0.1 ;\n{statement} ;\nEND"));
        read_within(text.as_bytes(), &layers(), small).map(|library| blocked(library).len())
    };
    for (statement, expected) in [
        ("RECT ITERATE 0 0 1 1 DO 10 BY 10 STEP 2 2", Some(100)),
        ("RECT ITERATE 0 0 1 1 DO 11 BY 10 STEP 2 2", None),
        // Every copy of this wire takes a shape and two points.
        ("PATH ITERATE 0 0 1 0 DO 11 BY 3 STEP 2 2", Some(33)),
        ("PATH ITERATE 0 0 1 0 DO 17 BY 2 STEP 2 2", None),
        // The polygon touches itself and becomes two rectangles.
        ("POLYGON ITERATE 0 0 1 0 1 1 2 1 2 2 1 2 1 1 0 1 DO 10 BY 5 STEP 3 3", Some(100)),
        ("POLYGON ITERATE 0 0 1 0 1 1 2 1 2 2 1 2 1 1 0 1 DO 17 BY 3 STEP 3 3", None),
    ] {
        assert_eq!(count(statement, "M1").ok(), expected, "{statement}");
        assert_eq!(count(statement, "OVERLAP").is_ok(), expected.is_some(), "{statement}");
    }
    // The limit is for the file, not for one statement.
    let twice = "RECT ITERATE 0 0 1 1 DO 10 BY 5 STEP 2 2 ;\nRECT ITERATE 0 0 1 1 DO 10 BY 5 STEP 2 2";
    assert_eq!(count(twice, "M1").ok(), Some(100));
    assert_eq!(count(&format!("{twice} ;\nRECT ITERATE 0 0 1 1 DO 1 BY 1 STEP 2 2"), "M1").ok(), None);
}

#[test]
fn polygons_keep_their_area_or_are_refused() {
    let warned = |points: &str| {
        let library = read(blocking(&format!("POLYGON {points} ;")));
        (library.warnings.clone(), blocked(library))
    };
    let square = polygon(&[(0, 0), (2000, 0), (2000, 2000), (0, 2000)]);
    assert_eq!(warned("0 0 2 0 2 2 0 2"), (vec![], vec![square.clone()]));
    // Clockwise, from the same first point.
    assert_eq!(warned("0 0 0 2 2 2 2 0"), (vec![], vec![square.clone()]));
    let octagon = polygon(&[(1000, 0), (2000, 0), (3000, 1000), (3000, 2000), (2000, 3000), (1000, 3000), (0, 2000), (0, 1000)]);
    assert_eq!(warned("1 0 2 0 3 1 3 2 2 3 1 3 0 2 0 1"), (vec![], vec![octagon]));

    let cleaned = "POLYGON statements that lost repeated points or zero-width spikes, with the same area: 1, first at line 6 in macro \"A\"";
    for points in ["0 0 2 0 2 2 0 2 0 0", "0 0 2 0 2 0 2 2 0 2", "0 0 2 0 9 0 2 0 2 2 0 2"] {
        assert_eq!(warned(points), (vec![cleaned.to_owned()], vec![square.clone()]), "{points}");
    }
    // A ring around a hole, with a cut line to it.
    let split = "POLYGON statements that touch themselves and became rectangles, with the same area: 1, first at line 6 in macro \"A\"";
    let ring = "0 0 3 0 3 3 0 3 0 1 1 1 1 2 2 2 2 1 0 1";
    let parts = [rect(0, 0, 3000, 1000), rect(0, 1000, 1000, 2000), rect(2000, 1000, 3000, 2000), rect(0, 2000, 3000, 3000)];
    assert_eq!(warned(ring), (vec![split.to_owned()], parts.to_vec()));

    for (points, expected) in [
        ("0 0 2 0 2 1", "it has an edge at another angle than 0, 45 or 90 degrees"),
        ("0 0 2 0", "it encloses no area"),
        ("", "it encloses no area"),
        ("0 0 2 0 4 0", "it encloses no area"),
        ("0 0 2 2 2 0 0 2", "it touches itself and has edges at 45 degrees"),
        ("0 0 2 0 2 2 0 2 0 0 2 0 2 2 0 2", "it winds around some area twice"),
        ("0 0 1 0 1 1 2 1 2 0 3 0 3 -1 0 -1", ""),
    ] {
        if expected.is_empty() {
            assert_eq!(warned(points).1.len(), 1);
            continue;
        }
        let reason = refused(blocking(&format!("POLYGON {points} ;")));
        assert!(reason.starts_with("at line 6 in macro \"A\": POLYGON: ") && reason.contains(expected), "{points}: {reason}");
    }
    let edge = "9223372036854775.807";
    let far = refused(blocking(&format!("POLYGON -{edge} -{edge} {edge} -{edge} {edge} {edge} 0 {edge} ;")));
    assert!(far.contains("too far apart to be checked exactly") || far.contains("another angle"), "{far}");
    let long = |count: usize| blocking(&format!("WIDTH 0.1 ; PATH {} ;", (0..count).map(|x| format!("{x} 0 ")).collect::<String>()));
    assert_eq!(blocked(read(long(8191))).len(), 1);
    assert!(refused(long(8192)).contains("more than 8191 points, which is the limit for one shape"));
}

#[test]
fn every_port_block_stays_a_group_of_its_own() {
    let text = pinned(
        "PORT LAYER M1 ; RECT 0 0 1 1 ; LAYER M2 ; RECT 0 0 1 1 ; END\nPORT\nLAYER M1 ;\nEND\nPORT LAYER M1 ; RECT 5 5 6 6 ; END\n\
         PORT END\nPORT LAYER OVERLAP ; RECT 0 0 1 1 ; END\nPORT CLASS CORE ; LAYER V1 ; RECT 0 0 1 1 ; END",
    );
    let library = read(text);
    let one = rect(0, 0, 1000, 1000);
    let ports = vec![vec![(M1, one.clone()), (M2, one.clone())], vec![(M1, rect(5000, 5000, 6000, 6000))], vec![(V1, one)]];
    assert_eq!(library.macros[0].pins, [pin("P", PinDirection::Input, ports)]);
    assert_eq!(library.warnings, Vec::<String>::new());
    let on_pin = |line: u64| format!("at line {line} in macro \"A\", pin \"P\"");
    let (seventh, last, left_out) = (on_pin(7), on_pin(13), on_pin(12));
    let expected =
        [("PORT without geometry", 2, seventh.as_str()), ("geometry on layer \"OVERLAP\" in PIN", 1, &left_out), ("CLASS on PORT", 1, &last)];
    assert_eq!(not_kept(&library), expected);
    assert!(refused(pinned("PORT CLASS CORE ; CLASS CORE ; END")).ends_with("CLASS: a second one in one PORT"));
}

#[test]
fn every_wording_of_a_pin_and_a_class_is_read() {
    for (direction, words) in DIRECTIONS {
        for (usage, usage_word) in USES {
            for shape in std::iter::once(None).chain(SHAPES.iter().map(|&(shape, word)| Some((shape, word)))) {
                let shape_words = shape.map(|(_, word)| format!("SHAPE {word} ;")).unwrap_or_default();
                let library = read(cell(&format!("PIN P DIRECTION {words} ; USE {usage_word} ; {shape_words} END P")));
                let expected = PinAttributes { direction: *direction, usage: *usage, shape: shape.map(|(shape, _)| shape) };
                assert_eq!(library.macros[0].pins[0].attributes, expected);
            }
        }
    }
    for (class, words) in CLASSES {
        assert_eq!(read(cell(&format!("CLASS {words} ;"))).macros[0].class, Some(*class), "{words}");
        assert!(refused(cell(&format!("CLASS {words} EXTRA ;"))).starts_with("at line 4 in macro \"A\": CLASS: "));
    }
    let classes = refused(cell("CLASS CORE SPACE ;"));
    assert!(classes.starts_with("at line 4 in macro \"A\": CLASS: \"CORE SPACE\" is not one of COVER, COVER BUMP, RING,"), "{classes}");
    let directions = refused(cell("PIN P DIRECTION input ; END P"));
    assert!(directions.ends_with("\"input\" is not one of INPUT, OUTPUT, OUTPUT TRISTATE, INOUT or FEEDTHRU"), "{directions}");
    let symmetry = |words: &str| read(cell(&format!("SYMMETRY {words} ;"))).macros[0].symmetry;
    assert_eq!(symmetry("Y"), Symmetry { y: true, ..Symmetry::default() });
    assert_eq!(symmetry("R90 X"), Symmetry { x: true, r90: true, y: false });
    for words in ["", "Z", "X Y R180"] {
        assert!(refused(cell(&format!("SYMMETRY {words} ;"))).contains("expected X, Y or R90"));
    }
}

#[test]
fn a_pin_without_a_direction_or_geometry_is_kept_with_a_warning() {
    let port = "PORT LAYER M1 ; RECT 0 0 1 1 ; END";
    let text = format!("PIN A {port} END A\nPIN B DIRECTION OUTPUT ; END B\nPIN C\nPORT LAYER OVERLAP ; RECT 0 0 1 1 ; END END C");
    let library = read(cell(&text));
    let shapes = || vec![vec![(M1, rect(0, 0, 1000, 1000))]];
    let expected = [pin("A", PinDirection::Input, shapes()), pin("B", PinDirection::Output, vec![]), pin("C", PinDirection::Input, vec![])];
    assert_eq!(library.macros[0].pins, expected);
    let warnings = [
        "pins without a DIRECTION, which are read as INPUT: 2, first at line 4 in macro \"A\", pin \"A\"",
        "pins without geometry on a layer that is kept: 2, first at line 5 in macro \"A\", pin \"B\"",
    ];
    assert_eq!(library.warnings, warnings);
    assert_eq!(not_kept(&library), [("geometry on layer \"OVERLAP\" in PIN", 1, "at line 7 in macro \"A\", pin \"C\"")]);
}

#[test]
fn layers_without_a_mapping_are_listed_together() {
    let text = cell("PIN P\nPORT\nLAYER MET9 ;\nRECT 0 0 1 1 ;\nLAYER M1 ;\nLAYER m1 ;\nEND\nEND P\nOBS\nLAYER POLY ;\nLAYER MET9 ;\nEND");
    let expected = "layers without a mapping: \"MET9\" (line 6), \"m1\" (line 9), \"POLY\" (line 13). \
                    Map each of them to a native layer, or leave it out by name";
    assert_eq!(refused(&text), expected);
    // What is wrong with the file itself comes first.
    assert!(refused(text.replace("RECT 0 0 1 1", "RECT 0 0 1 0")).ends_with("the rectangle has no area"));

    let many: String = (0..70).map(|index| format!("LAYER L{index} ;\n")).collect();
    let reason = refused(cell(&format!("OBS\n{many}END")));
    assert!(reason.contains("\"L63\" (line 68) and more. Map") && !reason.contains("L64"), "{reason}");
}

#[test]
fn geometry_on_a_layer_that_is_left_out_is_checked_and_counted() {
    let text = cell("OBS\nLAYER OVERLAP ;\nRECT 0 0 1 1 ;\nRECT ITERATE 0 0 1 1 DO 2 BY 2 STEP 5 5 ;\nLAYER M1 ;\nRECT 0 0 1 1 ;\nEND");
    let library = read(&text);
    assert_eq!(not_kept(&library), [("geometry on layer \"OVERLAP\" in OBS", 2, "at line 6 in macro \"A\"")]);
    assert_eq!((library.warnings.len(), blocked(library)), (0, vec![rect(0, 0, 1000, 1000)]));
    assert!(refused(text.replace("RECT 0 0 1 1 ;\nRECT", "RECT 0 0 1 0 ;\nRECT")).ends_with("the rectangle has no area"));
    // A layer that is named and not drawn on loses nothing.
    assert_eq!(read(cell("OBS LAYER OVERLAP ; END")).unsupported, []);
}

#[test]
fn two_names_for_one_native_layer_are_refused() {
    let mut layers = layers();
    layers.insert("METAL1".into(), LefLayer::Native(M1));
    let read = |text: String| read_lef(text.as_bytes(), &layers);
    assert!(read(blocking("LAYER M2 ;")).is_ok());
    let result = read(blocking("LAYER METAL1 ;"));
    let expected = "at line 6 in macro \"A\": LAYER: layers \"M1\" and \"METAL1\" both map to native layer 11";
    assert!(matches!(&result, Err(Refusal::Invalid { reason, .. }) if reason == expected), "{result:?}");
}

#[test]
fn a_missing_semicolon_or_a_cut_never_gives_a_shorter_design() {
    let base = EXAMPLE.replace("# Two cells that were written for these tests.\n", "");
    for (index, _) in base.match_indices(';') {
        let damaged = format!("{}{}", &base[..index], &base[index + 1..]);
        assert!(read_lef(damaged.as_bytes(), &layers()).is_err(), "without the semicolon at byte {index}");
    }
    let end = base.trim_end().len();
    for cut in 0..end {
        let reason = refused(&base[..cut]);
        // The last words of some cuts are only half there, and those say so.
        assert!(reason.len() < 400, "{reason}");
    }
    assert_eq!(read(&base[..end]).macros, example());
    let twice = refused(format!("{base}{base}"));
    assert!(twice.ends_with("END: only spaces and comments may follow END LIBRARY. Two files may have been joined"), "{twice}");
    assert_eq!(read(format!("{base} # the end \n\n#")).macros, example());

    let cut = refused(base.replace("END LIBRARY", ""));
    let last = base.lines().count() + 1;
    assert_eq!(
        cut,
        format!("at line {last}: the file ends without END LIBRARY, so it may be cut off. If it is complete, add END LIBRARY as its last line")
    );
    assert!(refused("VERSION 5.8 ;\nMACRO A\nSIZE 1 BY 1 ;\n").ends_with("the file ends inside a MACRO, so it may be cut off"));
}

/// A technology part with every kind of block, written for these tests.
const TECHNOLOGY: &str = r#"UNITS
  DATABASE MICRONS 1000 ;
END UNITS
MANUFACTURINGGRID 0.005 ;
USEMINSPACING OBS OFF ;
CLEARANCEMEASURE EUCLIDEAN ;
PROPERTYDEFINITIONS
  MACRO source STRING ;
  LAYER LEF58_TYPE STRING ;
END PROPERTYDEFINITIONS
LAYER M1
  TYPE ROUTING ;
  DIRECTION HORIZONTAL ;
  PITCH 0.34 0.36 ;
  WIDTH 0.17 ;
  SPACINGTABLE
     PARALLELRUNLENGTH 0
     WIDTH 0 0.17
     WIDTH 3 0.28 ;
  ANTENNADIFFSIDEAREARATIO PWL ( ( 0 400 ) ( 0.0125 400 ) ) ;
  PROPERTY LEF58_TYPE "TYPE ROUTING ; END M1" ;
END M1
MAXVIASTACK 4 RANGE M1 M2 ;
VIA V1_0 DEFAULT
  RESISTANCE 4.5 ;
  LAYER M1 ;
    RECT -0.1 -0.1 0.1 0.1 ;
END V1_0
VIARULE V1_RULE GENERATE
  LAYER M1 ;
    ENCLOSURE 0.05 0.05 ;
END V1_RULE
NONDEFAULTRULE WIDE
  HARDSPACING ;
  LAYER M1
    WIDTH 0.4 ;
  END M1
  VIA WIDE_V1
    LAYER M1 ;
      RECT 0 0 1 1 ;
  END WIDE_V1
  SPACING
    SAMENET M1 M1 0.2 ;
  END SPACING
END WIDE
SPACING
  SAMENET M1 M1 0.17 STACK ;
END SPACING
SITE unit
  CLASS CORE ;
  SIZE 0.46 BY 2.72 ;
END unit
SITE wide SIZE 1 BY 1 ; CLASS PAD ; END wide
NOWIREEXTENSIONATPIN ON ;
FIXEDMASK ;
BEGINEXT "from another program"
  MACRO ; END LIBRARY
ENDEXT
"#;

#[test]
fn the_technology_part_is_counted_and_not_read() {
    let library = read(file(&format!("{TECHNOLOGY}MACRO A\nSIZE 10 BY 10 ;\nEND A")));
    assert_eq!((&library.macros, &library.warnings), (&vec![bare("A")], &vec![]));
    // Each kind once, with the line of the first one. The file has a VERSION on line 1.
    let line = |statement: &str| {
        let line = 2 + TECHNOLOGY.lines().position(|line| line.starts_with(statement)).unwrap_or(usize::MAX - 2);
        format!("at line {line}")
    };
    let single = |statement: &'static str| (statement, 1, line(statement));
    let block = |statement: &'static str, record: &'static str, count| (record, count, line(statement));
    let expected = [
        single("UNITS"),
        single("MANUFACTURINGGRID"),
        single("USEMINSPACING"),
        single("CLEARANCEMEASURE"),
        single("PROPERTYDEFINITIONS"),
        block("LAYER", "LAYER definition", 1),
        single("MAXVIASTACK"),
        block("VIA ", "VIA definition", 1),
        block("VIARULE", "VIARULE definition", 1),
        block("NONDEFAULTRULE", "NONDEFAULTRULE definition", 1),
        single("SPACING"),
        block("SITE", "SITE definition", 2),
        single("NOWIREEXTENSIONATPIN"),
        single("FIXEDMASK"),
        single("BEGINEXT"),
    ];
    let expected: Vec<_> = expected.iter().map(|(record, count, at)| (*record, *count, at.as_str())).collect();
    assert_eq!(not_kept(&library), expected);

    // Technology alone is not an import of nothing.
    let alone = "the file has no MACRO, so there is no cell to import. Technology is not read from LEF: it comes from the PDK package";
    assert_eq!(refused(file(TECHNOLOGY)), alone);
    assert_eq!(refused(file("")), alone);
}

#[test]
fn a_technology_block_ends_at_its_own_name() {
    let around = |technology: &str| file(&format!("{technology}\nMACRO A\nSIZE 1 BY 1 ;\nEND A"));
    for (technology, expected) in [
        ("LAYER M1\nWIDTH 1 ;\nEND M2", "at line 4: END: expected \"M1\" after it, found \"M2\""),
        ("LAYER M1\nWIDTH 1\nEND M1", "at line 3: WIDTH: END inside a statement, so a semicolon may be missing before it"),
        ("LAYER M1\nWIDTH 1 ;", "at line 4: MACRO: a MACRO inside the LAYER that starts at line 2, whose END may be missing"),
        ("SITE a\nEND", "END: expected \"a\" after it, found \"MACRO\""),
        ("UNITS\nBEGINEXT a ENDEXT\nEND UNITS", "an extension is only read outside other blocks"),
        ("UNITS\nDATABASE BEGINEXT ;\nEND UNITS", "BEGINEXT inside a statement"),
        ("UNITS\n; ;\nEND UNITS", "at line 3: expected a statement, found \";\""),
        // One level of blocks, and only here.
        ("NONDEFAULTRULE a\nLAYER b\nVIA c\nEND c\nEND b\nEND a", "END inside a statement"),
        ("MANUFACTURINGGRID ;", "MANUFACTURINGGRID: expected a number, found \";\""),
        ("MANUFACTURINGGRID 1 2 ;", "MANUFACTURINGGRID: expected \";\", found \"2\""),
        ("MAXVIASTACK 0 ;", "expected a whole number from 1, found \"0\""),
        ("MAXVIASTACK 2 M1 M2 ;", "expected RANGE, found \"M1\""),
        ("USEMINSPACING VIA ON ;", "expected OBS or PIN, found \"VIA\""),
        ("BEGINEXT \"a\" x", "at line 2: BEGINEXT: the extension has no ENDEXT, so the file may be cut off"),
        ("BEGINEXT a\nBEGINEXT b ENDEXT", "a BEGINEXT inside an extension"),
    ] {
        let reason = refused(around(technology));
        assert!(reason.contains(expected), "{technology}: {reason}");
    }
    assert!(refused("VERSION 5.8 ;\nLAYER M1\nWIDTH").ends_with("expected \";\", found the end of the file, so the file may be cut off"));
    assert_eq!(read(around("MAXVIASTACK 2 ;")).unsupported.len(), 1);
}

/// A quote that is not closed inside an extension would reach the first quote after it, and take the cells in
/// between with it.
#[test]
fn an_extension_does_not_hide_the_cells_after_it() {
    let around = |extension: &str| {
        let cells = ["A", "B"].map(|name| format!("MACRO {name}\nSIZE 10 BY 10 ;\nEND {name}\n"));
        file(&format!("BEGINEXT \"first\"\n{extension}\nENDEXT\n{}BEGINEXT \"second\"\nENDEXT\n{}", cells[0], cells[1]))
    };
    let library = read(around("LENGTH 5 ; NOTE \"any text\" ;"));
    assert_eq!((&library.macros, not_kept(&library)), (&vec![bare("A"), bare("B")], vec![("BEGINEXT", 2, "at line 2")]));
    for extension in ["LENGTH 5 \" ;", "NOTE \"any text ;", "NOTE \"one\\\" ;"] {
        let reason = refused(around(extension));
        assert_eq!(reason, "at line 2: BEGINEXT: the word ENDEXT inside a string of the extension, so it is not clear where the extension ends");
    }
}

/// Whether a backslash can escape a backslash decides where such a string ends.
#[test]
fn a_string_that_ends_in_two_backslashes_is_refused() {
    let hidden = "PIN P DIRECTION INPUT ; END P";
    let reason = refused(cell(&format!("PROPERTY a \"C:\\\\\" ;\n{hidden}\nPROPERTY b \" # \\\\\"\n;")));
    let expected = "PROPERTY: a string with two backslashes before a quote, so it is not clear whether the string ends there";
    assert_eq!(reason, format!("at line 4 in macro \"A\": {expected}"));
    // Three are the same either way: the quote belongs to the string.
    let library = read(cell("PROPERTY a \"x \\\\\\\" y\\\\ \" ;"));
    assert_eq!(not_kept(&library), [("PROPERTY on MACRO", 1, "at line 4 in macro \"A\"")]);
}

#[test]
fn the_header_is_checked_before_the_first_cell() {
    let cells = "MACRO A\nSIZE 1 BY 1 ;\nEND A\n";
    let with = |header: &str| format!("{header}\n{cells}END LIBRARY\n");
    for version in ["5.3", "5.4", "5.5", "5.6", "5.7", "5.8"] {
        let library = read(with(&format!("VERSION {version} ; NAMESCASESENSITIVE ON ; BUSBITCHARS \"[]\" ; DIVIDERCHAR \"/\" ;")));
        assert_eq!((library.warnings, library.unsupported), (vec![], vec![]));
    }
    for version in ["5.2", "5.9", "6.0", "5", "5.08", "5.80", "5.+8", "58", "\"5.8\""] {
        assert!(refused(with(&format!("VERSION {version} ;"))).starts_with("at line 1: VERSION: "));
    }
    assert_eq!(read(with("")).warnings, ["the file has no VERSION and was read as version 5.8"]);

    for (header, expected) in [
        ("VERSION 5.8 ;\nVERSION 5.8 ;", "at line 2: VERSION: a second one in one file"),
        ("DIVIDERCHAR \"/\" ; DIVIDERCHAR \"/\" ;", "a second one in one file"),
        ("NAMESCASESENSITIVE YES ;", "expected ON or OFF, found \"YES\""),
        ("BUSBITCHARS \"[\" ;", "expected a string of two different characters, such as \"[]\", found the string \"[\""),
        ("BUSBITCHARS [] ;", "expected a string of two different characters, such as \"[]\", found \"[]\""),
        ("BUSBITCHARS \"||\" ;", "the two characters are the same"),
        ("DIVIDERCHAR \"//\" ;", "expected a string of one character"),
        ("DIVIDERCHAR \"\u{e9}\" ;", "expected a string of one character"),
    ] {
        let reason = refused(with(header));
        assert!(reason.contains(expected), "{header}: {reason}");
    }
    for statement in ["VERSION 5.8 ;", "NAMESCASESENSITIVE ON ;", "BUSBITCHARS \"[]\" ;", "DIVIDERCHAR \"/\" ;"] {
        let reason = refused(format!("{cells}{statement}\nEND LIBRARY"));
        assert!(reason.contains("at line 4") && reason.contains("it has to come before the first MACRO"), "{reason}");
    }
    let library = read(with("VERSION 5.8 ; BUSBITCHARS \"<>\" ; DIVIDERCHAR \"|\" ; NAMESCASESENSITIVE OFF ;"));
    let at = "at line 1";
    assert_eq!(not_kept(&library), [("BUSBITCHARS", 1, at), ("DIVIDERCHAR", 1, at), ("NAMESCASESENSITIVE OFF", 1, at)]);
}

#[test]
fn names_with_other_bus_characters_are_refused() {
    let with = |characters: &str, name: &str| format!("BUSBITCHARS \"{characters}\" ;\n{}", cell(&format!("PIN {name} END {name}")));
    assert_eq!(read(with("[]", "D[0]")).macros[0].pins[0].name, "D[0]");
    assert_eq!(read(with("[]", "D<0>")).macros[0].pins[0].name, "D<0>");
    assert_eq!(read(with("<>", "D")).macros[0].pins[0].name, "D");
    for name in ["D<0>", "D[0]", "D>"] {
        let reason = refused(with("<>", name));
        assert!(reason.contains(&format!("the pin name \"{name}\" has bus characters in it. The file sets them to \"<>\"")), "{reason}");
    }
}

#[test]
fn names_that_differ_only_in_case_are_refused_where_they_may_be_one() {
    let two = |header: &str, first: &str, second: &str| format!("{header}\nMACRO A\nSIZE 1 BY 1 ;\n{first}\n{second}\nEND LIBRARY\n");
    let pairs = [
        ("END A", "MACRO a SIZE 1 BY 1 ; END a", "macro names \"A\" and \"a\""),
        ("PIN Q END Q", "PIN q END q END A", "pin names \"Q\" and \"q\""),
        ("OBS LAYER M1 ; END", "OBS LAYER m1 ; END END A", "layer names \"M1\" and \"m1\""),
    ];
    let mut layers = layers();
    layers.insert("m1".into(), LefLayer::Native(M2));
    for (first, second, expected) in pairs {
        for header in ["VERSION 5.6 ;", "VERSION 5.5 ; NAMESCASESENSITIVE ON ;", "NAMESCASESENSITIVE ON ;"] {
            let text = two(header, first, second);
            assert!(read_lef(text.as_bytes(), &layers).is_ok(), "{text}");
        }
        for header in ["VERSION 5.5 ;", "", "VERSION 5.8 ; NAMESCASESENSITIVE OFF ;"] {
            let result = read_lef(two(header, first, second).as_bytes(), &layers);
            assert!(matches!(&result, Err(Refusal::Unsupported { reason, .. }) if reason.contains(expected)), "{header}: {result:?}");
        }
    }
}

#[test]
fn what_the_design_has_no_place_for_is_counted_by_kind() {
    let on_macro = ["EEQ INV_X2", "LEQ INV_X2", "SOURCE USER", "SOURCE GENERATE", "SOURCE BLOCK", "FIXEDMASK"];
    for statement in on_macro {
        let library = read(cell(&format!("{statement} ;")));
        let name = statement.split(' ').next().unwrap_or_default();
        assert_eq!(library.macros, [bare("A")]);
        assert_eq!(not_kept(&library), [(format!("{name} on MACRO").as_str(), 1, "at line 4 in macro \"A\"")]);
        assert!(refused(cell(&format!("{statement} EXTRA ;"))).contains(&format!("{name}: expected ")));
        assert!(refused(cell(statement)).contains(&format!("{name}: expected ")));
        assert!(refused(pinned(&format!("{statement} ;"))).contains("in a PIN is not supported"));
    }
    let on_pin = [
        "TAPERRULE WIDE",
        "NETEXPR \"power VDD\"",
        "SUPPLYSENSITIVITY VPB",
        "GROUNDSENSITIVITY VNB",
        "MUSTJOIN A2",
        "ANTENNAMODEL OXIDE1",
        "ANTENNAMODEL OXIDE32",
        "ANTENNASIZE 1.5",
        "ANTENNAMETALAREA 1.5 LAYER M1",
        "ANTENNAMETALLENGTH 1.5 LAYER M1",
        "ANTENNAPARTIALMETALAREA 0.12345678 LAYER M1",
        "ANTENNAPARTIALMETALSIDEAREA 1",
        "ANTENNAPARTIALCUTAREA 1 LAYER V1",
        "ANTENNADIFFAREA 1e-9",
        "ANTENNAGATEAREA 0.126",
        "ANTENNAMAXAREACAR 1 LAYER M1",
        "ANTENNAMAXSIDEAREACAR 1 LAYER M1",
        "ANTENNAMAXCUTCAR 1 LAYER V1",
    ];
    for statement in on_pin {
        let library = read(pinned(&format!("{statement} ;")));
        let name = statement.split(' ').next().unwrap_or_default();
        assert_eq!(library.macros[0].pins, [pin("P", PinDirection::Input, vec![])]);
        assert_eq!(not_kept(&library), [(format!("{name} on PIN").as_str(), 1, "at line 6 in macro \"A\", pin \"P\"")]);
        assert!(refused(pinned(&format!("{statement} EXTRA ;"))).contains(&format!("{name}: expected ")));
        assert!(refused(pinned(statement)).contains(&format!("{name}: expected ")));
        assert!(refused(cell(&format!("{statement} ;"))).contains("in a MACRO is not supported"));
    }
    for statement in ["ANTENNAMODEL OXIDE0", "ANTENNAMODEL OXIDE33", "ANTENNAMODEL OXIDE+1", "ANTENNAGATEAREA x", "ANTENNAGATEAREA 1 M1", "NETEXPR a"]
    {
        assert!(refused(pinned(&format!("{statement} ;"))).contains(": expected "), "{statement}");
    }

    let lines = "ANTENNAGATEAREA 0.1 ;\n".repeat(1000);
    let library = read(pinned(&lines));
    assert_eq!(not_kept(&library), [("ANTENNAGATEAREA on PIN", 1000, "at line 6 in macro \"A\", pin \"P\"")]);
}

#[test]
fn a_density_block_is_counted_as_one() {
    let block = "DENSITY\nLAYER M1 ;\nRECT 0 0 1 1 45.5 ;\nRECT 1 0 2 1 0.0001 ;\nLAYER M2 ;\nEND";
    let library = read(cell(block));
    assert_eq!(library.macros, [bare("A")]);
    assert_eq!(not_kept(&library), [("DENSITY on MACRO", 1, "at line 4 in macro \"A\"")]);
    assert!(refused(cell(&format!("{block}\n{block}"))).starts_with("at line 10 in macro \"A\": DENSITY: a second one in one MACRO"));
    for (block, expected) in [
        ("DENSITY RECT 0 0 1 1 5 ; END", "the statement \"RECT\" in a DENSITY is not supported"),
        ("DENSITY LAYER M1 ; RECT 0 0 1 1 ; END", "expected a number, found \";\""),
        ("DENSITY LAYER M1 ; WIDTH 1 ; END", "the statement \"WIDTH\" in a DENSITY"),
    ] {
        assert!(refused(cell(block)).contains(expected));
    }
}

#[test]
fn properties_are_counted_and_later_syntax_by_name() {
    let library = read(cell("PROPERTY a 1 b \"x ; END A\" ;\nPROPERTY LEF58_X \"X ;\" LEF57_Y 2 ;\nPROPERTY LEF58_X \"X ;\" ;"));
    let later = |name: &str| format!("PROPERTY \"{name}\" on MACRO, which can change what the MACRO means");
    let (first, second) = ("at line 4 in macro \"A\"", "at line 5 in macro \"A\"");
    assert_eq!(not_kept(&library), [("PROPERTY on MACRO", 2, first), (&later("LEF58_X"), 2, second), (&later("LEF57_Y"), 1, second)]);
    let library = read(pinned("PROPERTY a b ;"));
    assert_eq!(not_kept(&library), [("PROPERTY on PIN", 1, "at line 6 in macro \"A\", pin \"P\"")]);

    // A semicolon that is missing before a statement would hide it.
    for hidden in ["END", "SIZE", "PIN", "OBS", "PROPERTY", "EEQ", "DENSITY", "CLASS"] {
        let reason = refused(cell(&format!("PROPERTY a b {hidden} c ;")));
        assert!(
            reason.ends_with(&format!("{hidden} is a statement and not the name of a property. A semicolon may be missing before it")),
            "{reason}"
        );
    }
    for hidden in ["END", "PORT", "USE", "PROPERTY", "ANTENNAGATEAREA"] {
        assert!(refused(pinned(&format!("PROPERTY a b {hidden} c ;"))).contains("is a statement and not the name of a property"));
    }
    for (statement, expected) in [
        ("PROPERTY ;", "PROPERTY: expected the name of a property, found \";\""),
        ("PROPERTY a ;", "PROPERTY: expected the value of property \"a\", found \";\""),
        ("PROPERTY a b c ;", "PROPERTY: expected the value of property \"c\", found \";\""),
        ("PROPERTY \"a\" b ;", "PROPERTY: expected the name of a property, found the string \"a\""),
    ] {
        assert!(refused(cell(statement)).ends_with(expected));
    }

    // A file with many names does not make a long report.
    let many: String = (0..100).map(|index| format!("PROPERTY LEF58_{index} 1 ;\n")).collect();
    let library = read(cell(&many));
    assert_eq!(library.unsupported.len(), 65);
    assert_eq!(not_kept(&library)[64], ("PROPERTY with more LEF57_ or LEF58_ names on MACRO", 36, "at line 68 in macro \"A\""));
}

#[test]
fn what_could_change_the_rest_is_refused_by_name() {
    let unknown =
        |word: &str, block: &str| format!("the statement \"{word}\" in {block} is not supported, and skipping it could change what the rest means");
    for word in ["ARRAY", "IRDROP", "NOISETABLE", "CORRECTIONTABLE", "&DEFINE", "RECT", "PIN", "TIMING", "DIELECTRIC"] {
        assert_eq!(refused(file(&format!("{word} x ;\n"))), format!("at line 2: {}", unknown(word, "the file")));
    }
    for word in ["TIMING", "POWER", "GENERATE", "CLASSES", "LAYER", "PORT", "BEGINEXT"] {
        assert_eq!(refused(cell(&format!("{word} x ;"))), format!("at line 4 in macro \"A\": {}", unknown(word, "a MACRO")));
    }
    for word in ["CAPACITANCE", "RISETHRESH", "LEAKAGE", "OBS", "LAYER", "BEGINEXT"] {
        assert_eq!(refused(pinned(&format!("{word} 1 ;"))), format!("at line 6 in macro \"A\", pin \"P\": {}", unknown(word, "a PIN")));
    }
    assert!(refused(cell("OBS CLASS CORE ; END")).contains(&unknown("CLASS", "an OBS")));
    assert!(refused(pinned("PORT DIRECTION INPUT ; END")).contains(&unknown("DIRECTION", "a PORT")));
    let lower = "at line 4 in macro \"A\": the statement \"class\" in a MACRO is not supported, and skipping it could change what the rest means. \
                 Statements are read in upper case only";
    assert_eq!(refused(cell("class CORE ;")), lower);

    for (statement, expected) in [
        ("FOREIGN A 0 0 FS ;", "FOREIGN: orientation FS: the abstract would have other coordinates than the layout"),
        ("FOREIGN A 0 0 R0 ;", "FOREIGN: expected an orientation or \";\", found \"R0\""),
        ("FOREIGN A 0 ;", "FOREIGN: expected a number, found \";\""),
        ("FOREIGN A ;\nFOREIGN A 0 0 ;", "at line 5 in macro \"A\": FOREIGN: a second one in one MACRO, and the design holds"),
        ("SITE unit 0 0 N DO 2 BY 1 STEP 1 1 ;", "SITE: a pattern of sites, which the design has no place for"),
        ("SITE unit N ;", "SITE: expected \";\", found \"N\""),
        ("OBS LAYER M1 SPACING 0.1 ; END", "LAYER: SPACING changes what the shapes block"),
        ("OBS LAYER M1 DESIGNRULEWIDTH 0.1 ; END", "LAYER: DESIGNRULEWIDTH changes what the shapes block"),
        ("OBS LAYER M1 EXCEPTPGNET ; END", "LAYER: EXCEPTPGNET changes what the shapes block"),
        ("OBS LAYER M1 ; RECT MASK 1 0 0 1 1 ; END", "RECT: a MASK number: the design has no mask colours"),
        ("OBS LAYER M1 ; POLYGON MASK 1 0 0 1 0 1 1 ; END", "POLYGON: a MASK number"),
        ("OBS LAYER M1 ; WIDTH 1 ; PATH MASK 1 0 0 1 0 ; END", "PATH: a MASK number"),
        ("OBS VIA 0 0 V1_0 ; END", "VIA: a placed via: its shapes are in a VIA definition"),
        ("OBS LAYER M1 ; VIA ITERATE 0 0 V1_0 DO 1 BY 1 STEP 1 1 ; END", "VIA: a placed via"),
        ("PIN P PORT VIA 0 0 V1_0 ; END END P", "pin \"P\": VIA: a placed via"),
        ("SIZE 1 BY 1 ;", "at line 4 in macro \"A\": SIZE: a second one in one MACRO"),
        ("CLASS CORE ; CLASS CORE ;", "CLASS: a second one in one MACRO"),
        ("ORIGIN 0 0 ; ORIGIN 0 0 ;", "ORIGIN: a second one in one MACRO"),
        ("SYMMETRY X ; SYMMETRY Y ;", "SYMMETRY: a second one in one MACRO"),
        ("PIN P DIRECTION INPUT ; DIRECTION INPUT ; END P", "DIRECTION: a second one in one PIN"),
        ("PIN P USE SIGNAL ; USE SIGNAL ; END P", "USE: a second one in one PIN"),
        ("PIN P SHAPE RING ; SHAPE RING ; END P", "SHAPE: a second one in one PIN"),
        ("PIN P END P\nPIN P END P", "at line 5 in macro \"A\": PIN: a second pin named \"P\""),
        ("PIN P END Q", "END: expected \"P\" after it, found \"Q\""),
        ("PIN END END END", "PIN: \"END\" is not a name: it cannot be END or end with a backslash"),
        ("PIN P\\ END P\\", "PIN: \"P\\\\\" is not a name"),
        ("OBS LAYER M1 ; RECT 0 0 1 1 ; END OBS", "at line 5 in macro \"A\": the statement \"A\" in a MACRO is not supported"),
        ("PIN P ; END P", "expected a statement, found \";\""),
        ("CLASS CORE ; ;", "expected a statement, found \";\""),
    ] {
        let reason = refused(cell(statement));
        assert!(reason.contains(expected), "{statement}: {reason}");
    }
    assert_eq!(refused(file("MACRO A\nEND A")), "at line 2 in macro \"A\": the MACRO has no SIZE");
    for size in ["0 BY 1", "1 BY 0", "-1 BY 1"] {
        assert!(refused(file(&format!("MACRO A SIZE {size} ; END A"))).ends_with("SIZE: both numbers have to be more than 0"));
    }
    let twice = refused(file("MACRO A SIZE 1 BY 1 ; END A\nMACRO A\nSIZE 1 BY 1 ; END A"));
    assert_eq!(twice, "at line 3: MACRO: a second macro named \"A\"");
}

#[test]
fn problems_of_the_text_itself_have_a_line_too() {
    let body = blocking("RECT 0 0 1 1 ;");
    for (from, to, expected) in [
        ("RECT 0 0", "RECT 0 0;1", "at line 6 in macro \"A\": RECT: the word \"0;1\" has a semicolon in it"),
        ("RECT 0 0", "\n\u{a0} RECT 0 0", "at line 7 in macro \"A\": the word \"\\u{a0}\" has a character that is not printable ASCII in it"),
        ("RECT 0 0", "\n\rRECT 0 0", "at line 7 in macro \"A\": a carriage return without a line feed after it"),
        ("OBS", "PROPERTY a \"b ;\nOBS", "at line 4 in macro \"A\": PROPERTY: a string without a closing quote"),
    ] {
        let reason = refused(body.replace(from, to));
        assert!(reason.starts_with(expected), "{reason}");
    }
    let mark = refused(format!("\u{feff}{body}"));
    assert_eq!(mark, "at line 1: the file starts with a UTF-8 byte order mark. Save it as plain ASCII");
    assert_eq!(
        refused(""),
        "at line 1: the file ends without END LIBRARY, so it may be cut off. If it is complete, add END LIBRARY as its last line"
    );
}

#[test]
fn long_names_are_shortened_in_messages() {
    let name = "N".repeat(MAX_POINTS.min(2048));
    let text = format!("VERSION 5.8 ;\nMACRO {name}\nSIZE 1 BY 1 ;\nPIN {name}\nPORT END\nEND {name}\nEEQ {name} ;\nEND {name}\nEND LIBRARY");
    let library = read(&text);
    assert_eq!((library.macros[0].name.len(), library.macros[0].pins[0].name.len()), (2048, 2048));
    assert!(library.warnings.iter().chain(library.unsupported.iter().map(|record| &record.location)).all(|text| text.len() < 600));
    let reason = refused(text.replace("PORT END", "PORT LAYER END"));
    assert!(reason.contains("N\"...") && reason.len() < 700, "{}", reason.len());
}

#[test]
fn the_size_of_a_file_is_limited_before_memory_is_used() {
    let small = |limits: Limits, text: &str| match read_within(text.as_bytes(), &layers(), limits) {
        Ok(library) => Ok(library.macros.len()),
        Err(Refusal::Unsupported { reason, .. }) => Err(reason),
        Err(other) => panic!("{other}"),
    };
    let text = cell("SITE unit ; PIN P DIRECTION INPUT ; END P FOREIGN F ; OBS LAYER M1 ;\nRECT 0 0 1 1 ;\nWIDTH 1 ; PATH 0 0 1 0 ; END");
    let exact = Limits { text: text.len() as u64, names: 3, name_bytes: 7, shapes: 2, points: 2, iterated: 0 };
    assert_eq!(small(exact, &text), Ok(1));
    let limit = |what: &str| Err(format!("{what}, which is the limit"));
    assert_eq!(small(Limits { text: exact.text - 1, ..exact }, &text), limit(&format!("the file has more than {} bytes", exact.text - 1)));
    let place = "at line 4 in macro \"A\": ";
    assert_eq!(small(Limits { names: 2, ..exact }, &text), limit(&format!("{place}PIN: the file has more than 2 macros, pins and sites")));
    assert_eq!(small(Limits { name_bytes: 6, ..exact }, &text), limit(&format!("{place}FOREIGN: the file has more than 6 bytes of names")));
    let place = "at line 6 in macro \"A\": ";
    assert_eq!(small(Limits { shapes: 1, ..exact }, &text), limit(&format!("{place}PATH: the file has more than 1 shapes")));
    assert_eq!(small(Limits { points: 1, ..exact }, &text), limit(&format!("{place}PATH: the file has more than 1 points of polygons and paths")));

    // Every copy counts.
    let copies = cell("OBS LAYER M1 ; WIDTH 1 ;\nPATH ITERATE 0 0 1 0 DO 2 BY 3 STEP 5 5 ;\nEND");
    let exact = Limits { shapes: 6, points: 12, ..LIMITS };
    assert_eq!(small(exact, &copies), Ok(1));
    assert_eq!(small(Limits { shapes: 5, ..exact }, &copies), limit("at line 5 in macro \"A\": PATH: the file has more than 5 shapes"));
    let points = "at line 5 in macro \"A\": PATH: the file has more than 11 points of polygons and paths";
    assert_eq!(small(Limits { points: 11, ..exact }, &copies), limit(points));

    // An input without an end is read no further than the limit.
    let mut endless = io::repeat(b' ').take(1 << 20);
    let result = read_within(&mut endless, &layers(), Limits { text: 1000, ..LIMITS });
    assert!(matches!(&result, Err(Refusal::Unsupported { reason, .. }) if reason == "the file has more than 1000 bytes, which is the limit"));
    assert_eq!(endless.limit(), (1 << 20) - 1001);
}

#[test]
fn a_failing_input_is_reported() {
    struct Broken;
    impl Read for Broken {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::other("the drive is gone"))
        }
    }
    assert!(matches!(read_lef(Broken, &layers()), Err(Refusal::Io { what: WHAT, .. })));
}
