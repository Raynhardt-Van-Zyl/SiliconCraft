//! Adding a PDK package to a project that was made without one.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

use proptest::prelude::*;
use siliconcraft_netlist::{Dialect, parse};
use siliconcraft_storage::faults::during_saves;

use super::schematics::inverter;
use super::*;
use crate::SimulationJob;
use crate::package::describe;

type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

const DATATYPE_0: fn(LayerId) -> (LayerId, GdsLayer) = |layer| (layer, GdsLayer { layer: layer.0 as u16, datatype: 0 });

/// Every file of a project with its bytes.
fn files(dir: &Path) -> std::io::Result<BTreeMap<PathBuf, Vec<u8>>> {
    let mut found = BTreeMap::new();
    let mut folders = vec![dir.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder)? {
            let path = entry?.path();
            if path.is_dir() {
                folders.push(path);
            } else {
                found.insert(path.strip_prefix(dir).unwrap().to_path_buf(), fs::read(&path)?);
            }
        }
    }
    Ok(found)
}

/// The package of docs/pdk-package-format.md, and a saved project `bare` without one that has this design.
fn bare(scratch: &Scratch, design: &Database) -> std::result::Result<(Session, PathBuf), Box<dyn std::error::Error>> {
    let (package, dir) = (scratch.0.join("package"), scratch.0.join("bare"));
    write_documented_pdk(&package)?;
    drop(Session::create(&dir, "Bare", None)?);
    storage::save(&dir, design)?;
    Ok((Session::open(&dir)?, package))
}

/// A design with one cell for each entry, in a library that is made when it is first named. Each cell has these views.
fn design_of(cells: &[(&str, &str, &[ViewKind])]) -> Result<Database> {
    let mut design = Database::new()?;
    for &(library, cell, views) in cells {
        let found = design.libraries().find(|found| found.name == library).map(|found| found.id);
        let library = if let Some(id) = found { id } else { design.create_library(library)? };
        let cell = design.create_cell(library, cell)?;
        for &view in views {
            design.add_view(cell, view)?;
        }
    }
    Ok(design)
}

fn view_of(design: &Database, cell: &str, kind: ViewKind) -> ViewId {
    let cell = design.cells().find(|found| found.name == cell).unwrap().id;
    design.find_view(cell, kind).unwrap().unwrap()
}

fn reason(result: Result<Option<PackageFit>>) -> String {
    match result {
        Err(Refusal::Invalid { what: "engine::Session::add_package", reason }) => reason,
        other => panic!("{other:?}"),
    }
}

/// Add a package that does not fit: neither the folder nor the session changes. Returns the reason.
fn refused(session: &mut Session, package: &Path) -> std::result::Result<String, Box<dyn std::error::Error>> {
    let (before, summary, audit) = (files(&session.dir)?, session.summary()?, session.audit_log()?);
    let events = session.subscribe()?;
    let compared = reason(session.compare_package(package));
    assert_eq!(reason(session.add_package(package)), compared);
    assert_eq!((files(&session.dir)?, session.summary()?, session.audit_log()?), (before, summary, audit));
    assert!(session.technology().is_err());
    assert_eq!(events.try_recv(), Err(TryRecvError::Empty));
    Ok(compared)
}

