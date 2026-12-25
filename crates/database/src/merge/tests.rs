//! The cases of ADR 0008 with their exact identifiers. `model.rs` compares random edits with an independent model.

use siliconcraft_geometry::{Point, Rect, Transform};
use siliconcraft_pdk::LayerId;

use super::*;
use crate::{
    AbstractDefinition, ArraySpec, Geometry, PinAttributes, PinDefinition, PinDirection, PinUse, PortDirection, Revision, SharedMap, Symmetry,
};

mod links;
mod model;

const LIBRARY: LibraryId = LibraryId(1);
const ONE: CellId = CellId(2);
const V3: ViewId = ViewId(3);
const TWO: CellId = CellId(5);
const V6: ViewId = ViewId(6);
const TOP: CellId = CellId(8);
const V9: ViewId = ViewId(9);

fn rect(width: i64) -> Geometry {
    Geometry::Rect(Rect { min: Point { x: 0, y: 0 }, max: Point { x: width, y: 5 } })
}

fn label(text: &str) -> Geometry {
    Geometry::Label { at: Point { x: 1, y: 1 }, text: text.into() }
}

fn at(x: i64) -> Transform {
    Transform { offset: Point { x, y: 0 }, ..Transform::default() }
}

/// Library 1 `analog` with ONE = 2 (layout 3, shape 4), TWO = 5 (layout 6, shape 7) and TOP = 8, whose layout 9 places ONE
/// as X1 = 10 and TWO as X2 = 11.
fn example() -> Result<Database> {
    let mut db = Database::new()?;
    let library = db.create_library("analog")?;
    for (cell, view, width) in [("ONE", V3, 10), ("TWO", V6, 20)] {
        let cell = db.create_cell(library, cell)?;
        assert_eq!(db.add_view(cell, ViewKind::Layout)?, view);
        db.insert_shape(view, LayerId(1), rect(width))?;
    }
    assert_eq!((db.create_cell(library, "TOP")?, db.add_view(TOP, ViewKind::Layout)?), (TOP, V9));
    db.place_instance(V9, ONE, "X1", at(0))?;
    db.place_instance(V9, TWO, "X2", at(100))?;
    assert_eq!(counters(&db), (12, 11));
    Ok(db)
}

fn counters(db: &Database) -> (u64, u64) {
    (db.next_id, db.revision.0)
}

type Edit = fn(&mut Database) -> Result<()>;

/// The design after some edits.
fn edited(db: &Database, edit: impl FnOnce(&mut Database) -> Result<()>) -> Result<Database> {
    let mut db = db.clone();
    edit(&mut db)?;
    Ok(db)
}

fn outcome(base: &Database, ours: &Database, theirs: &Database) -> Result<MergeOutcome> {
    merge(Versions { base, ours, theirs }, &BTreeMap::new(), [true; 2])
}

fn merged(base: &Database, ours: &Database, theirs: &Database) -> Result<Merged> {
    joined(outcome(base, ours, theirs)?)
}

fn joined(outcome: MergeOutcome) -> Result<Merged> {
    match outcome {
        MergeOutcome::Merged(merged) => {
            assert_eq!(Database::from_parts(merged.database.to_parts())?, merged.database, "the result can be loaded");
            Ok(*merged)
        }
        MergeOutcome::Conflicts(conflicts) => panic!("{conflicts:?}"),
    }
}

/// The conflicts, which are the same with the sides exchanged.
fn conflicts(base: &Database, ours: &Database, theirs: &Database) -> Result<Vec<MergeConflict>> {
    let conflicts = |outcome| match outcome {
        MergeOutcome::Conflicts(conflicts) => conflicts,
        MergeOutcome::Merged(merged) => panic!("{merged:?}"),
    };
    let found = conflicts(outcome(base, ours, theirs)?);
    assert_eq!(conflicts(outcome(base, theirs, ours)?).len(), found.len());
    Ok(found)
}

/// Whether two views hold the same, with a placed cell known by its names.
fn same(db: &Database, view: ViewId, other: &Database, other_view: ViewId) -> Result<bool> {
    let name = |db: &Database, cell: CellId| db.cell(cell).and_then(|cell| Ok((db.library(cell.library)?.name.clone(), cell.name.clone())));
    Ok(same_contents(db.view(view)?, other.view(other_view)?, |here, there| name(db, here).unwrap() == name(other, there).unwrap()))
}

fn cell(name: &str) -> CellName {
    CellName { library: "analog".into(), cell: name.into() }
}

fn view(name: &str, kind: ViewKind) -> ViewName {
    ViewName { cell: cell(name), kind }
}

fn layout(name: &str) -> ViewName {
    view(name, ViewKind::Layout)
}

fn check(name: &str) -> CheckAgain {
    CheckAgain { cell: cell(name), redrawn: vec![] }
}

fn shapes(db: &Database, view: ViewId) -> Result<Vec<u64>> {
    Ok(db.view(view)?.shapes.keys().map(|id| id.0).collect())
}

/// The instances of a view: identifier, name and master.
fn placed(db: &Database, view: ViewId) -> Result<Vec<(u64, &str, u64)>> {
    Ok(db.view(view)?.instances.values().map(|instance| (instance.id.0, instance.name.as_str(), instance.master.0)).collect())
}

fn cell_named<'a>(db: &'a Database, name: &str) -> Result<&'a Cell> {
    db.cell(db.find_cell(LIBRARY, name)?)
}

/// A cell with a layout and one shape in it: three objects.
fn add_cell(db: &mut Database, name: &str, width: i64) -> Result<CellId> {
    let cell = db.create_cell(LIBRARY, name)?;
    let view = db.add_view(cell, ViewKind::Layout)?;
    db.insert_shape(view, LayerId(1), rect(width))?;
    Ok(cell)
}

fn reason<T: fmt::Debug>(result: Result<T>) -> String {
    match result {
        Err(Refusal::Invalid { reason, .. }) => reason,
        other => panic!("expected a refusal with a reason, not {other:?}"),
    }
}

/// A design without some of its cells and libraries, as after going back with Git.
fn without(db: &Database, names: &[&str]) -> Result<Database> {
    let mut parts = db.to_parts();
    let is_gone = |name: &str| names.contains(&name);
    parts.libraries.retain(|library| !is_gone(&library.name));
    let libraries: BTreeSet<LibraryId> = parts.libraries.iter().map(|library| library.id).collect();
    parts.cells.retain(|cell| !is_gone(&cell.name) && libraries.contains(&cell.library));
    let cells: BTreeSet<CellId> = parts.cells.iter().map(|cell| cell.id).collect();
    parts.libraries.iter_mut().for_each(|library| library.cells.retain(|cell| cells.contains(cell)));
    parts.views.retain(|view| cells.contains(&view.cell));
    parts.revision.0 += 1;
    Database::from_parts(parts)
}

#[test]
fn labels_in_two_cells_are_both_kept() -> Result<()> {
    let base = example()?;
    let ours = edited(&base, |db| db.insert_shape(V3, LayerId(1), label("a")).map(drop))?;
    let theirs = edited(&base, |db| db.insert_shape(V6, LayerId(1), label("b")).map(drop))?;
    assert_eq!((counters(&ours), counters(&theirs)), ((13, 12), (13, 12)), "Git sees no difference in design.json");

    let merged = merged(&base, &ours, &theirs)?;
    let db = &merged.database;
    assert_eq!(counters(db), (14, 13));
    assert_eq!((shapes(db, V3)?, shapes(db, V6)?), (vec![4, 12], vec![7, 13]));
    assert_eq!(db.view(V6)?.shapes.get(&ShapeId(13)).unwrap().geometry, label("b"));
    assert_eq!(merged.renumbered, [IdRun { theirs: 12, count: 1, merged: 13 }]);
    assert_eq!(merged.check_again, [check("TOP")]);
    assert_eq!(
        merged.changes,
        [(Side::Ours, Place::View(layout("ONE")), Change::Changed), (Side::Theirs, Place::View(layout("TWO")), Change::Changed)]
    );
    assert_eq!((merged.left_out, merged.made_twice), (vec![], vec![]));
    Ok(())
}

