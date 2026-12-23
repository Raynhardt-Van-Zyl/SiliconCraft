//! Edits of a schematic: where to draw wires, and what an edit may connect.
//!
//! An edit is made on a copy of the design. The checks here compare the nets of the schematic before and
//! after it, so they hold whatever commands made the copy. They store nothing.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use siliconcraft_database::{CellId, Database, InstanceId, PortId, ShapeId, ViewId, ViewKind};
use siliconcraft_geometry::{Coord, Point};

use crate::erc::{ErcRule, ErcViolation, examine};
use crate::nets::trace;
use crate::read::{Masters, Sheet};
use crate::symbol::read_symbol;
use crate::wire::{Runs, junctions, route_wire};
use crate::{ErcObject, MAX_PINS_PER_VIEW, NetName, Nets, PinRef, Refusal, Result, SchematicNet, Wire, locate, place};

/// The most objects that a refusal lists on each side.
const LISTED: usize = 5;
/// The most pins of a symbol that the refusal of an unknown one lists.
const PINS_LISTED: usize = 20;

/// A place in a schematic: a point, or wherever a pin is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Anchor {
    At(Point),
    Pin(PinRef),
}

impl Anchor {
    /// The point in the coordinates of the schematic. An instance or a pin that does not exist is refused,
    /// and the refusal of a pin names those there are.
    pub fn resolve(&self, database: &Database, view: ViewId) -> Result<Point> {
        const WHAT: &str = "schematic::Anchor::resolve";
        let PinRef { instance, pin } = match self {
            Self::At(at) => return Ok(*at),
            Self::Pin(pin) => pin,
        };
        let Some(placed) = database.view(view)?.instances.get(instance) else {
            return Err(Refusal::invalid(WHAT, format!("{view:?} has no {instance:?}")));
        };
        let about = |refusal| locate(refusal, format_args!("instance {:?}", placed.name));
        let symbol = read_symbol(database, placed.master, WHAT).map_err(about)?;
        let Some(found) = symbol.pins.iter().find(|found| found.name == *pin) else {
            let pins: Vec<&str> = symbol.pins.iter().take(PINS_LISTED).map(|pin| pin.name.as_str()).collect();
            let more = symbol.pins.len() - pins.len();
            let more = if more > 0 { format!(" and {more} more") } else { String::new() };
            return Err(about(Refusal::invalid(WHAT, format!("it has no pin {pin:?}, only {pins:?}{more}"))));
        };
        placed.transform.apply(found.at).map_err(|_| about(Refusal::unsupported(WHAT, format!("pin {pin:?} would be outside the coordinate range"))))
    }
}

/// What an edit was asked to connect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asked<'a> {
    Nothing,
    /// The nets at the two ends.
    Wire {
        from: Point,
        to: Point,
    },
    /// Every wire and pin at the point.
    Junction(Point),
    /// What is at the point, and the net that has the name already.
    Label {
        at: Point,
        name: &'a str,
    },
    /// Whatever the pins of this instance touch.
    Pins(InstanceId),
}

/// Dots and labels that act before an edit and do nothing after it, in id order.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Loosened {
    pub dots: Vec<ShapeId>,
    pub labels: Vec<ShapeId>,
}

/// An object of a drawing that can be in a net. The ids of all kinds come from one counter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Key<'a> {
    Pin(InstanceId, &'a str),
    Port(PortId),
    Shape(ShapeId),
}

/// Every object in a net, pins first.
fn keys(net: &SchematicNet) -> impl Iterator<Item = Key<'_>> {
    let pins = net.pins.iter().map(|pin| Key::Pin(pin.pin.instance, &pin.pin.pin));
    pins.chain(net.ports.iter().map(|&id| Key::Port(id))).chain(net.shapes.iter().map(|&id| Key::Shape(id)))
}

/// A schematic view with its nets.
struct Drawing<'a> {
    sheet: Sheet<'a>,
    /// The numbers of its pins, sorted by instance and name.
    pins_by_name: Vec<usize>,
    nets: Nets,
    masters: Masters,
}

