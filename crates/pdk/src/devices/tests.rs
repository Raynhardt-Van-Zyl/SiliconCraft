use proptest::prelude::*;

use super::*;
use crate::GdsLayer;

const WHAT: &str = "device test";

const LAYERS: [(u32, &str, LayerPurpose); 15] = [
    (1, "active", LayerPurpose::Drawing),
    (2, "gate", LayerPurpose::Drawing),
    (3, "nplus", LayerPurpose::Drawing),
    (4, "pplus", LayerPurpose::Drawing),
    (5, "nwell", LayerPurpose::Drawing),
    (6, "thick_oxide", LayerPurpose::Drawing),
    (7, "low_vt", LayerPurpose::Marker),
    (8, "contact", LayerPurpose::Drawing),
    (9, "metal1", LayerPurpose::Drawing),
    (10, "tap", LayerPurpose::Drawing),
    (11, "metal1_pin", LayerPurpose::Pin),
    (12, "text", LayerPurpose::Label),
    (13, "keepout", LayerPurpose::Blockage),
    (14, "dummy", LayerPurpose::Fill),
    (15, "pwell", LayerPurpose::Drawing),
];

const NMOS: &str = r#"
[[devices]]
name = "nmos_thick"
kind = "nmos"
spice_model = "nmos_thick_model"
spice_definition = "subcircuit"
terminals = ["D", "gate", "s", "bulk"]
parameters = ["w", "l", "nf", "m"]

[devices.layout]
active = 1
gate = 2
implant = 3
well = 15
markers = [7, 6]
source_drain_via = "active_contact"
gate_via = "gate_contact"
min_width_nm = 200
max_width_nm = 10000
min_length_nm = 100
max_length_nm = 5000

[devices.layout.bulk_tap]
active = 1
implant = 4
via = "active_contact"
"#;

const PMOS: &str = r#"
[[devices]]
name = "pmos_core"
kind = "pmos"
spice_model = "pmos_core_model"
spice_definition = "model"
terminals = ["d", "g", "s", "b"]
parameters = []

[devices.layout]
active = 1
gate = 2
well = 5
source_drain_via = "active_contact"
gate_via = "gate_contact"
min_width_nm = 5
min_length_nm = 5
"#;

fn layers() -> Vec<LayerDef> {
    let layer = |(id, name, purpose): (u32, &str, LayerPurpose)| LayerDef {
        id: LayerId(id),
        name: name.to_owned(),
        gds: GdsLayer { layer: 0, datatype: 0 },
        purpose,
        conducting: true,
        conductor: None,
    };
    LAYERS.map(layer).into()
}

fn vias() -> Vec<ViaDef> {
    [("active_contact", 1), ("gate_contact", 2), ("tap_contact", 10)]
        .map(|(name, bottom)| ViaDef {
            name: name.to_owned(),
            bottom: LayerId(bottom),
            cut: LayerId(8),
            top: LayerId(9),
            cut_size: 50,
            cut_spacing: 50,
        })
        .into()
}

fn parse(text: &str) -> Result<Vec<DeviceDef>> {
    parse_devices(WHAT, text, 5, &layers(), &vias())
}

/// A device without a layout.
fn plain(name: &str, kind: &str, terminals: &str) -> String {
    let model = format!("{name}_model");
    format!(
        "[[devices]]\nname = {name:?}\nkind = {kind:?}\nspice_model = {model:?}\nspice_definition = \"model\"\nterminals = {terminals}\nparameters = []\n"
    )
}

fn assert_invalid(text: &str, expected: &[&str]) {
    let result = parse(text);
    assert!(
        matches!(&result, Err(Refusal::Invalid { what: WHAT, reason }) if reason.starts_with("devices.toml: ") && expected.iter().all(|part| reason.contains(part))),
        "expected an invalid declaration containing {expected:?}, got {result:?}"
    );
}

fn assert_unsupported(text: &str, expected: &[&str]) {
    let result = parse(text);
    assert!(
        matches!(&result, Err(Refusal::Unsupported { what: WHAT, reason }) if reason.starts_with("devices.toml: ") && expected.iter().all(|part| reason.contains(part))),
        "expected an unsupported declaration containing {expected:?}, got {result:?}"
    );
}

