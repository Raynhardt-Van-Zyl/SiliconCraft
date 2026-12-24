//! Extracting nets through a session, on a project whose PDK has one conducting layer.

use siliconcraft_database::InstanceId;

use super::*;

type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

const METAL1: LayerId = LayerId(11);

fn label(x: i64, text: &str) -> Geometry {
    Geometry::Label { at: Point { x, y: 0 }, text: text.into() }
}

/// A saved project whose layout `TOP` places three 10 nm squares, 20 nm apart, through `MIDDLE`.
fn project(scratch: &Scratch) -> Result<(Session, ViewId, [InstanceId; 2], ShapeId)> {
    let package = scratch.0.join("package");
    write_installed_pdk(&package).map_err(|error| Refusal::io("test", error.to_string()))?;
    let dir = scratch.0.join("project");
    Session::create(&dir, "Layout", Some(&package))?;
    let mut database = Database::new()?;
    let library = database.create_library("analog")?;
    let mut layout = |name: &str| -> Result<_> {
        let cell = database.create_cell(library, name)?;
        Ok((cell, database.add_view(cell, ViewKind::Layout)?))
    };
    let ((leaf, leaf_view), (middle, middle_view), (_, view)) = (layout("LEAF")?, layout("MIDDLE")?, layout("TOP")?);
    let square = database.insert_shape(leaf_view, METAL1, Geometry::Rect(rect(0, 0, 10, 10)))?;
    let array = ArraySpec { columns: 3, rows: 1, column_pitch: Point { x: 20, y: 0 }, row_pitch: Point::default() };
    let row = database.place_array_instance(middle_view, leaf, "row", Transform::default(), array)?;
    let middle = database.place_instance(view, middle, "middle", Transform::default())?;
    storage::save(&dir, &database)?;
    Ok((Session::open_with_pdk(&dir, &package)?, view, [middle, row], square))
}

#[test]
fn nets_follow_unsaved_edits_and_name_their_revision_and_pdk() -> TestResult {
    let scratch = Scratch::new()?;
    let (mut session, view, _, _) = project(&scratch)?;
    let first = session.database()?.revision()?;
    let apart = session.extract_nets(view)?;
    assert_eq!((apart.nets().len(), apart.status()), (3, NetStatus::NotChecked));
    assert_eq!((apart.view(), apart.provenance().revision), (view, first));
    assert_eq!(apart.provenance().pdk, session.technology()?.lock);

    let shapes = [Geometry::Rect(rect(5, 0, 25, 5)), label(0, "a"), label(40, "a")];
    let commands = shapes.map(|geometry| Command::AddShape { view, layer: METAL1, geometry });
    let edit = session.execute(transaction(first, commands.into()))?;
    let bridged = session.extract_nets(view)?;
    assert_eq!((bridged.nets().len(), bridged.status()), (2, NetStatus::Found));
    assert_eq!(bridged.opens()?, [Open { name: "a".into(), nets: vec![0, 1] }]);
    assert_eq!(bridged.provenance().revision, edit.revision);
    assert_eq!(apart.nets().len(), 3, "the earlier result is a snapshot");

    session.save()?;
    let unverified = Session::open(&session.dir)?;
    assert!(matches!(unverified.extract_nets(view), Err(Refusal::Unsupported { reason, .. }) if reason.contains("installed PDK")));
    let unbound = Session::create(&scratch.0.join("unbound"), "Unbound", None)?;
    assert!(matches!(unbound.extract_nets(view), Err(Refusal::Unsupported { reason, .. }) if reason.contains("made without a PDK package")));
    Ok(())
}

#[test]
fn a_placed_shape_is_named_by_the_instances_on_its_path() -> TestResult {
    let scratch = Scratch::new()?;
    let (mut session, view, [middle, row], square) = project(&scratch)?;
    let extracted = session.extract_nets(view)?;
    let last = &extracted.nets()[2].shapes[0];
    let step = |instance, column, row| PathStep { instance, column, row };
    assert_eq!((last.shape, &last.path[..]), (square, &[step(middle, 0, 0), step(row, 2, 0)][..]));
    let instances = session.instances_on_path(view, &last.path)?;
    assert_eq!(instances.iter().map(|instance| (instance.id, instance.name.as_str())).collect::<Vec<_>>(), [(middle, "middle"), (row, "row")]);
    assert!(session.instances_on_path(view, &[])?.is_empty());

    for path in [
        vec![step(row, 0, 0)],
        vec![step(middle, 1, 0)],
        vec![step(middle, 0, 1)],
        vec![step(middle, 0, 0), step(row, 3, 0)],
        vec![step(middle, 0, 0), step(row, 0, 1)],
        vec![step(middle, 0, 0), step(row, 0, 0), step(row, 0, 0)],
    ] {
        let refusal = session.instances_on_path(view, &path);
        assert!(matches!(&refusal, Err(Refusal::Invalid { reason, .. }) if reason.contains("not placed on this path")), "{path:?}: {refusal:?}");
    }
    let base = session.database()?.revision()?;
    session.execute(transaction(base, vec![Command::RemoveInstance { view, instance: middle }]))?;
    assert!(session.instances_on_path(view, &last.path).is_err(), "the path belongs to the earlier revision");
    Ok(())
}
