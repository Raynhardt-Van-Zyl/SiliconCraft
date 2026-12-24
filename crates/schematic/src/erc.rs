//! Electrical rules for one schematic view.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use siliconcraft_database::{CellId, Database, InstanceId, PortDirection, PortId, Revision, ShapeId, ViewId, ViewKind};
use siliconcraft_geometry::Point;
use siliconcraft_netlist::is_ground;

use crate::nets::{Source, Sources, trace};
use crate::read::{Label, Masters, Sheet};
use crate::wire::Runs;
use crate::{Device, LooseReason, MAX_CONNECTIONS, MAX_PINS_PER_VIEW, NetName, Nets, PinRef, Refusal, Result, SchematicNet, folded, locate};

/// An electrical rule.
///
/// The members of a net are its instance pins, each with the direction its symbol gives it, and its
/// ports. Its drivers are the pins that are outputs or bidirectional and the ports that are inputs,
/// bidirectional, supplies or grounds.
///
/// Unless a rule says otherwise, a violation is placed at the lowest pin of the net, or else its lowest
/// label, or else the start of its lowest wire. A net that is only a port has no place.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ErcRule {
    /// A net has one pin and no port, whatever wires or labels are on it.
    UnconnectedPin,
    /// The net of a port has no pin. Placed at the lowest label that puts the port's name on a wire. A
    /// loose label has its own violation and gives the port no place.
    UnconnectedPort,
    /// A net with two or more members has an input pin or an output port, and no driver.
    FloatingInput,
    /// A net with two or more members has a supply or ground pin, and no driver.
    UndrivenSupply,
    /// A net has an output pin and another output pin, or an input, supply or ground port.
    OutputConflict,
    /// A net has a supply pin or port and a ground pin or port.
    SupplyShort,
    /// A net has two or more names.
    NameConflict,
    /// Two nets or two instances have names that differ only in ASCII case, which SPICE reads as one
    /// name. Placed at the first object listed, or at the first instance's origin.
    NameCase,
    /// A net has a name of the ground, which [`is_ground`] tells: `0`, or `gnd` in any case. Simulators connect such nets
    /// across all cells.
    GlobalName,
    /// A label is on nothing, or on a crossing where it could name either wire.
    LooseLabel,
    /// Fewer than two wires or pins meet at a junction dot. The wires along one line count as one.
    LooseJunction,
    /// A wire ends where no pin or label is and no wire goes on. Once for each point, with all the wires
    /// that end there.
    DanglingWire,
    /// A net has no pin and no port, so a netlist leaves it out.
    EmptyNet,
    /// Wires leave a point in four directions and are connected by a wire end or a pin there, with no
    /// stored dot. It can look like a crossing that does not connect.
    JoinedCrossing,
    /// Instances with two or more pins have all their pins at the same points, as after pasting twice.
    /// Placed at the first instance's origin.
    StackedInstances,
    /// The ports of a placed cell differ between its symbol and its schematic, in name or direction.
    /// Once for each cell, placed at the first instance's origin.
    StaleSymbol,
}

impl ErcRule {
    /// Every rule, in the order reports use.
    pub const ALL: [ErcRule; 16] = [
        Self::UnconnectedPin,
        Self::UnconnectedPort,
        Self::FloatingInput,
        Self::UndrivenSupply,
        Self::OutputConflict,
        Self::SupplyShort,
        Self::NameConflict,
        Self::NameCase,
        Self::GlobalName,
        Self::LooseLabel,
        Self::LooseJunction,
        Self::DanglingWire,
        Self::EmptyNet,
        Self::JoinedCrossing,
        Self::StackedInstances,
        Self::StaleSymbol,
    ];

    /// The rule's name in reports, such as `unconnected_pin`.
    pub const fn id(self) -> &'static str {
        match self {
            Self::UnconnectedPin => "unconnected_pin",
            Self::UnconnectedPort => "unconnected_port",
            Self::FloatingInput => "floating_input",
            Self::UndrivenSupply => "undriven_supply",
            Self::OutputConflict => "output_conflict",
            Self::SupplyShort => "supply_short",
            Self::NameConflict => "name_conflict",
            Self::NameCase => "name_case",
            Self::GlobalName => "global_name",
            Self::LooseLabel => "loose_label",
            Self::LooseJunction => "loose_junction",
            Self::DanglingWire => "dangling_wire",
            Self::EmptyNet => "empty_net",
            Self::JoinedCrossing => "joined_crossing",
            Self::StackedInstances => "stacked_instances",
            Self::StaleSymbol => "stale_symbol",
        }
    }

    /// Whether [`to_netlist`](crate::to_netlist) refuses a schematic with such a violation, because a net or
    /// an instance would have no name that is certain.
    pub(crate) const fn stops_netlist(self) -> bool {
        matches!(self, Self::NameConflict | Self::NameCase | Self::GlobalName | Self::LooseLabel | Self::LooseJunction)
    }
}

