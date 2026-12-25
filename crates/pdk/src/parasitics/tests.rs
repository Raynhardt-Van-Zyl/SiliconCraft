use proptest::prelude::*;

use super::*;
use crate::{BulkTap, DeviceKind, GdsLayer, MosLayout, SizeLimits, SpiceDefinition};

const WHAT: &str = "parasitics test";
const TEXT: &str = r#"
source = "Process document 1.2, typical, 27 degrees"

[[wire_capacitances]]
layer = 11
area_af_per_um2 = 40
edge_af_per_um = "0.000001"

[[wire_capacitances]]
layer = 2
area_af_per_um2 = "62.3"
edge_af_per_um = 1000000
"#;

fn layer(id: u32, name: &str, purpose: LayerPurpose, conducting: bool) -> LayerDef {
    LayerDef { id: LayerId(id), name: name.into(), gds: GdsLayer { layer: id as u16, datatype: 0 }, purpose, conducting, conductor: None }
}

fn layers() -> Vec<LayerDef> {
    let drawing = |id, name, conducting| layer(id, name, LayerPurpose::Drawing, conducting);
    vec![
        drawing(1, "active", true),
        drawing(2, "gate", true),
        drawing(5, "nwell", false),
        drawing(7, "tap", true),
        drawing(11, "metal1", true),
        // A cut can be declared as conducting.
        drawing(12, "via1", true),
        drawing(13, "metal2", true),
        layer(14, "metal1_pin", LayerPurpose::Pin, true),
        layer(15, "metal1_label", LayerPurpose::Label, true),
        layer(16, "metal1_fill", LayerPurpose::Fill, true),
    ]
}

fn vias() -> Vec<ViaDef> {
    vec![ViaDef { name: "via12".into(), bottom: LayerId(11), cut: LayerId(12), top: LayerId(13), cut_size: 20, cut_spacing: 10 }]
}

fn devices() -> Vec<DeviceDef> {
    let limits = SizeLimits { min: 100, max: None };
    let layout = MosLayout {
        active: LayerId(1),
        gate: LayerId(2),
        implant: None,
        well: None,
        markers: Vec::new(),
        source_drain_via: "a".into(),
        gate_via: "g".into(),
        bulk_tap: Some(BulkTap { active: LayerId(7), implant: None, via: "t".into(), abutted_min: None }),
        width: limits,
        length: limits,
    };
    vec![DeviceDef {
        name: "nch".into(),
        kind: DeviceKind::Nmos,
        spice_model: "nch".into(),
        spice_definition: SpiceDefinition::Model,
        terminals: ["d", "g", "s", "b"].map(String::from).into(),
        parameters: Vec::new(),
        optional_parameters: Vec::new(),
        finger_count: None,
        layout: Some(layout),
    }]
}

fn parse(text: &str) -> Result<WireParasitics> {
    parse_parasitics(WHAT, text, &layers(), &vias(), &devices())
}

fn assert_invalid(text: &str, expected: &[&str]) {
    let result = parse(text);
    let is_expected =
        |reason: &str| reason.starts_with("parasitics.toml: ") && reason.len() < 700 && expected.iter().all(|part| reason.contains(part));
    assert!(matches!(&result, Err(Refusal::Invalid { what: WHAT, reason }) if is_expected(reason)), "expected {expected:?}, got {result:?}");
}

#[test]
fn values_are_exact_and_in_layer_order() -> Result<()> {
    let parasitics = parse(TEXT)?;
    let wire = |layer, area, edge| -> Result<_> {
        Ok(WireCapacitance { layer: LayerId(layer), area: Millionths::new(area)?, edge: Millionths::new(edge)? })
    };
    assert_eq!(parasitics.source, "Process document 1.2, typical, 27 degrees");
    assert_eq!(parasitics.capacitances, [wire(2, 62_300_000, 1_000_000_000_000)?, wire(11, 40_000_000, 1)?]);
    assert_eq!(parasitics.capacitance(LayerId(11)), Some(&wire(11, 40_000_000, 1)?));
    assert_eq!(parasitics.capacitance(LayerId(13)), None);
    // LEF gives pF per um2. 6.23E-05 pF is 62.3 aF, and no binary fraction is.
    assert_eq!(parasitics.capacitances[0].area.to_string(), "62.3");
    Ok(())
}

#[test]
fn a_value_that_is_not_a_plain_decimal_in_range_is_refused_with_its_layer_and_field() {
    for text in ["1", "\"1\"", "\"1.0\"", "\"0001.500000\"", "\"1000000.000000\"", "\"0.000001\"", "1_000"] {
        parse(&TEXT.replace("area_af_per_um2 = 40", &format!("area_af_per_um2 = {text}"))).unwrap();
    }
    let range = "above 0 and at most 1000000, in digits with at most 6 decimal places";
    let kind = "a whole number, or a string such as \"62.3\"";
    for (text, reason) in [
        ("0", range),
        ("-1", range),
        ("1000001", range),
        ("9223372036854775807", range),
        ("\"0\"", range),
        ("\"0.0\"", range),
        ("\"\"", range),
        ("\".5\"", range),
        ("\"5.\"", range),
        ("\"1.2.3\"", range),
        ("\"-1\"", range),
        ("\"+1\"", range),
        ("\"1e3\"", range),
        ("\" 1\"", range),
        ("\"1,5\"", range),
        ("\"\u{661}\"", range),
        ("\"1.0000000\"", range),
        ("\"0.0000001\"", range),
        ("\"1000000.000001\"", range),
        ("\"99999999999999999999999999\"", range),
        ("62.3", kind),
        ("1.0", kind),
        ("inf", kind),
        ("true", kind),
        ("[40]", kind),
    ] {
        let area = TEXT.replace("area_af_per_um2 = 40", &format!("area_af_per_um2 = {text}"));
        assert_invalid(&area, &["layer \"metal1\" (ID 11)", "area_af_per_um2", reason]);
        let edge = TEXT.replace("edge_af_per_um = 1000000", &format!("edge_af_per_um = {text}"));
        assert_invalid(&edge, &["layer \"gate\" (ID 2)", "edge_af_per_um", reason]);
    }
    let long = format!("area_af_per_um2 = \"{}\"", "9".repeat(100_000));
    assert_invalid(&TEXT.replace("area_af_per_um2 = 40", &long), &["area_af_per_um2", range]);
}

