//! Random schematics, each with a layout that is drawn from it. While drawing, the place of every transistor and net
//! is written down, so the true links are known without the code under test.

use std::cell::Cell;
use std::collections::{BTreeSet, HashSet};

use proptest::prelude::*;
use proptest::test_runner::{TestCaseResult, TestRunner};

use super::*;

const FETS: [Fet; 3] = [N, WIDE, P];
/// The nets of every cell. The first three are its ports, unless it is the top.
const NETS: [&str; 5] = ["A", "B", "VSS", "n", "m"];
const GROUND: usize = 2;

/// A schematic with transistors, by their type and the nets of drain, gate, source and bulk, and with placed cells,
/// by their number and the nets of `A` and `B`.
#[derive(Debug, Clone)]
struct Drawn {
    fets: Vec<(usize, [usize; 4])>,
    blocks: Vec<(usize, [usize; 2])>,
}

/// How a transistor or a pair of equal ones is placed.
#[derive(Debug, Clone, Copy)]
struct Turn {
    inner: Option<(bool, u8)>,
    outer: (bool, u8),
    as_array: bool,
    to_the_left: bool,
}

/// A transistor of the flat circuit.
#[derive(Debug, Clone)]
struct Flat {
    path: String,
    fet: Fet,
    /// The nets at its terminals by their outermost name, such as `X1/n`.
    nets: Vec<String>,
    /// The same nets as they are called in its own cell.
    local: Vec<&'static str>,
}

/// The transistors in the order of the netlist, which has those of a cell before the cells in it.
fn elaborate(cells: &[Drawn], cell: usize, path: &str, outside: [&str; 2], found: &mut Vec<Flat>) {
    let name = |net: usize| match net {
        GROUND => "VSS".to_owned(),
        0 | 1 if !path.is_empty() => outside[net].to_owned(),
        _ => format!("{path}{}", NETS[net]),
    };
    // An element line comes before the line of a subcircuit of the model library.
    for in_well in [false, true] {
        for (index, (fet, nets)) in cells[cell].fets.iter().enumerate().filter(|(_, (fet, _))| FETS[*fet].in_well == in_well) {
            let nets = nets.map(|net| if net == GROUND { GROUND } else { net });
            found.push(Flat {
                path: format!("{path}M{index}"),
                fet: FETS[*fet],
                nets: nets.into_iter().map(name).collect(),
                local: nets.into_iter().map(|net| NETS[net]).collect(),
            });
        }
    }
    for (index, (block, nets)) in cells[cell].blocks.iter().enumerate() {
        let outside = nets.map(name);
        elaborate(cells, *block, &format!("{path}X{index}/"), [&outside[0], &outside[1]], found);
    }
}

fn draw_schematic(chip: &mut Chip, cells: &[Drawn], flat: &[Flat]) -> Result<ViewId> {
    let mut top = Err(Refusal::invalid("test", "no cells"));
    for (number, cell) in cells.iter().enumerate() {
        let mut parts = Vec::new();
        for (index, (fet, nets)) in cell.fets.iter().enumerate() {
            let fet = FETS[*fet];
            parts.push((format!("M{index}"), fet.device().to_owned(), fet.parameters(), nets.map(|net| NETS[net]).join(" ")));
        }
        for (index, (block, nets)) in cell.blocks.iter().enumerate() {
            let nets = [NETS[nets[0]], NETS[nets[1]], "VSS"].join(" ");
            parts.push((format!("X{index}"), format!("C{block}"), String::new(), nets));
        }
        let parts: Vec<_> =
            parts.iter().map(|(name, master, values, nets)| (name.as_str(), master.as_str(), values.as_str(), nets.as_str())).collect();
        let ports = if number + 1 == cells.len() { labelled(flat).join(" ") } else { "A B VSS".to_owned() };
        top = chip.schematic(&format!("C{number}"), &ports, &parts);
    }
    top
}