/// The project ends up as one that was made with the package and has the same edits, so every check gives the same answer.
#[test]
fn an_imported_layout_and_a_drawn_schematic_get_a_package_and_are_checked_with_it() -> TestResult {
    let scratch = Scratch::new()?;
    let package = scratch.0.join("package");
    write_documented_pdk(&package)?;
    let technology = pdk::load(&package)?;
    let params = MosParams { device: "nmos_core".into(), finger_width: 300, length: 100, fingers: 1, multiplier: 1, bulk_contact: true };
    let mut cell = siliconcraft_pcell::nmos(&technology, &params)?;
    for (pin, name) in cell.pins.iter().zip(["d", "g", "s", "b"]) {
        cell.shapes.push((pin.islands[0].layer, Geometry::Label { at: pin.islands[0].area.min, text: name.into() }));
    }
    let layers: BTreeSet<LayerId> = cell.shapes.iter().map(|(layer, _)| *layer).collect();
    let mut source = design_of(&[("source", "FET", &[ViewKind::Layout])])?;
    let view = view_of(&source, "FET", ViewKind::Layout);
    for (layer, geometry) in cell.shapes {
        source.insert_shape(view, layer, geometry)?;
    }
    let options = GdsOptions {
        library_name: "SOURCE".into(),
        top_cells: vec![source.view(view)?.cell],
        db_units_per_user_unit: 1000,
        layer_map: layers.iter().copied().map(DATATYPE_0).collect(),
        limits: GdsLimits::Release6,
    };
    let stream = encode_gds(&source, &options)?;
    let layer_map = layers.iter().copied().map(DATATYPE_0).map(|(native, gds)| (gds, native)).collect();

    // The same edits in both projects: an import and a schematic that needs no device yet.
    let edit = |session: &mut Session| -> Result<()> {
        let base = session.execute(transaction(Revision(0), vec![create_library("work")]))?.revision;
        let base = session.import_gds("work", stream.as_slice(), &layer_map, base, Origin::Person)?.changes.revision;
        let base = session.create_schematic("work", "WIRES", base, Origin::Person)?.revision;
        let view = session.find_schematic("work", "WIRES")?;
        let [from, to] = [0, 400].map(|x| Anchor::At(Point { x, y: 0 }));
        let base = session.draw_wire(view, &from, &to, base, Origin::Person)?.revision;
        session.add_port(view, "A", PortDirection::Input, &from, base, Origin::Person).map(drop)
    };
    let mut made = Session::create(&scratch.0.join("made"), "Chip", Some(&package))?;
    let mut later = Session::create(&scratch.0.join("later"), "Chip", None)?;
    edit(&mut made)?;
    edit(&mut later)?;
    later.save()?;

    let fit = later.add_package(&package)?.ok_or("the project had a package")?;
    assert_eq!(fit.lock, technology.lock);
    let count = |layer: LayerId| source.view(view).unwrap().shapes.values().filter(|shape| shape.layer == layer).count();
    let expected: Vec<_> = technology.layers.iter().filter(|layer| layers.contains(&layer.id)).cloned().collect();
    assert_eq!(fit.layers, expected.into_iter().map(|layer| UsedLayer { shapes: count(layer.id), layer }).collect::<Vec<_>>());
    assert_eq!((fit.off_grid, fit.grid_unknown, fit.device_cells), (vec![], vec![], vec![]));
    assert_eq!(later.technology()?, &technology);

    let netlist = parse("fet\n.subckt fet d g s b\nM1 d g s b nmos_core_model w=300n l=100n\n.ends\n", Dialect::Ngspice)?;
    for session in [&mut made, &mut later] {
        inverter(session)?;
        session.save()?;
    }
    let dir = later.dir.clone();
    for session in [&later, &Session::open_with_pdk(&dir, &package)?] {
        assert_eq!(session.database()?, made.database()?);
        let layout = session.find_layout("work", "FET")?;
        assert_eq!(session.run_drc(layout)?, made.run_drc(layout)?);
        assert_eq!(session.run_drc(layout)?.status(), DrcStatus::PassedCoveredRules);
        assert_eq!(session.extract_nets(layout)?.nets(), made.extract_nets(layout)?.nets());
        assert!(session.run_lvs(layout, LvsSource { netlist: &netlist, top: "fet" }, &CompareOptions::default())?.1.matched());
        for cell in ["INV", "WIRES"] {
            let view = session.find_schematic("work", cell)?;
            assert_eq!(session.run_erc(view)?, made.run_erc(view)?);
        }
        let view = session.find_schematic("work", "INV")?;
        assert_eq!(session.run_erc(view)?.found.status(), ErcStatus::PassedCheckedRules);
        assert_eq!(session.schematic_netlist(view)?.text, made.schematic_netlist(view)?.text);
    }
    // The models of a simulation come from the folder of the package that was added.
    let testbench = scratch.0.join("tb.cir");
    fs::write(&testbench, "Transfer curve\nVDD vdd 0 1.8\nVA a 0 0\nX1 a y vdd 0 INV\n.dc VA 0 1.8 1m\n.end\n")?;
    let job = SimulationJob { view: later.find_schematic("work", "INV")?, testbench: &testbench, corner: Some("typical"), parasitics: None };
    assert_eq!(later.prepare_simulation(&job)?.corner().name, "typical");
    let mut expected = files(&scratch.0.join("made"))?;
    expected.insert(storage::PROJECT_FILE.into(), fs::read(dir.join(storage::PROJECT_FILE))?);
    assert_eq!(files(&dir)?, expected);
    Ok(())
}

#[test]
fn a_package_is_added_once_and_another_one_never() -> TestResult {
    let scratch = Scratch::new()?;
    let (mut session, package) = bare(&scratch, &design_of(&[("work", "TOP", &[ViewKind::Layout])])?)?;
    let dir = session.dir.clone();
    let mut expected = files(&dir)?;
    let events = session.subscribe()?;
    assert_eq!(session.compare_package(&package)?.ok_or("no comparison")?.layers, []);
    assert_eq!((files(&dir)?, session.summary()?.technology), (expected.clone(), None));

    let lock = session.add_package(&package)?.ok_or("the project had a package")?.lock;
    assert_eq!(events.try_iter().collect::<Vec<_>>(), [Event::PackageAdded { lock: lock.clone() }]);
    expected.insert(storage::TECHNOLOGY_LOCK.into(), fs::read(dir.join(storage::TECHNOLOGY_LOCK))?);
    assert_eq!((files(&dir)?, storage::read_lock(&dir)?), (expected.clone(), lock.clone()));
    assert_eq!(session.summary()?, Session::open_with_pdk(&dir, &package)?.summary()?);

    // A copy of the same files somewhere else is the same package. A session that has not loaded it has it then.
    let copy = scratch.0.join("copy");
    write_documented_pdk(&copy)?;
    let mut reopened = Session::open(&dir)?;
    let reopened_events = reopened.subscribe()?;
    assert!(reopened.technology().is_err());
    for session in [&mut session, &mut reopened] {
        assert_eq!((session.compare_package(&copy)?, session.add_package(&copy)?), (None, None));
        assert_eq!(session.technology()?.lock, lock);
        assert_eq!(files(&dir)?, expected);
    }
    assert_eq!((events.try_recv(), reopened_events.try_recv()), (Err(TryRecvError::Empty), Err(TryRecvError::Empty)));

    let manifest = fs::read_to_string(copy.join("pdk.toml"))?;
    for (old, new, found) in [
        ("name = \"example\"", "name = \"other\"", format!("{} holds another one, \"other\" version \"1.0.0\"", copy.display())),
        ("version = \"1.0.0\"", "version = \"1.1.0\"", format!("{} holds another one, \"example\" version \"1.1.0\"", copy.display())),
        ("\n", " \n", format!("the package in {} has the same name and version, but not the same files", copy.display())),
    ] {
        fs::write(copy.join("pdk.toml"), manifest.replacen(old, new, 1))?;
        let given = pdk::load(&copy)?.lock.sha256;
        let expected_reason = format!(
            "the project has the PDK package \"example\" version \"1.0.0\" (SHA-256 {}), and {found} (SHA-256 {given}). A project can't change to \
             another package or to another version of its package",
            lock.sha256
        );
        for session in [&mut session, &mut reopened] {
            assert_eq!(reason(session.compare_package(&copy)), expected_reason);
            assert_eq!(reason(session.add_package(&copy)), expected_reason);
            assert_eq!(session.technology()?.lock, lock);
        }
        assert_eq!(files(&dir)?, expected);
    }
    // What is no package is refused by the loader.
    assert!(matches!(session.add_package(&scratch.0), Err(Refusal::Invalid { reason, .. }) if reason.contains("pdk.toml")));
    Ok(())
}