#[test]
fn new_identifiers_start_at_the_higher_counter() -> Result<()> {
    let base = example()?;
    let ours = edited(&base, |db| db.insert_shape(V3, LayerId(1), label("a")).map(drop))?;
    let theirs = edited(&base, |db| {
        db.insert_shape(V6, LayerId(1), label("b"))?;
        db.insert_shape(V6, LayerId(1), label("c")).map(drop)
    })?;
    let merged = merged(&base, &ours, &theirs)?;
    assert_eq!((counters(&merged.database), shapes(&merged.database, V6)?), ((16, 14), vec![7, 14, 15]));
    assert_eq!(merged.renumbered, [IdRun { theirs: 12, count: 2, merged: 14 }]);
    Ok(())
}

/// Each side makes a cell, and theirs places its cell in TWO.
fn own_cells(base: &Database) -> Result<(Database, Database)> {
    let ours = edited(base, |db| add_cell(db, "BUF", 30).map(drop))?;
    let theirs = edited(base, |db| {
        let inv = add_cell(db, "INV", 40)?;
        db.place_instance(V6, inv, "X1", at(0)).map(drop)
    })?;
    assert_eq!((counters(&ours), counters(&theirs)), ((15, 14), (16, 15)));
    Ok((ours, theirs))
}

#[test]
fn cells_of_both_sides_are_kept_and_references_follow() -> Result<()> {
    let base = example()?;
    let (ours, theirs) = own_cells(&base)?;
    let merged = merged(&base, &ours, &theirs)?;
    let db = &merged.database;
    assert_eq!(counters(db), (20, 16));
    assert_eq!(db.library(LIBRARY)?.cells, [2, 5, 8, 12, 16].map(CellId));
    assert_eq!((cell_named(db, "BUF")?.id, &cell_named(db, "BUF")?.views[..]), (CellId(12), &[ViewId(13)][..]));
    assert_eq!((cell_named(db, "INV")?.id, &cell_named(db, "INV")?.views[..]), (CellId(16), &[ViewId(17)][..]));
    assert_eq!((shapes(db, ViewId(13))?, shapes(db, ViewId(17))?), (vec![14], vec![18]));
    assert_eq!((shapes(db, V6)?, placed(db, V6)?), (vec![7], vec![(19, "X1", 16)]));
    assert_eq!(merged.renumbered, [IdRun { theirs: 12, count: 4, merged: 16 }]);
    assert_eq!(merged.check_again, [], "TOP and all that it places are as in theirs");
    assert_eq!(
        merged.changes,
        [
            (Side::Ours, Place::Cell(cell("BUF")), Change::Added),
            (Side::Theirs, Place::Cell(cell("INV")), Change::Added),
            (Side::Theirs, Place::View(layout("TWO")), Change::Changed),
        ]
    );
    Ok(())
}

/// The first merge gave the objects of theirs other identifiers, and theirs goes on with the old ones. There 12 is INV, and
/// in ours it is BUF.
#[test]
fn a_branch_can_be_merged_again() -> Result<()> {
    let base = example()?;
    let (ours, theirs) = own_cells(&base)?;
    let ours = merged(&base, &ours, &theirs)?.database;
    let later = edited(&theirs, |db| db.place_instance(V6, CellId(12), "X2", at(50)).map(drop))?;
    assert_eq!(counters(&later), (17, 16));

    let merged = merged(&theirs, &ours, &later)?;
    let db = &merged.database;
    assert_eq!(counters(db), (21, 17));
    assert_eq!((shapes(db, V6)?, placed(db, V6)?), (vec![7], vec![(19, "X1", 16), (20, "X2", 16)]));
    assert_eq!(cell_named(db, "INV")?.id, CellId(16));
    assert_eq!(cell_named(db, "BUF")?.id, CellId(12));
    // A script of that branch needs the identifiers of the first merge too.
    assert_eq!(merged.renumbered, [IdRun { theirs: 12, count: 5, merged: 16 }]);
    assert_eq!(merged.changes.len(), 2, "{:?}", merged.changes);
    Ok(())
}

#[test]
fn different_changes_of_one_view_stop_the_merge() -> Result<()> {
    let base = example()?;
    let moved = edited(&base, |db| db.set_shape_geometry(V3, ShapeId(4), rect(11)).map(drop))?;
    let others = [
        edited(&base, |db| db.remove_shape(V3, ShapeId(4)).map(drop))?,
        edited(&base, |db| db.insert_shape(V3, LayerId(1), label("a")).map(drop))?,
        edited(&base, |db| db.set_shape_layer(V3, ShapeId(4), LayerId(2)).map(drop))?,
    ];
    let files = VERSIONS.map(|version| (version, DocumentId::View(ViewKind::Layout, V3))).to_vec();
    let expected = MergeConflict { problem: MergeProblem::View(layout("ONE")), files };
    for other in &others {
        assert_eq!(conflicts(&base, &moved, other)?, std::slice::from_ref(&expected));
        // One version can be taken as it is.
        for (side, whole, left_out) in [(Side::Ours, &moved, Side::Theirs), (Side::Theirs, other, Side::Ours)] {
            let take = BTreeMap::from([(layout("ONE"), side)]);
            let merged = joined(merge(Versions { base: &base, ours: &moved, theirs: other }, &take, [true; 2])?)?;
            assert!(same(&merged.database, V3, whole, V3)?);
            assert_eq!(merged.left_out, [(left_out, layout("ONE"))]);
            assert_eq!(merged.changes, [(side, Place::View(layout("ONE")), Change::Changed)]);
            assert_eq!(merged.check_again, []);
        }
    }
    // What is taken from theirs gets new identifiers, and the view keeps its own.
    let take = BTreeMap::from([(layout("ONE"), Side::Theirs)]);
    let taken = joined(merge(Versions { base: &base, ours: &moved, theirs: &others[1] }, &take, [true; 2])?)?;
    assert_eq!((shapes(&taken.database, V3)?, counters(&taken.database)), (vec![13, 14], (15, 13)));
    Ok(())
}

#[test]
fn only_a_view_that_both_sides_changed_can_be_taken() -> Result<()> {
    let base = example()?;
    let ours = edited(&base, |db| db.set_shape_geometry(V3, ShapeId(4), rect(11)).map(drop))?;
    let theirs = edited(&base, |db| db.set_shape_geometry(V6, ShapeId(7), rect(11)).map(drop))?;
    for name in [layout("ONE"), layout("TWO"), layout("TOP"), layout("NONE"), view("ONE", ViewKind::Symbol)] {
        let expected = format!("the {} of cell {:?} in library \"analog\" was not changed in two ways", name.kind, name.cell.cell);
        let refused = reason(merge(Versions { base: &base, ours: &ours, theirs: &theirs }, &BTreeMap::from([(name, Side::Ours)]), [true; 2]));
        assert!(refused.starts_with(&expected), "{refused}");
    }
    Ok(())
}

#[test]
fn a_layout_and_a_schematic_of_one_cell_come_together() -> Result<()> {
    let base = example()?;
    let ours = edited(&base, |db| db.set_shape_geometry(V3, ShapeId(4), rect(11)).map(drop))?;
    let theirs = edited(&base, |db| db.add_view(ONE, ViewKind::Schematic).map(drop))?;
    let merged = merged(&base, &ours, &theirs)?;
    assert_eq!(merged.database.cell(ONE)?.views, [V3, ViewId(13)]);
    assert_eq!(counters(&merged.database), (14, 13), "12 is free in ours, but new identifiers start at the higher counter");
    assert_eq!(merged.check_again, [check("ONE"), check("TOP")]);
    Ok(())
}

#[test]
fn two_placements_in_one_cell_stop_the_merge() -> Result<()> {
    let base = example()?;
    let place = |name: &'static str| {
        edited(&base, |db| {
            let cell = add_cell(db, name, 7)?;
            db.place_instance(V9, cell, name, at(300)).map(drop)
        })
    };
    let found = conflicts(&base, &place("BUF")?, &place("INV")?)?;
    assert_eq!(found.iter().map(|conflict| &conflict.problem).collect::<Vec<_>>(), [&MergeProblem::View(layout("TOP"))]);
    Ok(())
}

