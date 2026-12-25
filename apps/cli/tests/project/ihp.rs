//! The package that `build-pdk` makes from the real IHP Open PDK, with the standard cells of that PDK. Neither is part of this
//! repository, so these tests are ignored and take the folder of the PDK from `SILICONCRAFT_IHP_PDK`. docs/ihp-sg13g2.md says how
//! to run them. They read every number of the PDK from its files.

use std::collections::BTreeMap;
use std::fs::File;

use siliconcraft_database::ViewId;
use siliconcraft_engine::{Command as Edit, CompareOptions, GdsLayer, GdsLimits, LefLayer, LvsSource, Origin, Session, Transaction};
use siliconcraft_formats::read_lef;
use siliconcraft_lvs::{Check, ParallelTransistors, ParameterRule, Reduction, Verdict};
use siliconcraft_netlist::{Dialect, Netlist, parse};
use siliconcraft_pdk::{DesignRule, Rule, Technology};

use super::simulate::{Lab, words};
use super::*;

const CELLS: usize = 84;
/// The cells without a transistor: fillers, and diodes that protect gates.
const FILLERS: [&str; 4] = ["sg13g2_fill_1", "sg13g2_fill_2", "sg13g2_fill_4", "sg13g2_fill_8"];
const DIODES: &str = "sg13g2_antennanp";
const LIBRARY: &str = "std";

fn pdk() -> PathBuf {
    let folder = std::env::var_os("SILICONCRAFT_IHP_PDK").map(PathBuf::from);
    assert!(folder.is_some(), "SILICONCRAFT_IHP_PDK must name a copy of the IHP Open PDK");
    folder.unwrap()
}

fn cell_file(kind: &str) -> PathBuf {
    pdk().join(format!("ihp-sg13g2/libs.ref/sg13g2_stdcell/{kind}/sg13g2_stdcell.{kind}"))
}

fn text_of(kind: &str) -> String {
    fs::read_to_string(cell_file(kind)).unwrap()
}

/// A project with the package and the layouts of all standard cells.
struct Cells {
    session: Session,
    package: PathBuf,
    sandbox: Sandbox,
}

impl Cells {
    fn new() -> Self {
        let mut cells = Self::without_layouts();
        let map = cells.gds_layers();
        cells.edit(vec![Edit::CreateLibrary { name: LIBRARY.into() }]);
        let base = cells.session.database().unwrap().revision().unwrap();
        cells.session.import_gds(LIBRARY, File::open(cell_file("gds")).unwrap(), &map, base, Origin::Person).unwrap();
        cells
    }

    fn without_layouts() -> Self {
        let sandbox = Sandbox::new();
        let output = sandbox.cli().args(["build-pdk", "ihp-sg13g2"]).arg(pdk()).args(["--into", "packages", "--json"]).output().unwrap();
        let package = PathBuf::from(summary(&output)["directory"].as_str().unwrap());
        let package = sandbox.0.join(package);
        let session = Session::create(&sandbox.0.join("cells"), "cells", Some(&package)).unwrap();
        Self { session, package, sandbox }
    }

    fn technology(&self) -> &Technology {
        self.session.technology().unwrap()
    }

    fn gds_layers(&self) -> BTreeMap<GdsLayer, LayerId> {
        self.technology().layers.iter().map(|layer| (layer.gds, layer.id)).collect()
    }

    fn layer(&self, name: &str) -> LayerId {
        self.technology().layer(name).unwrap().id
    }

    fn rule(&self, id: &str) -> &DesignRule {
        &self.technology().rules.iter().find(|rule| rule.id == id).unwrap().rule
    }

    fn view(&self, cell: &str) -> ViewId {
        self.session.find_layout(LIBRARY, cell).unwrap()
    }

    /// The shapes of a cell on one layer.
    fn shapes(&self, view: ViewId, layer: &str) -> Vec<(ShapeId, Geometry)> {
        let layer = self.layer(layer);
        let shapes = &self.session.database().unwrap().view(view).unwrap().shapes;
        shapes.values().filter(|shape| shape.layer == layer).map(|shape| (shape.id, shape.geometry.clone())).collect()
    }

    fn edit(&mut self, commands: Vec<Edit>) {
        let base = self.session.database().unwrap().revision().unwrap();
        self.session.execute(Transaction { label: "test".into(), origin: Origin::Person, base, commands }).unwrap();
    }

    /// A new cell with these shapes.
    fn draw(&mut self, name: &str, shapes: &[(LayerId, Rect)]) -> ViewId {
        let library = self.session.database().unwrap().libraries().find(|library| library.name == LIBRARY).map(|library| library.id);
        let library = library.unwrap_or_else(|| {
            self.edit(vec![Edit::CreateLibrary { name: LIBRARY.into() }]);
            self.session.database().unwrap().libraries().next().unwrap().id
        });
        self.edit(vec![Edit::CreateCell { library, name: name.into() }]);
        let cell = self.session.database().unwrap().find_cell(library, name).unwrap();
        self.edit(vec![Edit::AddView { cell, kind: ViewKind::Layout }]);
        let view = self.view(name);
        self.edit(shapes.iter().map(|&(layer, rect)| Edit::AddShape { view, layer, geometry: Geometry::Rect(rect) }).collect());
        view
    }

    /// The rules that a cell breaks, each one once.
    fn broken(&self, view: ViewId) -> Vec<String> {
        let report = self.session.run_drc(view).unwrap();
        assert!(report.truncated.is_empty());
        let mut rules: Vec<_> = report.violations.into_iter().map(|violation| violation.rule_id).collect();
        rules.dedup();
        rules
    }

