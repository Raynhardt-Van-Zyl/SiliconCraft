//! Large and deeply nested layouts and large LEF files in a session, and how long it takes to import, edit,
//! undo, export and save them.
//!
//! The ignored tests print times. Run them in one thread and by hand:
//!
//! ```sh
//! SCALE=100000 cargo test --profile ci -p siliconcraft-engine --test scale -- --ignored --nocapture --test-threads 1
//! ```

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Instant;

use siliconcraft_database::{CellId, Database, Revision, ViewId, ViewKind};
use siliconcraft_engine::{Command, GdsLayer, GdsLimits, Geometry, LayerId, LefLayer, Origin, Refusal, Result, Session, Transaction};
use siliconcraft_formats::{read_gds, read_lef};
use siliconcraft_geometry::{Point, Rect};
use siliconcraft_layout::{merged_layer, shapes_on_layer};
use siliconcraft_pdk::{DesignRule, LayerDef, LayerPurpose, PdkLock, Permission, Qualification, Rule, Technology};

const METAL: LayerId = LayerId(1);
const GDS_METAL: GdsLayer = GdsLayer { layer: 1, datatype: 0 };

fn scale() -> usize {
    std::env::var("SCALE").ok().and_then(|text| text.parse().ok()).unwrap_or(100_000)
}

/// Run a step and print how long it took.
fn timed<T>(what: &str, step: impl FnOnce() -> Result<T>) -> Result<T> {
    let start = Instant::now();
    let result = step()?;
    println!("{:>9.1} ms  {what}", start.elapsed().as_secs_f64() * 1e3);
    Ok(result)
}

/// A temporary folder that is removed afterwards.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> std::io::Result<Self> {
        let path = std::env::temp_dir().join(format!("siliconcraft-scale-{}-{name}", std::process::id()));
        std::fs::create_dir(&path)?;
        Ok(Self(path))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn record(bytes: &mut Vec<u8>, code: u16, payload: &[u8]) {
    bytes.extend_from_slice(&u16::try_from(payload.len() + 4).unwrap_or(u16::MAX).to_be_bytes());
    bytes.extend_from_slice(&code.to_be_bytes());
    bytes.extend_from_slice(payload);
}

fn text(name: &str) -> Vec<u8> {
    let mut bytes = name.as_bytes().to_vec();
    bytes.resize(bytes.len().next_multiple_of(2), 0);
    bytes
}

fn xy(points: &[(i32, i32)]) -> Vec<u8> {
    points.iter().flat_map(|&(x, y)| [x.to_be_bytes(), y.to_be_bytes()]).flatten().collect()
}

const DATES: [u8; 24] = [0, 100, 0, 1, 0, 1, 0, 0, 0, 0, 0, 0, 0, 100, 0, 1, 0, 1, 0, 0, 0, 0, 0, 0];

fn library_header() -> Vec<u8> {
    let mut bytes = Vec::new();
    record(&mut bytes, 0x0002, &600i16.to_be_bytes());
    record(&mut bytes, 0x0102, &DATES);
    record(&mut bytes, 0x0206, b"LIB\0");
    record(&mut bytes, 0x0305, &[0x3e, 0x41, 0x89, 0x37, 0x4b, 0xc6, 0xa7, 0xf0, 0x39, 0x44, 0xb8, 0x2f, 0xa0, 0x9b, 0x5a, 0x53]);
    bytes
}

fn boundary(bytes: &mut Vec<u8>, points: &[(i32, i32)]) {
    record(bytes, 0x0800, &[]);
    record(bytes, 0x0d02, &[0, 1]);
    record(bytes, 0x0e02, &[0, 0]);
    record(bytes, 0x1003, &xy(points));
    record(bytes, 0x1100, &[]);
}

/// A GDSII stream of `structures`, each with a number of squares and the structures it places.
fn stream(structures: impl Iterator<Item = (usize, usize, Vec<usize>)>) -> Vec<u8> {
    let mut bytes = library_header();
    for (name, squares, places) in structures {
        record(&mut bytes, 0x0502, &DATES);
        record(&mut bytes, 0x0606, &text(&format!("cell_{name}")));
        for index in 0..squares {
            let (x, y) = ((index % 1000) as i32 * 20, (index / 1000) as i32 * 20);
            boundary(&mut bytes, &[(x, y), (x + 10, y), (x + 10, y + 10), (x, y + 10), (x, y)]);
        }
        for (index, master) in places.into_iter().enumerate() {
            record(&mut bytes, 0x0a00, &[]);
            record(&mut bytes, 0x1206, &text(&format!("cell_{master}")));
            record(&mut bytes, 0x1003, &xy(&[((index % 1000) as i32 * 20, (index / 1000) as i32 * 20)]));
            record(&mut bytes, 0x1100, &[]);
        }
        record(&mut bytes, 0x0700, &[]);
    }
    record(&mut bytes, 0x0400, &[]);
    bytes
}

