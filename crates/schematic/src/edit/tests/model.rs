//! Edits of small sheets against a second opinion: the pairwise model of the nets, before and after, and
//! rules written out object by object.

use std::collections::{BTreeMap, BTreeSet};

use proptest::collection::vec as list;
use proptest::prelude::*;
use proptest::sample::select;

use super::*;
use crate::Loose;
use crate::nets::tests::{Drawing as Lists, Stored, model};

/// A drawing as lists and as it is stored.
#[derive(Clone)]
struct Sheet {
    lists: Lists,
    stored: Stored,
}

/// The class of an object before an edit: a net by its number, or an object that does nothing by its id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Class {
    Net(usize),
    Own(u64),
}

/// The nets of a sheet by the model alone.
struct Known<'a> {
    sheet: &'a Sheet,
    nets: Vec<(BTreeSet<u64>, NetName)>,
    loose: Vec<Loose>,
}

fn on(wire: &Wire, at: Point) -> bool {
    let (low, high) = (p(wire.from.x.min(wire.to.x), wire.from.y.min(wire.to.y)), p(wire.from.x.max(wire.to.x), wire.from.y.max(wire.to.y)));
    low.x <= at.x && at.x <= high.x && low.y <= at.y && at.y <= high.y
}

/// Every step of length 1 along a wire.
fn steps(wire: &Wire) -> BTreeSet<(Point, Point)> {
    let (low, high) = (wire.from.min(wire.to), wire.from.max(wire.to));
    let (dx, dy) = (i64::from(low.x != high.x), i64::from(low.y != high.y));
    let count = high.x - low.x + high.y - low.y;
    (0..count).map(|step| (p(low.x + dx * step, low.y + dy * step), p(low.x + dx * (step + 1), low.y + dy * (step + 1)))).collect()
}

fn names(name: &NetName) -> Vec<&str> {
    match name {
        NetName::Named(name) => vec![name],
        NetName::Conflict(names) => names.iter().map(String::as_str).collect(),
        NetName::Generated(_) => vec![],
    }
}

impl<'a> Known<'a> {
    fn new(sheet: &'a Sheet) -> Self {
        let (nets, loose) = model(&sheet.lists, &sheet.stored);
        Self { sheet, nets, loose }
    }

    fn net_of(&self, id: u64) -> Option<usize> {
        self.nets.iter().position(|(members, _)| members.contains(&id))
    }

    fn named(&self, name: &str) -> Option<usize> {
        self.nets.iter().position(|(_, names_of)| names(names_of).contains(&name))
    }

