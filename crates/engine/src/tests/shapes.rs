//! Aligning, snapping and grid checks through a session, on a project bound to a 5 nm grid.

use siliconcraft_database::DatabaseParts;

use super::*;

type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

fn wire(x: i64, width: i64) -> Geometry {
    Geometry::Path(WirePath { points: vec![Point { x, y: 0 }, Point { x, y: 50 }], width, end: PathEnd::Flush })
}

/// A saved project whose layout `TOP` holds these shapes on layer 11, all on one net, with their ids
/// in the same order.
fn project(scratch: &Scratch, shapes: Vec<Geometry>, read_only: bool) -> Result<(Session, ViewId, Vec<ShapeId>)> {
    let package = scratch.0.join("package");
    write_installed_pdk(&package).map_err(|error| Refusal::io("test", error.to_string()))?;
    let dir = scratch.0.join("project");
    Session::create(&dir, "Layout", Some(&package))?;
    let mut database = Database::new()?;
    let library = database.create_library("analog")?;
    let cell = database.create_cell(library, "TOP")?;
    let view = database.add_view(cell, ViewKind::Layout)?;
    let net = database.create_net(view, "out")?;
    let mut ids = Vec::new();
    for geometry in shapes {
        let shape = database.insert_shape(view, LayerId(11), geometry)?;
        database.assign_net(view, shape, Some(net))?;
        ids.push(shape);
    }
    database.add_view(cell, ViewKind::Schematic)?;
    database.set_read_only(library, read_only)?;
    storage::save(&dir, &database)?;
    Ok((Session::open_with_pdk(&dir, &package)?, view, ids))
}

/// The design without the two counters that undo never rewinds.
fn content(session: &Session) -> DatabaseParts {
    DatabaseParts { next_id: 0, revision: Revision(0), ..session.database.to_parts() }
}

/// Undo and redo the last edit, then save and reopen: each gives back exactly the design it should.
fn check_history_and_storage(session: &mut Session, before: &DatabaseParts) -> TestResult {
    let after = content(session);
    assert_ne!(&after, before);
    session.undo()?.ok_or("nothing to undo")?;
    assert_eq!(&content(session), before);
    assert!(session.undo()?.is_none(), "the edit is one step");
    session.redo()?.ok_or("nothing to redo")?;
    assert_eq!(content(session), after);
    session.save()?;
    assert_eq!(Session::open(&session.dir)?.database()?, session.database()?);
    Ok(())
}

fn assert_only_geometry_changed(before: &DatabaseParts, session: &Session, view: ViewId, moved: &[(ShapeId, Geometry)]) -> TestResult {
    let mut expected = before.clone();
    let shapes = &mut expected.views.iter_mut().find(|candidate| candidate.id == view).ok_or("missing view")?.shapes;
    for (id, geometry) in moved {
        shapes.get_mut(id).ok_or("missing shape")?.geometry = geometry.clone();
    }
    assert_eq!(content(session), expected);
    Ok(())
}

#[test]
fn aligning_moves_the_selection_in_one_undoable_step() -> TestResult {
    let scratch = Scratch::new()?;
    let shapes = vec![Geometry::Rect(rect(0, 0, 10, 10)), Geometry::Rect(rect(30, 5, 50, 9)), wire(100, 10), Geometry::Rect(rect(-90, 0, -80, 9))];
    let (mut session, view, ids) = project(&scratch, shapes, false)?;
    let (before, base) = (content(&session), session.database()?.revision()?);
    let cell = session.database()?.view(view)?.cell;
    let events = session.subscribe()?;
    let origin = Origin::Agent { client: "layout agent".into() };
    // The fourth shape is not selected and would otherwise set the line.
    let changes = session.align_shapes(view, &[ids[2], ids[0], ids[1]], AlignEdge::Left, base, origin.clone())?;
    let expected = ChangeSet { revision: Revision(base.0 + 2), cells: vec![cell], views: vec![view], created: vec![] };
    assert_eq!(changes, expected);
    assert_only_geometry_changed(&before, &session, view, &[(ids[1], Geometry::Rect(rect(0, 5, 20, 9))), (ids[2], wire(5, 10))])?;
    assert_eq!(events.try_recv()?, Event::Changed(changes));
    assert_eq!(events.try_recv()?, Event::ResultsStale { cells: vec![cell] });
    assert_eq!(events.try_recv(), Err(TryRecvError::Empty));
    let [entry] = &session.audit_log()?[..] else { return Err("expected one audit entry".into()) };
    assert_eq!((entry.label.as_str(), &entry.origin), ("Align 2 shape(s) on Left", &origin));
    check_history_and_storage(&mut session, &before)
}

