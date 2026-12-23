use std::io;

use siliconcraft_database::{LibraryId, PinAttributes, PortDirection, ViewId};
use siliconcraft_geometry::{Rect, Transform};

use super::read::read_within;
use super::*;

mod damage;
mod round_trip;

pub(super) const M1: LayerId = LayerId(11);
pub(super) const M2: LayerId = LayerId(12);
pub(super) const V1: LayerId = LayerId(13);

/// The layers of the test files. `OVERLAP` is left out, as a cell library usually needs.
pub(super) fn layers() -> BTreeMap<String, LefLayer> {
    let native = [("M1", M1), ("M2", M2), ("V1", V1)].map(|(name, layer)| (name.to_owned(), LefLayer::Native(layer)));
    native.into_iter().chain([("OVERLAP".to_owned(), LefLayer::LeaveOut)]).collect()
}

fn layer_names() -> BTreeMap<LayerId, String> {
    BTreeMap::from([(M1, "M1".into()), (M2, "M2".into()), (V1, "V1".into())])
}

#[track_caller]
pub(super) fn read(text: impl AsRef<[u8]>) -> LefLibrary {
    let text = text.as_ref();
    read_lef(text, &layers()).unwrap_or_else(|refusal| panic!("{refusal}\n{}", String::from_utf8_lossy(text)))
}

/// Why a file is refused.
#[track_caller]
pub(super) fn refused(text: impl AsRef<[u8]>) -> String {
    let text = text.as_ref();
    match read_lef(text, &layers()) {
        Err(Refusal::Invalid { what: "formats::read_lef", reason } | Refusal::Unsupported { what: "formats::read_lef", reason }) => reason,
        other => panic!("expected a refusal with a reason, not {other:?}\n{}", String::from_utf8_lossy(text)),
    }
}

pub(super) fn rect(x0: i64, y0: i64, x1: i64, y1: i64) -> Geometry {
    Geometry::Rect(area(x0, y0, x1, y1))
}

pub(super) fn area(x0: i64, y0: i64, x1: i64, y1: i64) -> Rect {
    Rect { min: Point { x: x0, y: y0 }, max: Point { x: x1, y: y1 } }
}

fn points(points: &[(i64, i64)]) -> Vec<Point> {
    points.iter().map(|&(x, y)| Point { x, y }).collect()
}

pub(super) fn polygon(corners: &[(i64, i64)]) -> Geometry {
    Geometry::Polygon(Polygon { points: points(corners) })
}

pub(super) fn wire(corners: &[(i64, i64)], width: i64) -> Geometry {
    Geometry::Path(Path { points: points(corners), width, end: PathEnd::HalfWidth })
}

pub(super) fn pin(name: &str, direction: PinDirection, ports: Vec<Vec<(LayerId, Geometry)>>) -> PinDefinition {
    PinDefinition { name: name.into(), attributes: PinAttributes { direction, usage: PinUse::Signal, shape: None }, ports }
}

/// A cell of 10 by 10 micrometres with nothing in it.
pub(super) fn bare(name: &str) -> AbstractDefinition {
    AbstractDefinition {
        name: name.into(),
        outline: area(0, 0, 10_000, 10_000),
        foreign: None,
        class: None,
        symmetry: Symmetry::default(),
        sites: vec![],
        pins: vec![],
        obstructions: vec![],
    }
}

/// A file that uses every part of an abstract.
pub(super) const EXAMPLE: &str = r#"# Two cells that were written for these tests.
VERSION 5.8 ;
BUSBITCHARS "[]" ;
DIVIDERCHAR "/" ;

