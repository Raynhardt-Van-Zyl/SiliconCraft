//! Parasitics to SPEF text.

use std::collections::HashMap;
use std::fmt::Write;

use crate::check::{Entry, Index};
use crate::decimal::Decimal;
use crate::names::{canonical, role_problem, split_last};
use crate::read::is_quotable;
use crate::{Attributes, Coordinates, Direction, Header, Name, Node, Parasitics, Refusal, Result, Scale, Slew, Unit, locate};

const WHAT: &str = "pex::write_spef";

/// The limit on the text. Pins and cells are written out at each use, so a long name that is shared in
/// memory could otherwise take any amount of text.
const MAX_BYTES: usize = 1 << 30;

/// Write a SPEF file: equal parasitics give identical text, and [`read_spef`](crate::read_spef) reads it
/// back as equal parasitics.
///
/// Anything that would not read back is refused, with its net and the entry or name at fault: a name that is not
/// in the spelling the crate documentation describes, a value that is not a canonical decimal, a resistor
/// to another net, or a value with no finite decimal in the units of the header. The text can be at most
/// 1 GiB.
///
/// The header is written as it is given, so the date is that of [`Header::date`]. Nets, ports and
/// instances go through a name map, numbered in the order of first use. Each net lists its connections,
/// then the locations of its nodes, its capacitors and its resistors, in the order given.
pub fn write_spef(parasitics: &Parasitics) -> Result<String> {
    write_within(parasitics, MAX_BYTES)
}

fn write_within(parasitics: &Parasitics, limit: usize) -> Result<String> {
    let Parasitics { header, power_nets, ground_nets, ports, nets } = parasitics;
    let mut writer = Writer { header, text: String::new(), limit, indices: HashMap::new() };
    writer.header().map_err(|refusal| locate(refusal, WHAT, "header"))?;

    let at = |net: usize, entry: Entry| move |refusal| locate(refusal, WHAT, &entry.place(net, parasitics));
    let mut names: Vec<&Name> = power_nets.iter().chain(ground_nets).chain(ports.iter().map(|port| &port.name)).collect();
    writer.map(names.drain(..)).map_err(|refusal| locate(refusal, WHAT, "header"))?;
    if nets.is_empty() {
        return Err(Refusal::invalid(WHAT, "there are no nets, and a SPEF file has at least one"));
    }
    for (net, parasitics) in nets.iter().enumerate() {
        names.push(&parasitics.net);
        names.extend(parasitics.connections.iter().map(|connection| mapped(&connection.node)));
        names.extend(parasitics.capacitors.iter().flat_map(|capacitor| std::iter::once(&capacitor.node).chain(&capacitor.to)).map(mapped));
        names.extend(parasitics.resistors.iter().flat_map(|resistor| [mapped(&resistor.a), mapped(&resistor.b)]));
        writer.map(names.drain(..)).map_err(at(net, Entry::Net))?;
    }
    Index::new(parasitics).map_err(|fault| Refusal::invalid(WHAT, fault.describe(parasitics)))?;
    writer.name_map()?;

    for (keyword, nets) in [("*POWER_NETS", power_nets), ("*GROUND_NETS", ground_nets)] {
        if !nets.is_empty() {
            let names: String = nets.iter().map(|net| format!(" {}", writer.index(net))).collect();
            writer.line(format_args!("{keyword}{names}"))?;
        }
    }
    if !ports.is_empty() {
        writer.line(format_args!("*PORTS"))?;
    }
    for port in ports {
        let attributes = writer.attributes(&port.attributes).map_err(|refusal| locate(refusal, WHAT, &format!("port {:?}", port.name)))?;
        writer.line(format_args!("{} {}{attributes}", writer.index(&port.name), letter(port.direction)))?;
    }
    for (net, parasitics) in nets.iter().enumerate() {
        let total = header.capacitance.remove(&parasitics.total_capacitance).map_err(at(net, Entry::Net))?;
        let confidence = parasitics.routing_confidence.map(|confidence| format!(" *V {confidence}")).unwrap_or_default();
        writer.line(format_args!("\n*D_NET {} {total}{confidence}", writer.index(&parasitics.net)))?;

        if !(parasitics.connections.is_empty() && parasitics.locations.is_empty()) {
            writer.line(format_args!("*CONN"))?;
        }
        for (entry, connection) in parasitics.connections.iter().enumerate() {
            let keyword = if matches!(connection.node, Node::Port(_)) { "*P" } else { "*I" };
            let node = writer.node(&connection.node).map_err(at(net, Entry::Connection(entry)))?;
            let attributes = writer.attributes(&connection.attributes).map_err(at(net, Entry::Connection(entry)))?;
            writer.line(format_args!("{keyword} {node} {}{attributes}", letter(connection.direction)))?;
        }
        for (index, coordinates) in &parasitics.locations {
            let coordinates = place(coordinates).map_err(at(net, Entry::Net))?;
            writer.line(format_args!("*N {}{}{index}{coordinates}", writer.index(&parasitics.net), header.delimiter))?;
        }

        if !parasitics.capacitors.is_empty() {
            writer.line(format_args!("*CAP"))?;
        }
        for (entry, capacitor) in parasitics.capacitors.iter().enumerate() {
            let at = || at(net, Entry::Capacitor(entry));
            let value = header.capacitance.remove(&capacitor.value).map_err(at())?;
            let node = writer.node(&capacitor.node).map_err(at())?;
            let to = capacitor.to.as_ref().map(|to| writer.node(to).map(|to| format!(" {to}"))).transpose().map_err(at())?.unwrap_or_default();
            writer.line(format_args!("{} {node}{to} {value}", capacitor.id))?;
        }

        if !parasitics.resistors.is_empty() {
            writer.line(format_args!("*RES"))?;
        }
        for (entry, resistor) in parasitics.resistors.iter().enumerate() {
            let at = || at(net, Entry::Resistor(entry));
            let value = header.resistance.remove(&resistor.value).map_err(at())?;
            let (a, b) = (writer.node(&resistor.a).map_err(at())?, writer.node(&resistor.b).map_err(at())?);
            writer.line(format_args!("{} {a} {b} {value}", resistor.id))?;
        }
        writer.line(format_args!("*END"))?;
    }
    Ok(writer.text)
}