/// The numbers for the parts of a drawing count as layers only where they are none of these parts.
#[test]
fn a_layer_that_the_package_does_not_have_is_refused_in_any_view_of_any_cell() -> TestResult {
    const ALL: [ViewKind; 6] =
        [ViewKind::Schematic, ViewKind::Symbol, ViewKind::Layout, ViewKind::Abstract, ViewKind::Behavioural, ViewKind::ExtractedNetlist];
    let scratch = Scratch::new()?;
    let mut design = design_of(&[("ip", "UNPLACED", &ALL), ("work", "TOP", &ALL)])?;
    for kind in ALL {
        design.insert_shape(view_of(&design, "TOP", kind), LayerId(11), Geometry::Rect(rect(0, 0, 100, 100)))?;
    }
    let (mut session, package) = bare(&scratch, &design)?;
    assert_eq!(session.compare_package(&package)?.ok_or("no comparison")?.layers[0].shapes, 6);

    let label = Geometry::Label { at: Point { x: 0, y: 0 }, text: "a".into() };
    let wire = Geometry::Path(WirePath { points: vec![Point { x: 0, y: 0 }, Point { x: 100, y: 0 }], width: 10, end: PathEnd::Flush });
    for (kind, layer, geometry, is_refused) in [
        (ViewKind::Layout, 99, label.clone(), true),
        (ViewKind::Abstract, 0, wire.clone(), true),
        (ViewKind::Behavioural, u32::MAX, label.clone(), true),
        (ViewKind::ExtractedNetlist, 7, label.clone(), true),
        (ViewKind::Schematic, 99, label.clone(), true),
        (ViewKind::Symbol, 99, wire.clone(), true),
        (ViewKind::Layout, 4_000_000_001, wire.clone(), true),
        (ViewKind::Schematic, 4_000_000_001, wire, false),
        (ViewKind::Symbol, 4_000_000_005, label.clone(), false),
        (ViewKind::Symbol, 4_000_000_006, label, true),
    ] {
        let mut design = design.clone();
        design.insert_shape(view_of(&design, "UNPLACED", kind), LayerId(layer), geometry)?;
        storage::save(&session.dir, &design)?;
        session = Session::open(&session.dir)?;
        if is_refused {
            let expected = format!(
                "the PDK package \"example\" version \"1.0.0\" does not fit the design, and nothing was added. It does not have every layer that \
                 the design uses: layer {layer} in cell \"UNPLACED\" of library \"ip\". The numbers have to be those of the package, so import the \
                 layout into a new project that is made with the package and map them there"
            );
            assert_eq!(refused(&mut session, &package)?, expected, "{kind:?}");
        } else {
            assert!(session.compare_package(&package)?.is_some(), "{kind:?} {layer}");
        }
    }
    Ok(())
}

#[test]
fn a_refusal_lists_ten_layers_and_ten_cells_of_each() -> TestResult {
    let scratch = Scratch::new()?;
    let names: Vec<_> = (0..12).map(|index| format!("C{index}")).collect();
    let cells: Vec<_> = names.iter().map(|name| ("work", name.as_str(), &[ViewKind::Layout, ViewKind::Abstract][..])).collect();
    let mut design = design_of(&cells)?;
    for name in &names {
        // Once for each cell, however many shapes and views have the layer.
        for kind in [ViewKind::Layout, ViewKind::Abstract, ViewKind::Layout] {
            design.insert_shape(view_of(&design, name, kind), LayerId(100), Geometry::Rect(rect(0, 0, 5, 5)))?;
        }
    }
    for layer in 101..112 {
        design.insert_shape(view_of(&design, "C3", ViewKind::Layout), LayerId(layer), Geometry::Rect(rect(0, 0, 5, 5)))?;
    }
    let (mut session, package) = bare(&scratch, &design)?;
    let cells =
        |indices: std::ops::Range<usize>| indices.map(|index| format!("cell \"C{index}\" of library \"work\"")).collect::<Vec<_>>().join(", ");
    let layers: Vec<_> = (101..110).map(|layer| format!("layer {layer} in {}", cells(3..4))).collect();
    let expected = format!("uses: layer 100 in {}, and 2 more cells; {}; and 2 more layers. The numbers", cells(0..10), layers.join("; "));
    let reason = refused(&mut session, &package)?;
    assert!(reason.contains(&expected), "{reason}");
    Ok(())
}

#[test]
fn a_refusal_lists_ten_cells_that_have_the_name_of_a_device() -> TestResult {
    let scratch = Scratch::new()?;
    let libraries: Vec<_> = (0..12).map(|index| format!("L{index}")).collect();
    let cells: Vec<_> = libraries.iter().map(|library| (library.as_str(), "NMOS_CORE", &[ViewKind::Schematic][..])).collect();
    let (mut session, package) = bare(&scratch, &design_of(&cells)?)?;
    let reason = refused(&mut session, &package)?;
    assert_eq!(reason.matches("is the name of the PDK device").count(), 10, "{reason}");
    assert!(reason.contains("cell \"NMOS_CORE\" of library \"L9\" (") && reason.contains("); and 2 more cells. No command renames"), "{reason}");
    Ok(())
}

/// A library, a cell in it, the views and pins of that, and what is wrong with it.
type Named<'a> = (&'a str, &'a str, &'a [ViewKind], &'a [String], Option<&'a str>);

