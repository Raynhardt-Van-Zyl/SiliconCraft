//! Schematics and layouts drawn from an empty project, for comparing them and probing between them.

use siliconcraft_schematic as schematic;

use super::*;

pub(super) type TestResult<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

pub(super) const ACTIVE: LayerId = LayerId(1);
pub(super) const GATE: LayerId = LayerId(2);
pub(super) const NPLUS: LayerId = LayerId(3);
pub(super) const PPLUS: LayerId = LayerId(4);
pub(super) const NWELL: LayerId = LayerId(5);
pub(super) const LOW_VT: LayerId = LayerId(6);
pub(super) const CONTACT: LayerId = LayerId(10);
pub(super) const METAL1: LayerId = LayerId(11);
pub(super) const VIA1: LayerId = LayerId(12);
pub(super) const METAL2: LayerId = LayerId(13);

pub(super) type Shapes = Vec<(LayerId, Geometry)>;
/// The name of a cell to place, and the name, place and array of the instance.
pub(super) type Placed<'a> = (&'a str, &'a str, Transform, Option<ArraySpec>);

pub(super) const LIBRARY: &str = "work";

pub(super) fn p(x: i64, y: i64) -> Point {
    Point { x, y }
}

pub(super) fn boxed(x0: i64, y0: i64, x1: i64, y1: i64) -> Geometry {
    Geometry::Rect(rect(x0, y0, x1, y1))
}

pub(super) fn label(x: i64, y: i64, text: &str) -> Geometry {
    Geometry::Label { at: p(x, y), text: text.into() }
}

pub(super) fn at(x: i64, y: i64) -> Transform {
    Transform { offset: p(x, y), ..Transform::default() }
}

/// A project with an empty library, and the cells drawn in it.
pub(super) struct Chip {
    pub(super) session: Session,
    library: LibraryId,
    /// The ports of each schematic, in the order in which their nets are given to an instance.
    ports: BTreeMap<String, Vec<String>>,
    _scratch: Option<Scratch>,
}

impl Chip {
    pub(super) fn new() -> TestResult<Self> {
        let scratch = Scratch::new()?;
        let package = scratch.0.join("package");
        write_documented_pdk(&package)?;
        let chip = Self::with_package(&scratch.0.join("chip"), &package)?;
        Ok(Self { _scratch: Some(scratch), ..chip })
    }

    pub(super) fn with_package(dir: &Path, package: &Path) -> TestResult<Self> {
        let mut session = Session::create(dir, "Chip", Some(package))?;
        let made = session.execute(transaction(Revision(0), vec![create_library(LIBRARY)]))?.created;
        let [Created::Library(library)] = made[..] else { return Err("no library".into()) };
        Ok(Self { session, library, ports: BTreeMap::new(), _scratch: None })
    }

    pub(super) fn base(&self) -> Revision {
        self.session.database.revision().unwrap()
    }

    pub(super) fn run(&mut self, commands: Vec<Command>) -> Result<Vec<Created>> {
        Ok(self.session.execute(transaction(self.base(), commands))?.created)
    }

    pub(super) fn cell(&self, name: &str) -> Result<CellId> {
        self.session.database.find_cell(self.library, name)
    }

