//! Names and pins on layers that belong to a conductor.

use siliconcraft_database::PortDirection;

use super::matches::{Drawing, inverter, inverter_netlist};
use super::*;

fn linked(layer: LayerId, conductor: LayerId, names: &[&str]) -> LinkedNames {
    LinkedNames { layer, conductor, names: names.iter().map(|&name| name.to_owned()).collect() }
}

fn place(layer: LayerId, area: Rect) -> Vec<Place> {
    vec![Place { layer, area }]
}

/// The inverter with a piece of metal on its gate, and all four names on this layer.
fn labelled_on(layer: LayerId) -> Drawing {
    let mut drawing = inverter();
    drawing.shapes.extend([(CONTACT, rect(140, 400, 160, 420)), (METAL1, rect(125, 385, 175, 435))]);
    drawing.labels = vec![(layer, p(300, -150), "VSS"), (layer, p(300, 1030), "VDD"), (layer, p(270, 450), "OUT"), (layer, p(150, 410), "IN")];
    drawing
}

#[test]
fn an_inverter_with_its_names_on_the_text_layer_matches() -> Result<()> {
    let (own, text) = (labelled_on(METAL1).extract()?, labelled_on(METAL1_TEXT).extract()?);
    assert_eq!(text.findings(), []);
    let report = compared(&text, &inverter_netlist('X'), &CompareOptions::default())?;
    let Verdict::Matched(mapping) = &report.verdict else { panic!("{:?}", report.verdict) };
    assert_eq!((mapping.devices.len(), mapping.nets.len()), (2, 4));
    assert_eq!((text.netlist()?, text.devices(), text.bodies()), (own.netlist()?, own.devices(), own.bodies()));
    assert_eq!(compared(&own, &inverter_netlist('X'), &CompareOptions::default())?.verdict, report.verdict);

    // The scope says where the names came from, and nothing else about it changes.
    assert_eq!(text.scope().linked_names, [linked(METAL1_TEXT, METAL1, &["IN", "OUT", "VDD", "VSS"])]);
    let scope = LayoutScope { linked_names: vec![], ..text.scope().clone() };
    assert_eq!((&scope, scope.labels_not_read), (own.scope(), 0));
    Ok(())
}

/// Half of the names on each layer, and one on both. That one does not rest on the text layer.
#[test]
fn names_of_several_layers_are_listed_by_layer() -> Result<()> {
    let mut drawing = labelled_on(METAL1);
    drawing.labels[0].0 = METAL1_TEXT;
    drawing.labels[1].0 = METAL1_PIN;
    drawing.labels.extend([(METAL1_TEXT, p(270, 450), "OUT"), (METAL1_TEXT, p(5000, 5000), "nowhere")]);
    let extraction = drawing.extract()?;
    assert_eq!(extraction.scope().linked_names, [linked(METAL1_PIN, METAL1, &["VDD"]), linked(METAL1_TEXT, METAL1, &["VSS"])]);
    let loose = Problem::LooseLabel { text: "nowhere".into(), conductor: Some(METAL1) };
    assert_eq!(extraction.findings(), [Finding { problem: loose, places: place(METAL1_TEXT, rect(5000, 5000, 5000, 5000)) }]);
    Ok(())
}

