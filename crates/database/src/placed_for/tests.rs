//! A cell INV whose schematic has MN = 12, and a layout that places a cell for it.

use siliconcraft_geometry::{Point, Rect};
use siliconcraft_pdk::LayerId;

use super::*;
use crate::{ArraySpec, DatabaseParts, Geometry, LibraryId, Revision};

const LIBRARY: LibraryId = LibraryId(1);
const NMOS: CellId = CellId(2);
const DRAWN: CellId = CellId(3);
const INV: CellId = CellId(6);
const SCHEMATIC: ViewId = ViewId(7);
const LAYOUT: ViewId = ViewId(8);
const MN: InstanceId = InstanceId(12);

fn at(x: i64) -> Transform {
    Transform { offset: Point { x, y: 0 }, ..Transform::default() }
}

fn example() -> Result<Database> {
    let mut db = Database::new()?;
    assert_eq!(db.create_library("work")?, LIBRARY);
    assert_eq!((db.create_cell(LIBRARY, "nmos")?, db.create_cell(LIBRARY, "drawn")?), (NMOS, DRAWN));
    let view = db.add_view(DRAWN, ViewKind::Layout)?;
    db.insert_shape(view, LayerId(1), Geometry::Rect(Rect { min: Point { x: 0, y: 0 }, max: Point { x: 9, y: 9 } }))?;
    assert_eq!((db.create_cell(LIBRARY, "INV")?, db.add_view(INV, ViewKind::Schematic)?), (INV, SCHEMATIC));
    assert_eq!(db.add_view(INV, ViewKind::Layout)?, LAYOUT);
    for name in ["n1", "n2", "n3"] {
        db.create_net(SCHEMATIC, name)?;
    }
    assert_eq!(db.place_instance(SCHEMATIC, NMOS, "MN", at(0))?, MN);
    Ok(db)
}

fn reason<T: std::fmt::Debug>(result: Result<T>) -> String {
    match result {
        Err(Refusal::Invalid { reason, .. }) => reason,
        other => panic!("expected a refusal with a reason, not {other:?}"),
    }
}

/// Both ways of asking, which have to agree.
#[track_caller]
fn assert_link(db: &Database, placed: InstanceId, expected: LayoutLink) {
    assert_eq!(db.layout_link(LAYOUT, placed).unwrap(), expected);
    let back = if let LayoutLink::To(target) = expected { db.placed_layout_of(LAYOUT, target).unwrap() } else { Some(placed) };
    assert_eq!(back, Some(placed));
    if let LayoutLink::Gone(target) = expected {
        assert_ne!(db.placed_layout_of(LAYOUT, target).unwrap(), Some(placed));
    }
}

#[test]
fn a_link_leads_to_the_instance_until_that_is_removed_and_never_to_another_one() -> Result<()> {
    let mut db = example()?;
    let placed = db.place_for(LAYOUT, DRAWN, MN, at(5))?;
    let record = db.view(LAYOUT)?.instances.get(&placed).unwrap();
    assert_eq!((record.name.as_str(), record.master, record.transform, record.placed_for), ("MN", DRAWN, at(5), Some(MN)));
    assert_link(&db, placed, LayoutLink::To(MN));
    db.move_instance(LAYOUT, placed, at(70))?;
    db.move_instance(SCHEMATIC, MN, at(70))?;
    db.set_parameter(SCHEMATIC, MN, "w", "1u")?;
    assert_link(&db, placed, LayoutLink::To(MN));

    let before = db.clone();
    db.remove_instance(SCHEMATIC, MN)?;
    assert_link(&db, placed, LayoutLink::Gone(MN));
    let next = db.place_instance(SCHEMATIC, NMOS, "MN", at(0))?;
    assert_link(&db, placed, LayoutLink::Gone(MN));
    assert_eq!(db.placed_layout_of(LAYOUT, next)?, None);
    db.restore(before)?;
    assert_link(&db, placed, LayoutLink::To(MN));
    Ok(())
}

