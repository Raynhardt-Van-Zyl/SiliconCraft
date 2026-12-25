//! Transistors that `siliconcraft-pcell` draws, in every orientation, in arrays and spread over cells.

use proptest::prelude::*;
use proptest::test_runner::TestCaseResult;
use siliconcraft_pcell::{GeneratedCell, MosParams, guard_ring, nmos, pmos};

use super::*;

const TAP_CUT: LayerId = LayerId(26);

/// The documented package, whose NMOS tap has active and contacts of its own.
fn separate_tap() -> Technology {
    static LOADED: OnceLock<Technology> = OnceLock::new();
    let layer = |id: LayerId, name: &str, conducting: bool| {
        format!(
            "\n[[layers]]\nid = {0}\nname = \"{name}\"\ngds_layer = {0}\ngds_datatype = 0\npurpose = \"drawing\"\nconducting = {conducting}\n",
            id.0
        )
    };
    let one = |id: &str, kind: &str, value: &str| format!("\n[[rules]]\nid = \"tap.{id}\"\nkind = \"{kind}\"\n{value}\n");
    let edit = |name: &str, text: &str| match name {
        "layers.toml" => format!("{text}{}{}", layer(TAP, "tap", true), layer(TAP_CUT, "tap_cut", false)),
        "vias.toml" => format!("{text}\n[[vias]]\nname = \"tap_contact\"\nbottom = 20\ncut = 26\ntop = 11\ncut_size_nm = 50\ncut_spacing_nm = 60\n"),
        "rules.toml" => {
            let rules = [
                one("width", "min_width", "layer = 20\nwidth_nm = 100"),
                one("space", "min_spacing", "layer = 20\nspacing_nm = 120"),
                one("active_space", "min_spacing", "layer = 20\nother = 1\nspacing_nm = 120"),
                one("gate_space", "min_spacing", "layer = 20\nother = 2\nspacing_nm = 40"),
                one("nplus_space", "min_spacing", "layer = 20\nother = 3\nspacing_nm = 60"),
                one("in_pplus", "min_enclosure", "inner = 20\nouter = 4\nenclosure_nm = 30"),
                one("cut_in_tap", "min_enclosure", "inner = 26\nouter = 20\nenclosure_nm = 20"),
                one("cut_in_metal1", "min_enclosure", "inner = 26\nouter = 11\nenclosure_nm = 10"),
            ];
            format!("{text}{}", rules.concat())
        }
        "devices.toml" => text.replacen("active = 1\nimplant = 4\nvia = \"active_contact\"", "active = 20\nimplant = 4\nvia = \"tap_contact\"", 1),
        _ => text.to_owned(),
    };
    LOADED.get_or_init(|| package(edit).unwrap()).clone()
}

fn params(device: &str, finger_width: Coord, length: Coord, fingers: u32, multiplier: u32, bulk_contact: bool) -> MosParams {
    MosParams { device: device.into(), finger_width, length, fingers, multiplier, bulk_contact }
}

fn generate(technology: &Technology, params: &MosParams) -> Result<GeneratedCell> {
    if params.device == "pmos_low_vt" { pmos(technology, params) } else { nmos(technology, params) }
}

/// The middle of a pin's piece for one copy.
fn pin(cell: &GeneratedCell, terminal: usize, copy: usize) -> (LayerId, Point) {
    let island = &cell.pins[terminal].islands[copy];
    let Rect { min, max } = island.area;
    (island.layer, p(min.x + (max.x - min.x) / 2, min.y + (max.y - min.y) / 2))
}

/// A cell with the shapes, a wire over the taps of all copies, and labels for its pins.
fn define(bench: &mut Bench, name: &str, cell: &GeneratedCell) -> Result<(CellId, ViewId)> {
    let (id, view) = bench.cell(name)?;
    for (layer, geometry) in &cell.shapes {
        bench.database.insert_shape(view, *layer, geometry.clone())?;
    }
    let around = |a: Rect, b: Rect| rect(a.min.x.min(b.min.x), a.min.y.min(b.min.y), a.max.x.max(b.max.x), a.max.y.max(b.max.y));
    if let Some(taps) = cell.pins[3].islands.iter().map(|island| island.area).reduce(around) {
        bench.draw(view, &[(METAL1, taps)])?;
    }
    Ok((id, view))
}