/// The ports of the top: those of its nets that a transistor is on, and the ground that the tap is on.
fn labelled(flat: &[Flat]) -> Vec<&'static str> {
    ["A", "B", "VSS"].into_iter().filter(|name| *name == "VSS" || flat.iter().any(|fet| fet.nets.iter().any(|net| net == name))).collect()
}

/// The channel of each transistor by its path, and the height of the track of each net.
#[derive(Debug, Default)]
struct Truth {
    channels: BTreeMap<String, Rect>,
    tracks: BTreeMap<String, i64>,
}

/// Draw the transistors in this order from left to right, each turned in its own way.
fn draw_layout(chip: &mut Chip, name: &str, fets: &[&Flat], turns: &[Turn]) -> Result<(ViewId, Truth)> {
    let to = |(mirror_x, turns): (bool, u8), offset| Transform { mirror_x, rotation: Rotation::from_quarter_turns(turns), offset };
    let mut truth = Truth::default();
    let mut wiring = Wiring::default();
    let mut cells = Vec::new();
    let mut placed: Vec<(String, String, Transform, Option<ArraySpec>)> = Vec::new();
    let mut at = 0;
    while let Some(first) = fets.get(at) {
        let turn = turns[at % turns.len()];
        let count = if turn.as_array && fets.get(at + 1).is_some_and(|next| next.fet == first.fet) { 2 } else { 1 };
        let leaf = first.fet.name();
        let (master, inner) = match turn.inner {
            None => (leaf, Transform::default()),
            Some(inner) => {
                let inner = to(inner, p(-300, 170));
                let middle = format!("{name}_middle{at}");
                cells.push((middle.clone(), leaf, inner));
                (middle, inner)
            }
        };
        // The first element of an array that runs to the left is the last of the row.
        let (start, pitch) = if turn.to_the_left { (at + count - 1, -5000) } else { (at, 5000) };
        let outer = to(turn.outer, p(5000 * start as i64 + 2500, 3000));
        let array = ArraySpec { columns: count as u32, rows: 1, column_pitch: p(pitch, 0), row_pitch: p(0, 7) };
        placed.push((master, format!("part{at}"), outer, turn.as_array.then_some(array)));
        for (column, flat) in fets[at..at + count].iter().enumerate() {
            let element = Transform { offset: p(outer.offset.x + pitch * column as i64, outer.offset.y), ..outer };
            let to_top = inner.compose(&element)?;
            truth.channels.insert(flat.path.clone(), moved(&to_top, flat.fet.channel()));
            for (terminal, net) in flat.fet.terminals().into_iter().zip(&flat.nets) {
                wiring.connect(net, to_top.apply(terminal)?);
            }
        }
        at += count;
    }
    wiring.tap("VSS", p(-2000, 0));
    truth.tracks = wiring.nets.clone().into_iter().map(|net| (net.clone(), wiring.track(&net))).collect();
    let labels = ["A", "B", "VSS"].into_iter().filter(|name| truth.tracks.contains_key(*name));
    let shapes = wiring.finish(labels);
    for (middle, leaf, inner) in &cells {
        chip.layout(middle, vec![], &[(leaf, "leaf", *inner, None)])?;
    }
    let placed: Vec<Placed<'_>> = placed.iter().map(|(master, name, to, array)| (master.as_str(), name.as_str(), *to, *array)).collect();
    Ok((chip.layout(name, shapes, &placed)?, truth))
}

fn centre(channel: Rect) -> Point {
    p((channel.min.x + channel.max.x) / 2, (channel.min.y + channel.max.y) / 2)
}

/// How often the interesting answers came up, so that the test cannot pass on dull circuits alone.
#[derive(Debug, Default)]
struct Seen {
    certain: Cell<usize>,
    grouped: Cell<usize>,
    named: Cell<usize>,
    unlinked: Cell<usize>,
}

fn count(cell: &Cell<usize>, is_seen: bool) {
    cell.set(cell.get() + usize::from(is_seen));
}

