//! The bytes that two designs do not share, against a list of every allocation of both by its address.

use std::collections::BTreeMap;

use siliconcraft_geometry::{PathEnd, Point, Rect, Transform};
use siliconcraft_pdk::LayerId;

use super::*;
use crate::shared_map::tests::{allocation, rounded};
use crate::{
    AbstractDefinition, AbstractPin, CellId, Database, LaterPort, PinAttributes, PinDefinition, PinUse, PortDirection, Result, Symmetry, ViewKind,
};

type Allocations = BTreeMap<usize, usize>;

fn string(text: &String) -> Option<(usize, usize)> {
    (text.capacity() > 0).then(|| (text.as_ptr() as usize, rounded(text.capacity())))
}

/// Every allocation of a design with what it takes, found by a walk over all of it.
fn allocations(database: &Database) -> Allocations {
    fn record<T, D>(record: &Arc<Record<T, D>>) -> (usize, usize) {
        (Arc::as_ptr(record) as usize, rounded(16 + size_of::<Record<T, D>>()))
    }
    let tables = &database.tables;
    let mut found: Vec<(usize, usize)> = [tables.libraries.allocations(), tables.cells.allocations(), tables.views.allocations()].concat();
    for library in tables.libraries.values() {
        found.extend([Some(record(library)), string(&library.name), allocation(&library.cells)].into_iter().flatten());
        found.extend(library.derived.allocations());
    }
    for cell in tables.cells.values() {
        found.extend([Some(record(cell)), string(&cell.name), allocation(&cell.views)].into_iter().flatten());
        found.extend(cell.derived.allocations());
    }
    for view in tables.views.values() {
        found.push(record(view));
        found.extend([view.shapes.allocations(), view.instances.allocations(), view.nets.allocations(), view.ports.allocations()].concat());
        found.extend(view.derived.allocations());
        found.extend(view.shapes.values().filter_map(|shape| match &shape.geometry {
            Geometry::Rect(_) => None,
            Geometry::Polygon(polygon) => allocation(&polygon.points),
            Geometry::Path(path) => allocation(&path.points),
            Geometry::Label { text, .. } => string(text),
        }));
        for instance in view.instances.values() {
            found.extend(string(&instance.name).into_iter().chain(allocation(&instance.parameters)));
            found.extend(instance.parameters.iter().flat_map(|(name, value)| [string(name), string(value)]).flatten());
        }
        found.extend(view.nets.values().filter_map(|net| string(&net.name)));
        found.extend(view.ports.values().filter_map(|port| string(&port.name)));
        if let Some(info) = &view.abstract_info {
            found.extend(info.foreign.iter().chain(&info.sites).filter_map(string));
            found.extend([allocation(&info.sites), allocation(&info.pins), allocation(&info.later_ports)].into_iter().flatten());
        }
    }
    let count = found.len();
    let found: Allocations = found.into_iter().collect();
    assert_eq!(found.len(), count, "two allocations at one address");
    found
}

/// Check what each of two designs takes beside the other.
pub(crate) fn assert_bytes_beside(a: &Database, b: &Database) {
    let (of_a, of_b) = (allocations(a), allocations(b));
    let beside = |of: &Allocations, other: &Allocations| -> usize {
        of.iter().filter(|(address, _)| !other.contains_key(address)).map(|(_, bytes)| bytes).sum()
    };
    assert_eq!(a.bytes_beside(b), beside(&of_a, &of_b));
    assert_eq!(b.bytes_beside(a), beside(&of_b, &of_a));
}

/// Each kind of content counts with what it holds, and an edit of it counts too.
#[test]
fn every_kind_of_content_is_counted() -> Result<()> {
    let long = "x".repeat(1000);
    let text = block(1000);
    let mut db = Database::new()?;
    let nothing = Database::new()?;
    assert_eq!(db.bytes_beside(&nothing), 0);
    let library = db.create_library(&long)?;
    let mut last = db.bytes_beside(&nothing);
    assert!((text..text + 1000).contains(&last), "{last}");
    // What each edit adds: the text or points, and less than 1500 bytes of small nodes and records.
    let mut grew = |db: &Database, least: usize| {
        let bytes = db.bytes_beside(&nothing);
        let grown = bytes - last;
        last = bytes;
        assert!((least..least + 1500).contains(&grown), "{grown} for {least}");
        assert_bytes_beside(db, &nothing);
    };
    let master = db.create_cell(library, &long)?;
    grew(&db, text);
    let cell = db.create_cell(library, "a")?;
    let view = db.add_view(cell, ViewKind::Layout)?;
    grew(&db, 0);
    let points = vec![Point { x: 0, y: 0 }; 1000];
    let contents = [
        (Geometry::Polygon(Polygon { points: points.clone() }), block(16_000)),
        (Geometry::Path(Path { points, width: 2, end: PathEnd::Flush }), block(16_000)),
        (Geometry::Label { at: Point { x: 0, y: 0 }, text: long.clone() }, text),
        (Geometry::Rect(Rect { min: Point { x: 0, y: 0 }, max: Point { x: 1, y: 1 } }), 0),
    ];
    for (geometry, bytes) in contents {
        db.insert_shape(view, LayerId(1), geometry)?;
        grew(&db, bytes);
    }
    let instance = db.place_instance(view, master, &long, Transform::default())?;
    grew(&db, text);
    db.set_parameter(view, instance, &long, &long)?;
    grew(&db, 2 * text);
    let net = db.create_net(view, &long)?;
    grew(&db, text);
    db.create_port(view, &long, net, PortDirection::Input)?;
    grew(&db, text);

    // A leaf of the map is copied with everything its shapes hold.
    let before = db.clone();
    let square = db.view(view)?.shapes.keys().last().copied().ok_or_else(|| crate::Refusal::invalid("test", "no shape"))?;
    db.set_shape_layer(view, square, LayerId(2))?;
    let step = before.bytes_beside(&db);
    assert!((2 * block(16_000) + text..2 * block(16_000) + text + 2000).contains(&step), "{step}");
    assert_bytes_beside(&before, &db);
    Ok(())
}