fn first_layout(database: &Database) -> Result<(CellId, ViewId)> {
    let cell = database.libraries().find_map(|library| library.cells.first()).copied().ok_or_else(|| Refusal::invalid("test", "no cell"))?;
    let view = database.find_view(cell, ViewKind::Layout)?.ok_or_else(|| Refusal::invalid("test", "no layout"))?;
    Ok((cell, view))
}

fn edit(session: &mut Session, commands: Vec<Command>) -> Result<Revision> {
    let base = session.database()?.revision()?;
    Ok(session.execute(Transaction { label: "edit".into(), origin: Origin::Person, base, commands })?.revision)
}

/// A technology with one metal layer and these rules.
fn metal_technology(rules: Vec<Rule>) -> Technology {
    let metal = LayerDef { id: METAL, name: "metal".into(), gds: GDS_METAL, purpose: LayerPurpose::Drawing, conducting: true, conductor: None };
    Technology {
        name: "synthetic".into(),
        process: "synthetic".into(),
        lock: PdkLock { name: "synthetic".into(), version: "1".into(), sha256: "0".repeat(64) },
        qualification: Qualification::Experimental,
        grid: 1,
        layers: vec![metal],
        vias: Vec::new(),
        rules,
        devices: Vec::new(),
        corners: Vec::new(),
        parasitics: None,
    }
}

type Outcome = std::result::Result<(), Box<dyn std::error::Error>>;

/// Import a stream, edit its first cell, undo the edits and export the cell named `top`.
fn work_on(name: &str, bytes: &[u8], top: &str) -> Outcome {
    println!("{}, {} KB", name.replace('_', " "), bytes.len() / 1000);
    let layer_map = BTreeMap::from([(GDS_METAL, METAL)]);
    let mut database = Database::new()?;
    let library = database.create_library("lib")?;
    timed("read_gds", || read_gds(bytes, &mut database, library, &layer_map))?;
    let parts = database.to_parts();
    drop(database);
    timed("from_parts", || Database::from_parts(parts))?;

    let scratch = Scratch::new(name)?;
    let mut session = Session::create(&scratch.0, "scale", None)?;
    edit(&mut session, vec![Command::CreateLibrary { name: "lib".into() }])?;
    let base = session.database()?.revision()?;
    timed("import into a session", || session.import_gds("lib", bytes, &layer_map, base, Origin::Person))?;
    let (_, view) = first_layout(session.database()?)?;
    let square = Geometry::Rect(Rect { min: Point { x: 0, y: 0 }, max: Point { x: 10, y: 10 } });
    timed("three edits of one shape each", || {
        (0..3).try_for_each(|_| edit(&mut session, vec![Command::AddShape { view, layer: METAL, geometry: square.clone() }]).map(|_| ()))
    })?;
    timed("three undos", || (0..3).try_for_each(|_| session.undo().map(|_| ())))?;
    let view = session.find_layout("lib", top)?;
    timed("bounding box", || session.database()?.bounding_box(view))?;
    timed("export", || session.export_gds("lib", top, "LIB", BTreeMap::from([(METAL, GDS_METAL)]), GdsLimits::LongRecords))?;
    Ok(())
}

#[test]
#[ignore = "prints times"]
fn one_cell_full_of_squares() -> Outcome {
    work_on("one_cell_full_of_squares", &stream([(0, scale(), vec![])].into_iter()), "cell_0")
}

