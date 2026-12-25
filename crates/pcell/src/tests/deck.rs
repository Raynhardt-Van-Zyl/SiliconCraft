//! Synthetic technologies: the one of docs/pdk-package-format.md, and random ones.

use siliconcraft_geometry::Coord;
use siliconcraft_pdk::{
    BulkTap, DesignRule, DeviceDef, DeviceKind, GdsLayer, LayerDef, LayerId, LayerPurpose, MosLayout, PdkLock, Permission, Qualification, Rule,
    SizeLimits, SpiceDefinition, Technology, ViaDef,
};

use crate::MosParams;

pub const ACTIVE: LayerId = LayerId(1);
pub const GATE: LayerId = LayerId(2);
pub const NPLUS: LayerId = LayerId(3);
pub const PPLUS: LayerId = LayerId(4);
pub const NWELL: LayerId = LayerId(5);
pub const LOW_VT: LayerId = LayerId(6);
pub const TAP: LayerId = LayerId(7);
pub const CONTACT: LayerId = LayerId(10);
pub const METAL1: LayerId = LayerId(11);
pub const VIA1: LayerId = LayerId(12);
pub const METAL2: LayerId = LayerId(13);
pub const GATE_CUT: LayerId = LayerId(14);
pub const TAP_CUT: LayerId = LayerId(15);

pub fn width(layer: LayerId, width: Coord) -> DesignRule {
    DesignRule::MinWidth { layer, width }
}

pub fn spacing(layer: LayerId, other: LayerId, spacing: Coord) -> DesignRule {
    DesignRule::MinSpacing { layer, other: (other != layer).then_some(other), overlap: Permission::Forbidden, spacing }
}

pub fn enclosure(inner: LayerId, outer: LayerId, enclosure: Coord) -> DesignRule {
    DesignRule::MinEnclosure { inner, outer, inner_beside_outer: Permission::Forbidden, enclosure }
}

/// The same rule with the field that allows two layers to overlap, or one to lie beside the other. No other rule
/// has such a field.
pub fn allowed(mut rule: DesignRule) -> DesignRule {
    if let Some(permission) = permission(&mut rule) {
        *permission = Permission::Allowed;
    }
    rule
}

/// What a rule on two layers says about them.
pub fn permission(rule: &mut DesignRule) -> Option<&mut Permission> {
    match rule {
        DesignRule::MinSpacing { layer, other: Some(other), overlap, spacing: _ } => (layer != other).then_some(overlap),
        DesignRule::MinEnclosure { inner_beside_outer, .. } => Some(inner_beside_outer),
        _ => None,
    }
}

pub fn extension(layer: LayerId, over: LayerId, extension: Coord) -> DesignRule {
    DesignRule::MinExtension { layer, over, extension }
}

pub fn area(layer: LayerId, area_nm2: i128) -> DesignRule {
    DesignRule::MinArea { layer, area_nm2 }
}

pub fn rule(id: &str, rule: DesignRule) -> Rule {
    Rule { id: id.to_owned(), rule }
}

pub fn via(name: &str, [bottom, cut, top]: [LayerId; 3], cut_size: Coord, cut_spacing: Coord) -> ViaDef {
    ViaDef { name: name.to_owned(), bottom, cut, top, cut_size, cut_spacing }
}

fn layers() -> Vec<LayerDef> {
    let layers = [
        (ACTIVE, "active", LayerPurpose::Drawing, true),
        (GATE, "gate", LayerPurpose::Drawing, true),
        (NPLUS, "nplus", LayerPurpose::Drawing, false),
        (PPLUS, "pplus", LayerPurpose::Drawing, false),
        (NWELL, "nwell", LayerPurpose::Drawing, false),
        (LOW_VT, "low_vt", LayerPurpose::Marker, false),
        (TAP, "tap", LayerPurpose::Drawing, true),
        (CONTACT, "contact", LayerPurpose::Drawing, false),
        (METAL1, "metal1", LayerPurpose::Drawing, true),
        (VIA1, "via1", LayerPurpose::Drawing, false),
        (METAL2, "metal2", LayerPurpose::Drawing, true),
        (GATE_CUT, "gate_cut", LayerPurpose::Drawing, false),
        (TAP_CUT, "tap_cut", LayerPurpose::Drawing, false),
    ];
    layers
        .into_iter()
        .map(|(id, name, purpose, conducting)| LayerDef {
            id,
            name: name.to_owned(),
            gds: GdsLayer { layer: id.0 as u16, datatype: 0 },
            purpose,
            conducting,
            conductor: None,
        })
        .collect()
}