#[test]
fn snapping_puts_every_selected_shape_on_the_grid_in_one_undoable_step() -> TestResult {
    let scratch = Scratch::new()?;
    let label = |x| Geometry::Label { at: Point { x, y: 0 }, text: "out".into() };
    let shapes =
        vec![Geometry::Rect(rect(0, 0, 52, 40)), wire(3, 10), label(7), Geometry::Rect(rect(5, 5, 10, 10)), Geometry::Rect(rect(1, 0, 9, 9))];
    let (mut session, view, ids) = project(&scratch, shapes, false)?;
    let (before, base) = (content(&session), session.database()?.revision()?);
    assert_eq!(session.off_grid_shapes(view)?, [ids[0], ids[1], ids[4]], "labels are not manufactured");
    // The label only moves because it is selected, and the shape already on the grid needs no edit.
    let changes = session.snap_shapes(view, &[ids[3], ids[2], ids[1], ids[0]], base, Origin::Person)?;
    assert_eq!((changes.revision, changes.created.len()), (Revision(base.0 + 3), 0));
    let moved = [(ids[0], Geometry::Rect(rect(0, 0, 50, 40))), (ids[1], wire(5, 10)), (ids[2], label(5))];
    assert_only_geometry_changed(&before, &session, view, &moved)?;
    assert_eq!(session.off_grid_shapes(view)?, [ids[4]], "the check follows unsaved edits");
    assert_eq!(session.audit_log()?[0].label, "Snap 3 shape(s) to the 5 nm grid");
    check_history_and_storage(&mut session, &before)
}

#[test]
fn a_shape_that_cannot_snap_keeps_the_whole_selection_in_place_and_is_named() -> TestResult {
    let scratch = Scratch::new()?;
    let shapes = vec![
        Geometry::Rect(rect(0, 0, 52, 40)),
        Geometry::Rect(rect(0, 0, 2, 40)),
        wire(3, 15),
        Geometry::Rect(rect(i64::MIN, 0, 5, 40)),
        Geometry::Rect(rect(0, 0, i64::MAX - 4, 40)),
    ];
    let (mut session, view, ids) = project(&scratch, shapes, false)?;
    let (before, base) = (session.database()?.clone(), session.database()?.revision()?);
    let events = session.subscribe()?;
    let mut snap = |selection: &[ShapeId]| session.snap_shapes(view, selection, base, Origin::Person);
    for (index, reason) in [(1, "no positive width"), (2, "width 15"), (3, "overflow")] {
        for selection in [&[ids[0], ids[index]], &[ids[index], ids[0]]] {
            let refusal = snap(selection).err().ok_or("the snap should be refused")?.to_string();
            let shape = format!("{:?}: ", ids[index]);
            assert!(refusal.starts_with("engine::Session::snap_shapes ") && refusal.contains(&shape) && refusal.contains(reason), "{refusal}");
        }
    }
    let first_bad = snap(&[ids[3], ids[2], ids[1]]).err().ok_or("the snap should be refused")?.to_string();
    assert!(first_bad.contains(&format!("{:?}", ids[1])), "the lowest ID is named whatever the order: {first_bad}");
    let invalid = |result: Result<ChangeSet>, reason: &str| matches!(result, Err(Refusal::Invalid { reason: found, .. }) if found.contains(reason));
    assert!(invalid(snap(&[ids[0], ids[0]]), "more than once"));
    assert!(invalid(snap(&[ids[0], ShapeId(999)]), "ShapeId(999) is not a shape"));
    let schematic = before.find_view(before.view(view)?.cell, ViewKind::Schematic)?.ok_or("missing schematic")?;
    assert!(invalid(session.snap_shapes(schematic, &[], base, Origin::Person), "expected a layout"));
    assert_eq!(session.database()?, &before);
    assert_eq!(session.audit_log()?, []);
    assert_eq!(events.try_recv(), Err(TryRecvError::Empty));

    // The nearest grid point at this end of the coordinate range still fits.
    session.snap_shapes(view, &[ids[4]], base, Origin::Person)?;
    assert_eq!(session.database()?.view(view)?.shapes.get(&ids[4]).unwrap().geometry, Geometry::Rect(rect(0, 0, i64::MAX - 2, 40)));
    Ok(())
}