#[test]
fn a_cell_that_both_sides_make_is_one_cell() -> Result<()> {
    let base = example()?;
    let ours = edited(&base, |db| add_cell(db, "INV", 30).map(drop))?;
    let same = edited(&base, |db| {
        db.insert_shape(V6, LayerId(1), label("x"))?;
        add_cell(db, "INV", 30).map(drop)
    })?;
    let one = merged(&base, &ours, &same)?;
    assert_eq!((&cell_named(&one.database, "INV")?.views[..], one.made_twice), (&[ViewId(13)][..], vec![Place::Cell(cell("INV"))]));
    assert_eq!(cell_named(&one.database, "INV")?.id, CellId(12));
    assert_eq!(one.renumbered, [IdRun { theirs: 12, count: 1, merged: 16 }, IdRun { theirs: 13, count: 3, merged: 12 }]);
    assert_eq!(one.check_again, [], "TOP is as in theirs");

    let other = edited(&base, |db| add_cell(db, "INV", 31).map(drop))?;
    let files = [Version::Ours, Version::Theirs].map(|version| (version, DocumentId::View(ViewKind::Layout, ViewId(13)))).to_vec();
    assert_eq!(conflicts(&base, &ours, &other)?, [MergeConflict { problem: MergeProblem::View(layout("INV")), files }]);

    let schematic = edited(&base, |db| {
        let cell = db.create_cell(LIBRARY, "INV")?;
        db.add_view(cell, ViewKind::Schematic).map(drop)
    })?;
    let both = merged(&base, &ours, &schematic)?;
    assert_eq!(cell_named(&both.database, "INV")?.views, [ViewId(13), ViewId(15)]);
    assert_eq!(both.made_twice, [Place::Cell(cell("INV"))]);
    assert_eq!(both.check_again, [check("INV")]);
    Ok(())
}

/// The library, the cell and the symbol that the first use of a device makes.
fn device(db: &mut Database, view: ViewId, name: &str) -> Result<()> {
    let library = db.create_library("example")?;
    let cell = db.create_cell(library, "nmos")?;
    let symbol = db.add_view(cell, ViewKind::Symbol)?;
    db.insert_shape(symbol, LayerId(4_000_000_004), label("d"))?;
    let net = db.create_net(symbol, "d")?;
    db.create_port(symbol, "d", net, PortDirection::InOut)?;
    db.place_instance(view, cell, name, at(0)).map(drop)
}

#[test]
fn the_first_use_of_a_device_on_both_sides_makes_one_cell() -> Result<()> {
    let base = example()?;
    let ours = edited(&base, |db| device(db, V3, "M1"))?;
    let theirs = edited(&base, |db| {
        db.insert_shape(V6, LayerId(1), label("x"))?;
        device(db, V6, "M2")
    })?;
    let merged = merged(&base, &ours, &theirs)?;
    let db = &merged.database;
    assert_eq!(db.libraries().map(|library| (library.id.0, library.name.as_str())).collect::<Vec<_>>(), [(1, "analog"), (12, "example")]);
    assert_eq!((placed(db, V3)?, placed(db, V6)?), (vec![(18, "M1", 13)], vec![(21, "M2", 13)]));
    assert_eq!(db.view(ViewId(14))?, ours.view(ViewId(14))?);
    let nmos = CellName { library: "example".into(), cell: "nmos".into() };
    assert_eq!(merged.made_twice, [Place::Library("example".into()), Place::Cell(nmos)]);

    // The same library with a flag on one side only.
    let locked = edited(&theirs, |db| db.set_read_only(LibraryId(13), true))?;
    let files = vec![(Version::Ours, DocumentId::Library(LibraryId(12))), (Version::Theirs, DocumentId::Library(LibraryId(13)))];
    assert_eq!(conflicts(&base, &ours, &locked)?, [MergeConflict { problem: MergeProblem::ReadOnly { library: "example".into() }, files }]);
    Ok(())
}

#[test]
fn the_flag_of_a_library_follows_the_side_that_changed_it() -> Result<()> {
    let base = example()?;
    let locked = edited(&base, |db| db.set_read_only(LIBRARY, true))?;
    let extended = edited(&base, |db| db.insert_shape(V3, LayerId(1), label("a")).map(drop))?;
    for (ours, theirs, side) in [(&locked, &extended, Side::Ours), (&extended, &locked, Side::Theirs)] {
        let merged = merged(&base, ours, theirs)?;
        assert!(merged.database.library(LIBRARY)?.read_only);
        assert_eq!(shapes(&merged.database, V3)?.len(), 2);
        assert!(merged.changes.contains(&(side, Place::Library("analog".into()), Change::Changed)));
        assert_eq!(merged.check_again, []);
    }
    Ok(())
}

/// The example with a cell BUF = 12 that nothing places yet.
fn with_buffer() -> Result<Database> {
    edited(&example()?, |db| add_cell(db, "BUF", 30).map(drop))
}

#[test]
fn a_cell_that_one_side_removed_is_gone_if_the_other_left_it_alone() -> Result<()> {
    let base = with_buffer()?;
    let removed = without(&base, &["BUF"])?;
    let edited = edited(&base, |db| db.insert_shape(V3, LayerId(1), label("a")).map(drop))?;
    for (ours, theirs, side) in [(&removed, &edited, Side::Ours), (&edited, &removed, Side::Theirs)] {
        let merged = merged(&base, ours, theirs)?;
        assert!(merged.database.find_cell(LIBRARY, "BUF").is_err() && merged.database.view(ViewId(13)).is_err());
        assert_eq!(merged.database.library(LIBRARY)?.cells, [ONE, TWO, TOP]);
        assert!(merged.changes.contains(&(side, Place::Cell(cell("BUF")), Change::Removed)));
        assert_eq!(merged.check_again, []);
    }
    Ok(())
}

#[test]
fn a_cell_that_one_side_removed_and_the_other_changed_stops_the_merge() -> Result<()> {
    let base = with_buffer()?;
    let removed = without(&base, &["BUF"])?;
    let v13 = DocumentId::View(ViewKind::Layout, ViewId(13));
    let changed = edited(&base, |db| db.insert_shape(ViewId(13), LayerId(1), label("a")).map(drop))?;
    let extended = edited(&base, |db| db.add_view(CellId(12), ViewKind::Schematic).map(drop))?;
    let v15 = DocumentId::View(ViewKind::Schematic, ViewId(15));
    for (other, files) in [(&changed, vec![(Version::Base, v13), (Version::Theirs, v13)]), (&extended, vec![(Version::Theirs, v15)])] {
        let problem = MergeProblem::Removed { place: Place::Cell(cell("BUF")), by: Side::Ours };
        assert_eq!(conflicts(&base, &removed, other)?, [MergeConflict { problem, files }]);
    }
    // A placement of it alone does not change the cell, but it cannot stay.
    let placed = edited(&base, |db| db.place_instance(V9, CellId(12), "X3", at(300)).map(drop))?;
    let places = |by: Side, side: Version| {
        let problem = MergeProblem::PlacesRemoved { view: layout("TOP"), instance: "X3".into(), master: cell("BUF"), by };
        MergeConflict { problem, files: vec![(side, DocumentId::View(ViewKind::Layout, V9))] }
    };
    assert_eq!(conflicts(&base, &removed, &placed)?, [places(Side::Ours, Version::Theirs)]);
    assert_eq!(conflicts(&base, &placed, &removed)?, [places(Side::Theirs, Version::Ours)]);
    // Ours has used the identifiers of BUF again for a cell PAD, because going back also takes back the counter.
    let mut parts = removed.to_parts();
    parts.next_id = 12;
    let reused = edited(&Database::from_parts(parts)?, |db| add_cell(db, "PAD", 1).map(drop))?;
    assert_eq!(cell_named(&reused, "PAD")?.id, CellId(12));
    assert_eq!(conflicts(&base, &reused, &placed)?, [places(Side::Ours, Version::Theirs)]);
    // The two together are two problems.
    let both = edited(&placed, |db| db.insert_shape(ViewId(13), LayerId(1), label("a")).map(drop))?;
    let found = conflicts(&base, &removed, &both)?;
    assert!(matches!(found[0].problem, MergeProblem::Removed { .. }) && found[1] == places(Side::Ours, Version::Theirs) && found.len() == 2);
    Ok(())
}

