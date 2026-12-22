//! Designs for the tests, built through the database.

use siliconcraft_database::{
    CellId, Database, DatabaseParts, InstanceId, LibraryId, Port, PortDirection, PortId, Refusal, Result, ShapeId, ViewId, ViewKind,
};
use siliconcraft_geometry::{Point, Rotation, Transform};

use crate::{Device, DeviceLine, DeviceParameter, Element, Item, Symbol, Wire, generate_symbol};

pub(crate) use PortDirection::{Ground, InOut, Input, Output, Supply};

pub(crate) fn p(x: i64, y: i64) -> Point {
    Point { x, y }
}

pub(crate) fn wire(from: (i64, i64), to: (i64, i64)) -> Wire {
    Wire { from: p(from.0, from.1), to: p(to.0, to.1) }
}

pub(crate) fn at(x: i64, y: i64) -> Transform {
    Transform { offset: p(x, y), ..Transform::default() }
}

/// Every orientation, with the same offset.
pub(crate) fn orientations(offset: Point) -> Vec<Transform> {
    let turns = [Rotation::R0, Rotation::R90, Rotation::R180, Rotation::R270];
    [false, true].into_iter().flat_map(|mirror_x| turns.map(|rotation| Transform { mirror_x, rotation, offset })).collect()
}

/// The reason of a refusal, after checking that `what` gave it.
pub(crate) fn refusal<T: std::fmt::Debug>(result: Result<T>, from: &str) -> String {
    match result {
        Err(Refusal::Invalid { what, reason } | Refusal::Unsupported { what, reason }) => {
            assert_eq!(what, from, "{reason}");
            reason
        }
        other => panic!("expected {from} to refuse, got {other:?}"),
    }
}

/// A database with one library, and shorthand for filling it.
#[derive(Clone)]
pub(crate) struct Bench {
    pub(crate) db: Database,
    pub(crate) library: LibraryId,
}

impl Bench {
    pub(crate) fn new() -> Result<Self> {
        let mut db = Database::new()?;
        let library = db.create_library("lib")?;
        Ok(Self { db, library })
    }

    /// A new cell with an empty schematic.
    pub(crate) fn schematic(&mut self, name: &str) -> Result<(CellId, ViewId)> {
        let cell = self.db.create_cell(self.library, name)?;
        Ok((cell, self.db.add_view(cell, ViewKind::Schematic)?))
    }

    /// A new cell with only a symbol: a device.
    pub(crate) fn device(&mut self, name: &str, pins: &[(&str, (i64, i64), PortDirection)]) -> Result<CellId> {
        let cell = self.db.create_cell(self.library, name)?;
        self.symbol(cell, pins)?;
        Ok(cell)
    }

    pub(crate) fn symbol(&mut self, cell: CellId, pins: &[(&str, (i64, i64), PortDirection)]) -> Result<ViewId> {
        let view = self.db.add_view(cell, ViewKind::Symbol)?;
        for &(name, (x, y), direction) in pins {
            self.add(view, Item::Pin { at: p(x, y), name: name.into() })?;
            self.port(view, name, direction)?;
        }
        Ok(view)
    }

    /// Store a symbol as an editor would.
    pub(crate) fn store(&mut self, symbol: &Symbol) -> Result<ViewId> {
        let view = self.db.add_view(symbol.cell, ViewKind::Symbol)?;
        for (layer, geometry) in symbol.shapes()? {
            self.db.insert_shape(view, layer, geometry)?;
        }
        for pin in &symbol.pins {
            self.port(view, &pin.name, pin.direction)?;
        }
        Ok(view)
    }

    /// Add a port with its net record. The database has no editing method for ports yet.
    pub(crate) fn port(&mut self, view: ViewId, name: &str, direction: PortDirection) -> Result<PortId> {
        let net = self.db.create_net(view, name)?;
        let mut added = PortId(0);
        self.change(|parts| {
            added = PortId(parts.next_id);
            parts.next_id += 1;
            let view = parts.views.iter_mut().find(|found| found.id == view).unwrap();
            view.ports.insert(added, Port { id: added, name: name.into(), net, direction });
        })?;
        Ok(added)
    }

    /// Change records that no editing method can.
    pub(crate) fn change(&mut self, change: impl FnOnce(&mut DatabaseParts)) -> Result<()> {
        let mut parts = self.db.to_parts();
        change(&mut parts);
        self.db = Database::from_parts(parts)?;
        Ok(())
    }

    pub(crate) fn add(&mut self, view: ViewId, item: Item) -> Result<ShapeId> {
        let (layer, geometry) = item.to_shape()?;
        self.db.insert_shape(view, layer, geometry)
    }

