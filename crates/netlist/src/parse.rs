//! Lines to cards, and cards to a netlist.

use std::collections::{HashMap, HashSet};

use crate::card::{Card, comment_markers};
use crate::ground::{refuse_other_ground, refuse_replaced_name, refuse_second_ground};
use crate::token::BLANKS;
use crate::{Dialect, Netlist, Refusal, Result, Subcircuit, folded, is_ground, locate};

const WHAT: &str = "netlist::parse";

/// Read a netlist. Refusals name the line, and nothing but comments and blank lines is skipped.
///
/// - The first line of a SPICE netlist is its title, whatever it says. A first line that starts
///   with `.` is refused, because reading a file without a title would lose that card.
/// - A line starting with `+` continues the card on the line above. After a comment, a blank line
///   or the title it is refused, because the card it belongs to is not certain.
/// - A comment at the end of a line that starts or ends in the middle of an expression in quotes is refused. ngspice 42 reads
///   it as a part of the card.
/// - `.end` may be missing, as it is from files made to be included. No card may follow it.
/// - `.include` files are recorded and not opened, so an instance may name a subcircuit that is not
///   in the result. An `.include` inside a subcircuit is refused.
/// - Two elements in one circuit, two subcircuits, or two parameters that one circuit defines, may
///   not share a name. Simulators differ on which of two definitions of a parameter holds.
/// - Two models in one circuit may not share a name either, and an option, the temperature, or the voltage of a
///   net in `.ic` or `.nodeset` may be set once. Of two, ngspice 42 takes the first model and the first option, but
///   the last temperature and the last voltage.
/// - In ngspice syntax `gnd` is another name of the ground `0`, so a `.ic` with both sets one net twice. In SPICE3 and CDL a
///   net `gnd` that is no port is refused, and so is a subcircuit with a port `gnd` that also reaches the net `0`. The
///   crate documentation says why, under "Ground".
/// - A `.global` or a card of [`directives`](crate::Netlist::directives) inside a subcircuit is refused.
/// - Expressions are kept as text and not checked. [`resolve_parameters`](crate::resolve_parameters)
///   and [`flatten`](crate::flatten()) read them.
///
/// The crate documentation describes names and values, and [`Dialect`] what differs between dialects.
pub fn parse(text: &str, dialect: Dialect) -> Result<Netlist> {
    let mut reader = Reader { builder: Builder::new(dialect), card: None, opened: 0 };
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    for (number, line) in (1..).zip(text.split('\n')) {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if number == 1 && dialect != Dialect::Cdl {
            reader.builder.title(line).map_err(|refusal| locate(refusal, WHAT, "line 1"))?;
            continue;
        }
        let comment = comment_markers(line).find(|&at| dialect == Dialect::Ngspice && (at == 0 || line[..at].ends_with(BLANKS)));
        let is_open_before = |at: usize| line[..at].matches('\'').count() % 2 == 1;
        if comment.is_some_and(is_open_before) && !line.trim_start_matches(BLANKS).starts_with('*') {
            let reason = "ngspice 42 does not start a comment inside quotes, also if they start or end on another line; put it on a line of its own";
            return Err(Refusal::unsupported(WHAT, format!("line {number}: {reason}")));
        }
        let line = line[..comment.unwrap_or(line.len())].trim_matches(BLANKS);
        if let Some(rest) = line.strip_prefix('+') {
            let Some(card) = &mut reader.card else {
                return Err(Refusal::invalid(WHAT, format!("line {number}: a + line must come straight after the card it continues")));
            };
            card.last = number;
            card.text.push(' ');
            card.text.push_str(rest);
            continue;
        }
        reader.flush()?;
        if dialect == Dialect::Cdl && line.strip_prefix("*.").is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_alphabetic())) {
            return Err(Refusal::unsupported(WHAT, format!("line {number}: the CDL directive {line:?}")));
        }
        if dialect != Dialect::Cdl && line.strip_prefix("*#").is_some_and(|rest| rest.contains(char::is_alphanumeric)) {
            return Err(Refusal::unsupported(WHAT, format!("line {number}: {line:?} is a simulator command, because it starts with *#")));
        }
        if !line.is_empty() && !line.starts_with('*') {
            reader.card = Some(Lines { first: number, last: number, text: line.to_owned() });
        }
    }
    reader.flush()?;
    let opened = reader.opened;
    let netlist = reader.builder.finish().map_err(|refusal| locate(refusal, WHAT, &format!("line {opened}")))?;
    refuse_second_ground(&netlist.subcircuits, dialect)?;
    Ok(netlist)
}

