use proptest::prelude::*;
use siliconcraft_geometry::{Path, PathEnd, Polygon, Transform};

use super::*;
use crate::{Cell, DatabaseParts};

const M1: LayerId = LayerId(11);
const M2: LayerId = LayerId(12);

fn rect(x0: i64, y0: i64, x1: i64, y1: i64) -> Rect {
    Rect { min: Point { x: x0, y: y0 }, max: Point { x: x1, y: y1 } }
}

fn on(layer: LayerId, x0: i64, y0: i64, x1: i64, y1: i64) -> (LayerId, Geometry) {
    (layer, Geometry::Rect(rect(x0, y0, x1, y1)))
}

fn pin(name: &str, direction: PinDirection, usage: PinUse, ports: Vec<Vec<(LayerId, Geometry)>>) -> PinDefinition {
    PinDefinition { name: name.into(), attributes: PinAttributes { direction, usage, shape: None }, ports }
}

/// An inverter with two `PORT` blocks on its supply.
fn inverter() -> AbstractDefinition {
    AbstractDefinition {
        name: "INV".into(),
        outline: rect(0, 0, 1000, 2000),
        foreign: Some("INV".into()),
        class: Some(CellClass::Core),
        symmetry: Symmetry { x: true, y: true, r90: false },
        sites: vec!["core".into()],
        pins: vec![
            pin("A", PinDirection::Input, PinUse::Signal, vec![vec![on(M1, 100, 100, 200, 300)]]),
            pin(
                "VDD",
                PinDirection::InOut,
                PinUse::Power,
                vec![vec![on(M1, 0, 1900, 400, 2000)], vec![on(M1, 600, 1900, 1000, 2000), on(M2, 600, 1900, 1000, 2000)]],
            ),
            pin("CK", PinDirection::Input, PinUse::Clock, vec![]),
        ],
        obstructions: vec![on(M1, 0, 0, 1000, 1000)],
    }
}

fn library() -> Result<(Database, LibraryId)> {
    let mut db = Database::new()?;
    let library = db.create_library("cells")?;
    Ok((db, library))
}

fn reason<T: std::fmt::Debug>(result: Result<T>) -> String {
    match result {
        Err(Refusal::Invalid { reason, .. } | Refusal::Unsupported { reason, .. }) => reason,
        other => panic!("expected a refusal with a reason, not {other:?}"),
    }
}

#[test]
fn an_abstract_is_stored_as_shapes_nets_ports_and_a_record() -> Result<()> {
    let (mut db, library) = library()?;
    let before = db.revision()?;
    let id = db.append_abstract(library, &inverter())?;
    assert_eq!(db.revision()?.0, before.0 + 1, "one change, however many shapes there are");

    let view = db.view(id)?;
    assert_eq!((view.kind, view.cell), (ViewKind::Abstract, db.find_cell(library, "INV")?));
    // Identifiers follow the definition: the cell, the view, and for each pin its net, port and shapes.
    let [cell, first] = [library.0 + 1, library.0 + 3];
    assert_eq!((view.cell.0, id.0), (cell, cell + 1));
    let nets: Vec<_> = view.nets.values().map(|net| (net.id.0 - first, net.name.as_str(), net.global)).collect();
    assert_eq!(nets, [(0, "A", false), (3, "VDD", false), (8, "CK", false)]);
    let ports: Vec<_> = view.ports.values().map(|port| (port.id.0 - first, port.name.as_str(), port.net.0 - first, port.direction)).collect();
    assert_eq!(ports, [(1, "A", 0, PortDirection::Input), (4, "VDD", 3, PortDirection::Supply), (9, "CK", 8, PortDirection::Input)]);
    let shapes: Vec<_> = view.shapes.values().map(|shape| (shape.id.0 - first, shape.layer, shape.net.map(|net| net.0 - first))).collect();
    assert_eq!(shapes, [(2, M1, Some(0)), (5, M1, Some(3)), (6, M1, Some(3)), (7, M2, Some(3)), (10, M1, None)]);
    assert_eq!(view.shapes.get(&ShapeId(first + 2)).map(|shape| &shape.geometry), Some(&Geometry::Rect(rect(100, 100, 200, 300))));

    let info = view.abstract_info.as_ref().ok_or(Refusal::overflow("test"))?;
    assert_eq!(info.outline, rect(0, 0, 1000, 2000));
    // A and VDD are what their ports say. Only the clock is not.
    let clock = PinAttributes { direction: PinDirection::Input, usage: PinUse::Clock, shape: None };
    assert_eq!(info.pins, [AbstractPin { port: PortId(first + 9), attributes: clock }]);
    assert_eq!(info.later_ports, [6, 7].map(|shape| LaterPort { shape: ShapeId(first + shape), block: 1 }));

    assert_eq!(db.abstract_definition(id)?, inverter());
    assert_eq!(Database::from_parts(db.to_parts())?, db);
    // The indexes of names know the view.
    assert!(reason(db.create_net(id, "A")).contains("already exists"));
    db.create_net(id, "NEW")?;
    Ok(())
}