MACRO INV_X1
  CLASS CORE ;
  FOREIGN INV_X1 0 0 ;
  ORIGIN 0 0 ;
  SIZE 0.46 BY 2.72 ;
  SYMMETRY X Y ;
  SITE unit ;
  SITE unit_double ;
  PIN A[0]
    DIRECTION INPUT ;
    USE CLOCK ;
    PORT
      LAYER M1 ;
        RECT 0.1 1 0.27 1.325 ;
    END
  END A[0]
  PIN VPWR
    DIRECTION INOUT ;
    USE POWER ;
    SHAPE ABUTMENT ;
    PORT
      LAYER M1 ;
        RECT 0 2.635 0.46 2.805 ;
      LAYER M2 ;
        WIDTH 0.48 ;
        PATH 0.1 2.72 0.36 2.72 ;
    END
    PORT
      LAYER M1 ;
        POLYGON 0 0 0.2 0 0.2 0.1 0.1 0.2 0 0.2 ;
    END
  END VPWR
  OBS
    LAYER M1 ;
      RECT 0 0 0.46 0.085 ;
    LAYER V1 ;
      RECT 0.145 0.1 0.315 0.27 ;
  END
END INV_X1

MACRO FILL
  ORIGIN 0.1 -0.005 ;
  SIZE 0.46 BY 2.72 ;
END FILL

END LIBRARY
"#;

pub(super) fn example() -> Vec<AbstractDefinition> {
    let supply = PinAttributes { direction: PinDirection::InOut, usage: PinUse::Power, shape: Some(PinShape::Abutment) };
    let corner = polygon(&[(0, 0), (200, 0), (200, 100), (100, 200), (0, 200)]);
    let mut input = pin("A[0]", PinDirection::Input, vec![vec![(M1, rect(100, 1000, 270, 1325))]]);
    input.attributes.usage = PinUse::Clock;
    let inverter = AbstractDefinition {
        outline: area(0, 0, 460, 2720),
        foreign: Some("INV_X1".into()),
        class: Some(CellClass::Core),
        symmetry: Symmetry { x: true, y: true, r90: false },
        sites: vec!["unit".into(), "unit_double".into()],
        pins: vec![
            input,
            PinDefinition {
                name: "VPWR".into(),
                attributes: supply,
                ports: vec![vec![(M1, rect(0, 2635, 460, 2805)), (M2, wire(&[(100, 2720), (360, 2720)], 480))], vec![(M1, corner)]],
            },
        ],
        obstructions: vec![(M1, rect(0, 0, 460, 85)), (V1, rect(145, 100, 315, 270))],
        ..bare("INV_X1")
    };
    vec![inverter, AbstractDefinition { outline: area(-100, 5, 360, 2725), ..bare("FILL") }]
}

/// A database with these abstracts in one library, and the options that write all of them.
fn stored(definitions: &[AbstractDefinition]) -> Result<(Database, LibraryId, LefOptions)> {
    let mut database = Database::new()?;
    let library = database.create_library("cells")?;
    let views = definitions.iter().map(|definition| database.append_abstract(library, definition)).collect::<Result<Vec<_>>>()?;
    let cells = views.into_iter().map(|view| Ok(database.view(view)?.cell)).collect::<Result<_>>()?;
    Ok((database, library, LefOptions { cells, layer_map: layer_names() }))
}

fn abstract_view(database: &Database, cell: CellId) -> Result<ViewId> {
    database.find_view(cell, ViewKind::Abstract)?.ok_or(Refusal::overflow("test"))
}

#[test]
fn every_wording_is_in_its_table_once() {
    fn distinct<T: std::fmt::Debug>(table: &[(T, &str)], count: usize) {
        let values: BTreeSet<_> = table.iter().map(|(value, _)| format!("{value:?}")).collect();
        let words: BTreeSet<_> = table.iter().map(|(_, words)| *words).collect();
        assert_eq!((values.len(), words.len(), table.len()), (count, count, count));
        assert!(words.iter().all(|words| words.split(' ').all(is_name) && words.split(' ').count() <= 2));
    }
    // A new variant without wording would be written as an empty statement. These numbers are those of the enums.
    distinct(CLASSES, 26);
    distinct(DIRECTIONS, 5);
    distinct(USES, 5);
    distinct(SHAPES, 3);
}

