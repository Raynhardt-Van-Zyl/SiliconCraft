//! LEF abstracts beside layouts that came from GDSII.

use siliconcraft_formats::read_lef;

use super::*;

type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

const M1: LayerId = LayerId(11);
const M2: LayerId = LayerId(12);

fn layers() -> BTreeMap<String, LefLayer> {
    BTreeMap::from([("M1".into(), LefLayer::Native(M1)), ("M2".into(), LefLayer::Native(M2)), ("OVERLAP".into(), LefLayer::LeaveOut)])
}

fn layer_names() -> BTreeMap<LayerId, String> {
    BTreeMap::from([(M1, "M1".into()), (M2, "M2".into())])
}

/// The abstract of the cell that [`gds_inverter`] draws, and of a cell without a layout.
const CELLS: &str = "VERSION 5.8 ;
MACRO INV
  FOREIGN INV -0.1 0 ;
  ORIGIN 0.1 0 ;
  SIZE 1 BY 2 ;
  PIN A
    DIRECTION INPUT ;
    PORT
      LAYER M1 ;
      RECT 0.1 0.5 0.3 0.7 ;
    END
  END A
  PIN VDD
    DIRECTION INOUT ;
    USE POWER ;
    PORT
      LAYER M1 ;
      RECT -0.1 1.8 0.9 2 ;
    END
  END VDD
  OBS
    LAYER M2 ;
    RECT 0 0 0.8 0.2 ;
  END
END INV
MACRO FILL
  SIZE 0.5 BY 2 ;
  PROPERTY note \"empty\" ;
END FILL
END LIBRARY
";

pub(super) fn gds_layers() -> BTreeMap<GdsLayer, LayerId> {
    BTreeMap::from([(GdsLayer { layer: 5, datatype: 0 }, M1), (GdsLayer { layer: 6, datatype: 0 }, M2)])
}

/// A stream with the layout of an inverter, and a cell that places it.
fn gds_inverter() -> Result<Vec<u8>> {
    let mut source = Database::new()?;
    let library = source.create_library("source")?;
    let inverter = source.create_cell(library, "INV")?;
    let view = source.add_view(inverter, ViewKind::Layout)?;
    for (layer, shape) in [(M1, rect(90, 400, 310, 800)), (M1, rect(-100, 1800, 900, 2000)), (M2, rect(0, 0, 800, 200))] {
        source.insert_shape(view, layer, Geometry::Rect(shape))?;
    }
    source.insert_shape(view, M1, Geometry::Label { at: Point { x: 200, y: 600 }, text: "A".into() })?;
    let top = source.create_cell(library, "TOP")?;
    let top_view = source.add_view(top, ViewKind::Layout)?;
    source.place_instance(top_view, inverter, "I0", Transform::default())?;
    let options = GdsOptions {
        library_name: "SOURCE".into(),
        top_cells: vec![top],
        db_units_per_user_unit: 1000,
        layer_map: gds_layers().into_iter().map(|(gds, native)| (native, gds)).collect(),
        limits: GdsLimits::default(),
    };
    encode_gds(&source, &options)
}

/// A session with the library `cells` that has the layouts of [`gds_inverter`].
pub(super) fn with_layouts(scratch: &Scratch) -> Result<Session> {
    let mut session = Session::create(&scratch.0, "Cells", None)?;
    let base = session.execute(transaction(Revision(0), vec![create_library("cells")]))?.revision;
    session.import_gds("cells", gds_inverter()?.as_slice(), &gds_layers(), base, Origin::Person)?;
    Ok(session)
}

fn import(session: &mut Session, text: &str) -> Result<LefImport> {
    let base = session.database()?.revision()?;
    session.import_lef("cells", text.as_bytes(), &layers(), base, Origin::Person)
}

fn view_of(session: &Session, cell: CellId, kind: ViewKind) -> Result<siliconcraft_database::CellView> {
    let database = session.database()?;
    let view = database.find_view(cell, kind)?.ok_or_else(|| Refusal::invalid("test", "no such view"))?;
    database.view(view).cloned()
}

