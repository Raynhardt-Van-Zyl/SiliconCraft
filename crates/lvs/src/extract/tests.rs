//! A bench for extraction: the package of docs/pdk-package-format.md and layouts drawn on it.

use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use siliconcraft_database::{ArraySpec, CellId, LibraryId, ShapeId};
use siliconcraft_geometry::{Coord, Path, PathEnd, Polygon, Rotation};
use siliconcraft_netlist::{Dialect, parse, write};
use siliconcraft_pdk::{LayerDef, MosLayout};

use super::*;
use crate::{CompareOptions, LvsReport, Mismatch, Source, Verdict, compare_layout, correspond};

mod abutted;
mod bodies;
mod definitions;
mod generated;
mod limits;
mod linked;
mod links;
mod matches;
mod model;
mod names;
mod sloped;
mod technology;

type TestResult<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

const ACTIVE: LayerId = LayerId(1);
const GATE: LayerId = LayerId(2);
const NPLUS: LayerId = LayerId(3);
const PPLUS: LayerId = LayerId(4);
const NWELL: LayerId = LayerId(5);
const LOW_VT: LayerId = LayerId(6);
const CONTACT: LayerId = LayerId(10);
const METAL1: LayerId = LayerId(11);
const METAL2: LayerId = LayerId(13);
/// The pin and the text layer of the first metal.
const METAL1_PIN: LayerId = LayerId(14);
const METAL1_TEXT: LayerId = LayerId(15);
/// Layers that some tests add to the package.
const TAP: LayerId = LayerId(20);
const GATE2: LayerId = LayerId(21);
const DEEP_NWELL: LayerId = LayerId(22);
const PWELL: LayerId = LayerId(23);
const THICK: LayerId = LayerId(24);
const TEXT: LayerId = LayerId(25);

fn p(x: Coord, y: Coord) -> Point {
    Point { x, y }
}

fn rect(x0: Coord, y0: Coord, x1: Coord, y1: Coord) -> Rect {
    Rect { min: p(x0, y0), max: p(x1, y1) }
}

/// Load the package that docs/pdk-package-format.md describes, after changing the text of its files.
fn package(edit: impl Fn(&str, &str) -> String) -> Result<Technology> {
    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let name = format!("siliconcraft-lvs-test-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
    let scratch = Scratch(std::env::temp_dir().join(name));
    std::fs::create_dir_all(scratch.0.join("models")).unwrap();
    for (fence, comment) in [("```toml\n", "# "), ("```spice\n", "* ")] {
        for block in include_str!("../../../../docs/pdk-package-format.md").split(fence).skip(1) {
            let text = block.split("```").next().unwrap();
            let name = text.lines().next().and_then(|line| line.strip_prefix(comment)).unwrap();
            std::fs::write(scratch.0.join(name), edit(name, text)).unwrap();
        }
    }
    siliconcraft_pdk::load(&scratch.0)
}

/// The package as it is documented.
fn documented() -> Technology {
    static LOADED: OnceLock<Technology> = OnceLock::new();
    LOADED.get_or_init(|| package(|_, text| text.to_owned()).unwrap()).clone()
}

/// Declare another layer.
fn declare(technology: &mut Technology, layer: LayerId, conducting: bool) {
    let like = technology.layers.iter().find(|like| like.conducting == conducting).unwrap().clone();
    technology.layers.push(LayerDef { id: layer, name: format!("layer{}", layer.0), ..like });
}

/// The layout of one of the devices.
fn layout_of<'a>(technology: &'a mut Technology, device: &str) -> &'a mut MosLayout {
    technology.devices.iter_mut().find(|known| known.name == device).unwrap().layout.as_mut().unwrap()
}

struct Bench {
    database: Database,
    library: LibraryId,
    technology: Technology,
}

impl Bench {
    fn new() -> Result<Self> {
        Self::on(documented())
    }

    fn on(technology: Technology) -> Result<Self> {
        let mut database = Database::new()?;
        let library = database.create_library("lib")?;
        Ok(Self { database, library, technology })
    }

    fn cell(&mut self, name: &str) -> Result<(CellId, ViewId)> {
        let cell = self.database.create_cell(self.library, name)?;
        Ok((cell, self.database.add_view(cell, ViewKind::Layout)?))
    }

    fn draw(&mut self, view: ViewId, shapes: &[(LayerId, Rect)]) -> Result<Vec<ShapeId>> {
        shapes.iter().map(|&(layer, rect)| self.database.insert_shape(view, layer, Geometry::Rect(rect))).collect()
    }

    fn label(&mut self, view: ViewId, layer: LayerId, at: Point, text: &str) -> Result<ShapeId> {
        self.database.insert_shape(view, layer, Geometry::Label { at, text: text.into() })
    }

    fn extract(&self, view: ViewId) -> Result<Extraction> {
        extract_netlist(&self.database, view, &self.technology)
    }
}

/// One cell with these shapes and labels.
fn drawn(technology: Technology, shapes: &[(LayerId, Rect)], labels: &[(LayerId, Point, &str)]) -> Result<(Bench, ViewId)> {
    let mut bench = Bench::on(technology)?;
    let (_, view) = bench.cell("top")?;
    bench.draw(view, shapes)?;
    for &(layer, at, text) in labels {
        bench.label(view, layer, at, text)?;
    }
    Ok((bench, view))
}

