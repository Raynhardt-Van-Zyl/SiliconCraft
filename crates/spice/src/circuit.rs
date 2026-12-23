//! From a netlist and its sources to a validated flat circuit and its equations.

use std::collections::{HashMap, HashSet};

use siliconcraft_netlist::{DeviceInstance, Netlist, Subcircuit, flatten};
use siliconcraft_waveform::{Quantity, Signal, Values, WaveformSet};

use crate::sparse::{Failure, Injection, Lu, Scalar, System, Term, check_sensitivity, refine, too_large};
use crate::structure::Problem;
use crate::value::{check_positive, check_range, read_number};
use crate::wide::Wide;
use crate::{LIMITS, Limits, Refusal, Result, Source, SourceKind};

const WHAT: &str = "spice::build_mna";
/// The subcircuit that the devices outside every subcircuit are flattened as. A name in a netlist
/// text cannot have a blank.
const MAIN: &str = "main circuit";

/// A flattened circuit of resistors, capacitors, inductors and independent sources, and the order of
/// the unknowns of its equations (modified nodal analysis).
///
/// The unknowns are the voltages of all nets except ground, in the order in which the flattened
/// devices and then the sources first use them, and after them the currents of the voltage sources,
/// in the order of the job, and of the inductors, in the order of the devices.
#[derive(Debug, Clone)]
pub struct Mna {
    title: String,
    /// The nets except ground, as spelled where they are first used.
    pub(crate) nets: Vec<String>,
    /// The devices, then the sources.
    pub(crate) elements: Vec<Element>,
    pub(crate) sources: Vec<Source>,
    unknowns: Vec<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct Element {
    pub name: String,
    pub kind: Kind,
    /// Plus and minus, by position in the nets. `None` is ground.
    pub terminals: [Option<u32>; 2],
    /// The unknown that is this element's current, for a voltage source or an inductor.
    pub branch: Option<u32>,
}

/// Values are in ohm, farad and henry.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Kind {
    Resistor(f64),
    Capacitor(f64),
    Inductor(f64),
    Voltage,
    Current,
}

/// What capacitors and inductors do in a set of equations.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Storage<'a, T> {
    /// Nothing changes: a capacitor is open and an inductor is a short, except the elements that are
    /// held at a voltage or a current. There is one entry for each element. Each held capacitor adds
    /// one unknown, its current, in the order of the elements.
    Still(&'a [Option<f64>]),
    /// A capacitor's current is this rate times `C v`, and an inductor's voltage is it times `L i`:
    /// `j*2*pi*f` in an AC analysis.
    Rate(T),
}

/// Why an analysis has no result.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Stop {
    /// The circuit is at fault.
    Problem(Problem),
    /// A limit is reached.
    Limit(String),
}

impl Stop {
    /// As a refusal of `what`, after the text of `place`.
    pub(crate) fn refusal(self, what: &'static str, place: &str) -> Refusal {
        match self {
            Self::Problem(problem) => Refusal::unsupported(what, format!("{place}{problem}")),
            Self::Limit(reason) => Refusal::unsupported(what, format!("{place}{reason}")),
        }
    }
}

/// Validate a netlist and its sources, and flatten them into one circuit.
///
/// `top` is the subcircuit to simulate. The devices and instances outside every subcircuit then play
/// no part, as in [`flatten`]: a testbench load among them is not simulated. With `None` it is they
/// that are simulated.
///
/// Refused, by name: semiconductor devices (DESIGN_SPEC.md §10.2 demands validated models), netlists
/// with `.include`, elements with a model or a parameter such as `m` or `tc1`, element values that cannot be
/// worked out from the parameters of the netlist or are not above 0, nets such as `gnd` that some simulators take for ground, repeated names, source
/// terminals on nets that nothing else uses, and more than 2^20 devices and sources. So are sources in the
/// netlist, which go into `sources` instead, and with `None` also its analysis cards, `.save`, `.ic`, `.nodeset`,
/// `.temp` and `.options`. With a `top` those play no part, like the main circuit that they belong to, except an
/// option that could change the values of devices. Errors in the
/// structure depend on the analysis, so each analysis reports its own.
pub fn build_mna(netlist: &Netlist, top: Option<&str>, sources: &[Source]) -> Result<Mna> {
    build_within(netlist, top, sources, &LIMITS)
}