#[test]
fn a_view_that_is_taken_still_may_not_place_a_removed_cell() -> Result<()> {
    let base = with_buffer()?;
    let ours = edited(&without(&base, &["BUF"])?, |db| db.move_instance(V9, InstanceId(10), at(7)).map(drop))?;
    let theirs = edited(&base, |db| db.place_instance(V9, CellId(12), "X3", at(300)).map(drop))?;
    let take = |side| merge(Versions { base: &base, ours: &ours, theirs: &theirs }, &BTreeMap::from([(layout("TOP"), side)]), [true; 2]);
    assert!(
        matches!(take(Side::Theirs)?, MergeOutcome::Conflicts(found) if matches!(found[..], [MergeConflict { problem: MergeProblem::PlacesRemoved { .. }, .. }]))
    );
    assert_eq!(placed(&joined(take(Side::Ours)?)?.database, V9)?.len(), 2);
    Ok(())
}

#[test]
fn a_library_is_removed_whole_or_not_at_all() -> Result<()> {
    let base = edited(&example()?, |db| {
        let library = db.create_library("pads")?;
        let cell = db.create_cell(library, "PAD")?;
        db.add_view(cell, ViewKind::Layout).map(drop)
    })?;
    let removed = without(&base, &["pads"])?;
    let elsewhere = edited(&base, |db| db.insert_shape(V3, LayerId(1), label("a")).map(drop))?;
    assert_eq!(merged(&base, &removed, &elsewhere)?.database.libraries().count(), 1);
    assert!(merged(&base, &elsewhere, &removed)?.changes.contains(&(Side::Theirs, Place::Library("pads".into()), Change::Removed)));

    let l12 = [Version::Base, Version::Theirs].map(|version| (version, DocumentId::Library(LibraryId(12))));
    let v14 = [Version::Base, Version::Theirs].map(|version| (version, DocumentId::View(ViewKind::Layout, ViewId(14))));
    let changes: [(Edit, Vec<_>); 4] = [
        (|db| db.set_read_only(LibraryId(12), true), l12.to_vec()),
        (|db| db.create_cell(LibraryId(12), "NEW").map(drop), l12.to_vec()),
        (|db| db.insert_shape(ViewId(14), LayerId(1), rect(1)).map(drop), [l12, v14].concat()),
        // The placed cell is new, so the library is all that ours removed.
        (
            |db| {
                let cell = db.create_cell(LibraryId(12), "NEW")?;
                db.place_instance(V9, cell, "X3", at(0)).map(drop)
            },
            l12.to_vec(),
        ),
    ];
    for (change, files) in changes {
        let problem = MergeProblem::Removed { place: Place::Library("pads".into()), by: Side::Ours };
        assert_eq!(conflicts(&base, &removed, &edited(&base, change)?)?, [MergeConflict { problem, files }]);
    }
    Ok(())
}

#[test]
fn a_view_that_one_side_removed_and_the_other_changed_stops_the_merge() -> Result<()> {
    let base = example()?;
    let mut parts = base.to_parts();
    parts.views.retain(|view| view.id != V6);
    parts.cells[1].views.clear();
    parts.revision.0 += 1;
    let removed = Database::from_parts(parts)?;
    let changed = edited(&base, |db| db.insert_shape(V6, LayerId(1), label("a")).map(drop))?;
    let files = [Version::Base, Version::Theirs].map(|version| (version, DocumentId::View(ViewKind::Layout, V6))).to_vec();
    let problem = MergeProblem::Removed { place: Place::View(layout("TWO")), by: Side::Ours };
    assert_eq!(conflicts(&base, &removed, &changed)?, [MergeConflict { problem, files }]);

    let elsewhere = edited(&base, |db| db.insert_shape(V3, LayerId(1), label("a")).map(drop))?;
    let merged = merged(&base, &elsewhere, &removed)?;
    assert_eq!((merged.database.cell(TWO)?.views.len(), merged.changes[1].2), (0, Change::Removed));
    Ok(())
}

#[test]
fn cells_that_would_contain_each_other_stop_the_merge() -> Result<()> {
    let base = example()?;
    let ours = edited(&base, |db| db.place_instance(V3, TWO, "A", at(0)).map(drop))?;
    let theirs = edited(&base, |db| db.place_instance(V6, ONE, "B", at(0)).map(drop))?;
    let problem = MergeProblem::Cycle { placements: vec![(layout("ONE"), "A".into()), (layout("TWO"), "B".into())] };
    let files = vec![(Version::Ours, DocumentId::View(ViewKind::Layout, V3)), (Version::Theirs, DocumentId::View(ViewKind::Layout, V6))];
    assert_eq!(conflicts(&base, &ours, &theirs)?, [MergeConflict { problem, files }]);
    Ok(())
}

/// Two chains of cells, each placing the next one, and what makes a loop of them.
#[test]
fn deep_designs_take_no_call_stack() -> Result<()> {
    const HALF: u64 = 50_000;
    let mut parts = DatabaseParts { next_id: 1, revision: Revision(1), libraries: vec![], cells: vec![], views: vec![] };
    let mut library = Library { id: LIBRARY, name: "analog".into(), cells: vec![], read_only: false };
    let (id_of, view_of, instance_of) = (|n: u64| CellId(3 * n + 2), |n: u64| ViewId(3 * n + 3), |n: u64| InstanceId(3 * n + 4));
    let instance = |n: u64, master: u64| Instance {
        id: instance_of(n),
        name: "X".into(),
        master: id_of(master),
        transform: Transform::default(),
        array: None,
        parameters: vec![],
        placed_for: None,
    };
    for n in 0..2 * HALF {
        library.cells.push(id_of(n));
        parts.cells.push(Cell { id: id_of(n), library: LIBRARY, name: format!("C{n:06}"), views: vec![view_of(n)] });
        let mut view = CellView::empty(view_of(n), id_of(n), ViewKind::Layout);
        if (n + 1) % HALF != 0 {
            view.instances.insert(instance_of(n), instance(n, n + 1));
        }
        parts.views.push(view);
    }
    parts.libraries.push(library);
    parts.next_id = 6 * HALF + 2;
    let base = Database::from_parts(parts)?;

    let ours = edited(&base, |db| db.insert_shape(view_of(HALF - 1), LayerId(1), rect(1)).map(drop))?;
    let theirs = edited(&base, |db| db.insert_shape(view_of(0), LayerId(1), rect(1)).map(drop))?;
    let merged = merged(&base, &ours, &theirs)?;
    assert_eq!(merged.check_again, [check("C000000")], "all cells below it are as in ours");

    let ours = edited(&base, |db| db.place_instance(view_of(HALF - 1), id_of(HALF), "X", at(0)).map(drop))?;
    let theirs = edited(&base, |db| db.place_instance(view_of(2 * HALF - 1), id_of(0), "X", at(0)).map(drop))?;
    let [MergeConflict { problem: MergeProblem::Cycle { placements }, files }] = &conflicts(&base, &ours, &theirs)?[..] else { panic!("no loop") };
    assert_eq!((placements.len() as u64, files.len() as u64), (2 * HALF, 2 * HALF));
    Ok(())
}

