//! A flat subcircuit with its nets numbered and its values read.

use std::collections::{BTreeMap, HashMap};

use siliconcraft_netlist::{DeviceInstance, Subcircuit, flatten, parse_spice_number};

use crate::{Check, ParameterRule, Refusal, Result, Side, Source};

/// 1 in the unit of [`Value::Number`]: 10^-18, the finest step `parse_spice_number` reads.
pub(crate) const ONE: i128 = 1_000_000_000_000_000_000;

/// Parameters of a transistor's drain and the same for its source: areas, perimeters and squares, BSIM4's
/// body resistances, contact resistances, BSIMSOI's body contacts, and the junctions of PSP.
const END_PAIRS: [(&str, &str); 10] = [
    ("ad", "as"),
    ("pd", "ps"),
    ("nrd", "nrs"),
    ("rbdb", "rbsb"),
    ("rbpd", "rbps"),
    ("rdc", "rsc"),
    ("pdbcp", "psbcp"),
    ("abdrain", "absource"),
    ("lsdrain", "lssource"),
    ("lgdrain", "lgsource"),
];
/// Parameters that tell the two ends of a device apart: initial conditions, a linear voltage
/// coefficient, and the choice of end geometry.
pub(crate) const POLAR: [&str; 9] = ["ic", "icvds", "icvgs", "icvbs", "vc1", "geo", "geomod", "rgeomod", "min"];

/// Names are compared in this form.
pub(crate) fn folded(name: &str) -> String {
    name.to_ascii_lowercase()
}

/// Whether some tools join nets of this name across a whole design. `flatten` leaves such a net without a
/// port only in the top circuit.
pub(crate) fn is_global(net: &str) -> bool {
    net == "0" || net.eq_ignore_ascii_case("gnd") || net.ends_with('!')
}

/// Flatten one side. Files that were not read could define or join anything, so they are refused.
pub(crate) fn flat(source: Source<'_>, what: &'static str, place: &str) -> Result<Subcircuit> {
    if let Some(path) = source.netlist.includes.first() {
        return Err(Refusal::unsupported(what, format!("{place}the netlist includes {path:?}, which has not been read")));
    }
    flatten(source.netlist, source.top).map_err(|refusal| match refusal {
        Refusal::Unsupported { reason, .. } => Refusal::unsupported(what, format!("{place}{reason}")),
        Refusal::Invalid { reason, .. } => Refusal::invalid(what, format!("{place}{reason}")),
        other => other,
    })
}

/// The roles of an element's terminals, in order. Only the last one of a `Q` is optional.
pub(crate) fn terminal_names(element: char) -> &'static [&'static str] {
    match element {
        'M' => &["drain", "gate", "source", "bulk"],
        'Q' => &["collector", "base", "emitter", "substrate"],
        'D' => &["anode", "cathode"],
        'R' | 'C' | 'L' => &["first", "second"],
        _ => &[],
    }
}

/// The positions of the two terminals that can change places.
pub(crate) fn ends(element: char) -> Option<[usize; 2]> {
    match element {
        'M' => Some([0, 2]),
        'R' | 'C' => Some([0, 1]),
        _ => None,
    }
}

/// The parameter that a value given by position stands for.
pub(crate) fn positional(element: char) -> Option<&'static str> {
    match element {
        'R' => Some("r"),
        'C' => Some("c"),
        'L' => Some("l"),
        'Q' | 'D' => Some("area"),
        _ => None,
    }
}

/// Netlists built in code can break the rules `parse` applies to a device.
pub(crate) fn check_device(device: &DeviceInstance, what: &'static str, place: &str) -> Result<()> {
    let DeviceInstance { name, element, terminals, value, model, parameters } = device;
    let invalid = |reason: String| Err(Refusal::invalid(what, format!("{place}{name:?} {reason}")));
    let roles = terminal_names(*element).len();
    if roles == 0 {
        return invalid(format!("has the element letter {element:?}, not M, Q, R, C, D or L"));
    }
    if terminals.len() != roles && (*element, terminals.len()) != ('Q', 3) {
        return invalid(format!("has {} terminals, which does not fit element {element}", terminals.len()));
    }
    if matches!(element, 'M' | 'Q' | 'D') && model.is_none() {
        return invalid("has no model".into());
    }
    if value.is_none() && model.is_none() && parameters.is_empty() {
        return invalid("has no value, model or parameters".into());
    }
    if value.is_some() && positional(*element).is_none() {
        return invalid(format!("is a {element} with a value that has no name"));
    }
    Ok(())
}

/// A value of a parameter.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Value {
    /// A multiple of 10^-18.
    Number(i128),
    /// A word that is not a number, or a number with two readings, in lower case.
    Text(String),
}