impl<'a> Drawing<'a> {
    fn read(database: &'a Database, view: ViewId, what: &'static str) -> Result<Self> {
        let mut masters = Masters::default();
        let sheet = Sheet::read(database, view, &mut masters, MAX_PINS_PER_VIEW, what)?;
        let nets = trace(&sheet, database.revision()?);
        let mut pins_by_name: Vec<usize> = (0..sheet.pins.len()).collect();
        pins_by_name.sort_unstable_by_key(|&index| &sheet.pins[index].pin);
        Ok(Self { sheet, pins_by_name, nets, masters })
    }

    fn dot(&self, id: ShapeId) -> Option<Point> {
        self.sheet.dots.binary_search_by_key(&id, |&(id, _)| id).ok().map(|index| self.sheet.dots[index].1)
    }

    fn pin(&self, instance: InstanceId, name: &str) -> Option<Point> {
        let pin = |index: usize| &self.sheet.pins[index];
        let found = self.pins_by_name.binary_search_by(|&index| (pin(index).pin.instance, pin(index).pin.pin.as_str()).cmp(&(instance, name)));
        found.ok().map(|found| pin(self.pins_by_name[found]).at)
    }

    fn pins_of(&self, instance: InstanceId) -> impl Iterator<Item = (Key<'_>, Point)> {
        let start = self.sheet.pins.partition_point(|pin| pin.pin.instance < instance);
        let pins = self.sheet.pins[start..].iter().take_while(move |pin| pin.pin.instance == instance);
        pins.map(|pin| (Key::Pin(pin.pin.instance, &pin.pin.pin), pin.at))
    }

    /// The place of an object that has one point.
    fn point(&self, key: Key<'_>) -> Option<Point> {
        match key {
            Key::Pin(instance, name) => self.pin(instance, name),
            Key::Shape(id) => self.sheet.label(id).map(|label| label.at).or_else(|| self.dot(id)),
            Key::Port(_) => None,
        }
    }

    fn instance_name(&self, id: InstanceId) -> &str {
        self.sheet.view.instances.get(&id).map_or("?", |instance| instance.name.as_str())
    }

    /// An object as text. The id of a new shape means nothing to the reader yet.
    fn describe(&self, key: Key<'_>, is_new: bool) -> String {
        let at = self.point(key).map(|at| format!(" at {}", place(at))).unwrap_or_default();
        let number = |id: ShapeId| if is_new { String::new() } else { format!(" {}", id.0) };
        let the = if is_new { "the new " } else { "" };
        match key {
            Key::Pin(instance, name) => format!("pin {name:?} of instance {:?}{at}", self.instance_name(instance)),
            Key::Port(id) => format!("{the}port {:?}", self.sheet.view.ports.get(&id).map_or("?", |port| port.name.as_str())),
            Key::Shape(id) => match (self.sheet.wire(id), self.sheet.label(id)) {
                (Some(wire), _) => format!("{the}wire{} from {} to {}", number(id), place(wire.from), place(wire.to)),
                (_, Some(label)) => format!("{the}label{} {:?}{at}", number(id), label.name),
                _ => format!("{the}dot{}{at}", number(id)),
            },
        }
    }
}

fn is_on(wire: Wire, at: Point) -> bool {
    let within = |a: Coord, b: Coord, at: Coord| a.min(b) <= at && at <= a.max(b);
    within(wire.from.x, wire.to.x, at.x) && within(wire.from.y, wire.to.y, at.y)
}

/// The nets before an edit as classes: the objects of one class were connected already. A label that does
/// nothing is in the class of the net with its name if there is one, and otherwise in one of its own. A dot
/// that does nothing is in a class of its own.
struct Classes<'a> {
    of: HashMap<Key<'a>, usize>,
    names: HashMap<&'a str, usize>,
    runs: Runs,
    /// The class of each run.
    run: Vec<usize>,
    /// The classes of the pins at each point, and of the labels and dots there that do nothing.
    at: BTreeMap<Point, Vec<usize>>,
}