/// The checks of width, spacing and area on one cell of squares.
#[test]
#[ignore = "prints times"]
fn checking_one_cell_full_of_squares() -> Outcome {
    let count = scale();
    println!("DRC of {count} squares");
    let mut database = Database::new()?;
    let library = database.create_library("lib")?;
    let bytes = stream([(0, count, vec![])].into_iter());
    read_gds(bytes.as_slice(), &mut database, library, &BTreeMap::from([(GDS_METAL, METAL)]))?;
    let (_, view) = first_layout(&database)?;
    let rules = [
        DesignRule::MinWidth { layer: METAL, width: 10 },
        DesignRule::MinSpacing { layer: METAL, other: None, overlap: Permission::Allowed, spacing: 10 },
        DesignRule::MinArea { layer: METAL, area_nm2: 100 },
    ];
    let rules = rules.into_iter().enumerate().map(|(index, rule)| Rule { id: format!("rule {index}"), rule }).collect();
    let technology = metal_technology(rules);
    for _ in 0..3 {
        let report = timed("DRC", || siliconcraft_drc::run(&database, view, &technology, siliconcraft_drc::Engine::Native))?;
        assert!(report.violations.is_empty());
    }
    Ok(())
}

#[test]
#[ignore = "prints times"]
fn one_cell_full_of_placements() -> Outcome {
    work_on("one_cell_full_of_placements", &stream([(0, 0, vec![1; scale()]), (1, 1, vec![])].into_iter()), "cell_0")
}

/// Each cell places ten others.
fn tree(count: usize, index: usize) -> (usize, usize, Vec<usize>) {
    (index, 1, (10 * index + 1..=10 * index + 10).filter(|&master| master < count).collect())
}

#[test]
#[ignore = "prints times"]
fn a_tree_of_cells_with_the_top_first() -> Outcome {
    let count = scale();
    work_on("a_tree_of_cells_with_the_top_first", &stream((0..count).map(|index| tree(count, index))), "cell_0")
}

#[test]
#[ignore = "prints times"]
fn a_tree_of_cells_with_the_masters_first() -> Outcome {
    let count = scale();
    work_on("a_tree_of_cells_with_the_masters_first", &stream((0..count).rev().map(|index| tree(count, index))), "cell_0")
}

/// Each cell places the next.
fn chain(count: usize, index: usize) -> (usize, usize, Vec<usize>) {
    (index, 1, (index + 1..count).take(1).collect())
}

#[test]
#[ignore = "prints times"]
fn a_chain_of_cells_with_the_top_first() -> Outcome {
    let count = scale();
    work_on("a_chain_of_cells_with_the_top_first", &stream((0..count).map(|index| chain(count, index))), "cell_0")
}

#[test]
#[ignore = "prints times"]
fn a_chain_of_cells_with_the_masters_first() -> Outcome {
    let count = scale();
    work_on("a_chain_of_cells_with_the_masters_first", &stream((0..count).rev().map(|index| chain(count, index))), "cell_0")
}

/// A stream with one structure of rings: each a boundary with sloped edges and a cut line to every hole in
/// a row.
fn rings(count: usize, holes: i32) -> Vec<u8> {
    let mut bytes = library_header();
    record(&mut bytes, 0x0502, &DATES);
    record(&mut bytes, 0x0606, b"cell_0");
    for index in 0..count {
        let (x, y) = ((index % 1000) as i32 * 20, (index / 1000) as i32 * 20);
        let mut points = vec![(0, 0)];
        for hole in 0..holes {
            let left = 10 * hole;
            points.extend([(left + 3, 5), (left + 5, 9), (left + 7, 6), (left + 3, 5), (0, 0)]);
        }
        points.extend([(10 * holes, 0), (10 * holes, 13), (2, 13), (0, 0)]);
        boundary(&mut bytes, &points.into_iter().map(|(along, up)| (x + along, y + up)).collect::<Vec<_>>());
    }
    record(&mut bytes, 0x0700, &[]);
    record(&mut bytes, 0x0400, &[]);
    bytes
}

/// Boundaries that touch themselves, small ones and as large as a record can be with the same number of
/// points in total.
#[test]
#[ignore = "prints times"]
fn many_rings_and_few_large_ones() -> Outcome {
    for (count, holes) in [(scale(), 1), (scale() / 100, 100), (scale() / 1600, 1600)] {
        work_on(&format!("{count}_rings_with_{holes}_holes"), &rings(count, holes), "cell_0")?;
    }
    Ok(())
}