impl Value {
    /// Read a value, or say why it has none.
    pub(crate) fn read(text: &str) -> std::result::Result<Self, String> {
        match parse_spice_number(text) {
            Ok(decimal) => number(&decimal).map(Self::Number).ok_or_else(|| format!("{text} is beyond 1.7e20 either way")),
            Err(_) if is_word(text) => Ok(Self::Text(folded(text))),
            Err(_) => Err(format!("{text} is an expression, which needs netlist::resolve_parameters")),
        }
    }
}

/// Whether the text can only be a name or a badly formed number, and not something to evaluate.
fn is_word(text: &str) -> bool {
    let unsigned = text.strip_prefix(['+', '-']).unwrap_or(text);
    let like_a_number = unsigned.starts_with(|c: char| c.is_ascii_digit() || c == '.');
    let mut previous = None;
    !text.is_empty()
        && text.chars().all(|c| {
            let sign = matches!(c, '+' | '-') && like_a_number && matches!(previous, None | Some('e' | 'E'));
            previous = Some(c);
            sign || c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | ':' | '$' | '#' | '!')
        })
}

/// A canonical decimal as a multiple of 10^-18.
fn number(decimal: &str) -> Option<i128> {
    let (negative, digits) = decimal.strip_prefix('-').map_or((false, decimal), |digits| (true, digits));
    let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
    if fraction.len() > 18 {
        return None;
    }
    let fraction = format!("{fraction:0<18}").parse::<i128>().ok()?;
    let magnitude = whole.parse::<i128>().ok()?.checked_mul(ONE)?.checked_add(fraction)?;
    Some(if negative { -magnitude } else { magnitude })
}

/// The canonical decimal of a multiple of 10^-18, if `parse_spice_number` reads it back.
pub(crate) fn decimal(number: i128) -> Option<String> {
    let (whole, fraction) = (number.unsigned_abs() / ONE.unsigned_abs(), number.unsigned_abs() % ONE.unsigned_abs());
    let text = format!("{}{whole}.{fraction:018}", if number < 0 { "-" } else { "" });
    let text = text.trim_end_matches('0').trim_end_matches('.').to_owned();
    (parse_spice_number(&text).as_deref() == Ok(&text)).then_some(text)
}

/// The caller's parameter rules, by element and name.
pub(crate) struct Rules(BTreeMap<(char, String), Check>);

impl Rules {
    pub(crate) fn new(rules: &[ParameterRule], what: &'static str) -> Result<Self> {
        let mut checks = BTreeMap::new();
        for ParameterRule { element, parameter, check } in rules {
            let invalid = |reason: &str| Err(Refusal::invalid(what, format!("the rule for {parameter:?} of {element:?} {reason}")));
            if terminal_names(*element).is_empty() {
                return invalid("is not for an M, Q, R, C, D or L");
            }
            if matches!(check, Check::Within { ppm: 1_000_000.. }) {
                return invalid("allows 1,000,000 ppm or more, which would let zero match anything");
            }
            if *checks.entry((*element, end_parameter(*element, &folded(parameter)).0)).or_insert(*check) != *check {
                return invalid("contradicts another one");
            }
        }
        Ok(Self(checks))
    }

    fn check(&self, element: char, parameter: &str) -> Check {
        self.0.get(&(element, parameter.to_owned())).copied().unwrap_or(Check::Within { ppm: 0 })
    }

    /// The tolerance of a parameter that is compared.
    pub(crate) fn ppm(&self, element: char, parameter: &str) -> u32 {
        match self.check(element, parameter) {
            Check::Within { ppm } => ppm,
            Check::Ignored => 0,
        }
    }
}

/// The part of `value` that a tolerance allows, rounded down. No step can overflow, because `ppm` is less
/// than 1,000,000.
pub(crate) fn allowance(value: i128, ppm: u32) -> u128 {
    let (magnitude, ppm) = (value.unsigned_abs(), u128::from(ppm));
    magnitude / 1_000_000 * ppm + magnitude % 1_000_000 * ppm / 1_000_000
}

/// The name under which both ends of a transistor share a parameter, and the end it belongs to.
pub(crate) fn end_parameter(element: char, name: &str) -> (String, Option<usize>) {
    let pair = END_PAIRS.iter().find(|(drain, source)| element == 'M' && (name == *drain || name == *source));
    match pair {
        Some((drain, _)) => ((*drain).to_owned(), Some(usize::from(name != *drain))),
        None => (name.to_owned(), None),
    }
}

