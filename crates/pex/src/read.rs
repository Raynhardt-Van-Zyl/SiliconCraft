//! SPEF text to parasitics.

use std::collections::{HashMap, HashSet};

use crate::check::{Entry, Index};
use crate::decimal::{Decimal, unscaled};
use crate::names::{BUS_DELIMITERS, DIVIDERS, canonical, index, role_problem, split_last};
use crate::{
    Attributes, Capacitor, Connection, Coordinates, Direction, Header, Name, NetParasitics, Node, Parasitics, Port, Refusal, Resistor, Result, Scale,
    Slew, Unit, locate,
};

const WHAT: &str = "pex::read_spef";

const BLANKS: [char; 2] = [' ', '\t'];

/// The statements of the header, in their order.
const HEADER: [&str; 14] = [
    "*SPEF",
    "*DESIGN",
    "*DATE",
    "*VENDOR",
    "*PROGRAM",
    "*VERSION",
    "*DESIGN_FLOW",
    "*DIVIDER",
    "*DELIMITER",
    "*BUS_DELIMITER",
    "*T_UNIT",
    "*C_UNIT",
    "*R_UNIT",
    "*L_UNIT",
];

/// The number of header statements up to and including `*DESIGN_FLOW`.
const THROUGH_DESIGN_FLOW: usize = 7;

/// Read a SPEF file. Refusals name the line, and nothing but comments and the name map is left out.
///
/// The crate documentation lists the statements that are read, and describes names and values. All
/// header statements have to be there. Sections come at most once each, in the order of the standard,
/// and each entry is on a line of its own.
///
/// - `*C_UNIT`, `*R_UNIT` and `*T_UNIT` are applied exactly. A value that then needs more digits than a
///   canonical decimal has is refused.
/// - A `*D_NET` total that is not the sum of its capacitors is kept as it stands.
/// - A resistor has both ends on its net and a capacitor at least one. A port or pin is on the net
///   whose `*CONN` section lists it, and one that is listed twice is refused.
/// - The far end of a coupling capacitor may be on a net without a `*D_NET` section.
/// - `*PORTS` is not compared with the ports in the `*CONN` sections, and a port that is in it twice is kept twice.
/// - SPEF has no mark for the end of a file, so one that was cut off after an `*END` reads as a shorter file.
/// - `//` or `/*` inside a word is refused, because reading it as a comment could hide data. So is a carriage
///   return that is not at the end of a line.
pub fn read_spef(text: &str) -> Result<Parasitics> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut reader = Reader::new();
    let mut words = Vec::new();
    let mut comment = None;
    for (number, line) in (1..).zip(text.split('\n')) {
        let read = split_words(line.trim_end_matches('\r'), number, &mut comment, &mut words).and_then(|()| reader.line(number, &words));
        read.map_err(|refusal| locate(refusal, WHAT, &format!("line {number}")))?;
    }
    match comment {
        Some(line) => Err(Refusal::invalid(WHAT, format!("line {line}: the comment has no */"))),
        None => reader.finish(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Word<'a> {
    Plain(&'a str),
    /// Text in double quotes, without them.
    Quoted(&'a str),
}

impl<'a> Word<'a> {
    fn plain(self) -> Result<&'a str> {
        match self {
            Self::Plain(text) => Ok(text),
            Self::Quoted(text) => Err(Refusal::unsupported(WHAT, format!("the text \"{text}\" should not be in double quotes"))),
        }
    }

    fn quoted(self) -> Result<&'a str> {
        match self {
            Self::Quoted(text) => Ok(text),
            Self::Plain(text) => Err(Refusal::invalid(WHAT, format!("{text:?} should be in double quotes"))),
        }
    }

    /// The word if it is a keyword such as `*CONN`. `*12` is an index into the name map.
    fn keyword(self) -> Option<&'a str> {
        match self {
            Self::Plain(text) if text.strip_prefix('*').is_some_and(|rest| !rest.starts_with(|c: char| c.is_ascii_digit())) => Some(text),
            _ => None,
        }
    }
}