pub(crate) fn build_within(netlist: &Netlist, top: Option<&str>, sources: &[Source], limits: &Limits) -> Result<Mna> {
    let circuit = flat_circuit(netlist, top)?;
    // Written out in full, so that a field added to the netlist breaks this line instead of being
    // ignored. Flattening leaves no instances, and it has worked out every value, so no parameters either. A
    // device that uses a model is refused, so the models change nothing.
    let Subcircuit { name: _, ports, parameters: _, local_parameters: _, models: _, devices, instances: _ } = circuit;
    if devices.is_empty() && sources.is_empty() {
        return Err(Refusal::invalid(WHAT, "the circuit has no devices and no sources"));
    }
    if devices.len().saturating_add(sources.len()) > limits.elements {
        let reason = format!("{} devices and {} sources are more than the limit of {}", devices.len(), sources.len(), limits.elements);
        return Err(Refusal::unsupported(WHAT, reason));
    }
    refuse_semiconductors(&devices)?;

    let mut nets = Nets { names: Vec::new(), positions: HashMap::new() };
    let mut elements = Vec::with_capacity(devices.len() + sources.len());
    let mut names = HashSet::with_capacity(devices.len() + sources.len());
    for device in devices {
        let (name, kind, [plus, minus]) = passive(device)?;
        names.insert(name.to_ascii_lowercase());
        elements.push(Element { name, kind, terminals: [nets.position(plus)?, nets.position(minus)?], branch: None });
    }

    let known = known_nets(&nets, &ports, sources);
    for source in sources {
        check_source(source)?;
        let Source { name, kind, plus, minus, .. } = source;
        if !names.insert(name.to_ascii_lowercase()) {
            return Err(Refusal::invalid(WHAT, format!("{name:?} names two elements")));
        }
        if let Some(net) = [plus, minus].into_iter().find(|net| known.get(&net.to_ascii_lowercase()) == Some(&false)) {
            let reason = format!("source {name:?} connects to net {net:?}, which no device, port or other source uses");
            return Err(Refusal::invalid(WHAT, reason));
        }
        let terminals = [nets.position(plus.clone())?, nets.position(minus.clone())?];
        let kind = match kind {
            SourceKind::Voltage => Kind::Voltage,
            SourceKind::Current if terminals[0] == terminals[1] => {
                return Err(Refusal::invalid(WHAT, format!("current source {name:?} has both ends on net {plus:?}")));
            }
            SourceKind::Current => Kind::Current,
        };
        elements.push(Element { name: name.clone(), kind, terminals, branch: None });
    }

    let mut unknowns: Vec<_> = nets.names.iter().map(|name| format!("v({})", name.to_ascii_lowercase())).collect();
    for has_branch in [|kind: Kind| kind == Kind::Voltage, |kind: Kind| matches!(kind, Kind::Inductor(_))] {
        for element in elements.iter_mut().filter(|element| has_branch(element.kind)) {
            element.branch = Some(index(unknowns.len())?);
            unknowns.push(format!("i({})", element.name.to_ascii_lowercase()));
        }
    }
    Ok(Mna { title: netlist.title.clone(), nets: nets.names, elements, sources: sources.to_vec(), unknowns })
}

/// The circuit below `top`, or the main circuit, without hierarchy.
fn flat_circuit(netlist: &Netlist, top: Option<&str>) -> Result<Subcircuit> {
    // Written out in full, as above.
    let Netlist { title: _, includes, parameters, globals, models, subcircuits, devices, instances, directives } = netlist;
    if !includes.is_empty() {
        let reason = format!("the netlist includes {}, and included files are not read", listed(includes));
        return Err(Refusal::unsupported(WHAT, reason));
    }
    if let Some(top) = top {
        return flatten(netlist, top);
    }
    if devices.is_empty() && instances.is_empty() {
        let names: Vec<_> = subcircuits.iter().map(|circuit| circuit.name.clone()).collect();
        let hint = if names.is_empty() { String::new() } else { format!("; name one of the subcircuits as top: {}", listed(&names)) };
        return Err(Refusal::invalid(WHAT, format!("there are no devices outside the subcircuits{hint}")));
    }
    if !directives.is_empty() {
        let reason = "the netlist has cards for analyses, saved signals, starting values or options, which are not read";
        return Err(Refusal::unsupported(WHAT, format!("{reason}; remove them and set up the job instead")));
    }
    let main = Subcircuit { name: MAIN.into(), devices: devices.clone(), instances: instances.clone(), ..Subcircuit::default() };
    let subcircuits = subcircuits.iter().cloned().chain([main]).collect();
    let (parameters, globals, models) = (parameters.clone(), globals.clone(), models.clone());
    flatten(&Netlist { parameters, globals, models, subcircuits, ..Netlist::default() }, MAIN)
}