/// The name in a node that goes through the name map.
fn mapped(node: &Node) -> &Name {
    match node {
        Node::Port(name) | Node::Pin { instance: name, .. } | Node::Internal { net: name, .. } => name,
    }
}

fn letter(direction: Direction) -> char {
    match direction {
        Direction::Input => 'I',
        Direction::Output => 'O',
        Direction::Bidirectional => 'B',
    }
}

/// A canonical decimal that goes into the file as it is.
fn number(value: &str) -> Result<&str> {
    Decimal::canonical(value).map(|_| value)
}

fn place(Coordinates { x, y }: &Coordinates) -> Result<String> {
    Ok(format!(" *C {} {}", number(x)?, number(y)?))
}

struct Writer<'a> {
    header: &'a Header,
    text: String,
    limit: usize,
    /// The number of each name in the name map.
    indices: HashMap<&'a str, usize>,
}

impl<'a> Writer<'a> {
    fn line(&mut self, line: std::fmt::Arguments<'_>) -> Result<()> {
        // Writing to a string does not fail.
        let written = writeln!(self.text, "{line}").is_ok();
        if !written || self.text.len() > self.limit {
            return Err(Refusal::unsupported(WHAT, "the text would be longer than the 1 GiB limit"));
        }
        Ok(())
    }