    /// Compare a cell with the subcircuit of a netlist. The area and the edge of diffusion are in one of the netlists of the PDK
    /// and never in a layout.
    fn compare(&self, view: ViewId, netlist: &Netlist, top: &str, without_diffusion: bool) -> siliconcraft_engine::Result<(usize, Verdict)> {
        let ignored = |parameter: &str| ParameterRule { element: 'M', parameter: parameter.into(), check: Check::Ignored };
        let options = CompareOptions {
            parameters: if without_diffusion { vec![ignored("ad"), ignored("pd")] } else { Vec::new() },
            reduction: Reduction { parallel_transistors: ParallelTransistors::AddMultipliers, ..Reduction::default() },
            ..CompareOptions::default()
        };
        let (layout, report) = self.session.run_lvs(view, LvsSource { netlist, top }, &options)?;
        Ok((layout.devices().len(), report.verdict))
    }

    fn matches(&self, view: ViewId, netlist: &Netlist, top: &str) -> bool {
        matches!(self.compare(view, netlist, top, false), Ok((_, Verdict::Matched(_))))
    }
}

fn names(netlist: &Netlist) -> Vec<&str> {
    let names: Vec<_> = netlist.subcircuits.iter().map(|circuit| circuit.name.as_str()).collect();
    assert_eq!(names.len(), CELLS);
    names
}

#[test]
#[ignore = "needs a copy of the IHP Open PDK in SILICONCRAFT_IHP_PDK"]
fn every_cell_has_the_pins_of_its_abstract_on_the_nets_with_their_names() {
    let mut cells = Cells::new();
    let layers = ["Metal1", "Metal2"].map(|name| (name.to_owned(), LefLayer::Native(cells.layer(&format!("{name}.drawing")))));
    let layers = layers.into_iter().chain([("Via1".to_owned(), LefLayer::LeaveOut)]).collect();
    let abstracts = read_lef(File::open(cell_file("lef")).unwrap(), &layers).unwrap();
    assert_eq!(abstracts.macros.len(), CELLS);
    let pins: BTreeMap<_, _> = ["Metal1", "Metal2"].map(|name| [".drawing", ".pin"].map(|kind| cells.layer(&(name.to_owned() + kind))).into()).into();
    let mut rectangles = 0;
    for cell in &abstracts.macros {
        let view = cells.view(&cell.name);
        assert!(cells.session.off_grid_shapes(view).unwrap().is_empty(), "{}", cell.name);
        let mut places = Vec::new();
        for pin in &cell.pins {
            for (layer, geometry) in pin.ports.iter().flatten() {
                let Rect { min, max } = geometry.bounding_box().unwrap();
                places.push((pin.name.as_str(), *layer, Point { x: i64::midpoint(min.x, max.x), y: i64::midpoint(min.y, max.y) }));
                cells.edit(vec![Edit::AddShape { view, layer: pins[layer], geometry: geometry.clone() }]);
            }
        }
        // A pin shape that is not wholly on its conductor is listed.
        let layout = cells.session.extract_layout_netlist(view).unwrap();
        let nets = layout.connectivity();
        assert!(nets.uncovered_pins().is_empty() && !places.is_empty(), "{}", cell.name);
        for (name, layer, at) in &places {
            let net = nets.net_at(*layer, *at).unwrap().unwrap();
            assert_eq!(nets.nets()[net].names, [*name], "{} at {at:?}", cell.name);
        }
        rectangles += places.len();
    }
    println!("{CELLS} cells, {rectangles} rectangles of pins");
}

/// The one error is of a cell that only stands between others, where its implant joins theirs.
#[test]
#[ignore = "needs a copy of the IHP Open PDK in SILICONCRAFT_IHP_PDK"]
fn every_cell_passes_the_checked_rules_but_the_smallest_filler() {
    let mut cells = Cells::new();
    let netlist = parse(&text_of("cdl"), Dialect::Ngspice).unwrap();
    let broken: Vec<_> =
        names(&netlist).into_iter().map(|cell| (cell, cells.broken(cells.view(cell)))).filter(|(_, rules)| !rules.is_empty()).collect();
    assert_eq!(broken, [(FILLERS[0], vec!["pSD.k".to_owned()])]);
    for (name, row) in [("two", &[FILLERS[0], FILLERS[0]][..]), ("between", &["sg13g2_inv_1", FILLERS[0], "sg13g2_nand2_1"])] {
        let (view, _) = place(&mut cells, name, row, &netlist);
        assert_eq!(cells.broken(view), [""; 0], "{name}");
    }
}

#[test]
#[ignore = "needs a copy of the IHP Open PDK in SILICONCRAFT_IHP_PDK"]
fn every_cell_with_a_transistor_matches_both_netlists() {
    let cells = Cells::new();
    for (kind, without_diffusion) in [("cdl", false), ("spice", true)] {
        let netlist = parse(&text_of(kind), Dialect::Ngspice).unwrap();
        let (mut matched, mut fingers) = (0, 0);
        for cell in names(&netlist) {
            let result = cells.compare(cells.view(cell), &netlist, cell, without_diffusion);
            match (cell, result) {
                (cell, Err(refusal)) if FILLERS.contains(&cell) => assert!(refusal.to_string().contains("neither circuit has a device"), "{refusal}"),
                (DIODES, Ok((0, Verdict::Incomplete { findings: 2, .. }))) if kind == "cdl" => {}
                (DIODES, Err(refusal)) if kind == "spice" => assert!(refusal.to_string().contains("is not defined"), "{refusal}"),
                (_, Ok((devices @ 1.., Verdict::Matched(_)))) => {
                    matched += 1;
                    fingers += devices;
                }
                (cell, result) => panic!("{cell} in {kind}: {result:?}"),
            }
        }
        println!("{kind}: {matched} cells match, with {fingers} gate fingers");
        assert_eq!(matched, CELLS - FILLERS.len() - 1);
    }
}