#[test]
fn a_file_is_written_byte_for_byte() -> Result<()> {
    let (database, _, options) = stored(&example())?;
    let text = encode_lef(&database, &options)?;
    // The example without its comment, with a LAYER before each WIDTH and the zeros that the writer leaves out.
    let expected = r#"VERSION 5.8 ;
BUSBITCHARS "[]" ;
DIVIDERCHAR "/" ;

MACRO INV_X1
  CLASS CORE ;
  FOREIGN INV_X1 0 0 ;
  ORIGIN 0 0 ;
  SIZE 0.46 BY 2.72 ;
  SYMMETRY X Y ;
  SITE unit ;
  SITE unit_double ;
  PIN A[0]
    DIRECTION INPUT ;
    USE CLOCK ;
    PORT
      LAYER M1 ;
      RECT 0.1 1 0.27 1.325 ;
    END
  END A[0]
  PIN VPWR
    DIRECTION INOUT ;
    USE POWER ;
    SHAPE ABUTMENT ;
    PORT
      LAYER M1 ;
      RECT 0 2.635 0.46 2.805 ;
      LAYER M2 ;
      WIDTH 0.48 ;
      PATH 0.1 2.72 0.36 2.72 ;
    END
    PORT
      LAYER M1 ;
      POLYGON 0 0 0.2 0 0.2 0.1 0.1 0.2 0 0.2 ;
    END
  END VPWR
  OBS
    LAYER M1 ;
    RECT 0 0 0.46 0.085 ;
    LAYER V1 ;
    RECT 0.145 0.1 0.315 0.27 ;
  END
END INV_X1

MACRO FILL
  ORIGIN 0.1 -0.005 ;
  SIZE 0.46 BY 2.72 ;
END FILL

END LIBRARY
"#;
    assert_eq!(String::from_utf8_lossy(&text), expected);
    let mut output = Vec::new();
    write_lef(&database, &options, &mut output)?;
    assert_eq!(output, text);
    let again = read(&text);
    assert_eq!((again.macros, again.warnings, again.unsupported), (example(), vec![], vec![]));
    Ok(())
}

#[test]
fn the_layer_and_width_are_repeated_when_a_reader_forgets_them() -> Result<()> {
    let wire = |width| wire(&[(0, 0), (0, 500)], width);
    let obstructions = vec![(M1, wire(100)), (M1, rect(0, 0, 1, 1)), (M1, wire(100)), (M1, wire(101)), (M2, wire(101)), (M1, wire(101))];
    let (database, _, options) = stored(&[AbstractDefinition { obstructions, ..bare("A") }])?;
    let text = String::from_utf8_lossy(&encode_lef(&database, &options)?).into_owned();
    let block: Vec<_> = text.lines().skip_while(|line| *line != "  OBS").skip(1).take_while(|line| *line != "  END").map(str::trim).collect();
    let path = "PATH 0 0 0 0.5 ;";
    let expected = [
        "LAYER M1 ;",
        "WIDTH 0.1 ;",
        path,
        "RECT 0 0 0.001 0.001 ;",
        path,
        "WIDTH 0.101 ;",
        path,
        "LAYER M2 ;",
        "WIDTH 0.101 ;",
        path,
        "LAYER M1 ;",
        "WIDTH 0.101 ;",
        path,
    ];
    assert_eq!(block, expected);
    Ok(())
}

#[test]
fn long_polygons_continue_on_the_next_line() -> Result<()> {
    // A comb with 17 teeth, which has 68 points.
    let teeth = (0..17).rev().flat_map(|tooth| [(4 * tooth + 2, 1), (4 * tooth + 2, 9), (4 * tooth, 9), (4 * tooth, 1)]);
    let mut comb = vec![(0, 0), (66, 0)];
    comb.extend(teeth.filter(|&point| point != (0, 1)));
    let definition = AbstractDefinition { obstructions: vec![(M1, polygon(&comb))], ..bare("COMB") };
    let (database, _, options) = stored(std::slice::from_ref(&definition))?;
    let text = encode_lef(&database, &options)?;
    assert!(text.split(|&byte| byte == b'\n').all(|line| line.len() < 160));
    assert_eq!(read(&text).macros, [definition]);
    Ok(())
}