#[test]
fn both_values_are_required_and_nothing_else_is_accepted() {
    assert_invalid(&TEXT.replace("area_af_per_um2 = 40", ""), &["layer \"metal1\" (ID 11) needs area_af_per_um2: both values are required"]);
    assert_invalid(&TEXT.replace("edge_af_per_um = 1000000", ""), &["layer \"gate\" (ID 2) needs edge_af_per_um: both values are required"]);
    assert_invalid(&TEXT.replace("layer = 2", "layer = 2\nohm_per_square = 8"), &["layer \"gate\" (ID 2) has the unknown field \"ohm_per_square\""]);
    assert_invalid(&TEXT.replace("[[wire_capacitances]]\nlayer = 11", "corner = 1\n[[wire_capacitances]]\nlayer = 11"), &["corner"]);
    assert_invalid("source = \"a\"\nwire_capacitances = []", &["wire_capacitances must have at least one entry"]);
    assert_invalid("source = \"a\"", &["wire_capacitances"]);
}

#[test]
fn only_a_drawn_conductor_that_is_no_cut_and_no_diffusion_has_wires() {
    for (id, reasons) in [
        ("99", ["entry 1 has layer 99", "not a layer of the package"]),
        ("-1", ["entry 1 has layer -1", "not a layer of the package"]),
        ("4294967307", ["entry 1 has layer 4294967307", "not a layer of the package"]),
        ("\"metal1\"", ["entry 1", "requires a whole number layer"]),
        ("5", ["layer \"nwell\" (ID 5)", "does not conduct"]),
        ("12", ["layer \"via1\" (ID 12)", "cuts of via \"via12\""]),
        ("1", ["layer \"active\" (ID 1)", "active of device \"nch\""]),
        ("7", ["layer \"tap\" (ID 7)", "active of device \"nch\""]),
        ("14", ["layer \"metal1_pin\" (ID 14)", "purpose pin"]),
        ("15", ["layer \"metal1_label\" (ID 15)", "purpose label"]),
        ("16", ["layer \"metal1_fill\" (ID 16)", "purpose fill"]),
        ("2", ["layer \"gate\" (ID 2)", "has two entries"]),
    ] {
        assert_invalid(&TEXT.replace("layer = 11", &format!("layer = {id}")), &reasons);
    }
    assert_invalid(&TEXT.replace("layer = 11\n", ""), &["entry 1 requires a whole number layer"]);
}

#[test]
fn the_source_is_one_line_that_a_spef_header_can_hold() -> Result<()> {
    let with = |source: &str| TEXT.replace("\"Process document 1.2, typical, 27 degrees\"", source);
    let longest = format!("\"{}\"", "\u{b5}".repeat(250));
    assert_eq!(parse(&with(&longest))?.source.len(), 500);
    for (source, reason) in [
        ("\"\"", "source must say which document, process condition and temperature"),
        ("\" \"", "source must say which"),
        ("\" typical\"", "without blanks at its ends"),
        ("\"a\\nb\"", "source must be one line"),
        ("\"a\\tb\"", "source must be one line"),
        ("\"a\\u2028b\"", "source must be one line"),
        ("'a \"b\"'", "without control characters and double quotes"),
        ("5", "source"),
    ] {
        assert_invalid(&with(source), &[reason]);
    }
    assert_invalid(&with(&format!("\"{}\"", "a".repeat(501))), &["source must have at most 500 bytes"]);
    assert_invalid(&TEXT.replace("source =", "sources ="), &["sources"]);
    Ok(())
}

#[test]
fn millionths_have_a_range() {
    for millionths in [1, 1_000_000_000_000] {
        assert_eq!(Millionths::new(millionths).map(Millionths::get), Ok(millionths));
    }
    for millionths in [0, 1_000_000_000_001, u64::MAX] {
        assert!(matches!(Millionths::new(millionths), Err(Refusal::Invalid { .. })));
    }
}

proptest! {
    #[test]
    fn a_value_is_read_back_from_its_text(millionths in 1_u64..=1_000_000_000_000, zeros in 0_usize..3) {
        let value = Millionths::new(millionths)?;
        let text = value.to_string();
        prop_assert!(!text.contains('.') || !text.ends_with('0'));
        prop_assert_eq!(Millionths::parse(&format!("{}{text}", "0".repeat(zeros))), Some(value));
        prop_assert_eq!(text.parse::<f64>().map(|value| (value * 1e6).round() as u64), Ok(millionths));
    }
}