/// Label the pins of a cell that is placed by `to_top`, with `mark` in every name.
fn label_pins(bench: &mut Bench, view: ViewId, cell: &GeneratedCell, to_top: &Transform, mark: &str) -> Result<()> {
    for (terminal, name) in ["d", "g", "s"].into_iter().enumerate() {
        for copy in 0..cell.pins[terminal].islands.len() {
            let (layer, at) = pin(cell, terminal, copy);
            bench.label(view, layer, to_top.apply(at)?, &format!("{name}{copy}{mark}"))?;
        }
    }
    if !cell.pins[3].islands.is_empty() {
        let (layer, at) = pin(cell, 3, 0);
        bench.label(view, layer, to_top.apply(at)?, &format!("b{mark}"))?;
    }
    Ok(())
}

/// The devices as they were asked for: one line for each finger, joined as the generator joins them.
fn schematic(params: &MosParams, marks: &[String]) -> String {
    let MosParams { finger_width, length, fingers, multiplier, .. } = params;
    let (letter, model) = if params.device == "pmos_low_vt" { ("X", "pmos_low_vt") } else { ("M", "nmos_core_model") };
    let (mut lines, mut ports) = (String::new(), String::new());
    for (at, mark) in marks.iter().enumerate() {
        for copy in 0..*multiplier {
            ports += &format!(" d{copy}{mark} g{copy}{mark} s{copy}{mark}");
            for finger in 0..*fingers {
                lines += &format!(
                    "{letter}{at}_{copy}_{finger} d{copy}{mark} g{copy}{mark} s{copy}{mark} b{mark} {model} w={finger_width}n l={length}n\n"
                );
            }
        }
        ports += &format!(" b{mark}");
    }
    format!("fingers as drawn\n.subckt fet{ports}\n{lines}.ends\n")
}

const TURNS: [Rotation; 4] = [Rotation::R0, Rotation::R90, Rotation::R180, Rotation::R270];

pub(super) fn orientations() -> impl Iterator<Item = Transform> {
    TURNS.into_iter().flat_map(|rotation| [false, true].map(|mirror_x| Transform { mirror_x, rotation, offset: p(12_345, -6_789) }))
}

#[test]
fn the_text_of_two_generated_transistors() -> Result<()> {
    let run = |params: &MosParams| {
        let mut bench = Bench::new()?;
        let cell = generate(&bench.technology, params)?;
        let (_, view) = define(&mut bench, "fet", &cell)?;
        label_pins(&mut bench, view, &cell, &Transform::default(), "")?;
        bench.extract(view)
    };
    let extraction = run(&params("nmos_core", 300, 100, 1, 1, true))?;
    assert_eq!(lines(&extraction), ["M_0_0 d0 g0 s0 b nmos_core_model w=300n l=100n"]);
    assert_eq!((extraction.findings(), extraction.bodies()[0].taps), (&[][..], 1));
    let extraction = run(&params("pmos_low_vt", 300, 150, 1, 1, true))?;
    assert_eq!(lines(&extraction), ["XM_0_0 d0 g0 s0 b pmos_low_vt w=300n l=150n"]);
    assert_eq!((extraction.findings(), extraction.bodies()[1].net.as_str()), (&[][..], "b"));

    // An implant that ends inside the drain, as in the definitions.
    let mut bench = Bench::new()?;
    let cell = generate(&bench.technology, &params("nmos_core", 300, 100, 1, 1, false))?;
    let (_, view) = bench.cell("cut short")?;
    for (layer, geometry) in &cell.shapes {
        let mut area = geometry.bounding_box()?;
        if *layer == NPLUS {
            area.max.x = 200;
        }
        bench.draw(view, &[(*layer, area)])?;
    }
    assert_eq!(problems(&bench.extract(view)?)[0], Problem::PartlyCovered { by: vec![NPLUS] });
    Ok(())
}

