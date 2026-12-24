//! Compare extraction with a slow model on a small grid, for random layouts in all orientations.
//!
//! The model shares no code with the implementation. It fills unit squares and never merges rectangles, asks
//! connectivity or uses regions.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use proptest::prelude::*;
use proptest::test_runner::{Config, RngAlgorithm, TestCaseResult, TestRng, TestRunner};
use siliconcraft_pdk::{BulkTap, ViaDef};

use super::*;

type Square = (Coord, Coord);
type Squares = BTreeSet<Square>;
type Shape = (LayerId, Rect);

const ACTIVES: [LayerId; 2] = [ACTIVE, TAP];
const GATES: [LayerId; 2] = [GATE, GATE2];
const WELLS: [LayerId; 3] = [NWELL, DEEP_NWELL, PWELL];
const COVERS: [LayerId; 7] = [NPLUS, PPLUS, NWELL, LOW_VT, DEEP_NWELL, PWELL, THICK];

/// Devices that differ in every way a declaration can, with sizes of a few nanometres.
fn small() -> Technology {
    let mut technology = documented();
    for (layer, conducting) in [(TAP, true), (GATE2, true), (DEEP_NWELL, false), (PWELL, false), (THICK, false)] {
        declare(&mut technology, layer, conducting);
    }
    for (name, bottom) in [("tap_contact", TAP), ("gate2_contact", GATE2)] {
        technology.vias.push(ViaDef { name: name.into(), bottom, ..technology.vias[0].clone() });
    }
    let (nmos, pmos) = (technology.devices[0].clone(), technology.devices[1].clone());
    let mut add = |like: &DeviceDef, name: &str, change: &dyn Fn(&mut siliconcraft_pdk::MosLayout)| {
        let mut device = like.clone();
        (device.name, device.spice_model) = (name.into(), name.into());
        change(device.layout.as_mut().unwrap());
        technology.devices.push(device);
    };
    add(&nmos, "nmos_a", &|layout| layout.gate = GATE2);
    add(&nmos, "nmos_b", &|layout| layout.gate = GATE2);
    add(&nmos, "nmos_thick", &|layout| layout.markers = vec![THICK]);
    add(&nmos, "nmos_tap", &|layout| {
        layout.markers = vec![LOW_VT];
        layout.bulk_tap = Some(BulkTap { active: TAP, implant: Some(PPLUS), via: "tap_contact".into(), abutted_min: None });
    });
    add(&nmos, "nmos_in_well", &|layout| layout.well = Some(PWELL));
    add(&pmos, "pmos_deep", &|layout| layout.well = Some(DEEP_NWELL));
    for device in &mut technology.devices {
        if let Some(layout) = &mut device.layout {
            layout.width = SizeLimits { min: 2, max: Some(6) };
            layout.length = SizeLimits { min: 1, max: if device.name == "nmos_core" { None } else { Some(3) } };
        }
        if device.name == "nmos_in_well" {
            device.parameters = vec!["W".into()];
        }
    }
    technology
}

/// The same devices, of which two kinds of tap may abut other diffusion. That of a p-well may not, on the same layer.
fn small_abutted() -> Technology {
    let mut technology = small();
    for layout in technology.devices.iter_mut().filter_map(|device| device.layout.as_mut()) {
        let min = match layout.well {
            None => Some(2),
            Some(NWELL) => Some(3),
            Some(_) => None,
        };
        if let Some(tap) = layout.bulk_tap.as_mut().filter(|tap| tap.active == layout.active) {
            tap.abutted_min = min;
        }
    }
    technology
}

fn beside((x, y): Square) -> [Square; 4] {
    [(x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)]
}

/// The groups of squares that connect over their sides, by lowest and then leftmost square.
fn groups(squares: &Squares) -> Vec<Squares> {
    let mut left = squares.clone();
    let mut groups = Vec::new();
    while let Some(first) = left.iter().copied().min_by_key(|&(x, y)| (y, x)) {
        let (mut group, mut pending) = (Squares::new(), vec![first]);
        while let Some(square) = pending.pop() {
            if left.remove(&square) {
                group.insert(square);
                pending.extend(beside(square));
            }
        }
        groups.push(group);
    }
    groups
}

fn bounds(squares: &Squares) -> Rect {
    let of = |along: fn(&Square) -> Coord| (squares.iter().map(along).min().unwrap(), squares.iter().map(along).max().unwrap() + 1);
    let ((x0, x1), (y0, y1)) = (of(|square| square.0), of(|square| square.1));
    rect(x0, y0, x1, y1)
}

fn squares(area: &Rect) -> impl Iterator<Item = Square> {
    let (x, y) = (area.min.x..area.max.x, area.min.y..area.max.y);
    x.flat_map(move |x| y.clone().map(move |y| (x, y)))
}

/// A net of the model: a conductor by its lowest site, or the own net of a body without a decided one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Net {
    Site(LayerId, Square),
    Body(usize),
}

/// What the model expects. Nets in problems are left out, and are compared through the devices and bodies.
#[derive(Debug, Default)]
struct Expected {
    /// Each device without its name, and the nets of drain, gate, source and bulk.
    devices: Vec<(ExtractedDevice, [Net; 4])>,
    findings: Vec<Finding>,
    /// The number of taps and devices of each body, and its net.
    bodies: Vec<(usize, usize, Net)>,
    /// Every connected piece of active under gates, by its box.
    channels: Vec<Place>,
    idle: usize,
    shorted: usize,
    sites: BTreeMap<(LayerId, Square), Net>,
}