#[test]
fn abstracts_join_the_layouts_of_their_cells_in_one_edit() -> TestResult {
    let scratch = Scratch::new()?;
    let mut session = with_layouts(&scratch)?;
    let library = session.library_named("test", "cells")?.id;
    let inverter = session.database()?.find_cell(library, "INV")?;
    let layout = view_of(&session, inverter, ViewKind::Layout)?;
    let export = |session: &Session| {
        let layer_map = gds_layers().into_iter().map(|(gds, native)| (native, gds)).collect();
        session.export_gds("cells", "TOP", "OUT", layer_map, GdsLimits::default())
    };
    let stream = export(&session)?;
    let (before, audit) = (session.database()?.clone(), session.audit_log()?.len());
    let events = session.subscribe()?;

    let import = import(&mut session, CELLS)?;
    let fill = session.database()?.find_cell(library, "FILL")?;
    assert_eq!((&import.new_cells[..], &import.extended_cells[..]), (&[fill][..], &[inverter][..]));
    assert_eq!(import.warnings, Vec::<String>::new());
    let property = UnsupportedRecord {
        format: "LEF",
        record: "PROPERTY on MACRO".into(),
        count: 1,
        location: "at line 28 in macro \"FILL\"".into(),
        preserved: false,
    };
    assert_eq!(import.not_kept, [property]);
    assert_eq!(import.changes.cells, [inverter, fill]);
    assert_eq!(session.audit_log()?.len(), audit + 1);
    assert_eq!(events.try_recv()?, Event::Changed(import.changes.clone()));
    assert_eq!(events.try_recv()?, Event::ResultsStale { cells: import.changes.cells });
    assert_eq!(events.try_recv(), Err(TryRecvError::Empty));

    // The layout is as it was, and the abstract lies on it.
    assert_eq!(view_of(&session, inverter, ViewKind::Layout)?, layout);
    assert_eq!(export(&session)?, stream);
    let view = view_of(&session, inverter, ViewKind::Abstract)?;
    let shapes: Vec<_> = view.shapes.values().map(|shape| (shape.layer, shape.geometry.clone(), shape.net.is_some())).collect();
    let expected = [(M1, rect(100, 500, 300, 700), true), (M1, rect(-100, 1800, 900, 2000), true), (M2, rect(0, 0, 800, 200), false)];
    assert_eq!(shapes, expected.map(|(layer, shape, pin)| (layer, Geometry::Rect(shape), pin)));
    assert_eq!(view.abstract_info.as_ref().map(|info| info.outline), Some(rect(-100, 0, 900, 2000)));

    let after = session.database()?.clone();
    session.undo()?.ok_or("import should be undoable")?;
    let undone = session.database()?;
    assert_eq!(undone.cell(inverter)?, before.cell(inverter)?);
    assert!(undone.find_cell(library, "FILL").is_err());
    session.redo()?.ok_or("import should be redoable")?;
    assert_eq!(view_of(&session, inverter, ViewKind::Abstract)?, view);
    assert_eq!(session.database()?.to_parts().libraries, after.to_parts().libraries);
    session.save()?;
    assert_eq!(Session::open(&scratch.0)?.database()?, session.database()?);

    // An abstract is not replaced.
    let again = self::import(&mut session, CELLS);
    assert!(matches!(&again, Err(Refusal::Invalid { reason, .. }) if reason.contains("cell \"INV\": it already has an abstract view")), "{again:?}");
    Ok(())
}

#[test]
fn a_refused_lef_import_changes_nothing() -> TestResult {
    let scratch = Scratch::new()?;
    let mut session = with_layouts(&scratch)?;
    session.save()?;
    let (before, audit) = (session.database()?.clone(), session.audit_log()?);
    let base = before.revision()?;
    let events = session.subscribe()?;
    // What can be refused without the file is refused before it is read.
    let unread = |session: &mut Session, library: &str, base| session.import_lef(library, FailedGdsRead, &layers(), base, Origin::Person);
    assert!(matches!(unread(&mut session, "cells", Revision(0)), Err(Refusal::Conflict { .. })));
    assert!(matches!(unread(&mut session, "missing", base), Err(Refusal::Invalid { .. })));
    assert!(matches!(unread(&mut session, "cells", base), Err(Refusal::Io { .. })));

    let last_is_wrong = [
        // The file does not say how the abstract lies on the layout.
        (CELLS.replace("MACRO FILL\n", "MACRO TOP\n  ORIGIN 0.1 0 ;\n").replace("END FILL", "END TOP"), "cell \"TOP\": the cell has a layout"),
        (CELLS.replace("MACRO FILL\n", "MACRO TOP\n  FOREIGN OTHER 0 0 ;\n").replace("END FILL", "END TOP"), "structure \"OTHER\""),
        (CELLS.replace("SIZE 0.5", "SIZE 0.0005"), "at line 27 in macro \"FILL\": SIZE: 0.0005 is not a whole number of nanometres"),
        (CELLS.replace("END LIBRARY", ""), "without END LIBRARY"),
    ];
    for (text, expected) in last_is_wrong {
        let result = import(&mut session, &text);
        assert!(
            matches!(&result, Err(Refusal::Invalid { reason, .. } | Refusal::Unsupported { reason, .. }) if reason.contains(expected)),
            "{expected}: {result:?}"
        );
    }
    assert_eq!((session.database()?, session.audit_log()?), (&before, audit));
    assert_eq!(events.try_recv(), Err(TryRecvError::Empty));
    assert_eq!(Session::open(&scratch.0)?.database()?, &before);

    let library = session.library_named("test", "cells")?.id;
    session.database.set_read_only(library, true)?;
    let base = session.database()?.revision()?;
    assert!(matches!(unread(&mut session, "cells", base), Err(Refusal::Invalid { reason, .. }) if reason.contains("read-only")));
    Ok(())
}