    /// Draw a schematic as its editor does, one edit at a time. A part has a name, a device or a drawn cell, the
    /// parameters, and the net of each pin. A pin without a net is left open.
    pub(super) fn schematic(&mut self, name: &str, ports: &str, parts: &[(&str, &str, &str, &str)]) -> Result<ViewId> {
        let origin = || Origin::Person;
        self.session.create_schematic(LIBRARY, name, self.base(), origin())?;
        let view = self.session.find_schematic(LIBRARY, name)?;
        let mut open: Vec<&str> = ports.split_whitespace().collect();
        self.ports.insert(name.to_owned(), open.iter().copied().map(str::to_owned).collect());
        for (index, &(part, master, parameters, nets)) in parts.iter().enumerate() {
            let placement = Placement { name: part.to_owned(), transform: at(4000 * index as i64, 0), touch: PinTouch::Refuse };
            let pins: Vec<String> = match self.ports.get(master) {
                Some(pins) => {
                    self.session.add_instance(view, self.cell(master)?, placement, self.base(), origin())?;
                    pins.clone()
                }
                None => {
                    let pairs = parameters.split_whitespace().filter_map(|pair| pair.split_once('='));
                    let values: Vec<_> = pairs.map(|(name, value)| (name.to_owned(), value.to_owned())).collect();
                    self.session.add_device(view, master, &values, placement, self.base(), origin())?;
                    if master == "gate_resistor" { vec!["1".into(), "2".into()] } else { ["d", "g", "s", "b"].map(str::to_owned).into() }
                }
            };
            let instance = self.instance(view, part);
            for (pin, net) in pins.into_iter().zip(nets.split_whitespace()).filter(|(_, net)| *net != "-") {
                let anchor = Anchor::Pin(PinRef { instance, pin });
                match open.iter().position(|port| *port == net) {
                    Some(port) => {
                        self.session.add_port(view, open.remove(port), PortDirection::InOut, &anchor, self.base(), origin())?;
                    }
                    None => {
                        self.session.add_net_label(view, net, &anchor, self.base(), origin())?;
                    }
                }
            }
        }
        for (index, port) in open.into_iter().enumerate() {
            let y = -5000 - 200 * index as i64;
            self.session.draw_wire(view, &Anchor::At(p(0, y)), &Anchor::At(p(400, y)), self.base(), origin())?;
            self.session.add_port(view, port, PortDirection::InOut, &Anchor::At(p(0, y)), self.base(), origin())?;
        }
        self.session.generate_symbol(self.cell(name)?, false, self.base(), origin())?;
        Ok(view)
    }

    pub(super) fn instance(&self, view: ViewId, name: &str) -> InstanceId {
        self.session.database.view(view).unwrap().instances.values().find(|instance| instance.name == name).unwrap().id
    }

    /// Draw a layout, of a cell that has a schematic or of a new one.
    pub(super) fn layout(&mut self, name: &str, shapes: Shapes, placed: &[Placed<'_>]) -> Result<ViewId> {
        if self.cell(name).is_err() {
            self.run(vec![Command::CreateCell { library: self.library, name: name.to_owned() }])?;
        }
        self.run(vec![Command::AddView { cell: self.cell(name)?, kind: ViewKind::Layout }])?;
        let view = self.session.find_layout(LIBRARY, name)?;
        let mut commands: Vec<_> = shapes.into_iter().map(|(layer, geometry)| Command::AddShape { view, layer, geometry }).collect();
        for &(master, name, transform, array) in placed {
            let (master, name) = (self.cell(master)?, name.to_owned());
            commands.push(match array {
                Some(array) => Command::PlaceArray { view, master, name, transform, array },
                None => Command::PlaceInstance { view, master, name, transform },
            });
        }
        self.run(commands)?;
        Ok(view)
    }

    /// Declare a port of a layout. A label puts it on a net.
    pub(super) fn port(&mut self, view: ViewId, name: &str) -> TestResult {
        let made = self.run(vec![Command::CreateNet { view, name: name.to_owned() }])?;
        let [Created::Net(net)] = made[..] else { return Err("no net".into()) };
        self.run(vec![Command::CreatePort { view, name: name.to_owned(), net, direction: PortDirection::InOut }])?;
        Ok(())
    }

    pub(super) fn probe(&self, layout: ViewId, schematic: ViewId) -> Result<CrossProbe> {
        self.session.cross_probe(layout, schematic, &CompareOptions::default())
    }

    /// The path of `A/B/M1`.
    pub(super) fn path(&self, schematic: ViewId, names: &str) -> Vec<InstanceId> {
        self.session.find_schematic_path(schematic, &names.split('/').collect::<Vec<_>>()).unwrap()
    }

    /// A path in names, which is how the tests write one.
    pub(super) fn names(&self, schematic: ViewId, path: &[InstanceId]) -> String {
        let steps: Vec<_> = path.iter().map(|&instance| PathStep { instance, column: 0, row: 0 }).collect();
        self.session.instances_on_path(schematic, &steps).unwrap().iter().map(|instance| instance.name.as_str()).collect::<Vec<_>>().join("/")
    }

    /// The members of a link, with merged ones joined by `+`.
    pub(super) fn members(&self, probe: &CrossProbe, link: &DeviceLink) -> [Vec<String>; 2] {
        let layout = link.layout.iter().map(|merged| merged.iter().map(|device| device.name.clone()).collect::<Vec<_>>().join("+"));
        let schematic = link.schematic.iter().map(|merged| merged.iter().map(|device| self.names(probe.views().1, &device.path)).collect::<Vec<_>>());
        [layout.collect(), schematic.map(|merged| merged.join("+")).collect()]
    }
}

/// A transistor with contacts for wires, whose terminals have different x and y. So wires that go up from them stay
/// apart however it is turned. One in a well has a tap of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Fet {
    pub(super) in_well: bool,
    pub(super) w: i64,
    pub(super) l: i64,
}