/// Files that somebody has put together by hand can say anything.
#[test]
fn a_link_leads_nowhere_if_anything_does_not_fit() -> Result<()> {
    let mut db = example()?;
    let placed = db.place_for(LAYOUT, DRAWN, MN, at(5))?;
    let other = db.place_instance(SCHEMATIC, NMOS, "MP", at(0))?;
    let array = ArraySpec { columns: 1, rows: 1, column_pitch: Point::default(), row_pitch: Point::default() };
    type Edit = fn(&mut DatabaseParts);
    let layout = |parts: &mut DatabaseParts| parts.views.iter().position(|view| view.id == LAYOUT).unwrap();
    let state = |edit: &dyn Fn(&mut DatabaseParts)| {
        let mut parts = db.to_parts();
        edit(&mut parts);
        Database::from_parts(parts).unwrap().layout_link(LAYOUT, placed).unwrap()
    };
    let of_placed = |edit: &dyn Fn(&mut Instance)| {
        state(&|parts| {
            let at = layout(parts);
            edit(parts.views[at].instances.get_mut(&placed).unwrap());
        })
    };
    assert_eq!(of_placed(&|_| {}), LayoutLink::To(MN));
    assert_eq!(of_placed(&|placed| placed.placed_for = None), LayoutLink::None);
    assert_eq!(of_placed(&|placed| placed.placed_for = Some(other)), LayoutLink::Gone(other), "the instance of that number is called MP");
    assert_eq!(of_placed(&|placed| placed.name = "mn".into()), LayoutLink::Gone(MN), "names are compared byte for byte");
    assert_eq!(of_placed(&|placed| placed.name = "MP".into()), LayoutLink::Gone(MN));
    assert_eq!(of_placed(&|instance| instance.placed_for = Some(placed)), LayoutLink::Gone(placed), "it is in the layout");
    assert_eq!(of_placed(&|instance| instance.placed_for = Some(InstanceId(LAYOUT.0))), LayoutLink::Gone(InstanceId(LAYOUT.0)));
    assert_eq!(of_placed(&|instance| instance.array = Some(array)), LayoutLink::Gone(MN), "an array is several");
    let edits: [Edit; 3] = [
        // The view is a symbol, or the schematic is one of another cell, or there is none.
        |parts| parts.views.iter_mut().filter(|view| view.id == LAYOUT).for_each(|view| view.kind = ViewKind::Symbol),
        |parts| {
            parts.views.iter_mut().filter(|view| view.id == SCHEMATIC).for_each(|view| view.cell = DRAWN);
            parts.cells.iter_mut().filter(|cell| cell.id == INV).for_each(|cell| cell.views.retain(|view| *view != SCHEMATIC));
            parts.cells.iter_mut().filter(|cell| cell.id == DRAWN).for_each(|cell| cell.views.push(SCHEMATIC));
        },
        |parts| {
            parts.views.retain(|view| view.id != SCHEMATIC);
            parts.cells.iter_mut().for_each(|cell| cell.views.retain(|view| *view != SCHEMATIC));
        },
    ];
    for edit in edits {
        assert_eq!(state(&edit), LayoutLink::Gone(MN));
    }
    Ok(())
}

