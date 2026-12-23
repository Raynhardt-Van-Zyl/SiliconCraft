use super::*;
use crate::{GdsLayer, read_layer_map};

const METAL: LayerId = LayerId(11);
const CUT: LayerId = LayerId(12);
const FILL: LayerId = LayerId(13);
const PIN: LayerId = LayerId(14);
const TEXT: LayerId = LayerId(15);
/// A layer that conducts and is the cut of a via as well.
const PLUG: LayerId = LayerId(16);

/// Metal with a pin and a text layer of its own, a cut layer, conducting fill and a conducting cut layer. The pin
/// layer comes before its metal.
fn layers() -> Vec<LayerDef> {
    use LayerPurpose::{Drawing, Fill, Label, Pin};
    [
        (PIN, "metal_pin", Pin, false, Some(METAL)),
        (METAL, "metal", Drawing, true, None),
        (CUT, "cut", Drawing, false, None),
        (FILL, "metal_fill", Fill, true, None),
        (TEXT, "metal_text", Label, false, Some(METAL)),
        (PLUG, "plug", Drawing, true, None),
    ]
    .map(|(id, name, purpose, conducting, conductor)| LayerDef {
        id,
        name: name.into(),
        gds: GdsLayer { layer: id.0 as u16, datatype: 0 },
        purpose,
        conducting,
        conductor,
    })
    .into()
}

fn vias(cut: LayerId) -> Vec<ViaDef> {
    vec![ViaDef { name: "via".into(), bottom: METAL, cut, top: FILL, cut_size: 1, cut_spacing: 1 }]
}

/// The layers with a change to the one with this ID.
fn changed(id: LayerId, change: impl FnOnce(&mut LayerDef)) -> Vec<LayerDef> {
    let mut layers = layers();
    change(layers.iter_mut().find(|layer| layer.id == id).unwrap());
    layers
}

fn toml(layers: &[LayerDef]) -> String {
    let record = |layer: &LayerDef| {
        let purpose = format!("{:?}", layer.purpose).to_lowercase();
        let conductor = layer.conductor.map_or_else(String::new, |id| format!("conductor = {}\n", id.0));
        format!(
            "[[layers]]\nid = {}\nname = {:?}\ngds_layer = {}\ngds_datatype = {}\npurpose = {purpose:?}\nconducting = {}\n{conductor}",
            layer.id.0, layer.name, layer.gds.layer, layer.gds.datatype, layer.conducting
        )
    };
    layers.iter().map(record).collect()
}

fn reason<T: std::fmt::Debug>(result: Result<T>, of: &str) -> String {
    match result {
        Err(Refusal::Invalid { what, reason }) => {
            assert_eq!(what, of);
            reason
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn several_layers_in_any_order_may_belong_to_one_conductor() -> Result<()> {
    for via in [Vec::new(), vias(CUT)] {
        check_conductors("test", &layers(), &via)?;
    }
    assert_eq!(read_layer_map(&toml(&layers()))?, layers());
    // A pin or label layer that says nothing may conduct, and may even hold cuts.
    for (id, conducting) in [(PIN, true), (TEXT, true), (PIN, false), (TEXT, false)] {
        let silent = changed(id, |layer| (layer.conducting, layer.conductor) = (conducting, None));
        check_conductors("test", &silent, &vias(id))?;
        assert_eq!(read_layer_map(&toml(&silent))?, silent);
    }
    Ok(())
}

#[test]
fn a_wrong_conductor_is_refused_with_its_layer_and_the_reason() {
    use LayerPurpose::{Blockage, Drawing, Fill, Label, Marker, Pin};
    let mut cases = Vec::new();
    for purpose in [Drawing, Blockage, Fill, Marker] {
        cases.push((changed(PIN, |layer| layer.purpose = purpose), "(ID 14) has conductor 11, but only a layer with the purpose pin or label"));
    }
    for purpose in [Pin, Label] {
        let conducting = changed(PIN, |layer| (layer.purpose, layer.conducting) = (purpose, true));
        cases.push((conducting, "(ID 14) has conductor 11, but it conducts itself"));
        cases.push((
            changed(FILL, |layer| layer.purpose = purpose).into_iter().map(|layer| pointing(layer, FILL)).collect(),
            "(ID 14) has conductor 13, but \"metal_fill\" is not for drawing",
        ));
    }
    cases.push((changed(PIN, |layer| layer.conductor = Some(PIN)), "(ID 14) has conductor 14, which is the layer itself"));
    cases.push((changed(PIN, |layer| layer.conductor = Some(LayerId(99))), "(ID 14) has conductor 99, which is not a layer of the package"));
    cases.push((changed(PIN, |layer| layer.conductor = Some(TEXT)), "(ID 14) has conductor 15, but \"metal_text\" has a conductor itself"));
    cases.push((changed(PIN, |layer| layer.conductor = Some(CUT)), "(ID 14) has conductor 12, but \"cut\" does not conduct"));
    cases.push((changed(PIN, |layer| layer.conductor = Some(FILL)), "(ID 14) has conductor 13, but \"metal_fill\" is not for drawing"));
    for (layers, expected) in cases {
        let found = reason(check_conductors("test", &layers, &[]), "test");
        assert!(found.starts_with(&format!("layer \"metal_pin\" {expected}")), "{found}");
        // The loader refuses the same file for the same reason.
        assert_eq!(reason(read_layer_map(&toml(&layers)), "pdk::read_layer_map"), found);
    }
}

fn pointing(layer: LayerDef, to: LayerId) -> LayerDef {
    if layer.conductor.is_some() { LayerDef { conductor: Some(to), ..layer } } else { layer }
}

/// A shape on a cut layer joins two conductors. Reading a pin as one, or a label as one's name, would do the same.
#[test]
fn neither_layer_may_hold_the_cuts_of_a_via() {
    let found = reason(check_conductors("test", &layers(), &vias(TEXT)), "test");
    assert_eq!(found, "layer \"metal_text\" (ID 15) has conductor 11, but a via has its cuts on \"metal_text\"");
    let on_plug = changed(TEXT, |layer| layer.conductor = Some(PLUG));
    assert_eq!(check_conductors("test", &on_plug, &vias(CUT)), Ok(()));
    let found = reason(check_conductors("test", &on_plug, &vias(PLUG)), "test");
    assert_eq!(found, "layer \"metal_text\" (ID 15) has conductor 16, but a via has its cuts on \"plug\"");
}

/// The first layer in the file decides, and for one layer the order of the checks.
#[test]
fn the_first_fault_is_the_one_that_is_named() {
    let mut both = changed(PIN, |layer| layer.conductor = Some(LayerId(99)));
    both.iter_mut().find(|layer| layer.id == TEXT).unwrap().conducting = true;
    assert!(reason(check_conductors("test", &both, &[]), "test").contains("\"metal_pin\" (ID 14) has conductor 99"));
    let itself = changed(PIN, |layer| (layer.purpose, layer.conducting, layer.conductor) = (LayerPurpose::Drawing, true, Some(PIN)));
    assert!(reason(check_conductors("test", &itself, &[]), "test").contains("only a layer with the purpose"));
}

#[test]
fn a_conductor_is_one_native_id() {
    for wrong in ["[11]", "\"metal\"", "-1", "4294967296", "11.0", "true"] {
        let text = toml(&layers()).replacen("conductor = 11", &format!("conductor = {wrong}"), 1);
        let found = reason(read_layer_map(&text), "pdk::read_layer_map");
        assert!(found.starts_with("layers.toml: ") && found.contains("conductor"), "{wrong}: {found}");
    }
}