#[test]
fn pins_that_miss_the_layout_are_warned_about() -> TestResult {
    let warnings = |text: &str| -> std::result::Result<Vec<String>, Box<dyn std::error::Error>> {
        let scratch = Scratch::new()?;
        Ok(import(&mut with_layouts(&scratch)?, text)?.warnings)
    };
    let missing =
        |count: u64, pin: &str| format!("pins with no layout shape under them on the same layer: {count}, first pin {pin:?} of cell \"INV\"");
    assert_eq!(warnings(CELLS)?, Vec::<String>::new());
    // The wrong corner of the structure moves both pins off the metal.
    let moved = CELLS.replace("FOREIGN INV -0.1 0 ;", "FOREIGN INV -0.1 5 ;");
    assert_eq!(warnings(&moved)?, [missing(2, "A")]);
    // M2 is somewhere else, and touching is not enough: this pin starts where the metal ends.
    assert_eq!(warnings(&CELLS.replacen("LAYER M1", "LAYER M2", 1))?, [missing(1, "A")]);
    assert_eq!(warnings(&CELLS.replace("RECT 0.1 0.5 0.3 0.7", "RECT 0.31 0.5 0.5 0.7"))?, [missing(1, "A")]);
    assert_eq!(warnings(&CELLS.replace("RECT 0.1 0.5 0.3 0.7", "RECT 0.309 0.5 0.5 0.7"))?, Vec::<String>::new());
    // One shape on metal is enough.
    let more = CELLS.replace("RECT 0.1 0.5 0.3 0.7 ;", "RECT 5 5 6 6 ;\n    END\n    PORT\n      LAYER M1 ;\n      RECT 0.1 0.5 0.3 0.7 ;");
    assert_eq!(warnings(&more)?, Vec::<String>::new());

    // A pin without shapes has none that could miss.
    let port = "    PORT\n      LAYER M1 ;\n      RECT 0.1 0.5 0.3 0.7 ;\n    END\n";
    let without = "pins without geometry on a layer that is kept: 1, first at line 6 in macro \"INV\", pin \"A\"";
    assert_eq!(warnings(&CELLS.replace(port, ""))?, [without]);

    let unsaid = "cells whose layout and abstract are taken to share coordinates, because the file has no FOREIGN for them: 1, first cell \"INV\"";
    let bare = CELLS.replace("  FOREIGN INV -0.1 0 ;\n  ORIGIN 0.1 0 ;\n", "");
    assert_eq!(warnings(&bare)?, [unsaid]);

    let top = CELLS.replace("MACRO FILL\n", "MACRO TOP\n  FOREIGN TOP ;\n").replace("END FILL", "END TOP");
    let skipped =
        "cells whose pins were not compared with their layout, because it places other cells or is too large or unusual: 1, first cell \"TOP\"";
    assert_eq!(warnings(&top)?, [skipped]);

    // The layout has nothing at all on this layer.
    let scratch = Scratch::new()?;
    let mut session = with_layouts(&scratch)?;
    let mut macros = read_lef(CELLS.as_bytes(), &layers())?.macros;
    macros[0].pins[0].ports[0][0].0 = LayerId(99);
    let library = session.library_named("test", "cells")?.id;
    assert_eq!(session.compare_with_layouts(library, &macros, 3), [missing(1, "A")]);
    // A label is not metal.
    let layout = view_of(&session, session.database()?.find_cell(library, "INV")?, ViewKind::Layout)?.id;
    let label = Geometry::Label { at: Point { x: 200, y: 600 }, text: "A".into() };
    let add = Command::AddShape { view: layout, layer: LayerId(99), geometry: label };
    session.execute(transaction(session.database()?.revision()?, vec![add]))?;
    assert_eq!(session.compare_with_layouts(library, &macros, 3), [missing(1, "A")]);
    Ok(())
}

#[test]
fn the_comparison_with_layouts_is_bounded() -> TestResult {
    let scratch = Scratch::new()?;
    let session = with_layouts(&scratch)?;
    let library = session.library_named("test", "cells")?.id;
    let macros = read_lef(CELLS.as_bytes(), &layers())?.macros;
    // A is on the first shape of the layout, and VDD on the second.
    assert_eq!(session.compare_with_layouts(library, &macros, 3), Vec::<String>::new());
    let [warning] = &session.compare_with_layouts(library, &macros, 2)[..] else { return Err("expected one warning".into()) };
    assert!(warning.contains("were not compared") && warning.ends_with("1, first cell \"INV\""), "{warning}");
    Ok(())
}