fn technology(grid: Coord, rules: Vec<Rule>, vias: Vec<ViaDef>, devices: Vec<DeviceDef>) -> Technology {
    Technology {
        name: "example".to_owned(),
        process: "Example process".to_owned(),
        lock: PdkLock { name: "example".to_owned(), version: "1.0.0".to_owned(), sha256: "0".repeat(64) },
        qualification: Qualification::Experimental,
        grid,
        layers: layers(),
        vias,
        rules,
        devices,
        corners: Vec::new(),
        parasitics: None,
    }
}

fn device(name: &str, kind: DeviceKind, layout: Option<MosLayout>) -> DeviceDef {
    let terminals: &[&str] = if layout.is_some() { &["d", "g", "s", "b"] } else { &["1", "2"] };
    DeviceDef {
        name: name.to_owned(),
        kind,
        spice_model: format!("{name}_model"),
        spice_definition: SpiceDefinition::Model,
        terminals: terminals.iter().map(|&name| name.to_owned()).collect(),
        parameters: Vec::new(),
        optional_parameters: Vec::new(),
        finger_count: None,
        layout,
    }
}

/// The rules of docs/pdk-package-format.md.
fn page_rules() -> Vec<Rule> {
    vec![
        rule("M1.width", width(METAL1, 30)),
        rule("M1.space", spacing(METAL1, METAL1, 70)),
        rule("M1.area", area(METAL1, 20_000)),
        rule("active.width", width(ACTIVE, 100)),
        rule("active.space", spacing(ACTIVE, ACTIVE, 120)),
        rule("active.over_gate", extension(ACTIVE, GATE, 90)),
        rule("gate.width", width(GATE, 100)),
        rule("gate.space", spacing(GATE, GATE, 110)),
        rule("gate.active_space", allowed(spacing(GATE, ACTIVE, 40))),
        rule("gate.end_cap", extension(GATE, ACTIVE, 65)),
        rule("contact.gate_space", allowed(spacing(CONTACT, GATE, 45))),
        rule("contact.active_space", allowed(spacing(CONTACT, ACTIVE, 55))),
        rule("contact.in_active", allowed(enclosure(CONTACT, ACTIVE, 20))),
        rule("contact.in_gate", allowed(enclosure(CONTACT, GATE, 25))),
        rule("contact.landing", DesignRule::Unsupported { description: LANDING.to_owned() }),
        rule("contact.in_metal1", enclosure(CONTACT, METAL1, 10)),
        rule("nplus.width", width(NPLUS, 150)),
        rule("nplus.space", spacing(NPLUS, NPLUS, 80)),
        rule("nplus.active_space", allowed(spacing(NPLUS, ACTIVE, 60))),
        rule("nplus.of_active", allowed(enclosure(ACTIVE, NPLUS, 30))),
        rule("pplus.width", width(PPLUS, 150)),
        rule("pplus.space", spacing(PPLUS, PPLUS, 80)),
        rule("pplus.active_space", allowed(spacing(PPLUS, ACTIVE, 60))),
        rule("pplus.of_active", allowed(enclosure(ACTIVE, PPLUS, 30))),
        rule("nplus.pplus_space", spacing(NPLUS, PPLUS, 0)),
        rule("nwell.width", width(NWELL, 300)),
        rule("nwell.of_active", allowed(enclosure(ACTIVE, NWELL, 100))),
        rule("low_vt.width", width(LOW_VT, 100)),
        rule("low_vt.of_active", allowed(enclosure(ACTIVE, LOW_VT, 40))),
    ]
}

/// The rule of the page that no DRC of this project can check.
const LANDING: &str = "Every contact lies on exactly one of active and gate";

/// The package of docs/pdk-package-format.md.
pub fn page_deck() -> Technology {
    let layout = |implant, tap_implant| MosLayout {
        active: ACTIVE,
        gate: GATE,
        implant: Some(implant),
        well: None,
        markers: Vec::new(),
        source_drain_via: "active_contact".to_owned(),
        gate_via: "gate_contact".to_owned(),
        bulk_tap: Some(BulkTap { active: ACTIVE, implant: Some(tap_implant), via: "active_contact".to_owned(), abutted_min: None }),
        width: SizeLimits { min: 200, max: Some(10_000) },
        length: SizeLimits { min: 100, max: None },
    };
    let pmos = MosLayout {
        well: Some(NWELL),
        markers: vec![LOW_VT],
        width: SizeLimits { min: 300, max: None },
        length: SizeLimits { min: 150, max: None },
        ..layout(PPLUS, NPLUS)
    };
    let vias = vec![
        via("active_contact", [ACTIVE, CONTACT, METAL1], 50, 60),
        via("gate_contact", [GATE, CONTACT, METAL1], 50, 60),
        via("via12", [METAL1, VIA1, METAL2], 20, 10),
    ];
    let devices = vec![
        device("nmos_core", DeviceKind::Nmos, Some(layout(NPLUS, PPLUS))),
        device("pmos_low_vt", DeviceKind::Pmos, Some(pmos)),
        device("gate_resistor", DeviceKind::Resistor, None),
    ];
    technology(5, page_rules(), vias, devices)
}