/// A view with every kind of object and reference, whose identifiers start at `first`.
fn full_view(first: u64) -> Result<Database> {
    let mut parts = Database::new()?.to_parts();
    let id = |n: u64| first + n;
    parts.libraries.push(Library { id: LibraryId(id(0)), name: "analog".into(), cells: vec![CellId(id(1)), CellId(id(2))], read_only: false });
    parts.cells.push(Cell { id: CellId(id(1)), library: LibraryId(id(0)), name: "LEAF".into(), views: vec![] });
    parts.cells.push(Cell { id: CellId(id(2)), library: LibraryId(id(0)), name: "FULL".into(), views: vec![ViewId(id(3))] });
    let nets = [(4, "a"), (5, "b")].map(|(n, name)| (NetId(id(n)), Net { id: NetId(id(n)), name: name.into(), global: false }));
    let ports = [(6, "p", 4), (7, "q", 5), (8, "r", 4)]
        .map(|(n, name, net)| (PortId(id(n)), Port { id: PortId(id(n)), name: name.into(), net: NetId(id(net)), direction: PortDirection::Input }));
    let shapes = [(9, Some(4)), (10, Some(5)), (11, None)].map(|(n, net)| {
        (ShapeId(id(n)), Shape { id: ShapeId(id(n)), layer: LayerId(1), geometry: rect(n as i64 + 1), net: net.map(|net| NetId(id(net))) })
    });
    let array = Some(ArraySpec { columns: 2, rows: 1, column_pitch: Point { x: 5, y: 0 }, row_pitch: Point { x: 0, y: 5 } });
    let instances = [(12, "X1"), (13, "X2")].map(|(n, name)| {
        let parameters = vec![("w".into(), "1u".into()), ("l".into(), "2u".into())];
        let instance = Instance {
            id: InstanceId(id(n)),
            name: name.into(),
            master: CellId(id(1)),
            transform: at(3),
            array,
            parameters,
            placed_for: Some(InstanceId(1)),
        };
        (InstanceId(id(n)), instance)
    });
    let clock = PinAttributes { direction: PinDirection::Input, usage: PinUse::Clock, shape: None };
    let info = AbstractInfo {
        outline: Rect { min: Point { x: 0, y: 0 }, max: Point { x: 9, y: 9 } },
        foreign: Some("FULL".into()),
        class: Some(crate::CellClass::Core),
        symmetry: Symmetry::default(),
        sites: vec!["core".into(), "tall".into()],
        pins: vec![AbstractPin { port: PortId(id(7)), attributes: clock }],
        later_ports: vec![LaterPort { shape: ShapeId(id(10)), block: 1 }],
    };
    parts.views.push(CellView {
        id: ViewId(id(3)),
        cell: CellId(id(2)),
        kind: ViewKind::Abstract,
        shapes: shapes.into_iter().collect(),
        instances: instances.into_iter().collect(),
        nets: nets.into_iter().collect(),
        ports: ports.into_iter().collect(),
        abstract_info: Some(info),
    });
    parts.next_id = id(14);
    Database::from_parts(parts)
}

fn first_of<K: Ord + Clone, V: Clone>(map: &mut SharedMap<K, V>) -> &mut V {
    map.values_mut().next().unwrap()
}

type EditView = fn(&mut CellView);
type EditRecord = fn(&mut AbstractInfo);

#[test]
fn contents_are_the_same_whatever_the_identifiers_are_and_differ_after_any_change() -> Result<()> {
    let (one, two) = (full_view(1)?, full_view(1000)?);
    let (view, other) = (ViewId(4), ViewId(1003));
    assert!(same(&one, view, &two, other)? && same(&two, other, &one, view)?);

    // A net that takes the place of another one stays in the same view, so these views can be loaded.
    let edits: [EditView; 22] = [
        |view| view.kind = ViewKind::Layout,
        |view| first_of(&mut view.nets).name = "c".into(),
        |view| first_of(&mut view.nets).global = true,
        |view| drop(view.nets.insert(NetId(2000), Net { id: NetId(2000), name: "z".into(), global: false })),
        |view| first_of(&mut view.ports).name = "s".into(),
        |view| first_of(&mut view.ports).net = NetId(1005),
        |view| first_of(&mut view.ports).direction = PortDirection::Output,
        |view| {
            // Two ports change places.
            first_of(&mut view.ports).name = "r".into();
            view.ports.get_mut(&PortId(1008)).unwrap().name = "p".into();
        },
        |view| drop(view.ports.remove(&PortId(1008))),
        |view| first_of(&mut view.instances).name = "X3".into(),
        |view| first_of(&mut view.instances).transform = at(4),
        |view| first_of(&mut view.instances).array = None,
        |view| first_of(&mut view.instances).parameters.reverse(),
        |view| first_of(&mut view.instances).parameters[0].1 = "3u".into(),
        |view| first_of(&mut view.instances).placed_for = None,
        |view| drop(view.instances.remove(&InstanceId(1013))),
        |view| first_of(&mut view.shapes).layer = LayerId(2),
        |view| first_of(&mut view.shapes).geometry = rect(77),
        |view| first_of(&mut view.shapes).net = Some(NetId(1005)),
        |view| first_of(&mut view.shapes).net = None,
        |view| drop(view.shapes.remove(&ShapeId(1011))),
        |view| view.abstract_info = None,
    ];
    let records: [EditRecord; 9] = [
        |info| info.outline.max.x = 10,
        |info| info.foreign = None,
        |info| info.class = None,
        |info| info.symmetry.x = true,
        |info| info.sites.reverse(),
        |info| info.pins.clear(),
        |info| info.pins[0].port = PortId(1006),
        |info| info.later_ports[0].block = 2,
        |info| info.later_ports[0].shape = ShapeId(1009),
    ];
    let differs = |index: usize, edit: &dyn Fn(&mut CellView)| -> Result<()> {
        let mut parts = two.to_parts();
        edit(&mut parts.views[0]);
        let changed = Database::unchecked(parts);
        assert!(!same(&one, view, &changed, other)? && !same(&changed, other, &one, view)?, "{index}");
        Ok(())
    };
    for (index, edit) in edits.iter().enumerate() {
        differs(index, edit)?;
    }
    for (index, edit) in records.iter().enumerate() {
        differs(100 + index, &|view| edit(view.abstract_info.as_mut().unwrap()))?;
    }
    // A cell with the same identifier and another name, or in a library with another name.
    for rename in [|parts: &mut DatabaseParts| parts.cells[0].name = "LEAF2".into(), |parts: &mut DatabaseParts| parts.libraries[0].name = "x".into()]
    {
        let mut parts = one.to_parts();
        rename(&mut parts);
        assert!(!same(&one, view, &Database::from_parts(parts)?, view)?);
    }
    Ok(())
}

/// What a project folder holds after `git merge`, if somebody has worked on in it or Git has joined two drawings.
#[test]
fn what_no_version_has_is_found_by_its_names() -> Result<()> {
    let base = example()?;
    let ours = edited(&base, |db| db.set_shape_geometry(V3, ShapeId(4), rect(11)).map(drop))?;
    let theirs = edited(&base, |db| add_cell(db, "BUF", 30).map(drop))?;
    let versions = Versions { base: &base, ours: &ours, theirs: &theirs };
    let find = |versions: Versions<'_>, files: &DatabaseParts| -> Result<Option<Other>> {
        let (others, count) = versions.find_others(files, 9)?;
        assert!(others.len() == count && count < 2, "{others:?}");
        Ok(others.into_iter().next())
    };
    let found = |design: &Database| find(versions, &design.to_parts());
    for design in [&base, &ours, &theirs, &merged(&base, &ours, &theirs)?.database] {
        assert_eq!(found(design)?, None);
    }
    // Also a view that both sides have changed is known as it is in base.
    let both = edited(&theirs, |db| db.set_shape_geometry(V3, ShapeId(4), rect(12)).map(drop))?;
    assert_eq!(find(Versions { theirs: &both, ..versions }, &base.to_parts())?, None);
    // Other identifiers do not count, and neither do the names of a placed cell if they are the same.
    let numbered = edited(&base, |db| {
        let buffer = db.create_library("other").and_then(|_| add_cell(db, "BUF", 30))?;
        db.remove_shape(V3, ShapeId(4))?;
        db.insert_shape(V3, LayerId(1), rect(11))?;
        assert_ne!(buffer, cell_named(&theirs, "BUF")?.id);
        Ok(())
    })?;
    assert_eq!(found(&numbered)?, Some(Other::Place(Place::Library("other".into()))));
    assert_eq!(found(&without(&numbered, &["other"])?)?, None);

    let in_all = |edit: fn(&mut Database) -> Result<()>| found(&edited(&ours, edit)?);
    assert_eq!(in_all(|db| db.set_read_only(LIBRARY, true))?, Some(Other::Place(Place::Library("analog".into()))));
    assert_eq!(in_all(|db| db.create_cell(LIBRARY, "NEW").map(drop))?, Some(Other::Place(Place::Cell(cell("NEW")))));
    assert_eq!(in_all(|db| db.add_view(ONE, ViewKind::Symbol).map(drop))?, Some(Other::Place(Place::View(view("ONE", ViewKind::Symbol)))));
    assert_eq!(in_all(|db| db.set_shape_geometry(V3, ShapeId(4), rect(12)).map(drop))?, Some(Other::Place(Place::View(layout("ONE")))));
    // An instance keeps its identifier and its name, but it is one of another cell.
    let mut parts = ours.to_parts();
    parts.views[2].instances.get_mut(&InstanceId(10)).unwrap().master = TWO;
    assert_eq!(found(&Database::from_parts(parts)?)?, Some(Other::Place(Place::View(layout("TOP")))));

    // Files that do not fit together. Two cells have one identifier, so it does not say what TOP places, and TOP is known only
    // with the identifiers that a version has.
    let mut parts = ours.to_parts();
    parts.cells.push(Cell { id: ONE, ..cell_named(&theirs, "BUF")?.clone() });
    assert_eq!(find(versions, &parts)?, None);
    let top = parts.views[2].clone();
    parts.views[2].instances =
        top.instances.values().map(|x| (InstanceId(x.id.0 + 90), Instance { id: InstanceId(x.id.0 + 90), ..x.clone() })).collect();
    assert_eq!(find(versions, &parts)?, Some(Other::Place(Place::View(layout("TOP")))));
    parts.cells.pop();
    assert_eq!(find(versions, &parts)?, None, "the same but for identifiers");
    // A view whose cell is in no file.
    parts.views[2].cell = CellId(77);
    assert_eq!(find(versions, &parts)?, Some(Other::View(ViewKind::Layout, V9)));
    Ok(())
}