/// Place cells side by side, each at the end of the one before, and name their pins. Returns the row and its netlist.
fn place(cells: &mut Cells, name: &str, row: &[&str], netlist: &Netlist) -> (ViewId, String) {
    let view = cells.draw(name, &[]);
    let [outline, text] = ["prBoundary.boundary", "Metal1.text"].map(str::to_owned);
    let text_layer = cells.layer(&text);
    let (mut x, mut edits, mut lines, mut ports) = (0, Vec::new(), String::new(), vec!["VDD".to_owned(), "VSS".to_owned()]);
    for (index, cell) in row.iter().enumerate() {
        let master = cells.view(cell);
        let [(_, bounds)] = <[_; 1]>::try_from(cells.shapes(master, &outline)).unwrap();
        let bounds = bounds.bounding_box().unwrap();
        assert_eq!((bounds.min.x, bounds.min.y), (0, 0));
        let id = cells.session.database().unwrap().view(master).unwrap().cell;
        let transform = Transform { offset: Point { x, y: 0 }, ..Transform::default() };
        edits.push(Edit::PlaceInstance { view, master: id, name: format!("X{index}"), transform });
        let renamed = |port: &str| if ["VDD", "VSS"].contains(&port) { port.to_owned() } else { format!("{port}_{index}") };
        for (_, label) in cells.shapes(master, &text) {
            let Geometry::Label { at, text } = label else { continue };
            let at = Point { x: at.x + x, y: at.y };
            edits.push(Edit::AddShape { view, layer: text_layer, geometry: Geometry::Label { at, text: renamed(&text) } });
        }
        let circuit = netlist.subcircuits.iter().find(|circuit| circuit.name == *cell).unwrap();
        let nets: Vec<_> = circuit.ports.iter().map(|port| renamed(port)).collect();
        // The subcircuit of a filler has nothing in it, and lvs refuses a netlist with an instance of such a one.
        let line = format!("X{index} {} {cell}\n", nets.join(" "));
        lines += if FILLERS.contains(cell) { "" } else { &line };
        ports.extend(nets.into_iter().filter(|net| !["VDD", "VSS"].contains(&net.as_str())));
        x += bounds.max.x;
    }
    cells.edit(edits);
    (view, format!("\n.subckt {name} {}\n{lines}.ends\n", ports.join(" ")))
}

#[test]
#[ignore = "needs a copy of the IHP Open PDK in SILICONCRAFT_IHP_PDK"]
fn a_row_of_cells_matches_its_netlist_through_a_filler_and_abutted_taps() {
    let mut cells = Cells::new();
    let text = text_of("cdl");
    let library = parse(&text, Dialect::Ngspice).unwrap();
    let row = ["sg13g2_inv_1", FILLERS[0], "sg13g2_dfrbpq_1", FILLERS[2], "sg13g2_tiehi", "sg13g2_nand2_1"];
    let (view, lines) = place(&mut cells, "row", &row, &library);
    let netlist = parse(&(text.clone() + &lines), Dialect::Ngspice).unwrap();
    let result = cells.compare(view, &netlist, "row", false);
    assert!(matches!(result, Ok((_, Verdict::Matched(_)))), "{result:?}");
    assert_eq!(cells.broken(view), [""; 0]);
    let layout = cells.session.extract_layout_netlist(view).unwrap();
    println!("{} transistors, {} junctions beside a tap in the fillers", layout.devices().len(), layout.scope().shorted_junctions);
    assert!(layout.scope().shorted_junctions > 0);
    // Two inputs of the flip-flop the other way round.
    let swapped = lines.replacen("Q_2 CLK_2 D_2", "Q_2 D_2 CLK_2", 2).replacen("Q_2 D_2 CLK_2", "Q_2 CLK_2 D_2", 1);
    assert_ne!(swapped, lines);
    assert!(!cells.matches(view, &parse(&(text + &swapped), Dialect::Ngspice).unwrap(), "row"));
}