#[test]
fn cells_and_a_library_with_names_that_the_package_uses_are_refused_or_reported() -> TestResult {
    use ViewKind::{Abstract, Layout, Schematic, Symbol};
    let pins = |names: &[&str]| names.iter().map(|&name| name.to_owned()).collect::<Vec<_>>();
    let mos = pins(&["b", "s", "g", "d"]);
    // What the refusal says comes last, and `None` is accepted.
    let cases: [Named<'_>; 13] = [
        ("work", "nmos_core", &[Schematic], &[], Some("has a schematic, so it is not the PDK device of that name")),
        ("work", "nmos_core", &[Schematic, Symbol], &mos, Some("has a schematic, so it is not the PDK device of that name")),
        ("work", "Nmos_Core", &[Schematic], &[], Some("\"Nmos_Core\" is the name of the PDK device \"nmos_core\"")),
        ("work", "PMOS_LOW_VT", &[Symbol], &mos, Some("\"PMOS_LOW_VT\" is the name of the PDK device \"pmos_low_vt\"")),
        ("work", "nmos_core", &[Symbol], &pins(&["d", "g", "s"]), Some("missing [\"b\"]")),
        ("work", "nmos_core", &[Symbol], &mos, None),
        // The names of models are not used for subcircuits, and a layout is in no netlist.
        ("work", "nmos_core_model", &[Schematic], &[], None),
        ("work", "nmos_core", &[Layout, Abstract], &[], None),
        ("work", "a name that no netlist can have", &[Schematic], &[], None),
        // The library that gets the cells of the devices.
        ("example", "nmos_core", &[Layout], &[], Some("cell \"nmos_core\" of library \"example\" (")),
        ("example", "nmos_core", &[Symbol, Layout], &mos, None),
        ("example", "NMOS_CORE", &[Layout], &[], None),
        ("example", "MINE", &[Schematic, Symbol], &[], None),
    ];
    for (library, cell, views, pins, expected) in cases {
        let scratch = Scratch::new()?;
        let mut design = design_of(&[(library, cell, views), ("other", "TOP", &[Layout])])?;
        if views.contains(&Symbol) {
            let view = view_of(&design, cell, Symbol);
            for (index, name) in pins.iter().enumerate() {
                let net = design.create_net(view, name)?;
                design.create_port(view, name, net, PortDirection::InOut)?;
                let (layer, geometry) = Item::Pin { at: Point { x: 200 * index as i64, y: 0 }, name: name.clone() }.to_shape()?;
                design.insert_shape(view, layer, geometry)?;
            }
        }
        let (mut session, package) = bare(&scratch, &design)?;
        let context = format!("{library} {cell} {views:?}");
        if let Some(expected) = expected {
            let reason = refused(&mut session, &package)?;
            let start = format!(
                "the PDK package \"example\" version \"1.0.0\" does not fit the design, and nothing was added. Cells have names that the package uses: \
                 cell \"{cell}\" of library \"{library}\" ("
            );
            assert!(reason.starts_with(&start) && reason.contains(expected), "{context}: {reason}");
            continue;
        }
        let fit = session.add_package(&package)?.ok_or("the project had a package")?;
        let stands_for_a_device = cell == "nmos_core" && views.contains(&Symbol);
        let name = CellName { library: library.into(), cell: cell.into() };
        assert_eq!(fit.device_cells, if stands_for_a_device { vec![name] } else { vec![] }, "{context}");

        // Every device can be placed now, beside what the library has already.
        let base = session.database()?.revision()?;
        session.create_schematic("other", "TOP", base, Origin::Person)?;
        let view = session.find_schematic("other", "TOP")?;
        for (index, device) in session.technology()?.devices.clone().iter().enumerate() {
            let transform = Transform { offset: Point { x: 1000 * index as i64, y: 0 }, ..Transform::default() };
            let placement = Placement { name: format!("D{index}"), transform, touch: PinTouch::Refuse };
            session.add_device(view, &device.name, &[], placement, session.database()?.revision()?, Origin::Person)?;
        }
        assert_eq!(session.run_erc(view)?.found.reports.len(), 1, "{context}");
    }
    Ok(())
}

#[test]
fn a_library_that_cannot_change_and_a_subcircuit_of_the_model_library_are_in_the_way_too() -> TestResult {
    let scratch = Scratch::new()?;
    let mut design = design_of(&[("example", "MINE", &[ViewKind::Layout])])?;
    let library = design.libraries().next().ok_or("no library")?.id;
    design.set_read_only(library, true)?;
    let (mut session, package) = bare(&scratch, &design)?;
    let reason = refused(&mut session, &package)?;
    assert!(
        reason.ends_with("Library \"example\" would get the cells of its devices, but it is read-only and has none for \"nmos_core\""),
        "{reason}"
    );
    // A device can use a subcircuit of the model library that has a name of its own.
    let file = package.join("devices.toml");
    let devices = fs::read_to_string(&file)?;
    let renamed = devices.replace("spice_model = \"pmos_low_vt\"", "spice_model = \"low_vt_sub\"");
    assert_ne!(renamed, devices);
    fs::write(&file, renamed)?;
    let mut other = Session::create(&scratch.0.join("other"), "Other", None)?;
    storage::save(&other.dir, &design_of(&[("work", "LOW_VT_SUB", &[ViewKind::Schematic])])?)?;
    other = Session::open(&other.dir)?;
    let reason = refused(&mut other, &package)?;
    assert!(reason.contains("\"LOW_VT_SUB\" is the subcircuit \"low_vt_sub\" of the model library"), "{reason}");

    // Another library that can't change gets no devices, so it is not in the way.
    let mut design = design_of(&[("ip", "MINE", &[ViewKind::Layout])])?;
    let library = design.libraries().next().ok_or("no library")?.id;
    design.set_read_only(library, true)?;
    let dir = scratch.0.join("ip");
    drop(Session::create(&dir, "Ip", None)?);
    storage::save(&dir, &design)?;
    assert!(Session::open(&dir)?.add_package(&package)?.is_some());

    // A package without devices puts nothing there.
    let plain = scratch.0.join("plain");
    write_installed_pdk(&plain)?;
    assert!(session.compare_package(&plain)?.is_some());
    Ok(())
}