#[test]
fn an_abstract_joins_the_cell_that_has_its_name() -> Result<()> {
    let (mut db, library) = library()?;
    let cell = db.create_cell(library, "INV")?;
    let layout = db.add_view(cell, ViewKind::Layout)?;
    db.insert_shape(layout, M1, Geometry::Rect(rect(0, 0, 5, 5)))?;
    let before = db.view(layout)?.clone();
    let view = db.append_abstract(library, &inverter())?;
    assert_eq!(db.cell(cell)?.views, [layout, view]);
    assert_eq!(db.view(layout)?, &before);
    let again = db.clone();
    assert!(reason(db.append_abstract(library, &inverter())).contains("cell \"INV\": it already has an abstract view"));
    assert_eq!(db, again);
    Ok(())
}

#[test]
fn an_abstract_and_a_layout_have_to_share_coordinates() -> Result<()> {
    let moved = rect(-200, -100, 800, 1900);
    let own = Some("INV".to_owned());
    let cases: [(Option<String>, Rect, Option<&str>); 8] = [
        (own.clone(), rect(0, 0, 1000, 2000), None),
        (own, moved, None),
        (None, rect(0, 0, 1000, 2000), None),
        (None, moved, Some("its area starts at (-200, -100) nm")),
        (None, rect(0, 1, 1000, 2000), Some("its area starts at (0, 1) nm")),
        (None, rect(1, 0, 1000, 2000), Some("its area starts at (1, 0) nm")),
        (Some("OTHER".into()), rect(0, 0, 1000, 2000), Some("in the coordinates of structure \"OTHER\"")),
        (Some("inv".into()), moved, Some("in the coordinates of structure \"inv\"")),
    ];
    for (foreign, outline, refused) in cases {
        let definition = AbstractDefinition { foreign, outline, ..inverter() };
        let (mut db, library) = library()?;
        let mut alone = db.clone();
        alone.append_abstract(library, &definition)?;
        // A schematic has coordinates of its own.
        let cell = alone.create_cell(library, "INV2")?;
        alone.add_view(cell, ViewKind::Schematic)?;
        let renamed = definition.foreign.clone().map(|name| if name == "INV" { "INV2".into() } else { name });
        alone.append_abstract(library, &AbstractDefinition { name: "INV2".into(), foreign: renamed, ..definition.clone() })?;

        let cell = db.create_cell(library, "INV")?;
        db.add_view(cell, ViewKind::Layout)?;
        let before = db.clone();
        let result = db.append_abstract(library, &definition);
        match refused {
            None => assert!(result.is_ok(), "{definition:?}"),
            Some(expected) => {
                let reason = reason(result);
                assert!(reason.starts_with("cell \"INV\": ") && reason.contains(expected), "{reason}");
                assert_eq!(db, before);
            }
        }
    }
    Ok(())
}