    fn label(&self, id: u64) -> Option<&'static str> {
        self.sheet.stored.labels.iter().position(|label| label.0 == id).map(|index| self.sheet.lists.labels[index].1)
    }

    fn class(&self, id: u64) -> Option<Class> {
        if let Some(net) = self.net_of(id) {
            return Some(Class::Net(net));
        }
        let loose = self.loose.iter().any(|loose| loose.shape.0 == id);
        loose.then(|| self.label(id).and_then(|name| self.named(name)).map_or(Class::Own(id), Class::Net))
    }

    /// The ids of everything at a point.
    fn at(&self, at: Point) -> Vec<u64> {
        let Sheet { lists, stored } = self.sheet;
        let wires = lists.wires.iter().zip(&stored.wires).filter(|(wire, _)| on(wire, at)).map(|(_, id)| id.0);
        let pins = lists.pins.iter().zip(&stored.pins).filter(|(pin, _)| **pin == at).map(|(_, id)| id.0);
        let dots = lists.dots.iter().zip(&stored.dots).filter(|(dot, _)| **dot == at).map(|(_, id)| id.0);
        let labels = lists.labels.iter().zip(&stored.labels).filter(|((label, _), _)| *label == at).map(|(_, id)| id.0);
        wires.chain(pins).chain(dots).chain(labels).collect()
    }

    fn classes_at(&self, at: Point) -> BTreeSet<Class> {
        self.at(at).into_iter().filter_map(|id| self.class(id)).collect()
    }

    /// Whether wires of two nets are at the point.
    fn is_open_crossing(&self, at: Point) -> bool {
        let Sheet { lists, stored } = self.sheet;
        let wires = lists.wires.iter().zip(&stored.wires).filter(|(wire, _)| on(wire, at));
        wires.map(|(_, id)| self.net_of(id.0)).collect::<BTreeSet<_>>().len() > 1
    }

    /// The labels and ports that name a net.
    fn givers(&self, net: usize) -> BTreeSet<u64> {
        let Stored { labels, ports, .. } = &self.sheet.stored;
        let all = labels.iter().map(|id| id.0).chain(ports.iter().map(|id| id.0));
        all.filter(|id| self.nets[net].0.contains(id)).collect()
    }

    fn name_given(&self, id: u64) -> &'static str {
        let port = || self.sheet.stored.ports.iter().position(|port| port.0 == id).map(|index| self.sheet.lists.ports[index]);
        self.label(id).or_else(port).unwrap()
    }

    /// Two different names on two nets that SPICE reads as one.
    fn twins(&self) -> BTreeSet<(String, String)> {
        let given: Vec<(usize, &str)> =
            self.nets.iter().enumerate().flat_map(|(net, (_, name))| names(name).into_iter().map(move |name| (net, name))).collect();
        let pairs = given.iter().flat_map(|a| given.iter().map(move |b| (a, b)));
        pairs.filter(|(a, b)| a.0 != b.0 && a.1 != b.1 && a.1.eq_ignore_ascii_case(b.1)).map(|(a, b)| (a.1.into(), b.1.into())).collect()
    }
}

/// Why an edit from one sheet to the next should be refused, if it should.
fn verdict(before: &Sheet, after: &Sheet, asked: Asked<'_>) -> Option<&'static str> {
    let (old, new) = (Known::new(before), Known::new(after));
    let is_new = |id: u64| !before.stored.bench.db.view(before.stored.view).unwrap().shapes.contains_key(&ShapeId(id));

    let wires = &after.lists.wires;
    for (index, wire) in wires.iter().enumerate().filter(|&(index, _)| is_new(after.stored.wires[index].0)) {
        if (0..wires.len()).any(|other| other != index && !steps(wire).is_disjoint(&steps(&wires[other]))) {
            return Some("runs along a wire");
        }
    }
    let again = |ids: &[ShapeId], same: &dyn Fn(usize, usize) -> bool| {
        (0..ids.len()).any(|index| is_new(ids[index].0) && (0..index).any(|other| same(index, other)))
    };
    let Lists { labels, dots, .. } = &after.lists;
    if again(&after.stored.labels, &|a, b| labels[a] == labels[b]) || again(&after.stored.dots, &|a, b| dots[a] == dots[b]) {
        return Some("is already there");
    }

    let place_of =
        |sheet: &Sheet, instance: InstanceId| sheet.stored.pins.iter().position(|&pin| pin == instance).map(|index| sheet.lists.pins[index]);
    let (ends, wanted): (Vec<Point>, BTreeSet<Class>) = match asked {
        Asked::Nothing => (vec![], BTreeSet::new()),
        Asked::Wire { from, to } => (vec![from, to], old.classes_at(from).union(&old.classes_at(to)).copied().collect()),
        Asked::Junction(at) => (vec![], old.classes_at(at)),
        Asked::Label { at, name } => (vec![], old.classes_at(at).into_iter().chain(old.named(name).map(Class::Net)).collect()),
        Asked::Pins(instance) => {
            let at = place_of(after, instance).unwrap();
            (vec![at], old.classes_at(at).into_iter().chain(old.class(instance.0)).collect())
        }
    };
    if ends.iter().any(|&at| old.is_open_crossing(at)) {
        return Some("two wires cross");
    }
    for (members, _) in &new.nets {
        let classes: BTreeSet<Class> = members.iter().filter_map(|&id| old.class(id)).collect();
        let has_new = members.iter().any(|&id| old.class(id).is_none());
        let is_asked = matches!(asked, Asked::Pins(instance) if members.contains(&instance.0));
        if if has_new || is_asked { !classes.is_subset(&wanted) } else { classes.len() > 1 } {
            return Some("not asked for");
        }
    }

    if new.loose.iter().any(|loose| old.loose.iter().all(|known| known.shape != loose.shape)) {
        return Some("does nothing");
    }
    let conflicts = |known: &Known<'_>| -> Vec<BTreeSet<u64>> {
        (0..known.nets.len()).filter(|&net| names(&known.nets[net].1).len() > 1).map(|net| known.givers(net)).collect()
    };
    let known = conflicts(&old);
    if conflicts(&new).iter().any(|givers| known.iter().all(|known| !givers.is_subset(known))) {
        return Some("two names");
    }
    if !new.twins().is_subset(&old.twins()) {
        return Some("case");
    }
    let grounds = |known: &Known<'_>| -> BTreeSet<u64> {
        let givers = (0..known.nets.len()).flat_map(|net| known.givers(net));
        givers.filter(|&id| known.name_given(id) == "gnd").collect()
    };
    (!grounds(&new).is_subset(&grounds(&old))).then_some("ground")
}