/// The first one can be a mixture that Git made, and the next one somebody's work.
#[test]
fn all_that_no_version_has_is_counted_and_what_is_new_whole_counts_once() -> Result<()> {
    let base = example()?;
    let (ours, theirs) = (edited(&base, |db| add_cell(db, "BUF", 30).map(drop))?, edited(&base, |db| add_cell(db, "INV", 30).map(drop))?);
    let versions = Versions { base: &base, ours: &ours, theirs: &theirs };
    let files = edited(&ours, |db| {
        db.set_shape_geometry(V3, ShapeId(4), rect(12))?;
        db.add_view(TWO, ViewKind::Symbol)?;
        add_cell(db, "NEW", 7)?;
        let late = db.create_library("late")?;
        let cell = db.create_cell(late, "ONE")?;
        db.add_view(cell, ViewKind::Layout).map(drop)
    })?
    .to_parts();
    let all = [Place::Library("late".into()), Place::Cell(cell("NEW")), Place::View(layout("ONE")), Place::View(view("TWO", ViewKind::Symbol))]
        .map(Other::Place);
    for most in 0..6 {
        assert_eq!(versions.find_others(&files, most)?, (all.iter().take(most).cloned().collect(), 4));
    }
    Ok(())
}

/// A library name of 1 MiB is in one file only, however many cells the library has. So it may not cost time for each cell.
#[test]
fn a_long_library_name_is_not_compared_for_each_cell() -> Result<()> {
    let mut base = Database::new()?;
    let library = base.create_library(&"l".repeat(1 << 20))?;
    (0..500).try_for_each(|n| base.create_cell(library, &format!("C{n}")).map(drop))?;
    let ours = edited(&base, |db| db.create_cell(library, "A").map(drop))?;
    let theirs = edited(&base, |db| db.create_cell(library, "B").map(drop))?;
    let (versions, files) = (Versions { base: &base, ours: &ours, theirs: &theirs }, ours.to_parts());
    let start = std::time::Instant::now();
    assert_eq!(versions.find_others(&files, 1)?, (vec![], 0));
    // It took about 10 seconds with a comparison for each cell, and takes a few milliseconds without.
    assert!(start.elapsed() < std::time::Duration::from_secs(3), "{:?}", start.elapsed());
    Ok(())
}

/// Ours has added a cell with the same number of objects as theirs, so every identifier of theirs belongs to an object of
/// the same kind in ours. A reference that is not renumbered points at one of those.
#[test]
fn every_reference_in_a_view_of_theirs_moves_along() -> Result<()> {
    let base = full_view(1)?;
    let extend = |name: &'static str, width: i64| {
        edited(&base, move |db| {
            let library = LibraryId(1);
            let leaf = db.create_cell(library, &format!("{name}_LEAF"))?;
            let pin = |pin: &str, usage| PinDefinition {
                name: pin.into(),
                attributes: PinAttributes { direction: PinDirection::Input, usage, shape: None },
                ports: vec![vec![(LayerId(1), rect(width))], vec![(LayerId(1), rect(width + 1))]],
            };
            let view = db.append_abstract(
                library,
                &AbstractDefinition {
                    name: name.into(),
                    outline: Rect { min: Point { x: 0, y: 0 }, max: Point { x: width, y: 1 } },
                    foreign: None,
                    class: None,
                    symmetry: Symmetry::default(),
                    sites: vec![],
                    pins: vec![pin(&format!("{name}_A"), PinUse::Clock), pin(&format!("{name}_B"), PinUse::Analog)],
                    obstructions: vec![],
                },
            )?;
            db.place_instance(view, leaf, "X1", at(width)).map(drop)
        })
    };
    let (ours, theirs) = (extend("OURS", 10)?, extend("THEIRS", 20)?);
    let merged = merged(&base, &ours, &theirs)?;
    let db = &merged.database;
    let (first, count) = (base.next_id, theirs.next_id - base.next_id);
    assert_eq!(merged.renumbered, [IdRun { theirs: first, count, merged: first + count }]);
    let new = |id: u64| id + count;

    let find = |db: &Database| db.find_view(db.find_cell(LIBRARY, "THEIRS")?, ViewKind::Abstract);
    let (old, view) = (theirs.view(find(&theirs)?.unwrap())?, db.view(find(db)?.unwrap())?);
    assert_eq!((view.id.0, view.cell.0), (new(old.id.0), new(old.cell.0)));
    assert_eq!(db.cell(view.cell)?.views, [view.id]);
    assert_eq!(
        db.library(LIBRARY)?.cells,
        [2, 3].into_iter().chain([first, first + 1, first + count, first + count + 1]).map(CellId).collect::<Vec<_>>()
    );
    let nets = |view: &CellView| view.shapes.values().map(|shape| shape.net.unwrap().0).collect::<Vec<_>>();
    assert_eq!(nets(view), nets(old).into_iter().map(new).collect::<Vec<_>>());
    assert!(view.ports.values().zip(old.ports.values()).all(|(port, old)| (port.id.0, port.net.0) == (new(old.id.0), new(old.net.0))));
    assert!(view.instances.values().zip(old.instances.values()).all(|(here, old)| (here.id.0, here.master.0) == (new(old.id.0), new(old.master.0))));
    let (info, old_info) = (view.abstract_info.as_ref().unwrap(), old.abstract_info.as_ref().unwrap());
    assert_eq!((info.pins.len(), info.later_ports.len()), (2, 2));
    assert!(info.pins.iter().zip(&old_info.pins).all(|(pin, old)| pin.port.0 == new(old.port.0)));
    assert!(info.later_ports.iter().zip(&old_info.later_ports).all(|(later, old)| later.shape.0 == new(old.shape.0)));
    // The same view apart from that, and the one of ours as it was.
    assert!(same(db, view.id, &theirs, old.id)?);
    let ours_view = find_named(&ours, "OURS")?;
    assert_eq!(db.view(ours_view)?, ours.view(ours_view)?);
    Ok(())
}

fn find_named(db: &Database, name: &str) -> Result<ViewId> {
    Ok(db.find_view(db.find_cell(LIBRARY, name)?, ViewKind::Abstract)?.unwrap())
}