/// Nothing limits the length of a name in a project, so a list that repeats one for each layer must not grow with it.
#[test]
fn a_refusal_stays_short_however_long_the_names_are() -> TestResult {
    let scratch = Scratch::new()?;
    let (library, cell) = ("l".repeat(20_000), "c".repeat(20_000));
    let mut design = design_of(&[(&library, &cell, &[ViewKind::Layout])])?;
    for layer in 100..300 {
        design.insert_shape(view_of(&design, &cell, ViewKind::Layout), LayerId(layer), Geometry::Rect(rect(0, 0, 5, 5)))?;
    }
    // The library of the devices has a symbol with other pins than the device.
    let device = design.create_library("example")?;
    let device = design.create_cell(device, "nmos_core")?;
    let symbol = design.add_view(device, ViewKind::Symbol)?;
    for index in 0..500 {
        let name = format!("pin{index}");
        let net = design.create_net(symbol, &name)?;
        design.create_port(symbol, &name, net, PortDirection::InOut)?;
        let (layer, geometry) = Item::Pin { at: Point { x: 200 * index, y: 0 }, name }.to_shape()?;
        design.insert_shape(symbol, layer, geometry)?;
    }
    let (mut session, package) = bare(&scratch, &design)?;
    let reason = refused(&mut session, &package)?;
    assert!(reason.len() < 4_000, "{} bytes", reason.len());
    let start = format!("layer 100 in cell \"{}\"... of library \"{}\"...; layer 101 in ", "c".repeat(60), "l".repeat(60));
    assert!(reason.contains(&start) && reason.contains("and 190 more layers") && reason.contains("pins too many [\"pin0\", "), "{reason}");
    Ok(())
}

/// The report has every cell by its full name, so the size of all of them is counted before they are copied.
#[test]
fn a_report_with_too_many_bytes_of_names_is_refused() -> TestResult {
    let scratch = Scratch::new()?;
    let cells = ["ON", "OFF", "ROUND", "nmos_core"];
    let mut design = design_of(&cells.map(|cell| ("work", cell, &[ViewKind::Layout, ViewKind::Symbol][..])))?;
    let round = WirePath { points: vec![Point { x: 0, y: 0 }, Point { x: 100, y: 0 }], width: 10, end: PathEnd::Round };
    for (cell, geometry) in [("ON", Geometry::Rect(rect(0, 0, 5, 5))), ("OFF", Geometry::Rect(rect(0, 0, 7, 7))), ("ROUND", Geometry::Path(round))] {
        design.insert_shape(view_of(&design, cell, ViewKind::Layout), LayerId(11), geometry)?;
    }
    let package = scratch.0.join("package");
    write_documented_pdk(&package)?;
    let technology = pdk::load(&package)?;
    // Each of the three has the name of the library too, and the one that is on the grid is not in the report.
    let needed = 3 * "work".len() + "OFF".len() + "ROUND".len() + "nmos_core".len();
    let fit = describe(&design, &technology, needed)?;
    assert_eq!((fit.off_grid.len(), fit.grid_unknown.len(), fit.device_cells.len()), (1, 1, 1));
    let refusal = describe(&design, &technology, needed - 1).unwrap_err();
    assert!(matches!(&refusal, Refusal::Unsupported { reason, .. } if reason.contains("more than 28 bytes. Nothing was added")), "{refusal}");
    Ok(())
}

/// What a refusal advises has to be possible: no command renames a cell, and a design that is only in the history or only
/// on the disk is not put right by a new project.
#[test]
fn a_refusal_advises_what_can_be_done() -> TestResult {
    let scratch = Scratch::new()?;
    let (mut session, package) = bare(&scratch, &design_of(&[("work", "NMOS_CORE", &[ViewKind::Schematic]), ("work", "TOP", &[ViewKind::Layout])])?)?;
    let names = refused(&mut session, &package)?;
    assert!(names.ends_with(". No command renames a cell, so draw it with another name in a new project that is made with the package"), "{names}");

    let mut session = Session::create(&scratch.0.join("other"), "Other", None)?;
    storage::save(&session.dir, &design_of(&[("work", "TOP", &[ViewKind::Layout])])?)?;
    session = Session::open(&session.dir)?;
    draw(&mut session, 99)?;
    session.save()?;
    session.undo()?.ok_or("nothing to undo")?;
    let on_disk = refused(&mut session, &package)?;
    assert!(on_disk.contains("the design that is saved") && !on_disk.contains("new project"), "{on_disk}");
    session.save()?;
    let undone = refused(&mut session, &package)?;
    assert!(undone.contains("undo or redo can bring back") && !undone.contains("new project"), "{undone}");
    Ok(())
}