    pub(crate) fn wire(&mut self, view: ViewId, from: (i64, i64), to: (i64, i64)) -> Result<ShapeId> {
        self.add(view, Item::Wire(wire(from, to)))
    }

    pub(crate) fn dot(&mut self, view: ViewId, x: i64, y: i64) -> Result<ShapeId> {
        self.add(view, Item::Junction(p(x, y)))
    }

    pub(crate) fn label(&mut self, view: ViewId, name: &str, x: i64, y: i64) -> Result<ShapeId> {
        self.add(view, Item::Label { at: p(x, y), name: name.into() })
    }

    pub(crate) fn place(&mut self, view: ViewId, cell: CellId, name: &str, x: i64, y: i64) -> Result<InstanceId> {
        self.db.place_instance(view, cell, name, at(x, y))
    }

    pub(crate) fn set(&mut self, view: ViewId, instance: InstanceId, parameters: &[(&str, &str)]) -> Result<()> {
        for (name, value) in parameters {
            self.db.set_parameter(view, instance, name, value)?;
        }
        Ok(())
    }
}

pub(crate) const MOS: [(&str, (i64, i64), PortDirection); 4] =
    [("d", (0, 200), InOut), ("g", (-200, 0), Input), ("s", (0, -200), InOut), ("b", (200, 0), InOut)];

pub(crate) fn words(text: &str) -> Vec<String> {
    text.split_whitespace().map(str::to_owned).collect()
}

/// An `M` line device with the parameters `w` and `l`, and `m` if it is set.
pub(crate) fn mos(cell: &str) -> Device {
    let parameter = |name: &str, required| DeviceParameter { name: name.into(), required };
    Device {
        cell: cell.into(),
        line: DeviceLine::Element { element: Element::M, model: Some(cell.into()), value: None },
        terminals: words("d g s b"),
        parameters: vec![parameter("w", true), parameter("l", true), parameter("m", false)],
    }
}

/// A CMOS inverter `inv` with its symbol, and the ids that the tests name.
pub(crate) struct Inverter {
    pub(crate) cell: CellId,
    pub(crate) view: ViewId,
    pub(crate) nmos: InstanceId,
    pub(crate) pmos: InstanceId,
}

impl Bench {
    pub(crate) fn inverter(&mut self) -> Result<Inverter> {
        let (nch, pch) = (self.device("nch", &MOS)?, self.device("pch", &MOS)?);
        let (cell, view) = self.schematic("inv")?;
        for (name, direction) in [("A", Input), ("Y", Output), ("VDD", Supply), ("VSS", Ground)] {
            self.port(view, name, direction)?;
        }
        let nmos = self.place(view, nch, "MN", 0, 0)?;
        self.set(view, nmos, &[("w", "1u"), ("l", "130n")])?;
        let pmos = self.db.place_instance(view, pch, "MP", Transform { mirror_x: true, ..at(0, 600) })?;
        // Set in another order than the device table writes.
        self.set(view, pmos, &[("l", "130n"), ("w", "2u")])?;
        for (from, to) in [
            ((0, 200), (0, 400)),
            ((0, 300), (400, 300)),
            ((-200, 0), (-200, 600)),
            ((-400, 300), (-200, 300)),
            ((0, 800), (200, 800)),
            ((200, 800), (200, 600)),
            ((0, -200), (200, -200)),
            ((200, -200), (200, 0)),
        ] {
            self.wire(view, from, to)?;
        }
        for (name, x, y) in [("Y", 400, 300), ("A", -400, 300), ("VDD", 0, 800), ("VSS", 0, -200)] {
            self.label(view, name, x, y)?;
        }
        let symbol = generate_symbol(&self.db, cell)?;
        self.store(&symbol)?;
        Ok(Inverter { cell, view, nmos, pmos })
    }

    /// Two inverters in a row, in the cell `buf`. Returns its schematic and the two instances.
    pub(crate) fn buffer(&mut self, inverter: CellId) -> Result<(CellId, ViewId, [InstanceId; 2])> {
        let (cell, view) = self.schematic("buf")?;
        for (name, direction) in [("IN", Input), ("OUT", Output), ("VDD", Supply), ("VSS", Ground)] {
            self.port(view, name, direction)?;
        }
        let instances = [self.place(view, inverter, "X1", 0, 0)?, self.place(view, inverter, "X2", 1000, 0)?];
        for (from, to) in [((600, 200), (800, 200)), ((200, 600), (1200, 600)), ((200, -200), (1200, -200))] {
            self.wire(view, from, to)?;
        }
        for (name, x, y) in [("IN", -200, 200), ("OUT", 1600, 200), ("VDD", 200, 600), ("VSS", 200, -200)] {
            self.label(view, name, x, y)?;
        }
        Ok((cell, view, instances))
    }
}