struct Reader {
    builder: Builder,
    /// The card being read, which the next line may continue.
    card: Option<Lines>,
    /// The line of the last `.subckt`.
    opened: usize,
}

struct Lines {
    first: usize,
    last: usize,
    text: String,
}

impl Reader {
    fn flush(&mut self) -> Result<()> {
        let Some(Lines { first, last, text }) = self.card.take() else {
            return Ok(());
        };
        let added = Card::read(&text, self.builder.dialect).and_then(|card| {
            if matches!(card, Card::Subckt(_)) {
                self.opened = first;
            }
            self.builder.add(card)
        });
        let place = if first == last { format!("line {first}") } else { format!("lines {first} to {last}") };
        added.map_err(|refusal| locate(refusal, WHAT, &place))
    }
}

/// Assembles cards into a netlist and applies the rules that span cards. `parse` and `write` share
/// it, so `write` accepts only what `parse` would.
pub(crate) struct Builder {
    dialect: Dialect,
    netlist: Netlist,
    /// The names used outside every subcircuit.
    main: Names,
    /// The subcircuit being defined.
    open: Option<(Subcircuit, Names)>,
    defined: HashSet<String>,
    subcircuits: Spellings,
    /// What the directives set that only one may set.
    settings: HashSet<String>,
    ended: bool,
}

/// The names in one circuit.
#[derive(Default)]
struct Names {
    elements: HashSet<String>,
    /// The parameters the circuit defines, on its `.subckt` card and on `.param` cards.
    parameters: HashSet<String>,
    models: HashSet<String>,
    nets: Spellings,
    /// Whether one of its ports is called `gnd`.
    has_ground_port: bool,
}

/// The first spelling of each name, kept for CDL only.
#[derive(Default)]
struct Spellings(HashMap<String, String>);

impl Spellings {
    fn check(&mut self, dialect: Dialect, name: &str) -> Result<()> {
        if dialect != Dialect::Cdl {
            return Ok(());
        }
        let first = self.0.entry(folded(name)).or_insert_with(|| name.to_owned());
        if first == name {
            return Ok(());
        }
        Err(Refusal::unsupported(WHAT, format!("{first:?} and {name:?} differ only in case, and CDL tools disagree on whether they are one name")))
    }
}

impl Builder {
    pub(crate) fn new(dialect: Dialect) -> Self {
        Self {
            dialect,
            netlist: Netlist::default(),
            main: Names::default(),
            open: None,
            defined: HashSet::new(),
            subcircuits: Spellings::default(),
            settings: HashSet::new(),
            ended: false,
        }
    }

    /// Set the title, as it stands on the first line.
    pub(crate) fn title(&mut self, title: &str) -> Result<()> {
        if title.trim_start_matches(BLANKS).starts_with('.') {
            let reason = format!("SPICE reads the first line as the title, which would lose {title:?}; put a title line before it");
            return Err(Refusal::invalid(WHAT, reason));
        }
        if title.starts_with('\u{feff}') || title.contains(|c: char| c.is_control() && c != '\t') {
            return Err(Refusal::invalid(WHAT, "the title has a control character"));
        }
        title.clone_into(&mut self.netlist.title);
        Ok(())
    }