#[test]
#[ignore = "needs a copy of the IHP Open PDK in SILICONCRAFT_IHP_PDK"]
fn a_damaged_cell_does_not_match() {
    let mut cells = Cells::new();
    let cell = "sg13g2_inv_1";
    let (view, text) = (cells.view(cell), text_of("cdl"));
    let netlist = parse(&text, Dialect::Ngspice).unwrap();
    let step = cells.technology().grid;
    let layout = cells.session.extract_layout_netlist(view).unwrap();
    let channel = |device: &str| layout.devices().iter().find(|found| found.device == device).unwrap().channel;
    let (nmos, pmos) = (channel("sg13_lv_nmos"), channel("sg13_lv_pmos"));
    let on = |rect: &Rect, geometry: &Geometry| geometry.bounding_box().unwrap().intersects(rect).unwrap();
    let only = |shapes: Vec<(ShapeId, Geometry)>, rect: &Rect| {
        let found: Vec<_> = shapes.into_iter().filter(|(_, geometry)| on(rect, geometry)).collect();
        <[_; 1]>::try_from(found).unwrap()[0].clone()
    };
    assert!(cells.matches(view, &netlist, cell));

    let mut damages = Vec::new();
    let (shape, geometry) = only(cells.shapes(view, "Activ.drawing"), &nmos);
    let Geometry::Polygon(mut polygon) = geometry else { panic!("{geometry:?}") };
    polygon.points.iter_mut().filter(|point| point.y == nmos.max.y).for_each(|point| point.y -= step);
    damages.push(("a finger that is one grid step narrower", vec![Edit::SetShapeGeometry { view, shape, geometry: Geometry::Polygon(polygon) }]));

    let labels = cells.shapes(view, "Metal1.text");
    let [input, output] = ["A", "Y"].map(|name| {
        let named = |geometry: &Geometry| matches!(geometry, Geometry::Label { text, .. } if text == name);
        let (id, geometry) = labels.iter().find(|(_, geometry)| named(geometry)).unwrap();
        (*id, geometry.bounding_box().unwrap().min)
    });
    let swap =
        |(shape, at): (ShapeId, Point), text: &str| Edit::SetShapeGeometry { view, shape, geometry: Geometry::Label { at, text: text.into() } };
    damages.push(("two labels in each other's place", vec![swap(input, "Y"), swap(output, "A")]));

    let metal = cells.layer("Metal1.drawing");
    let bridge = Rect::from_corners(input.1, Point { x: output.1.x, y: output.1.y + 200 });
    damages.push(("a bridge between input and output", vec![Edit::AddShape { view, layer: metal, geometry: Geometry::Rect(bridge) }]));

    let gate = only(cells.shapes(view, "GatPoly.drawing"), &nmos).1.bounding_box().unwrap();
    let area = Rect { min: Point { x: gate.min.x, y: nmos.max.y }, max: Point { x: gate.max.x, y: pmos.min.y } };
    let (contact, _) = only(cells.shapes(view, "Cont.drawing"), &area);
    damages.push(("no contact on the gate", vec![Edit::RemoveShape { view, shape: contact }]));

    let (implant, _) = only(cells.shapes(view, "pSD.drawing"), &pmos);
    damages.push(("no implant over the PMOS", vec![Edit::RemoveShape { view, shape: implant }]));

    let (well, _) = only(cells.shapes(view, "NWell.drawing"), &pmos);
    damages.push(("no well under the PMOS", vec![Edit::RemoveShape { view, shape: well }]));

    let oxide = cells.layer("ThickGateOx.drawing");
    damages.push(("thick oxide over the NMOS", vec![Edit::AddShape { view, layer: oxide, geometry: Geometry::Rect(nmos) }]));

    for (what, edits) in damages {
        cells.edit(edits);
        let result = cells.compare(view, &netlist, cell, false);
        println!("{what}: {}", result.as_ref().map_or_else(ToString::to_string, |(_, verdict)| format!("{verdict:?}").chars().take(160).collect()));
        assert!(!matches!(result, Ok((_, Verdict::Matched(_)))), "{what}");
        cells.session.undo().unwrap().unwrap();
        assert!(cells.matches(view, &netlist, cell), "after {what}");
    }

    let (start, rest) = text.split_once(&format!("\n.SUBCKT {cell} ")).unwrap();
    let width = rest.split_whitespace().find(|word| word.starts_with("w=")).unwrap();
    let other = format!("{start}\n.SUBCKT {cell} {}", rest.replacen(width, "w=1u", 1));
    assert!(!cells.matches(view, &parse(&other, Dialect::Ngspice).unwrap(), cell));

    // A contact that is one grid step nearer to the edge of its gate than the rule allows.
    let DesignRule::MinEnclosure { enclosure, .. } = *cells.rule("Cnt.d") else { panic!() };
    let mut moved = cells.shapes(view, "Cont.drawing").into_iter().find(|(id, _)| *id == contact).unwrap().1.bounding_box().unwrap();
    let by = gate.min.x + enclosure - moved.min.x;
    for (by, broken) in [(by, false), (by - step, true)] {
        (moved.min.x, moved.max.x) = (moved.min.x + by, moved.max.x + by);
        cells.edit(vec![Edit::SetShapeGeometry { view, shape: contact, geometry: Geometry::Rect(moved) }]);
        assert_eq!(cells.broken(view).contains(&"Cnt.d".to_owned()), broken, "{moved:?}");
        (moved.min.x, moved.max.x) = (moved.min.x - by, moved.max.x - by);
    }
}

/// Run a command on a project folder with a library of standard cells and expect this exit code.
fn on_cells(sandbox: &Sandbox, command: &str, rest: &[&str], code: i32) -> String {
    let output = sandbox.cli().args(command.split(' ')).args(rest).args(["--library", LIBRARY]).output().unwrap();
    let printed = String::from_utf8(output.stdout).unwrap() + &String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.status.code(), Some(code), "{command} {rest:?}\n{printed}");
    printed
}