#[test]
fn shapes_off_the_grid_are_reported_and_can_be_snapped_afterwards() -> TestResult {
    let scratch = Scratch::new()?;
    let mut design = design_of(&[
        ("work", "ON", &[ViewKind::Layout]),
        ("work", "OFF", &[ViewKind::Layout]),
        ("work", "ROUND", &[ViewKind::Layout]),
        ("work", "LONG", &[ViewKind::Layout]),
        ("work", "PINS", &[ViewKind::Abstract]),
    ])?;
    // Its outline is refused for the ends at once, so this test is quick if nothing limits the points.
    let wire = |points: i64| {
        let points = (0..points).map(|index| Point { x: (index + 1) / 2 * 100, y: index / 2 * 100 }).collect();
        Geometry::Path(WirePath { points, width: 20, end: PathEnd::Round })
    };
    for (cell, kind, geometry) in [
        ("ON", ViewKind::Layout, Geometry::Rect(rect(0, 5, 100, 105))),
        ("OFF", ViewKind::Layout, Geometry::Rect(rect(0, 5, 100, 107))),
        ("OFF", ViewKind::Layout, Geometry::Rect(rect(1, 5, 100, 105))),
        ("OFF", ViewKind::Layout, Geometry::Rect(rect(0, 5, 100, 105))),
        ("ROUND", ViewKind::Layout, wire(3)),
        ("LONG", ViewKind::Layout, wire(32_769)),
        ("PINS", ViewKind::Abstract, Geometry::Rect(rect(0, 0, 7, 7))),
    ] {
        design.insert_shape(view_of(&design, cell, kind), LayerId(11), geometry)?;
    }
    let (mut session, package) = bare(&scratch, &design)?;
    let fit = session.add_package(&package)?.ok_or("the project had a package")?;
    let name = |cell: &str| CellName { library: "work".into(), cell: cell.into() };
    assert_eq!(fit.off_grid, [OffGridLayout { name: name("OFF"), shapes: 2 }]);
    let unknown: Vec<_> = fit.grid_unknown.iter().map(|layout| (&layout.name, layout.reason.as_str())).collect();
    let [(round, round_ends), (long, too_long)] = unknown[..] else { return Err(format!("{unknown:?}").into()) };
    assert_eq!((round, long), (&name("ROUND"), &name("LONG")));
    assert!(round_ends.contains("round ends") && too_long.contains("too many points"), "{round_ends} {too_long}");

    let view = view_of(session.database()?, "OFF", ViewKind::Layout);
    let shapes = session.off_grid_shapes(view)?;
    assert_eq!(shapes.len(), 2);
    let base = session.database()?.revision()?;
    session.snap_shapes(view, &shapes, base, Origin::Person)?;
    assert_eq!(session.off_grid_shapes(view)?, []);
    Ok(())
}

fn draw(session: &mut Session, layer: u32) -> Result<ChangeSet> {
    let view = view_of(session.database()?, "TOP", ViewKind::Layout);
    let base = session.database()?.revision()?;
    session.execute(transaction(base, vec![Command::AddShape { view, layer: LayerId(layer), geometry: Geometry::Rect(rect(0, 0, 100, 100)) }]))
}

/// The package is no edit: what was not saved still is not, and undo goes back past it without taking it away.
#[test]
fn unsaved_edits_and_the_history_go_on_when_a_package_is_added() -> TestResult {
    let scratch = Scratch::new()?;
    let (mut session, package) = bare(&scratch, &design_of(&[("work", "TOP", &[ViewKind::Layout])])?)?;
    let dir = session.dir.clone();
    let on_disk = session.database()?.clone();
    draw(&mut session, 11)?;
    draw(&mut session, 12)?;
    session.undo()?.ok_or("nothing to undo")?;
    let (edited, audit, reach) = (session.database()?.clone(), session.audit_log()?, session.undo_reach());
    let events = session.subscribe()?;

    let fit = session.add_package(&package)?.ok_or("the project had a package")?;
    assert_eq!(fit.layers.iter().map(|used| (used.layer.id.0, used.shapes)).collect::<Vec<_>>(), [(11, 1)]);
    assert_eq!((session.database()?, session.audit_log()?, session.undo_reach()), (&edited, audit, reach));
    assert_eq!((session.saved_revision()?, Session::open(&dir)?.database()?), (on_disk.revision()?, &on_disk));
    assert_eq!(events.try_iter().collect::<Vec<_>>(), [Event::PackageAdded { lock: fit.lock.clone() }]);

    // A transaction that was written before is as good as before. All of undo and redo is still there.
    session.redo()?.ok_or("nothing to redo")?;
    assert_eq!((session.undo()?.is_some(), session.undo()?.is_some(), session.undo()?), (true, true, None));
    assert_eq!(session.database()?.view(view_of(&on_disk, "TOP", ViewKind::Layout))?.shapes.len(), 0);
    assert_eq!(session.technology()?.lock, fit.lock);
    let drc = session.run_drc(session.find_layout("work", "TOP")?)?;
    assert_eq!((drc.provenance.revision, &drc.provenance.pdk), (session.database()?.revision()?, &fit.lock));
    session.redo()?.ok_or("nothing to redo")?;
    let saved = session.save()?;
    let reopened = Session::open_with_pdk(&dir, &package)?;
    assert_eq!((reopened.database()?, reopened.summary()?.revision), (session.database()?, saved));
    Ok(())
}