impl Fet {
    pub(super) fn device(&self) -> &'static str {
        if self.in_well { "pmos_low_vt" } else { "nmos_core" }
    }

    pub(super) fn parameters(&self) -> String {
        format!("w={}n l={}n", self.w, self.l)
    }

    pub(super) fn name(&self) -> String {
        format!("{}_{}_{}", if self.in_well { "p" } else { "n" }, self.w, self.l)
    }

    pub(super) fn channel(&self) -> Rect {
        rect(100, 0, 100 + self.l, self.w)
    }

    pub(super) fn shapes(&self) -> Shapes {
        let Self { in_well, w, l } = *self;
        let implant = boxed(-30, -30, l + 230, w + 30);
        let mut shapes = vec![(ACTIVE, boxed(0, 0, l + 200, w)), (GATE, boxed(100, -20, 100 + l, w + 200))];
        if in_well {
            shapes.extend([
                (PPLUS, implant.clone()),
                (LOW_VT, implant),
                (NWELL, boxed(-200, -400, l + 700, w + 300)),
                (ACTIVE, boxed(l + 400, -300, l + 500, -200)),
                (NPLUS, boxed(l + 370, -330, l + 530, -170)),
            ]);
        } else {
            shapes.push((NPLUS, implant));
        }
        shapes
    }

    /// Where the drain, the gate, the source and, in a well, the bulk can have a contact.
    pub(super) fn terminals(&self) -> Vec<Point> {
        let Self { in_well, w, l } = *self;
        let bulk = in_well.then(|| p(l + 450, -250));
        [p(l + 150, w - 30), p(100 + l / 2, w + 160), p(50, 30)].into_iter().chain(bulk).collect()
    }
}

/// Nets as tracks of the second metal above everything, with a wire of the first from each terminal.
#[derive(Default)]
pub(super) struct Wiring {
    pub(super) nets: Vec<String>,
    pub(super) shapes: Shapes,
    ends: Vec<i64>,
}

impl Wiring {
    /// The height of the track of a net.
    pub(super) fn track(&mut self, net: &str) -> i64 {
        let known = self.nets.iter().position(|known| known == net);
        let index = known.unwrap_or_else(|| {
            self.nets.push(net.to_owned());
            self.nets.len() - 1
        });
        20_000 + 200 * index as i64
    }

    pub(super) fn connect(&mut self, net: &str, Point { x, y }: Point) {
        let track = self.track(net);
        self.shapes.extend([
            (CONTACT, boxed(x - 10, y - 10, x + 10, y + 10)),
            (METAL1, boxed(x - 20, y - 20, x + 20, track + 20)),
            (VIA1, boxed(x - 10, track - 10, x + 10, track + 10)),
        ]);
        self.ends.push(x);
    }

    /// Tie the substrate to a net.
    pub(super) fn tap(&mut self, net: &str, Point { x, y }: Point) {
        self.shapes.extend([(ACTIVE, boxed(x - 50, y - 50, x + 50, y + 50)), (PPLUS, boxed(x - 80, y - 80, x + 80, y + 80))]);
        self.connect(net, p(x, y));
    }

    /// Everything, with a label on the tracks of these nets.
    pub(super) fn finish<'a>(mut self, labelled: impl IntoIterator<Item = &'a str>) -> Shapes {
        let (left, right) = (self.ends.iter().min().copied().unwrap_or(0) - 50, self.ends.iter().max().copied().unwrap_or(0) + 50);
        for index in 0..self.nets.len() as i64 {
            self.shapes.push((METAL2, boxed(left, 19_970 + 200 * index, right, 20_030 + 200 * index)));
        }
        for net in labelled {
            let track = self.track(net);
            self.shapes.push((METAL2, label(left + 10, track, net)));
        }
        self.shapes
    }
}