/// Export the first cell of a stream as GDSII and as OASIS, and read both files.
fn compare_formats(name: &str, stream: &[u8]) -> Outcome {
    println!("{}", name.replace('_', " "));
    let incoming = BTreeMap::from([(GDS_METAL, METAL)]);
    let layer_map = BTreeMap::from([(METAL, GDS_METAL)]);
    let scratch = Scratch::new(name)?;
    let mut session = Session::create(&scratch.0, "scale", None)?;
    let commands = ["lib", "gds", "oasis"].map(|name| Command::CreateLibrary { name: name.into() });
    let base = edit(&mut session, commands.into())?;
    let base = session.import_gds("lib", stream, &incoming, base, Origin::Person)?.changes.revision;
    let gds = timed("export as GDSII", || session.export_gds("lib", "cell_0", "LIB", layer_map.clone(), GdsLimits::LongRecords))?;
    let oasis = timed("export as OASIS", || session.export_oasis("lib", "cell_0", layer_map.clone()))?;
    println!("{:>9} KB  as GDSII, {} KB as OASIS", gds.len() / 1000, oasis.len() / 1000);
    let base = timed("import the GDSII file", || session.import_gds("gds", gds.as_slice(), &incoming, base, Origin::Person))?.changes.revision;
    timed("import the OASIS file", || session.import_oasis("oasis", oasis.as_slice(), &incoming, base, Origin::Person))?;
    let again = timed("export that as OASIS", || session.export_oasis("oasis", "cell_0", layer_map))?;
    assert!(again == oasis);
    Ok(())
}

#[test]
#[ignore = "prints times"]
fn squares_placements_and_a_tree_as_gdsii_and_as_oasis() -> Outcome {
    let count = scale();
    compare_formats("squares_in_both_formats", &stream([(0, count, vec![])].into_iter()))?;
    compare_formats("placements_in_both_formats", &stream([(0, 0, vec![1; count]), (1, 1, vec![])].into_iter()))?;
    compare_formats("a_tree_in_both_formats", &stream((0..count).map(|index| tree(count, index))))
}

/// Each cell of a small tree in its own file, so a hundredth of the other scale.
#[test]
#[ignore = "prints times"]
fn saving_and_opening_a_tree_of_cells() -> Outcome {
    let count = scale() / 100;
    println!("{count} cells");
    let scratch = Scratch::new("save")?;
    let mut session = Session::create(&scratch.0, "scale", None)?;
    let base = edit(&mut session, vec![Command::CreateLibrary { name: "lib".into() }])?;
    let bytes = stream((0..count).map(|index| tree(count, index)));
    session.import_gds("lib", bytes.as_slice(), &BTreeMap::from([(GDS_METAL, METAL)]), base, Origin::Person)?;
    timed("save", || session.save())?;
    timed("save again without a change", || session.save())?;
    timed("open", || Session::open(&scratch.0))?;
    Ok(())
}

/// Every query and check that walks the hierarchy, on cells that each place the next. None of them may
/// use the call stack for the way down.
#[test]
fn a_layout_nested_30_000_deep_is_queried_checked_and_exported() -> Outcome {
    const DEPTH: usize = 30_000;
    let scratch = Scratch::new("deep")?;
    let mut session = Session::create(&scratch.0, "deep", None)?;
    let base = edit(&mut session, vec![Command::CreateLibrary { name: "lib".into() }])?;
    let bytes = stream((0..DEPTH).map(|index| (index, usize::from(index + 1 == DEPTH), chain(DEPTH, index).2)));
    session.import_gds("lib", bytes.as_slice(), &BTreeMap::from([(GDS_METAL, METAL)]), base, Origin::Person)?;

    let (top, view) = first_layout(session.database()?)?;
    let database = session.database()?;
    let square = Rect { min: Point { x: 0, y: 0 }, max: Point { x: 10, y: 10 } };
    assert_eq!(database.hierarchy(view)?.len(), DEPTH);
    assert_eq!(database.bounding_box(view)?, square);
    assert_eq!(database.flatten(view)?.iter().map(|shape| shape.path.len()).collect::<Vec<_>>(), [DEPTH - 1]);
    assert_eq!(shapes_on_layer(database, view, METAL, true)?.len(), 1);
    assert_eq!(merged_layer(database, view, METAL)?.rectangles(), [square]);
    let hits = session.layout_hierarchy_spatial_index(view)?.query(&square)?;
    assert_eq!(hits.iter().map(|hit| hit.path.len()).collect::<Vec<_>>(), [DEPTH - 1]);

    let technology = metal_technology(vec![Rule { id: "area".into(), rule: DesignRule::MinArea { layer: METAL, area_nm2: 101 } }]);
    assert_eq!(siliconcraft_connectivity::extract(database, view, &technology)?.nets().len(), 1);
    assert_eq!(siliconcraft_drc::run(database, view, &technology, siliconcraft_drc::Engine::Native)?.violations.len(), 1);

    let name = &database.cell(top)?.name;
    let export = |session: &Session| session.export_gds("lib", name, "LIB", BTreeMap::from([(METAL, GDS_METAL)]), GdsLimits::default());
    let exported = export(&session)?;
    let mut again = Database::new()?;
    let library = again.create_library("lib")?;
    let cells = read_gds(exported.as_slice(), &mut again, library, &BTreeMap::from([(GDS_METAL, METAL)]))?.cells;
    assert_eq!(cells.len(), DEPTH);
    Ok(())
}