/// Undo brings back an object under its old identifier. So a list of theirs can have an identifier between those of base that
/// base does not have.
#[test]
fn an_object_that_undo_brought_back_keeps_its_place_in_the_order() -> Result<()> {
    let mut start = example()?;
    let definition = |pins: &[&str]| AbstractDefinition {
        name: "ABS".into(),
        outline: Rect { min: Point { x: 0, y: 0 }, max: Point { x: 9, y: 9 } },
        foreign: None,
        class: None,
        symmetry: Symmetry::default(),
        sites: vec![],
        pins: pins
            .iter()
            .map(|name| PinDefinition {
                name: (*name).into(),
                attributes: PinAttributes { direction: PinDirection::Input, usage: PinUse::Clock, shape: None },
                ports: vec![vec![(LayerId(1), rect(1))], vec![(LayerId(1), rect(2))]],
            })
            .collect(),
        obstructions: vec![],
    };
    let view = start.append_abstract(LIBRARY, &definition(&["A", "B", "Y"]))?;
    let all: Vec<_> = start.view(view)?.ports.keys().copied().collect();
    let [a, b, y] = all[..] else { panic!("{all:?}") };
    let later = start.view(view)?.abstract_info.as_ref().unwrap().later_ports[1].shape;

    // Somebody removes B and one of its shapes, and commits. Theirs takes that back with undo.
    let base = edited(&start, |db| {
        db.remove_port(view, b)?;
        db.remove_shape(view, later).map(drop)
    })?;
    let theirs = edited(&base, |db| db.restore(start.clone()))?;
    let ours = edited(&base, |db| db.insert_shape(V3, LayerId(1), label("a")).map(drop))?;
    let merged = merged(&base, &ours, &theirs)?;
    let db = &merged.database;
    let first = ours.next_id;
    let named: Vec<_> = db.view(view)?.ports.values().map(|port| port.name.as_str()).collect();
    assert_eq!(named, ["A", "B", "Y"], "the order of the ports is that of the nodes in a netlist");
    assert_eq!(db.view(view)?.ports.keys().next(), Some(&a));
    let ids: Vec<_> = db.view(view)?.ports.keys().map(|port| port.0).collect();
    assert!(ids[1] >= first && ids[2] > ids[1] && !ids.contains(&y.0), "{ids:?}");
    let info = db.view(view)?.abstract_info.as_ref().unwrap();
    assert!(info.pins.is_sorted_by_key(|pin| pin.port) && info.later_ports.is_sorted_by_key(|later| later.shape));
    assert!(same(db, view, &theirs, view)?);
    Ok(())
}

#[test]
fn an_identifier_is_kept_until_the_first_object_that_base_does_not_have() {
    let kept = |theirs: &[u64]| carried_on(theirs, &[10, 25, 30], &[110, 125, 130]).collect::<Vec<_>>();
    assert_eq!(kept(&[10, 25, 30]), [(10, Some(110)), (25, Some(125)), (30, Some(130))]);
    assert_eq!(kept(&[25]), [(25, Some(125))]);
    assert_eq!(kept(&[10, 20, 25, 30, 40]), [(10, Some(110)), (20, None), (25, None), (30, None), (40, None)]);
    assert_eq!(kept(&[5, 10]), [(5, None), (10, None)]);
    assert_eq!(kept(&[10, 30, 31]), [(10, Some(110)), (30, Some(130)), (31, None)]);
}

#[test]
fn versions_that_are_no_base_and_two_branches_are_refused() -> Result<()> {
    let base = example()?;
    let ours = edited(&base, |db| db.insert_shape(V3, LayerId(1), label("a")).map(drop))?;
    let theirs = edited(&base, |db| {
        db.insert_shape(V6, LayerId(1), label("b"))?;
        db.insert_shape(V6, LayerId(1), label("c")).map(drop)
    })?;
    assert!(outcome(&base, &ours, &theirs).is_ok() && outcome(&base, &theirs, &ours).is_ok());
    for (base, ours, theirs, who) in [
        (&ours, &base, &theirs, "ours is at revision 11 with next_id 12, and the base at revision 12 with next_id 13. "),
        (&ours, &theirs, &base, "theirs is at revision 11 "),
        (&theirs, &base, &ours, "ours is at revision 11 "),
        (&theirs, &ours, &base, "ours is at revision 12 "),
        (&base, &base, &theirs, "ours and the base hold the same design, so there is nothing to merge"),
        (&base, &ours, &base, "theirs and the base hold the same design"),
        (&base, &ours, &ours, "ours and theirs hold the same design"),
    ] {
        let refused = reason(outcome(base, ours, theirs));
        assert!(refused.starts_with(who), "{refused}");
    }
    // Another design at the same revision, as after going back with Git and one edit.
    let mut parts = base.to_parts();
    parts.libraries[0].name = "digital".into();
    let gone_back = Database::from_parts(parts)?;
    let refused = reason(outcome(&base, &gone_back, &theirs));
    assert!(refused.contains("two of the folders are exchanged, or this branch took the project back with Git"), "{refused}");
    let mut parts = ours.to_parts();
    parts.revision = Revision(99);
    parts.next_id = 13;
    let base = edited(&base, |db| add_cell(db, "BUF", 1).map(drop))?;
    assert!(
        reason(outcome(&base, &Database::from_parts(parts)?, &edited(&base, |db| db.add_view(ONE, ViewKind::Symbol).map(drop))?))
            .contains("next_id 13")
    );
    Ok(())
}

/// Base should be the last common version. With an older one the merge knows less, and the list of changes shows it.
#[test]
fn an_older_base_gives_more_conflicts_and_can_drop_a_change_that_was_taken_back() -> Result<()> {
    let older = example()?;
    let width = |db: &Database, width| edited(db, |db| db.set_shape_geometry(V3, ShapeId(4), rect(width)).map(drop));
    let last = width(&older, 11)?;
    let ours = width(&last, 10)?;
    let theirs = edited(&last, |db| db.insert_shape(V6, LayerId(1), label("a")).map(drop))?;
    let drawn = |merged: &Merged| Ok(merged.database.view(V3)?.shapes.get(&ShapeId(4)).unwrap().geometry.clone());
    let (right, wrong) = (merged(&last, &ours, &theirs)?, merged(&older, &ours, &theirs)?);
    assert_eq!((drawn(&right)?, drawn(&wrong)?), (rect(10), rect(11)));
    let one = |side| (side, Place::View(layout("ONE")), Change::Changed);
    assert!(right.changes.contains(&one(Side::Ours)) && wrong.changes.contains(&one(Side::Theirs)));

    let ours = width(&last, 12)?;
    assert_eq!(merged(&last, &ours, &theirs)?.left_out, []);
    assert_eq!(conflicts(&older, &ours, &theirs)?.len(), 1);
    Ok(())
}

#[test]
fn counters_at_their_limit_are_refused_and_the_coordinate_range_is_free() -> Result<()> {
    let wide = Geometry::Rect(Rect { min: Point { x: i64::MIN, y: i64::MIN }, max: Point { x: i64::MAX, y: i64::MAX } });
    let far = Transform { offset: Point { x: i64::MIN, y: i64::MAX }, ..Transform::default() };
    let with = |next_id: u64, revision: u64| -> Result<_> {
        let mut parts = example()?.to_parts();
        (parts.next_id, parts.revision) = (next_id, Revision(revision));
        let base = Database::from_parts(parts)?;
        let ours = edited(&base, |db| db.set_shape_geometry(V3, ShapeId(4), wide.clone()).map(drop))?;
        let theirs = edited(&base, |db| {
            db.insert_shape(V6, LayerId(u32::MAX), wide.clone())?;
            db.place_instance(V6, ONE, "X", far).map(drop)
        })?;
        outcome(&base, &ours, &theirs)
    };
    let fits = joined(with(u64::MAX - 4, u64::MAX - 3)?)?;
    assert_eq!(counters(&fits.database), (u64::MAX, u64::MAX));
    assert_eq!(fits.database.view(V3)?.shapes.get(&ShapeId(4)).unwrap().geometry, wide);
    let added = fits.database.view(V6)?;
    assert_eq!(added.shapes.get(&ShapeId(u64::MAX - 2)).unwrap().geometry, wide);
    assert_eq!(added.instances.get(&InstanceId(u64::MAX - 1)).unwrap().transform, far);
    assert!(matches!(with(u64::MAX - 3, 11), Err(Refusal::Overflow { .. })));
    assert!(matches!(with(12, u64::MAX - 2), Err(Refusal::Overflow { .. })));
    Ok(())
}