/// The dots that a reader would miss: at a node on a new wire that wire leaves in three or four directions.
fn expected_dots(sheet: &Sheet, drawn: &[Wire]) -> Vec<Point> {
    let Lists { wires, dots, pins, .. } = &sheet.lists;
    let covered: BTreeSet<(Point, Point)> = wires.iter().flat_map(steps).collect();
    let nodes: BTreeSet<Point> = wires.iter().flat_map(|wire| [wire.from, wire.to]).chain(pins.iter().copied()).collect();
    let arms = |at: Point| covered.iter().filter(|&&(from, to)| from == at || to == at).count();
    nodes.into_iter().filter(|&at| arms(at) >= 3 && !dots.contains(&at) && drawn.iter().any(|wire| on(wire, at))).collect()
}

#[derive(Debug, Clone, Copy)]
enum Op {
    Wire(Point, Point),
    Dot(Point),
    Label(Point, &'static str),
    Port(Point, &'static str),
    Place(Point, bool),
    Move(usize, Point, bool),
}

impl Sheet {
    fn new(lists: &Lists) -> Result<Self> {
        Ok(Self { stored: lists.store()?, lists: lists.clone() })
    }

    fn wire(&mut self, wire: Wire) -> Result<()> {
        self.lists.wires.push(wire);
        self.stored.wires.push(self.stored.bench.add(self.stored.view, Item::Wire(wire))?);
        Ok(())
    }

    fn dot(&mut self, at: Point) -> Result<()> {
        self.lists.dots.push(at);
        self.stored.dots.push(self.stored.bench.dot(self.stored.view, at.x, at.y)?);
        Ok(())
    }

    fn label(&mut self, at: Point, name: &'static str) -> Result<()> {
        self.lists.labels.push((at, name));
        self.stored.labels.push(self.stored.bench.label(self.stored.view, name, at.x, at.y)?);
        Ok(())
    }

    fn remove_dot(&mut self, id: ShapeId) -> Result<()> {
        let index = self.stored.dots.iter().position(|&dot| dot == id).unwrap();
        self.lists.dots.remove(index);
        self.stored.dots.remove(index);
        self.stored.bench.db.remove_shape(self.stored.view, id).map(drop)
    }

    /// `check_edit` and the model give one answer, which is returned.
    fn judge(&self, after: &Sheet, asked: Asked<'_>) -> std::result::Result<bool, TestCaseError> {
        let found = check_edit(&self.stored.bench.db, &after.stored.bench.db, self.stored.view, asked);
        let expected = verdict(self, after, asked);
        prop_assert_eq!(found.is_ok(), expected.is_none(), "{:?}, and the model says {:?}", found, expected);
        Ok(found.is_ok())
    }

    /// Do the steps of an edit as a session does them, and check each answer. Whether it was accepted.
    fn edit(&mut self, op: Op) -> std::result::Result<bool, TestCaseError> {
        let view = self.stored.view;
        let mut after = self.clone();
        match op {
            Op::Wire(from, to) => {
                let routes = wire_routes(&self.stored.bench.db, view, from, to);
                let mut candidates = vec![[Wire { from, to: p(to.x, from.y) }, Wire { from: p(to.x, from.y), to }]];
                candidates.push([Wire { from: to, to: p(from.x, to.y) }, Wire { from: p(from.x, to.y), to: from }]);
                let covered: BTreeSet<_> = self.lists.wires.iter().flat_map(steps).collect();
                if candidates.iter().any(|route| route.iter().all(|wire| steps(wire).is_subset(&covered))) {
                    prop_assert!(routes.is_err(), "nothing is left to draw");
                    return Ok(false);
                }
                let routes = routes?;
                prop_assert_eq!(routes.len(), if from.x == to.x || from.y == to.y { 1 } else { 2 });
                for (route, candidate) in routes.into_iter().zip(candidates) {
                    prop_assert_eq!(&route, &candidate.into_iter().filter(|wire| wire.from != wire.to).collect::<Vec<_>>());
                    let mut after = self.clone();
                    route.iter().try_for_each(|&wire| after.wire(wire))?;
                    let bare = Known::new(&after).nets;
                    let dots = missing_dots(&after.stored.bench.db, view, &route)?;
                    prop_assert_eq!(&dots, &expected_dots(&after, &route));
                    dots.iter().try_for_each(|&at| after.dot(at))?;
                    prop_assert_eq!(Known::new(&after).nets.len(), bare.len(), "a dot at a node joins nothing");
                    if self.judge(&after, Asked::Wire { from, to })? {
                        *self = after;
                        return Ok(true);
                    }
                }
                return Ok(false);
            }
            Op::Dot(at) => after.dot(at)?,
            Op::Label(at, name) => after.label(at, name)?,
            Op::Port(at, name) => {
                if self.lists.ports.contains(&name) {
                    return Ok(false);
                }
                let known = Known::new(self);
                let there: BTreeSet<_> = known.at(at).into_iter().filter_map(|id| known.net_of(id)).collect();
                let has_label = |net: usize| known.givers(net).into_iter().any(|id| known.label(id) == Some(name));
                let needed = !(there.len() == 1 && there.into_iter().all(has_label));
                prop_assert_eq!(needs_label(&self.stored.bench.db, view, at, name)?, needed);
                after.lists.ports.push(name);
                after.stored.ports.push(after.stored.bench.port(view, name, InOut)?);
                if needed {
                    after.label(at, name)?;
                }
            }
            Op::Place(to, _) => {
                let one = after.stored.bench.db.find_cell(after.stored.bench.library, "one")?;
                let id = after.stored.bench.place(view, one, &format!("N{}", after.lists.pins.len()), to.x, to.y)?;
                after.lists.pins.push(to);
                after.stored.pins.push(id);
            }
            Op::Move(pick, to, _) => {
                let Some(index) = pick.checked_rem(after.lists.pins.len()) else { return Ok(false) };
                after.lists.pins[index] = to;
                after.stored.bench.db.move_instance(view, after.stored.pins[index], at(to.x, to.y))?;
                let left = loosened(&self.stored.bench.db, &after.stored.bench.db, view)?;
                let (old, new) = (Known::new(self), Known::new(&after));
                let expected: Vec<ShapeId> =
                    new.loose.iter().map(|loose| loose.shape).filter(|id| old.loose.iter().all(|loose| loose.shape != *id)).collect();
                prop_assert_eq!(left.dots.iter().chain(&left.labels).copied().collect::<BTreeSet<_>>(), expected.into_iter().collect());
                prop_assert!(left.labels.iter().all(|id| self.stored.labels.contains(id)));
                left.dots.into_iter().try_for_each(|id| after.remove_dot(id))?;
            }
        }
        let asked = match op {
            Op::Dot(at) => Asked::Junction(at),
            Op::Label(at, name) | Op::Port(at, name) => Asked::Label { at, name },
            Op::Place(_, true) => Asked::Pins(*after.stored.pins.last().unwrap()),
            Op::Move(pick, _, true) => Asked::Pins(after.stored.pins[pick % after.stored.pins.len()]),
            _ => Asked::Nothing,
        };
        let accepted = self.judge(&after, asked)?;
        if accepted {
            *self = after;
        }
        Ok(accepted)
    }
}

const NAMES: [&str; 4] = ["a", "A", "b", "gnd"];

fn point() -> impl Strategy<Value = Point> {
    (0_i64..6, 0_i64..6).prop_map(|(x, y)| p(x, y))
}

fn sheets() -> impl Strategy<Value = Lists> {
    let wire = (point(), any::<bool>(), 1_i64..4).prop_map(|(from, level, length)| {
        let to = if level { p(from.x + length, from.y) } else { p(from.x, from.y + length) };
        Wire { from, to }
    });
    let label = (point(), select(NAMES.to_vec()));
    let ports = prop::sample::subsequence(vec!["a", "b", "c"], 0..3);
    let lists = (list(wire, 0..6), list(point(), 0..3), list(point(), 0..4), list(label, 0..4), ports);
    lists.prop_map(|(wires, dots, pins, labels, ports)| Lists { wires, dots, pins, labels, ports })
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        4 => (point(), point()).prop_filter("a wire has two ends", |(from, to)| from != to).prop_map(|(from, to)| Op::Wire(from, to)),
        1 => point().prop_map(Op::Dot),
        2 => (point(), select(NAMES.to_vec())).prop_map(|(at, name)| Op::Label(at, name)),
        2 => (point(), select(vec!["a", "A", "c", "gnd"])).prop_map(|(at, name)| Op::Port(at, name)),
        2 => (point(), any::<bool>()).prop_map(|(at, connect)| Op::Place(at, connect)),
        2 => (0_usize..4, point(), any::<bool>()).prop_map(|(pick, at, connect)| Op::Move(pick, at, connect)),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1000))]

    /// On a sheet that may hold any fault, every edit gets the answer of the model.
    #[test]
    fn an_edit_is_accepted_exactly_when_the_model_finds_only_what_was_asked(lists in sheets(), op in op()) {
        Sheet::new(&lists)?.edit(op)?;
    }

    /// A drawing made only of accepted edits has no name that is in doubt, and nothing that does nothing.
    #[test]
    fn a_drawing_made_of_accepted_edits_can_be_netlisted(ops in list(op(), 1..12)) {
        let mut sheet = Sheet::new(&Lists::default())?;
        for op in ops {
            sheet.edit(op)?;
        }
        let Stored { bench, view, .. } = &sheet.stored;
        prop_assert!(!erc(&bench.db, *view)?.violations.iter().any(|found| found.rule.stops_netlist()));
    }
}

/// The strategies reach both answers for every kind of edit, or the property would say little.
#[test]
fn both_answers_come_up_for_every_kind_of_edit() -> std::result::Result<(), TestCaseError> {
    use proptest::strategy::ValueTree;
    use proptest::test_runner::TestRunner;

    let mut runner = TestRunner::deterministic();
    let mut seen: BTreeMap<&str, [u32; 2]> = BTreeMap::new();
    for _ in 0..600 {
        let (lists, op) = (sheets(), op()).new_tree(&mut runner).unwrap().current();
        let kind = match op {
            Op::Wire(..) => "wire",
            Op::Dot(_) => "dot",
            Op::Label(..) => "label",
            Op::Port(..) => "port",
            Op::Place(_, false) => "place",
            Op::Place(_, true) => "place and connect",
            Op::Move(_, _, false) => "move",
            Op::Move(_, _, true) => "move and connect",
        };
        seen.entry(kind).or_default()[usize::from(Sheet::new(&lists)?.edit(op)?)] += 1;
    }
    assert_eq!(seen.len(), 8);
    assert!(seen.values().all(|counts| counts.iter().all(|&count| count > 0)), "{seen:?}");
    Ok(())
}