/// The page's technology, whose NMOS bulk tap has an active layer and a cut layer of its own. No rule of the
/// transistor stands in for one of the tap here.
pub fn separate_tap_deck() -> Technology {
    let mut technology = page_deck();
    technology.vias.push(via("tap_contact", [TAP, TAP_CUT, METAL1], 50, 60));
    let layout = technology.devices[0].layout.as_mut().unwrap();
    layout.bulk_tap = Some(BulkTap { active: TAP, implant: Some(PPLUS), via: "tap_contact".to_owned(), abutted_min: None });
    technology.rules.extend([
        rule("tap.width", width(TAP, 100)),
        rule("tap.space", spacing(TAP, TAP, 120)),
        rule("tap.active_space", spacing(TAP, ACTIVE, 120)),
        rule("tap.gate_space", spacing(TAP, GATE, 40)),
        rule("tap.nplus_space", spacing(TAP, NPLUS, 60)),
        rule("tap.in_pplus", enclosure(TAP, PPLUS, 30)),
        rule("tap_cut.in_tap", enclosure(TAP_CUT, TAP, 20)),
        rule("tap_cut.in_metal1", enclosure(TAP_CUT, METAL1, 10)),
    ]);
    technology
}

pub fn nmos_params(finger_width: Coord, length: Coord, fingers: u32, multiplier: u32, bulk_contact: bool) -> MosParams {
    MosParams { device: "nmos_core".to_owned(), finger_width, length, fingers, multiplier, bulk_contact }
}

pub fn pmos_params(finger_width: Coord, length: Coord) -> MosParams {
    MosParams { device: "pmos_low_vt".to_owned(), ..nmos_params(finger_width, length, 1, 1, true) }
}

/// Replace the rule with this ID, or add it.
pub fn with_rule(mut technology: Technology, id: &str, rule: DesignRule) -> Technology {
    technology.rules.retain(|existing| existing.id != id);
    technology.rules.push(Rule { id: id.to_owned(), rule });
    technology
}

/// Random numbers that proptest can shrink towards the lowest choice.
pub struct Dice(std::vec::IntoIter<u32>);

impl Dice {
    pub fn new(rolls: Vec<u32>) -> Self {
        Self(rolls.into_iter())
    }

    pub fn roll(&mut self, low: Coord, high: Coord) -> Coord {
        low + Coord::from(self.0.next().unwrap_or(0)) % (high - low + 1)
    }

    /// A roll of 0 says no.
    pub fn chance(&mut self, percent: Coord) -> bool {
        self.roll(0, 99) >= 100 - percent
    }

    fn pick<T: Copy>(&mut self, choices: &[T]) -> T {
        choices[self.roll(0, choices.len() as Coord - 1) as usize]
    }
}

/// A kind of cell that a random deck has to permit.
#[derive(Debug, Clone, Copy)]
pub enum Drawn<'a> {
    Transistor,
    Ring,
    /// An array of the via with this name.
    Array(&'a str),
}