/// The counter grows by one for each object that a side adds and for each one that gets a new identifier. It never doubles.
#[test]
fn fifty_merges_do_not_run_through_the_identifiers() -> Result<()> {
    let mut base = example()?;
    let (mut ours, mut theirs) = (base.clone(), base.clone());
    for round in 0..50 {
        for _ in 0..3 {
            ours.insert_shape(V3, LayerId(1), rect(round + 1))?;
            theirs.insert_shape(V6, LayerId(1), rect(round + 1))?;
        }
        let merged = merged(&base, &ours, &theirs)?;
        (base, ours) = (theirs.clone(), merged.database);
        assert_eq!(shapes(&ours, V6)?.len(), shapes(&theirs, V6)?.len());
    }
    assert_eq!(ours.next_id, 12 + 50 * (3 + 3));
    Ok(())
}

/// ONE and TWO with a symbol and a schematic each, where the schematic of TWO places ONE.
fn schematics() -> Result<Database> {
    edited(&example()?, |db| {
        for (cell, port) in [(ONE, "A"), (TWO, "B")] {
            let symbol = db.add_view(cell, ViewKind::Symbol)?;
            let net = db.create_net(symbol, port)?;
            db.create_port(symbol, port, net, PortDirection::Input)?;
            db.add_view(cell, ViewKind::Schematic)?;
        }
        let schematic = db.find_view(TWO, ViewKind::Schematic)?.unwrap();
        db.place_instance(schematic, ONE, "X1", at(0)).map(drop)
    })
}

#[test]
fn a_schematic_under_a_symbol_of_the_other_side_is_named() -> Result<()> {
    let base = schematics()?;
    let find = |cell, kind| base.find_view(cell, kind).map(Option::unwrap);
    let (symbol, schematic) = (find(ONE, ViewKind::Symbol)?, find(TWO, ViewKind::Schematic)?);
    let redraw = |db: &mut Database| db.insert_shape(symbol, LayerId(4_000_000_005), rect(3)).map(drop);
    let rewire = |db: &mut Database| db.insert_shape(schematic, LayerId(4_000_000_005), rect(3)).map(drop);
    let (redrawn, rewired) = (edited(&base, redraw)?, edited(&base, rewire)?);
    let expected = [check("TOP"), CheckAgain { cell: cell("TWO"), redrawn: vec![cell("ONE")] }];
    assert_eq!(merged(&base, &redrawn, &rewired)?.check_again, expected);
    assert_eq!(merged(&base, &rewired, &redrawn)?.check_again, expected);

    // Nobody changed the schematic, or one side changed both: it was seen with this symbol.
    let elsewhere = edited(&base, |db| db.insert_shape(V6, LayerId(1), label("a")).map(drop))?;
    let changed = [cell("TOP"), cell("TWO")].map(|cell| CheckAgain { cell, redrawn: vec![] });
    assert_eq!(merged(&base, &redrawn, &elsewhere)?.check_again, changed);
    let both = edited(&redrawn, rewire)?;
    assert_eq!(merged(&base, &both, &elsewhere)?.check_again, changed);
    let taken = merge(Versions { base: &base, ours: &both, theirs: &rewired }, &BTreeMap::new(), [true; 2])?;
    assert_eq!(joined(taken)?.check_again, [], "both sides changed the schematic alike");

    // A symbol that is gone is a change of it too.
    let mut parts = base.to_parts();
    parts.views.retain(|view| view.id != symbol);
    parts.cells.iter_mut().for_each(|cell| cell.views.retain(|view| *view != symbol));
    parts.revision.0 += 1;
    let without_symbol = Database::from_parts(parts)?;
    assert_eq!(merged(&base, &without_symbol, &rewired)?.check_again, expected);
    Ok(())
}

#[test]
fn a_cell_is_known_only_with_the_technology_of_the_result() -> Result<()> {
    let base = example()?;
    let ours = edited(&base, |db| add_cell(db, "BUF", 1).map(drop))?;
    let theirs = edited(&base, |db| db.insert_shape(V3, LayerId(1), label("a")).map(drop))?;
    let checked = |same| -> Result<Vec<CheckAgain>> {
        Ok(joined(merge(Versions { base: &base, ours: &ours, theirs: &theirs }, &BTreeMap::new(), same)?)?.check_again)
    };
    assert_eq!(checked([true, true])?, []);
    assert_eq!(checked([true, false])?, [check("ONE"), check("TOP")], "what theirs changed was not checked with this technology");
    assert_eq!(checked([false, true])?, [check("BUF")]);
    Ok(())
}

/// Git can merge the files of two branches that both used one identifier. The report has to say what the two objects are.
#[test]
fn an_identifier_that_is_used_twice_is_reported_with_both_objects() -> Result<()> {
    let mut parts = Database::new()?.to_parts();
    for (n, name) in [(0, "A"), (1, "B")] {
        let id = |first: u64| first + n;
        parts.libraries.push(Library { id: LibraryId(id(1)), name: format!("lib{name}"), cells: vec![CellId(id(3))], read_only: false });
        parts.cells.push(Cell { id: CellId(id(3)), library: LibraryId(id(1)), name: format!("C{name}"), views: vec![ViewId(id(5))] });
        let mut view = CellView::empty(ViewId(id(5)), CellId(id(3)), ViewKind::ExtractedNetlist);
        view.shapes.insert(ShapeId(id(7)), Shape { id: ShapeId(id(7)), layer: LayerId(1), geometry: rect(1), net: None });
        let instance = Instance {
            id: InstanceId(id(9)),
            name: format!("X{name}"),
            master: CellId(3),
            transform: at(0),
            array: None,
            parameters: vec![],
            placed_for: None,
        };
        view.instances.insert(instance.id, instance);
        view.nets.insert(NetId(id(11)), Net { id: NetId(id(11)), name: format!("n{name}"), global: false });
        let port = Port { id: PortId(id(13)), name: format!("p{name}"), net: NetId(id(11)), direction: PortDirection::Input };
        view.ports.insert(port.id, port);
        parts.views.push(view);
    }
    parts.next_id = 15;
    let described = |name: &str| {
        let cell = format!("cell \"C{name}\" in library \"lib{name}\"");
        let view = format!("extracted netlist view {} of {cell}", if name == "A" { 5 } else { 6 });
        [
            format!("library \"lib{name}\""),
            cell.clone(),
            view.clone(),
            format!("a shape in {view}"),
            format!("instance \"X{name}\" in {view}"),
            format!("net \"n{name}\" in {view}"),
            format!("port \"p{name}\" in {view}"),
        ]
    };
    // Give each kind of object in B the identifier of each kind of object in A.
    type SetId = fn(&mut DatabaseParts, u64);
    let set: [SetId; 7] = [
        |parts, id| parts.libraries[1].id.0 = id,
        |parts, id| parts.cells[1].id.0 = id,
        |parts, id| parts.views[1].id.0 = id,
        |parts, id| {
            let shape = Shape { id: ShapeId(id), layer: LayerId(1), geometry: rect(1), net: None };
            parts.views[1].shapes = [(shape.id, shape)].into_iter().collect();
        },
        |parts, id| {
            let instance = Instance { id: InstanceId(id), ..first_of(&mut parts.views[1].instances).clone() };
            parts.views[1].instances = [(instance.id, instance)].into_iter().collect();
        },
        |parts, id| {
            let net = Net { id: NetId(id), ..first_of(&mut parts.views[1].nets).clone() };
            parts.views[1].nets = [(net.id, net)].into_iter().collect();
        },
        |parts, id| {
            let port = Port { id: PortId(id), ..first_of(&mut parts.views[1].ports).clone() };
            parts.views[1].ports = [(port.id, port)].into_iter().collect();
        },
    ];
    let (first, second) = (described("A"), described("B"));
    for (id, one) in (1..).step_by(2).zip(&first) {
        for ((kind, set), two) in (0..).zip(&set).zip(&second) {
            let mut parts = parts.clone();
            set(&mut parts, id);
            let reported = reason(Database::from_parts(parts));
            let two = match kind {
                // The library or the cell that this one is in can be missing now.
                0 | 1 => two.split(" in ").next().unwrap_or_default().to_owned(),
                2 => two.replace("view 6", &format!("view {id}")),
                _ => two.clone(),
            };
            let said = reported.strip_prefix(&format!("identifier {id} is used twice, by "));
            assert!(
                said.is_some_and(|said| said.contains(one.as_str()) && said.contains(&two) && said.matches(" and by ").count() == 1),
                "{reported}"
            );
        }
    }
    Ok(())
}