/// Something a violation is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ErcObject {
    Shape(ShapeId),
    Instance(InstanceId),
    Pin(PinRef),
    Port(PortId),
}

impl ErcObject {
    fn id(&self) -> u64 {
        match self {
            Self::Shape(id) => id.0,
            Self::Instance(id) => id.0,
            Self::Pin(pin) => pin.instance.0,
            Self::Port(id) => id.0,
        }
    }
}

/// A place where a rule is broken.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ErcViolation {
    pub rule: ErcRule,
    /// What breaks the rule. Never empty.
    pub objects: Vec<ErcObject>,
    pub at: Option<Point>,
    pub message: String,
}

/// The result of checking one view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ErcReport {
    pub view: ViewId,
    pub revision: Revision,
    /// The rules that were checked, which is all of them.
    pub checked: Vec<ErcRule>,
    /// By rule, then by lowest object id, then by place.
    pub violations: Vec<ErcViolation>,
}

/// Check the electrical rules of [`ErcRule`] on one schematic view. A view that [`nets`](crate::nets())
/// refuses is refused here too, and never checked in part.
///
/// # What is not checked
///
/// - Any other view, including the schematics of the cells placed here.
/// - Whether a bidirectional pin really drives. The drain, source and bulk of a transistor usually
///   are bidirectional and count as drivers, so a gate connected only to a drain that nothing drives is
///   not reported.
/// - Voltage levels, the polarity of bulk connections, parameter values and the device table.
/// - Symbols that overlap without sharing all their pins, wires drawn over a symbol, and wires that
///   nearly meet.
///
/// There is no marker for a pin that is open on purpose, and no way to waive a violation.
pub fn erc(database: &Database, view: ViewId) -> Result<ErcReport> {
    let mut masters = Masters::default();
    let sheet = Sheet::read(database, view, &mut masters, MAX_PINS_PER_VIEW, "schematic::erc")?;
    let nets = trace(&sheet, database.revision()?);
    let violations = examine(database, &sheet, &nets, &masters)?;
    Ok(ErcReport { view, revision: nets.revision, checked: ErcRule::ALL.to_vec(), violations })
}

/// The violations of a view that has been read, in the order of [`ErcReport::violations`]. `nets` are those of
/// the sheet, and `masters` has every symbol it shows.
pub(crate) fn examine(database: &Database, sheet: &Sheet<'_>, nets: &Nets, masters: &Masters) -> Result<Vec<ErcViolation>> {
    let mut report = Report { sheet, sources: Sources::new(sheet, nets), violations: Vec::new() };
    nets.nets.iter().for_each(|net| report.net(net));
    report.names(nets);
    report.drawing(nets);
    report.stacked_instances();
    report.stale_symbols(database, masters)?;
    let mut violations = report.violations;
    violations.sort_by_key(|found| (found.rule, found.objects.iter().map(ErcObject::id).min(), found.at));
    Ok(violations)
}

/// How far the electrical rules hold in a hierarchy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErcStatus {
    /// No violation was found, but a schematic is empty or missing, so nothing is known about it.
    NotVerified,
    /// At least one view has a violation.
    Failed,
    /// Every schematic passed the rules of [`ErcRule`]. The documentation of [`erc`] lists what they leave
    /// out.
    PassedCheckedRules,
}

/// The result of checking a schematic and every schematic under it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ErcHierarchy {
    /// One report for each schematic: the top first, and the others in the order of
    /// [`Database::hierarchy`].
    pub reports: Vec<ErcReport>,
    /// The cells whose schematic places no instance, in the order of the reports.
    pub empty: Vec<CellId>,
    /// The placed cells that have no schematic and are not in the device table.
    pub undrawn: Vec<CellId>,
}