impl<'a> Classes<'a> {
    fn new(before: &'a Drawing<'_>) -> Self {
        let Drawing { sheet, nets, .. } = before;
        let mut of = HashMap::new();
        let mut names: HashMap<&str, usize> = HashMap::new();
        let mut at: BTreeMap<Point, Vec<usize>> = BTreeMap::new();
        for (class, net) in nets.nets.iter().enumerate() {
            of.extend(keys(net).map(|key| (key, class)));
            net.pins.iter().for_each(|pin| at.entry(pin.at).or_default().push(class));
            match &net.name {
                NetName::Named(name) => names.extend([(name.as_str(), class)]),
                NetName::Conflict(all) => names.extend(all.iter().map(|name| (name.as_str(), class))),
                NetName::Generated(_) => {}
            }
        }
        for (own, loose) in (nets.nets.len()..).zip(&nets.loose) {
            let named = sheet.label(loose.shape).and_then(|label| names.get(label.name.as_str()));
            let class = named.copied().unwrap_or(own);
            of.insert(Key::Shape(loose.shape), class);
            at.entry(loose.at).or_default().push(class);
        }
        let runs = Runs::new(sheet.wires.iter().map(|&(_, wire)| wire));
        let mut run = vec![0; runs.len()];
        for &(id, wire) in &sheet.wires {
            let [level, upright] = runs.through(wire.from);
            let found = if wire.from.y == wire.to.y { level } else { upright };
            if let (Some(index), Some(&class)) = (found, of.get(&Key::Shape(id))) {
                run[index] = class;
            }
        }
        Self { of, names, runs, run, at }
    }

    /// The classes of everything at a point.
    fn at(&self, at: Point) -> impl Iterator<Item = usize> {
        self.runs.through(at).into_iter().flatten().map(|run| self.run[run]).chain(self.at.get(&at).into_iter().flatten().copied())
    }

    /// Whether wires of two nets cross at the point.
    fn is_open_crossing(&self, at: Point) -> bool {
        matches!(self.runs.through(at), [Some(level), Some(upright)] if self.run[level] != self.run[upright])
    }
}

/// The wires to draw between two points: each result is a route that would do, and the first one that
/// [`check_edit`] accepts is the one to take. There are two if the points are not on one line, one for each
/// bend that [`route_wire`] can make.
///
/// Equal points are refused. So is a route that is already drawn, whichever bend it has, because the other
/// one would then close a loop.
pub fn wire_routes(database: &Database, view: ViewId, from: Point, to: Point) -> Result<Vec<Vec<Wire>>> {
    const WHAT: &str = "schematic::wire_routes";
    let sheet = Sheet::read(database, view, &mut Masters::default(), MAX_PINS_PER_VIEW, WHAT)?;
    let mut routes = vec![route_wire(from, to)?];
    if from.x != to.x && from.y != to.y {
        routes.push(route_wire(to, from)?);
    }
    let runs = Runs::new(sheet.wires.iter().map(|&(_, wire)| wire));
    if routes.iter().any(|route| route.iter().all(|&wire| runs.cover(wire))) {
        return Err(Refusal::invalid(WHAT, format!("{} and {} already have wires between them", place(from), place(to))));
    }
    Ok(routes)
}

/// The places on newly drawn wires that need a dot to be read as they connect, and have none. The view
/// holds the wires already. Each place is a node, so a dot there changes no net.
pub fn missing_dots(database: &Database, view: ViewId, drawn: &[Wire]) -> Result<Vec<Point>> {
    let sheet = Sheet::read(database, view, &mut Masters::default(), MAX_PINS_PER_VIEW, "schematic::missing_dots")?;
    let wires: Vec<Wire> = sheet.wires.iter().map(|&(_, wire)| wire).collect();
    let dots: BTreeSet<Point> = sheet.dots.iter().map(|&(_, at)| at).collect();
    let points: Vec<Point> = sheet.pins.iter().map(|pin| pin.at).chain(dots.iter().copied()).collect();
    let mut missing = junctions(&wires, &points)?;
    missing.retain(|&at| !dots.contains(&at) && drawn.iter().any(|&wire| is_on(wire, at)));
    Ok(missing)
}