#[test]
fn cells_are_written_in_the_order_of_their_ids() -> Result<()> {
    let names = ["C", "A", "B"];
    let (database, _, mut options) = stored(&names.map(bare))?;
    let text = encode_lef(&database, &options)?;
    options.cells.reverse();
    assert_eq!(encode_lef(&database, &options)?, text);
    assert_eq!(read(&text).macros, names.map(bare));
    options.cells.truncate(1);
    assert_eq!(read(encode_lef(&database, &options)?).macros, [bare("B")]);
    Ok(())
}

/// Where a shape of a placed cell lands, with the lower left corner of the cell's outline on `at`.
fn placed(definition: &AbstractDefinition, at: Point) -> Result<Vec<Geometry>> {
    let (mut database, library, options) = stored(std::slice::from_ref(definition))?;
    let parent = database.create_cell(library, "PARENT")?;
    let view = database.add_view(parent, ViewKind::Abstract)?;
    let corner = definition.outline.min;
    let transform = Transform { offset: Point { x: at.x - corner.x, y: at.y - corner.y }, ..Transform::default() };
    database.place_instance(view, options.cells[0], "I0", transform)?;
    Ok(database.flatten(view)?.into_iter().map(|shape| shape.shape.geometry).collect())
}

/// The numbers here were worked out by hand from the rule of the format: `ORIGIN` is added to the coordinates of
/// the macro, and what is then on (0, 0) lands on the placement point.
#[test]
fn a_placed_cell_lands_where_the_format_puts_it() -> Result<()> {
    let macro_with = |body: &str| read(format!("VERSION 5.8 ;\nMACRO INV\n{body}\nEND INV\nEND LIBRARY\n")).macros.remove(0);
    let at = Point { x: 10_000, y: 20_000 };
    let pin_at = |shape: &str| format!("PIN A DIRECTION INPUT ; PORT LAYER M1 ; RECT {shape} ; END END A OBS LAYER M2 ; RECT {shape} ; END");

    // The layout has its left power rail at x = -230. The file moves everything by 230 to start at 0.
    let first = format!("FOREIGN INV -0.23 -0.23 ;\nORIGIN 0.23 0.23 ;\nSIZE 1.38 BY 2.72 ;\n{}", pin_at("-0.23 0 1.15 0.1"));
    let inverter = macro_with(&first);
    assert_eq!(inverter.outline, area(-230, -230, 1150, 2490));
    assert_eq!(inverter.foreign.as_deref(), Some("INV"));
    assert_eq!(inverter.pins[0].ports, [[(M1, rect(-230, 0, 1150, 100))]]);
    assert_eq!(inverter.obstructions, [(M2, rect(-230, 0, 1150, 100))]);
    assert_eq!(placed(&inverter, at)?, [rect(10_000, 20_230, 11_380, 20_330), rect(10_000, 20_230, 11_380, 20_330)]);

    // The same cell in coordinates that start at 0, and with its statements in another order.
    let moved = format!("ORIGIN 0 0 ;\nFOREIGN INV -0.23 -0.23 ;\nSIZE 1.38 BY 2.72 ;\n{}", pin_at("0 0.23 1.38 0.33"));
    assert_eq!(macro_with(&moved), inverter);
    let last = format!("{}\nSIZE 1.38 BY 2.72 ;\nORIGIN 0.23 0.23 ;\nFOREIGN INV -0.23 -0.23 N ;", pin_at("-0.23 0 1.15 0.1"));
    assert_eq!(macro_with(&last), inverter);

    // The structure starts below and to the left of the cell.
    let foreign = macro_with(&format!("FOREIGN EFG 2 3 ; ORIGIN 0 0 ; SIZE 10 BY 40 ; {}", pin_at("0 0 1 1")));
    assert_eq!(foreign.outline, area(2000, 3000, 12_000, 43_000));
    assert_eq!(foreign.foreign.as_deref(), Some("EFG"));
    assert_eq!(foreign.obstructions, [(M2, rect(2000, 3000, 3000, 4000))]);
    assert_eq!(placed(&foreign, at)?[0], rect(10_000, 20_000, 11_000, 21_000));

    // Without FOREIGN the coordinates stay. What is on (0, 1) lands on the placement point.
    for origin in ["ORIGIN 0 -1 ; SIZE 10 BY 40 ;", "SIZE 10 BY 40 ; ORIGIN 0 -1 ;"] {
        let own = macro_with(&format!("{} {origin}", pin_at("0 1 2 3")));
        assert_eq!((own.outline, own.foreign.as_deref()), (area(0, 1000, 10_000, 41_000), None));
        assert_eq!(own.obstructions, [(M2, rect(0, 1000, 2000, 3000))]);
        assert_eq!(placed(&own, at)?[0], rect(10_000, 20_000, 12_000, 22_000));
    }
    Ok(())
}