/// The package says how to draw an NMOS transistor without a bulk contact, and no more.
#[test]
#[ignore = "needs a copy of the IHP Open PDK in SILICONCRAFT_IHP_PDK"]
fn only_an_nmos_transistor_without_a_bulk_contact_can_be_placed() {
    let sandbox = Sandbox::new();
    let output = sandbox.cli().args(["build-pdk", "ihp-sg13g2"]).arg(pdk()).args(["--into", "packages", "--json"]).output().unwrap();
    let package = summary(&output)["directory"].as_str().unwrap().to_owned();
    let with_pdk = ["--pdk", &package];
    stdout(&sandbox.cli().args(["new", "chip"]).args(with_pdk).output().unwrap());
    stdout(&sandbox.cli().args(["add-library", "chip", LIBRARY]).output().unwrap());
    on_cells(&sandbox, "schematic create chip INV", &with_pdk, 0);
    for (name, device, at) in [("MN", "sg13_lv_nmos", "0,0"), ("MP", "sg13_lv_pmos", "2000,0")] {
        let sizes = ["--at", at, "--set", "w=0.74u", "--set", "l=130n", "--set", "ng=1"];
        on_cells(&sandbox, &format!("schematic device chip INV {name} {device}"), &[&sizes[..], &with_pdk].concat(), 0);
    }
    let place = |options: &[&str], code: i32| on_cells(&sandbox, "place-layout chip INV", &[options, &with_pdk].concat(), code);
    let refused = place(&["--missing"], 1);
    println!("{refused}");
    assert!(refused.contains("\"MN\": ") && refused.contains("(--no-tap) it can be drawn") && refused.contains("\"MP\": "), "{refused}");
    println!("{}", place(&["--instance", "MN", "--no-tap"], 0));
    let session = Session::open_with_pdk(&sandbox.0.join("chip"), &sandbox.0.join(&package)).unwrap();
    let extraction = session.extract_layout_netlist(session.find_layout(LIBRARY, "INV").unwrap()).unwrap();
    let found: Vec<_> = extraction.devices().iter().map(|device| (device.device.as_str(), device.width, device.length)).collect();
    assert_eq!(found, [("sg13_lv_nmos", 740, 130)]);
}

/// The layouts come in with the numbers of their layers, before the project has a package. With one it is checked and drawn in
/// like a project that had the package from the start.
#[test]
#[ignore = "needs a copy of the IHP Open PDK in SILICONCRAFT_IHP_PDK"]
fn drawn_circuits_lead_to_the_fingers_of_cells_that_were_imported_before_the_package() {
    let sandbox = Sandbox::new();
    let output = sandbox.cli().args(["build-pdk", "ihp-sg13g2"]).arg(pdk()).args(["--into", "packages", "--json"]).output().unwrap();
    let package = summary(&output)["directory"].as_str().unwrap().to_owned();
    let layers = siliconcraft_pdk::load(&sandbox.0.join(&package)).unwrap().layers;
    let map: Vec<_> = layers.iter().map(|layer| format!("{}={}/{}", layer.id.0, layer.gds.layer, layer.gds.datatype)).collect();
    let map: Vec<_> = map.iter().flat_map(|pair| ["--layer-map", pair]).collect();
    let (gds, cdl) = (cell_file("gds"), cell_file("cdl"));
    let (gds, cdl, with_pdk) = (gds.to_str().unwrap(), cdl.to_str().unwrap(), ["--pdk", &package]);
    for (project, bound, layers) in [("cells", &with_pdk[..], &with_pdk[..]), ("bare", &[], &map)] {
        stdout(&sandbox.cli().args(["new", project]).args(bound).output().unwrap());
        stdout(&sandbox.cli().args(["add-library", project, LIBRARY]).output().unwrap());
        on_cells(&sandbox, "import-gds", &[&[project, gds], layers].concat(), 0);
    }

    assert!(on_cells(&sandbox, "drc bare sg13g2_inv_1", &with_pdk, 1).contains("Add one with siliconcraft-cli add-package"));
    let added = stdout(&sandbox.cli().args(["add-package", "bare"]).args(with_pdk).output().unwrap()).to_owned();
    let (_, design) = siliconcraft_storage::load(&sandbox.0.join("bare")).unwrap();
    let mut used: BTreeMap<LayerId, usize> = BTreeMap::new();
    for view in design.cells().flat_map(|cell| design.find_view(cell.id, ViewKind::Layout).unwrap()) {
        design.view(view).unwrap().shapes.values().for_each(|shape| *used.entry(shape.layer).or_default() += 1);
    }
    let line = |(id, count): (&LayerId, &usize)| {
        let layer = layers.iter().find(|layer| layer.id == *id).unwrap();
        format!("  {} is \"{}\", {}, GDSII {}/{}: {count} shape(s)", id.0, layer.name, layer.purpose.name(), layer.gds.layer, layer.gds.datatype)
    };
    let mut listed: Vec<_> = added.lines().filter(|line| line.contains(" is \"")).collect();
    let mut expected: Vec<_> = used.iter().map(line).collect();
    listed.sort_unstable();
    expected.sort_unstable();
    assert_eq!(listed, expected);
    println!("{added}");

    // An inverter and a NAND with folded transistors, and a buffer whose sources are tied by taps as well.
    let names = ["sg13g2_inv_4", "sg13g2_nand2_2", "sg13g2_ebufn_2"];
    for name in names {
        let against = [&[name][..], &with_pdk, &["--netlist", cdl, "--top", name, "--merge", "multipliers"]].concat();
        for (command, rest) in [("drc", &[&[name][..], &with_pdk].concat()), ("lvs", &against)] {
            let [early, late] = ["cells", "bare"].map(|project| on_cells(&sandbox, &format!("{command} {project}"), rest, 0));
            assert_eq!(late, early);
        }
    }
    let circuits = parse(&text_of("cdl"), Dialect::Ngspice).unwrap().subcircuits;
    for name in names {
        let circuit = circuits.iter().find(|circuit| circuit.name == name).unwrap();
        let draw = |action: &str, rest: &[&str]| on_cells(&sandbox, &format!("schematic {action} bare {name}"), rest, 0);
        draw("create", &with_pdk);
        let mut named = Vec::new();
        for (index, device) in circuit.devices.iter().enumerate() {
            let sizes: Vec<_> = device.parameters.iter().filter(|(size, _)| size != "m").map(|(size, value)| format!("{size}={value}")).collect();
            let at = format!("{},0", 2000 * index);
            let sizes: Vec<_> = sizes.iter().flat_map(|size| ["--set", size]).collect();
            draw("device", &[&[&device.name, device.model.as_ref().unwrap(), "--at", &at], &sizes[..], &with_pdk].concat());
            for (net, pin) in device.terminals.iter().zip(["d", "g", "s", "b"]) {
                let pin = format!("{}.{pin}", device.name);
                let kind = match net.as_str() {
                    "VDD" => "supply",
                    "VSS" => "ground",
                    "Y" | "Z" => "output",
                    _ => "input",
                };
                if circuit.ports.contains(net) && !named.contains(net) {
                    draw("port", &[net, kind, &pin]);
                } else {
                    draw("label", &[net, &pin]);
                }
                named.push(net.clone());
            }
        }
        let file = format!("{name}.cir");
        draw("netlist", &[&[&file[..]], &with_pdk[..]].concat());
        let drawn = [&[name][..], &with_pdk, &["--netlist", &file, "--top", name, "--merge", "multipliers"]].concat();
        assert!(on_cells(&sandbox, "lvs bare", &drawn, 0).contains("\nMatched: "));
        assert!(on_cells(&sandbox, "pex bare", &[&[name][..], &with_pdk].concat(), 1).contains(" declares no capacitance of wires: "));

        let probe = |question: &[&str], code: i32| -> Value {
            serde_json::from_str(&on_cells(&sandbox, &format!("probe bare {name}"), &[question, &with_pdk, &["--json"]].concat(), code)).unwrap()
        };
        let merged = ["--merge", "multipliers"];
        let mut channels = Vec::new();
        for device in &circuit.devices {
            let fingers: usize = device.parameters.iter().find(|(size, _)| size == "ng").unwrap().1.parse().unwrap();
            let instance = ["--instance", &device.name];
            let report = probe(&[&instance[..], &merged].concat(), 0);
            let link = &report["links"][0];
            assert_eq!((&report["asked"]["complete"], &link["certain"]), (&json!(true), &json!(true)));
            assert_eq!(link["channels"], json!({ "layout": fingers, "schematic": fingers }));
            for finger in link["layout"][0].as_array().unwrap() {
                let [low, high] = [0, 1].map(|corner| [0, 1].map(|axis| finger["channel_nm"][corner][axis].as_i64().unwrap()));
                let at = format!("{},{}", i64::midpoint(low[0], high[0]), i64::midpoint(low[1], high[1]));
                let back = probe(&[&["--at", &at][..], &merged].concat(), 0);
                assert_eq!((&back["links"][0]["schematic"][0][0]["path"], &back["certain"]), (&json!([device.name]), &json!(true)), "{at}");
                channels.push((low, high));
            }
            // Apart, the fingers are only linked by the names of their nets, and never for certain.
            let apart = probe(&instance, 2);
            for link in apart["links"].as_array().unwrap() {
                assert_eq!((&link["certain"], &link["channels"]["schematic"]), (&json!(false), &json!(fingers)));
                assert_eq!(apart["asked"]["complete"], json!(link["channels"]["layout"] == fingers));
            }
        }
        let count = channels.len();
        channels.sort_unstable();
        channels.dedup();
        assert_eq!(channels.len(), count, "each channel belongs to one instance");
        named.sort_unstable();
        named.dedup();
        for net in &named {
            assert_eq!(probe(&[&["--net", net][..], &merged].concat(), 0)["certain"], json!(true), "{net}");
        }
        println!("{name}: {} transistors with {count} gate fingers and {} nets lead both ways", circuit.devices.len(), named.len());
    }
}