/// Two fingers share their middle diffusion, and stay two devices until they are merged.
#[test]
fn fingers_are_separate_devices() -> Result<()> {
    let mut bench = Bench::new()?;
    let cell = generate(&bench.technology, &params("nmos_core", 300, 100, 2, 1, true))?;
    let (_, view) = define(&mut bench, "fet", &cell)?;
    label_pins(&mut bench, view, &cell, &Transform::default(), "")?;
    let extraction = bench.extract(view)?;
    let names: Vec<_> = extraction.devices().iter().map(|device| device.name.as_str()).collect();
    let [first, second] = names[..] else { panic!("{names:?}") };
    assert_eq!((first, second.starts_with("M_") && second.ends_with("_0")), ("M_0_0", true));
    let terminals: Vec<_> = lines(&extraction).iter().map(|line| line.split(' ').skip(1).take(3).collect::<Vec<_>>().join(" ")).collect();
    assert_eq!(terminals, ["d0 g0 s0", "s0 g0 d0"], "the source is the end at the lower coordinate");

    use crate::ParallelTransistors::{AddMultipliers, AddWidths, Keep};
    let circuit = |device: &str| format!("t\n.subckt fet d0 g0 s0 b\nM1 d0 g0 s0 b nmos_core_model {device}\n.ends\n");
    for (device, matching) in [
        ("w=300n l=100n m=2", vec![AddMultipliers, AddWidths]),
        ("w=0.6u l=100n", vec![AddWidths]),
        ("w=300n l=100n nf=2", vec![]),
        ("w=600n l=100n nf=2", vec![]),
        ("w=300n l=100n", vec![]),
    ] {
        for parallel_transistors in [Keep, AddMultipliers, AddWidths] {
            let reduction = crate::Reduction { parallel_transistors, ..crate::Reduction::default() };
            let options = CompareOptions { reduction, ..CompareOptions::default() };
            let report = compared(&extraction, &circuit(device), &options)?;
            assert_eq!(report.matched(), matching.contains(&parallel_transistors), "{device} {parallel_transistors:?}: {:?}", report.verdict);
            names_lead_back(&extraction, &report);
        }
    }
    Ok(())
}

#[test]
fn a_guard_ring_is_the_tap_of_what_it_surrounds() -> Result<()> {
    for (device, body) in [("nmos_core", 0), ("pmos_low_vt", 1)] {
        let mut bench = Bench::new()?;
        let cell = generate(&bench.technology, &params(device, 300, 150, 2, 2, false))?;
        let ring = guard_ring(&bench.technology, device, cell.bounding_box()?, 150)?;
        let (_, view) = define(&mut bench, "fet", &cell)?;
        for (layer, geometry) in &ring.shapes {
            bench.database.insert_shape(view, *layer, geometry.clone())?;
        }
        label_pins(&mut bench, view, &cell, &Transform::default(), "")?;
        let without = bench.extract(view)?;
        let area = ring.pins[0].islands[0].area;
        bench.label(view, ring.pins[0].islands[0].layer, area.min, "b")?;
        let extraction = bench.extract(view)?;
        assert_eq!(extraction.findings(), [], "{device}");
        assert_eq!((extraction.bodies()[body].taps, extraction.bodies()[body].devices), (1, 4));
        assert!(matched(&extraction, &schematic(&params(device, 300, 150, 2, 2, true), &[String::new()])));
        // The ring has contacts, so it is connected with or without a name.
        assert_eq!((without.findings(), without.bodies()[body].taps), (&[][..], 1));
    }
    Ok(())
}

fn valid_params() -> impl Strategy<Value = (bool, MosParams)> {
    let sizes = (0i64..12, 0i64..12, 1u32..=5, 1u32..=3, any::<bool>());
    (any::<bool>(), any::<bool>(), sizes).prop_map(|(own_tap, is_pmos, (width, length, fingers, multiplier, tap))| {
        let (device, width, length) =
            if is_pmos { ("pmos_low_vt", 300 + 35 * width, 150 + 25 * length) } else { ("nmos_core", 200 + 45 * width, 100 + 35 * length) };
        (own_tap, params(device, width, length, fingers, multiplier, tap))
    })
}

fn check(technology: Technology, params: &MosParams, to_top: Transform) -> TestCaseResult {
    let mut bench = Bench::on(technology)?;
    let cell = generate(&bench.technology, params)?;
    let (id, _) = define(&mut bench, "fet", &cell)?;
    let (_, view) = bench.cell("top")?;
    bench.database.place_instance(view, id, "fet", to_top)?;
    label_pins(&mut bench, view, &cell, &to_top, "")?;
    let extraction = bench.extract(view)?;
    let count = (params.fingers * params.multiplier) as usize;
    let sizes: Vec<_> = extraction.devices().iter().map(|device| (device.width, device.length)).collect();
    prop_assert_eq!(sizes, vec![(params.finger_width as u64, params.length as u64); count]);
    let body = usize::from(params.device == "pmos_low_vt");
    let schematic = schematic(params, &[String::new()]);
    if params.bulk_contact {
        prop_assert_eq!(extraction.findings(), &[]);
        prop_assert!(matched(&extraction, &schematic));
        prop_assert_eq!(extraction.bodies()[body].devices, count);
    } else {
        // Only the tap is missing, and that is never a match. The copies of a PMOS device have a well each.
        let bodies: Vec<_> = (0..extraction.bodies().len()).filter(|&body| extraction.bodies()[body].devices > 0).collect();
        prop_assert_eq!(problems(&extraction), bodies.iter().map(|&body| Problem::BodyWithoutTap { body }).collect::<Vec<_>>());
        prop_assert!(!matched(&extraction, &schematic));
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(96))]

    #[test]
    fn generated_transistors_are_extracted_as_they_were_asked_for((own_tap, params) in valid_params(), orientation in 0usize..8) {
        let technology = if own_tap { separate_tap() } else { documented() };
        let to_top = orientations().nth(orientation).unwrap_or_default();
        check(technology, &params, to_top)?;
    }
}

