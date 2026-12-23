use std::collections::BTreeSet;

use proptest::collection::vec as list;
use proptest::prelude::*;
use proptest::sample::select;
use siliconcraft_database::{InstanceId, PortDirection, Refusal, ViewKind};
use siliconcraft_geometry::Transform;

use super::*;
use crate::testing::{Bench, InOut, Input, Output, at, orientations, p, refusal, wire};
use crate::{Item, Wire};

type End = (i64, i64);
type Wires<'a> = &'a [(End, End)];
/// Wires, dots, pins and the partition they give.
type Case<'a> = (Wires<'a>, &'a [End], &'a [End], &'a [&'a str]);

/// A drawing with one-pin cells for pins.
#[derive(Debug, Clone, Default)]
pub(crate) struct Drawing {
    pub(crate) wires: Vec<Wire>,
    pub(crate) dots: Vec<Point>,
    pub(crate) pins: Vec<Point>,
    pub(crate) labels: Vec<(Point, &'static str)>,
    pub(crate) ports: Vec<&'static str>,
}

/// The ids of a stored drawing, in the order of its lists.
#[derive(Clone)]
pub(crate) struct Stored {
    pub(crate) bench: Bench,
    pub(crate) view: ViewId,
    pub(crate) wires: Vec<ShapeId>,
    pub(crate) dots: Vec<ShapeId>,
    pub(crate) pins: Vec<InstanceId>,
    pub(crate) labels: Vec<ShapeId>,
    pub(crate) ports: Vec<PortId>,
}

impl Drawing {
    fn new(wires: &[(End, End)], dots: &[End], pins: &[End], labels: &[(&'static str, i64, i64)]) -> Self {
        Self {
            wires: wires.iter().map(|&(from, to)| wire(from, to)).collect(),
            dots: dots.iter().map(|&(x, y)| p(x, y)).collect(),
            pins: pins.iter().map(|&(x, y)| p(x, y)).collect(),
            labels: labels.iter().map(|&(name, x, y)| (p(x, y), name)).collect(),
            ports: Vec::new(),
        }
    }

    pub(crate) fn store(&self) -> Result<Stored> {
        let mut bench = Bench::new()?;
        let cell = bench.device("one", &[("p", (0, 0), InOut)])?;
        let (_, view) = bench.schematic("top")?;
        // Not the order in which `nets` reads them, so that a result in reading order is not in id order.
        let ports = self.ports.iter().map(|name| bench.port(view, name, InOut)).collect::<Result<_>>()?;
        let dots = self.dots.iter().map(|at| bench.dot(view, at.x, at.y)).collect::<Result<_>>()?;
        let labels = self.labels.iter().map(|&(at, name)| bench.label(view, name, at.x, at.y)).collect::<Result<_>>()?;
        let pins = (0..).zip(&self.pins).map(|(n, at)| bench.place(view, cell, &format!("I{n}"), at.x, at.y)).collect::<Result<_>>()?;
        let wires = self.wires.iter().map(|&wire| bench.add(view, Item::Wire(wire))).collect::<Result<_>>()?;
        Ok(Stored { bench, view, wires, dots, pins, labels, ports })
    }

    /// The nets as words for the objects in them, such as `w0 w1 p0`, sorted.
    fn partition(&self) -> Result<Vec<String>> {
        let stored = self.store()?;
        let nets = nets(&stored.bench.db, stored.view)?;
        let word = |id: u64| -> String {
            let lists: [(&str, Vec<u64>); 5] = [
                ("w", stored.wires.iter().map(|id| id.0).collect()),
                ("d", stored.dots.iter().map(|id| id.0).collect()),
                ("p", stored.pins.iter().map(|id| id.0).collect()),
                ("l", stored.labels.iter().map(|id| id.0).collect()),
                ("port", stored.ports.iter().map(|id| id.0).collect()),
            ];
            lists.iter().find_map(|(kind, ids)| ids.iter().position(|&found| found == id).map(|index| format!("{kind}{index}"))).unwrap()
        };
        let mut nets: Vec<String> = nets
            .nets
            .iter()
            .map(|net| {
                let mut words: Vec<String> = members(net).into_iter().map(word).collect();
                words.sort_unstable();
                words.join(" ")
            })
            .collect();
        nets.sort_unstable();
        Ok(nets)
    }
}

fn members(net: &SchematicNet) -> BTreeSet<u64> {
    let pins = net.pins.iter().map(|pin| pin.pin.instance.0);
    pins.chain(net.ports.iter().map(|id| id.0)).chain(net.shapes.iter().map(|id| id.0)).collect()
}

#[test]
fn wires_and_pins_connect_at_nodes_and_nowhere_else() -> Result<()> {
    let across = ((0, 0), (10, 0));
    let up = ((5, -5), (5, 5));
    let cases: [(&str, Case<'_>); 18] = [
        ("shared end", (&[across, ((10, 0), (10, 5))], &[], &[], &["w0 w1"])),
        ("T", (&[across, ((5, 0), (5, 5))], &[], &[], &["w0 w1"])),
        ("crossing", (&[across, up], &[], &[], &["w0", "w1"])),
        ("crossing with a dot", (&[across, up], &[(5, 0)], &[], &["d0 w0 w1"])),
        ("crossing with a pin", (&[across, up], &[], &[(5, 0)], &["p0 w0 w1"])),
        ("crossing with a split wire", (&[((0, 0), (5, 0)), ((5, 0), (10, 0)), up], &[], &[], &["w0 w1 w2"])),
        ("two corners at a point", (&[((0, 0), (5, 0)), ((5, 0), (5, 5)), ((10, 0), (5, 0)), ((5, 0), (5, -5))], &[], &[], &["w0 w1 w2 w3"])),
        ("overlap", (&[across, ((4, 0), (15, 0))], &[], &[], &["w0 w1"])),
        ("one inside another", (&[across, ((4, 0), (6, 0))], &[], &[], &["w0 w1"])),
        ("straight joint", (&[across, ((20, 0), (10, 0))], &[], &[], &["w0 w1"])),
        ("gap of 1", (&[across, ((11, 0), (20, 0))], &[], &[], &["w0", "w1"])),
        ("parallel, 1 apart", (&[across, ((0, 1), (10, 1))], &[], &[], &["w0", "w1"])),
        ("corner on a wire", (&[across, ((3, 3), (3, 0)), ((3, 0), (4, 0))], &[], &[], &["w0 w1 w2"])),
        ("loop", (&[across, ((10, 0), (10, 9)), ((10, 9), (0, 9)), ((0, 9), (0, 0))], &[], &[], &["w0 w1 w2 w3"])),
        ("pin on a pin", (&[], &[], &[(3, 3), (3, 3), (3, 4)], &["p0 p1", "p2"])),
        ("pin in mid-wire", (&[across], &[], &[(7, 0), (7, 1)], &["p0 w0", "p1"])),
        ("pin alone", (&[], &[], &[(0, 0)], &["p0"])),
        ("dot beside a crossing", (&[across, up], &[(6, 0)], &[], &["w0", "w1"])),
    ];
    for (case, (wires, dots, pins, expected)) in cases {
        assert_eq!(Drawing::new(wires, dots, pins, &[]).partition()?, expected, "{case}");
    }
    Ok(())
}

fn names(drawing: &Drawing) -> Result<Vec<NetName>> {
    let stored = drawing.store()?;
    Ok(nets(&stored.bench.db, stored.view)?.nets.into_iter().map(|net| net.name).collect())
}

fn named(name: &str) -> NetName {
    NetName::Named(name.into())
}

fn loose(drawing: &Drawing) -> Result<Vec<(ShapeId, LooseReason)>> {
    let stored = drawing.store()?;
    Ok(nets(&stored.bench.db, stored.view)?.loose.into_iter().map(|loose| (loose.shape, loose.reason)).collect())
}

#[test]
fn one_label_text_is_one_net_and_two_are_a_conflict() -> Result<()> {
    let rows = [((0, 0), (9, 0)), ((0, 2), (9, 2)), ((0, 4), (9, 4))];
    let same = Drawing::new(&rows, &[], &[], &[("a", 1, 0), ("a", 9, 4)]);
    assert_eq!(same.partition()?, ["l0 l1 w0 w2", "w1"]);
    let chain = Drawing::new(&rows, &[], &[], &[("a", 1, 0), ("b", 0, 2), ("a", 3, 2), ("b", 9, 4)]);
    assert_eq!(names(&chain)?, [NetName::Conflict(vec!["a".into(), "b".into()])]);
    // Names are compared exactly here. ERC and netlisting report the case.
    assert_eq!(names(&Drawing::new(&rows[..2], &[], &[], &[("VDD", 1, 0), ("vdd", 1, 2)]))?, [named("VDD"), named("vdd")]);
    assert_eq!(names(&Drawing::new(&[], &[], &[(3, 3)], &[("a", 3, 3)]))?, [named("a")]);
    Ok(())
}

#[test]
fn a_label_that_could_mean_two_things_names_neither() -> Result<()> {
    let (across, up) = (((0, 0), (10, 0)), ((5, -5), (5, 5)));
    let mut crossing = Drawing::new(&[across, up], &[], &[], &[("x", 5, 0)]);
    let stored = crossing.store()?;
    let found = nets(&stored.bench.db, stored.view)?;
    assert_eq!(found.nets.len(), 2, "a label is not a node");
    assert_eq!(found.loose, [Loose { shape: stored.labels[0], at: p(5, 0), reason: LooseReason::LabelOnCrossing }]);
    // Sharing another name does not decide it either.
    crossing.labels.extend([(p(0, 0), "y"), (p(5, 5), "y")]);
    assert_eq!(crossing.partition()?, ["l1 l2 w0 w1"]);
    assert_eq!(loose(&crossing)?, [(stored.labels[0], LooseReason::LabelOnCrossing)]);
    // Wires joined somewhere else are one piece, and so is a crossing with a dot.
    let joined = Drawing::new(&[across, up, ((5, 5), (10, 5)), ((10, 5), (10, 0))], &[], &[], &[("x", 5, 0)]);
    assert_eq!(names(&joined)?, [named("x")]);
    assert_eq!(names(&Drawing::new(&[across, up], &[(5, 0)], &[], &[("x", 5, 0)]))?, [named("x")]);

    let nothing = Drawing::new(&[across], &[(3, 3)], &[], &[("x", 5, 1), ("x", 3, 3)]);
    let ids = nothing.store()?;
    let expected =
        [(ids.dots[0], LooseReason::DotJoinsNothing), (ids.labels[0], LooseReason::LabelOnNothing), (ids.labels[1], LooseReason::LabelOnNothing)];
    assert_eq!(loose(&nothing)?, expected);
    Ok(())
}

#[test]
fn a_dot_needs_two_things_to_join() -> Result<()> {
    let (across, up) = (((0, 0), (10, 0)), ((10, -5), (10, 5)));
    let cases: [(&str, Wires<'_>, &[End], End, bool); 11] = [
        ("alone", &[], &[], (0, 0), true),
        ("in mid-wire", &[across], &[], (5, 0), true),
        ("on a bare end", &[across], &[], (0, 0), true),
        ("on a straight joint", &[across, ((10, 0), (20, 0))], &[], (10, 0), true),
        ("beside a crossing", &[((0, 0), (20, 0)), up], &[], (11, 0), true),
        ("on a corner", &[across, ((10, 0), (10, 5))], &[], (10, 0), false),
        ("on a T", &[across, up], &[], (10, 0), false),
        ("on a crossing", &[((0, 0), (20, 0)), up], &[], (10, 0), false),
        ("on a pin and an end", &[across], &[(0, 0)], (0, 0), false),
        ("on a pin", &[], &[(0, 0)], (0, 0), true),
        ("on two pins", &[], &[(0, 0), (0, 0)], (0, 0), false),
    ];
    for (case, wires, pins, dot, is_loose) in cases {
        assert_eq!(loose(&Drawing::new(wires, &[dot], pins, &[]))?.len(), usize::from(is_loose), "{case}");
    }
    Ok(())
}

#[test]
fn a_port_is_on_the_net_with_its_name() -> Result<()> {
    let mut drawing = Drawing::new(&[((0, 0), (9, 0)), ((0, 2), (9, 2))], &[], &[], &[("a", 0, 0), ("c", 5, 5)]);
    drawing.ports = vec!["a", "b", "c"];
    // The label c is on nothing, so port c stays alone, as b does.
    assert_eq!(drawing.partition()?, ["l0 port0 w0", "port1", "port2", "w1"]);
    drawing.labels.push((p(0, 0), "b"));
    assert_eq!(drawing.partition()?, ["l0 l2 port0 port1 w0", "port2", "w1"]);
    assert_eq!(names(&drawing)?[0], NetName::Conflict(vec!["a".into(), "b".into()]));
    Ok(())
}

#[test]
fn nets_without_a_label_are_named_after_ids_that_never_return() -> Result<()> {
    let drawing = Drawing::new(&[((0, 0), (9, 0)), ((0, 2), (9, 2)), ((9, 2), (9, 5))], &[], &[(9, 0), (0, 0)], &[]);
    let Stored { mut bench, view, wires, pins, .. } = drawing.store()?;
    let generated = |bench: &Bench| -> Result<Vec<String>> {
        let name = |name| if let NetName::Generated(name) = name { name } else { panic!("{name:?}") };
        Ok(nets(&bench.db, view)?.nets.into_iter().map(|net| name(net.name)).collect())
    };
    let before = [format!("_n{}_p", pins[0].0), format!("_w{}", wires[1].0)];
    assert_eq!(generated(&bench)?, before);

    let unrelated = bench.wire(view, (0, 50), (9, 50))?;
    assert_eq!(generated(&bench)?, [before[0].clone(), before[1].clone(), format!("_w{}", unrelated.0)]);

    // The same name at the same place is still another instance.
    let old = bench.db.remove_instance(view, pins[0])?;
    let new = bench.db.place_instance(view, old.master, &old.name, old.transform)?;
    assert_eq!(generated(&bench)?[0], format!("_n{}_p", pins[1].0));
    bench.db.remove_instance(view, pins[1])?;
    assert_eq!(generated(&bench)?[0], format!("_n{}_p", new.0));
    Ok(())
}

/// A saved name means a pin, and not the net the pin was on.
#[test]
fn a_generated_name_goes_with_its_pin() -> Result<()> {
    let drawing = Drawing::new(&[((0, 0), (9, 0)), ((0, 5), (9, 5))], &[], &[(0, 0), (9, 0), (9, 5)], &[]);
    let Stored { mut bench, view, wires, pins, .. } = drawing.store()?;
    let name_of = |bench: &Bench, wire: ShapeId| -> Result<NetName> {
        Ok(nets(&bench.db, view)?.nets.into_iter().find(|net| net.shapes.contains(&wire)).unwrap().name)
    };
    let generated = |pin: InstanceId| NetName::Generated(format!("_n{}_p", pin.0));
    assert_eq!([name_of(&bench, wires[0])?, name_of(&bench, wires[1])?], [generated(pins[0]), generated(pins[2])]);
    bench.db.move_instance(view, pins[0], at(0, 5))?;
    assert_eq!([name_of(&bench, wires[0])?, name_of(&bench, wires[1])?], [generated(pins[1]), generated(pins[0])]);
    Ok(())
}

/// The pins of one instance are told apart by the order of the symbol's ports, not by their names.
#[test]
fn pins_and_nets_are_in_id_order() -> Result<()> {
    let mut bench = Bench::new()?;
    let cell = bench.device("two", &[("z", (0, 0), Input), ("a", (5, 0), Output)])?;
    let (_, view) = bench.schematic("top")?;
    let first = bench.place(view, cell, "I1", 0, 0)?;
    let second = bench.place(view, cell, "I0", 5, 0)?;
    let found = nets(&bench.db, view)?;
    let names: Vec<_> = found.nets.iter().map(|net| net.name.clone()).collect();
    let generated = |id: InstanceId, pin: &str| NetName::Generated(format!("_n{}_{pin}", id.0));
    assert_eq!(names, [generated(first, "z"), generated(first, "a"), generated(second, "a")]);
    let shared: Vec<_> = found.nets[1].pins.iter().map(|pin| (pin.pin.instance, pin.pin.pin.as_str(), pin.at, pin.direction)).collect();
    assert_eq!(shared, [(first, "a", p(5, 0), Output), (second, "z", p(5, 0), Input)]);
    assert_eq!((found.view, found.revision), (view, bench.db.revision()?));
    Ok(())
}

#[test]
fn pins_follow_all_eight_orientations() -> Result<()> {
    let offset = p(100, 10);
    // (1, 2) and (5, 0), mirrored in the x axis first and then turned counter-clockwise.
    let expected = [
        [(101, 12), (105, 10)],
        [(98, 11), (100, 15)],
        [(99, 8), (95, 10)],
        [(102, 9), (100, 5)],
        [(101, 8), (105, 10)],
        [(102, 11), (100, 15)],
        [(99, 12), (95, 10)],
        [(98, 9), (100, 5)],
    ];
    for (transform, expected) in orientations(offset).into_iter().zip(expected) {
        let mut bench = Bench::new()?;
        let cell = bench.device("two", &[("a", (1, 2), InOut), ("b", (5, 0), InOut)])?;
        let (_, view) = bench.schematic("top")?;
        bench.db.place_instance(view, cell, "I", transform)?;
        let found: Vec<_> = nets(&bench.db, view)?.nets.iter().map(|net| (net.pins[0].at.x, net.pins[0].at.y)).collect();
        assert_eq!(found, expected, "{transform:?}");
    }
    Ok(())
}

#[test]
fn a_pin_outside_the_coordinate_range_is_refused_by_name() -> Result<()> {
    let mut bench = Bench::new()?;
    let cell = bench.device("one", &[("p", (1, 0), InOut)])?;
    let (_, view) = bench.schematic("top")?;
    bench.place(view, cell, "I1", 0, 0)?;
    let instance = bench.place(view, cell, "I2", i64::MAX - 1, i64::MIN)?;
    assert_eq!(nets(&bench.db, view)?.nets[1].pins[0].at, p(i64::MAX, i64::MIN));
    bench.db.move_instance(view, instance, at(i64::MAX, 0))?;
    assert_eq!(refusal(nets(&bench.db, view), "schematic::nets"), "pin \"p\" of instance \"I2\" would be outside the coordinate range");
    Ok(())
}

/// The limit is there for symbols with many pins, which are small in a file however often they are placed.
#[test]
fn a_view_with_too_many_pins_is_refused_by_every_reader() -> Result<()> {
    const PINS: usize = 512;
    let mut bench = Bench::new()?;
    let names: Vec<String> = (0..PINS).map(|index| format!("p{index}")).collect();
    let pins: Vec<_> = names.iter().zip(0..).map(|(name, y)| (name.as_str(), (0, y), InOut)).collect();
    let cell = bench.device("wide", &pins)?;
    let (top, view) = bench.schematic("top")?;
    for index in 0..=MAX_PINS_PER_VIEW / PINS {
        bench.place(view, cell, &format!("X{index}"), index as i64, 0)?;
    }
    let line = crate::DeviceLine::Subcircuit { name: "library".into() };
    let device = crate::Device { cell: "wide".into(), line, terminals: names, parameters: Vec::new() };
    let refusals = [
        refusal(nets(&bench.db, view), "schematic::nets"),
        refusal(crate::erc(&bench.db, view), "schematic::erc"),
        refusal(crate::to_netlist(&bench.db, top, &[device]), "schematic::to_netlist"),
    ];
    for reason in refusals {
        assert!(reason.contains(&format!("{view:?} has 262656 instance pins, more than the limit of 262144")), "{reason}");
    }
    Ok(())
}

#[test]
fn only_schematics_have_nets() -> Result<()> {
    let mut bench = Bench::new()?;
    let cell = bench.device("one", &[("p", (0, 0), InOut)])?;
    let layout = bench.db.add_view(cell, ViewKind::Layout)?;
    let symbol = bench.db.find_view(cell, ViewKind::Symbol)?.unwrap();
    for view in [layout, symbol] {
        assert!(refusal(nets(&bench.db, view), "schematic::nets").contains("expected a schematic"));
    }
    assert!(matches!(nets(&bench.db, ViewId(999)), Err(Refusal::Invalid { .. })));
    Ok(())
}

/// The connection rule applied to every pair of objects, with no runs and no sorting.
pub(crate) fn model(drawing: &Drawing, stored: &Stored) -> (Vec<(BTreeSet<u64>, NetName)>, Vec<Loose>) {
    let Drawing { wires, dots, pins, labels, ports } = drawing;
    let on = |wire: &Wire, at: Point| {
        let between = |a: i64, b: i64, c: i64| (a <= b && b <= c) || (c <= b && b <= a);
        between(wire.from.x, at.x, wire.to.x) && between(wire.from.y, at.y, wire.to.y)
    };
    // Wires, then pins, then ports.
    let things_at = |at: Point| -> Vec<usize> {
        let wires_there = (0..wires.len()).filter(|&index| on(&wires[index], at));
        wires_there.chain((0..pins.len()).filter(|&index| pins[index] == at).map(|index| wires.len() + index)).collect()
    };
    let mut group: Vec<usize> = (0..wires.len() + pins.len() + ports.len()).collect();
    let join = |group: &mut Vec<usize>, a: usize, b: usize| {
        let (from, to) = (group[a], group[b]);
        group.iter_mut().filter(|group| **group == from).for_each(|group| *group = to);
    };
    for node in wires.iter().flat_map(|wire| [wire.from, wire.to]).chain(dots.iter().copied()).chain(pins.iter().copied()) {
        let things = things_at(node);
        things.windows(2).for_each(|pair| join(&mut group, pair[0], pair[1]));
    }

    let mut loose = Vec::new();
    let mut given: Vec<(usize, &str)> = Vec::new();
    let mut attached: Vec<(usize, u64)> = Vec::new();
    for (&(at, name), id) in labels.iter().zip(&stored.labels) {
        let things = things_at(at);
        let pieces: BTreeSet<usize> = things.iter().map(|&thing| group[thing]).collect();
        match pieces.len() {
            0 => loose.push(Loose { shape: *id, at, reason: LooseReason::LabelOnNothing }),
            1 => {
                given.push((things[0], name));
                attached.push((things[0], id.0));
            }
            _ => loose.push(Loose { shape: *id, at, reason: LooseReason::LabelOnCrossing }),
        }
    }
    for (&at, id) in dots.iter().zip(&stored.dots) {
        let level = wires.iter().any(|wire| on(wire, at) && wire.from.y == wire.to.y);
        let upright = wires.iter().any(|wire| on(wire, at) && wire.from.x == wire.to.x);
        if usize::from(level) + usize::from(upright) + pins.iter().filter(|&&pin| pin == at).count() < 2 {
            loose.push(Loose { shape: *id, at, reason: LooseReason::DotJoinsNothing });
        } else {
            attached.push((things_at(at)[0], id.0));
        }
    }
    loose.sort_by_key(|loose| loose.shape);
    given.extend((wires.len() + pins.len()..).zip(ports.iter().copied()));
    for (index, &(thing, name)) in given.iter().enumerate() {
        given[..index].iter().filter(|(_, other)| *other == name).for_each(|&(other, _)| join(&mut group, thing, other));
    }

    let ids: Vec<u64> =
        stored.wires.iter().map(|id| id.0).chain(stored.pins.iter().map(|id| id.0)).chain(stored.ports.iter().map(|id| id.0)).collect();
    let mut nets: Vec<(BTreeSet<u64>, NetName)> = Vec::new();
    for root in group.iter().copied().collect::<BTreeSet<_>>() {
        let things: Vec<usize> = (0..group.len()).filter(|&thing| group[thing] == root).collect();
        let names: BTreeSet<&str> = given.iter().filter(|(thing, _)| group[*thing] == root).map(|&(_, name)| name).collect();
        let names: Vec<String> = names.into_iter().map(str::to_owned).collect();
        let lowest = |range: std::ops::Range<usize>| things.iter().filter(|thing| range.contains(thing)).map(|&thing| ids[thing]).min();
        let name = match names.len() {
            0 => NetName::Generated(match lowest(wires.len()..wires.len() + pins.len()) {
                Some(pin) => format!("_n{pin}_p"),
                None => format!("_w{}", lowest(0..wires.len()).unwrap()),
            }),
            1 => NetName::Named(names[0].clone()),
            _ => NetName::Conflict(names),
        };
        let shapes = attached.iter().filter(|(thing, _)| group[*thing] == root).map(|&(_, id)| id);
        nets.push((things.iter().map(|&thing| ids[thing]).chain(shapes).collect(), name));
    }
    nets.sort_by_key(|(members, _)| members.first().copied());
    (nets, loose)
}

fn point() -> impl Strategy<Value = Point> {
    (0_i64..8, 0_i64..8).prop_map(|(x, y)| p(x, y))
}

fn drawings() -> impl Strategy<Value = Drawing> {
    let wire = (point(), any::<bool>(), 1_i64..5).prop_map(|(from, across, length)| {
        let to = if across { p(from.x + length, from.y) } else { p(from.x, from.y + length) };
        Wire { from, to }
    });
    let label = (point(), select(vec!["a", "b", "c", "d"]));
    let ports = prop::sample::subsequence(vec!["a", "b", "e"], 0..3);
    (list(wire, 0..9), list(point(), 0..4), list(point(), 0..5), list(label, 0..5), ports).prop_map(|(wires, dots, pins, labels, ports)| Drawing {
        wires,
        dots,
        pins,
        labels,
        ports,
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1000))]

    #[test]
    fn nets_match_a_pairwise_model(drawing in drawings()) {
        let stored = drawing.store()?;
        let found = nets(&stored.bench.db, stored.view)?;
        let (expected, loose) = model(&drawing, &stored);
        let actual: Vec<_> = found.nets.iter().map(|net| (members(net), net.name.clone())).collect();
        prop_assert_eq!(actual, expected);
        prop_assert_eq!(found.loose, loose);
        prop_assert!(found.nets.iter().all(|net| net.shapes.is_sorted() && net.ports.is_sorted() && net.pins.is_sorted_by_key(|pin| pin.pin.instance)));
    }

    /// Turning the drawing, moving it to either end of the range, swapping the ends of wires and adding
    /// things in another order change no connection.
    #[test]
    fn connections_do_not_depend_on_how_a_drawing_is_placed_or_made(
        drawing in drawings(),
        orientation in 0_usize..8,
        offset in select(vec![p(0, 0), p(i64::MAX - 12, i64::MIN + 12), p(i64::MIN + 12, i64::MAX - 12)]),
    ) {
        let placed: Transform = orientations(offset)[orientation];
        let there = |at: Point| placed.apply(at);
        let mut moved = drawing.clone();
        for wire in &mut moved.wires {
            *wire = Wire { from: there(wire.to)?, to: there(wire.from)? };
        }
        for point in moved.dots.iter_mut().chain(&mut moved.pins).chain(moved.labels.iter_mut().map(|(at, _)| at)) {
            *point = there(*point)?;
        }
        prop_assert_eq!(moved.partition()?, drawing.partition()?);

        // Reversing the lists renumbers the words, so only the sizes of the nets can be compared.
        let mut reversed = drawing.clone();
        reversed.wires.reverse();
        reversed.pins.reverse();
        reversed.labels.reverse();
        reversed.dots.reverse();
        let count = |words: &str, kind: char| words.split(' ').filter(|word| word.starts_with(kind) && !word.starts_with("port")).count();
        let sizes = |drawing: &Drawing| -> Result<Vec<[usize; 4]>> {
            let mut sizes: Vec<_> = drawing.partition()?.iter().map(|net| ['w', 'p', 'l', 'd'].map(|kind| count(net, kind))).collect();
            sizes.sort_unstable();
            Ok(sizes)
        };
        prop_assert_eq!(sizes(&reversed)?, sizes(&drawing)?);
    }

    /// A label cannot take the name of a net that has none.
    #[test]
    fn generated_names_are_not_label_names(drawing in drawings()) {
        for name in names(&drawing)? {
            if let NetName::Generated(name) = name {
                let label = Item::Label { at: p(0, 0), name };
                prop_assert!(label.to_shape().is_err());
            }
        }
    }
}

/// Every direction can stand on a net; `nets` does not judge them.
#[test]
fn directions_come_from_the_symbol() -> Result<()> {
    use PortDirection::{Ground, Supply};
    for direction in [Input, Output, InOut, Supply, Ground] {
        let mut bench = Bench::new()?;
        let cell = bench.device("one", &[("p", (0, 0), direction)])?;
        let (_, view) = bench.schematic("top")?;
        bench.place(view, cell, "I", 0, 0)?;
        assert_eq!(nets(&bench.db, view)?.nets[0].pins[0].direction, direction);
    }
    Ok(())
}