/// A transistor of nmos_core, 240 wide and 100 long, with a labelled tap in the substrate. Labels on the
/// diffusion and the gate stand for the wires.
const NMOS: [(LayerId, Rect); 5] = [
    (ACTIVE, Rect { min: Point { x: 0, y: 0 }, max: Point { x: 300, y: 240 } }),
    (GATE, Rect { min: Point { x: 100, y: -20 }, max: Point { x: 200, y: 260 } }),
    (NPLUS, Rect { min: Point { x: -30, y: -30 }, max: Point { x: 330, y: 270 } }),
    (ACTIVE, Rect { min: Point { x: 0, y: -400 }, max: Point { x: 300, y: -300 } }),
    (PPLUS, Rect { min: Point { x: -30, y: -430 }, max: Point { x: 330, y: -270 } }),
];
const NMOS_LABELS: [(LayerId, Point, &str); 4] = [
    (ACTIVE, Point { x: 50, y: 100 }, "S"),
    (GATE, Point { x: 150, y: 250 }, "G"),
    (ACTIVE, Point { x: 250, y: 100 }, "D"),
    (ACTIVE, Point { x: 50, y: -350 }, "B"),
];
const NMOS_NETLIST: &str = "a fitting schematic\n.subckt s D G S B\nM1 D G S B nmos_core_model w=240n l=100n\n.ends\n";

/// The transistor with some of its shapes exchanged for others. A shape without area is left out.
fn nmos_with(changes: &[(usize, Rect)], more: &[(LayerId, Rect)]) -> Vec<(LayerId, Rect)> {
    let mut shapes = NMOS.to_vec();
    for &(at, area) in changes {
        shapes[at].1 = area;
    }
    shapes.retain(|(_, area)| area.min.x < area.max.x);
    shapes.extend(more);
    shapes
}

fn netlist(text: &str) -> Netlist {
    parse(text, Dialect::Ngspice).unwrap()
}

/// Compare with the first subcircuit of a netlist. The report that comes with the correspondence is the same one.
fn compared(extraction: &Extraction, schematic: &str, options: &CompareOptions) -> Result<LvsReport> {
    let schematic = netlist(schematic);
    let schematic = Source { netlist: &schematic, top: &schematic.subcircuits[0].name };
    let report = compare_layout(extraction, schematic, options);
    assert_eq!(correspond(extraction, schematic, options).map(|(report, _)| report), report);
    report
}

fn matched(extraction: &Extraction, schematic: &str) -> bool {
    compared(extraction, schematic, &CompareOptions::default()).unwrap().matched()
}

/// The lines of the netlist's only subcircuit.
fn lines(extraction: &Extraction) -> Vec<String> {
    let text = write(extraction.partial_netlist(), Dialect::Ngspice).unwrap();
    text.lines().filter(|line| line.starts_with(['M', 'X'])).map(str::to_owned).collect()
}

fn problems(extraction: &Extraction) -> Vec<Problem> {
    extraction.findings().iter().map(|finding| finding.problem.clone()).collect()
}

fn refusal<T: std::fmt::Debug>(result: Result<T>) -> String {
    match result {
        Err(refusal) => refusal.to_string(),
        Ok(found) => panic!("expected a refusal, got {found:?}"),
    }
}

/// The transistor with its extraction.
fn base() -> Result<Extraction> {
    let (bench, view) = drawn(documented(), &NMOS, &NMOS_LABELS)?;
    bench.extract(view)
}

/// Every device and net name that a report has leads back to the layout.
fn names_lead_back(extraction: &Extraction, report: &LvsReport) {
    let verdict = if let Verdict::Incomplete { found, .. } = &report.verdict { found } else { &report.verdict };
    let mut devices: Vec<&String> = Vec::new();
    let mut nets: Vec<&String> = Vec::new();
    match verdict {
        Verdict::Matched(mapping) => {
            devices.extend(mapping.devices.iter().map(|pair| &pair.layout));
            nets.extend(mapping.nets.iter().map(|pair| &pair.layout));
        }
        Verdict::Mismatched { mismatches, .. } => {
            for mismatch in mismatches {
                match mismatch {
                    Mismatch::Devices { side: crate::Side::Layout, names, .. } => devices.extend(names),
                    Mismatch::Connection { layout, terminals, .. } => {
                        nets.push(&layout.net);
                        devices.extend(terminals.iter().map(|(layout, _)| &layout.device));
                    }
                    Mismatch::Model { devices: pairs, .. } | Mismatch::Parameter { devices: pairs, .. } => {
                        devices.extend(pairs.iter().map(|pair| &pair.layout));
                    }
                    Mismatch::Ports { layout, .. } | Mismatch::MisplacedPorts { ports: layout } => nets.extend(layout.iter().map(|net| &net.net)),
                    Mismatch::Devices { .. } => {}
                }
            }
        }
        _ => {}
    }
    for device in devices {
        assert!(extraction.device(device).is_some(), "{device}");
    }
    for net in nets {
        let is_port = extraction.partial_netlist().subcircuits[0].ports.contains(net);
        assert!(extraction.net(net).is_some() || is_port, "{net}");
    }
}