/// The shapes of a cell of the device "x", as an engineer would list them from the drawing: the layer of each kind
/// of shape and the other layers that lie on or under it somewhere. This doesn't ask the generators.
fn stacks(technology: &Technology, drawn: Drawn) -> Vec<(LayerId, Vec<LayerId>)> {
    let layout = technology.devices[0].layout.as_ref().unwrap();
    let tap = layout.bulk_tap.as_ref().unwrap();
    let cut = |name: &str| technology.via(name).unwrap().cut;
    let covers = || layout.well.into_iter().chain(layout.markers.iter().copied());
    match drawn {
        Drawn::Transistor => {
            let device: Vec<_> = layout.implant.into_iter().chain(covers()).collect();
            let bulk: Vec<_> = tap.implant.into_iter().chain(covers()).collect();
            vec![
                (ACTIVE, [&[GATE, cut("sd"), METAL1], &device[..]].concat()),
                (GATE, [&[ACTIVE, cut("g"), METAL1], &device[..]].concat()),
                (cut("sd"), [&[ACTIVE, METAL1], &device[..]].concat()),
                (cut("g"), vec![GATE, METAL1]),
                (tap.active, [&[cut("t"), METAL1], &bulk[..]].concat()),
                (cut("t"), [&[tap.active, METAL1], &bulk[..]].concat()),
            ]
        }
        // Neither the device's own implant nor its markers.
        Drawn::Ring => {
            let bulk: Vec<_> = tap.implant.into_iter().chain(layout.well).collect();
            vec![(tap.active, [&[cut("t"), METAL1], &bulk[..]].concat()), (cut("t"), [&[tap.active, METAL1], &bulk[..]].concat())]
        }
        // Two conductors and the cuts.
        Drawn::Array(name) => {
            let via = technology.via(name).unwrap();
            vec![(via.bottom, vec![via.cut, via.top]), (via.cut, vec![via.bottom, via.top])]
        }
    }
}

/// The deck with a permission wherever this kind of cell needs one, and a random meaning in every other rule on two
/// layers.
pub fn with_meanings(mut technology: Technology, drawn: Drawn, dice: &mut Dice) -> Technology {
    let stacks = stacks(&technology, drawn);
    let shapes_on = |layer: LayerId| stacks.iter().filter(move |(id, _)| *id == layer);
    for declared in &mut technology.rules {
        let needed = match declared.rule {
            DesignRule::MinSpacing { layer, other: Some(other), .. } => {
                shapes_on(layer).any(|(_, near)| near.contains(&other)) || shapes_on(other).any(|(_, near)| near.contains(&layer))
            }
            DesignRule::MinEnclosure { inner, outer, .. } => shapes_on(inner).any(|(_, near)| !near.contains(&outer)),
            _ => false,
        };
        if needed || dice.chance(50) {
            declared.rule = allowed(declared.rule.clone());
        }
    }
    technology
}

/// How many rules on two layers a cell meets with each meaning: a spacing without and with the permission, then an
/// enclosure without and with it. Only rules whose layers the cell draws count.
pub fn meanings(technology: &Technology, measured: &[String]) -> [usize; 4] {
    let mut counts = [0; 4];
    for declared in technology.rules.iter().filter(|rule| measured.contains(&rule.id)) {
        let kind = usize::from(matches!(declared.rule, DesignRule::MinEnclosure { .. }));
        if let Some(permission) = permission(&mut declared.rule.clone()) {
            counts[2 * kind + usize::from(*permission == Permission::Allowed)] += 1;
        }
    }
    counts
}