fn channels(links: &[DeviceLink]) -> HashSet<Rect> {
    links.iter().flat_map(|link| link.layout.iter().flatten()).map(|device| device.channel).collect()
}

/// A layout drawn from the schematic: the truth is among the candidates, and a certain answer is the truth.
fn check(chip: &Chip, layout: ViewId, schematic: ViewId, flat: &[Flat], truth: &Truth, seen: &Seen) -> TestCaseResult {
    let session = &chip.session;
    let probe = chip.probe(layout, schematic)?;
    prop_assert!(probe.report().matched(), "{:?} {:?}", probe.report().verdict, probe.extraction().findings());
    prop_assert_eq!(probe.basis(), Basis::Match);
    super::super::parasitics::check_the_layout_circuit(chip, layout, schematic, &CompareOptions::default());
    let path = |names: &str| chip.path(schematic, names);

    for one in flat {
        let channel = truth.channels[&one.path];
        let answer = session.probe_instance(&probe, &path(&one.path))?;
        prop_assert_eq!((answer.links.len(), answer.unlinked.len()), (1, 0));
        let link = &answer.links[0];
        prop_assert!(channels(&answer.links).contains(&channel), "{} at {:?} is not in {:?}", one.path, channel, link);
        prop_assert!(link.schematic.iter().flatten().any(|device| chip.names(schematic, &device.path) == one.path));
        // Each side of a group has the same transistors, by the truth.
        let of_group: HashSet<_> = link.schematic.iter().flatten().map(|device| truth.channels[&chip.names(schematic, &device.path)]).collect();
        prop_assert_eq!(&channels(&answer.links), &of_group);
        prop_assert_eq!(link.is_certain(), of_group.len() == 1);
        count(if link.is_certain() { &seen.certain } else { &seen.grouped }, true);
        prop_assert_eq!((answer.is_certain(), answer.bounds), (link.is_certain(), link.is_certain().then_some(channel)));

        let back = session.probe_point(&probe, centre(channel))?;
        prop_assert_eq!(back.here.iter().map(|device| (device.channel, device.device.as_str())).collect::<Vec<_>>(), [(channel, one.fet.device())]);
        prop_assert_eq!(&back.links, &answer.links);
        let shapes = session.channel_shapes(&probe, &back.here[0].name)?;
        prop_assert_eq!(shapes.iter().map(|shape| shape.layer).collect::<Vec<_>>(), [ACTIVE, GATE]);
        for shape in &shapes {
            prop_assert_eq!(&session.probe_shape(&probe, shape)?.here, &back.here);
        }
        for (local, outermost) in one.local.iter().zip(&one.nets) {
            let (around, _) = one.path.rsplit_once('/').unwrap_or_default();
            let around = if around.is_empty() { vec![] } else { path(around) };
            let (place, counterpart) = session.probe_net(&probe, &net(&around, local))?;
            let (outer, name) = outermost.rsplit_once('/').unwrap_or(("", outermost));
            prop_assert_eq!(&place, &net(&if outer.is_empty() { vec![] } else { path(outer) }, name));
            // At their left end, the tracks are beside the wire of the tap and under no other.
            let there = session.probe_point(&probe, p(-2040, truth.tracks[outermost]))?;
            let [(layers, drawn, back)] = &there.nets[..] else { return Err(TestCaseError::fail(format!("{:?} is not one net", there.nets))) };
            prop_assert!(layers.contains(&METAL2));
            prop_assert_eq!(back, &counterpart);
            let link = linked(counterpart);
            prop_assert!(link.layout.contains(drawn) && link.schematic.contains(&place));
            prop_assert_eq!(link.is_certain(), link.layout.len() == 1);
        }
    }
    // Every placed cell, and the whole.
    let blocks: BTreeSet<&str> = flat.iter().flat_map(|one| one.path.match_indices('/').map(|(end, _)| &one.path[..end])).chain([""]).collect();
    for block in blocks {
        let answer = session.probe_instance(&probe, &if block.is_empty() { vec![] } else { path(block) })?;
        let inside = |path: &str| block.is_empty() || path.strip_prefix(block).is_some_and(|rest| rest.starts_with('/'));
        let own: HashSet<Rect> = truth.channels.iter().filter(|(path, _)| inside(path)).map(|(_, channel)| *channel).collect();
        prop_assert!(own.is_subset(&channels(&answer.links)));
        prop_assert_eq!((answer.complete, answer.is_certain()), (channels(&answer.links) == own, channels(&answer.links) == own));
        if answer.complete {
            let mut bounds = own.iter().copied();
            let first = bounds.next().ok_or_else(|| TestCaseError::fail("an empty block"))?;
            prop_assert_eq!(answer.bounds, Some(bounds.try_fold(first, |bounds, channel| bounds.union(&channel))?));
        }
    }
    Ok(())
}