/// Whether a label is needed at a point to put what is there on the net with this name. It is not if that
/// is one net and has such a label already.
pub fn needs_label(database: &Database, view: ViewId, at: Point, name: &str) -> Result<bool> {
    let drawing = Drawing::read(database, view, "schematic::needs_label")?;
    let classes = Classes::new(&drawing);
    // A label that does nothing has a class too, but is in no net.
    let is_named = |class: usize| {
        let shapes = drawing.nets.nets.get(class).map(|net| net.shapes.as_slice()).unwrap_or_default();
        shapes.iter().any(|&id| drawing.sheet.label(id).is_some_and(|label| label.name == name))
    };
    let on_something = classes.runs.through(at).iter().any(Option::is_some) || drawing.sheet.pins.iter().any(|pin| pin.at == at);
    Ok(!on_something || classes.is_open_crossing(at) || !classes.at(at).any(is_named))
}

/// What an edit took the effect from, among the dots and labels that are still there.
pub fn loosened(before: &Database, after: &Database, view: ViewId) -> Result<Loosened> {
    const WHAT: &str = "schematic::loosened";
    let (old, new) = (Drawing::read(before, view, WHAT)?, Drawing::read(after, view, WHAT)?);
    let was_loose: BTreeSet<ShapeId> = old.nets.loose.iter().map(|loose| loose.shape).collect();
    let mut found = Loosened::default();
    for loose in &new.nets.loose {
        if was_loose.contains(&loose.shape) || !old.sheet.view.shapes.contains_key(&loose.shape) {
            continue;
        }
        let list = if new.sheet.label(loose.shape).is_some() { &mut found.labels } else { &mut found.dots };
        list.push(loose.shape);
    }
    Ok(found)
}

/// Whether an edit of one schematic view connects what it was asked to and nothing else, and leaves a view
/// that can still become a netlist.
///
/// Both versions of the view must be readable. Then these are refused, with the objects by name:
///
/// - A new wire that runs along a stored one, and a new label or dot that repeats a stored one. A wire that
///   ends where two others cross without connecting always does.
/// - A pin of the instance where two wires cross without connecting, because it would join them. Draw a dot
///   there first if that is meant.
/// - Any other connection than `asked`. A net with a new object or a pin of the instance may hold only what
///   was asked for. Every other net may only hold what was one net before.
/// - A new violation of the rules that stop a netlist: two names on one net, names that differ only in case,
///   a net named as ground, and a label or a dot that does nothing. One that was there before stays
///   allowed.
/// - A drawing that no longer has a bounding box within the coordinate range.
///
/// The names of instances and cells are not compared here. [`check_placed`](crate::check_placed) does that.
pub fn check_edit(before: &Database, after: &Database, view: ViewId, asked: Asked<'_>) -> Result<()> {
    const WHAT: &str = "schematic::check_edit";
    let (old, new) = (Drawing::read(before, view, WHAT)?, Drawing::read(after, view, WHAT)?);
    let classes = Classes::new(&old);
    let edit = Edit { old: &old, new: &new, classes: &classes };
    let refused = match edit.repeats().or_else(|| edit.joined_crossing(asked)).or_else(|| edit.unasked(asked)) {
        Some(reason) => Some(reason),
        None => edit.new_fault(&examine(before, &old.sheet, &old.nets, &old.masters)?, &examine(after, &new.sheet, &new.nets, &new.masters)?),
    };
    let refused = refused.or_else(|| {
        let overflows = |database: &Database| matches!(database.bounding_box(view), Err(Refusal::Overflow { .. }));
        (overflows(after) && !overflows(before)).then(|| "the drawing would reach outside the coordinate range".to_owned())
    });
    refused.map_or(Ok(()), |reason| Err(Refusal::invalid(WHAT, reason)))
}