#[test]
fn reads_devices_in_authored_order_with_every_field() -> Result<()> {
    let devices = parse(&format!("{PMOS}{NMOS}"))?;
    let strings = |names: &[&str]| names.iter().map(|&name| name.to_owned()).collect::<Vec<_>>();
    let pmos = DeviceDef {
        name: "pmos_core".into(),
        kind: DeviceKind::Pmos,
        spice_model: "pmos_core_model".into(),
        spice_definition: SpiceDefinition::Model,
        terminals: strings(&["d", "g", "s", "b"]),
        parameters: Vec::new(),
        optional_parameters: Vec::new(),
        finger_count: None,
        layout: Some(MosLayout {
            active: LayerId(1),
            gate: LayerId(2),
            implant: None,
            well: Some(LayerId(5)),
            markers: Vec::new(),
            source_drain_via: "active_contact".into(),
            gate_via: "gate_contact".into(),
            bulk_tap: None,
            width: SizeLimits { min: 5, max: None },
            length: SizeLimits { min: 5, max: None },
        }),
    };
    let nmos = DeviceDef {
        name: "nmos_thick".into(),
        kind: DeviceKind::Nmos,
        spice_model: "nmos_thick_model".into(),
        spice_definition: SpiceDefinition::Subcircuit,
        terminals: strings(&["D", "gate", "s", "bulk"]),
        parameters: strings(&["w", "l", "nf", "m"]),
        optional_parameters: Vec::new(),
        finger_count: None,
        layout: Some(MosLayout {
            active: LayerId(1),
            gate: LayerId(2),
            implant: Some(LayerId(3)),
            well: Some(LayerId(15)),
            markers: vec![LayerId(7), LayerId(6)],
            source_drain_via: "active_contact".into(),
            gate_via: "gate_contact".into(),
            bulk_tap: Some(BulkTap { active: LayerId(1), implant: Some(LayerId(4)), via: "active_contact".into(), abutted_min: None }),
            width: SizeLimits { min: 200, max: Some(10_000) },
            length: SizeLimits { min: 100, max: Some(5000) },
        }),
    };
    assert_eq!(devices, [pmos, nmos]);
    assert!(parse("devices = []")?.is_empty());
    Ok(())
}

#[test]
fn a_device_requires_every_parameter_that_the_package_does_not_call_optional() -> Result<()> {
    const LIST: &str = "parameters = [\"w\", \"l\", \"nf\", \"m\"]\n";
    let with = |optional: &str| NMOS.replace(LIST, &format!("{LIST}{optional}\n"));
    assert_ne!(with("# none"), NMOS);
    for (optional, listed, required) in [
        ("", &[][..], &["w", "l", "nf"][..]),
        ("optional_parameters = []", &[], &["w", "l", "nf"]),
        ("optional_parameters = [\"nf\"]", &["nf"], &["w", "l"]),
        ("optional_parameters = [\"m\", \"nf\"]", &["m", "nf"], &["w", "l"]),
        ("optional_parameters = [\"w\", \"l\", \"nf\"]", &["w", "l", "nf"], &[]),
    ] {
        let devices = parse(&with(optional))?;
        assert_eq!(devices[0].optional_parameters, listed, "{optional}");
        let needs: Vec<_> = devices[0].parameters.iter().filter(|name| devices[0].requires(name)).collect();
        assert_eq!(needs, required, "{optional}");
    }
    let upper = parse(&with("").replace("\"m\"]", "\"M\"]"))?;
    assert_eq!(upper[0].parameters.last().map(String::as_str), Some("M"));
    assert!(!upper[0].requires("M") && !upper[0].requires("m"));
    for (optional, reason) in [
        ("[\"x\"]", "optional parameter \"x\", which is not in its parameters"),
        ("[\"NF\"]", "optional parameter \"NF\", which is not in its parameters, only \"nf\""),
        ("[\"M\"]", "optional parameter \"M\", which is not in its parameters, only \"m\""),
        ("[\"nf\", \"nf\"]", "lists the optional parameter \"nf\" twice"),
        ("\"nf\"", "optional_parameters"),
    ] {
        assert_invalid(&with(&format!("optional_parameters = {optional}")), &["nmos_thick", reason]);
    }
    Ok(())
}