/// The refusal of an export, which leaves the output empty.
#[track_caller]
fn not_written(database: &Database, options: &LefOptions) -> String {
    let mut output = Vec::new();
    let result = write_lef(database, options, &mut output);
    assert_eq!(output, b"");
    match result {
        Err(Refusal::Invalid { reason, .. } | Refusal::Unsupported { reason, .. }) => reason,
        other => panic!("expected a refusal with a reason, not {other:?}"),
    }
}

#[test]
fn an_export_needs_cells_with_abstracts() -> Result<()> {
    let (mut database, library, mut options) = stored(&[bare("A")])?;
    let cell = options.cells[0];
    options.cells = vec![];
    assert_eq!(not_written(&database, &options), "select at least one cell with an abstract view");
    options.cells = vec![cell, cell];
    assert_eq!(not_written(&database, &options), "a cell is selected more than once");

    let layout = database.create_cell(library, "LAYOUT")?;
    database.add_view(layout, ViewKind::Layout)?;
    options.cells = vec![cell, layout];
    assert_eq!(not_written(&database, &options), "cell \"LAYOUT\": it has no abstract view");
    let drawn = database.create_cell(library, "DRAWN")?;
    database.add_view(drawn, ViewKind::Abstract)?;
    options.cells = vec![drawn];
    assert!(not_written(&database, &options).starts_with("cell \"DRAWN\": its abstract view has no outline"));

    let other = database.create_library("other")?;
    let twin = database.append_abstract(other, &bare("A"))?;
    options.cells = vec![cell, database.view(twin)?.cell];
    assert_eq!(not_written(&database, &options), "cell \"A\": another selected cell has the same name");
    options.cells = vec![CellId(u64::MAX)];
    assert!(encode_lef(&database, &options).is_err());
    Ok(())
}

#[test]
fn shapes_that_would_read_back_as_others_are_refused() -> Result<()> {
    let path = |points: &[(i64, i64)], width, end| Geometry::Path(Path { width, end, points: self::points(points) });
    let straight = [(0, 0), (0, 500)];
    let cases = [
        (rect(5, 0, 5, 9), "rectangle that starts at (5, 0) nm has no area"),
        (polygon(&[(7, 8), (7, 20), (20, 20), (20, 8)]), "polygon that starts at (7, 8) nm cannot be written: it runs clockwise"),
        (polygon(&[(0, 0), (9, 0), (9, 0), (9, 9)]), "it runs clockwise, touches itself, repeats a point"),
        (polygon(&[(0, 0), (9, 0), (20, 0), (9, 0), (9, 9), (0, 9)]), "or has a spike"),
        (polygon(&[(0, 0), (9, 0), (9, 9), (5, 9), (5, 5), (5, 9), (0, 9)]), "or has a spike"),
        (polygon(&[(0, 0), (20, 0), (20, 20), (10, 20), (10, 0), (5, 0), (5, 9), (0, 9)]), "touches itself"),
        (polygon(&[(0, 0), (9, 0), (9, 5)]), "it has an edge at another angle than 0, 45 or 90 degrees"),
        (polygon(&[(0, 0), (9, 0), (20, 0)]), "it encloses no area"),
        (polygon(&[(0, 0), (20, 20), (20, 0), (0, 20)]), "it touches itself and has edges at 45 degrees"),
        (polygon(&[(0, 0), (9, 0), (9, 9), (0, 9), (0, 0), (9, 0), (9, 9), (0, 9)]), "it winds around some area twice"),
        (polygon(&[(i64::MIN, i64::MIN), (i64::MAX, i64::MIN), (i64::MAX, i64::MAX), (i64::MAX - 1, i64::MAX)]), "too far apart"),
        (path(&straight, 10, PathEnd::Flush), "wire that starts at (0, 0) nm does not end half its width after its last points"),
        (path(&straight, 10, PathEnd::Round), "does not end half its width"),
        (path(&straight, 10, PathEnd::Extended { begin: 5, end: 5 }), "does not end half its width"),
        (path(&straight, 0, PathEnd::HalfWidth), "has no width"),
        (path(&[(0, 0)], 10, PathEnd::HalfWidth), "has fewer than two points"),
        (path(&[(0, 0), (0, 0)], 10, PathEnd::HalfWidth), "a sloped segment, or one without length"),
        (path(&[(0, 0), (5, 5)], 10, PathEnd::HalfWidth), "a sloped segment, or one without length"),
        (path(&[(0, 0); 8192], 10, PathEnd::HalfWidth), "has 8192 points, and the limit is 8191"),
        (Geometry::Polygon(Polygon { points: vec![Point::default(); 8192] }), "has 8192 points, and the limit is 8191"),
        (Geometry::Label { at: Point::default(), text: "A".into() }, "label \"A\""),
    ];
    for (geometry, expected) in cases {
        for on_pin in [false, true] {
            let (mut database, _, options) = stored(&example())?;
            let view = abstract_view(&database, options.cells[0])?;
            let shape = database.insert_shape(view, M2, geometry.clone())?;
            if on_pin {
                let net = database.view(view)?.ports.values().next().map(|port| port.net);
                database.assign_net(view, shape, net)?;
            }
            let reason = not_written(&database, &options);
            assert!(reason.contains(expected) && reason.starts_with("cell \"INV_X1\""), "{geometry:?}: {reason}");
            let names_pin = reason.contains("pin \"A[0]\"");
            assert!(names_pin == on_pin || matches!(geometry, Geometry::Label { .. }), "{reason}");
        }
    }
    Ok(())
}