#[test]
fn a_bad_definition_is_refused_and_changes_nothing() -> Result<()> {
    let with = |change: &dyn Fn(&mut AbstractDefinition)| {
        let mut definition = inverter();
        change(&mut definition);
        definition
    };
    let label = || (M1, Geometry::Label { at: Point::default(), text: "A".into() });
    let cases = [
        (with(&|d| d.outline.max.x = 0), "outline has no area"),
        (with(&|d| d.outline = rect(5, 5, 0, 0)), "outline has no area"),
        (with(&|d| d.foreign = Some(" INV".into())), "is not a valid name"),
        (with(&|d| d.sites.push(String::new())), "is not a valid name"),
        (with(&|d| d.pins[0].name = "VDD".into()), "two pins are named \"VDD\""),
        (with(&|d| d.pins[2].name = String::new()), "is not a valid name"),
        (with(&|d| d.pins[1].ports.push(vec![])), "pin \"VDD\" has a PORT group without shapes"),
        (with(&|d| d.pins[1].ports[1].push(label())), "the label \"A\""),
        (with(&|d| d.obstructions.push(label())), "the label \"A\""),
        (with(&|d| d.obstructions.push(on(M1, 3, 4, 3, 9))), "a rectangle without area at (3, 4)"),
        (with(&|d| d.obstructions.push(on(M1, 3, 4, 1, 9))), "an inverted rectangle"),
        (with(&|d| d.pins[0].ports[0].push((M1, Geometry::Polygon(Polygon { points: vec![] })))), "a polygon with 0 points"),
    ];
    let (mut db, library) = library()?;
    let before = db.clone();
    for (definition, expected) in cases {
        let reason = reason(db.append_abstract(library, &definition));
        assert!(reason.starts_with("cell \"INV\": ") && reason.contains(expected), "{expected}: {reason}");
        assert_eq!(db, before);
    }
    assert!(reason(db.append_abstract(LibraryId(99), &inverter())).contains("cell \"INV\": no library"));
    db.set_read_only(library, true)?;
    let before = db.clone();
    assert!(reason(db.append_abstract(library, &inverter())).contains("cell \"INV\": library \"cells\" is read-only"));
    assert_eq!(db, before);
    Ok(())
}

#[test]
fn an_abstract_that_needs_more_identifiers_than_there_are_is_refused() -> Result<()> {
    let (db, library) = library()?;
    // The inverter takes a cell, a view, three nets, three ports and five shapes.
    let with_next_id = |next_id| Database::from_parts(DatabaseParts { next_id, ..db.to_parts() });
    let mut enough = with_next_id(u64::MAX - 13)?;
    enough.append_abstract(library, &inverter())?;
    let mut short = with_next_id(u64::MAX - 12)?;
    let before = short.clone();
    assert!(matches!(short.append_abstract(library, &inverter()), Err(Refusal::Overflow { .. })));
    assert_eq!(short, before);
    let mut parts = db.to_parts();
    parts.revision.0 = u64::MAX;
    let mut last = Database::from_parts(parts)?;
    let before = last.clone();
    assert!(matches!(last.append_abstract(library, &inverter()), Err(Refusal::Overflow { .. })));
    assert_eq!(last, before);
    Ok(())
}

#[test]
fn a_view_that_no_definition_describes_is_not_read_back() -> Result<()> {
    let (mut db, library) = library()?;
    let view = db.append_abstract(library, &inverter())?;
    let refused = |db: &Database, view, expected: &str| {
        let reason = reason(db.abstract_definition(view));
        assert!(reason.starts_with("cell \"") && reason.contains(expected), "{expected}: {reason}");
    };
    let mut changed = db.clone();
    changed.create_net(view, "loose")?;
    refused(&changed, view, "net \"loose\" is global or has no port");
    let mut changed = db.clone();
    let net = *db.view(view)?.nets.keys().next().ok_or(Refusal::overflow("test"))?;
    changed.create_port(view, "A2", net, PortDirection::Input)?;
    refused(&changed, view, "port \"A2\" needs a net of its own");
    let mut changed = db.clone();
    changed.insert_shape(view, M1, Geometry::Label { at: Point::default(), text: "note".into() })?;
    refused(&changed, view, "has the label \"note\"");
    let mut changed = db.clone();
    let other = changed.create_cell(library, "OTHER")?;
    changed.place_instance(view, other, "X1", Transform::default())?;
    refused(&changed, view, "places other cells");
    let mut parts = db.to_parts();
    parts.views.iter_mut().for_each(|view| view.nets.values_mut().for_each(|net| net.global = true));
    refused(&Database::from_parts(parts)?, view, "is global");

    let plain = db.create_cell(library, "PLAIN")?;
    let [layout, made] = [ViewKind::Layout, ViewKind::Abstract].map(|kind| db.add_view(plain, kind));
    refused(&db, layout?, "is a Layout view and not an abstract");
    refused(&db, made?, "has no outline");
    assert!(db.abstract_definition(ViewId(999)).is_err());
    Ok(())
}

