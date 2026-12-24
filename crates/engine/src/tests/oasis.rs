//! Layouts from and to OASIS files in a session.

use super::*;

type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

#[test]
fn an_exported_layout_is_imported_in_one_edit() -> TestResult {
    let scratch = Scratch::new()?;
    let mut session = lef::with_layouts(&scratch)?;
    let incoming = lef::gds_layers();
    let layer_map: BTreeMap<LayerId, GdsLayer> = incoming.iter().map(|(&layer, &native)| (native, layer)).collect();
    let bytes = session.export_oasis("cells", "TOP", layer_map.clone())?;
    assert!(session.export_oasis("cells", "NONE", layer_map.clone()).is_err() && session.export_oasis("none", "TOP", layer_map.clone()).is_err());

    let base = session.database()?.revision()?;
    let base = session.execute(transaction(base, vec![create_library("copies")]))?.revision;
    let (before, audit) = (session.database()?.clone(), session.audit_log()?.len());
    assert!(session.import_oasis("copies", &bytes[..bytes.len() - 1], &incoming, base, Origin::Person).is_err());
    assert!(session.import_oasis("none", bytes.as_slice(), &incoming, base, Origin::Person).is_err());
    assert!(session.import_oasis("copies", bytes.as_slice(), &incoming, Revision(0), Origin::Person).is_err());
    assert_eq!((session.database()?, session.audit_log()?.len()), (&before, audit));

    let import = session.import_oasis("copies", bytes.as_slice(), &incoming, base, Origin::Person)?;
    let names = |session: &Session, cells: &[CellId]| -> Result<Vec<String>> {
        let database = session.database()?;
        cells.iter().map(|&cell| Ok(database.cell(cell)?.name.clone())).collect()
    };
    assert_eq!(names(&session, &import.changes.cells)?, ["INV", "TOP"]);
    assert_eq!((import.warnings.len(), import.not_kept.len(), session.audit_log()?.len()), (0, 0, audit + 1));
    assert_eq!(session.export_oasis("copies", "TOP", layer_map.clone())?, bytes);

    // The file is new, and an existing one stays.
    let file = scratch.0.join("out.oas");
    assert_eq!(session.export_oasis_file("copies", "TOP", layer_map.clone(), &file)?, bytes.len());
    assert_eq!(std::fs::read(&file)?, bytes);
    assert!(session.export_oasis_file("copies", "INV", layer_map, &file).is_err());
    assert_eq!(std::fs::read(&file)?, bytes);

    session.undo()?;
    let copies = session.library_named("test", "copies")?;
    assert!(copies.cells.is_empty());
    Ok(())
}