#[test]
fn a_view_that_is_no_longer_an_abstract_is_refused() -> Result<()> {
    let (mut database, _, options) = stored(&example())?;
    let view = abstract_view(&database, options.cells[0])?;
    let net = database.create_net(view, "LOOSE")?;
    assert!(not_written(&database, &options).contains("net \"LOOSE\" is global or has no port of the same name"));
    database.create_port(view, "OTHER", net, PortDirection::Input)?;
    assert!(not_written(&database, &options).contains("port \"OTHER\" needs a net of its own with the same name"));
    Ok(())
}

#[test]
fn names_that_the_format_cannot_hold_are_refused() -> Result<()> {
    let long = "n".repeat(MAX_WORD + 1);
    for name in ["a b", "a;b", "#a", "a#", "a\"b", "a\\", "END", "caf\u{e9}", "a\tb", "a\u{7f}", &long] {
        assert!(!is_name(name));
        let input = pin(name, PinDirection::Input, vec![]);
        let cases = [
            ("macro", bare(name)),
            ("FOREIGN", AbstractDefinition { foreign: Some(name.into()), ..bare("A") }),
            ("site", AbstractDefinition { sites: vec![name.into()], ..bare("A") }),
            ("pin", AbstractDefinition { pins: vec![input], ..bare("A") }),
        ];
        for (what, definition) in cases {
            let (database, _, options) = stored(&[bare("FIRST"), definition])?;
            let reason = not_written(&database, &options);
            assert!(reason.contains(&format!("LEF cannot hold the {what} name")) && reason.len() < 900, "{name}: {reason}");
        }
        let (database, _, mut options) = stored(&example())?;
        options.layer_map.insert(V1, name.into());
        assert!(not_written(&database, &options).contains("LEF cannot hold the layer name"));
    }
    assert!(!is_name(""));
    for name in ["n", "VDD!", "a[0]<1>", "a\\b", "\\a", "$1/x.y|z", "END1", "end", "MACRO", "-", "0", "'", &long[..MAX_WORD]] {
        assert!(is_name(name), "{name}");
        let both = AbstractDefinition { foreign: Some(name.into()), sites: vec![name.into()], ..bare(name) };
        let definition = AbstractDefinition { pins: vec![pin(name, PinDirection::Input, vec![])], ..both };
        let (database, _, options) = stored(std::slice::from_ref(&definition))?;
        assert_eq!(read(encode_lef(&database, &options)?).macros, [definition]);
    }
    Ok(())
}