fn model(shapes: &[Shape], labels: &[(LayerId, Point, &str)], technology: &Technology) -> Expected {
    let mut on: BTreeMap<LayerId, Squares> = BTreeMap::new();
    for (layer, area) in shapes {
        on.entry(*layer).or_default().extend(squares(area));
    }
    let empty = Squares::new();
    let on = |layer: LayerId| on.get(&layer).unwrap_or(&empty);
    let gated: Squares = GATES.iter().flat_map(|&gate| on(gate).iter().copied()).collect();

    // Nets: fill over the sides on one layer and through contacts, with no active under a gate.
    let mut sites: BTreeSet<(LayerId, Square)> = BTreeSet::new();
    for layer in [ACTIVE, TAP, GATE, GATE2, METAL1] {
        let is_conductor = |square: &&Square| !ACTIVES.contains(&layer) || !gated.contains(*square);
        sites.extend(on(layer).iter().filter(is_conductor).map(|&square| (layer, square)));
    }
    let mut expected = Expected::default();
    let mut joined: BTreeMap<(LayerId, Square), Vec<(LayerId, Square)>> = BTreeMap::new();
    for (_, area) in shapes.iter().filter(|(layer, _)| *layer == CONTACT) {
        let under = |layer: LayerId| squares(area).map(|square| (layer, square)).filter(|site| sites.contains(site)).collect::<Vec<_>>();
        let metal = under(METAL1);
        let below: Vec<_> = [ACTIVE, TAP, GATE, GATE2].into_iter().flat_map(under).collect();
        if metal.is_empty() || below.is_empty() {
            expected.findings.push(Finding { problem: Problem::DanglingCut, places: vec![Place { layer: CONTACT, area: *area }] });
            continue;
        }
        for site in below.into_iter().chain(metal.iter().copied()) {
            joined.entry(metal[0]).or_default().push(site);
            joined.entry(site).or_default().push(metal[0]);
        }
    }
    let mut layers_of: BTreeMap<Net, BTreeSet<LayerId>> = BTreeMap::new();
    for &first in &sites {
        let net = Net::Site(first.0, first.1);
        let mut pending = vec![first];
        while let Some(site) = pending.pop() {
            if !sites.contains(&site) || expected.sites.contains_key(&site) {
                continue;
            }
            expected.sites.insert(site, net);
            layers_of.entry(net).or_default().insert(site.0);
            pending.extend(beside(site.1).map(|square| (site.0, square)));
            pending.extend(joined.get(&site).into_iter().flatten().copied());
        }
    }
    let net_at = |layer: LayerId, group: &Squares| expected.sites[&(layer, *group.first().unwrap())];

    // Names. A label is on the net of the squares around its anchor, if they agree.
    let mut names: BTreeMap<Net, BTreeMap<String, Vec<&str>>> = BTreeMap::new();
    let mut findings = Vec::new();
    for &(layer, at, text) in labels {
        let around = [(0, 0), (-1, 0), (0, -1), (-1, -1)].map(|(dx, dy)| (layer, (at.x + dx, at.y + dy)));
        let nets: BTreeSet<Net> = around.iter().filter_map(|site| expected.sites.get(site)).copied().collect();
        if nets.len() == 1 {
            // Two words for one name.
            let name = if text.to_lowercase() == "gnd" { "0".to_owned() } else { text.to_lowercase() };
            names.entry(*nets.first().unwrap()).or_default().entry(name).or_default().push(text);
        } else {
            findings.push(Finding {
                problem: Problem::LooseLabel { text: text.into(), conductor: None },
                places: vec![Place { layer, area: Rect { min: at, max: at } }],
            });
        }
    }
    let is_connected = |net: Net| layers_of[&net].len() > 1 || names.contains_key(&net);
    for names in names.values().filter(|names| names.len() > 1) {
        let mut names: Vec<_> = names.values().map(|spellings| (*spellings.iter().min().unwrap()).to_owned()).collect();
        names.sort_unstable();
        findings.push(Finding { problem: Problem::Short { net: 0, names }, places: vec![] });
    }
    let folded: BTreeSet<&String> = names.values().flat_map(BTreeMap::keys).collect();
    for name in folded {
        let nets: Vec<_> = names.values().filter_map(|names| names.get(name)).collect();
        if nets.len() > 1 {
            // Of each net the first spelling. If some are 0 and some are not, those are two names.
            let firsts: BTreeSet<&str> = nets.iter().map(|spellings| *spellings.iter().min().unwrap()).collect();
            let zero = firsts.contains("0").then_some("0");
            let word = firsts.iter().copied().find(|name| *name != "0");
            let problem = match (zero, word) {
                (Some(zero), Some(word)) => Problem::GroundOnSeveralNets { names: vec![zero.into(), word.into()], nets: vec![] },
                (name, other) => Problem::NameOnSeveralNets { name: name.or(other).unwrap().into(), nets: vec![] },
            };
            findings.push(Finding { problem, places: vec![] });
        }
    }

    // Wells and the substrate.
    let mut bodies: Vec<(Option<LayerId>, Squares)> = vec![(None, Squares::new())];
    for well in WELLS {
        bodies.extend(groups(on(well)).into_iter().map(|group| (Some(well), group)));
    }
    let body_at = |well: Option<LayerId>, square: &Square| {
        well.map_or(0, |well| bodies.iter().position(|(layer, group)| *layer == Some(well) && group.contains(square)).unwrap())
    };
    let mut taps: Vec<Vec<(Net, Place)>> = vec![Vec::new(); bodies.len()];
    let mut inside = vec![0; bodies.len()];

    let state = |parts: &[&Squares], covers: &[LayerId]| {
        let (mut whole, mut part) = (Vec::new(), Vec::new());
        for &layer in covers {
            let all: usize = parts.iter().map(|group| group.len()).sum();
            match parts.iter().flat_map(|group| group.iter()).filter(|square| on(layer).contains(square)).count() {
                0 => {}
                count if count == all => whole.push(layer),
                _ => part.push(layer),
            }
        }
        (whole, part)
    };
    let sorted = |layers: Vec<Option<LayerId>>| layers.into_iter().flatten().collect::<BTreeSet<_>>().into_iter().collect::<Vec<_>>();
    let layouts: Vec<_> = technology.devices.iter().filter_map(|device| device.layout.as_ref().map(|layout| (device, layout))).collect();
    let mut devices = Vec::new();
    for active in ACTIVES {
        let other = if active == ACTIVE { TAP } else { ACTIVE };
        let meets =
            |group: &Squares| group.iter().any(|&square| on(other).contains(&square) || beside(square).iter().any(|next| on(other).contains(next)));
        // Each conductor, and for each of its pieces under one set of implants which conductor it is of.
        let conductors = groups(&on(active).difference(&gated).copied().collect());
        let may_abut =
            layouts.iter().any(|(_, layout)| layout.bulk_tap.as_ref().is_some_and(|tap| tap.active == active && tap.abutted_min.is_some()));
        let mut pieces: Vec<Squares> = Vec::new();
        let mut conductor_of = Vec::new();
        for (conductor, all) in conductors.iter().enumerate() {
            let mut by_implants: BTreeMap<Vec<bool>, Squares> = BTreeMap::new();
            for &square in all {
                let implants = [NPLUS, PPLUS].map(|implant| may_abut && on(implant).contains(&square));
                by_implants.entry(implants.to_vec()).or_default().insert(square);
            }
            pieces.extend(by_implants.values().flat_map(groups));
            conductor_of.resize(pieces.len(), conductor);
        }
        let mut used = BTreeSet::new();
        for channel in groups(&on(active).intersection(&gated).copied().collect()) {
            let area = bounds(&channel);
            expected.channels.push(Place { layer: active, area });
            // For each side, the squares of the channel along it and those that have diffusion next to them.
            let piece_at = |square: &Square| pieces.iter().position(|piece| piece.contains(square));
            let sides = [(-1, 0), (1, 0), (0, -1), (0, 1)].map(|(dx, dy)| {
                let along: Vec<_> = channel.iter().map(|&(x, y)| (x + dx, y + dy)).filter(|next| !channel.contains(next)).collect();
                (along.len(), along.iter().filter_map(piece_at).collect::<Vec<_>>())
            });
            used.extend(sides.iter().flat_map(|(_, pieces)| pieces.iter().copied()));
            let mut report = |problem| findings.push(Finding { problem, places: vec![Place { layer: active, area }] });
            if squares(&area).count() != channel.len() {
                report(Problem::ChannelNotRectangle);
                continue;
            }
            let gates: Vec<_> = GATES.into_iter().filter(|&gate| !on(gate).is_disjoint(&channel)).collect();
            let &[gate] = &gates[..] else {
                report(Problem::SeveralGates { gates });
                continue;
            };
            let full = [0, 1, 2, 3].map(|side| sides[side].0 == sides[side].1.len());
            let open = [0, 1, 2, 3].map(|side| sides[side].1.is_empty());
            let (low, high) = match (full, open) {
                ([true, true, ..], [.., true, true]) => (0, 1),
                ([.., true, true], [true, true, ..]) => (2, 3),
                _ => {
                    let count = |test: &dyn Fn(usize) -> bool| (0..4).filter(|&side| test(side)).count() as u8;
                    report(Problem::ChannelSides { full: count(&|side| full[side]), partial: count(&|side| !full[side] && !open[side]) });
                    continue;
                }
            };
            let (source, drain) = (&pieces[sides[low].1[0]], &pieces[sides[high].1[0]]);
            let ends: BTreeSet<usize> = sides[low].1.iter().chain(&sides[high].1).copied().collect();
            // All that is one conductor with the source or the drain has to be in one body.
            let around: Vec<_> = ends.iter().map(|&piece| &conductors[conductor_of[piece]]).collect();
            let parts: Vec<_> = ends.into_iter().map(|piece| &pieces[piece]).chain([&channel]).collect();
            if parts.iter().any(|part| meets(part)) {
                report(Problem::DiffusionLayersMeet { other });
                continue;
            }
            let (whole, mut part) = state(&parts, &COVERS);
            part.extend(around.iter().flat_map(|conductor| state(&[conductor], &WELLS).1));
            if !part.is_empty() {
                report(Problem::PartlyCovered { by: sorted(part.into_iter().map(Some).collect()) });
                continue;
            }
            let fits = |(_, layout): &&(&DeviceDef, &MosLayout)| {
                let layers = [layout.implant, layout.well].into_iter().chain(layout.markers.iter().map(|&marker| Some(marker)));
                layout.active == active && layout.gate == gate && sorted(layers.collect()) == whole
            };
            let fitting: Vec<_> = layouts.iter().filter(fits).collect();
            let &[&(device, layout)] = &fitting[..] else {
                report(match &fitting[..] {
                    [] => Problem::NoSuchDevice { covers: whole },
                    several => Problem::SeveralDevices { devices: several.iter().map(|(device, _)| device.name.clone()).collect() },
                });
                continue;
            };
            let (width, length) = (sides[low].0 as u64, (channel.len() / sides[low].0) as u64);
            let is_outside = |size: u64, limits: SizeLimits| (size as i64) < limits.min || limits.max.is_some_and(|max| size as i64 > max);
            if is_outside(width, layout.width) || is_outside(length, layout.length) {
                report(Problem::OutsideLimits { device: device.name.clone(), width, length });
            }
            if device.parameters == ["W"] {
                report(Problem::SizeNotInNetlist { device: device.name.clone(), size: "l" });
            }
            let body = body_at(layout.well, channel.first().unwrap());
            inside[body] += 1;
            let nets = [net_at(active, drain), net_at(gate, &channel), net_at(active, source), Net::Body(body)];
            let device = device.name.clone();
            devices.push((ExtractedDevice { name: String::new(), device, active, gate, channel: area, width, length, body }, nets));
        }
        // Every piece alone, then those that need a tap beside them.
        let mut idle = BTreeSet::new();
        let (mut abutted, mut junctions) = (Vec::new(), Vec::new());
        for (number, piece) in pieces.iter().enumerate().filter(|(number, _)| !used.contains(number)) {
            let net = net_at(active, piece);
            let own = |other: &usize| conductor_of[*other] == conductor_of[number];
            if !is_connected(net) && !used.iter().any(own) {
                idle.insert(conductor_of[number]);
                continue;
            }
            let place = Place { layer: active, area: bounds(piece) };
            let mut report = |problem| findings.push(Finding { problem, places: vec![place] });
            let (whole, part) = state(&[piece], &[NPLUS, PPLUS, NWELL, DEEP_NWELL, PWELL]);
            let tap = layouts.iter().find_map(|(_, layout)| {
                let tap = layout.bulk_tap.as_ref().unwrap();
                (tap.active == active && sorted(vec![tap.implant, layout.well]) == whole).then_some(tap.abutted_min)
            });
            let well = whole.iter().copied().find(|layer| WELLS.contains(layer));
            let is_alone = conductors[conductor_of[number]].len() == piece.len();
            let holds = |side: Coord| piece.iter().any(|&(x, y)| squares(&rect(x, y, x + side, y + side)).all(|square| piece.contains(&square)));
            let (exact, unsure) = state(&[piece], &COVERS);
            let source = |(_, layout): &(&DeviceDef, &MosLayout)| {
                let layers = [layout.implant, layout.well].into_iter().chain(layout.markers.iter().map(|&marker| Some(marker)));
                layout.active == active && sorted(layers.collect()) == exact && unsure.is_empty()
            };
            if meets(piece) {
                report(Problem::DiffusionLayersMeet { other });
            } else if !part.is_empty() {
                report(Problem::PartlyCovered { by: part });
            } else if let Some(min) = tap {
                if is_alone || min.is_some_and(holds) {
                    let body = body_at(well, piece.first().unwrap());
                    taps[body].push((net, place));
                    if !is_alone {
                        abutted.push((piece, body));
                    }
                } else {
                    // Every layer over some whole pieces of the conductor and not over others.
                    let all: Vec<_> =
                        pieces.iter().zip(&conductor_of).filter(|(_, of)| **of == conductor_of[number]).map(|(piece, _)| piece).collect();
                    let over = |layer: &LayerId| all.iter().filter(|piece| state(&[piece], &[*layer]).0 == [*layer]).count();
                    report(Problem::PartlyCovered { by: COVERS.into_iter().filter(|layer| (1..all.len()).contains(&over(layer))).collect() });
                }
            } else if !is_alone && layouts.iter().any(source) {
                junctions.push((piece, body_at(well, piece.first().unwrap()), whole, place));
            } else {
                report(Problem::UnexplainedDiffusion { covers: whole });
            }
        }
        expected.idle += idle.len();
        for (piece, body, covers, place) in junctions {
            let touches = |tap: &Squares| piece.iter().any(|&square| beside(square).iter().any(|next| tap.contains(next)));
            if abutted.iter().any(|(tap, of)| *of == body && touches(tap)) {
                expected.shorted += 1;
            } else {
                findings.push(Finding { problem: Problem::UnexplainedDiffusion { covers }, places: vec![place] });
            }
        }
    }

    // The net of each body, and bodies that are one piece of silicon.
    let nets_of = |body: usize| taps[body].iter().map(|(net, _)| *net).collect::<BTreeSet<_>>();
    for (body, (layer, group)) in bodies.iter().enumerate() {
        let nets = nets_of(body);
        let net = if nets.len() == 1 { *nets.first().unwrap() } else { Net::Body(body) };
        expected.bodies.push((taps[body].len(), inside[body], net));
        if nets.is_empty() && inside[body] > 0 {
            let place = layer.map(|layer| Place { layer, area: bounds(group) });
            findings.push(Finding { problem: Problem::BodyWithoutTap { body }, places: place.into_iter().collect() });
        } else if nets.len() > 1 {
            findings.push(Finding { problem: Problem::TapsDisagree { body, nets: vec![] }, places: vec![] });
        }
    }
    let is_p = |body: usize| [None, Some(PWELL)].contains(&bodies[body].0);
    let touch = |a: usize, b: usize| {
        let (one, other) = (&bodies[a].1, &bodies[b].1);
        one.iter().any(|&square| other.contains(&square) || beside(square).iter().any(|next| other.contains(next)))
    };
    let mut group: Vec<usize> = (0..bodies.len()).collect();
    for _ in 0..bodies.len() {
        for (a, b) in (0..bodies.len()).flat_map(|a| (0..bodies.len()).map(move |b| (a, b))) {
            if (is_p(a) && is_p(b)) || (!is_p(a) && !is_p(b) && touch(a, b)) {
                let low = group[a].min(group[b]);
                (group[a], group[b]) = (low, low);
            }
        }
    }
    for first in 0..bodies.len() {
        let members: Vec<_> = (0..bodies.len()).filter(|&body| group[body] == first && nets_of(body).len() == 1).collect();
        let nets: BTreeSet<_> = members.iter().flat_map(|&body| nets_of(body)).collect();
        if nets.len() > 1 {
            let places = members.iter().filter_map(|&body| bodies[body].0.map(|layer| Place { layer, area: bounds(&bodies[body].1) })).collect();
            findings.push(Finding { problem: Problem::BodiesNotIsolated { bodies: members, nets: vec![] }, places });
        }
    }
    for (_, nets) in &mut devices {
        if let Net::Body(body) = nets[3] {
            nets[3] = expected.bodies[body].2;
        }
    }
    expected.devices = devices;
    expected.findings.extend(findings);
    expected
}