/// The edits that make a part of the record meaningless take it out. A project saved after one of them has
/// to open again.
#[test]
fn edits_keep_the_record_valid() -> Result<()> {
    let (mut db, library) = library()?;
    let mut definition = inverter();
    definition.pins[1].attributes.shape = Some(PinShape::Abutment);
    let view = db.append_abstract(library, &definition)?;
    let shapes = |db: &Database| -> Result<Vec<(u64, u32)>> {
        let info = db.view(view)?.abstract_info.clone().ok_or(Refusal::overflow("test"))?;
        Ok(info.later_ports.iter().map(|later| (later.shape.0, later.block)).collect())
    };
    let ids: Vec<ShapeId> = db.view(view)?.shapes.keys().copied().collect();
    let nets: Vec<NetId> = db.view(view)?.nets.keys().copied().collect();
    assert_eq!(shapes(&db)?, [(ids[2].0, 1), (ids[3].0, 1)]);

    let mut edited = db.clone();
    edited.assign_net(view, ids[2], Some(nets[1]))?;
    assert_eq!(edited, db, "the net it has already keeps its block");
    edited.assign_net(view, ids[2], Some(nets[0]))?;
    assert_eq!(shapes(&edited)?, [(ids[3].0, 1)]);
    assert_eq!(Database::from_parts(edited.to_parts())?, edited);
    assert_eq!(edited.abstract_definition(view)?.pins[0].ports, [vec![on(M1, 100, 100, 200, 300), on(M1, 600, 1900, 1000, 2000)]]);
    edited.assign_net(view, ids[3], None)?;
    assert_eq!(shapes(&edited)?, []);
    assert_eq!(Database::from_parts(edited.to_parts())?, edited);

    let mut edited = db.clone();
    // Without its first block, the second one is all there is, and a new definition counts from it.
    edited.remove_shape(view, ids[1])?;
    assert_eq!(edited.abstract_definition(view)?.pins[1].ports.len(), 1);
    edited.remove_shape(view, ids[2])?;
    assert_eq!(shapes(&edited)?, [(ids[3].0, 1)]);
    assert_eq!(Database::from_parts(edited.to_parts())?, edited);

    let ports: Vec<PortId> = db.view(view)?.ports.keys().copied().collect();
    let unusual =
        |db: &Database| -> Result<Vec<PortId>> { Ok(db.view(view)?.abstract_info.iter().flat_map(|info| &info.pins).map(|pin| pin.port).collect()) };
    assert_eq!(unusual(&db)?, [ports[1], ports[2]]);
    db.remove_port(view, ports[1])?;
    assert_eq!(unusual(&db)?, [ports[2]]);
    assert_eq!(Database::from_parts(db.to_parts())?, db);
    db.create_port(view, "VDD", nets[1], PortDirection::Supply)?;
    // A new port is an ordinary one, and the last.
    assert_eq!(db.abstract_definition(view)?.pins.iter().map(|pin| pin.name.as_str()).collect::<Vec<_>>(), ["A", "CK", "VDD"]);
    assert_eq!(db.abstract_definition(view)?.pins[2].attributes, PinAttributes::usual(PortDirection::Supply));
    Ok(())
}