#[test]
fn a_design_that_is_only_saved_or_only_in_the_history_is_compared_too() -> TestResult {
    let scratch = Scratch::new()?;
    let (mut session, package) = bare(&scratch, &design_of(&[("work", "TOP", &[ViewKind::Layout])])?)?;
    let forget = ". Save the project and open it again, which forgets the edits that can be undone and made again";
    // Redo would bring the layer back, and then undo.
    draw(&mut session, 11)?;
    draw(&mut session, 99)?;
    session.undo()?.ok_or("nothing to undo")?;
    draw(&mut session, 12)?;
    assert!(session.compare_package(&package)?.is_some(), "an edit forgets what could be made again");
    draw(&mut session, 99)?;
    session.undo()?.ok_or("nothing to undo")?;
    session.undo()?.ok_or("nothing to undo")?;
    let redo = refused(&mut session, &package)?;
    assert!(redo.contains("does not fit a design that undo or redo can bring back, ") && redo.contains("layer 99 in cell \"TOP\""), "{redo}");
    assert!(redo.ends_with(forget), "{redo}");
    session.redo()?.ok_or("nothing to redo")?;
    session.redo()?.ok_or("nothing to redo")?;
    let base = session.database()?.revision()?;
    let view = view_of(session.database()?, "TOP", ViewKind::Layout);
    let shape = session.database()?.view(view)?.shapes.values().find(|shape| shape.layer == LayerId(99)).ok_or("no shape")?.id;
    let remove = Command::RemoveShape { view, shape };
    let saved_with_the_layer = session.save()?;
    session.execute(transaction(base, vec![remove]))?;

    // The design on the disk still has the layer, and a crash before the next save would leave it with the package.
    let on_disk = refused(&mut session, &package)?;
    assert!(on_disk.contains("does not fit the design that is saved, ") && on_disk.ends_with(". Save the project first"), "{on_disk}");
    assert!(session.save()? > saved_with_the_layer);
    let undo = refused(&mut session, &package)?;
    assert_eq!(undo, redo);
    let mut session = Session::open(&session.dir)?;
    assert!(session.add_package(&package)?.is_some());

    // The names of cells are compared as well.
    let dir = scratch.0.join("named");
    let mut session2 = Session::create(&dir, "Named", None)?;
    session2.execute(transaction(Revision(0), vec![create_library("work")]))?;
    let base = session2.database()?.revision()?;
    session2.create_schematic("work", "NMOS_CORE", base, Origin::Person)?;
    session2.undo()?.ok_or("nothing to undo")?;
    let names = refused(&mut session2, &package)?;
    assert!(names.contains("bring back, ") && names.contains("is the name of the PDK device \"nmos_core\""), "{names}");
    drop(session);
    Ok(())
}

#[test]
fn sessions_from_before_cannot_save_and_late_ones_add_nothing_over_other_work() -> TestResult {
    let scratch = Scratch::new()?;
    let (mut first, package) = bare(&scratch, &design_of(&[("work", "TOP", &[ViewKind::Layout])])?)?;
    let dir = first.dir.clone();
    let (mut second, mut late) = (Session::open(&dir)?, Session::open(&dir)?);
    draw(&mut second, 99)?;
    first.add_package(&package)?;
    let bound = files(&dir)?;
    for _ in 0..2 {
        assert!(matches!(second.save(), Err(Refusal::Conflict { reason, .. }) if reason.contains("technology.lock")));
    }
    // It has no package, says so, and can't get around the comparison.
    assert!(second.technology().is_err());
    assert!(reason(second.add_package(&package)).contains("layer 99"));
    second.undo()?.ok_or("nothing to undo")?;
    assert!(reason(second.add_package(&package)).contains("undo or redo"));
    assert_eq!(files(&dir)?, bound);
    // One whose design fits gets on with the package that is there.
    assert!(late.add_package(&package)?.is_some());
    draw(&mut late, 11)?;
    late.save()?;

    // The other way round, the design that another session has saved was never compared.
    draw(&mut first, 11)?;
    let elsewhere = scratch.0.join("elsewhere");
    let mut mine = Session::create(&elsewhere, "Elsewhere", None)?;
    let mut theirs = Session::open(&elsewhere)?;
    theirs.execute(transaction(Revision(0), vec![create_library("theirs")]))?;
    theirs.save()?;
    let before = files(&elsewhere)?;
    let events = mine.subscribe()?;
    let conflict = mine.add_package(&package);
    assert!(matches!(&conflict, Err(Refusal::Conflict { reason, .. }) if reason.contains("the saved design differs")), "{conflict:?}");
    assert_eq!((files(&elsewhere)?, mine.summary()?.technology, events.try_recv()), (before, None, Err(TryRecvError::Empty)));
    assert!(mine.technology().is_err());
    Ok(())
}

/// The system reports an error before the lock is in place, or after it.
#[test]
fn a_session_follows_an_addition_that_failed() -> TestResult {
    for (failing, added, message) in [
        ("package-checked", false, "; nothing was added. Add the package again once this is solved."),
        (
            "package-added",
            true,
            "; the project has the package all the same, but a power loss can still take it away again. Add it again to make sure.",
        ),
    ] {
        let scratch = Scratch::new()?;
        let (mut session, package) = bare(&scratch, &design_of(&[("work", "TOP", &[ViewKind::Layout])])?)?;
        let dir = session.dir.clone();
        let before = files(&dir)?;
        draw(&mut session, 11)?;
        let events = session.subscribe()?;
        let steps = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&steps);
        let fail = move |step: &str| {
            log.lock().unwrap().push(step.to_owned());
            if step == failing { Err(Refusal::io("test", "disk removed")) } else { Ok(()) }
        };
        let result = during_saves(fail, || session.add_package(&package));
        assert_eq!(result, Err(Refusal::io("storage::add_technology", format!("disk removed{message}"))));
        assert_eq!(steps.lock().unwrap().last().map(String::as_str), Some(failing));
        let lock = pdk::load(&package)?.lock;
        let expected = added.then_some(lock.clone());
        assert_eq!((session.summary()?.technology, storage::read_optional_lock(&dir)?), (expected.clone(), expected));
        assert_eq!(session.technology().is_ok(), added);
        assert_eq!(events.try_iter().collect::<Vec<_>>(), if added { vec![Event::PackageAdded { lock }] } else { vec![] });
        assert!(added || files(&dir)? == before);

        assert_eq!(session.add_package(&package)?.is_none(), added);
        session.save()?;
        assert_eq!(Session::open_with_pdk(&dir, &package)?.database()?, session.database()?);
    }
    Ok(())
}