#[test]
fn a_wire_that_leaves_the_coordinate_range_is_named_by_every_refusal() -> TestResult {
    let scratch = Scratch::new()?;
    // The centreline is on the 5 nm grid, and one side of the wire lies beyond the last coordinate.
    let edge =
        Geometry::Path(WirePath { points: vec![Point { x: i64::MAX - 2, y: 0 }, Point { x: i64::MAX - 2, y: 50 }], width: 10, end: PathEnd::Flush });
    let (mut session, view, ids) = project(&scratch, vec![Geometry::Rect(rect(0, 0, 52, 40)), edge], false)?;
    let (before, base) = (session.database()?.clone(), session.database()?.revision()?);
    let refusals = [
        session.off_grid_shapes(view).err(),
        session.snap_shapes(view, &ids, base, Origin::Person).err(),
        session.align_shapes(view, &ids, AlignEdge::Left, base, Origin::Person).err(),
    ];
    for refusal in refusals {
        let refusal = refusal.ok_or("the wire has no outline")?.to_string();
        assert!(refusal.contains(&format!("{:?}: ", ids[1])) && refusal.contains("overflow"), "{refusal}");
    }
    assert_eq!(session.database()?, &before);
    Ok(())
}

#[test]
fn an_uneven_centre_keeps_the_whole_selection_in_place() -> TestResult {
    let scratch = Scratch::new()?;
    let shapes = vec![Geometry::Rect(rect(0, 0, 4, 4)), Geometry::Rect(rect(0, 0, 20, 4)), Geometry::Rect(rect(0, 0, 3, 4))];
    let (mut session, view, ids) = project(&scratch, shapes, false)?;
    let (before, base) = (session.database()?.clone(), session.database()?.revision()?);
    let refused = session.align_shapes(view, &ids, AlignEdge::CentreX, base, Origin::Person);
    assert!(matches!(&refused, Err(Refusal::Unsupported { reason, .. }) if reason.contains(&format!("{:?}", ids[2]))), "{refused:?}");
    assert!(matches!(session.align_shapes(view, &[], AlignEdge::Top, base, Origin::Person), Err(Refusal::Invalid { .. })));
    assert_eq!(session.database()?, &before);
    assert!(session.audit_log()?.is_empty());
    Ok(())
}

#[test]
fn a_stale_base_is_refused_before_anything_else() -> TestResult {
    let scratch = Scratch::new()?;
    let (mut session, view, ids) = project(&scratch, vec![Geometry::Rect(rect(0, 0, 52, 40))], false)?;
    let base = session.database()?.revision()?;
    session.execute(transaction(base, vec![create_library("later")]))?;
    let before = session.database()?.clone();
    // Neither the empty and unknown selections nor the missing technology is reported instead.
    let mut unbound = Session::open(&session.dir)?;
    unbound.execute(transaction(base, vec![create_library("later")]))?;
    for session in [&mut session, &mut unbound] {
        for selection in [&ids[..], &[], &[ShapeId(999)]] {
            assert!(matches!(session.align_shapes(view, selection, AlignEdge::Left, base, Origin::Person), Err(Refusal::Conflict { .. })));
            assert!(matches!(session.snap_shapes(view, selection, base, Origin::Person), Err(Refusal::Conflict { .. })));
        }
        assert_eq!(session.database()?, &before);
        assert_eq!(session.audit_log()?.len(), 1);
    }
    Ok(())
}