#[test]
fn a_broken_record_from_outside_is_refused() -> Result<()> {
    let (mut db, library) = library()?;
    let id = db.append_abstract(library, &inverter())?;
    let view = db.view(id)?;
    let ids: Vec<ShapeId> = view.shapes.keys().copied().collect();
    let ports: Vec<PortId> = view.ports.keys().copied().collect();
    let entry = |port, direction, usage| AbstractPin { port, attributes: PinAttributes { direction, usage, shape: None } };
    type Change<'a> = &'a dyn Fn(&mut AbstractInfo);
    let cases: [(Change, &str); 15] = [
        (&|info| info.outline = rect(0, 0, 0, 5), "outline has no area"),
        (&|info| info.outline = rect(9, 9, 0, 0), "outline has no area"),
        (&|info| info.foreign = Some(String::new()), "is not a valid name"),
        (&|info| info.sites[0].push(' '), "is not a valid name"),
        (&|info| info.pins[0].port = PortId(999), "PortId(999), which the view does not have"),
        (&|info| info.pins.push(info.pins[0]), "each once"),
        (&|info| info.pins.push(entry(ports[0], PinDirection::Input, PinUse::Analog)), "in the order of their ports"),
        (&|info| info.pins[0] = entry(ports[0], PinDirection::Input, PinUse::Signal), "does not belong to port \"A\""),
        (&|info| info.pins[0] = entry(ports[0], PinDirection::Output, PinUse::Signal), "does not belong to port \"A\""),
        (&|info| info.pins[0] = entry(ports[0], PinDirection::Input, PinUse::Power), "does not belong to port \"A\""),
        (&|info| info.later_ports[0].block = 0, "PORT block 0 needs"),
        (&|info| info.later_ports[1].shape = ShapeId(999), "ShapeId(999) in PORT block 1"),
        (&|info| info.later_ports[1].shape = ids[4], "needs a net"),
        (&|info| info.later_ports.swap(0, 1), "in the order of their shapes"),
        (&|info| info.later_ports.push(info.later_ports[1]), "each once"),
    ];
    for (change, expected) in cases {
        let mut parts = db.to_parts();
        parts.views.iter_mut().filter_map(|view| view.abstract_info.as_mut()).for_each(change);
        let reason = reason(Database::from_parts(parts));
        assert!(reason.contains(&format!("the abstract record of view {id:?}")) && reason.contains(expected), "{expected}: {reason}");
    }
    let mut parts = db.to_parts();
    parts.views[0].kind = ViewKind::Layout;
    assert!(reason(Database::from_parts(parts)).contains("the view is a Layout view"));
    Ok(())
}

#[test]
fn every_direction_and_use_gives_its_port_direction() {
    use PinDirection as Way;
    use PortDirection::{Ground, InOut, Input, Output, Supply};
    let directions = [(Way::Input, Input), (Way::Output, Output), (Way::OutputTristate, Output), (Way::InOut, InOut), (Way::Feedthru, InOut)];
    for (direction, signal) in directions {
        for (usage, expected) in
            [(PinUse::Signal, signal), (PinUse::Analog, signal), (PinUse::Clock, signal), (PinUse::Power, Supply), (PinUse::Ground, Ground)]
        {
            assert_eq!(PinAttributes { direction, usage, shape: None }.port_direction(), expected, "{direction:?} {usage:?}");
        }
    }
    for direction in [Input, Output, InOut, Supply, Ground] {
        assert_eq!(PinAttributes::usual(direction).port_direction(), direction);
    }
}

fn geometry() -> impl Strategy<Value = Geometry> {
    let axis = || prop_oneof![-50i64..50, any::<i64>()];
    let point = move || (axis(), axis()).prop_map(|(x, y)| Point { x, y });
    prop_oneof![
        (point(), point())
            .prop_filter("a rectangle with area", |(a, b)| a.x != b.x && a.y != b.y)
            .prop_map(|(a, b)| Geometry::Rect(Rect::from_corners(a, b))),
        prop::collection::vec(point(), 3..6).prop_map(|points| Geometry::Polygon(Polygon { points })),
        (prop::collection::vec(point(), 1..4), 0i64..9).prop_map(|(points, width)| Geometry::Path(Path { points, width, end: PathEnd::Round })),
    ]
}

fn shapes(count: std::ops::Range<usize>) -> impl Strategy<Value = Vec<(LayerId, Geometry)>> {
    prop::collection::vec(((0u32..3).prop_map(LayerId), geometry()), count)
}