/// The transistors side by side in one cell, each with the nets of its drain, gate, source and bulk, and a tap of the
/// substrate on `VSS`. The one at position `i` has its channel at `x = 5000 i + 100`.
pub(super) fn row(fets: &[(Fet, &str)], labelled: &str) -> Shapes {
    let mut wiring = Wiring::default();
    let mut drawn = Shapes::new();
    for (index, (fet, nets)) in fets.iter().enumerate() {
        let to = at(5000 * index as i64, 0);
        for (layer, geometry) in fet.shapes() {
            let Geometry::Rect(area) = geometry else { continue };
            drawn.push((layer, Geometry::Rect(moved(&to, area))));
        }
        for (terminal, net) in fet.terminals().into_iter().zip(nets.split_whitespace()) {
            wiring.connect(net, to.apply(terminal).unwrap());
        }
    }
    wiring.tap("VSS", p(-2000, 0));
    drawn.extend(wiring.finish(labelled.split_whitespace()));
    drawn
}

pub(super) fn moved(to: &Transform, area: Rect) -> Rect {
    Rect::from_corners(to.apply(area.min).unwrap(), to.apply(area.max).unwrap())
}

/// The NMOS of 240 by 100 under a PMOS of 300 by 150 that the documentation of cross-probing uses.
pub(super) fn inverter() -> Shapes {
    let mut shapes = half_inverter();
    shapes.extend([
        (GATE, boxed(100, 580, 250, 920)),
        (ACTIVE, boxed(0, 600, 350, 900)),
        (PPLUS, boxed(-30, 570, 380, 930)),
        (LOW_VT, boxed(-30, 570, 380, 930)),
        (NWELL, boxed(-240, 450, 900, 1100)),
        (ACTIVE, boxed(500, 50, 600, 150)),
        (PPLUS, boxed(470, 20, 630, 180)),
        (ACTIVE, boxed(500, 650, 600, 750)),
        (NPLUS, boxed(470, 620, 630, 780)),
        (METAL1, boxed(540, -200, 580, 100)),
        (METAL1, boxed(0, 1000, 900, 1060)),
        (METAL1, boxed(0, 860, 60, 1060)),
        (METAL1, boxed(540, 700, 580, 1060)),
    ]);
    shapes.extend([(550, 60), (20, 870), (550, 710), (260, 700)].map(|(x, y)| (CONTACT, boxed(x, y, x + 20, y + 20))));
    shapes.push((METAL1, label(300, 1030, "VDD")));
    shapes
}

/// Its NMOS with the wires that belong to it, and no tap.
pub(super) fn half_inverter() -> Shapes {
    vec![
        (ACTIVE, boxed(0, 0, 300, 240)),
        (NPLUS, boxed(-30, -30, 330, 270)),
        (GATE, boxed(100, -20, 200, 600)),
        (METAL1, boxed(0, -200, 900, -100)),
        (METAL1, boxed(0, -200, 60, 60)),
        (METAL1, boxed(240, 0, 300, 900)),
        (CONTACT, boxed(20, 20, 40, 40)),
        (CONTACT, boxed(260, 100, 280, 120)),
        (METAL1, label(300, -150, "VSS")),
        (GATE, label(150, 400, "IN")),
        (METAL1, label(270, 450, "OUT")),
    ]
}

/// Its schematic.
pub(super) fn draw_inverter(chip: &mut Chip, name: &str) -> Result<ViewId> {
    chip.schematic(
        name,
        "IN OUT VDD VSS",
        &[("MN", "nmos_core", "w=240n l=100n", "OUT IN VSS VSS"), ("MP", "pmos_low_vt", "w=300n l=150n", "OUT IN VDD VDD")],
    )
}

/// The reason of a refusal that is about the request and not about the age of the probe.
#[track_caller]
pub(super) fn reason<T: std::fmt::Debug>(result: Result<T>) -> String {
    match result {
        Err(Refusal::Invalid { reason, .. } | Refusal::Unsupported { reason, .. }) => reason,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

/// The link of a net, which has to have one.
#[track_caller]
pub(super) fn linked(counterpart: NetCounterpart) -> NetLink {
    match counterpart {
        NetCounterpart::Link(link) => link.as_ref().clone(),
        NetCounterpart::None(reason) => panic!("no link: {reason:?}"),
    }
}

/// Whether a refusal says that the probe is out of date.
pub(super) fn is_stale<T>(result: Result<T>) -> bool {
    matches!(result, Err(Refusal::Conflict { .. }))
}

pub(super) fn net(path: &[InstanceId], net: &str) -> SchematicNetPlace {
    schematic::SchematicNetPlace { path: path.to_vec(), net: net.to_owned() }
}