#[test]
fn every_orientation_gives_the_same_transistors() -> TestResult {
    for to_top in orientations() {
        for params in [params("nmos_core", 300, 100, 3, 2, true), params("pmos_low_vt", 400, 150, 2, 1, true)] {
            check(documented(), &params, to_top).map_err(|error| format!("{to_top:?}: {error}"))?;
        }
    }
    Ok(())
}

#[test]
fn arrays_have_a_transistor_for_each_element() -> Result<()> {
    for params in [params("nmos_core", 300, 100, 2, 1, false), params("pmos_low_vt", 300, 150, 1, 1, true)] {
        for (column_pitch, row_pitch) in [(p(3000, 0), p(0, 4000)), (p(-3000, 0), p(0, -4000)), (p(0, 4000), p(3000, 500))] {
            let mut bench = Bench::new()?;
            let cell = generate(&bench.technology, &params)?;
            let (id, _) = define(&mut bench, "fet", &cell)?;
            let (_, view) = bench.cell("top")?;
            let array = ArraySpec { columns: 3, rows: 2, column_pitch, row_pitch };
            bench.database.place_array_instance(view, id, "fets", Transform::default(), array)?;
            let mut marks = Vec::new();
            for (column, row) in (0..3).flat_map(|column| [(column, 0), (column, 1)]) {
                let offset = p(column * column_pitch.x + row * row_pitch.x, column * column_pitch.y + row * row_pitch.y);
                marks.push(format!("_{column}{row}"));
                label_pins(&mut bench, view, &cell, &Transform { offset, ..Transform::default() }, &marks[marks.len() - 1])?;
            }
            let mut schematic = schematic(&params, &marks);
            if !params.bulk_contact {
                // One tap serves the substrate of all of them.
                bench.draw(view, &[(ACTIVE, rect(50_000, 0, 50_100, 100)), (PPLUS, rect(50_000, 0, 50_100, 100))])?;
                bench.label(view, ACTIVE, p(50_050, 50), "bulk")?;
                marks.iter().for_each(|mark| schematic = schematic.replace(&format!(" b{mark}"), " bulk"));
                schematic = schematic.replacen(" bulk", "", marks.len() - 1);
            }
            let extraction = bench.extract(view)?;
            assert_eq!((extraction.findings(), extraction.devices().len()), (&[][..], 6 * params.fingers as usize));
            assert!(matched(&extraction, &schematic), "{schematic}");
            // Every element has the devices of the cell, moved.
            let origin = Rect { min: p(0, 0), max: p(params.length, params.finger_width) };
            for (column, row) in (0..3).flat_map(|column| [(column, 0), (column, 1)]) {
                let (x, y) = (column * column_pitch.x + row * row_pitch.x, column * column_pitch.y + row * row_pitch.y);
                let moved = rect(origin.min.x + x, origin.min.y + y, origin.max.x + x, origin.max.y + y);
                assert_eq!(extraction.devices().iter().filter(|device| device.channel == moved).count(), 1);
            }
        }
    }
    Ok(())
}