/// A schematic that was begun before the package can have such a cell. It would hide the transistor.
#[test]
#[ignore = "needs a copy of the IHP Open PDK in SILICONCRAFT_IHP_PDK"]
fn a_design_with_the_name_of_a_transistor_does_not_get_the_package() {
    let Cells { sandbox, package, .. } = Cells::without_layouts();
    let package = package.to_str().unwrap();
    for name in ["sg13_lv_nmos", "sg13_lv_pmos", "sg13_hv_nmos", "SG13_HV_PMOS"] {
        stdout(&sandbox.cli().args(["new", name]).output().unwrap());
        stdout(&sandbox.cli().args(["add-library", name, LIBRARY]).output().unwrap());
        on_cells(&sandbox, "schematic create", &[name, name], 0);
        let output = sandbox.cli().args(["add-package", name, "--pdk", package]).output().unwrap();
        let expected = format!("Cells have names that the package uses: cell \"{name}\" of library \"{LIBRARY}\"");
        assert!(stderr(&output).contains(&expected), "{}", stderr(&output));
        assert!(!sandbox.0.join(name).join("technology.lock").exists());
    }
}

/// Layers that could change what a layout is are not in the package. A layout with a shape on one does not come in.
#[test]
#[ignore = "needs a copy of the IHP Open PDK in SILICONCRAFT_IHP_PDK"]
fn a_layer_that_is_left_out_stops_the_import() {
    let cells = Cells::new();
    let provenance: toml_lines::Lines = toml_lines::read(&fs::read_to_string(cells.package.join("provenance.toml")).unwrap());
    let map: BTreeMap<_, _> = cells.technology().layers.iter().map(|layer| (layer.id, layer.gds)).collect();
    for name in ["SalBlock.drawing", "MIM.drawing", "Metal1.filler", "nSD.drawing", "TRANS.drawing", "PWell.block"] {
        let pair = provenance.layer(name);
        // A cell whose boundary is on that layer.
        let mut map = map.clone();
        map.insert(cells.layer("prBoundary.boundary"), pair);
        let bytes = cells.session.export_gds(LIBRARY, "sg13g2_inv_1", "other", map, GdsLimits::default()).unwrap();
        let mut other = Session::create(&cells.sandbox.0.join(name), "other", Some(&cells.package)).unwrap();
        let base = other.database().unwrap().revision().unwrap();
        let commands = vec![Edit::CreateLibrary { name: LIBRARY.into() }];
        let base = other.execute(Transaction { label: "test".into(), origin: Origin::Person, base, commands }).unwrap().revision;
        let refusal = other.import_gds(LIBRARY, bytes.as_slice(), &cells.gds_layers(), base, Origin::Person).unwrap_err().to_string();
        assert!(refusal.contains(&format!("unmapped GDSII pair {}/{}", pair.layer, pair.datatype)), "{refusal}");
    }
}