    fn header(&mut self) -> Result<()> {
        let header = self.header;
        if let Some(problem) = role_problem(header) {
            return Err(Refusal::invalid(WHAT, problem));
        }
        if header.design_flow.is_empty() {
            return Err(Refusal::invalid(WHAT, "the design flow has no text, and SPEF needs one, which can be empty"));
        }
        let texts = [
            ("*SPEF", &header.standard),
            ("*DESIGN", &header.design),
            ("*DATE", &header.date),
            ("*VENDOR", &header.vendor),
            ("*PROGRAM", &header.program),
            ("*VERSION", &header.program_version),
        ];
        for (keyword, text) in texts {
            self.line(format_args!("{keyword}{}", quoted(text)?))?;
        }
        let design_flow = header.design_flow.iter().map(|text| quoted(text)).collect::<Result<String>>()?;
        self.line(format_args!("*DESIGN_FLOW{design_flow}"))?;
        self.line(format_args!("*DIVIDER {}\n*DELIMITER {}", header.divider, header.delimiter))?;
        let marks: String = header.bus_delimiters.chars().map(|mark| format!(" {mark}")).collect();
        self.line(format_args!("*BUS_DELIMITER{marks}"))?;
        let scales = [("*T_UNIT", &header.time), ("*C_UNIT", &header.capacitance), ("*R_UNIT", &header.resistance), ("*L_UNIT", &header.inductance)];
        for (expected, scale @ Scale { multiplier, unit }) in scales {
            let (keyword, spelling, _) = Unit::describe(*unit);
            if keyword != expected {
                return Err(Refusal::invalid(WHAT, format!("{spelling} is not a unit for {expected}")));
            }
            scale.check()?;
            self.line(format_args!("{keyword} {multiplier} {spelling}"))?;
        }
        Ok(())
    }

    /// Number the names that have no number yet.
    fn map(&mut self, names: impl Iterator<Item = &'a Name>) -> Result<()> {
        for name in names {
            if !self.indices.contains_key(&**name) {
                self.spelled(name)?;
                self.indices.insert(name, self.indices.len() + 1);
            }
        }
        Ok(())
    }

    fn name_map(&mut self) -> Result<()> {
        let mut names: Vec<_> = self.indices.iter().map(|(&name, &index)| (index, name)).collect();
        names.sort_unstable();
        self.line(format_args!("\n*NAME_MAP"))?;
        names.into_iter().try_for_each(|(index, name)| self.line(format_args!("*{index} {name}")))
    }

    /// The name, if `read_spef` would keep it as it is.
    fn spelled<'n>(&self, name: &'n Name) -> Result<&'n str> {
        let spelling = canonical(name, self.header)?;
        if spelling == **name { Ok(name) } else { Err(Refusal::invalid(WHAT, format!("the name {name:?} would read back as {spelling:?}"))) }
    }

    /// The number of a name that has gone through [`map`](Self::map). Numbers start at 1, so the 0 for any
    /// other name does not read back as one.
    fn index(&self, name: &Name) -> String {
        format!("*{}", self.indices.get(&**name).copied().unwrap_or_default())
    }

    fn node(&self, node: &Node) -> Result<String> {
        let (owner, delimiter) = (self.index(mapped(node)), self.header.delimiter);
        Ok(match node {
            Node::Port(_) => owner,
            Node::Internal { index, .. } => format!("{owner}{delimiter}{index}"),
            Node::Pin { pin, .. } => {
                let pin = self.spelled(pin)?;
                if split_last(pin, delimiter).is_some() {
                    return Err(Refusal::invalid(WHAT, format!("the pin {pin:?} has the pin delimiter in it")));
                }
                format!("{owner}{delimiter}{pin}")
            }
        })
    }

    fn attributes(&self, attributes: &Attributes) -> Result<String> {
        let Attributes { coordinates, load, slew, cell } = attributes;
        let mut text = coordinates.as_ref().map(place).transpose()?.unwrap_or_default();
        if let Some(load) = load {
            text.extend([" *L ", &self.header.capacitance.remove(load)?]);
        }
        if let Some(Slew { rise, fall, thresholds }) = slew {
            let time = &self.header.time;
            text.extend([" *S ", &time.remove(rise)?, " ", &time.remove(fall)?]);
            if let Some((low, high)) = thresholds {
                text.extend([" ", number(low)?, " ", number(high)?]);
            }
        }
        if let Some(cell) = cell {
            text.extend([" *D ", self.spelled(cell)?]);
        }
        Ok(text)
    }
}

fn quoted(text: &str) -> Result<String> {
    if !text.chars().all(is_quotable) {
        return Err(Refusal::invalid(WHAT, format!("{text:?} has a double quote or a control character")));
    }
    Ok(format!(" \"{text}\""))
}

#[cfg(test)]
mod tests;