    pub(crate) fn add(&mut self, card: Card) -> Result<()> {
        if self.ended {
            return Err(Refusal::invalid(WHAT, "a card after .end"));
        }
        if let Some((circuit, _)) = &self.open {
            let outside = match &card {
                Card::Include(_) => ".include",
                Card::Subckt(_) => ".subckt",
                Card::Global(_) => ".global",
                Card::Directive(directive) => directive.head(),
                Card::End => ".end",
                _ => "",
            };
            if !outside.is_empty() {
                return Err(Refusal::unsupported(WHAT, format!("{outside} inside subcircuit {:?}", circuit.name)));
            }
        }
        let dialect = self.dialect;
        let (parameters, models, devices, instances, names) = match &mut self.open {
            Some((Subcircuit { local_parameters, models, devices, instances, .. }, names)) => (local_parameters, models, devices, instances, names),
            None => {
                let Netlist { parameters, models, devices, instances, .. } = &mut self.netlist;
                (parameters, models, devices, instances, &mut self.main)
            }
        };
        let has_ground_port = names.has_ground_port;
        let refuse_net = |net: &String| refuse_other_ground(net, has_ground_port, dialect);
        match card {
            Card::Param(definitions) => {
                definitions.iter().try_for_each(|(name, _)| names.parameter(name, dialect))?;
                parameters.extend(definitions);
            }
            Card::Model(model) => {
                refuse_replaced_name("model", &model.name, dialect)?;
                if !names.models.insert(folded(&model.name)) {
                    return Err(Refusal::invalid(WHAT, format!("the model {:?} is defined twice in one circuit", model.name)));
                }
                models.push(model);
            }
            Card::Global(nets) => self.netlist.globals.extend(nets),
            Card::Directive(directive) => {
                directive.voltages().iter().try_for_each(|(net, _)| refuse_net(net))?;
                if let Some(setting) = directive.settings().into_iter().find(|setting| !self.settings.insert(setting.clone())) {
                    return Err(Refusal::invalid(WHAT, format!("{setting} is set twice; keep the one that should hold")));
                }
                self.netlist.directives.push(directive);
            }
            Card::Device(device) => {
                names.element(&device.name)?;
                device.terminals.iter().try_for_each(|net| names.nets.check(dialect, net).and_then(|()| refuse_net(net)))?;
                device.model.iter().try_for_each(|model| refuse_replaced_name("model", model, dialect))?;
                devices.push(device);
            }
            Card::Instance(instance) => {
                names.element(&instance.name)?;
                self.subcircuits.check(dialect, &instance.subcircuit)?;
                refuse_replaced_name("subcircuit", &instance.subcircuit, dialect)?;
                instance.connections.iter().try_for_each(|net| names.nets.check(dialect, net).and_then(|()| refuse_net(net)))?;
                instances.push(instance);
            }
            Card::Ends(name) => {
                let Some((circuit, _)) = self.open.take() else {
                    return Err(Refusal::invalid(WHAT, ".ends has no .subckt before it"));
                };
                if let Some(name) = name {
                    if !name.eq_ignore_ascii_case(&circuit.name) {
                        return Err(Refusal::invalid(WHAT, format!(".ends names {name:?} but the open subcircuit is {:?}", circuit.name)));
                    }
                    self.subcircuits.check(dialect, &name)?;
                }
                self.netlist.subcircuits.push(circuit);
            }
            Card::Include(path) => self.netlist.includes.push(path),
            Card::Subckt(circuit) => {
                if !self.defined.insert(folded(&circuit.name)) {
                    return Err(Refusal::invalid(WHAT, format!("subcircuit {:?} is defined twice", circuit.name)));
                }
                self.subcircuits.check(dialect, &circuit.name)?;
                refuse_replaced_name("subcircuit", &circuit.name, dialect)?;
                let mut names = Names { has_ground_port: circuit.ports.iter().any(|port| is_ground(port)), ..Names::default() };
                circuit.ports.iter().try_for_each(|net| names.nets.check(dialect, net))?;
                circuit.parameters.iter().try_for_each(|(name, _)| names.parameter(name, dialect))?;
                self.open = Some((circuit, names));
            }
            Card::End => self.ended = true,
        }
        Ok(())
    }

    pub(crate) fn finish(self) -> Result<Netlist> {
        match self.open {
            Some((circuit, _)) => Err(Refusal::invalid(WHAT, format!("subcircuit {:?} has no .ends", circuit.name))),
            None => Ok(self.netlist),
        }
    }
}

impl Names {
    fn element(&mut self, name: &str) -> Result<()> {
        if self.elements.insert(folded(name)) { Ok(()) } else { Err(Refusal::invalid(WHAT, format!("the element name {name:?} is used twice"))) }
    }

    fn parameter(&mut self, name: &str, dialect: Dialect) -> Result<()> {
        refuse_replaced_name("parameter", name, dialect)?;
        if self.parameters.insert(folded(name)) {
            return Ok(());
        }
        Err(Refusal::invalid(
            WHAT,
            format!("the parameter {name:?} is defined twice in one circuit, and simulators differ on which definition holds"),
        ))
    }
}

#[cfg(test)]
mod tests;