/// Split a line into words and drop comments. `comment` is the line on which an open comment started.
fn split_words<'a>(line: &'a str, number: usize, comment: &mut Option<usize>, words: &mut Vec<Word<'a>>) -> Result<()> {
    words.clear();
    if line.contains('\r') {
        return Err(Refusal::invalid(WHAT, "a carriage return in the middle of a line"));
    }
    let mut rest = line;
    loop {
        if comment.is_some() {
            let Some((_, after)) = rest.split_once("*/") else {
                return Ok(());
            };
            *comment = None;
            rest = after;
        }
        rest = rest.trim_start_matches(BLANKS);
        if rest.is_empty() || rest.starts_with("//") {
            return Ok(());
        }
        if let Some(after) = rest.strip_prefix("/*") {
            *comment = Some(number);
            rest = after;
            continue;
        }
        let (word, after) = if let Some(quoted) = rest.strip_prefix('"') {
            let (text, after) = quoted.split_once('"').ok_or_else(|| Refusal::invalid(WHAT, "a double quote is not closed"))?;
            if let Some(c) = text.chars().find(|&c| !is_quotable(c)) {
                return Err(Refusal::invalid(WHAT, format!("the control character {c:?} in quoted text")));
            }
            (Word::Quoted(text), after)
        } else {
            let (word, after) = rest.split_at(word_length(rest)?);
            (Word::Plain(word), after)
        };
        if !after.is_empty() && !after.starts_with(BLANKS) {
            return Err(Refusal::invalid(WHAT, "no blank after a closing double quote"));
        }
        words.push(word);
        rest = after;
    }
}

/// Whether text in double quotes can hold a character.
pub(crate) fn is_quotable(c: char) -> bool {
    c != '"' && (!c.is_control() || c == '\t')
}

/// The length of the word that `text` starts with.
fn word_length(text: &str) -> Result<usize> {
    let mut characters = text.char_indices();
    while let Some((at, c)) = characters.next() {
        if BLANKS.contains(&c) {
            return Ok(at);
        }
        if text[at..].starts_with("//") || text[at..].starts_with("/*") {
            return Err(Refusal::unsupported(WHAT, "// or /* inside a word; a comment needs a blank before it"));
        }
        if c == '\\' && !text[at + 1..].starts_with(BLANKS) {
            characters.next();
        }
    }
    Ok(text.len())
}

/// How far into the file the reader is. A section can only be followed by a later one, except that
/// [`Between`](Self::Between) comes back at each `*END`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Section {
    Header,
    NameMap,
    PowerNets,
    GroundNets,
    Ports,
    /// Outside a `*D_NET` section, after the first one.
    Between,
    /// In a `*D_NET` section, before its first subsection.
    Net,
    Connections,
    Capacitors,
    Resistors,
}

struct Reader {
    /// The number of header statements read.
    stated: usize,
    section: Section,
    /// The name map.
    mapped: HashMap<u64, Name>,
    /// One copy of each name.
    names: HashSet<Name>,
    /// Pins such as `x:1`, whose text could also be a node of a net `x`.
    numbered_pins: HashSet<(Name, u64)>,
    parasitics: Parasitics,
    lines: Vec<Lines>,
}

/// The line of each entry of a net.
#[derive(Default)]
struct Lines {
    net: usize,
    connections: Vec<usize>,
    capacitors: Vec<usize>,
    resistors: Vec<usize>,
}

impl Reader {
    fn new() -> Self {
        // Every field of the header is set before it is used, because `line` asks for all statements.
        let header = Header { design_flow: Vec::new(), ..Header::new("") };
        Self {
            stated: 0,
            section: Section::Header,
            mapped: HashMap::new(),
            names: HashSet::new(),
            numbered_pins: HashSet::new(),
            parasitics: Parasitics { header, power_nets: Vec::new(), ground_nets: Vec::new(), ports: Vec::new(), nets: Vec::new() },
            lines: Vec::new(),
        }
    }