/// What a parameter is called at one end of a transistor.
pub(crate) fn name_at_end(name: &str, end: usize) -> &str {
    END_PAIRS.iter().find(|(drain, _)| end == 1 && name == *drain).map_or(name, |(_, source)| source)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Parameter {
    pub(crate) name: String,
    /// As the netlist spells the value.
    pub(crate) text: String,
    pub(crate) value: Value,
}

/// Everything about a device except its name and its nets. Devices written alike share one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Kind {
    pub(crate) element: char,
    pub(crate) terminals: usize,
    /// As the netlist spells it.
    pub(crate) model: Option<String>,
    /// The parameters of the whole device by name, defaults included and ignored ones left out.
    pub(crate) shared: Vec<Parameter>,
    /// The parameters of a transistor's drain and source, both under the name for the drain and sorted by it.
    pub(crate) ends: [Vec<Parameter>; 2],
    /// Whether the two ends can change places. Ignored parameters do not prevent it.
    pub(crate) turnable: bool,
}

impl Kind {
    /// Read a device that passed [`check_device`]. `bound` says that names could stand for parameters of
    /// the top circuit.
    fn read(device: &DeviceInstance, rules: &Rules, bound: bool) -> std::result::Result<Self, Refusal> {
        const WHAT: &str = crate::compare::WHAT;
        let element = device.element;
        let mut given: BTreeMap<String, &str> = BTreeMap::new();
        let by_position = device.value.iter().filter_map(|value| Some((positional(element)?.to_owned(), value.as_str())));
        let by_name = device.parameters.iter().map(|(name, value)| (folded(name), value.as_str()));
        for (name, text) in by_position.chain(by_name) {
            if given.insert(name.clone(), text).is_some() {
                return Err(Refusal::invalid(WHAT, format!("the parameter {name:?} is given twice")));
            }
        }
        given.entry("m".to_owned()).or_insert("1");
        if matches!(element, 'Q' | 'D') {
            given.entry("area".to_owned()).or_insert("1");
        }

        let polar = POLAR.iter().any(|name| given.contains_key(*name) && rules.check(element, name) != Check::Ignored);
        let turnable = ends(element).is_some() && !polar;
        let (mut shared, mut per_end) = (Vec::new(), [Vec::new(), Vec::new()]);
        for (given_name, text) in given {
            let (name, end) = end_parameter(element, &given_name);
            if rules.check(element, &name) == Check::Ignored {
                continue;
            }
            let value = Value::read(text).map_err(|reason| Refusal::unsupported(WHAT, format!("{given_name}: {reason}")))?;
            if bound && matches!(&value, Value::Text(word) if !word.starts_with(|c: char| c.is_ascii_digit() || matches!(c, '.' | '+' | '-'))) {
                let reason = format!("{given_name}: {text} may be a parameter of the top circuit, which needs netlist::resolve_parameters");
                return Err(Refusal::unsupported(WHAT, reason));
            }
            let parameter = Parameter { name, text: text.to_owned(), value };
            end.map_or(&mut shared, |end| &mut per_end[end]).push(parameter);
        }
        // `given` is in the order of the names at the source, which `rbps` and `rbsb` do not share with the drain.
        per_end.iter_mut().for_each(|end| end.sort_by(|a, b| a.name.cmp(&b.name)));
        Ok(Self { element, terminals: device.terminals.len(), model: device.model.clone(), shared, ends: per_end, turnable })
    }

    /// The end of a schematic device that corresponds to this end of a layout device.
    pub(crate) fn opposite(end: usize, turned: bool) -> usize {
        if turned { 1 - end } else { end }
    }

    pub(crate) fn same_model(&self, other: &Self) -> bool {
        self.model.as_deref().map(folded) == other.model.as_deref().map(folded)
    }
}

/// A parameter that a layout device and a schematic device do not share.
pub(crate) struct Difference<'a> {
    pub(crate) name: String,
    pub(crate) layout: Option<&'a Parameter>,
    pub(crate) schematic: Option<&'a Parameter>,
}

/// Compare every parameter of two devices, one of them turned around or not. The order of the arguments
/// matters: a tolerance is a part of the schematic value.
pub(crate) fn parameter_differences<'a>(layout: &'a Kind, schematic: &'a Kind, turned: bool, rules: &Rules) -> Vec<Difference<'a>> {
    let mut differences = Vec::new();
    let mut compare = |left: &'a [Parameter], right: &'a [Parameter], name_of: &dyn Fn(&str) -> String| {
        let names: std::collections::BTreeSet<&str> = left.iter().chain(right).map(|parameter| parameter.name.as_str()).collect();
        for name in names {
            // The lists are sorted by name.
            let find = |list: &'a [Parameter]| list.binary_search_by(|parameter| parameter.name.as_str().cmp(name)).ok().map(|place| &list[place]);
            let (a, b) = (find(left), find(right));
            let same = match (a.map(|a| &a.value), b.map(|b| &b.value)) {
                (Some(Value::Number(a)), Some(Value::Number(b))) => a.abs_diff(*b) <= allowance(*b, rules.ppm(layout.element, name)),
                (a, b) => a == b,
            };
            if !same {
                differences.push(Difference { name: name_of(name), layout: a, schematic: b });
            }
        }
    };
    compare(&layout.shared, &schematic.shared, &|name| name.to_owned());
    for end in [0, 1] {
        let other = Kind::opposite(end, turned);
        let name_of = |name: &str| {
            let (a, b) = (name_at_end(name, end), name_at_end(name, other));
            if a == b { a.to_owned() } else { format!("{a} = {b}") }
        };
        compare(&layout.ends[end], &schematic.ends[other], &name_of);
    }
    differences
}