/// What identifies an object of an ERC violation in both versions of a view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Culprit<'a> {
    /// A net by its name, where the fault is in the names. Two nets whose names differ only in case are the
    /// same fault as before, whichever of their labels the report picks.
    Name(&'a str),
    Instance(InstanceId),
    Object(Key<'a>),
}

impl<'a> Culprit<'a> {
    fn new(drawing: &'a Drawing<'_>, rule: ErcRule, object: &'a ErcObject) -> Self {
        let (key, name) = match object {
            ErcObject::Instance(id) => return Self::Instance(*id),
            ErcObject::Shape(id) => (Key::Shape(*id), drawing.sheet.label(*id).map(|label| label.name.as_str())),
            ErcObject::Port(id) => (Key::Port(*id), drawing.sheet.view.ports.get(id).map(|port| port.name.as_str())),
            ErcObject::Pin(pin) => (Key::Pin(pin.instance, &pin.pin), None),
        };
        match name {
            Some(name) if rule == ErcRule::NameCase => Self::Name(name),
            _ => Self::Object(key),
        }
    }
}

/// One edit, with a method for each thing that is refused. Each gives the reason.
struct Edit<'a> {
    old: &'a Drawing<'a>,
    new: &'a Drawing<'a>,
    classes: &'a Classes<'a>,
}