/// A random process with one MOS device named "x", whose rule values allow every ordinary transistor and
/// ring. Values are off the grid, rules appear twice or with their layers swapped, enclosures are given
/// either way, and layers are shared or separate. No rule gives a permission yet: see [`with_meanings`].
pub fn random_deck(dice: &mut Dice) -> Technology {
    let grid = dice.pick(&[1, 2, 5]);
    let separate_gate_cut = dice.chance(40);
    let separate_tap = dice.chance(35);
    let separate_tap_cut = dice.chance(35);
    let (gate_cut, tap) = (if separate_gate_cut { GATE_CUT } else { CONTACT }, if separate_tap { TAP } else { ACTIVE });
    let tap_cut = if separate_tap_cut { TAP_CUT } else { CONTACT };
    let kind = if dice.chance(50) { DeviceKind::Pmos } else { DeviceKind::Nmos };
    let implant = (!dice.chance(15)).then_some(NPLUS);
    // A tap on the same active layer needs one of the implants to tell it from the source and drain.
    let tap_implant = (!((separate_tap || implant.is_some()) && dice.chance(25))).then_some(PPLUS);
    let well = (kind == DeviceKind::Pmos || dice.chance(20)).then_some(NWELL);
    let markers = if dice.chance(40) { vec![LOW_VT] } else { Vec::new() };

    let vias = [("sd", ACTIVE, CONTACT), ("g", GATE, gate_cut), ("t", tap, tap_cut)]
        .map(|(name, bottom, cut)| via(name, [bottom, cut, METAL1], dice.roll(2, 6) * grid, dice.roll(grid, 6 * grid)));

    let mut declared = Vec::new();
    let covers: Vec<_> = well.into_iter().chain(markers.iter().copied()).collect();
    let mut widths = vec![ACTIVE, GATE, METAL1];
    widths.extend(implant.into_iter().chain(tap_implant).chain(covers.iter().copied()).chain(separate_tap.then_some(TAP)));
    for layer in widths {
        declared.push(width(layer, dice.roll(grid, 14 * grid)));
    }
    let mut pairs = vec![(ACTIVE, ACTIVE), (GATE, GATE), (METAL1, METAL1), (GATE, ACTIVE), (CONTACT, GATE), (gate_cut, ACTIVE)];
    pairs.extend([(tap, tap), (tap, ACTIVE), (GATE, tap)]);
    pairs.extend(dice.chance(30).then_some((CONTACT, CONTACT)));
    pairs.extend(dice.chance(30).then_some((METAL1, METAL1)));
    let mut implants = Vec::new();
    implants.extend(implant.map(|implant| (implant, tap)));
    implants.extend(tap_implant.map(|implant| (implant, ACTIVE)));
    implants.extend(implant.zip(tap_implant));
    implants.extend(tap_implant.map(|implant| (implant, implant)));
    for (index, (a, b)) in pairs.iter().chain(&implants).copied().enumerate() {
        let (a, b) = if dice.chance(50) { (b, a) } else { (a, b) };
        let least = if index < pairs.len() { 1 } else { 0 };
        declared.push(spacing(a, b, dice.roll(least, 10 * grid)));
    }
    let mut enclosures = vec![(CONTACT, ACTIVE), (CONTACT, METAL1), (gate_cut, GATE), (gate_cut, METAL1), (tap_cut, tap), (tap_cut, METAL1)];
    for outer in implant.into_iter().chain(covers.iter().copied()) {
        enclosures.push((ACTIVE, outer));
        if dice.chance(25) {
            enclosures.push((GATE, outer));
        }
    }
    enclosures.extend(tap_implant.into_iter().chain(covers.iter().copied()).map(|outer| (tap, outer)));
    for (inner, outer) in enclosures {
        let value = dice.roll(0, 5 * grid);
        declared.push(if dice.chance(20) { extension(outer, inner, value) } else { enclosure(inner, outer, value) });
    }
    declared.push(extension(GATE, ACTIVE, dice.roll(1, 7 * grid)));
    if dice.chance(50) {
        declared.push(extension(ACTIVE, GATE, dice.roll(1, 14 * grid)));
    }
    for layer in [METAL1].into_iter().chain(implant).chain(tap_implant).chain(covers) {
        if dice.chance(40) {
            declared.push(area(layer, i128::from(dice.roll(1, 600) * grid * grid)));
        }
    }
    let mut rules: Vec<_> = declared.into_iter().enumerate().map(|(index, declared)| rule(&format!("R{index}"), declared)).collect();
    // The two kinds that nobody checks.
    rules.insert(rules.len() / 2, rule("antenna", DesignRule::Unsupported { description: "gate area to metal area".to_owned() }));
    rules.push(rule("fill", DesignRule::Density { layer: METAL1, min_percent: 20, max_percent: 80, window: 100 * grid }));

    let layout = MosLayout {
        active: ACTIVE,
        gate: GATE,
        implant,
        well,
        markers,
        source_drain_via: "sd".to_owned(),
        gate_via: "g".to_owned(),
        bulk_tap: Some(BulkTap { active: tap, implant: tap_implant, via: "t".to_owned(), abutted_min: None }),
        width: SizeLimits { min: dice.roll(1, 10) * grid, max: None },
        length: SizeLimits { min: dice.roll(1, 10) * grid, max: None },
    };
    technology(grid, rules, vias.into(), vec![device("x", kind, Some(layout))])
}

/// A rule on two layers that has nothing to do with how a transistor is drawn, with either meaning.
pub fn odd_rule(dice: &mut Dice, grid: Coord) -> DesignRule {
    const LAYERS: [LayerId; 11] = [ACTIVE, GATE, NPLUS, PPLUS, NWELL, LOW_VT, TAP, CONTACT, METAL1, GATE_CUT, TAP_CUT];
    let first = dice.roll(0, 10) as usize;
    let second = (first + dice.roll(1, 10) as usize) % 11;
    let value = dice.roll(0, 10 * grid);
    let odd = match dice.roll(0, 2) {
        0 => spacing(LAYERS[first], LAYERS[second], value),
        1 => enclosure(LAYERS[first], LAYERS[second], value),
        _ => extension(LAYERS[first], LAYERS[second], value),
    };
    if dice.chance(50) { allowed(odd) } else { odd }
}