/// LVS takes names without regard to case, so this list does as well.
#[test]
fn a_name_from_another_layer_is_listed_once_in_any_spelling() -> Result<()> {
    let shapes = [(METAL1, rect(0, 0, 10, 10)), (METAL1, rect(20, 0, 30, 10))];
    for (labels, expected) in [
        // The metal gives the first name in upper case. The second comes from both layers, and one spelling stands for it.
        (
            &[(METAL1, 1, "OUT"), (METAL1_TEXT, 2, "Out"), (METAL1_TEXT, 21, "in"), (METAL1_TEXT, 22, "In"), (METAL1_PIN, 23, "in")][..],
            vec![linked(METAL1_PIN, METAL1, &["in"]), linked(METAL1_TEXT, METAL1, &["In"])],
        ),
        // The label on the metal is on the other net, so the first one has its name from the text layer.
        (&[(METAL1_TEXT, 1, "a"), (METAL1, 21, "a")], vec![linked(METAL1_TEXT, METAL1, &["a"])]),
        (&[(METAL1_TEXT, 1, "b"), (METAL1_TEXT, 2, "C"), (METAL1_TEXT, 21, "a")], vec![linked(METAL1_TEXT, METAL1, &["a", "b", "C"])]),
        // The metal calls the first net the ground, and only the text layer the second one.
        (&[(METAL1, 1, "gnd"), (METAL1_TEXT, 2, "0"), (METAL1_TEXT, 21, "a")], vec![linked(METAL1_TEXT, METAL1, &["a"])]),
        // A net that is only labelled 0 is no port, so this one is a port because of the text layer.
        (&[(METAL1, 1, "0"), (METAL1_TEXT, 2, "GND"), (METAL1, 21, "a")], vec![linked(METAL1_TEXT, METAL1, &["GND"])]),
        (&[(METAL1_TEXT, 1, "gnd"), (METAL1_TEXT, 2, "0"), (METAL1, 21, "a")], vec![linked(METAL1_TEXT, METAL1, &["0", "gnd"])]),
        // What cannot be a name is a finding, and names no net.
        (&[(METAL1_TEXT, 1, "a b"), (METAL1, 21, "c")], vec![]),
    ] {
        let labels: Vec<_> = labels.iter().map(|&(layer, x, text)| (layer, p(x, 5), text)).collect();
        let (bench, view) = drawn(documented(), &shapes, &labels)?;
        assert_eq!(bench.extract(view)?.scope().linked_names, expected, "{labels:?}");
    }
    Ok(())
}

/// No port is called `0`, so a net that its metal only labels `0` is a port because of `gnd` on the text layer. A
/// comparison can depend on that, so it is listed.
#[test]
fn a_port_gnd_from_the_text_layer_is_listed_beside_a_0_on_the_metal() -> Result<()> {
    // A plate without a device.
    let mut drawing = inverter();
    drawing.shapes.push((METAL1, rect(5000, 5000, 5400, 5400)));
    drawing.labels.push((METAL1, p(5100, 5200), "0"));
    let without = drawing.extract()?;
    drawing.labels.push((METAL1_TEXT, p(5300, 5200), "gnd"));
    let with = drawing.extract()?;
    let ports = |extraction: &Extraction| extraction.partial_netlist().subcircuits[0].ports.clone();
    assert_eq!(
        (ports(&without), ports(&with)),
        (["IN", "OUT", "VDD", "VSS"].map(str::to_owned).to_vec(), ["IN", "OUT", "VDD", "VSS", "gnd"].map(str::to_owned).to_vec())
    );
    let schematic = inverter_netlist('X');
    assert_eq!((matched(&without, &schematic), matched(&with, &schematic)), (true, false));
    assert_eq!((&without.scope().linked_names[..], &with.scope().linked_names[..]), (&[][..], &[linked(METAL1_TEXT, METAL1, &["gnd"])][..]));
    Ok(())
}

#[test]
fn a_text_label_one_nanometre_off_its_metal_makes_the_result_incomplete() -> Result<()> {
    let mut drawing = labelled_on(METAL1_TEXT);
    // The metal on the gate ends at x = 175.
    drawing.labels[3].1 = p(175, 410);
    assert_eq!(drawing.extract()?.findings(), []);
    drawing.labels[3].1 = p(176, 410);
    let extraction = drawing.extract()?;
    let problem = Problem::LooseLabel { text: "IN".into(), conductor: Some(METAL1) };
    assert_eq!(extraction.findings(), [Finding { problem, places: place(METAL1_TEXT, rect(176, 410, 176, 410)) }]);
    assert_eq!(
        (extraction.scope().labels_not_read, &extraction.scope().linked_names[..]),
        (0, &[linked(METAL1_TEXT, METAL1, &["OUT", "VDD", "VSS"])][..])
    );
    let report = compared(&extraction, &inverter_netlist('X'), &CompareOptions::default())?;
    assert!(matches!(report.verdict, Verdict::Incomplete { findings: 1, .. }), "{:?}", report.verdict);
    Ok(())
}