/// Just enough of `provenance.toml` for the test above.
mod toml_lines {
    use super::GdsLayer;

    pub(super) struct Lines(Vec<String>);

    pub(super) fn read(text: &str) -> Lines {
        Lines(text.lines().map(str::to_owned).collect())
    }

    impl Lines {
        pub(super) fn layer(&self, name: &str) -> GdsLayer {
            let at = self.0.iter().position(|line| *line == format!("name = {name:?}")).unwrap();
            let number = |line: &str, key: &str| line.strip_prefix(key).unwrap().parse().unwrap();
            GdsLayer { layer: number(&self.0[at + 1], "gds_layer = "), datatype: number(&self.0[at + 2], "gds_datatype = ") }
        }
    }
}

/// Two shapes that keep a rule exactly, and the same with one nanometre less.
fn at_the_limit(rule: &DesignRule) -> Option<[Vec<(LayerId, Rect)>; 2]> {
    const FAR: i64 = 100_000;
    let rect = |x0, y0, x1, y1| Rect { min: Point { x: x0, y: y0 }, max: Point { x: x1, y: y1 } };
    let square = rect(0, 0, FAR, FAR);
    Some([0, 1].map(|less| match *rule {
        DesignRule::MinWidth { layer, width } => vec![(layer, rect(0, 0, width - less, FAR))],
        DesignRule::MinSpacing { layer, other, spacing, .. } => {
            vec![(layer, square), (other.unwrap_or(layer), rect(FAR + spacing - less, 0, 2 * FAR, FAR))]
        }
        DesignRule::MinArea { layer, area_nm2 } => vec![(layer, rect(0, 0, i64::try_from(area_nm2).unwrap() - less, 1))],
        DesignRule::MinEnclosure { inner, outer, enclosure, .. } => {
            vec![(inner, square), (outer, rect(-enclosure, -enclosure, FAR + enclosure, FAR + enclosure - less))]
        }
        DesignRule::MinExtension { layer, over, extension } => vec![(over, square), (layer, rect(1000, -extension, 50_000, FAR + extension - less))],
        DesignRule::Density { .. } | DesignRule::Unsupported { .. } => Vec::new(),
    }))
    .filter(|[shapes, _]| !shapes.is_empty())
}

#[test]
#[ignore = "needs a copy of the IHP Open PDK in SILICONCRAFT_IHP_PDK"]
fn every_checked_rule_holds_at_its_limit_and_not_below() {
    let mut cells = Cells::without_layouts();
    let rules: Vec<Rule> = cells.technology().rules.clone();
    let mut checked = 0;
    for rule in rules {
        let Some(drawn) = at_the_limit(&rule.rule) else { continue };
        checked += 1;
        for (shapes, broken) in drawn.iter().zip([false, true]) {
            let view = cells.draw(&format!("{} {broken}", rule.id), shapes);
            assert_eq!(cells.broken(view).contains(&rule.id), broken, "{rule:?}");
        }
    }
    println!("{checked} rules");
    assert_eq!(checked, 80);
}

/// Active may leave the marker for thick oxide, as in a figure of the rules document. The margin counts where it does not.
#[test]
#[ignore = "needs a copy of the IHP Open PDK in SILICONCRAFT_IHP_PDK"]
fn active_may_cross_the_edge_of_the_thick_oxide() {
    let mut cells = Cells::without_layouts();
    let DesignRule::MinExtension { layer: oxide, over: active, extension } = *cells.rule("TGO.a") else { panic!() };
    let crossing = |right: i64| {
        let rect = |x0, y0, x1, y1| Rect { min: Point { x: x0, y: y0 }, max: Point { x: x1, y: y1 } };
        [(active, rect(0, 0, 10_000, 3000)), (oxide, rect(4000, -extension, right, 3000 + extension))]
    };
    for (right, broken) in [(10_000 + extension, false), (10_000 + extension - 1, true), (10_000, true)] {
        let view = cells.draw(&format!("right {right}"), &crossing(right));
        assert_eq!(cells.broken(view).contains(&"TGO.a".to_owned()), broken, "{right}");
    }
}