/// At most 8 quoted names, and how many are left out.
fn listed(names: &[String]) -> String {
    let shown: Vec<_> = names.iter().take(8).map(|name| format!("{name:?}")).collect();
    let others = names.len() - shown.len();
    if others == 0 { shown.join(", ") } else { format!("{} and {others} more", shown.join(", ")) }
}

fn refuse_semiconductors(devices: &[DeviceInstance]) -> Result<()> {
    let mut found = devices.iter().filter(|device| matches!(device.element, 'M' | 'Q' | 'D'));
    let Some(first) = found.next() else { return Ok(()) };
    let model = first.model.as_ref().map_or(String::new(), |model| format!(" with model {model:?}"));
    let count = 1 + found.count();
    let others = if count == 1 { String::new() } else { format!(", the first of {count} semiconductor devices") };
    let reason = format!("{:?}{model}{others}: the solver has no validated semiconductor models (DESIGN_SPEC.md §10.2)", first.name);
    Err(Refusal::unsupported(WHAT, reason))
}

/// The name, value and nets of a resistor, capacitor or inductor.
fn passive(device: DeviceInstance) -> Result<(String, Kind, [String; 2])> {
    // Written out in full, as in `build_within`.
    // `flatten` has refused a stimulus on anything but a source.
    let DeviceInstance { name, element, terminals, value, model, parameters, stimulus: _ } = device;
    let unsupported = |reason: String| Err(Refusal::unsupported(WHAT, format!("{name:?} {reason}")));
    let kind = match element {
        'R' => Kind::Resistor,
        'C' => Kind::Capacitor,
        'L' => Kind::Inductor,
        'V' | 'I' => return unsupported("is a source in the netlist; give it with the sources of the job".into()),
        _ => return unsupported(format!("is an element of kind {element:?}")),
    };
    if !name.starts_with(|first: char| first.eq_ignore_ascii_case(&element)) {
        return Err(Refusal::invalid(WHAT, format!("{name:?} does not start with its element letter {element:?}")));
    }
    if let Some(model) = model {
        return unsupported(format!("has the model {model:?}, which could change its value"));
    }
    if let Some((parameter, _)) = parameters.first() {
        if parameter.eq_ignore_ascii_case("ic") {
            return unsupported("has an initial condition; give it in TransientSetup::initial".into());
        }
        return unsupported(format!("has the parameter {parameter:?}, which could change its value"));
    }
    let Ok(terminals) = <[String; 2]>::try_from(terminals) else {
        return Err(Refusal::invalid(WHAT, format!("{name:?} does not have two terminals")));
    };
    let Some(text) = value else {
        return Err(Refusal::invalid(WHAT, format!("{name:?} has no value")));
    };
    let value = read_number(&text).map_err(|refusal| Refusal::unsupported(WHAT, format!("{name:?} has the value {text:?}: {refusal}")))?;
    check_positive(WHAT, &format!("the value {text:?} of {name:?}"), value).map_err(|refusal| match (refusal, element) {
        (Refusal::Invalid { reason, .. }, 'R') if value == 0.0 => Refusal::invalid(WHAT, format!("{reason}; use a voltage source of 0 V for a wire")),
        (refusal, _) => refusal,
    })?;
    Ok((name, kind(value), terminals))
}

/// The nets a source names, and whether something else uses them too: a device, a port of the
/// circuit or another source.
fn known_nets(nets: &Nets, ports: &[String], sources: &[Source]) -> HashMap<String, bool> {
    let ports: HashSet<_> = ports.iter().map(|port| port.to_ascii_lowercase()).collect();
    let mut users = HashMap::<String, (usize, bool)>::new();
    for (index, source) in sources.iter().enumerate() {
        for net in [&source.plus, &source.minus] {
            let net = net.to_ascii_lowercase();
            let known = net == "0" || nets.positions.contains_key(&net) || ports.contains(&net);
            let user = users.entry(net).or_insert((index, known));
            user.1 |= user.0 != index;
        }
    }
    users.into_iter().map(|(net, (_, known))| (net, known)).collect()
}