impl ErcHierarchy {
    /// The status of the hierarchy as a whole. A violation counts for more than a schematic that is missing.
    pub fn status(&self) -> ErcStatus {
        if self.reports.iter().any(|report| !report.violations.is_empty()) {
            ErcStatus::Failed
        } else if self.empty.is_empty() && self.undrawn.is_empty() {
            ErcStatus::PassedCheckedRules
        } else {
            ErcStatus::NotVerified
        }
    }
}

/// Check the electrical rules in a schematic and in every schematic under it, each view by itself as
/// [`erc`] does. `devices` names the cells that need no schematic.
///
/// A view that cannot be read is refused with the name of its cell, and so is a hierarchy with more than
/// [`MAX_CONNECTIONS`] instance pins. Nothing is then reported about the other views.
pub fn erc_hierarchy(database: &Database, top: ViewId, devices: &[Device]) -> Result<ErcHierarchy> {
    erc_hierarchy_within(database, top, devices, MAX_CONNECTIONS)
}

fn erc_hierarchy_within(database: &Database, top: ViewId, devices: &[Device], limit: usize) -> Result<ErcHierarchy> {
    const WHAT: &str = "schematic::erc_hierarchy";
    let top_view = database.view(top)?;
    if top_view.kind != ViewKind::Schematic {
        return Err(Refusal::invalid(WHAT, format!("{top:?} is a {:?} view, expected a schematic", top_view.kind)));
    }
    let table: HashSet<&str> = devices.iter().map(|device| device.cell.as_str()).collect();
    let mut found = ErcHierarchy { reports: Vec::new(), empty: Vec::new(), undrawn: Vec::new() };
    let mut masters = Masters::default();
    let mut views = Vec::new();
    let mut pins = 0_usize;
    for (id, _) in database.hierarchy(top)? {
        let name = &database.cell(id)?.name;
        let Some(view) = database.find_view(id, ViewKind::Schematic)? else {
            if !table.contains(name.as_str()) {
                found.undrawn.push(id);
            }
            continue;
        };
        let instances = database.view(view)?;
        if instances.instances.is_empty() {
            found.empty.push(id);
        }
        let count = masters.read(database, instances, WHAT).map_err(|refusal| locate(refusal, format_args!("cell {name:?}")))?;
        pins = pins.saturating_add(count);
        views.push((name, view));
    }
    if pins > limit {
        return Err(Refusal::unsupported(WHAT, format!("the hierarchy has {pins} instance pins, more than the limit of {limit}")));
    }
    for (name, view) in views {
        let report = Sheet::read(database, view, &mut masters, MAX_PINS_PER_VIEW, WHAT).and_then(|sheet| {
            let nets = trace(&sheet, database.revision()?);
            let violations = examine(database, &sheet, &nets, &masters)?;
            Ok(ErcReport { view, revision: nets.revision, checked: ErcRule::ALL.to_vec(), violations })
        });
        found.reports.push(report.map_err(|refusal| locate(refusal, format_args!("cell {name:?}")))?);
    }
    Ok(found)
}

struct Report<'a> {
    sheet: &'a Sheet<'a>,
    sources: Sources<'a>,
    violations: Vec<ErcViolation>,
}