/// A LEF file of cells with 10 pins of 15 rectangles each and 100 blocked rectangles.
fn abstracts(cells: usize) -> String {
    let mut text = "VERSION 5.8 ;\n".to_owned();
    let rects = |text: &mut String, first: usize, count: usize| {
        for index in first..first + count {
            let (x, y) = (index % 50, index / 50);
            text.push_str(&format!("        RECT {x}.125 {y}.005 {x}.875 {y}.995 ;\n"));
        }
    };
    for cell in 0..cells {
        text.push_str(&format!("MACRO cell_{cell}\n  CLASS CORE ;\n  FOREIGN cell_{cell} 0 0 ;\n  ORIGIN 0 0 ;\n  SIZE 50 BY 5 ;\n  SITE unit ;\n"));
        for pin in 0..10 {
            text.push_str(&format!("  PIN p{pin}\n    DIRECTION INPUT ;\n    ANTENNAGATEAREA 0.126 ;\n    PORT\n      LAYER met1 ;\n"));
            rects(&mut text, 15 * pin, 15);
            text.push_str(&format!("    END\n  END p{pin}\n"));
        }
        text.push_str("  OBS\n    LAYER met1 ;\n");
        rects(&mut text, 150, 100);
        text.push_str(&format!("  END\nEND cell_{cell}\n"));
    }
    text.push_str("END LIBRARY\n");
    text
}

/// The default is a tenth of a large library: `SCALE=1000000` gives 10,000 cells and a file of about 100 MB.
#[test]
#[ignore = "prints times"]
fn abstracts_of_a_large_library() -> Outcome {
    let cells = scale() / 100;
    let text = abstracts(cells);
    println!("{cells} abstracts, {} MB", text.len() / 1_000_000);
    let layers = BTreeMap::from([("met1".to_owned(), LefLayer::Native(METAL))]);
    let library = timed("read_lef", || read_lef(text.as_bytes(), &layers))?;
    assert_eq!((library.macros.len(), library.unsupported[0].count), (cells, 10 * cells as u64));
    drop(library);

    let (scratch, output) = (Scratch::new("abstracts")?, Scratch::new("abstracts-out")?);
    let mut session = Session::create(&scratch.0, "scale", None)?;
    let base = edit(&mut session, vec![Command::CreateLibrary { name: "lib".into() }])?;
    let import = timed("import into a session", || session.import_lef("lib", text.as_bytes(), &layers, base, Origin::Person))?;
    assert_eq!((import.new_cells.len(), import.warnings.len()), (cells, 0));
    assert_eq!(import.changes.created.len(), cells * (2 + 20 + 250));
    drop((import, text));
    timed("undo", || session.undo())?;
    timed("redo", || session.redo())?;
    let file = output.0.join("out.lef");
    let layer_names = BTreeMap::from([(METAL, "met1".to_owned())]);
    let export = timed("export", || session.export_lef_file("lib", &[], layer_names, &file))?;
    assert_eq!((export.cells.len(), export.without_abstract.len()), (cells, 0));
    println!("{} MB written", export.bytes / 1_000_000);
    Ok(())
}

/// A tenth of the cells of the test above, because each view is a file of its own with its shapes as text.
#[test]
#[ignore = "prints times"]
fn saving_and_opening_abstracts() -> Outcome {
    let cells = scale() / 1000;
    println!("{cells} abstracts");
    let scratch = Scratch::new("save-abstracts")?;
    let mut session = Session::create(&scratch.0, "scale", None)?;
    let base = edit(&mut session, vec![Command::CreateLibrary { name: "lib".into() }])?;
    let layers = BTreeMap::from([("met1".to_owned(), LefLayer::Native(METAL))]);
    session.import_lef("lib", abstracts(cells).as_bytes(), &layers, base, Origin::Person)?;
    timed("save", || session.save())?;
    let opened = timed("open", || Session::open(&scratch.0))?;
    assert_eq!(opened.database()?, session.database()?);
    Ok(())
}