/// A layout with a fault in one transistor: nothing is certain, and links that rest on names lead to the truth.
fn check_faulty(chip: &Chip, layout: ViewId, schematic: ViewId, flat: &[Flat], truth: &Truth, touched: &str, seen: &Seen) -> TestCaseResult {
    let probe = chip.probe(layout, schematic)?;
    if probe.report().matched() {
        // Another wiring can be the same circuit, as when the only wire of one free net moves to another.
        return Ok(());
    }
    let drawn = |fet: &Fet| probe.extraction().devices().iter().filter(|device| device.device == fet.device()).count();
    for one in flat {
        let answer = chip.session.probe_instance(&probe, &chip.path(schematic, &one.path))?;
        prop_assert!(!answer.is_certain() && answer.links.iter().all(|link| !link.is_match()));
        count(&seen.named, one.path != touched && answer.links.iter().any(|link| link.basis == Basis::NamedNets));
        count(&seen.unlinked, answer.unlinked.iter().any(|(_, reason)| *reason != NoLink::Undetermined));
        match (&answer.links[..], &answer.unlinked[..]) {
            ([link], []) if one.path != touched && link.basis == Basis::NamedNets => {
                prop_assert!(channels(&answer.links).contains(&truth.channels[&one.path]), "{}: {:?}", one.path, link);
            }
            ([_], []) => {}
            ([], [(_, reason)]) => match reason {
                NoLink::NoneOfModel => prop_assert_eq!(drawn(&one.fet), 0),
                NoLink::NoneConnectedAlike { same_model } => prop_assert!(*same_model == drawn(&one.fet) && *same_model > 0),
                NoLink::Undetermined => {}
                NoLink::NotExtracted | NoLink::NotCompared => prop_assert!(false, "{}: {:?}", one.path, reason),
            },
            other => prop_assert!(false, "{:?}", other),
        }
        for net in &one.nets {
            let name = net.rsplit_once('/').map_or(net.as_str(), |(_, name)| name);
            let outer = net.rsplit_once('/').map_or_else(Vec::new, |(outer, _)| chip.path(schematic, outer));
            prop_assert!(!chip.session.probe_net(&probe, &super::net(&outer, name))?.1.is_certain());
        }
    }
    for channel in truth.channels.values() {
        prop_assert!(!chip.session.probe_point(&probe, centre(*channel))?.is_certain());
    }
    prop_assert!(!chip.session.probe_instance(&probe, &[])?.is_certain());
    Ok(())
}

fn cell(blocks: std::ops::Range<usize>, most: usize) -> impl Strategy<Value = Drawn> {
    let fet = (0..FETS.len(), prop::array::uniform4(0..NETS.len())).prop_map(|(fet, [drain, gate, source, bulk])| {
        // The substrate has one tap, and it is on the ground.
        (fet, [drain, gate, source, if FETS[fet].in_well { bulk } else { GROUND }])
    });
    let block = (blocks.clone(), prop::array::uniform2(0..NETS.len()));
    let blocks = if blocks.is_empty() { Just(vec![]).boxed() } else { prop::collection::vec(block, 0..=most).boxed() };
    (prop::collection::vec(fet, 1..3), blocks).prop_map(|(fets, blocks)| Drawn { fets, blocks })
}