impl Report<'_> {
    fn add(&mut self, rule: ErcRule, objects: Vec<ErcObject>, at: Option<Point>, message: String) {
        self.violations.push(ErcViolation { rule, objects, at, message });
    }

    /// The rules about what is on one net.
    fn net(&mut self, net: &SchematicNet) {
        use PortDirection::{Ground, InOut, Input, Output, Supply};

        let sheet = self.sheet;
        let labels: Vec<&Label> = net.shapes.iter().filter_map(|&id| sheet.label(id)).collect();
        let wire = || net.shapes.iter().find_map(|&id| sheet.wire(id)).map(|wire| wire.from);
        let at = net.pins.first().map(|pin| pin.at).or_else(|| labels.first().map(|label| label.at)).or_else(wire);
        let name = match &net.name {
            NetName::Named(name) | NetName::Generated(name) => format!("net {name:?}"),
            NetName::Conflict(names) => format!("the net named {names:?}"),
        };
        let ports: Vec<_> = net.ports.iter().filter_map(|id| sheet.view.ports.get(id)).collect();
        // The members with these directions, pins first.
        let members = |pin_is: &[PortDirection], port_is: &[PortDirection]| -> Vec<ErcObject> {
            let pins = net.pins.iter().filter(|pin| pin_is.contains(&pin.direction)).map(|pin| ErcObject::Pin(pin.pin.clone()));
            pins.chain(ports.iter().filter(|port| port_is.contains(&port.direction)).map(|port| ErcObject::Port(port.id))).collect()
        };

        if let ([pin], []) = (net.pins.as_slice(), net.ports.as_slice()) {
            let instance = self.instance_names(&[pin.pin.instance]).concat();
            let message = format!("pin {:?} of instance {instance:?} connects to no other pin or port", pin.pin.pin);
            self.add(ErcRule::UnconnectedPin, vec![ErcObject::Pin(pin.pin.clone())], at, message);
        }
        if net.pins.is_empty() {
            for port in &ports {
                let at = self.sources.label(&port.name).map(|label| label.at);
                self.add(ErcRule::UnconnectedPort, vec![ErcObject::Port(port.id)], at, format!("port {:?} connects to no pin", port.name));
            }
            if ports.is_empty() {
                let shapes = net.shapes.iter().map(|&id| ErcObject::Shape(id)).collect();
                self.add(ErcRule::EmptyNet, shapes, at, format!("{name} has no pin and no port"));
            }
        }
        let driven = !members(&[Output, InOut], &[Input, InOut, Supply, Ground]).is_empty();
        if !driven && net.pins.len() + ports.len() >= 2 {
            let floating = members(&[Input], &[Output]);
            if !floating.is_empty() {
                self.add(ErcRule::FloatingInput, floating, at, format!("nothing drives {name}"));
            }
            let undriven = members(&[Supply, Ground], &[]);
            if !undriven.is_empty() {
                self.add(ErcRule::UndrivenSupply, undriven, at, format!("nothing drives the supply and ground pins on {name}"));
            }
        }
        let outputs = members(&[Output], &[Input, Supply, Ground]);
        if outputs.len() >= 2 && net.pins.iter().any(|pin| pin.direction == Output) {
            self.add(ErcRule::OutputConflict, outputs, at, format!("more than one output, input port or supply drives {name}"));
        }
        if !members(&[Supply], &[Supply]).is_empty() && !members(&[Ground], &[Ground]).is_empty() {
            self.add(ErcRule::SupplyShort, members(&[Supply, Ground], &[Supply, Ground]), at, format!("{name} connects a supply to ground"));
        }

        let named = |keep: &dyn Fn(&str) -> bool| -> Vec<ErcObject> {
            let labels = labels.iter().filter(|label| keep(&label.name)).map(|label| ErcObject::Shape(label.id));
            labels.chain(ports.iter().filter(|port| keep(&port.name)).map(|port| ErcObject::Port(port.id))).collect()
        };
        if let NetName::Conflict(names) = &net.name {
            self.add(ErcRule::NameConflict, named(&|_| true), at, format!("one net has the names {names:?}"));
        }
        let grounds = named(&is_ground);
        if !grounds.is_empty() {
            let message = format!("simulators read {name} as the ground of every cell; use a port with another name, such as VSS");
            self.add(ErcRule::GlobalName, grounds, at, message);
        }
    }

    /// Names that SPICE cannot tell apart.
    fn names(&mut self, nets: &Nets) {
        let mut spellings: BTreeMap<String, Vec<(usize, Source<'_>)>> = BTreeMap::new();
        for (index, net) in nets.nets.iter().enumerate() {
            for source in self.sources.names(net) {
                spellings.entry(folded(source.name)).or_default().push((index, source));
            }
        }
        for same in spellings.into_values() {
            // Two spellings on one net are a conflict there and nothing more.
            if same.iter().any(|&(net, _)| net != same[0].0) {
                let names: Vec<&str> = same.iter().map(|(_, source)| source.name).collect();
                let message = format!("the nets {names:?} differ only in case, and SPICE reads them as one");
                let at = same[0].1.at;
                self.add(ErcRule::NameCase, same.into_iter().filter_map(|(_, source)| source.object).collect(), at, message);
            }
        }
        let mut spellings: BTreeMap<String, Vec<InstanceId>> = BTreeMap::new();
        for instance in self.sheet.view.instances.values() {
            spellings.entry(folded(&instance.name)).or_default().push(instance.id);
        }
        for same in spellings.into_values().filter(|same| same.len() >= 2) {
            let names = self.instance_names(&same);
            let message = format!("the instances {names:?} differ only in case, and SPICE reads them as one");
            self.instances(ErcRule::NameCase, same, message);
        }
    }

    fn instance_names(&self, instances: &[InstanceId]) -> Vec<&str> {
        instances.iter().filter_map(|id| self.sheet.view.instances.get(id)).map(|instance| instance.name.as_str()).collect()
    }

    /// A violation of instances, at the origin of the first.
    fn instances(&mut self, rule: ErcRule, instances: Vec<InstanceId>, message: String) {
        let at = instances.first().and_then(|id| self.sheet.view.instances.get(id)).map(|instance| instance.transform.offset);
        self.add(rule, instances.into_iter().map(ErcObject::Instance).collect(), at, message);
    }

    /// The rules about single points.
    fn drawing(&mut self, nets: &Nets) {
        for loose in &nets.loose {
            let rule = match loose.reason {
                LooseReason::LabelOnNothing | LooseReason::LabelOnCrossing => ErcRule::LooseLabel,
                LooseReason::DotJoinsNothing => ErcRule::LooseJunction,
            };
            self.add(rule, vec![ErcObject::Shape(loose.shape)], Some(loose.at), loose.reason.to_string());
        }

        let sheet = self.sheet;
        let runs = Runs::new(sheet.wires.iter().map(|&(_, wire)| wire));
        let dots: BTreeSet<Point> = sheet.dots.iter().map(|&(_, at)| at).collect();
        let labels: BTreeSet<Point> = sheet.labels.iter().map(|label| label.at).collect();
        let mut nodes: BTreeMap<Point, (Vec<ErcObject>, bool)> = BTreeMap::new();
        for &(id, wire) in &sheet.wires {
            for end in [wire.from, wire.to] {
                nodes.entry(end).or_default().0.push(ErcObject::Shape(id));
            }
        }
        for pin in &sheet.pins {
            let (objects, has_pin) = nodes.entry(pin.at).or_default();
            objects.push(ErcObject::Pin(pin.pin.clone()));
            *has_pin = true;
        }
        for (at, (objects, has_pin)) in nodes {
            match runs.arms(at) {
                1 if !has_pin && !labels.contains(&at) => {
                    self.add(ErcRule::DanglingWire, objects, Some(at), "a wire ends at nothing".into());
                }
                4 if !dots.contains(&at) => {
                    self.add(ErcRule::JoinedCrossing, objects, Some(at), "these wires connect where they cross, with no dot to show it".into());
                }
                _ => {}
            }
        }
    }

    fn stacked_instances(&mut self) {
        let mut stacks: BTreeMap<Vec<Point>, Vec<InstanceId>> = BTreeMap::new();
        for pins in self.sheet.pins.chunk_by(|a, b| a.pin.instance == b.pin.instance).filter(|pins| pins.len() >= 2) {
            let mut places: Vec<Point> = pins.iter().map(|pin| pin.at).collect();
            places.sort_unstable();
            stacks.entry(places).or_default().push(pins[0].pin.instance);
        }
        for stack in stacks.into_values().filter(|stack| stack.len() >= 2) {
            let message = format!("the instances {:?} have all their pins at the same points", self.instance_names(&stack));
            self.instances(ErcRule::StackedInstances, stack, message);
        }
    }

    fn stale_symbols(&mut self, database: &Database, masters: &Masters) -> Result<()> {
        let mut placed: BTreeMap<_, Vec<InstanceId>> = BTreeMap::new();
        for instance in self.sheet.view.instances.values() {
            placed.entry(instance.master).or_default().push(instance.id);
        }
        for (cell, instances) in placed {
            let (Some(symbol), Some(schematic)) = (masters.symbol(cell), database.find_view(cell, ViewKind::Schematic)?) else {
                continue;
            };
            let drawn: HashSet<(&str, PortDirection)> = symbol.pins.iter().map(|pin| (pin.name.as_str(), pin.direction)).collect();
            let actual: HashSet<_> = database.view(schematic)?.ports.values().map(|port| (port.name.as_str(), port.direction)).collect();
            if drawn == actual {
                continue;
            }
            let sorted = |only: Vec<&(&str, PortDirection)>| {
                let mut only: Vec<String> = only.into_iter().map(|(name, direction)| format!("{name} ({direction:?})")).collect();
                only.sort_unstable();
                only.join(", ")
            };
            let message = format!(
                "the ports of cell {:?} differ between its symbol and its schematic; only in the symbol: [{}]; only in the schematic: [{}]",
                database.cell(cell)?.name,
                sorted(drawn.difference(&actual).collect()),
                sorted(actual.difference(&drawn).collect())
            );
            self.instances(ErcRule::StaleSymbol, instances, message);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