/// The finding without what the model does not know: the numbers and the places of nets.
fn comparable(finding: &Finding) -> String {
    let mut finding = finding.clone();
    match &mut finding.problem {
        Problem::Short { net, .. } => {
            *net = 0;
            finding.places.clear();
        }
        Problem::NameOnSeveralNets { nets, .. } | Problem::GroundOnSeveralNets { nets, .. } => {
            nets.clear();
            finding.places.clear();
        }
        Problem::TapsDisagree { nets, .. } => {
            nets.clear();
            finding.places.clear();
        }
        Problem::BodiesNotIsolated { nets, .. } => nets.clear(),
        _ => {}
    }
    format!("{finding:?}")
}

fn kind(problem: &Problem) -> String {
    format!("{problem:?}").chars().take_while(|letter| letter.is_alphanumeric()).collect()
}

type Text = (LayerId, Point, &'static str);

#[derive(Debug, Clone)]
struct Case {
    shapes: Vec<Shape>,
    labels: Vec<Text>,
    /// Whether each shape is in the placed cell. The others are in the top cell, at the same place.
    inside: Vec<bool>,
    to_top: Transform,
}

fn check(case: &Case, technology: &Technology, seen: &mut BTreeMap<String, usize>) -> TestCaseResult {
    let moved = |area: &Rect| Ok::<_, Refusal>(Rect::from_corners(case.to_top.apply(area.min)?, case.to_top.apply(area.max)?));
    let mut bench = Bench::on(technology.clone())?;
    let (cell, child) = bench.cell("child")?;
    let (_, top) = bench.cell("top")?;
    bench.database.place_instance(top, cell, "child", case.to_top)?;
    let mut shapes = Vec::new();
    for ((layer, area), inside) in case.shapes.iter().zip(&case.inside) {
        let placed = (*layer, moved(area)?);
        bench.draw(if *inside { child } else { top }, &[if *inside { (*layer, *area) } else { placed }])?;
        shapes.push(placed);
    }
    let (mut labels, mut ids) = (Vec::new(), Vec::new());
    for (layer, at, text) in &case.labels {
        labels.push((*layer, case.to_top.apply(*at)?, *text));
        ids.push(bench.label(top, *layer, case.to_top.apply(*at)?, text)?);
    }
    let expected = model(&shapes, &labels, technology);
    let extraction = bench.extract(top)?;

    let sorted = |findings: &[Finding]| {
        let mut texts: Vec<_> = findings.iter().map(comparable).collect();
        texts.sort_unstable();
        texts
    };
    prop_assert_eq!(sorted(extraction.findings()), sorted(&expected.findings));
    prop_assert_eq!((extraction.scope().idle_diffusion, extraction.scope().shorted_junctions), (expected.idle, expected.shorted));
    let idle_wells = expected.bodies[1..].iter().filter(|(taps, devices, _)| taps + devices == 0).count();
    prop_assert_eq!(extraction.scope().idle_wells, idle_wells);

    // The two number and name nets in their own ways, so a pairing of the nets has to exist.
    let mut to_model: BTreeMap<String, Net> = BTreeMap::new();
    let mut to_name: BTreeMap<Net, String> = BTreeMap::new();
    let mut pair = |name: &str, net: Net| {
        let name = name.to_lowercase();
        *to_model.entry(name.clone()).or_insert(net) == net && *to_name.entry(net).or_insert_with(|| name.clone()) == name
    };
    for (&(layer, (x, y)), &net) in &expected.sites {
        let found = extraction.connectivity().net_on_square(layer, p(x, y))?.and_then(|net| extraction.net_name(net));
        prop_assert!(found.is_some_and(|name| pair(name, net)), "{:?} at {:?}", layer, (x, y));
    }
    prop_assert_eq!(extraction.bodies().len(), expected.bodies.len());
    for (body, (taps, devices, net)) in extraction.bodies().iter().zip(&expected.bodies) {
        prop_assert_eq!((body.taps, body.devices), (*taps, *devices));
        prop_assert!(pair(&body.net, *net), "{:?}", body);
    }
    let circuit = &extraction.partial_netlist().subcircuits[0];
    let written = |name: &str| {
        let device = circuit.devices.iter().find(|line| line.name == name).map(|line| (&line.terminals, &line.parameters));
        device.or_else(|| circuit.instances.iter().find(|line| line.name == name).map(|line| (&line.connections, &line.parameters)))
    };
    prop_assert_eq!(circuit.devices.len() + circuit.instances.len(), extraction.devices().len());
    let mut left = expected.devices.clone();
    for device in extraction.devices() {
        let unnamed = ExtractedDevice { name: String::new(), ..device.clone() };
        let Some(at) = left.iter().position(|(expected, _)| *expected == unnamed) else {
            return Err(TestCaseError::fail(format!("the model has no {device:?}, but {left:?}")));
        };
        let (_, nets) = left.swap_remove(at);
        let (terminals, parameters) = written(&device.name).unwrap();
        for (net, expected) in terminals.iter().zip(nets) {
            prop_assert!(pair(net, expected), "{} of {:?}", net, device);
        }
        let declared = &technology.devices.iter().find(|known| known.name == device.device).unwrap().parameters;
        let sizes = declared.iter().filter_map(|name| match name.as_str() {
            "w" | "W" => Some((name.clone(), format!("{}n", device.width))),
            "l" => Some((name.clone(), format!("{}n", device.length))),
            _ => None,
        });
        prop_assert_eq!(parameters, &sizes.collect::<Vec<_>>());
    }
    prop_assert_eq!(left, vec![]);
    // Every channel is one device or has one finding.
    let is_about_size = |finding: &&Finding| matches!(finding.problem, Problem::OutsideLimits { .. } | Problem::SizeNotInNetlist { .. });
    for channel in &expected.channels {
        let devices = extraction.devices().iter().filter(|device| (device.active, device.channel) == (channel.layer, channel.area)).count();
        let findings = extraction.findings().iter().filter(|finding| finding.places.first() == Some(channel) && !is_about_size(finding)).count();
        prop_assert_eq!(devices + findings, 1, "{:?}", channel);
    }

    // The names of the metal say the same from its text layer.
    for (id, _) in ids.iter().zip(&case.labels).filter(|(_, (layer, ..))| *layer == METAL1) {
        bench.database.set_shape_layer(top, *id, METAL1_TEXT)?;
    }
    let linked = bench.extract(top)?;
    let own = |finding: &Finding| {
        let mut finding = finding.clone();
        finding.places.iter_mut().filter(|place| place.layer == METAL1_TEXT).for_each(|place| place.layer = METAL1);
        if let Problem::LooseLabel { conductor, .. } = &mut finding.problem {
            *conductor = None;
        }
        finding
    };
    prop_assert_eq!(linked.findings().iter().map(own).collect::<Vec<_>>(), extraction.findings());
    prop_assert_eq!((linked.partial_netlist(), linked.devices()), (extraction.partial_netlist(), extraction.devices()));
    prop_assert_eq!((linked.bodies(), &linked.net_names), (extraction.bodies(), &extraction.net_names));
    // It lists the names that no label on another conductor gives the same net.
    let mut names: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for net in extraction.connectivity().nets() {
        // With `gnd` the net keeps the ground and its port. With `0` it keeps the ground alone.
        let keeps = |own: &str, name: &str| own.eq_ignore_ascii_case(name) || (name == "0" && own.eq_ignore_ascii_case("gnd"));
        let elsewhere = |name: &str| net.labels.iter().any(|label| label.placed.layer != METAL1 && keeps(&label.text, name));
        for label in net.labels.iter().filter(|label| !elsewhere(&label.text)) {
            names.entry(label.text.to_lowercase()).or_default().insert(label.text.to_string());
        }
    }
    let names: Vec<_> = names.into_values().filter_map(|spellings| spellings.into_iter().next()).collect();
    let named = !names.is_empty();
    let expected = named.then_some(LinkedNames { layer: METAL1_TEXT, conductor: METAL1, names });
    prop_assert_eq!(&linked.scope().linked_names, &Vec::from_iter(expected));
    prop_assert_eq!(&extraction.scope().linked_names, &vec![]);
    if named {
        *seen.entry("linked".to_owned()).or_default() += 1;
    }

    // Against its own netlist, a layout matches as far as it was understood. Without a device there is nothing to
    // compare.
    let own = Source { netlist: extraction.partial_netlist(), top: extraction.top() };
    let count = extraction.findings().len();
    prop_assert_eq!(extraction.netlist().is_err(), count > 0);
    match compare_layout(&extraction, own, &CompareOptions::default()) {
        Err(refusal) => prop_assert!(extraction.devices().is_empty(), "{}", refusal),
        Ok(report) => {
            names_lead_back(&extraction, &report);
            prop_assert_eq!(report.matched(), count == 0);
            let is_match = |verdict: &Verdict| matches!(verdict, Verdict::Matched(_));
            let is_as_found = match &report.verdict {
                Verdict::Incomplete { findings, found } => *findings == count && is_match(found),
                verdict => is_match(verdict),
            };
            prop_assert!(is_as_found);
        }
    }

    let kinds: BTreeSet<_> = extraction.findings().iter().map(|finding| kind(&finding.problem)).collect();
    let devices = extraction.devices().iter().map(|device| device.device.clone());
    let clean = (extraction.is_complete() && !extraction.devices().is_empty()).then(|| "clean".to_owned());
    if extraction.scope().shorted_junctions > 0 {
        *seen.entry("shorted".to_owned()).or_default() += 1;
    }
    // A transistor whose source and bulk are one net without a contact, by a tap that abuts the source.
    let is_tied = |device: &ExtractedDevice| written(&device.name).is_some_and(|(nets, _)| nets[2] == nets[3] || nets[0] == nets[3]);
    if extraction.is_complete() && extraction.devices().iter().any(is_tied) && !case.shapes.iter().any(|(layer, _)| *layer == METAL1) {
        *seen.entry("tied".to_owned()).or_default() += 1;
    }
    let ring = extraction.devices().iter().any(|device| written(&device.name).is_some_and(|(nets, _)| nets[0] == nets[2])).then(|| "ring".to_owned());
    for kind in kinds.into_iter().chain(devices.collect::<BTreeSet<_>>()).chain(clean).chain(ring) {
        *seen.entry(kind).or_default() += 1;
    }
    Ok(())
}

/// A device with its tap, on a grid of 14 by 14.
fn starts() -> Vec<Vec<Shape>> {
    let whole = rect(0, 0, 14, 14);
    let device = |active: Rect, gate: LayerId, implant: LayerId, tap: LayerId, tap_implant: LayerId, more: &[LayerId]| {
        let mut shapes = vec![
            (ACTIVE, active),
            (gate, rect(6, 6, 8, 13)),
            (implant, rect(2, 6, 12, 13)),
            (tap, rect(3, 1, 7, 4)),
            (tap_implant, rect(2, 0, 8, 5)),
            (CONTACT, rect(4, 2, 5, 3)),
            (METAL1, rect(3, 1, 6, 4)),
        ];
        shapes.extend(more.iter().map(|&layer| (layer, if WELLS.contains(&layer) { whole } else { rect(2, 6, 12, 13) })));
        shapes
    };
    let active = rect(3, 7, 11, 12);
    let mut two = device(active, GATE, NPLUS, ACTIVE, PPLUS, &[]);
    two.push((GATE, rect(9, 6, 10, 13)));
    let mut ring = device(rect(3, 7, 11, 9), GATE, NPLUS, ACTIVE, PPLUS, &[]);
    ring[1].1 = rect(6, 6, 8, 10);
    ring.extend([(ACTIVE, rect(3, 7, 5, 13)), (ACTIVE, rect(9, 7, 11, 13)), (ACTIVE, rect(3, 11, 11, 13))]);
    let tap = |x: Coord, implant: LayerId| {
        let (active, contact) = (rect(x, 1, x + 3, 4), rect(x + 1, 2, x + 2, 3));
        [(ACTIVE, active), (implant, active), (CONTACT, contact), (METAL1, active)]
    };
    let mut two_taps = device(active, GATE, NPLUS, ACTIVE, PPLUS, &[]);
    two_taps.extend(tap(9, PPLUS));
    let two_bodies =
        |wells: [Shape; 2], implant: LayerId| -> Vec<Shape> { wells.into_iter().chain(tap(2, implant)).chain(tap(9, implant)).collect() };
    vec![
        two_taps,
        two_bodies([(NWELL, rect(0, 0, 7, 6)), (DEEP_NWELL, rect(7, 0, 14, 6))], NPLUS),
        two_bodies([(PWELL, rect(0, 0, 7, 6)), (THICK, rect(7, 0, 14, 6))], PPLUS),
        device(active, GATE, NPLUS, ACTIVE, PPLUS, &[]),
        device(active, GATE, PPLUS, ACTIVE, NPLUS, &[NWELL, LOW_VT]),
        device(active, GATE, PPLUS, ACTIVE, NPLUS, &[DEEP_NWELL, LOW_VT]),
        device(active, GATE, NPLUS, TAP, PPLUS, &[LOW_VT]),
        device(active, GATE, NPLUS, ACTIVE, PPLUS, &[THICK]),
        device(active, GATE, NPLUS, ACTIVE, PPLUS, &[PWELL]),
        device(active, GATE2, NPLUS, ACTIVE, PPLUS, &[]),
        two,
        ring,
        abutted(NPLUS, PPLUS, 9, &[]),
        abutted(PPLUS, NPLUS, 8, &[NWELL, LOW_VT]),
        abutted(NPLUS, PPLUS, 9, &[PWELL]),
        // A tap with a spur that leaves its implant, without a transistor.
        vec![
            (ACTIVE, rect(2, 2, 12, 6)),
            (ACTIVE, rect(4, 6, 6, 9)),
            (PPLUS, rect(1, 1, 13, 6)),
            (NPLUS, rect(1, 6, 13, 11)),
            (CONTACT, rect(8, 3, 9, 4)),
            (METAL1, rect(7, 2, 10, 5)),
        ],
    ]
}

/// A device whose diffusion goes on under the implant of its tap from `edge` on.
fn abutted(implant: LayerId, tap_implant: LayerId, edge: Coord, more: &[LayerId]) -> Vec<Shape> {
    let whole = rect(0, 0, 14, 14);
    let mut shapes =
        vec![(ACTIVE, rect(3, 7, 13, 12)), (GATE, rect(5, 6, 7, 13)), (implant, rect(2, 6, edge, 13)), (tap_implant, rect(edge, 6, 14, 13))];
    shapes.extend(more.iter().map(|&layer| (layer, if WELLS.contains(&layer) { whole } else { rect(2, 6, edge, 13) })));
    shapes
}

#[derive(Debug, Clone)]
enum Edit {
    /// Move one edge of a shape.
    Edge(usize, u8, Coord),
    Remove(usize),
    Layer(usize, usize),
    Add(usize, Rect),
}

const LAYERS: [LayerId; 13] = [ACTIVE, TAP, GATE, GATE2, NPLUS, PPLUS, NWELL, LOW_VT, DEEP_NWELL, PWELL, THICK, CONTACT, METAL1];

fn cases() -> impl Strategy<Value = Case> {
    let any_rect = (0i64..13, 0i64..13, 1i64..7, 1i64..7).prop_map(|(x, y, width, height)| rect(x, y, (x + width).min(14), (y + height).min(14)));
    let edit = prop_oneof![
        3 => (0usize..16, 0u8..4, -2i64..=2).prop_map(|(shape, edge, by)| Edit::Edge(shape, edge, by)),
        1 => (0usize..16).prop_map(Edit::Remove),
        1 => (0usize..16, 0usize..13).prop_map(|(shape, layer)| Edit::Layer(shape, layer)),
        3 => (0usize..13, any_rect).prop_map(|(layer, area)| Edit::Add(layer, area)),
    ];
    // On a shape, or at its edge, if the layer of the shape conducts.
    let label = (0usize..16, 0i64..14, 0i64..14, 0usize..7);
    let placed = (0usize..8, -20i64..20, -20i64..20, prop::collection::vec(any::<bool>(), 24));
    (0usize..16, prop::collection::vec(edit, 0..5), prop::collection::vec(label, 0..4), placed).prop_map(|(start, edits, labels, placed)| {
        let mut shapes = starts().swap_remove(start);
        for edit in edits {
            let count = shapes.len();
            match edit {
                Edit::Edge(shape, edge, by) => {
                    let mut area = shapes[shape % count].1;
                    match edge {
                        0 => area.min.x += by,
                        1 => area.min.y += by,
                        2 => area.max.x += by,
                        _ => area.max.y += by,
                    }
                    if area.min.x < area.max.x && area.min.y < area.max.y {
                        shapes[shape % count].1 = area;
                    }
                }
                Edit::Remove(shape) if count > 1 => drop(shapes.remove(shape % count)),
                Edit::Remove(_) => {}
                Edit::Layer(shape, layer) => shapes[shape % count].0 = LAYERS[layer],
                Edit::Add(layer, area) => shapes.push((LAYERS[layer], area)),
            }
        }
        let conducts = [ACTIVE, TAP, GATE, GATE2, METAL1];
        let named = labels
            .into_iter()
            .map(|(shape, x, y, name)| (shapes[shape % shapes.len()], x, y, name))
            .filter(|((layer, _), ..)| conducts.contains(layer));
        let labels = named.map(|((layer, area), x, y, name)| {
            let at = p(area.min.x + x % (area.max.x - area.min.x + 1), area.min.y + y % (area.max.y - area.min.y + 1));
            (layer, at, ["a", "A", "b", "c", "0", "gnd", "GND"][name])
        });
        let labels = labels.collect();
        let (orientation, x, y, inside) = placed;
        let rotation = [Rotation::R0, Rotation::R90, Rotation::R180, Rotation::R270][orientation % 4];
        Case { shapes, labels, inside, to_top: Transform { mirror_x: orientation > 3, rotation, offset: p(x, y) } }
    })
}

/// Compare random layouts with the model, and count what they showed.
fn compare_with_model(technology: &Technology) -> BTreeMap<String, usize> {
    let seen = RefCell::new(BTreeMap::new());
    // A fixed seed, so that the counts below hold on every run. More cases come from PROPTEST_CASES.
    let config = Config { cases: Config::default().cases.max(4096), failure_persistence: None, ..Config::default() };
    let mut runner = TestRunner::new_with_rng(config, TestRng::deterministic_rng(RngAlgorithm::ChaCha));
    runner.run(&cases(), |case| check(&case, technology, &mut seen.borrow_mut())).unwrap_or_else(|error| panic!("{error}"));
    seen.into_inner()
}

fn has_seen(seen: &BTreeMap<String, usize>, kinds: &[&str]) {
    for kind in kinds {
        let count = seen.get(*kind).copied().unwrap_or(0);
        assert!(count >= 5, "{kind} was seen {count} times: {seen:?}");
    }
}

#[test]
fn random_layouts_with_abutted_taps_agree_with_a_model_of_unit_squares() {
    let seen = compare_with_model(&small_abutted());
    has_seen(&seen, &["shorted", "tied", "clean", "PartlyCovered", "UnexplainedDiffusion", "TapsDisagree", "BodyWithoutTap", "nmos_core"]);
    has_seen(&seen, &["pmos_low_vt", "nmos_in_well", "DiffusionLayersMeet", "NoSuchDevice", "ring"]);
}

#[test]
fn random_layouts_agree_with_a_model_of_unit_squares() {
    let seen = compare_with_model(&small());
    assert!(!seen.contains_key("shorted") && !seen.contains_key("tied"), "{seen:?}");
    let kinds = [
        "ChannelNotRectangle",
        "SeveralGates",
        "ChannelSides",
        "DiffusionLayersMeet",
        "PartlyCovered",
        "NoSuchDevice",
        "SeveralDevices",
        "OutsideLimits",
        "SizeNotInNetlist",
        "UnexplainedDiffusion",
        "BodyWithoutTap",
        "TapsDisagree",
        "BodiesNotIsolated",
        "Short",
        "NameOnSeveralNets",
        "GroundOnSeveralNets",
        "LooseLabel",
        "DanglingCut",
    ];
    let devices = ["nmos_core", "pmos_low_vt", "pmos_deep", "nmos_tap", "nmos_thick", "nmos_in_well"];
    has_seen(&seen, &kinds);
    has_seen(&seen, &devices);
    has_seen(&seen, &["clean", "ring", "linked"]);
}
