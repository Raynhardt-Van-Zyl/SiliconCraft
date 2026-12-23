//! Values of an instance that simulators read in two ways.
//!
//! In `X1 a b inv wp={2*wn}` the name `wn` is that of the circuit with the instance. If `inv` has a `wn` too, ngspice 42
//! takes that one once it has a value, and when it has depends on the order of the parameters. So every name that both
//! circuits have can mean either, and a value is certain only if it is the same whichever of them each name means.

use std::collections::{HashMap, HashSet};

use crate::rational::Rational;
use crate::scope::{Circuit, Found, Meaning, Symbol, Value};
use crate::{Refusal, Result, Subcircuit, SubcircuitInstance, brief, folded};

const WHAT: &str = "netlist::resolve_parameters";

/// The most names of one value that can mean two different things. Each of them doubles the readings.
const MAX_NAMES: usize = 8;

/// Whether a subcircuit has an `m` in ngspice 42 that is only the multiplier of its instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Multiplied {
    /// It has none, or a parameter `m`.
    No,
    /// That depends on the order of the cards, which a [`Netlist`](crate::Netlist) does not have.
    Perhaps,
    Yes,
}

/// The subcircuits that have an `m` in ngspice 42, by their names in lower case. `used` has the instances that count,
/// besides those of the subcircuits they place. `find` looks a subcircuit up by its name in lower case.
///
/// ngspice 42 reads the instances one after the other. An `m` on one gives the subcircuit an `m`, and all devices and
/// instances in the subcircuit get that. An instance it has already read then does not pass its new `m` on: the subcircuit
/// of that one gets no `m`, and ignores the one it is given. If it has no parameters at all, ngspice 42 stops with an error.
pub(crate) fn multiplied<'n>(
    used: impl IntoIterator<Item = &'n [SubcircuitInstance]>,
    find: impl Fn(&str) -> Option<&'n Subcircuit>,
) -> HashMap<String, Multiplied> {
    let is_multiplier = |(name, _): &(String, String)| name.eq_ignore_ascii_case("m");
    let parameters = |circuit: &'n Subcircuit| circuit.parameters.iter().chain(&circuit.local_parameters);
    let mut multiplied = HashMap::new();
    let mut found = Vec::new();
    let mut seen = HashSet::new();
    let mut pending: Vec<_> = used.into_iter().collect();
    while let Some(instances) = pending.pop() {
        for instance in instances {
            let name = folded(&instance.subcircuit);
            let circuit = find(&name);
            let has_parameter = circuit.is_some_and(|circuit| parameters(circuit).any(is_multiplier));
            if instance.parameters.iter().any(is_multiplier) && !has_parameter && multiplied.insert(name.clone(), Multiplied::Yes).is_none() {
                found.extend(circuit);
            }
            if seen.insert(name) {
                pending.extend(circuit.map(|circuit| &circuit.instances[..]));
            }
        }
    }
    while let Some(circuit) = found.pop() {
        for name in circuit.instances.iter().map(|instance| folded(&instance.subcircuit)).collect::<HashSet<_>>() {
            let inner = find(&name);
            if multiplied.contains_key(&name) || inner.is_some_and(|inner| parameters(inner).any(is_multiplier)) {
                continue;
            }
            let has_parameters = inner.is_none_or(|inner| parameters(inner).next().is_some());
            multiplied.insert(name, if has_parameters { Multiplied::Perhaps } else { Multiplied::Yes });
            found.extend(inner);
        }
    }
    multiplied
}

/// What a name on an instance means in the subcircuit.
#[derive(Debug, Clone, Copy)]
enum Inner {
    /// What this value of the same instance gives it.
    Given(usize),
    /// What this parameter of the subcircuit comes to.
    Parameter(usize),
    /// One copy. It is `m`, and only other instances have it.
    OneCopy,
}

struct Name<'a> {
    name: &'a str,
    /// The parameter of the circuit with the instance, or nothing if the name is only a word there.
    outer: Option<Symbol>,
    inner: Inner,
}

/// A value of an instance with names that the subcircuit has too.
pub(crate) struct Shared<'a> {
    value: usize,
    names: Vec<Name<'a>>,
}

/// Find the values of an instance of `child` that have names in common with it. `outer` has the instance, and
/// `is_multiplied` tells whether any instance of `child` has an `m`. A `child` that is not in the netlist has the
/// parameters that the instance gives.
pub(crate) fn shared<'a>(
    values: &[Value<'a>],
    outer: &Circuit<'a>,
    main: &Circuit<'a>,
    child: Option<&Circuit<'a>>,
    is_multiplied: bool,
) -> Vec<Shared<'a>> {
    let field = |value: &Value<'_>| folded(value.place.field.unwrap_or_default());
    let mut given: Option<HashMap<String, usize>> = None;
    let mut shared = Vec::new();
    for (at, value) in values.iter().enumerate() {
        let mut seen = HashSet::new();
        let symbols = value.symbols().filter(|symbol| seen.insert(*symbol)).map(|symbol| (outer.name(symbol, main), Some(symbol)));
        let mut names = Vec::new();
        for (name, symbol) in symbols.chain(value.word().map(|word| (word, None))) {
            let key = folded(name);
            // A parameter has no value of its own yet while the instance sets it, so `wn={2*wn}` is certain.
            if key == field(value) {
                continue;
            }
            let given = given.get_or_insert_with(|| values.iter().enumerate().map(|(at, value)| (field(value), at)).collect());
            let inner = match (given.get(&key), child.and_then(|child| child.position(&key))) {
                (Some(&at), _) => Inner::Given(at),
                (None, Some(at)) => Inner::Parameter(at),
                (None, None) if is_multiplied && key == "m" => Inner::OneCopy,
                (None, None) => continue,
            };
            names.push(Name { name, outer: symbol, inner });
        }
        if !names.is_empty() {
            shared.push(Shared { value: at, names });
        }
    }
    shared
}