/// The cell with every shape in a cell of its own, some of them turned around.
#[test]
fn a_transistor_spread_over_cells_is_the_same_transistor() -> Result<()> {
    for params in [params("nmos_core", 300, 100, 3, 2, true), params("nmos_core", 300, 100, 1, 1, false), params("pmos_low_vt", 300, 150, 2, 1, true)]
    {
        let mut bench = Bench::new()?;
        let cell = generate(&bench.technology, &params)?;
        let (_, flat) = define(&mut bench, "flat", &cell)?;
        let (_, spread) = bench.cell("spread")?;
        for view in [flat, spread] {
            label_pins(&mut bench, view, &cell, &Transform::default(), "")?;
        }
        let shapes: Vec<_> = bench.database.view(flat)?.shapes.values().map(|shape| (shape.layer, shape.geometry.clone())).collect();
        for (index, (layer, geometry)) in shapes.into_iter().filter(|(_, geometry)| !matches!(geometry, Geometry::Label { .. })).enumerate() {
            let area = geometry.bounding_box()?;
            let offset = p(1000 * index as Coord, -77);
            // Half a turn is its own inverse.
            let (inner, to_top) = if index % 2 == 0 {
                (
                    rect(area.min.x - offset.x, area.min.y - offset.y, area.max.x - offset.x, area.max.y - offset.y),
                    Transform { offset, ..Transform::default() },
                )
            } else {
                (
                    rect(offset.x - area.max.x, offset.y - area.max.y, offset.x - area.min.x, offset.y - area.min.y),
                    Transform { rotation: Rotation::R180, offset, ..Transform::default() },
                )
            };
            let (part, view) = bench.cell(&format!("part{index}"))?;
            bench.draw(view, &[(layer, inner)])?;
            bench.database.place_instance(spread, part, &format!("part{index}"), to_top)?;
        }
        let [flat, spread] = [bench.extract(flat)?, bench.extract(spread)?];
        assert_eq!(spread.devices(), flat.devices());
        assert_eq!(spread.findings(), flat.findings());
        assert_eq!(spread.bodies(), flat.bodies());
        if params.bulk_contact {
            let report = compare_layout(&spread, Source { netlist: flat.netlist()?, top: flat.top() }, &CompareOptions::default())?;
            assert!(report.matched(), "{:?}", report.verdict);
        }
    }
    Ok(())
}

#[test]
fn a_parent_can_make_and_break_the_transistors_of_a_child() -> Result<()> {
    let run = |inside: &[usize], over: &[(LayerId, Rect)]| {
        let mut bench = Bench::new()?;
        let (child, child_view) = bench.cell("child")?;
        let (_, view) = bench.cell("top")?;
        for (at, shape) in NMOS.iter().enumerate() {
            bench.draw(if inside.contains(&at) { child_view } else { view }, &[*shape])?;
        }
        bench.database.place_instance(view, child, "child", Transform::default())?;
        bench.draw(view, over)?;
        for (layer, at, text) in NMOS_LABELS {
            bench.label(view, layer, at, text)?;
        }
        bench.extract(view)
    };
    let expected = base()?;
    // The gate over a child's active, and the implant over a child's gate and active.
    for inside in [vec![0], vec![0, 1], vec![1, 2], vec![0, 1, 2, 3, 4]] {
        let extraction = run(&inside, &[])?;
        assert_eq!((extraction.devices(), extraction.findings()), (expected.devices(), &[][..]), "{inside:?}");
        assert!(matched(&extraction, NMOS_NETLIST));
    }
    let extraction = run(&[0, 1, 2], &[(PPLUS, rect(250, 0, 400, 400))])?;
    assert_eq!(problems(&extraction), [Problem::PartlyCovered { by: vec![PPLUS] }]);
    let extraction = run(&[0, 1, 2], &[(GATE, rect(100, 100, 350, 120))])?;
    assert_eq!(problems(&extraction)[0], Problem::ChannelNotRectangle);
    Ok(())
}

/// Gates that belong to no transistor, as beside a real one for even etching.
#[test]
fn dummy_gates_are_told_from_transistors_by_what_they_cover() -> Result<()> {
    let run = |gate: Rect, active: Rect| {
        let shapes = nmos_with(&[(0, active), (2, rect(-300, -30, 700, 270))], &[(GATE, gate)]);
        let (bench, view) = drawn(documented(), &shapes, &NMOS_LABELS)?;
        bench.extract(view)
    };
    let active = rect(0, 0, 300, 240);
    // Beside the active, and touching its edge.
    for gate in [rect(400, -20, 500, 260), rect(300, -20, 400, 260)] {
        let extraction = run(gate, active)?;
        assert_eq!((extraction.findings(), matched(&extraction, NMOS_NETLIST)), (&[][..], true));
    }
    // Over the end of the active, where diffusion is on one side only.
    let extraction = run(rect(280, -20, 380, 260), active)?;
    assert_eq!(problems(&extraction), [Problem::ChannelSides { full: 1, partial: 0 }]);
    assert!(!matched(&extraction, NMOS_NETLIST));
    // With diffusion on both sides it is a transistor, which the schematic needs as well.
    let extraction = run(rect(400, -20, 500, 260), rect(0, 0, 600, 240))?;
    assert_eq!((extraction.findings(), extraction.devices().len()), (&[][..], 2));
    assert!(!matched(&extraction, NMOS_NETLIST));
    Ok(())
}