#[test]
fn the_grid_comes_from_the_verified_technology() -> TestResult {
    let scratch = Scratch::new()?;
    let (session, view, ids) = project(&scratch, vec![Geometry::Rect(rect(0, 0, 52, 40)), Geometry::Rect(rect(9, 9, 60, 40))], false)?;
    let base = session.database()?.revision()?;
    let mut unbound = Session::open(&session.dir)?;
    assert!(matches!(unbound.off_grid_shapes(view), Err(Refusal::Unsupported { what: "engine::Session::technology", .. })));
    assert!(matches!(unbound.snap_shapes(view, &ids, base, Origin::Person), Err(Refusal::Unsupported { what: "engine::Session::technology", .. })));
    assert_eq!(unbound.align_shapes(view, &ids, AlignEdge::Left, base, Origin::Person)?.revision, Revision(base.0 + 1), "alignment needs no grid");
    Ok(())
}

#[test]
fn moving_nothing_leaves_history_events_and_redo_alone() -> TestResult {
    let scratch = Scratch::new()?;
    let (mut session, view, ids) = project(&scratch, vec![Geometry::Rect(rect(0, 0, 50, 40)), Geometry::Rect(rect(0, 50, 52, 90))], false)?;
    let base = session.database()?.revision()?;
    session.snap_shapes(view, &ids, base, Origin::Person)?;
    let undone = session.undo()?.ok_or("missing undo")?.revision;
    let (before, audit, events) = (session.database()?.clone(), session.audit_log()?, session.subscribe()?);
    let nothing = ChangeSet { revision: undone, ..ChangeSet::default() };
    assert_eq!(session.align_shapes(view, &ids, AlignEdge::Left, undone, Origin::Person)?, nothing);
    assert_eq!(session.snap_shapes(view, &ids[..1], undone, Origin::Person)?, nothing);
    assert_eq!(session.snap_shapes(view, &[], undone, Origin::Person)?, nothing);
    let same = Command::SetShapeGeometry { view, shape: ids[0], geometry: Geometry::Rect(rect(0, 0, 50, 40)) };
    assert_eq!(session.execute(transaction(undone, vec![same]))?, nothing);
    assert_eq!(session.database()?, &before);
    assert_eq!(session.audit_log()?, audit);
    assert_eq!(events.try_recv(), Err(TryRecvError::Empty));
    assert!(session.redo()?.is_some(), "an edit that moves nothing must preserve redo");
    Ok(())
}

#[test]
fn a_read_only_library_keeps_its_shapes_in_place() -> TestResult {
    let scratch = Scratch::new()?;
    let (mut session, view, ids) = project(&scratch, vec![Geometry::Rect(rect(0, 0, 52, 40)), Geometry::Rect(rect(9, 9, 60, 40))], true)?;
    let (before, base) = (session.database()?.clone(), session.database()?.revision()?);
    assert_eq!(session.off_grid_shapes(view)?, ids);
    let refused = [session.align_shapes(view, &ids, AlignEdge::Left, base, Origin::Person), session.snap_shapes(view, &ids, base, Origin::Person)];
    for result in refused {
        assert!(matches!(&result, Err(Refusal::Invalid { reason, .. }) if reason.contains("read-only")), "{result:?}");
    }
    assert_eq!(session.database()?, &before);
    assert!(session.audit_log()?.is_empty());
    Ok(())
}