fn check_source(source: &Source) -> Result<()> {
    let Source { name, kind, value, ac, .. } = source;
    let (letter, noun) = match kind {
        SourceKind::Voltage => ('V', "voltage"),
        SourceKind::Current => ('I', "current"),
    };
    if !name.starts_with(|first: char| first.eq_ignore_ascii_case(&letter)) {
        return Err(Refusal::invalid(WHAT, format!("{noun} source {name:?} must have a name that starts with {letter}")));
    }
    if name.contains(|c: char| !c.is_ascii_graphic() || "(){}=,;'\"".contains(c)) {
        return Err(Refusal::invalid(WHAT, format!("source name {name:?} is not one word of a SPICE netlist")));
    }
    value.check(WHAT, name)?;
    if let Some(ac) = ac {
        check_range(WHAT, &format!("the AC magnitude of {name:?}"), ac.magnitude)?;
        check_range(WHAT, &format!("the AC phase of {name:?}"), ac.phase_degrees)?;
        if ac.magnitude < 0.0 {
            return Err(Refusal::invalid(WHAT, format!("the AC magnitude of {name:?} is negative; use a phase of 180 degrees")));
        }
        if ac.phase_degrees.abs() > 360.0 {
            return Err(Refusal::invalid(WHAT, format!("the AC phase of {name:?} is more than 360 degrees")));
        }
    }
    Ok(())
}

/// The nets in the order of their first use.
struct Nets {
    names: Vec<String>,
    /// By folded name.
    positions: HashMap<String, u32>,
}

impl Nets {
    fn position(&mut self, name: String) -> Result<Option<u32>> {
        if name == "0" {
            return Ok(None);
        }
        let folded = name.to_ascii_lowercase();
        if let Some(&position) = self.positions.get(&folded) {
            return Ok(Some(position));
        }
        let part = folded.rsplit('.').next().unwrap_or_default();
        if matches!(part, "gnd" | "gnd!" | "!gnd" | "ground") || (!part.is_empty() && part.bytes().all(|byte| byte == b'0')) {
            let reason = format!("net {name:?} is ground in some simulators and not in others; use 0, or connect it to 0 through an X instance");
            return Err(Refusal::unsupported(WHAT, reason));
        }
        let position = index(self.names.len())?;
        self.names.push(name);
        self.positions.insert(folded, position);
        Ok(Some(position))
    }
}

fn index(position: usize) -> Result<u32> {
    u32::try_from(position).map_err(|_| Refusal::overflow(WHAT))
}

impl Mna {
    /// The signals of a result, in the order of the unknowns: `v(out)`, then `i(v1)`, then
    /// `i(l.x1.l1)`. Names are in lower case.
    pub fn unknowns(&self) -> &[String] {
        &self.unknowns
    }

    /// The sources with their elements.
    pub(crate) fn driven(&self) -> impl Iterator<Item = (&Element, &Source)> {
        self.elements[self.elements.len() - self.sources.len()..].iter().zip(&self.sources)
    }