/// The outline of a wire compares its segments with each other, which takes long for thousands of them. So the
/// bounds of a wire count too, on either side of the comparison.
#[test]
fn long_wires_count_in_the_comparison_with_layouts() -> TestResult {
    let scratch = Scratch::new()?;
    let mut session = with_layouts(&scratch)?;
    let library = session.library_named("test", "cells")?.id;
    // 100 points going up in steps over the pin A, whose shape in the layout is the first one.
    let points: Vec<_> = (0..100).map(|index| Point { x: 200 + 1000 * (index / 2), y: 600 + 1000 * ((index + 1) / 2) }).collect();
    let stairs = Geometry::Path(WirePath { points, width: 100, end: PathEnd::HalfWidth });
    let plain = read_lef(CELLS.as_bytes(), &layers())?.macros;
    let mut macros = plain.clone();
    macros[0].pins[0].ports[0][0].1 = stairs.clone();
    let skipped = |warnings: Vec<String>| warnings.iter().any(|warning| warning.contains("were not compared"));
    let work = 100 * 100 / 2;
    assert!(!skipped(session.compare_with_layouts(library, &macros, work + 3)));
    assert!(skipped(session.compare_with_layouts(library, &macros, work + 2)));

    let inverter = session.database()?.find_cell(library, "INV")?;
    let layout = view_of(&session, inverter, ViewKind::Layout)?.id;
    session.execute(transaction(session.database()?.revision()?, vec![Command::AddShape { view: layout, layer: M2, geometry: stairs }]))?;
    assert!(!skipped(session.compare_with_layouts(library, &plain, work + 3)));
    assert!(skipped(session.compare_with_layouts(library, &plain, work + 2)));
    Ok(())
}

#[test]
fn an_exported_file_gives_the_same_abstracts_in_another_library() -> TestResult {
    let scratch = Scratch::new()?;
    let output = Scratch::new()?;
    let mut session = with_layouts(&scratch)?;
    import(&mut session, CELLS)?;
    session.execute(transaction(session.database()?.revision()?, vec![create_library("copy"), create_library("none")]))?;
    let library = session.library_named("test", "cells")?.id;
    let [inverter, top, fill] = ["INV", "TOP", "FILL"].map(|name| session.database.find_cell(library, name));
    let (inverter, top, fill) = (inverter?, top?, fill?);

    let first = output.0.join("first.lef");
    let export = session.export_lef_file("cells", &[], layer_names(), &first)?;
    let bytes = fs::read(&first)?;
    assert_eq!(export, LefExport { bytes: bytes.len(), cells: vec![inverter, fill], without_abstract: vec![top] });
    let base = session.database()?.revision()?;
    let again = session.import_lef("copy", bytes.as_slice(), &layers(), base, Origin::Person)?;
    assert_eq!((again.new_cells.len(), again.extended_cells.len(), again.warnings, again.not_kept), (2, 0, vec![], vec![]));
    let second = output.0.join("second.lef");
    session.export_lef_file("copy", &[], layer_names(), &second)?;
    assert_eq!(fs::read(&second)?, bytes);

    // Named cells are written in the order of the library, and the others are not listed.
    let named = output.0.join("named.lef");
    let export = session.export_lef_file("cells", &["FILL", "INV"], layer_names(), &named)?;
    assert_eq!((fs::read(&named)?, export.cells, export.without_abstract), (bytes.clone(), vec![inverter, fill], vec![]));

    let refused = |library: &str, cells: &[&str], layers, name: &str, expected: &str| -> TestResult {
        let before = session.database()?.clone();
        let result = session.export_lef_file(library, cells, layers, &output.0.join(name));
        assert!(result.as_ref().is_err_and(|refusal| refusal.to_string().contains(expected)), "{expected}: {result:?}");
        assert_eq!(session.database()?, &before);
        Ok(())
    };
    refused("none", &[], layer_names(), "new.lef", "no cell of library \"none\" has an abstract")?;
    refused("missing", &[], layer_names(), "new.lef", "no library named")?;
    refused("cells", &["NAND"], layer_names(), "new.lef", "NAND")?;
    refused("cells", &["TOP"], layer_names(), "new.lef", "cell \"TOP\": it has no abstract view")?;
    refused("cells", &["INV", "INV"], layer_names(), "new.lef", "more than once")?;
    refused("cells", &[], BTreeMap::new(), "new.lef", "native layer 11 has no LEF name")?;
    refused("cells", &[], layer_names(), "first.lef", "first.lef")?;
    assert!(!output.0.join("new.lef").exists());
    assert_eq!(fs::read(&first)?, bytes);
    Ok(())
}