fn turn() -> impl Strategy<Value = Turn> {
    let way = || (any::<bool>(), 0u8..4);
    (prop::option::of(way()), way(), any::<bool>(), any::<bool>()).prop_map(|(inner, outer, as_array, to_the_left)| Turn {
        inner,
        outer,
        as_array,
        to_the_left,
    })
}

#[test]
fn links_are_the_truth_on_layouts_drawn_from_random_schematics() -> TestResult {
    let scratch = Scratch::new()?;
    let package = scratch.0.join("package");
    write_documented_pdk(&package)?;
    let (next, seen) = (Cell::new(0), Seen::default());
    let cells = (cell(0..0, 0), cell(0..1, 1), cell(0..2, 2), any::<bool>()).prop_map(|(first, second, mut top, has_twins)| {
        if has_twins {
            // Something that nothing can tell from the first.
            top.fets.push(top.fets[0]);
            top.blocks.extend(top.blocks.first().copied());
        }
        vec![first, second, top]
    });
    let turns = prop::collection::vec(turn(), 16);
    let strategy = (cells, prop::collection::vec(any::<u32>(), 16), turns, any::<prop::sample::Index>(), 0..4_usize, any::<prop::sample::Index>());
    let mut runner = TestRunner::new(ProptestConfig { failure_persistence: None, ..ProptestConfig::with_cases(200) });
    runner.run(&strategy, |(cells, keys, turns, touched, terminal, target)| {
        next.set(next.get() + 1);
        let fail = |error: Box<dyn std::error::Error>| TestCaseError::fail(error.to_string());
        let mut chip = Chip::with_package(&scratch.0.join(format!("chip{}", next.get())), &package).map_err(fail)?;
        let mut flat = Vec::new();
        elaborate(&cells, cells.len() - 1, "", ["", ""], &mut flat);
        let schematic = draw_schematic(&mut chip, &cells, &flat)?;
        for fet in FETS {
            chip.layout(&fet.name(), fet.shapes(), &[])?;
        }
        let mut order: Vec<(u32, &Flat)> = keys.iter().copied().zip(&flat).collect();
        prop_assert_eq!(order.len(), flat.len());
        order.sort_by_key(|(key, _)| *key);
        let order: Vec<&Flat> = order.into_iter().map(|(_, flat)| flat).collect();
        let (layout, truth) = draw_layout(&mut chip, "whole", &order, &turns)?;
        check(&chip, layout, schematic, &flat, &truth, &seen)?;

        let touched = touched.index(order.len());
        let without: Vec<&Flat> = order.iter().enumerate().filter(|(at, _)| *at != touched).map(|(_, flat)| *flat).collect();
        let (layout, truth) = draw_layout(&mut chip, "without", &without, &turns)?;
        check_faulty(&chip, layout, schematic, &flat, &truth, &order[touched].path, &seen)?;

        let mut other = order[touched].clone();
        let nets: BTreeSet<&String> = flat.iter().flat_map(|flat| &flat.nets).collect();
        // The bulk in the substrate is not a wire that could go somewhere else.
        let terminal = terminal % if other.fet.in_well { 4 } else { 3 };
        other.nets[terminal] = (*target.get(&nets.into_iter().collect::<Vec<_>>())).clone();
        let rewired: Vec<&Flat> = order.iter().enumerate().map(|(at, flat)| if at == touched { &other } else { *flat }).collect();
        let (layout, truth) = draw_layout(&mut chip, "rewired", &rewired, &turns)?;
        check_faulty(&chip, layout, schematic, &flat, &truth, &order[touched].path, &seen)
    })?;
    assert!([&seen.certain, &seen.grouped, &seen.named, &seen.unlinked].iter().all(|count| count.get() > 20), "{seen:?}");
    Ok(())
}