    /// The equations, with the terms of the storage elements last, and where those start.
    ///
    /// The equation of a net adds up the currents that leave it: that of a branch flows from plus to
    /// minus through the element. The equation of a branch is its voltage from plus to minus.
    /// `values` holds one value for each source.
    pub(crate) fn system<T: Scalar>(&self, storage: Storage<'_, T>, values: impl IntoIterator<Item = Wide<T>>) -> (System<T>, usize) {
        let mut terms = Vec::with_capacity(self.elements.len());
        let mut stored = Vec::new();
        let mut injections = Vec::new();
        let mut size = self.unknowns.len();
        let term = |coefficient, rows, columns| Term { coefficient, rows, columns, offset: Wide::ZERO };
        for (index, element) in self.elements.iter().enumerate() {
            let ends = element.terminals;
            let branch = [element.branch, None];
            match (element.kind, storage) {
                (Kind::Resistor(value), _) => terms.push(term(T::real(1.0 / value), ends, ends)),
                (Kind::Capacitor(value), Storage::Rate(rate)) => stored.push(term(rate.times(T::real(value)), ends, ends)),
                (Kind::Capacitor(_), Storage::Still(held)) => {
                    if let Some(voltage) = held[index] {
                        // The circuit has at most 2^20 elements, so the position fits.
                        let branch = [Some(size as u32), None];
                        size += 1;
                        terms.extend([term(T::ONE, ends, branch), term(T::ONE, branch, ends)]);
                        injections.push(Injection { rows: branch, value: Wide::new(T::real(voltage)) });
                    }
                }
                (Kind::Inductor(value), Storage::Rate(rate)) => {
                    terms.extend([term(T::ONE, ends, branch), term(T::ONE, branch, ends)]);
                    stored.push(term(T::ZERO.minus(rate.times(T::real(value))), branch, branch));
                }
                (Kind::Inductor(_), Storage::Still(held)) => {
                    terms.push(term(T::ONE, ends, branch));
                    if let Some(current) = held[index] {
                        terms.push(term(T::ONE, branch, branch));
                        injections.push(Injection { rows: branch, value: Wide::new(T::real(current)) });
                    } else {
                        terms.push(term(T::ONE, branch, ends));
                    }
                }
                (Kind::Voltage, _) => terms.extend([term(T::ONE, ends, branch), term(T::ONE, branch, ends)]),
                (Kind::Current, _) => {}
            }
        }
        injections.extend(self.injections(values));
        // Both ends on one net: the current returns to the net it leaves, and the voltage is 0.
        let matters = |term: &Term<T>| term.rows[0] != term.rows[1] && term.columns[0] != term.columns[1];
        terms.retain(matters);
        stored.retain(matters);
        let still = terms.len();
        terms.append(&mut stored);
        (System { size, nets: self.nets.len(), terms, injections }, still)
    }

    /// The right side for one value of each source.
    pub(crate) fn injections<T: Scalar>(&self, values: impl IntoIterator<Item = Wide<T>>) -> impl Iterator<Item = Injection<T>> {
        self.driven().zip(values).map(|((element, _), value)| {
            let [plus, minus] = element.terminals;
            let rows = if element.branch.is_some() { [element.branch, None] } else { [minus, plus] };
            Injection { rows, value }
        })
    }

    /// Solve a system of this circuit and refuse an answer that rounding decides. `held` is what the
    /// system was made with, and empty without [`Storage::Still`].
    pub(crate) fn solve<T: Scalar>(
        &self,
        system: &System<T>,
        held: &[Option<f64>],
        frequency_hz: Option<f64>,
        limits: &Limits,
    ) -> std::result::Result<Vec<Wide<T>>, Stop> {
        let solve = || {
            let factors = Lu::new(system.size, &system.terms, limits.factor_entries)?;
            let x = refine(system, &factors, vec![Wide::ZERO; system.size])?;
            check_sensitivity(system, &factors, &x)?;
            Ok(x)
        };
        solve().map_err(|failure| self.explain(failure, held, frequency_hz))
    }

    pub(crate) fn explain(&self, failure: Failure, held: &[Option<f64>], frequency_hz: Option<f64>) -> Stop {
        match failure {
            Failure::IllConditioned { unknown, movement } => {
                // After the unknowns come the currents of the held capacitors.
                let capacitors =
                    self.elements.iter().zip(held).filter(|(element, held)| held.is_some() && matches!(element.kind, Kind::Capacitor(_)));
                let currents = capacitors.map(|(element, _)| format!("i({})", element.name.to_ascii_lowercase()));
                let unknown = self.unknowns.iter().cloned().chain(currents).nth(unknown).unwrap_or_default();
                Stop::Problem(Problem::IllConditioned { unknown, frequency_hz, movement })
            }
            Failure::TooLarge { limit } => Stop::Limit(too_large(limit)),
        }
    }

    /// A result without its sweep: one signal for each unknown.
    pub(crate) fn waveforms(&self, analysis: &str, columns: Vec<Values>) -> WaveformSet {
        let signals = self.unknowns.iter().zip(columns).enumerate().map(|(unknown, (name, values))| {
            let quantity = if unknown < self.nets.len() { Quantity::Voltage } else { Quantity::Current };
            Signal { name: name.clone(), quantity, attributes: Vec::new(), values }
        });
        WaveformSet {
            title: self.title.clone(),
            date: String::new(),
            analysis: analysis.into(),
            commands: vec![format!("siliconcraft-spice {}, not compared with a reference simulator", env!("CARGO_PKG_VERSION"))],
            sweep: None,
            signals: signals.collect(),
        }
    }
}

#[cfg(test)]
mod tests;