/// An instance whose values have been worked out, in the circuit that has it.
pub(crate) struct Given<'n, 'a, F> {
    pub(crate) values: &'n [Value<'a>],
    pub(crate) meanings: &'n [Meaning<'a>],
    /// The name of the subcircuit, and what is known of it if it is in the netlist.
    pub(crate) name: &'n str,
    pub(crate) child: Option<&'n Circuit<'a>>,
    /// What the names in the values mean.
    pub(crate) find: F,
    pub(crate) globals: &'n [Found<'a>],
}

impl<'a, F: Fn(Symbol) -> Found<'a>> Given<'_, 'a, F> {
    /// Refuse each value that is not the same whichever circuit its shared names are from. Returns the positions of
    /// those that cannot be told, because something in them differs between instances. `spend` gets the work of each
    /// calculation before it is done.
    pub(crate) fn refuse_ambiguous(&self, shared: &[Shared<'a>], mut spend: impl FnMut(usize) -> Result<()>) -> Result<Vec<usize>> {
        let mut inner = Vec::new();
        let uses_parameter = |shared: &Shared<'_>| shared.names.iter().any(|name| matches!(name.inner, Inner::Parameter(_)));
        if let Some(child) = self.child.filter(|_| shared.iter().any(uses_parameter)) {
            spend(child.parameter_work())?;
            let given = self.values.iter().zip(self.meanings);
            let given: HashMap<_, _> = given.filter_map(|(value, meaning)| Some((child.position(&folded(value.place.field?))?, *meaning))).collect();
            inner = child.evaluate(self.globals, |parameter, defined| given.get(&parameter).copied().map_or(defined, Ok));
        }

        let mut undecided = Vec::new();
        for Shared { value: at, names } in shared {
            let (value, meaning) = (&self.values[*at], self.meanings[*at]);
            let mut differing = Vec::new();
            let mut varies = meaning == Meaning::Varies;
            for name in names {
                let other = match name.inner {
                    Inner::Given(at) => Ok(self.meanings[at]),
                    Inner::Parameter(at) => inner[at].clone(),
                    Inner::OneCopy => Ok(Meaning::Number(Rational::ONE)),
                };
                varies |= matches!(other, Ok(Meaning::Varies));
                if !is_same(&name.outer.map_or(Ok(meaning), &self.find), &other) {
                    differing.push((name, other));
                }
            }
            if varies {
                undecided.push(*at);
                continue;
            }
            if differing.len() > MAX_NAMES {
                let names: Vec<_> = differing.iter().map(|(name, _)| *name).collect();
                return Err(self.refusal(value, &names, format!("and more than {MAX_NAMES} such names are too many to compare")));
            }
            // First those in which one name has the other meaning, which are the easiest to follow.
            let mut choices: Vec<usize> = (1..1 << differing.len()).collect();
            choices.sort_by_key(|choice| choice.count_ones());
            for choice in choices {
                spend(value.work())?;
                let taken = || differing.iter().enumerate().filter(|(at, _)| choice >> at & 1 == 1).map(|(_, taken)| taken);
                let other = match value.word() {
                    Some(_) => taken().next().map_or(Ok(meaning), |(_, other)| other.clone()),
                    None => value.meaning(|symbol| {
                        let other = taken().find(|(name, _)| name.outer == Some(symbol));
                        other.map_or_else(|| (self.find)(symbol), |(_, other)| other.clone())
                    }),
                };
                if !is_same(&Ok(meaning), &other) {
                    let names: Vec<_> = taken().map(|(name, _)| *name).collect();
                    return Err(self.refusal(value, &names, format!("so the value is {} or {}", shown(&Ok(meaning)), shown(&other))));
                }
            }
        }
        Ok(undecided)
    }

    fn refusal(&self, value: &Value<'a>, names: &[&Name<'a>], consequence: String) -> Refusal {
        let list = names.iter().take(MAX_NAMES).map(|name| brief(name.name)).collect::<Vec<_>>().join(" and ");
        let is_multiplier = |name: &&Name<'_>| name.name.eq_ignore_ascii_case("m") && self.child.is_none_or(|child| child.position("m").is_none());
        let origin = if names.iter().any(is_multiplier) { ", as the multiplier of its instance," } else { "" };
        let advice = match names.first() {
            Some(Name { outer: None, .. }) => "rename the parameter of the subcircuit".into(),
            Some(Name { name, .. }) if name.len() <= 40 => {
                format!("use a name that the subcircuit does not have, such as {name}_outer after .param {name}_outer={{{name}}}")
            }
            _ => "use a name that the subcircuit does not have".into(),
        };
        let reason = format!("subcircuit {} has {list} too{origin} and ngspice 42 may take that, {consequence}; {advice}", brief(self.name));
        value.blame(Refusal::unsupported(WHAT, reason))
    }
}

/// Whether two meanings are the same, for certain.
fn is_same(a: &Found<'_>, b: &Found<'_>) -> bool {
    match (a, b) {
        (Ok(Meaning::Word(a)), Ok(Meaning::Word(b))) => a.eq_ignore_ascii_case(b),
        (Ok(Meaning::Varies), _) | (_, Ok(Meaning::Varies)) => false,
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

fn shown(meaning: &Found<'_>) -> String {
    match meaning {
        Ok(Meaning::Number(number)) => number.shown(),
        Ok(Meaning::OutOfRange(text) | Meaning::Word(text)) => brief(text),
        Ok(Meaning::Varies) | Err(_) => "none".into(),
    }
}