/// What decides a [`Kind`]: element, terminal count, value, model, parameters, and whether names could be
/// parameters of the top circuit.
type Written<'a> = (char, usize, Option<&'a str>, Option<&'a str>, &'a [(String, String)], bool);

/// The kinds of device on both sides.
#[derive(Default)]
pub(crate) struct Kinds<'a> {
    pub(crate) list: Vec<Kind>,
    index: HashMap<Written<'a>, u32>,
}

impl<'a> Kinds<'a> {
    fn of(&mut self, device: &'a DeviceInstance, rules: &Rules, bound: bool) -> Result<u32> {
        let DeviceInstance { element, terminals, value, model, parameters, .. } = device;
        let written = (*element, terminals.len(), value.as_deref(), model.as_deref(), parameters.as_slice(), bound);
        if let Some(&kind) = self.index.get(&written) {
            return Ok(kind);
        }
        let kind = self.list.len() as u32;
        self.list.push(Kind::read(device, rules, bound)?);
        self.index.insert(written, kind);
        Ok(kind)
    }
}

/// A net that corresponds by name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Named {
    pub(crate) net: u32,
    pub(crate) port: bool,
}

/// One side of the comparison.
pub(crate) struct Circuit<'a> {
    pub(crate) source: &'a Subcircuit,
    /// The ports, then the other nets in order of use.
    pub(crate) nets: Vec<&'a str>,
    /// For each device, its kind and its nets. Places without a terminal are unused.
    pub(crate) devices: Vec<(u32, [u32; 4])>,
    /// The ports and global nets, by folded name.
    pub(crate) named: BTreeMap<String, Named>,
}

impl<'a> Circuit<'a> {
    /// Number a flattened circuit, in which every net has one spelling.
    pub(crate) fn new(source: &'a Subcircuit, side: Side, kinds: &mut Kinds<'a>, rules: &Rules) -> Result<Self> {
        const WHAT: &str = crate::compare::WHAT;
        let mut nets: Vec<&'a str> = Vec::new();
        let mut numbers: HashMap<&'a str, u32> = HashMap::new();
        let mut named = BTreeMap::new();
        for port in &source.ports {
            let net = nets.len() as u32;
            numbers.insert(port, net);
            nets.push(port);
            named.insert(folded(port), Named { net, port: true });
        }
        let mut devices = Vec::with_capacity(source.devices.len());
        for device in &source.devices {
            check_device(device, WHAT, &format!("{side}: "))?;
            let kind = kinds.of(device, rules, !source.parameters.is_empty()).map_err(|refusal| {
                let place = |reason: String| format!("{side}: {:?}: {reason}", device.name);
                match refusal {
                    Refusal::Unsupported { reason, .. } => Refusal::unsupported(WHAT, place(reason)),
                    Refusal::Invalid { reason, .. } => Refusal::invalid(WHAT, place(reason)),
                    other => other,
                }
            })?;
            let mut terminals = [0; 4];
            for (terminal, name) in terminals.iter_mut().zip(&device.terminals) {
                *terminal = *numbers.entry(name).or_insert_with(|| {
                    let net = nets.len() as u32;
                    nets.push(name);
                    if is_global(name) {
                        named.insert(folded(name), Named { net, port: false });
                    }
                    net
                });
            }
            devices.push((kind, terminals));
        }
        // `flatten` stops far below this. Vertices are numbered with 32 bits.
        if source.devices.len().saturating_add(nets.len()) >= u32::MAX as usize / 4 {
            return Err(Refusal::unsupported(WHAT, format!("{side}: the circuit has more than a billion devices and nets")));
        }
        Ok(Self { source, nets, devices, named })
    }

    pub(crate) fn device_name(&self, device: u32) -> &'a str {
        &self.source.devices[device as usize].name
    }

    pub(crate) fn net_name(&self, net: u32) -> &'a str {
        self.nets[net as usize]
    }
}

#[cfg(test)]
mod tests;