#[test]
fn shorts_and_repeated_names_have_their_places_on_the_layers_of_the_labels() -> Result<()> {
    let shapes = [(METAL1, rect(0, 0, 10, 10)), (METAL1, rect(20, 0, 30, 10))];
    let labels = [(METAL1, p(1, 1), "a"), (METAL1_TEXT, p(9, 9), "b"), (METAL1_PIN, p(25, 5), "B")];
    let (bench, view) = drawn(documented(), &shapes, &labels)?;
    let at = |layer, x, y| Place { layer, area: rect(x, y, x, y) };
    assert_eq!(
        bench.extract(view)?.findings(),
        [
            Finding {
                problem: Problem::Short { net: 0, names: vec!["a".into(), "b".into()] },
                places: vec![at(METAL1, 1, 1), at(METAL1_TEXT, 9, 9)]
            },
            Finding {
                problem: Problem::NameOnSeveralNets { name: "B".into(), nets: vec![0, 1] },
                places: vec![at(METAL1_TEXT, 9, 9), at(METAL1_PIN, 25, 5)]
            },
        ]
    );
    Ok(())
}

/// The pin is 40 by 10 and its metal 30 by 10, twice in an array that is turned by a quarter.
#[test]
fn a_pin_off_its_metal_is_a_finding_in_top_coordinates() -> Result<()> {
    let mut bench = Bench::new()?;
    let (cell, inner) = bench.cell("inner")?;
    bench.draw(inner, &[(METAL1, rect(0, 0, 30, 10)), (METAL1_PIN, rect(0, 0, 40, 10)), (METAL1_TEXT, rect(5, 5, 5, 9))])?;
    let (_, view) = bench.cell("top")?;
    let turned = Transform { rotation: Rotation::R90, offset: p(1000, 0), ..Transform::default() };
    let array = ArraySpec { columns: 2, rows: 1, column_pitch: p(0, 500), row_pitch: p(0, 0) };
    bench.database.place_array_instance(view, cell, "inner", turned, array)?;
    let cut = bench.draw(view, &[(CONTACT, rect(0, 0, 5, 5))])?;
    assert_eq!(cut.len(), 1);
    let extraction = bench.extract(view)?;
    let at = |problem: Problem, layer, area| Finding { problem, places: place(layer, area) };
    let pin = |y| Problem::UncoveredPin { conductor: METAL1, gap: p(990, y) };
    assert_eq!(
        extraction.findings(),
        [
            at(Problem::DanglingCut, CONTACT, rect(0, 0, 5, 5)),
            at(Problem::WithoutArea, METAL1_TEXT, rect(991, 5, 995, 5)),
            at(Problem::WithoutArea, METAL1_TEXT, rect(991, 505, 995, 505)),
            at(pin(30), METAL1_PIN, rect(990, 0, 1000, 40)),
            at(pin(530), METAL1_PIN, rect(990, 500, 1000, 540)),
        ]
    );
    assert!(extraction.netlist().is_err());
    Ok(())
}