fn attributes() -> impl Strategy<Value = PinAttributes> {
    use PinDirection::{Feedthru, InOut, Input, Output, OutputTristate};
    let direction = prop::sample::select(vec![Input, Output, OutputTristate, InOut, Feedthru]);
    let usage = prop::sample::select(vec![PinUse::Signal, PinUse::Analog, PinUse::Power, PinUse::Ground, PinUse::Clock]);
    let shape = prop::option::of(prop::sample::select(vec![PinShape::Abutment, PinShape::Ring, PinShape::Feedthru]));
    (direction, usage, shape).prop_map(|(direction, usage, shape)| PinAttributes { direction, usage, shape })
}

fn definition() -> impl Strategy<Value = AbstractDefinition> {
    let pins = prop::collection::vec((attributes(), prop::collection::vec(shapes(1..4), 0..4)), 0..5);
    let names = (prop::option::of("[a-z]{1,3}"), prop::collection::vec("[a-z]{1,3}", 0..3));
    let class = prop::option::of(prop::sample::select(vec![CellClass::Core, CellClass::PadInput, CellClass::EndcapPre]));
    (pins, shapes(0..4), names, class, any::<[bool; 3]>(), (any::<[i32; 2]>(), any::<[u32; 2]>())).prop_map(
        |(pins, obstructions, (foreign, sites), class, [x, y, r90], ([left, bottom], [width, height]))| {
            let min = Point { x: left.into(), y: bottom.into() };
            let max = Point { x: min.x + i64::from(width) + 1, y: min.y + i64::from(height) + 1 };
            let pins = pins.into_iter().enumerate();
            let pins = pins.map(|(index, (attributes, ports))| PinDefinition { name: format!("P{}", 9 - index), attributes, ports });
            AbstractDefinition {
                name: "CELL".into(),
                outline: Rect { min, max },
                foreign,
                class,
                symmetry: Symmetry { x, y, r90 },
                sites,
                pins: pins.collect(),
                obstructions,
            }
        },
    )
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// What goes in comes out, and the stored form passes the checks on data from outside.
    #[test]
    fn reading_back_gives_the_definition(definition in definition()) {
        let (mut db, library) = library()?;
        let view = db.append_abstract(library, &definition)?;
        prop_assert_eq!(db.abstract_definition(view)?, definition);
        let parts = db.to_parts();
        prop_assert_eq!(&Database::from_parts(parts.clone())?, &db);
        // The counter is just above the last identifier, so none was skipped.
        let view = &parts.views[0];
        let ids = view.shapes.len() + view.nets.len() + view.ports.len();
        prop_assert_eq!(parts.next_id, view.id.0 + 1 + ids as u64);
    }

    /// Any edits of the shapes, nets and ports leave a record that can be saved and opened again.
    #[test]
    fn edits_leave_a_record_that_opens_again(
        definition in definition(),
        edits in prop::collection::vec((0..4u8, any::<prop::sample::Index>(), any::<prop::sample::Index>()), 1..12),
    ) {
        let (mut db, library) = library()?;
        let id = db.append_abstract(library, &definition)?;
        for (kind, first, second) in edits {
            let view = db.view(id)?;
            let (shapes, nets, ports): (Vec<_>, Vec<_>, Vec<_>) =
                (view.shapes.keys().copied().collect(), view.nets.keys().copied().collect(), view.ports.keys().copied().collect());
            match kind {
                0 if !shapes.is_empty() => drop(db.remove_shape(id, *first.get(&shapes))?),
                1 if !shapes.is_empty() && !nets.is_empty() => drop(db.assign_net(id, *first.get(&shapes), Some(*second.get(&nets)))?),
                2 if !shapes.is_empty() => drop(db.assign_net(id, *first.get(&shapes), None)?),
                3 if !ports.is_empty() => drop(db.remove_port(id, *first.get(&ports))?),
                _ => {}
            }
        }
        prop_assert_eq!(Database::from_parts(db.to_parts())?, db);
    }
}

#[test]
fn cells_of_other_libraries_are_left_alone() -> Result<()> {
    let (mut db, library) = library()?;
    let other = db.create_library("other")?;
    let twin = db.create_cell(other, "INV")?;
    db.append_abstract(library, &inverter())?;
    assert_eq!(db.cell(twin)?, &Cell { id: twin, library: other, name: "INV".into(), views: vec![] });
    Ok(())
}
