//! Abstracts of new and existing cells in one command.

use siliconcraft_database::{PinAttributes, PinDefinition, Symmetry};

use super::*;

/// An abstract of 100 by 100 nanometres with one input and one blocked area.
pub(super) fn definition(name: &str) -> AbstractDefinition {
    let pin = PinDefinition { name: "A".into(), attributes: PinAttributes::usual(PortDirection::Input), ports: vec![vec![(METAL1, rect(5, 5))]] };
    AbstractDefinition {
        name: name.into(),
        outline: Rect { min: Point { x: 0, y: 0 }, max: Point { x: 100, y: 100 } },
        foreign: Some(name.into()),
        class: None,
        symmetry: Symmetry::default(),
        sites: vec![],
        pins: vec![pin],
        obstructions: vec![(METAL1, rect(9, 9))],
    }
}

#[test]
fn abstracts_extend_cells_and_create_the_others() -> Result<()> {
    let (mut history, mut database) = (History::new()?, Database::new()?);
    let (top, layout) = setup(&mut history, &mut database)?;
    let library = database.cell(top)?.library;
    let before = database.clone();
    let mut two_pins = definition("new");
    two_pins.pins.push(PinDefinition { name: "B".into(), ..two_pins.pins[0].clone() });
    let command = Command::AppendAbstracts { library, abstracts: vec![two_pins, definition("top")] };
    assert_eq!((command.name()?, command.permission()?), ("abstract.append", Permission::Edit));
    let append = transaction(&database, "abstracts", vec![command])?;
    let preview = history.preview(&database, &append)?;
    assert_eq!(database, before);

    let changes = history.commit(&mut database, append)?;
    assert_eq!(changes, preview.changes);
    let new = database.find_cell(library, "new")?;
    let [of_new, of_top] = [new, top].map(|cell| database.find_view(cell, ViewKind::Abstract));
    let (of_new, of_top) = (of_new?.ok_or(Refusal::overflow("test"))?, of_top?.ok_or(Refusal::overflow("test"))?);
    assert_eq!((&changes.cells[..], &changes.views[..]), (&[top, new][..], &[of_new, of_top][..]));
    // In the order in which they get their ids.
    let pin = |first: u64| [Created::Net(NetId(first)), Created::Port(PortId(first + 1)), Created::Shape(ShapeId(first + 2))];
    let mut expected = vec![Created::Cell(new), Created::View(of_new)];
    expected.extend(pin(of_new.0 + 1).into_iter().chain(pin(of_new.0 + 4)));
    expected.extend([Created::Shape(ShapeId(of_new.0 + 7)), Created::View(of_top)]);
    expected.extend(pin(of_top.0 + 1));
    expected.push(Created::Shape(ShapeId(of_top.0 + 4)));
    assert_eq!(changes.created, expected);
    assert_eq!(database.view(layout)?, before.view(layout)?);

    // One step takes all of them back.
    history.undo(&mut database, Origin::Person)?;
    assert!(database.find_cell(library, "new").is_err());
    assert_eq!(database.find_view(top, ViewKind::Abstract)?, None);
    history.redo(&mut database, Origin::Person)?;
    assert_eq!(database.abstract_definition(of_top)?, definition("top"));
    Ok(())
}

#[test]
fn one_refused_abstract_refuses_the_batch() -> Result<()> {
    let (mut history, mut database) = (History::new()?, Database::new()?);
    let (top, _) = setup(&mut history, &mut database)?;
    let library = database.cell(top)?.library;
    let mut unaligned = definition("top");
    unaligned.foreign = Some("other".into());
    let before = database.clone();
    let batches = [
        (vec![], "at least one cell"),
        (vec![definition("new"), unaligned], "cell \"top\": the abstract is in the coordinates of structure \"other\""),
        (vec![definition("new"), definition("new")], "cell \"new\": it already has an abstract view"),
    ];
    for (abstracts, expected) in batches {
        let result = history.commit(&mut database, transaction(&before, "abstracts", vec![Command::AppendAbstracts { library, abstracts }])?);
        assert!(
            matches!(&result, Err(Refusal::Invalid { reason, .. } | Refusal::Unsupported { reason, .. }) if reason.contains(expected)),
            "{expected}: {result:?}"
        );
        assert_eq!(database, before);
    }
    Ok(())
}