/// What an abstract says about its cell is counted, beside its shapes, nets and ports.
#[test]
fn what_an_abstract_says_is_counted() -> Result<()> {
    let long = "x".repeat(1000);
    let square = Rect { min: Point { x: 0, y: 0 }, max: Point { x: 1, y: 1 } };
    let block_of_one = vec![(LayerId(1), Geometry::Rect(square))];
    let bytes_with = |change: &dyn Fn(&mut AbstractDefinition)| -> Result<usize> {
        let attributes = PinAttributes::usual(PortDirection::Input);
        let mut definition = AbstractDefinition {
            name: "a".into(),
            outline: square,
            foreign: None,
            class: None,
            symmetry: Symmetry::default(),
            sites: Vec::new(),
            pins: vec![PinDefinition { name: "A".into(), attributes, ports: vec![block_of_one.clone()] }],
            obstructions: Vec::new(),
        };
        change(&mut definition);
        let (mut db, nothing) = (Database::new()?, Database::new()?);
        let library = db.create_library("lib")?;
        db.append_abstract(library, &definition)?;
        assert_bytes_beside(&db, &nothing);
        Ok(db.bytes_beside(&nothing))
    };
    let plain = bytes_with(&|_| ())?;
    assert_eq!(bytes_with(&|definition| definition.foreign = Some(long.clone()))?, plain + block(1000));
    let sites = 2 * block(1000) + block(2 * size_of::<String>());
    assert_eq!(bytes_with(&|definition| definition.sites = vec![long.clone(); 2])?, plain + sites);
    assert!(bytes_with(&|definition| definition.pins[0].attributes.usage = PinUse::Clock)? >= plain + size_of::<AbstractPin>());
    let blocks = 100 * (size_of::<Shape>() + size_of::<LaterPort>());
    assert!(bytes_with(&|definition| definition.pins[0].ports = vec![block_of_one.clone(); 101])? >= plain + blocks);
    Ok(())
}

/// A placement can put many cells on another level of the hierarchy, and none of them is in its view.
#[test]
fn cells_that_only_change_their_level_are_counted() -> Result<()> {
    const BELOW: usize = 300;
    let mut db = Database::new()?;
    let library = db.create_library("lib")?;
    let create = |db: &mut Database, name: String| -> Result<(CellId, crate::ViewId)> {
        let cell = db.create_cell(library, &name)?;
        Ok((cell, db.add_view(cell, ViewKind::Layout)?))
    };
    // A chain of cells below `top`, and 300 cells that all place `popular`, so that a search from it gives up.
    let chain = (0..BELOW).map(|index| create(&mut db, format!("c{index}"))).collect::<Result<Vec<_>>>()?;
    for pair in chain.windows(2) {
        db.place_instance(pair[0].1, pair[1].0, "next", Transform::default())?;
    }
    let popular = create(&mut db, "popular".into())?;
    for index in 0..300 {
        let (_, view) = create(&mut db, format!("p{index}"))?;
        db.place_instance(view, popular.0, "popular", Transform::default())?;
    }
    let before = db.clone();
    db.place_instance(popular.1, chain[0].0, "chain", Transform::default())?;
    let raised = db.tables.cells.iter().filter(|(id, cell)| before.tables.cells.get(id).is_some_and(|old| !Arc::ptr_eq(old, cell))).count();
    assert_eq!(raised, BELOW + 1);
    let step = before.bytes_beside(&db);
    assert!(step >= (BELOW + 1) * shared_block::<CellRecord>(), "{step}");
    assert_bytes_beside(&before, &db);
    Ok(())
}