/// Its shapes were compared with the metal, so it is not a layer that took no part.
#[test]
fn a_covered_pin_is_neither_a_finding_nor_unread() -> Result<()> {
    let mut drawing = labelled_on(METAL1_TEXT);
    let without = drawing.extract()?;
    drawing.shapes.extend([(METAL1_PIN, rect(125, 385, 175, 435)), (METAL1_TEXT, rect(0, -200, 900, -100))]);
    let extraction = drawing.extract()?;
    assert_eq!((extraction.findings(), extraction.scope()), (&[][..], without.scope()));
    assert_eq!(extraction.netlist()?, without.netlist()?);
    assert_eq!(extraction.scope().unread_layers, []);

    let silent = package(|file, text| if file == "layers.toml" { text.replace("\nconductor = 11", "") } else { text.to_owned() })?;
    let (bench, view) = drawn(silent, &drawing.shapes, &drawing.labels)?;
    let unread = bench.extract(view)?;
    assert_eq!(unread.scope().unread_layers, [METAL1_PIN, METAL1_TEXT]);
    assert_eq!((unread.scope().labels_not_read, &unread.scope().linked_names[..]), (4, &[][..]));
    Ok(())
}

#[test]
fn ports_of_the_view_find_their_nets_through_text_labels() -> Result<()> {
    let drawing = labelled_on(METAL1_TEXT);
    let (mut bench, view) = drawn(documented(), &drawing.shapes, &drawing.labels)?;
    let net = bench.database.create_net(view, "intended")?;
    for name in ["vdd", "OUT", "IN", "VSS"] {
        bench.database.create_port(view, name, net, PortDirection::InOut)?;
    }
    let extraction = bench.extract(view)?;
    assert_eq!((extraction.findings(), extraction.scope().ports), (&[][..], PortSource::ViewPorts));
    assert_eq!(extraction.netlist()?.subcircuits[0].ports, ["VDD", "OUT", "IN", "VSS"]);
    assert!(matched(&extraction, &inverter_netlist('X')));
    Ok(())
}

/// Diffusion that a label names is connected to something, whichever layer the label is on.
#[test]
fn a_tap_whose_only_label_is_on_a_text_layer_counts() -> Result<()> {
    let on_active = package(|file, text| if file == "layers.toml" { text.replace("conductor = 11", "conductor = 1") } else { text.to_owned() })?;
    let moved = |keep: &str| -> Vec<_> {
        NMOS_LABELS.iter().map(|&(layer, at, text)| (if layer == ACTIVE && text != keep { METAL1_TEXT } else { layer }, at, text)).collect()
    };
    let (bench, view) = drawn(on_active, &NMOS, &moved(""))?;
    let (extraction, expected) = (bench.extract(view)?, base()?);
    assert_eq!((extraction.findings(), extraction.bodies()), (&[][..], expected.bodies()));
    assert_eq!((extraction.bodies()[0].taps, extraction.netlist()?), (1, expected.netlist()?));
    assert_eq!(extraction.scope().linked_names, [linked(METAL1_TEXT, ACTIVE, &["B", "D", "S"])]);

    // Linked to metal, the three name nothing, and the tap is no more connected than fill.
    let (bench, view) = drawn(documented(), &NMOS, &moved("S"))?;
    let extraction = bench.extract(view)?;
    let loose = |text: &str| Problem::LooseLabel { text: text.into(), conductor: Some(METAL1) };
    assert_eq!(problems(&extraction), [Problem::BodyWithoutTap { body: 0 }, loose("D"), loose("B")]);
    assert_eq!(extraction.scope().idle_diffusion, 1);
    Ok(())
}

#[test]
fn text_labels_in_placed_cells_name_nothing_and_are_not_listed() -> Result<()> {
    let mut bench = Bench::new()?;
    let (cell, inner) = bench.cell("inner")?;
    bench.draw(inner, &[(METAL1, rect(0, 0, 10, 10))])?;
    bench.label(inner, METAL1_TEXT, p(5, 5), "local")?;
    bench.label(inner, METAL1_TEXT, p(50, 5), "lost")?;
    let (_, view) = bench.cell("top")?;
    bench.database.place_instance(view, cell, "inner", Transform::default())?;
    let extraction = bench.extract(view)?;
    assert_eq!((extraction.findings(), extraction.net("local")), (&[][..], None));
    assert_eq!((extraction.scope().labels_not_read, &extraction.scope().linked_names[..]), (0, &[][..]));
    Ok(())
}