#[test]
fn every_used_layer_needs_a_name_of_its_own() -> Result<()> {
    let (database, _, mut options) = stored(&example())?;
    options.layer_map.remove(&V1);
    assert_eq!(not_written(&database, &options), "cell \"INV_X1\": native layer 13 has no LEF name in the layer map");
    options.layer_map.insert(V1, "M1".into());
    assert_eq!(not_written(&database, &options), "cell \"INV_X1\": native layers 11 and 13 both map to \"M1\"");
    // A layer that is not used can have any name.
    options.layer_map.insert(V1, "V1".into());
    options.layer_map.insert(LayerId(99), "M1".into());
    options.layer_map.insert(LayerId(98), "no name".into());
    assert!(encode_lef(&database, &options).is_ok());
    Ok(())
}

#[test]
fn an_area_that_the_format_cannot_give_is_refused() -> Result<()> {
    let with = |outline, foreign: Option<&str>| AbstractDefinition { outline, foreign: foreign.map(Into::into), ..bare("A") };
    for foreign in [None, Some("A")] {
        // ORIGIN is minus the corner, and SIZE is the distance to the other one.
        for outline in [area(i64::MIN, 0, 0, 1), area(0, i64::MIN, 1, 0), area(-2, 0, i64::MAX, 1), area(0, i64::MIN + 1, 1, 2)] {
            let (database, _, options) = stored(&[with(outline, foreign)])?;
            assert_eq!(not_written(&database, &options), "cell \"A\": its ORIGIN or SIZE does not fit the coordinate range");
        }
        for outline in [area(i64::MIN + 1, i64::MIN + 1, 0, -1), area(0, i64::MAX - 1, i64::MAX, i64::MAX)] {
            let definition = with(outline, foreign);
            let (database, _, options) = stored(std::slice::from_ref(&definition))?;
            assert_eq!(read(encode_lef(&database, &options)?).macros, [definition]);
        }
    }
    Ok(())
}

#[test]
fn a_file_that_could_not_be_read_back_for_its_size_is_not_written() -> Result<()> {
    let (database, _, options) = stored(&example())?;
    // Four names of cells and pins, two of sites, one FOREIGN, six shapes and seven points.
    let exact = Limits { names: 6, name_bytes: 6 + 4 + 4 + 4 + 4 + 11 + 6, shapes: 6, points: 7, iterated: 0, ..LIMITS };
    let text = encode_within(&database, &options, exact)?;
    let exact = Limits { text: text.len() as u64, ..exact };
    assert_eq!(encode_within(&database, &options, exact)?, text);
    assert_eq!(read_within(&text[..], &layers(), exact)?.macros, example());
    let smaller = [
        (Limits { names: 5, ..exact }, "macros, pins and sites"),
        (Limits { name_bytes: exact.name_bytes - 1, ..exact }, "bytes of names"),
        (Limits { shapes: 5, ..exact }, "5 shapes"),
        (Limits { points: 6, ..exact }, "6 points of polygons and paths"),
        (Limits { text: 100, ..exact }, "100 bytes"),
        (Limits { text: exact.text - 1, ..exact }, "bytes, which is the limit"),
    ];
    for (limits, expected) in smaller {
        for result in [encode_within(&database, &options, limits).map(|_| ()), read_within(&text[..], &layers(), limits).map(|_| ())] {
            assert!(matches!(&result, Err(Refusal::Unsupported { reason, .. }) if reason.contains(expected)), "{expected}: {result:?}");
        }
    }
    Ok(())
}

#[test]
fn a_failing_output_is_reported() -> Result<()> {
    struct Full;
    impl io::Write for Full {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::Error::other("the disk is full"))
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let (database, _, options) = stored(&example())?;
    let result = write_lef(&database, &options, Full);
    assert!(matches!(&result, Err(Refusal::Io { what: WHAT, .. })), "{result:?}");
    Ok(())
}