/// Inside the marker for digital cells the smaller margin is enough. The report of the larger one is then no error.
#[test]
#[ignore = "needs a copy of the IHP Open PDK in SILICONCRAFT_IHP_PDK"]
fn a_contact_shows_which_of_its_two_margins_it_keeps() {
    let mut cells = Cells::without_layouts();
    let limit = |id: &str| if let DesignRule::MinEnclosure { enclosure, .. } = *cells.rule(id) { enclosure } else { panic!("{id}") };
    let (usual, digital) = (limit("Cnt.c"), limit("Cnt.c.digibnd"));
    assert!(digital < usual);
    let DesignRule::MinWidth { width, .. } = *cells.rule("Cnt.a (min)") else { panic!() };
    let (contact, active) = (cells.layer("Cont.drawing"), cells.layer("Activ.drawing"));
    for (margin, broken) in [(usual, &[][..]), (usual - 1, &["Cnt.c"]), (digital, &["Cnt.c"]), (digital - 1, &["Cnt.c", "Cnt.c.digibnd"])] {
        let square = |by: i64| Rect { min: Point { x: -by, y: -by }, max: Point { x: width + by, y: width + by } };
        let view = cells.draw(&format!("margin {margin}"), &[(contact, square(0)), (active, square(margin))]);
        let found = cells.broken(view);
        assert_eq!(found.iter().filter(|rule| rule.starts_with("Cnt.c")).collect::<Vec<_>>(), broken, "{margin}");
    }
}

/// No standard cell has a transistor for the higher voltage, so these are drawn here.
#[test]
#[ignore = "needs a copy of the IHP Open PDK in SILICONCRAFT_IHP_PDK"]
fn the_layers_over_a_transistor_say_which_one_it_is() {
    let mut cells = Cells::without_layouts();
    let limits = |device: &str| cells.technology().device(device).unwrap().mos_layout().unwrap().length;
    let thick = limits("sg13_hv_nmos").min.max(limits("sg13_hv_pmos").min);
    let [active, gate, implant, well, oxide] =
        ["Activ", "GatPoly", "pSD", "NWell", "ThickGateOx"].map(|name| cells.layer(&format!("{name}.drawing")));
    let rect = |x0, y0, x1, y1| Rect { min: Point { x: x0, y: y0 }, max: Point { x: x1, y: y1 } };
    let cover = rect(-1000, -1000, 4000, 2000);
    let half = rect(-1000, 500, 4000, 2000);
    let end = rect(-1000, -1000, 1000, 2000);
    for (index, (length, over, expected)) in [
        (thick, vec![], Some("sg13_lv_nmos")),
        (thick, vec![(implant, cover), (well, cover)], Some("sg13_lv_pmos")),
        (thick, vec![(oxide, cover)], Some("sg13_hv_nmos")),
        (thick, vec![(implant, cover), (well, cover), (oxide, cover)], Some("sg13_hv_pmos")),
        (thick, vec![(implant, cover)], None),
        (thick, vec![(well, cover)], None),
        (thick, vec![(implant, cover), (oxide, cover)], None),
        (thick, vec![(well, cover), (oxide, cover)], None),
        (thick, vec![(oxide, half)], None),
        (thick, vec![(oxide, end)], None),
    ]
    .into_iter()
    .enumerate()
    {
        let mut shapes = vec![(active, rect(0, 0, 3000, 1000)), (gate, rect(1000, -500, 1000 + length, 1500))];
        shapes.extend(over);
        let view = cells.draw(&format!("transistor {index}"), &shapes);
        let layout = cells.session.extract_layout_netlist(view).unwrap();
        let devices: Vec<_> = layout.devices().iter().map(|device| device.device.as_str()).collect();
        assert_eq!(devices, expected.into_iter().collect::<Vec<_>>(), "{index}");
        // Nothing contacts these, so an extraction without a finding would be wrong for all of them.
        assert!(!layout.findings().is_empty(), "{index}");
    }
}

#[test]
#[ignore = "needs a copy of the IHP Open PDK in SILICONCRAFT_IHP_PDK"]
fn the_page_shows_what_the_commands_print() {
    let page = include_str!("../../../../docs/ihp-sg13g2.md").replace("\r\n", "\n");
    let lab = Lab(Sandbox::new());
    let source = pdk();
    let mut blocks = page.split("```").skip(1).step_by(2);
    let mut commands = 0;
    while let Some(block) = blocks.next() {
        let Some(lines) = block.strip_prefix("sh\n") else { continue };
        let ours: Vec<_> = lines.lines().filter_map(|line| line.strip_prefix("siliconcraft-cli ")).collect();
        let [line] = ours.as_slice() else { continue };
        // The reader has the PDK beside the project. Here it is somewhere else.
        let mut arguments = words(line);
        for argument in &mut arguments {
            if let Some(rest) = argument.strip_prefix("IHP-Open-PDK") {
                *argument = source.join(rest.trim_start_matches('/')).to_str().unwrap().to_owned();
            }
        }
        let output = lab.0.cli().args(&arguments).output().unwrap();
        let printed = String::from_utf8(output.stdout).unwrap() + &String::from_utf8(output.stderr).unwrap();
        println!("$ {line}\n{printed}exit {:?}\n", output.status.code());
        commands += 1;
        // Three dots stand for any text.
        let shown = blocks.next().and_then(|block| block.strip_prefix("text\n")).unwrap_or_else(|| panic!("what {line} prints"));
        let printed = printed.replace(source.to_str().unwrap(), "IHP-Open-PDK").replace("IHP-Open-PDK\\", "IHP-Open-PDK/");
        let mut rest = printed.as_str();
        for part in shown.split("...").map(str::trim) {
            let at = rest.find(part).unwrap_or_else(|| panic!("{line} does not print\n{part}\nbut\n{rest}"));
            rest = &rest[at + part.len()..];
        }
        assert!(matches!(output.status.code(), Some(0)), "{line}");
    }
    assert!(commands >= 5, "{commands}");
}