#[test]
fn placing_for_an_instance_checks_the_views_the_name_and_the_hierarchy() -> Result<()> {
    let db = example()?;
    let mut nested = db.clone();
    let below = nested.create_cell(LIBRARY, "BELOW")?;
    let below_layout = nested.add_view(below, ViewKind::Layout)?;
    nested.place_instance(below_layout, INV, "X1", at(0))?;
    let mut taken = db.clone();
    taken.place_instance(LAYOUT, DRAWN, "MN", at(0))?;
    let mut locked = db.clone();
    locked.set_read_only(LIBRARY, true)?;
    let cases: [(&Database, ViewId, CellId, InstanceId, &str); 8] = [
        (&db, SCHEMATIC, DRAWN, MN, "is a schematic and no layout"),
        (&db, ViewId(4), DRAWN, MN, "no instance InstanceId(12) in the schematic of CellId(3)"),
        (&db, LAYOUT, DRAWN, InstanceId(99), "no instance InstanceId(99) in the schematic of CellId(6)"),
        (&db, LAYOUT, CellId(99), MN, "no cell"),
        (&db, ViewId(99), DRAWN, MN, "no view"),
        (&nested, LAYOUT, below, MN, "cyclic"),
        (&taken, LAYOUT, DRAWN, MN, "an instance named \"MN\" already exists"),
        (&locked, LAYOUT, DRAWN, MN, "read-only"),
    ];
    for (db, view, master, target, expected) in cases {
        let mut after = db.clone();
        let refused = reason(after.place_for(view, master, target, at(0)));
        assert!(refused.contains(expected), "{refused}");
        assert_eq!(&after, db);
    }
    // The last free number and the last revision.
    let mut last = db.clone();
    last.next_id = u64::MAX;
    assert_eq!(last.place_for(LAYOUT, DRAWN, MN, at(0)), Err(Refusal::overflow("database::Database::place_for")));
    assert!(last.view(LAYOUT)?.instances.is_empty());
    Ok(())
}

#[test]
fn only_that_command_records_an_instance() -> Result<()> {
    let mut db = example()?;
    let single = db.place_instance(LAYOUT, DRAWN, "MN", at(0))?;
    let array = ArraySpec { columns: 2, rows: 1, column_pitch: Point { x: 9, y: 0 }, row_pitch: Point::default() };
    let several = db.place_array_instance(LAYOUT, DRAWN, "MP", at(0), array)?;
    for placed in [single, several] {
        assert_link(&db, placed, LayoutLink::None);
    }
    assert_eq!(db.placed_layout_of(LAYOUT, MN)?, None);
    assert_eq!(db.placed_layout_of(LAYOUT, InstanceId(99))?, None);
    assert!(reason(db.layout_link(LAYOUT, MN)).contains("no instance"));
    assert!(reason(db.layout_link(ViewId(99), single)).contains("no view"));
    assert!(reason(db.placed_layout_of(ViewId(99), MN)).contains("no view"));
    Ok(())
}

/// A number that is still free would be that of the next object.
#[test]
fn loading_drops_a_number_that_the_counter_has_not_handed_out() -> Result<()> {
    let mut db = example()?;
    let placed = db.place_for(LAYOUT, DRAWN, MN, at(5))?;
    let plain = db.place_instance(LAYOUT, DRAWN, "other", at(9))?;
    let load = |target: u64| {
        let mut parts = db.to_parts();
        let view = parts.views.iter_mut().find(|view| view.id == LAYOUT).unwrap();
        view.instances.get_mut(&placed).unwrap().placed_for = Some(InstanceId(target));
        Database::from_parts(parts)
    };
    let next = db.next_id();
    for (target, expected) in [
        (MN.0, LayoutLink::To(MN)),
        (0, LayoutLink::Gone(InstanceId(0))),
        (next - 1, LayoutLink::Gone(InstanceId(next - 1))),
        (next, LayoutLink::None),
        (next + 1, LayoutLink::None),
        (u64::MAX, LayoutLink::None),
    ] {
        let mut loaded = load(target)?;
        assert_eq!(loaded.layout_link(LAYOUT, placed)?, expected, "{target}");
        assert_eq!((loaded.next_id(), loaded.revision()?), (next, db.revision()?), "the counters stay");
        assert_eq!(loaded.view(LAYOUT)?.instances.get(&plain), db.view(LAYOUT)?.instances.get(&plain));
        // Whatever is drawn next, also under the same name, it is not what the cell was placed for.
        loaded.remove_instance(SCHEMATIC, MN)?;
        for _ in 0..3 {
            let new = loaded.place_instance(SCHEMATIC, NMOS, "MN", at(0))?;
            assert_ne!(loaded.layout_link(LAYOUT, placed)?, LayoutLink::To(new));
            loaded.remove_instance(SCHEMATIC, new)?;
        }
    }
    assert_eq!(db.revision()?, Revision(14));
    Ok(())
}