impl Edit<'_> {
    fn is_new(&self, shape: ShapeId) -> bool {
        !self.old.sheet.view.shapes.contains_key(&shape)
    }

    /// New wires, labels and dots that are drawn over others.
    fn repeats(&self) -> Option<String> {
        let sheet = &self.new.sheet;
        // The wires by line, and along each line by where they start. Of those before a wire, the one that
        // reaches furthest overlaps it if any does. A new wire is therefore found at the next wire that
        // overlaps it, or at itself.
        let mut wires: Vec<(bool, Coord, Coord, Coord, ShapeId)> = Vec::with_capacity(sheet.wires.len());
        for &(id, Wire { from, to }) in &sheet.wires {
            wires.push(if from.y == to.y {
                (true, from.y, from.x.min(to.x), from.x.max(to.x), id)
            } else {
                (false, from.x, from.y.min(to.y), from.y.max(to.y), id)
            });
        }
        wires.sort_unstable();
        let mut furthest: Option<(bool, Coord, Coord, Coord, ShapeId)> = None;
        for wire in wires {
            if let Some(other) = furthest
                && (other.0, other.1) == (wire.0, wire.1)
                && wire.2 < other.3
            {
                let (first, second) = if self.is_new(wire.4) { (wire.4, other.4) } else { (other.4, wire.4) };
                if self.is_new(first) {
                    let text = |id| self.new.describe(Key::Shape(id), self.is_new(id));
                    return Some(format!("{} would run along {}; start or end it where that one ends", text(first), text(second)));
                }
                if other.3 >= wire.3 {
                    continue;
                }
            }
            furthest = Some(wire);
        }

        let mut labels: BTreeMap<(Point, &str), ShapeId> = BTreeMap::new();
        for label in &sheet.labels {
            if let Some(&first) = labels.get(&(label.at, label.name.as_str()))
                && self.is_new(label.id)
            {
                return Some(format!("{} is already there", self.new.describe(Key::Shape(first), self.is_new(first))));
            }
            labels.entry((label.at, &label.name)).or_insert(label.id);
        }
        let mut dots: BTreeMap<Point, ShapeId> = BTreeMap::new();
        for &(id, at) in &sheet.dots {
            if let Some(&first) = dots.get(&at)
                && self.is_new(id)
            {
                return Some(format!("{} is already there", self.new.describe(Key::Shape(first), self.is_new(first))));
            }
            dots.entry(at).or_insert(id);
        }
        None
    }

    /// A pin on wires that cross without connecting. A wire that ends there always runs along one of the two,
    /// which [`repeats`](Self::repeats) refuses.
    fn joined_crossing(&self, asked: Asked<'_>) -> Option<String> {
        let Asked::Pins(instance) = asked else { return None };
        let (pin, _) = self.new.pins_of(instance).find(|&(_, at)| self.classes.is_open_crossing(at))?;
        let pin = self.new.describe(pin, false);
        Some(format!("{pin} would join two wires that cross there and are not connected; put a junction there first if they are to be one net"))
    }

    /// A net that holds more than was asked for.
    fn unasked(&self, asked: Asked<'_>) -> Option<String> {
        let classes = self.classes;
        let wanted: BTreeSet<usize> = match asked {
            Asked::Nothing => BTreeSet::new(),
            Asked::Wire { from, to } => classes.at(from).chain(classes.at(to)).collect(),
            Asked::Junction(at) => classes.at(at).collect(),
            Asked::Label { at, name } => classes.at(at).chain(classes.names.get(name).copied()).collect(),
            Asked::Pins(instance) => {
                let old = self.old.pins_of(instance).filter_map(|(key, _)| classes.of.get(&key).copied());
                self.new.pins_of(instance).flat_map(|(_, at)| classes.at(at)).chain(old).collect()
            }
        };
        let is_asked_pin = |key: &Key<'_>| matches!((asked, key), (Asked::Pins(instance), Key::Pin(of, _)) if instance == *of);
        for net in &self.new.nets.nets {
            let class_of = |key: &Key<'_>| classes.of.get(key).copied();
            // The class that the net had, if it holds nothing that was asked about.
            let own = if keys(net).any(|key| class_of(&key).is_none() || is_asked_pin(&key)) {
                None
            } else {
                keys(net).find(|key| self.has_moved(key)).or_else(|| keys(net).next()).and_then(|key| class_of(&key))
            };
            let is_foreign = |key: &Key<'_>| class_of(key).is_some_and(|class| own.map_or(!wanted.contains(&class), |own| class != own));
            if keys(net).any(|key| is_foreign(&key)) {
                return Some(self.describe_join(net, &is_foreign));
            }
        }
        None
    }

    fn has_moved(&self, key: &Key<'_>) -> bool {
        matches!(key, Key::Pin(..)) && self.old.point(*key) != self.new.point(*key)
    }

    /// Which objects of a net an edit connects to which others.
    fn describe_join(&self, net: &SchematicNet, is_foreign: &dyn Fn(&Key<'_>) -> bool) -> String {
        let is_new = |key: &Key<'_>| !self.classes.of.contains_key(key);
        let mut ours: Vec<Key<'_>> = keys(net).filter(|key| !is_foreign(key)).collect();
        if ours.iter().any(|key| is_new(key) || self.has_moved(key)) {
            ours.retain(|key| is_new(key) || self.has_moved(key));
        }
        ours.truncate(LISTED);
        // What the listed objects touch says most about where the connection is.
        let shape = |key: &Key<'_>| if let Key::Shape(id) = key { self.new.sheet.wire(*id) } else { None };
        let touches = |a: &Key<'_>, b: &Key<'_>| match (shape(a), shape(b)) {
            (Some(a), Some(b)) => is_on(a, b.from) || is_on(a, b.to) || is_on(b, a.from) || is_on(b, a.to),
            (Some(wire), None) => self.new.point(*b).is_some_and(|at| is_on(wire, at)),
            (None, Some(wire)) => self.new.point(*a).is_some_and(|at| is_on(wire, at)),
            (None, None) => self.new.point(*a).is_some_and(|at| self.new.point(*b) == Some(at)),
        };
        let (near, far): (Vec<Key<'_>>, Vec<_>) = keys(net).filter(|key| is_foreign(key)).partition(|key| ours.iter().any(|ours| touches(ours, key)));
        let foreign: Vec<Key<'_>> = near.into_iter().chain(far).collect();
        let text = |keys: &[Key<'_>]| {
            let listed: Vec<String> = keys.iter().take(LISTED).map(|key| self.new.describe(*key, is_new(key))).collect();
            let more = if keys.len() > LISTED { format!(" and {} more", keys.len() - LISTED) } else { String::new() };
            listed.join(", ") + &more
        };
        format!("{} would be connected to {}, which was not asked for", text(&ours), text(&foreign))
    }

    /// A violation that stops a netlist and is not one of those before the edit.
    fn new_fault(&self, before: &[ErcViolation], after: &[ErcViolation]) -> Option<String> {
        let stopping = |found: &&ErcViolation| found.rule.stops_netlist();
        // An object is in at most one violation of each of these rules.
        let mut known: HashMap<(ErcRule, Culprit<'_>), usize> = HashMap::new();
        for (index, found) in before.iter().enumerate().filter(|(_, found)| stopping(found)) {
            known.extend(found.objects.iter().map(|object| ((found.rule, Culprit::new(self.old, found.rule, object)), index)));
        }
        for found in after.iter().filter(stopping) {
            let mut same = found.objects.iter().map(|object| known.get(&(found.rule, Culprit::new(self.new, found.rule, object))));
            let first = same.next().flatten();
            if first.is_some() && same.all(|index| index == first) {
                continue;
            }
            let describe = |object: &ErcObject| {
                let key = match object {
                    ErcObject::Instance(id) => return format!("instance {:?}", self.new.instance_name(*id)),
                    ErcObject::Shape(id) => Key::Shape(*id),
                    ErcObject::Port(id) => Key::Port(*id),
                    ErcObject::Pin(pin) => Key::Pin(pin.instance, &pin.pin),
                };
                self.new.describe(key, !self.classes.of.contains_key(&key))
            };
            let objects: Vec<String> = found.objects.iter().take(LISTED).map(describe).collect();
            let more = if found.objects.len() > LISTED { format!(" and {} more", found.objects.len() - LISTED) } else { String::new() };
            return Some(format!("{}: {}{more}; a netlist cannot be made of that", found.message, objects.join(", ")));
        }
        None
    }
}

/// Whether every schematic that places a cell keeps exactly its connections when the symbol of the cell
/// changes from `before` to `after`.
///
/// A pin that both symbols have must stay connected to the same things. A pin that only the new one has must
/// touch nothing, and one that only the old one has must have touched nothing. A parent that cannot be read
/// is refused, because its connections are unknown. So is one that would reach outside the coordinate range.
/// Each refusal names the parent cell and an instance.
pub fn check_symbol_edit(before: &Database, after: &Database, cell: CellId) -> Result<()> {
    const WHAT: &str = "schematic::check_symbol_edit";
    for parent in before.libraries().flat_map(|library| &library.cells) {
        let Some(view) = before.find_view(*parent, ViewKind::Schematic)? else { continue };
        let mut placed = before.view(view)?.instances.values().filter(|instance| instance.master == cell);
        let Some(first) = placed.next() else { continue };
        let name = &before.cell(*parent)?.name;
        let about =
            |refusal| locate(refusal, format_args!("cell {name:?} places it as instance {:?}, and its connections must stay the same", first.name));
        let old = Drawing::read(before, view, WHAT).map_err(about)?;
        let new = Drawing::read(after, view, WHAT).map_err(about)?;
        let refused = moved_connection(&old, &new).or_else(|| {
            let overflows = |database: &Database| matches!(database.bounding_box(view), Err(Refusal::Overflow { .. }));
            (overflows(after) && !overflows(before)).then(|| "the drawing would reach outside the coordinate range".to_owned())
        });
        if let Some(reason) = refused {
            return Err(about(Refusal::invalid(WHAT, reason)));
        }
    }
    Ok(())
}

/// The first object whose connections differ between two versions of a view that have the same objects,
/// apart from pins.
fn moved_connection(old: &Drawing<'_>, new: &Drawing<'_>) -> Option<String> {
    fn net_of<'d>(drawing: &'d Drawing<'_>) -> HashMap<Key<'d>, usize> {
        drawing.nets.nets.iter().enumerate().flat_map(|(index, net)| keys(net).map(move |key| (key, index))).collect()
    }
    let (in_old, in_new) = (net_of(old), net_of(new));
    // A label or a dot is in no net while it does nothing.
    for (from, there) in [(new, &in_old), (old, &in_new)] {
        for net in &from.nets.nets {
            let mut others = keys(net).map(|key| (key, there.get(&key).copied()));
            let Some((first, target)) = others.next() else { continue };
            let is_lone_pin = net.pins.len() == 1 && net.ports.is_empty() && net.shapes.is_empty();
            // A pin that the other symbol does not have has to be alone.
            if is_lone_pin && target.is_none() {
                continue;
            }
            let changed = if target.is_none() { Some(first) } else { others.find(|&(_, other)| other != target).map(|(key, _)| key) };
            // Of two nets that differ, name a pin: that is what moved.
            if let Some(key) = changed {
                let mut pins = net.pins.iter().map(|pin| Key::Pin(pin.pin.instance, &pin.pin.pin));
                let named = pins.find(|key| old.point(*key) != new.point(*key)).unwrap_or(key);
                return Some(format!("{} would be connected differently", from.describe(named, false)));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests;