/// Like a save, the addition first finds out what became of a save that failed. If that one was undone, its design is no
/// longer the saved one, and whoever follows the events has to hear that.
#[test]
fn an_addition_tells_that_a_committed_save_was_undone() -> TestResult {
    let scratch = Scratch::new()?;
    let (mut session, package) = bare(&scratch, &design_of(&[("work", "TOP", &[ViewKind::Layout])])?)?;
    let dir = session.dir.clone();
    let earlier = session.saved_revision()?;
    let events = session.subscribe()?;
    let edited = draw(&mut session, 11)?.revision;
    let is_committed = |step: &str| if step == "committed" { Err(Refusal::io("test", "disk removed")) } else { Ok(()) };
    assert!(during_saves(is_committed, || session.save()).is_err());
    assert_eq!((session.saved_revision()?, events.try_iter().last()), (edited, Some(Event::Saved { revision: edited })));

    // Another program removes the new contents, so that save can only be undone.
    fs::remove_file(dir.join("design.json.siliconcraft-tmp"))?;
    let lock = session.add_package(&package)?.ok_or("the project had a package")?.lock;
    assert_eq!((session.saved_revision()?, Session::open(&dir)?.summary()?.revision), (earlier, earlier));
    assert_eq!(events.try_iter().collect::<Vec<_>>(), [Event::Saved { revision: earlier }, Event::PackageAdded { lock }]);
    assert_eq!(session.save()?, edited);
    assert_eq!(Session::open_with_pdk(&dir, &package)?.database()?, session.database()?);
    Ok(())
}

/// Another program changes a file before a committed save is finished. The project does not open then, so nobody may hear
/// that it holds the earlier design.
#[test]
fn an_addition_does_not_call_a_design_saved_that_may_not_open() -> TestResult {
    let scratch = Scratch::new()?;
    let (mut session, package) = bare(&scratch, &design_of(&[("work", "TOP", &[ViewKind::Layout])])?)?;
    let (dir, earlier) = (session.dir.clone(), session.saved_revision()?);
    let edited = draw(&mut session, 11)?.revision;
    let is_committed = |step: &str| if step == "committed" { Err(Refusal::io("test", "disk removed")) } else { Ok(()) };
    assert!(during_saves(is_committed, || session.save()).is_err());
    let events = session.subscribe()?;

    let target = dir.join("design.json");
    let contents = fs::read(&target)?;
    fs::write(&target, "written by another program")?;
    for _ in 0..2 {
        assert!(matches!(session.add_package(&package), Err(Refusal::Conflict { reason, .. }) if reason.contains("design.json")));
        assert_eq!((session.saved_revision()?, session.summary()?.technology, events.try_recv()), (earlier, None, Err(TryRecvError::Empty)));
    }

    fs::write(&target, contents)?;
    let lock = session.add_package(&package)?.ok_or("the project had a package")?.lock;
    assert_eq!(events.try_iter().collect::<Vec<_>>(), [Event::Saved { revision: edited }, Event::PackageAdded { lock }]);
    assert_eq!(Session::open_with_pdk(&dir, &package)?.database()?, session.database()?);
    Ok(())
}

/// A design by the layer and the kind of view of each shape, and the cell it is in.
type Shapes = Vec<(usize, usize, u32)>;

fn shapes() -> impl Strategy<Value = Shapes> {
    let layer = prop_oneof![8 => 1..7_u32, 4 => 10..16_u32, 2 => 4_000_000_000..4_000_000_007_u32, 1 => any::<u32>()];
    proptest::collection::vec((0..4_usize, 0..6_usize, layer), 0..12)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    /// Against the files as anybody can read them: the numbers in the JSON of each view, by the folder that it is in.
    #[test]
    fn a_package_is_added_exactly_if_it_has_all_layers(shapes in shapes()) {
        let kinds = [ViewKind::Schematic, ViewKind::Symbol, ViewKind::Layout, ViewKind::Abstract, ViewKind::Behavioural, ViewKind::ExtractedNetlist];
        let cells = ["A", "B", "C", "D"];
        let mut design = design_of(&cells.map(|cell| ("work", cell, &kinds[..]))).unwrap();
        for &(cell, kind, layer) in &shapes {
            design.insert_shape(view_of(&design, cells[cell], kinds[kind]), LayerId(layer), Geometry::Rect(rect(0, 0, 5, 5))).unwrap();
        }
        let scratch = Scratch::new().unwrap();
        let (mut session, package) = bare(&scratch, &design).unwrap();

        // Layers 1 to 6 and 10 to 15 are in the package, and five numbers mean something else in a drawing.
        let mut used = BTreeMap::new();
        let mut missing = BTreeSet::new();
        for file in files(&session.dir).unwrap().into_iter().filter_map(|(path, text)| path.extension().is_some_and(|end| end == "json").then_some(text)) {
            let text = String::from_utf8(file).unwrap();
            let is_drawing = ["\"kind\": \"schematic\"", "\"kind\": \"symbol\""].iter().any(|kind| text.contains(kind));
            for layer in text.lines().filter_map(|line| line.trim().strip_prefix("\"layer\": ")) {
                let layer: u32 = layer.trim_end_matches(',').parse().unwrap();
                match layer {
                    1..=6 | 10..=15 => *used.entry(layer).or_insert(0) += 1,
                    4_000_000_001..=4_000_000_005 if is_drawing => {}
                    _ => drop(missing.insert(layer)),
                }
            }
        }
        let counted = used.values().sum::<usize>();
        prop_assert!(counted + missing.len() <= shapes.len());
        if missing.is_empty() {
            let fit = session.add_package(&package).unwrap().unwrap();
            prop_assert_eq!(fit.layers.iter().map(|used| (used.layer.id.0, used.shapes)).collect::<BTreeMap<_, _>>(), used);
            prop_assert_eq!(storage::read_lock(&session.dir).unwrap(), fit.lock);
        } else {
            let reason = refused(&mut session, &package).unwrap();
            let listed: BTreeSet<u32> = reason.split("layer ").skip(1).filter_map(|rest| rest.split(' ').next().unwrap().parse().ok()).collect();
            prop_assert_eq!(listed, missing.into_iter().take(10).collect::<BTreeSet<_>>());
        }
    }
}