#[test]
fn a_mos_device_can_say_which_parameter_counts_its_fingers() -> Result<()> {
    const LIST: &str = "parameters = [\"w\", \"l\", \"nf\", \"m\"]\n";
    let with = |parameters: &str, count: &str| NMOS.replace(LIST, &format!("parameters = {parameters}\nfinger_count = {count}\n"));
    assert_eq!(parse(NMOS)?[0].finger_count, None);
    assert_eq!(parse(&with("[\"w\", \"l\", \"nf\"]", "\"nf\""))?[0].finger_count.as_deref(), Some("nf"));
    for (parameters, count, reason) in [
        ("[\"w\", \"l\"]", "\"nf\"", "has the finger_count \"nf\", which is not in its parameters"),
        ("[\"w\", \"l\", \"NF\"]", "\"nf\"", "has the finger_count \"nf\", which is not in its parameters"),
        ("[\"w\", \"l\"]", "\"w\"", "has the finger_count \"w\", which has another meaning"),
        ("[\"w\", \"l\", \"M\"]", "\"M\"", "has the finger_count \"M\", which has another meaning"),
        ("[\"l\", \"nf\"]", "\"nf\"", "has the finger_count \"nf\" and no parameter w"),
        ("[\"w\", \"l\", \"nf\"]", "[\"nf\"]", "finger_count"),
    ] {
        assert_invalid(&with(parameters, count), &["nmos_thick", reason]);
    }
    let resistor = plain("r", "resistor", r#"["1", "2"]"#).replace("parameters = []", "parameters = [\"w\", \"nf\"]\nfinger_count = \"nf\"");
    assert_unsupported(&resistor, &["\"r\" has a finger_count, but only MOS devices have fingers"]);
    // Devices with one model read its parameters alike.
    let second = |count: &str| with("[\"w\", \"l\", \"nf\", \"NG\"]", count).replace("name = \"nmos_thick\"", "name = \"second\"");
    let first = with("[\"w\", \"l\", \"nf\"]", "\"nf\"");
    assert_eq!(parse(&format!("{first}{}", second("\"nf\"")))?.len(), 2);
    for other in [second("\"NG\""), second("\"nf\"").replace("finger_count = \"nf\"\n", "")] {
        assert_invalid(&format!("{first}{other}"), &["\"second\" shares spice_model", "\"nmos_thick\", which has another finger_count"]);
    }
    Ok(())
}

#[test]
fn a_device_without_a_layout_refuses_to_be_drawn() -> Result<()> {
    let text = [
        plain("nmos_rf", "nmos", r#"["d", "g", "s", "b"]"#),
        plain("npn_a", "npn", r#"["c", "b", "e"]"#),
        plain("pnp_a", "pnp", r#"["c", "b", "e", "s"]"#),
        plain("res_a", "resistor", r#"["1", "2"]"#),
        plain("cap_a", "capacitor", r#"["PLUS", "MINUS"]"#),
        plain("dio_a", "diode", r#"["anode", "cathode"]"#),
        plain("ind_a", "inductor", r#"["b", "a"]"#),
    ]
    .concat();
    let devices = parse(&text)?;
    let kinds: Vec<_> = devices.iter().map(|device| device.kind).collect();
    use DeviceKind::{Capacitor, Diode, Inductor, Nmos, Npn, Pnp, Resistor};
    assert_eq!(kinds, [Nmos, Npn, Pnp, Resistor, Capacitor, Diode, Inductor]);
    for device in &devices {
        assert_eq!(device.layout, None);
        assert!(
            matches!(device.mos_layout(), Err(Refusal::Unsupported { reason, .. }) if reason.contains(&device.name) && reason.contains("netlists"))
        );
    }
    let drawn = parse(PMOS)?;
    assert_eq!(drawn[0].mos_layout()?.well, Some(LayerId(5)));
    Ok(())
}

#[test]
fn names_must_be_spice_words_and_distinct_without_letter_case() {
    let four = r#"["d", "g", "s", "b"]"#;
    let first = plain("nmos_a", "nmos", four);
    for name in ["", " ", "a b", "2k", "a.b", "a-b", "a=1", "$a", "n\u{e9}", "a\nb"] {
        assert_invalid(&format!("{first}{}", plain(name, "nmos", four)), &["device entry 2", "invalid name"]);
    }
    assert_invalid(&first.replace("name = \"nmos_a\"\n", ""), &["device entry 1", "string name"]);
    for duplicate in ["nmos_a", "NMOS_A", "Nmos_a"] {
        assert_invalid(&format!("{first}{}", plain(duplicate, "nmos", four)), &["duplicate device name", duplicate, "\"nmos_a\""]);
    }
    for (old, new, reason) in [
        ("\"nmos_a_model\"", "\"2k\"", "invalid spice_model"),
        ("\"nmos_a_model\"", "\"\"", "invalid spice_model"),
        ("\"nmos_a_model\"", "\"nmos.1\"", "invalid spice_model"),
        ("parameters = []", "parameters = [\"w\", \"2w\"]", "invalid parameter \"2w\""),
        ("parameters = []", "parameters = [\"w=1\"]", "invalid parameter"),
        ("parameters = []", "parameters = [\"w\", \"l\", \"W\"]", "parameters \"w\" and \"W\""),
        ("\"b\"]", "\"b b\"]", "invalid terminal"),
        ("\"b\"]", "\"\"]", "invalid terminal"),
    ] {
        assert_invalid(&first.replace(old, new), &["nmos_a", reason]);
    }
    assert_invalid(&plain("res_a", "resistor", r#"["P", "p"]"#), &["res_a", "terminals \"P\" and \"p\""]);
}

#[test]
fn a_shared_model_keeps_one_spelling_and_one_kind() -> Result<()> {
    let four = r#"["d", "g", "s", "b"]"#;
    let first = plain("nmos_a", "nmos", four);
    let share = |kind: &str, model: &str| format!("{first}{}", plain("other", kind, four).replace("other_model", model));
    assert_eq!(parse(&share("nmos", "nmos_a_model"))?.len(), 2);
    assert_invalid(&share("nmos", "NMOS_A_model"), &["\"other\"", "\"NMOS_A_model\"", "\"nmos_a_model\"", "\"nmos_a\""]);
    assert_invalid(&share("pmos", "nmos_a_model"), &["\"other\"", "another kind", "\"nmos_a\""]);
    Ok(())
}

#[test]
fn terminals_match_the_kind_in_count_and_order() {
    for (kind, terminals, count) in [
        ("nmos", r#"["d", "g", "s"]"#, "requires 4 terminals, not 3"),
        ("pmos", r#"["d", "g", "s", "b", "x"]"#, "requires 4 terminals, not 5"),
        ("npn", r#"["c", "b"]"#, "requires 3 or 4 terminals, not 2"),
        ("pnp", r#"["c", "b", "e", "s", "x"]"#, "requires 3 or 4 terminals, not 5"),
        ("resistor", r#"["a", "b", "c"]"#, "requires 2 terminals, not 3"),
        ("capacitor", r#"["a"]"#, "requires 2 terminals, not 1"),
        ("inductor", "[]", "requires 2 terminals, not 0"),
        ("diode", r#"["a", "c", "s"]"#, "requires 2 terminals, not 3"),
        ("nmos", r#"["g", "d", "s", "b"]"#, "drain, gate, source, bulk"),
        ("pmos", r#"["x", "y", "DRAIN", "z"]"#, "\"DRAIN\" in the wrong place"),
        ("nmos", r#"["body", "g", "s", "d"]"#, "\"body\" in the wrong place"),
        ("npn", r#"["b", "c", "e"]"#, "collector, base, emitter, substrate"),
        ("npn", r#"["c", "b", "sub"]"#, "\"sub\" in the wrong place"),
        ("diode", r#"["cathode", "anode"]"#, "anode, cathode"),
        ("diode", r#"["n", "p"]"#, "\"n\" in the wrong place"),
    ] {
        assert_invalid(&plain("dut", kind, terminals), &["\"dut\"", count]);
    }
    // Names without a usual meaning are taken in the declared order.
    for (kind, terminals) in [("nmos", r#"["t1", "t2", "t3", "t4"]"#), ("npn", r#"["c", "b", "e", "bn"]"#), ("diode", r#"["2", "1"]"#)] {
        assert!(parse(&plain("dut", kind, terminals)).is_ok(), "{kind} {terminals}");
    }
}

#[test]
fn records_with_unknown_or_missing_fields_are_refused() {
    for (old, new, reason) in [
        ("kind = \"nmos\"", "kind = \"finfet\"", "finfet"),
        ("kind = \"nmos\"\n", "", "kind"),
        ("\"subcircuit\"", "\"macro\"", "macro"),
        ("spice_definition = \"subcircuit\"\n", "", "spice_definition"),
        ("parameters = [\"w\", \"l\", \"nf\", \"m\"]", "", "parameters"),
        ("parameters = [\"w\"", "extra = 1\nparameters = [\"w\"", "extra"),
        ("gate = 2\n", "", "gate"),
        ("gate = 2", "gate = 2\nfingers = 1", "fingers"),
        ("gate = 2", "gate = -2", "layout"),
        ("min_width_nm = 200", "min_width_nm = 200.0", "floating point"),
        ("implant = 4\nvia", "well = 5\nvia", "well"),
    ] {
        assert_invalid(&NMOS.replace(old, new), &["nmos_thick", reason]);
    }
    assert_invalid("devices = []\nextra = true", &["extra"]);
    assert_invalid("devices = 1", &["devices"]);
    assert_invalid("[[devices]\n", &["TOML parse error"]);
}

#[test]
fn layout_roles_name_known_distinct_layers_with_a_drawn_purpose() -> Result<()> {
    for (old, new, reasons) in [
        ("active = 1\ngate", "active = 99\ngate", ["active", "unknown layer ID 99"]),
        ("gate = 2", "gate = 99", ["gate", "unknown layer ID 99"]),
        ("implant = 3", "implant = 99", ["implant", "unknown layer ID 99"]),
        ("well = 15", "well = 99", ["well", "unknown layer ID 99"]),
        ("markers = [7, 6]", "markers = [7, 99]", ["markers", "unknown layer ID 99"]),
        ("active = 1\nimplant", "active = 99\nimplant", ["bulk_tap.active", "unknown layer ID 99"]),
        ("implant = 4", "implant = 99", ["bulk_tap.implant", "unknown layer ID 99"]),
        ("gate = 2", "gate = 1", ["active and gate", "\"active\" (ID 1)"]),
        ("well = 15", "well = 3", ["implant and well", "\"nplus\" (ID 3)"]),
        ("markers = [7, 6]", "markers = [7, 7]", ["markers and markers", "(ID 7)"]),
        ("markers = [7, 6]", "markers = [2]", ["gate and markers", "(ID 2)"]),
        ("implant = 4", "implant = 3", ["implant and bulk_tap.implant", "(ID 3)"]),
        ("active = 1\nimplant", "active = 15\nimplant", ["bulk_tap.active and well", "(ID 15)"]),
        ("gate = 2", "gate = 7", ["gate layer \"low_vt\"", "purpose drawing"]),
        ("gate = 2", "gate = 11", ["gate layer \"metal1_pin\"", "purpose drawing"]),
        ("implant = 3", "implant = 12", ["implant layer \"text\"", "drawing or marker"]),
        ("well = 15", "well = 13", ["well layer \"keepout\"", "drawing or marker"]),
        ("markers = [7, 6]", "markers = [14]", ["markers layer \"dummy\"", "drawing or marker"]),
    ] {
        let text = NMOS.replace(old, new);
        assert_ne!(text, NMOS, "{old}");
        assert_invalid(&text, &["nmos_thick", "layout: ", reasons[0], reasons[1]]);
    }

    // A tap may be told apart from the source and drain by its implant, their implant or its active layer.
    let source_drain_only = NMOS.replace("implant = 4\n", "");
    let tap_only = NMOS.replace("implant = 3\n", "");
    let neither = NMOS.replace("implant = 3\n", "").replace("implant = 4\n", "");
    let own_active = neither
        .replace("[devices.layout.bulk_tap]\nactive = 1\nvia = \"active_contact\"", "[devices.layout.bulk_tap]\nactive = 10\nvia = \"tap_contact\"");
    for text in [&source_drain_only, &tap_only, &own_active] {
        parse(text)?;
    }
    assert_invalid(&neither, &["nmos_thick", "bulk_tap needs its own active or implant layer"]);
    Ok(())
}

#[test]
fn an_implant_or_well_keeps_its_role_and_doping_type_in_the_package() -> Result<()> {
    let tap = |implant: u32| format!("\n[devices.layout.bulk_tap]\nactive = 1\nimplant = {implant}\nvia = \"active_contact\"\n");
    let pmos = |implant: u32, well: u32| PMOS.replace("well = 5", &format!("implant = {implant}\nwell = {well}"));
    // NMOS makes layer 3 n-type and layers 4 and 15 p-type.
    assert_eq!(parse(&format!("{NMOS}{}{}", pmos(4, 5), tap(3)))?.len(), 2);
    for (text, role, layer) in [
        (pmos(3, 5), "implant uses layer ID 3 as a p-type implant", "an n-type implant"),
        (pmos(4, 15), "well uses layer ID 15 as an n-type well", "a p-type well"),
        (pmos(10, 5) + &tap(4), "bulk_tap.implant uses layer ID 4 as an n-type implant", "a p-type implant"),
        // The doping type agrees, but a PMOS in the NMOS implant has no well.
        (pmos(4, 3), "well uses layer ID 3 as an n-type well", "an n-type implant"),
        (pmos(15, 5), "implant uses layer ID 15 as a p-type implant", "a p-type well"),
        // Layers 6 and 7 are NMOS markers.
        (pmos(6, 5), "implant uses layer ID 6 as a p-type implant", "a marker"),
        (pmos(4, 7), "well uses layer ID 7 as an n-type well", "a marker"),
        (pmos(4, 5) + &tap(6), "bulk_tap.implant uses layer ID 6 as an n-type implant", "a marker"),
    ] {
        assert_invalid(&format!("{NMOS}{text}"), &["\"pmos_core\"", role, "device \"nmos_thick\" uses it as", layer]);
    }
    // An NMOS that calls the PMOS well or implant a marker would be drawn as a different device.
    let nmos = |marker: u32| NMOS.replace("implant = 3\n", "").replace("implant = 4\n", "implant = 10\n").replace("[7, 6]", &format!("[{marker}]"));
    for (marker, meaning) in [(4, "a p-type implant"), (5, "an n-type well"), (3, "an n-type implant")] {
        let text = format!("{}{}{}", pmos(4, 5), tap(3), nmos(marker));
        assert_invalid(&text, &["\"nmos_thick\"", &format!("markers uses layer ID {marker} as a marker"), "device \"pmos_core\"", meaning]);
    }
    assert_eq!(parse(&format!("{}{}{}", pmos(4, 5), tap(3), nmos(6)))?.len(), 2);
    let shared_marker = pmos(4, 5).replace("well = 5", "well = 5\nmarkers = [6]");
    assert_eq!(parse(&format!("{NMOS}{shared_marker}"))?.len(), 2);
    Ok(())
}

#[test]
fn contacts_start_on_the_layer_they_connect() {
    for (old, new, reasons) in [
        ("source_drain_via = \"active_contact\"", "source_drain_via = \"none\"", ["source_drain_via", "unknown via \"none\""]),
        ("source_drain_via = \"active_contact\"", "source_drain_via = \"Active_contact\"", ["source_drain_via", "unknown via"]),
        ("source_drain_via = \"active_contact\"", "source_drain_via = \"gate_contact\"", ["source_drain_via", "layer ID 2, not on layer ID 1"]),
        ("gate_via = \"gate_contact\"", "gate_via = \"active_contact\"", ["gate_via", "layer ID 1, not on layer ID 2"]),
        ("\nvia = \"active_contact\"", "\nvia = \"tap_contact\"", ["bulk_tap.via", "layer ID 10, not on layer ID 1"]),
    ] {
        assert_invalid(&NMOS.replace(old, new), &["nmos_thick", reasons[0], reasons[1]]);
    }
}

#[test]
fn contacts_do_not_pass_through_or_end_on_a_layer_with_a_role() {
    let mut vias = vias();
    let short = |name: &str, bottom, top| ViaDef {
        name: name.to_owned(),
        bottom: LayerId(bottom),
        cut: LayerId(8),
        top: LayerId(top),
        cut_size: 50,
        cut_spacing: 50,
    };
    vias.extend([short("active_to_gate", 1, 2), short("gate_to_active", 2, 1)]);
    for (old, new, reasons) in [
        // A contact between two device layers would short the terminals.
        ("source_drain_via = \"active_contact\"", "source_drain_via = \"active_to_gate\"", ["source_drain_via \"active_to_gate\"", "top layer ID 2"]),
        ("gate_via = \"gate_contact\"", "gate_via = \"gate_to_active\"", ["gate_via \"gate_to_active\"", "top layer ID 1"]),
        ("\nvia = \"active_contact\"", "\nvia = \"active_to_gate\"", ["bulk_tap.via \"active_to_gate\"", "top layer ID 2"]),
        // An implant, well or marker drawn on a contact's own layers would add cuts or metal.
        ("implant = 3", "implant = 8", ["source_drain_via \"active_contact\"", "cut layer ID 8, which implant also names"]),
        ("well = 15", "well = 9", ["source_drain_via \"active_contact\"", "top layer ID 9, which well also names"]),
        ("markers = [7, 6]", "markers = [7, 8]", ["source_drain_via \"active_contact\"", "cut layer ID 8, which markers also names"]),
        ("implant = 4", "implant = 9", ["source_drain_via \"active_contact\"", "top layer ID 9, which bulk_tap.implant also names"]),
    ] {
        let text = NMOS.replace(old, new);
        assert_ne!(text, NMOS, "{old}");
        let result = parse_devices(WHAT, &text, 5, &layers(), &vias);
        assert!(
            matches!(&result, Err(Refusal::Invalid { reason, .. }) if reason.starts_with("devices.toml: device \"nmos_thick\" layout: ") && reasons.iter().all(|part| reason.contains(part))),
            "{new}: expected {reasons:?}, got {result:?}"
        );
    }
}

#[test]
fn contacts_are_drawn_on_drawing_layers() {
    for (id, part) in [(8, "cut layer \"contact\" (ID 8)"), (9, "top layer \"metal1\" (ID 9)")] {
        for purpose in [LayerPurpose::Pin, LayerPurpose::Label, LayerPurpose::Blockage, LayerPurpose::Fill, LayerPurpose::Marker] {
            let mut layers = layers();
            layers.iter_mut().filter(|layer| layer.id == LayerId(id)).for_each(|layer| layer.purpose = purpose);
            let result = parse_devices(WHAT, NMOS, 5, &layers, &vias());
            assert!(
                matches!(&result, Err(Refusal::Invalid { reason, .. })
                    if ["\"nmos_thick\" layout: source_drain_via", part, "purpose drawing"].iter().all(|part| reason.contains(part))),
                "{purpose:?}: {result:?}"
            );
        }
    }
}

#[test]
fn layouts_without_a_defined_meaning_are_unsupported() {
    let pmos = PMOS.replace("well = 5\n", "");
    assert_unsupported(&pmos, &["pmos_core", "no well", "p-type substrates"]);
    let resistor = format!("{}[devices.layout]\nbody = 2\n", plain("res_a", "resistor", r#"["1", "2"]"#));
    assert_unsupported(&resistor, &["res_a", "only MOS layouts"]);
}

#[test]
fn a_tap_can_give_the_smallest_size_at_which_it_abuts_a_source() -> Result<()> {
    const TAP: &str = "implant = 4\n";
    let with = |line: &str| NMOS.replace(TAP, &format!("{TAP}{line}\n"));
    let size = |text: &str| -> Result<Option<Coord>> { Ok(parse(text)?[0].mos_layout()?.bulk_tap.as_ref().unwrap().abutted_min) };
    assert_eq!((size(NMOS)?, size(&with("abutted_min_nm = 5"))?, size(&with("abutted_min_nm = 300"))?), (None, Some(5), Some(300)));
    for value in ["0", "-5", "7"] {
        let text = with(&format!("abutted_min_nm = {value}"));
        assert_invalid(&text, &["nmos_thick", "bulk_tap.abutted_min_nm must be a positive multiple of the 5 nm"]);
    }
    assert_invalid(&with("abutted_min_nm = 2.5"), &["abutted_min_nm"]);
    // Only a tap on the active layer of the device can abut its source.
    let of = |active: u32, via: &str| format!("active = {active}\nimplant = 4\nabutted_min_nm = 300\nvia = {via:?}");
    let own = with("abutted_min_nm = 300").replace(&of(1, "active_contact"), &of(10, "tap_contact"));
    assert_invalid(&own, &["nmos_thick", "bulk_tap.abutted_min_nm needs a tap on the active layer of the device"]);

    // Two taps with the same layers look the same, so they have one size. Another well makes another tap.
    let second = |edit: &dyn Fn(String) -> String, line: &str| {
        let text = with(line).replace("nmos_thick", "nmos_second");
        parse(&format!("{}{}", with("abutted_min_nm = 300"), edit(text)))
    };
    let same = |text: String| text;
    assert_eq!(second(&same, "abutted_min_nm = 300")?.len(), 2);
    for other in ["abutted_min_nm = 305", ""] {
        let refusal = second(&same, other).unwrap_err().to_string();
        assert!(refusal.contains("device \"nmos_second\"") && refusal.contains("device \"nmos_thick\" and another abutted_min_nm"), "{refusal}");
    }
    assert_eq!(second(&|text| text.replace("well = 15\n", ""), "")?.len(), 2);
    Ok(())
}

#[test]
fn size_limits_are_positive_ordered_and_on_grid() -> Result<()> {
    for (old, new, reason) in [
        ("min_width_nm = 200", "min_width_nm = 0", "min_width_nm must be positive"),
        ("min_length_nm = 100", "min_length_nm = -5", "min_length_nm must be positive"),
        ("min_width_nm = 200", "min_width_nm = 201", "min_width_nm must be a multiple of the 5 nm"),
        ("max_width_nm = 10000", "max_width_nm = 10001", "max_width_nm must be a multiple of the 5 nm"),
        ("max_width_nm = 10000", "max_width_nm = 195", "max_width_nm must be at least"),
        ("max_length_nm = 5000", "max_length_nm = 95", "max_length_nm must be at least"),
    ] {
        assert_invalid(&NMOS.replace(old, new), &["nmos_thick", reason]);
    }
    assert_invalid(&NMOS.replace("max_length_nm = 5000", "max_length_nm = 9223372036854775808"), &["max_length_nm", "too large"]);
    let fixed = parse(&NMOS.replace("max_length_nm = 5000", "max_length_nm = 100"))?;
    assert_eq!(fixed[0].mos_layout()?.length, SizeLimits { min: 100, max: Some(100) });
    Ok(())
}

#[test]
fn deeply_nested_input_is_refused_without_exhausting_the_stack() {
    const DEPTH: usize = 200_000;
    assert_invalid(&format!("devices = {}", "[".repeat(DEPTH)), &["recursion"]);
    assert_invalid(&format!("devices = {}{}", "[".repeat(DEPTH), "]".repeat(DEPTH)), &["recursion"]);
    assert_invalid(&format!("devices = {}", "{a=".repeat(DEPTH)), &["recursion"]);
    for text in [format!("[[devices]]\na{} = 1", ".a".repeat(DEPTH)), format!("[devices{}]", ".a".repeat(DEPTH))] {
        assert!(parse(&text).is_err());
    }
}

/// A layout as numbers, where 0 leaves an optional layer out. A via is its place in `MODEL_VIAS`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Drawn {
    pmos: bool,
    /// Active, gate, implant, well, marker, tap active and tap implant.
    layers: [u32; 7],
    /// Source and drain, gate and tap.
    vias: [usize; 3],
}

/// Bottom, cut and top layers.
const MODEL_VIAS: [[u32; 3]; 6] = [[1, 8, 9], [2, 8, 9], [10, 8, 9], [1, 8, 2], [2, 8, 1], [10, 9, 6]];

impl Drawn {
    fn text(&self) -> String {
        let [active, gate, implant, well, marker, tap_active, tap_implant] = self.layers;
        let optional = |key: &str, id: u32| if id == 0 { String::new() } else { format!("{key} = {id}\n") };
        let (kind, [drain, gate_via, tap_via]) = (if self.pmos { "pmos" } else { "nmos" }, self.vias);
        let mut text = plain(kind, kind, r#"["d", "g", "s", "b"]"#);
        text += &format!("[devices.layout]\nactive = {active}\ngate = {gate}\nsource_drain_via = \"{drain}\"\ngate_via = \"{gate_via}\"\n");
        text += "min_width_nm = 5\nmin_length_nm = 5\n";
        text += &(optional("implant", implant) + &optional("well", well));
        if marker != 0 {
            text += &format!("markers = [{marker}]\n");
        }
        if tap_active != 0 {
            text += &format!("[devices.layout.bulk_tap]\nactive = {tap_active}\nvia = \"{tap_via}\"\n{}", optional("implant", tap_implant));
        }
        text
    }

    /// The layers in use, by role.
    fn used(&self) -> Vec<(usize, u32)> {
        let has_tap = self.layers[5] != 0;
        self.layers.into_iter().enumerate().filter(|&(role, id)| id != 0 && (role < 5 || has_tap)).collect()
    }

    fn is_legal(&self) -> bool {
        let used = self.used();
        let purpose = |id: u32| LAYERS.iter().find(|layer| layer.0 == id).map(|layer| layer.2);
        let known = used.iter().all(|&(role, id)| {
            purpose(id) == Some(LayerPurpose::Drawing) || (matches!(role, 2 | 3 | 4 | 6) && purpose(id) == Some(LayerPurpose::Marker))
        });
        let shared: Vec<_> =
            used.iter().flat_map(|&(a, id)| used.iter().filter(move |&&(b, other)| a < b && id == other).map(move |&(b, _)| (a, b))).collect();
        let tap_differs = shared.is_empty() || (shared == [(0, 5)] && (self.layers[2] != 0 || self.layers[6] != 0));
        let contacts = [0, 1, 5].into_iter().zip(self.vias).filter(|&(role, _)| self.layers[role] != 0).all(|(role, via)| {
            let [bottom, cut, top] = MODEL_VIAS[via];
            bottom == self.layers[role] && used.iter().all(|&(_, id)| id != cut && id != top)
        });
        self.layers[0] != 0 && self.layers[1] != 0 && (!self.pmos || self.layers[3] != 0) && known && tap_differs && contacts
    }

    /// Implant, well and marker layers with their meaning: the letter of the role and whether it is
    /// n-type.
    fn meanings(&self) -> Vec<(u32, char, bool)> {
        let meanings = self.used().into_iter().filter_map(|(role, id)| match role {
            2 => Some((id, 'i', !self.pmos)),
            3 => Some((id, 'w', self.pmos)),
            4 => Some((id, 'm', false)),
            6 => Some((id, 'i', self.pmos)),
            _ => None,
        });
        meanings.collect()
    }
}

proptest! {
    /// The full integer range is accepted or refused by the rule alone, without overflow.
    #[test]
    fn size_limits_follow_the_grid_across_the_full_range(
        grid in prop_oneof![1_i64..=20, Just(i64::MAX)],
        min in prop_oneof![-50_i64..=200, any::<i64>()],
        max in prop::option::of(prop_oneof![-50_i64..=200, any::<i64>(), Just(i64::MAX)]),
    ) {
        let on_grid = |value: i64| i128::from(value) % i128::from(grid) == 0;
        let legal = min >= 1 && on_grid(min) && max.is_none_or(|max| max >= min && on_grid(max));
        let device = Device { what: WHAT, name: "dut", kind: DeviceKind::Nmos };
        let limits = device.size_limits("width", min, max, grid);
        if legal {
            prop_assert_eq!(limits, Ok(SizeLimits { min, max }));
        } else {
            let refused = matches!(&limits, Err(Refusal::Invalid { reason, .. }) if reason.contains("dut") && reason.contains("width_nm"));
            prop_assert!(refused, "{:?}", limits);
        }
    }

    /// An NMOS and a PMOS with a few changed roles load exactly when a separate model of the rules
    /// allows it, and every role is kept.
    #[test]
    fn layouts_load_exactly_when_their_roles_agree(
        own_tap in any::<bool>(),
        layer_changes in prop::collection::vec((0_usize..2, 0_usize..7, 0_u32..=16), 0..4),
        via_changes in prop::collection::vec((0_usize..2, 0_usize..3, 0_usize..6), 0..2),
    ) {
        let (tap_active, tap_via) = if own_tap { (10, 2) } else { (1, 0) };
        let mut drawn = [
            Drawn { pmos: false, layers: [1, 2, 3, 0, 7, tap_active, 4], vias: [0, 1, tap_via] },
            Drawn { pmos: true, layers: [1, 2, 4, 5, 0, tap_active, 3], vias: [0, 1, tap_via] },
        ];
        for (device, role, id) in layer_changes {
            drawn[device].layers[role] = id;
        }
        for (device, role, via) in via_changes {
            drawn[device].vias[role] = via;
        }
        let vias: Vec<_> = MODEL_VIAS.iter().enumerate().map(|(index, &[bottom, cut, top])| ViaDef {
            name: index.to_string(), bottom: LayerId(bottom), cut: LayerId(cut), top: LayerId(top), cut_size: 5, cut_spacing: 5,
        }).collect();
        let meanings: Vec<_> = drawn.iter().flat_map(Drawn::meanings).collect();
        let agree = meanings.iter().all(|a| meanings.iter().all(|b| a.0 != b.0 || a == b));
        let legal = agree && drawn.iter().all(Drawn::is_legal);
        let result = parse_devices(WHAT, &(drawn[0].text() + &drawn[1].text()), 5, &layers(), &vias);
        prop_assert_eq!(result.is_ok(), legal, "{:?}", result);
        for (device, drawn) in result.into_iter().flatten().zip(drawn) {
            let layout = device.mos_layout().unwrap();
            let id = |layer: Option<LayerId>| layer.map_or(0, |layer| layer.0);
            let via = |name: &str| name.parse::<usize>().unwrap();
            let tap = layout.bulk_tap.as_ref();
            let kept = Drawn {
                pmos: device.kind == DeviceKind::Pmos,
                layers: [layout.active.0, layout.gate.0, id(layout.implant), id(layout.well), id(layout.markers.first().copied()),
                    id(tap.map(|tap| tap.active)), tap.map_or(drawn.layers[6], |tap| id(tap.implant))],
                vias: [via(&layout.source_drain_via), via(&layout.gate_via), tap.map_or(drawn.vias[2], |tap| via(&tap.via))],
            };
            prop_assert_eq!(kept, drawn);
        }
    }

    /// Any list of legal names is kept as written, unless two of them match without letter case.
    #[test]
    fn device_names_keep_their_order_and_spelling(names in prop::collection::vec("[a-cA-C_][a-cA-C0-1]{0,2}", 0..12)) {
        let text = if names.is_empty() { "devices = []".to_owned() } else { names.iter().enumerate().map(|(index, name)| {
            plain(name, "resistor", r#"["1", "2"]"#).replace(&format!("{name}_model"), &format!("model{index}"))
        }).collect() };
        let clash = names.iter().enumerate().any(|(index, name)| names[..index].iter().any(|other| other.eq_ignore_ascii_case(name)));
        match parse(&text) {
            Ok(devices) => {
                prop_assert!(!clash);
                prop_assert_eq!(devices.into_iter().map(|device| device.name).collect::<Vec<_>>(), names);
            }
            Err(refusal) => prop_assert!(clash, "{refusal}"),
        }
    }
}