    fn line(&mut self, number: usize, words: &[Word<'_>]) -> Result<()> {
        let Some((&first, rest)) = words.split_first() else {
            return Ok(());
        };
        if self.stated == THROUGH_DESIGN_FLOW && matches!(first, Word::Quoted(_)) {
            return self.design_flow(words);
        }
        if let Some(&expected) = HEADER.get(self.stated) {
            if first != Word::Plain(expected) {
                return Err(Refusal::invalid(WHAT, format!("{expected} belongs here: the header has all of {}, in this order", HEADER.join(" "))));
            }
            self.header_statement(rest)?;
            self.stated += 1;
            return Ok(());
        }
        let Some(keyword) = first.keyword() else {
            return self.entry(number, words);
        };
        match (keyword, self.section) {
            ("*NAME_MAP", _) => self.enter(Section::NameMap, rest),
            ("*POWER_NETS", _) => self.enter(Section::PowerNets, &[]).and_then(|()| self.entry(number, rest)),
            ("*GROUND_NETS", _) => self.enter(Section::GroundNets, &[]).and_then(|()| self.entry(number, rest)),
            ("*PORTS", _) => self.enter(Section::Ports, rest),
            ("*D_NET", section) if section <= Section::Between => self.net(number, rest),
            ("*CONN", section) if section >= Section::Net => self.enter(Section::Connections, rest),
            ("*CAP", section) if section >= Section::Net => self.enter(Section::Capacitors, rest),
            ("*RES", section) if section >= Section::Net => self.enter(Section::Resistors, rest),
            ("*END", section) if section >= Section::Net => {
                self.section = Section::Between;
                nothing_after(rest)
            }
            ("*P" | "*I" | "*N", Section::Connections) => self.connection(number, keyword, rest),
            ("*D_NET", _) => Err(Refusal::invalid(WHAT, "the *D_NET section before this one has no *END")),
            ("*CONN" | "*CAP" | "*RES" | "*END" | "*P" | "*I" | "*N", _) => {
                Err(Refusal::invalid(WHAT, format!("{keyword} is not in the section it belongs to")))
            }
            _ => Err(Refusal::unsupported(WHAT, format!("the statement {keyword}"))),
        }
    }

    /// Start a section that has nothing on the line after its keyword.
    fn enter(&mut self, section: Section, rest: &[Word<'_>]) -> Result<()> {
        if self.section >= section {
            let reason =
                "a section is repeated or late; the order is *NAME_MAP, *POWER_NETS, *GROUND_NETS, *PORTS, then *D_NET with *CONN, *CAP, *RES";
            return Err(Refusal::invalid(WHAT, reason));
        }
        self.section = section;
        nothing_after(rest)
    }

    /// Read the header statement that comes next.
    fn header_statement(&mut self, words: &[Word<'_>]) -> Result<()> {
        let keyword = HEADER[self.stated];
        let header = &mut self.parasitics.header;
        let text = match keyword {
            "*SPEF" => &mut header.standard,
            "*DESIGN" => &mut header.design,
            "*DATE" => &mut header.date,
            "*VENDOR" => &mut header.vendor,
            "*PROGRAM" => &mut header.program,
            "*VERSION" => &mut header.program_version,
            "*DESIGN_FLOW" => return self.design_flow(words),
            "*DIVIDER" | "*DELIMITER" => {
                let mark = match words {
                    [Word::Plain(text)] => text.parse().ok().filter(|mark| DIVIDERS.contains(mark)),
                    _ => None,
                };
                let mark = mark.ok_or_else(|| Refusal::invalid(WHAT, format!("{keyword} takes one of . / : |")))?;
                *(if keyword == "*DIVIDER" { &mut header.divider } else { &mut header.delimiter }) = mark;
                return Ok(());
            }
            "*BUS_DELIMITER" => {
                let marks = words.iter().map(|word| word.plain()).collect::<Result<String>>()?;
                if !BUS_DELIMITERS.contains(&marks.as_str()) {
                    return Err(Refusal::invalid(WHAT, format!("{keyword} takes one of {}", BUS_DELIMITERS.join(" "))));
                }
                header.bus_delimiters = marks;
                return role_problem(header).map_or(Ok(()), |problem| Err(Refusal::unsupported(WHAT, problem)));
            }
            _ => {
                let scale = match keyword {
                    "*T_UNIT" => &mut header.time,
                    "*C_UNIT" => &mut header.capacitance,
                    "*R_UNIT" => &mut header.resistance,
                    _ => &mut header.inductance,
                };
                *scale = read_scale(keyword, words)?;
                return Ok(());
            }
        };
        let [word] = words else {
            return Err(Refusal::invalid(WHAT, format!("{keyword} takes one text in double quotes")));
        };
        word.quoted()?.clone_into(text);
        Ok(())
    }

    /// Read texts of `*DESIGN_FLOW`, which can go on for several lines.
    fn design_flow(&mut self, words: &[Word<'_>]) -> Result<()> {
        if words.is_empty() {
            return Err(Refusal::invalid(WHAT, "*DESIGN_FLOW takes one or more texts in double quotes"));
        }
        for word in words {
            self.parasitics.header.design_flow.push(word.quoted()?.to_owned());
        }
        Ok(())
    }

    /// Read a line that does not start with a keyword.
    fn entry(&mut self, number: usize, words: &[Word<'_>]) -> Result<()> {
        match self.section {
            Section::NameMap => {
                let [key, name] = words else {
                    return Err(Refusal::invalid(WHAT, "an entry of the name map is an index such as *12 and a name"));
                };
                let (key, name) = (key.plain()?, name.plain()?);
                let index = map_index(key)?;
                if name.starts_with('*') {
                    return Err(Refusal::invalid(WHAT, format!("the name map gives {key} as {name:?}, which is not a name")));
                }
                let name = self.name(name)?;
                match self.mapped.insert(index, name) {
                    Some(_) => Err(Refusal::invalid(WHAT, format!("{key} is in the name map twice"))),
                    None => Ok(()),
                }
            }
            Section::PowerNets | Section::GroundNets => {
                let nets = words.iter().map(|word| self.reference(word.plain()?)).collect::<Result<Vec<_>>>()?;
                let Parasitics { power_nets, ground_nets, .. } = &mut self.parasitics;
                if self.section == Section::PowerNets { power_nets } else { ground_nets }.extend(nets);
                Ok(())
            }
            Section::Ports => {
                let (name, rest) = first_word(words)?;
                let name = self.reference(name)?;
                let (direction, attributes) = self.direction_and_attributes(rest)?;
                self.parasitics.ports.push(Port { name, direction, attributes });
                Ok(())
            }
            Section::Capacitors => self.capacitor(number, words),
            Section::Resistors => self.resistor(number, words),
            _ => Err(Refusal::invalid(WHAT, format!("a line that starts with {:?} belongs to no section here", first_word(words)?.0))),
        }
    }

    /// Read what follows `*D_NET`.
    fn net(&mut self, number: usize, words: &[Word<'_>]) -> Result<()> {
        let (net, total, confidence) = match words {
            [net, total] => (net, total, None),
            [net, total, Word::Plain("*V"), confidence] => (net, total, Some(confidence)),
            _ => return Err(Refusal::invalid(WHAT, "*D_NET takes a net, its total capacitance and optionally *V with a number")),
        };
        let routing_confidence = confidence.map(|word| whole_number(word.plain()?, "a routing confidence")).transpose()?;
        let net = self.reference(net.plain()?)?;
        let total_capacitance = number_in(&self.parasitics.header.capacitance, *total)?;
        self.section = Section::Net;
        self.lines.push(Lines { net: number, ..Lines::default() });
        self.parasitics.nets.push(NetParasitics {
            net,
            total_capacitance,
            routing_confidence,
            connections: Vec::new(),
            locations: Vec::new(),
            capacitors: Vec::new(),
            resistors: Vec::new(),
        });
        Ok(())
    }

    fn connection(&mut self, number: usize, keyword: &str, words: &[Word<'_>]) -> Result<()> {
        let (text, rest) = first_word(words)?;
        let node = self.node(text)?;
        let node = match (keyword, node) {
            ("*N", Node::Internal { net, index }) => {
                let attributes = self.attributes(rest)?;
                let (Some((parasitics, _)), Attributes { coordinates: Some(coordinates), load: None, slew: None, cell: None }) =
                    (self.open_net(), attributes)
                else {
                    return Err(Refusal::invalid(WHAT, "*N takes a node and its coordinates"));
                };
                if net != parasitics.net {
                    return Err(Refusal::invalid(WHAT, format!("{text:?} is not a node of the net {:?}", parasitics.net)));
                }
                parasitics.locations.push((index, coordinates));
                return Ok(());
            }
            ("*P", node @ Node::Port(_)) | ("*I", node @ Node::Pin { .. }) => node,
            ("*I", Node::Internal { net: instance, index }) => {
                self.numbered_pins.insert((instance.clone(), index));
                Node::Pin { instance, pin: self.intern(index.to_string()) }
            }
            _ => {
                let expected = match keyword {
                    "*P" => "a port",
                    "*I" => "an instance and its pin",
                    _ => "a net and the number of a node",
                };
                return Err(Refusal::invalid(WHAT, format!("{keyword} takes {expected}, not {text:?}")));
            }
        };
        let (direction, attributes) = self.direction_and_attributes(rest)?;
        if let Some((parasitics, lines)) = self.open_net() {
            parasitics.connections.push(Connection { node, direction, attributes });
            lines.connections.push(number);
        }
        Ok(())
    }

    fn capacitor(&mut self, number: usize, words: &[Word<'_>]) -> Result<()> {
        let (id, node, to, value) = match words {
            [id, node, value] => (id, node, None, value),
            [id, node, to, value] => (id, node, Some(to), value),
            _ => return Err(wrong_element(words, "a number, one or two nodes and a value")),
        };
        let id = whole_number(id.plain()?, "the number of a capacitor")?;
        let value = number_in(&self.parasitics.header.capacitance, *value)?;
        let node = self.node(node.plain()?)?;
        let to = to.map(|to| self.node(to.plain()?)).transpose()?;
        if let Some((parasitics, lines)) = self.open_net() {
            parasitics.capacitors.push(Capacitor { id, node, to, value });
            lines.capacitors.push(number);
        }
        Ok(())
    }

    fn resistor(&mut self, number: usize, words: &[Word<'_>]) -> Result<()> {
        let [id, a, b, value] = words else {
            return Err(wrong_element(words, "a number, two nodes and a value"));
        };
        let id = whole_number(id.plain()?, "the number of a resistor")?;
        let value = number_in(&self.parasitics.header.resistance, *value)?;
        let (a, b) = (self.node(a.plain()?)?, self.node(b.plain()?)?);
        if let Some((parasitics, lines)) = self.open_net() {
            parasitics.resistors.push(Resistor { id, a, b, value });
            lines.resistors.push(number);
        }
        Ok(())
    }

    fn open_net(&mut self) -> Option<(&mut NetParasitics, &mut Lines)> {
        self.parasitics.nets.last_mut().zip(self.lines.last_mut())
    }

    fn direction_and_attributes(&mut self, words: &[Word<'_>]) -> Result<(Direction, Attributes)> {
        let direction = match words.first() {
            Some(Word::Plain("I")) => Direction::Input,
            Some(Word::Plain("O")) => Direction::Output,
            Some(Word::Plain("B")) => Direction::Bidirectional,
            _ => return Err(Refusal::invalid(WHAT, "a port or pin has its direction after it: I, O or B")),
        };
        Ok((direction, self.attributes(&words[1..])?))
    }

    fn attributes(&mut self, mut words: &[Word<'_>]) -> Result<Attributes> {
        let mut attributes = Attributes::default();
        while let Some((keyword, rest)) = words.split_first() {
            // The values of an attribute run up to the next keyword.
            let (values, rest) = rest.split_at(rest.iter().take_while(|word| word.keyword().is_none()).count());
            let Header { time, capacitance, .. } = &self.parasitics.header;
            let repeated = match (keyword.keyword(), values) {
                (Some("*C"), &[x, y]) => attributes.coordinates.replace(Coordinates { x: number(x)?, y: number(y)? }).is_some(),
                (Some("*L"), &[load]) => attributes.load.replace(number_in(capacitance, load)?).is_some(),
                (Some("*S"), &[rise, fall]) => {
                    let slew = Slew { rise: number_in(time, rise)?, fall: number_in(time, fall)?, thresholds: None };
                    attributes.slew.replace(slew).is_some()
                }
                (Some("*S"), &[rise, fall, low, high]) => {
                    let thresholds = Some((number(low)?, number(high)?));
                    let slew = Slew { rise: number_in(time, rise)?, fall: number_in(time, fall)?, thresholds };
                    attributes.slew.replace(slew).is_some()
                }
                (Some("*D"), [cell]) => {
                    let cell = self.reference(cell.plain()?)?;
                    attributes.cell.replace(cell).is_some()
                }
                (Some(keyword @ ("*C" | "*L" | "*S" | "*D")), _) => {
                    return Err(Refusal::invalid(WHAT, format!("{keyword} has {} values, which is not the right number", values.len())));
                }
                (Some(keyword), _) => return Err(Refusal::unsupported(WHAT, format!("the attribute {keyword}"))),
                (None, _) => return Err(Refusal::invalid(WHAT, format!("{:?} has no keyword such as *C or *L before it", first_word(words)?.0))),
            };
            if repeated {
                return Err(Refusal::invalid(WHAT, "an attribute is given twice"));
            }
            words = rest;
        }
        Ok(attributes)
    }

    /// A port, a pin or an internal node. `x:1` is taken as an internal node here, and `finish` turns
    /// it into a pin if a `*CONN` section lists one.
    fn node(&mut self, text: &str) -> Result<Node> {
        let Some((owner, last)) = split_last(text, self.parasitics.header.delimiter) else {
            return self.reference(text).map(Node::Port);
        };
        let (owner, last) = (self.reference(owner)?, self.reference(last)?);
        Ok(match index(&last) {
            Some(index) => Node::Internal { net: owner, index },
            None => Node::Pin { instance: owner, pin: last },
        })
    }

    /// A name, written out or as an index into the name map.
    fn reference(&mut self, text: &str) -> Result<Name> {
        if !text.starts_with('*') {
            return self.name(text);
        }
        let name = self.mapped.get(&map_index(text)?);
        name.cloned().ok_or_else(|| Refusal::invalid(WHAT, format!("{text} is not in the name map")))
    }

    fn name(&mut self, text: &str) -> Result<Name> {
        let name = canonical(text, &self.parasitics.header)?;
        Ok(self.intern(name))
    }

    fn intern(&mut self, name: String) -> Name {
        if let Some(name) = self.names.get(name.as_str()) {
            return name.clone();
        }
        let name = Name::from(name);
        self.names.insert(name.clone());
        name
    }

    fn finish(mut self) -> Result<Parasitics> {
        if let Some(missing) = HEADER.get(self.stated) {
            return Err(Refusal::invalid(WHAT, format!("the file ends before {missing}")));
        }
        let Some(last) = self.lines.last() else {
            return Err(Refusal::invalid(WHAT, "the file has no *D_NET section"));
        };
        if self.section > Section::Between {
            return Err(Refusal::invalid(WHAT, format!("line {}: the *D_NET section has no *END", last.net)));
        }
        if !self.numbered_pins.is_empty() {
            for net in &mut self.parasitics.nets {
                let ends = net.resistors.iter_mut().flat_map(|resistor| [&mut resistor.a, &mut resistor.b]);
                let nodes = net.capacitors.iter_mut().flat_map(|capacitor| std::iter::once(&mut capacitor.node).chain(&mut capacitor.to));
                for node in ends.chain(nodes) {
                    if let Node::Internal { net: instance, index } = node
                        && self.numbered_pins.contains(&(instance.clone(), *index))
                    {
                        *node = Node::Pin { instance: instance.clone(), pin: index.to_string().into() };
                    }
                }
            }
        }
        if let Err(fault) = Index::new(&self.parasitics) {
            let lines = &self.lines[fault.net];
            let line = match fault.entry {
                Entry::Net => lines.net,
                Entry::Connection(at) => lines.connections[at],
                Entry::Capacitor(at) => lines.capacitors[at],
                Entry::Resistor(at) => lines.resistors[at],
            };
            return Err(Refusal::invalid(WHAT, format!("line {line}: {}", fault.describe(&self.parasitics))));
        }
        Ok(self.parasitics)
    }
}

fn nothing_after(words: &[Word<'_>]) -> Result<()> {
    if words.is_empty() { Ok(()) } else { Err(Refusal::unsupported(WHAT, "text after a section keyword; each entry has its own line")) }
}

fn first_word<'a, 'b>(words: &'b [Word<'a>]) -> Result<(&'a str, &'b [Word<'a>])> {
    let (first, rest) = words.split_first().ok_or_else(|| Refusal::invalid(WHAT, "the line ends too early"))?;
    Ok((first.plain()?, rest))
}

/// The refusal for a capacitor or resistor with the wrong number of words.
fn wrong_element(words: &[Word<'_>], expected: &str) -> Refusal {
    match words.iter().find_map(|word| word.keyword()) {
        Some(keyword) => Refusal::unsupported(WHAT, format!("{keyword} on a capacitor or resistor")),
        None => Refusal::invalid(WHAT, format!("expected {expected}, but the line has {} words", words.len())),
    }
}

fn whole_number(text: &str, what: &str) -> Result<u64> {
    index(text).ok_or_else(|| Refusal::invalid(WHAT, format!("{text:?} is not {what}")))
}

/// The number in `*12`.
fn map_index(text: &str) -> Result<u64> {
    let number = text.strip_prefix('*').and_then(index);
    number.ok_or_else(|| Refusal::invalid(WHAT, format!("{text:?} is not an index into the name map, such as *12")))
}

fn number_text(word: Word<'_>) -> Result<&str> {
    let text = word.plain()?;
    if text.contains(':') && text.split(':').all(|corner| Decimal::parse(corner).is_ok()) {
        return Err(Refusal::unsupported(WHAT, format!("{text:?} has a value for each corner, and choosing one is not up to the reader")));
    }
    Ok(text)
}

fn number_in(scale: &Scale, word: Word<'_>) -> Result<String> {
    scale.apply(number_text(word)?)
}

/// A number without a unit.
fn number(word: Word<'_>) -> Result<String> {
    unscaled(number_text(word)?)
}

fn read_scale(keyword: &str, words: &[Word<'_>]) -> Result<Scale> {
    let spellings = || Unit::ALL.into_iter().filter(|unit| unit.describe().0 == keyword);
    let scale = match words {
        &[multiplier, Word::Plain(spelling)] => {
            spellings().find(|unit| unit.describe().1 == spelling).map(|unit| number(multiplier).map(|multiplier| Scale { multiplier, unit }))
        }
        _ => None,
    };
    let Some(scale) = scale.transpose()? else {
        let units: Vec<_> = spellings().map(|unit| unit.describe().1).collect();
        return Err(Refusal::invalid(WHAT, format!("{keyword} takes a number and one of {}", units.join(" "))));
    };
    scale.check()?;
    Ok(scale)
}

#[cfg(test)]
pub(crate) mod tests;
