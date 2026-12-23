//! What the names in values mean, and what the values of a circuit come to.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::rc::Rc;

use crate::card::is_passive;
use crate::expression::{Expression, is_identifier, is_like_an_expression, mil_is_ambiguous};
use crate::rational::Rational;
use crate::source::is_well_formed;
use crate::{DeviceInstance, Directive, Model, Refusal, Result, Stimulus, Subcircuit, SubcircuitInstance, brief, folded, locate, number};

const WHAT: &str = "netlist::resolve_parameters";

/// The work of a value, and of each step of its expression, besides one for each character of its
/// text. A step with large fractions takes far longer than copying a character does.
const STEP_WORK: usize = 8;

/// Element parameters that are always numbers, so that a word there is a parameter or a mistake.
const NUMERIC: [&str; 27] = [
    "l", "w", "m", "nf", "ad", "as", "pd", "ps", "nrd", "nrs", "sa", "sb", "sd", "area", "areab", "areac", "pj", "r", "c", "nt", "scale", "tc1",
    "tc2", "temp", "dtemp", "ac", "ic",
];

/// The names that values in one circuit can use.
#[derive(Clone, Copy)]
pub(crate) struct Names<'n> {
    own: &'n HashMap<String, usize>,
    /// The parameters outside every subcircuit, for a subcircuit.
    globals: Option<&'n HashMap<String, usize>>,
}

impl Names<'_> {
    pub(crate) fn find(self, name: &str) -> Option<Symbol> {
        let name = folded(name);
        let own = self.own.get(&name).copied().map(Symbol::Own);
        own.or_else(|| self.globals?.get(&name).copied().map(Symbol::Global))
    }
}

/// A parameter, by its position in the circuit that defines it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Symbol {
    Own(usize),
    Global(usize),
}

/// What a value comes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Meaning<'a> {
    Number(Rational),
    /// A number outside the limits of `parse_spice_number`. It can be handed on, but not calculated with.
    OutOfRange(&'a str),
    /// A word, which can only be handed on too.
    Word(&'a str),
    /// Not the same for every instance of the circuit.
    Varies,
}

/// The number to calculate with, or why there is none.
pub(crate) fn found_number(meaning: Meaning<'_>) -> Result<Rational> {
    match meaning {
        Meaning::Number(number) => Ok(number),
        // The text is not read again: it may be long, and any number of values may use it.
        Meaning::OutOfRange(text) => {
            let reason = "is out of range: a number to calculate with has at most 36 digits and 36 fractional places";
            Err(Refusal::unsupported(WHAT, format!("{} {reason}", brief(text))))
        }
        Meaning::Word(text) => Err(Refusal::invalid(WHAT, format!("a parameter in it is the word {}, not a number", brief(text)))),
        Meaning::Varies => Err(Refusal::unsupported(WHAT, "its value differs between instances")),
    }
}

/// A meaning, or the fault that leaves a parameter without one. The fault is shared, because any
/// number of parameters may depend on the one that has it.
pub(crate) type Found<'a> = std::result::Result<Meaning<'a>, Rc<Refusal>>;

/// Where a value stands. It displays as `w of "M1" in subcircuit "inv"`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Place<'a> {
    /// The device, instance, model or directive, or nothing for the definition of a parameter.
    card: Option<&'a str>,
    /// The name of the parameter, or nothing for a value given by position.
    pub(crate) field: Option<&'a str>,
    /// The subcircuit, or nothing for the main circuit.
    circuit: Option<&'a str>,
}

impl fmt::Display for Place<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (self.card, self.field) {
            (Some(card), Some(field)) => write!(f, "{} of {} in ", brief(field), brief(card))?,
            (Some(card), None) => write!(f, "{} in ", brief(card))?,
            (None, field) => write!(f, "the parameter {} in ", brief(field.unwrap_or_default()))?,
        }
        match self.circuit {
            Some(circuit) => write!(f, "subcircuit {}", brief(circuit)),
            None => f.write_str("the main circuit"),
        }
    }
}

/// A value on a card.
#[derive(Debug, Clone)]
pub(crate) struct Value<'a> {
    pub(crate) text: &'a str,
    pub(crate) place: Place<'a>,
    form: Form<'a>,
    /// Whether only a number will do.
    numeric: bool,
}

#[derive(Debug, Clone)]
enum Form<'a> {
    /// A number or a word, which stands for itself.
    Plain(Meaning<'a>),
    /// An expression, or the name of a parameter without delimiters.
    Expression(Expression),
}

impl<'a> Value<'a> {
    /// Tell numbers, expressions and words apart.
    fn read(text: &'a str, numeric: bool, names: Names<'_>, place: Place<'a>) -> Result<Self> {
        let form = if number::split(text).is_ok() {
            Form::Plain(Rational::read(text).map_or(Meaning::OutOfRange(text), Meaning::Number))
        } else if !numeric && is_version(text) {
            Form::Plain(Meaning::Word(text))
        } else if numeric || is_like_an_expression(text) || names.find(text).is_some() {
            Form::Expression(Expression::read(text, names).map_err(|refusal| blame(place, text, refusal))?)
        } else {
            Form::Plain(Meaning::Word(text))
        };
        Ok(Self { text, place, form, numeric })
    }

    /// Refuse a calculation without delimiters that starts with a number, such as `2*w`. On a model, ngspice 42 takes
    /// that number for the value and goes on, at most with a warning. On a device it stops with an error.
    fn refuse_cut_short(self) -> Result<Self> {
        let starts_with_number = self.text.trim_start_matches(['+', '-']).starts_with(|c: char| c.is_ascii_digit() || c == '.');
        if starts_with_number && matches!(self.form, Form::Expression(_)) {
            let reason = "some simulators read only the number at its start; put it in braces";
            return Err(blame(self.place, self.text, Refusal::unsupported(WHAT, reason)));
        }
        Ok(self)
    }

    /// Refuse a plain number with the scale factor `MIL`, on a parameter. ngspice 42 reads it there as it does in an
    /// expression.
    fn refuse_mil(self) -> Result<Self> {
        if !number::split(self.text).is_ok_and(|number| number.is_mil()) {
            return Ok(self);
        }
        let shown = |number: Result<Rational>| number.map_or_else(|_| "out of range".into(), Rational::shown);
        let here = Rational::read(self.text);
        let there = here.clone().and_then(|number| number.times(Rational::MILLI_IN_MIL));
        Err(blame(self.place, self.text, mil_is_ambiguous(&shown(here), &shown(there))))
    }

    /// The word that this is, if a parameter could have that name.
    pub(crate) fn word(&self) -> Option<&'a str> {
        if let Form::Plain(Meaning::Word(word)) = self.form { Some(word).filter(|word| is_identifier(word)) } else { None }
    }

    pub(crate) fn meaning(&self, find: impl Fn(Symbol) -> Found<'a>) -> Found<'a> {
        let refuse = |refusal| Rc::new(blame(self.place, self.text, refusal));
        let meaning = match &self.form {
            Form::Plain(meaning) => *meaning,
            Form::Expression(expression) => expression.evaluate(find, refuse)?,
        };
        match meaning {
            Meaning::Word(_) if self.numeric => found_number(meaning).map(Meaning::Number).map_err(refuse),
            _ => Ok(meaning),
        }
    }

    /// The canonical decimal to put in place of an expression whose value is a number. Any other
    /// value has none, and stays as it is written.
    pub(crate) fn decimal(&self, meaning: Meaning<'a>) -> Result<Option<String>> {
        match (&self.form, meaning) {
            (Form::Expression(_), Meaning::Number(number)) => number.decimal().map(Some).map_err(|refusal| blame(self.place, self.text, refusal)),
            _ => Ok(None),
        }
    }

    /// The number that `meaning` is.
    pub(crate) fn number(&self, meaning: Meaning<'a>) -> Result<Rational> {
        found_number(meaning).map_err(|refusal| self.blame(refusal))
    }

    /// The refusal of this value for the reason that `refusal` gives.
    pub(crate) fn blame(&self, refusal: Refusal) -> Refusal {
        blame(self.place, self.text, refusal)
    }

    /// The multiplier `meaning` stands for, on an instance.
    pub(crate) fn copies(&self, meaning: Meaning<'a>) -> Result<Rational> {
        let copies = found_number(meaning).and_then(|copies| {
            let reason = "a multiplier counts parallel copies, so it is a whole number above zero";
            if copies.is_positive_integer() { Ok(copies) } else { Err(Refusal::unsupported(WHAT, reason)) }
        });
        copies.map_err(|refusal| blame(self.place, self.text, refusal))
    }

    /// The value times `copies`, as a canonical decimal.
    pub(crate) fn multiplied(&self, meaning: Meaning<'a>, copies: Rational) -> Result<String> {
        let product = found_number(meaning).and_then(|number| number.times(copies)?.decimal());
        product.map_err(|refusal| blame(self.place, self.text, refusal))
    }

    /// Whether this can only be a number: it is one, a calculation, or the name of a parameter that can
    /// only be one. `own` says that of the parameters of the circuit. Those outside every subcircuit
    /// are all numbers.
    fn is_numeric(&self, own: &[bool]) -> bool {
        self.numeric
            || match &self.form {
                Form::Plain(meaning) => !matches!(meaning, Meaning::Word(_)),
                Form::Expression(expression) => !matches!(expression.name(), Some(Symbol::Own(at)) if !own[at]),
            }
    }

    /// The work of evaluating this once.
    pub(crate) fn work(&self) -> usize {
        let steps = if let Form::Expression(expression) = &self.form { expression.steps() } else { 0 };
        self.text.len() + STEP_WORK * (1 + steps)
    }

    pub(crate) fn symbols(&self) -> impl Iterator<Item = Symbol> {
        let expression = if let Form::Expression(expression) = &self.form { Some(expression) } else { None };
        expression.into_iter().flat_map(Expression::symbols)
    }
}

/// Whether text is digits with two or more points between them, which no number and no expression has.
fn is_version(text: &str) -> bool {
    let mut parts = 0;
    text.split('.').all(|part| {
        parts += 1;
        !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit())
    }) && parts > 2
}

fn blame(place: Place<'_>, text: &str, refusal: Refusal) -> Refusal {
    locate(refusal, WHAT, &format!("{place}: {}", brief(text)))
}

/// What a parameter of an instance sets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Target {
    /// `m`, the number of parallel copies.
    Copies,
    Parameter(usize),
}

/// The cards of a circuit that have values.
#[derive(Clone, Copy, Default)]
pub(crate) struct Source<'a> {
    /// The subcircuit, or nothing for the main circuit.
    pub(crate) name: Option<&'a str>,
    /// The parameters on the `.subckt` card, which instances can set.
    pub(crate) defaults: &'a [(String, String)],
    /// The parameters on `.param` cards.
    pub(crate) definitions: &'a [(String, String)],
    pub(crate) models: &'a [Model],
    pub(crate) devices: &'a [DeviceInstance],
    pub(crate) instances: &'a [SubcircuitInstance],
    /// Only the main circuit has some.
    pub(crate) directives: &'a [Directive],
}

impl<'a> From<&'a Subcircuit> for Source<'a> {
    fn from(circuit: &'a Subcircuit) -> Self {
        // Written out in full, so that a field added to a subcircuit breaks this line instead of being ignored.
        let Subcircuit { name, ports: _, parameters, local_parameters, models, devices, instances } = circuit;
        Self { name: Some(name), defaults: parameters, definitions: local_parameters, models, devices, instances, directives: &[] }
    }
}

/// A circuit whose values have been read and whose names have been found.
pub(crate) struct Circuit<'a> {
    pub(crate) name: Option<&'a str>,
    /// The parameters: the defaults, then the `.param` definitions.
    parameters: Vec<(&'a str, std::result::Result<Value<'a>, Rc<Refusal>>)>,
    positions: HashMap<String, usize>,
    /// Whether each parameter can only be a number by its definition, or has one that cannot be read.
    numeric: Vec<bool>,
    /// The refusal for parameters that depend on themselves, if there are any.
    circle: Option<Rc<Refusal>>,
    /// How many of the parameters an instance can set.
    settable: usize,
    /// The parameters, each after those it depends on.
    order: Vec<usize>,
    /// For each model, its parameters.
    pub(crate) models: Vec<Vec<Value<'a>>>,
    /// For each device, the values that [`texts_mut`] gives, in the same order.
    pub(crate) devices: Vec<Vec<Value<'a>>>,
    /// For each instance, its parameters.
    pub(crate) instances: Vec<Vec<Value<'a>>>,
    /// For each directive, the values that [`Directive::texts`] gives.
    pub(crate) directives: Vec<Vec<Value<'a>>>,
    /// The work of evaluating all the values once.
    pub(crate) work: usize,
}

impl<'a> Circuit<'a> {
    /// Read the values of a circuit. A fault in the definition of a parameter is kept until the
    /// parameter is used. A fault on any other card is refused here.
    pub(crate) fn read(source: Source<'a>, main: Option<&Circuit<'a>>) -> Result<Self> {
        let Source { name: circuit, defaults, definitions, models, devices, instances, directives } = source;
        let mut positions = HashMap::new();
        for (at, (name, _)) in defaults.iter().chain(definitions).enumerate() {
            let place = Place { card: None, field: Some(name), circuit };
            if !is_identifier(name) {
                return Err(Refusal::invalid(WHAT, format!("{place}: the name is not made of letters, digits and _")));
            }
            if positions.insert(folded(name), at).is_some() {
                return Err(Refusal::invalid(WHAT, format!("{place} is defined twice")));
            }
        }
        let names = Names { own: &positions, globals: main.map(|main| &main.positions) };

        let mut parameters = Vec::new();
        let mut uses = Vec::new();
        for (at, (name, text)) in defaults.iter().chain(definitions).enumerate() {
            let value = Value::read(text, at >= defaults.len(), names, Place { card: None, field: Some(name), circuit }).and_then(Value::refuse_mil);
            let own = |symbol| if let Symbol::Own(at) = symbol { Some(at) } else { None };
            uses.push(value.iter().flat_map(Value::symbols).filter_map(own).collect::<Vec<_>>());
            parameters.push((name.as_str(), value.map_err(Rc::new)));
        }
        let mut circle = None;
        let order = dependencies_first(&uses, |cycle| {
            // The last parameter closes the cycle. Whatever uses it, or the others, shares the fault.
            if let (Some(&first), Some(&last)) = (cycle.first(), cycle.last()) {
                let place = Place { card: None, field: Some(parameters[first].0), circuit };
                let shown = cycle.iter().take(8).map(|&at| brief(parameters[at].0) + " -> ").collect::<String>();
                let more = if cycle.len() > 8 { format!("{} more -> ", cycle.len() - 8) } else { String::new() };
                let reason = format!("{place} depends on itself: {shown}{more}{}", brief(parameters[first].0));
                let refusal = Rc::new(Refusal::invalid(WHAT, reason));
                circle.get_or_insert_with(|| Rc::clone(&refusal));
                parameters[last].1 = Err(refusal);
            }
        });
        let mut numeric = vec![true; parameters.len()];
        for &at in &order {
            if let Ok(value) = &parameters[at].1 {
                numeric[at] = value.is_numeric(&numeric);
            }
        }

        let read_model = |model: &'a Model| {
            let values = read_parameters(&model.parameters, |_| false, names, Place { card: Some(&model.name), field: None, circuit });
            values.map(|value| value.and_then(Value::refuse_cut_short)).collect()
        };
        let models = models.iter().map(read_model).collect::<Result<Vec<Vec<_>>>>()?;
        let devices = devices.iter().map(|device| read_device(device, names, circuit)).collect::<Result<Vec<_>>>()?;
        let read_instance = |instance: &'a SubcircuitInstance| {
            let is_numeric = |name: &str| name.eq_ignore_ascii_case("m");
            let values = read_parameters(&instance.parameters, is_numeric, names, Place { card: Some(&instance.name), field: None, circuit });
            values.map(|value| value.and_then(Value::refuse_mil)).collect()
        };
        let instances = instances.iter().map(read_instance).collect::<Result<Vec<Vec<_>>>>()?;
        let read_directive = |directive: &'a Directive| {
            let place = |field| Place { card: Some(directive.head()), field: Some(field), circuit };
            directive.texts().into_iter().map(|(field, text)| Value::read(text, true, names, place(field))).collect()
        };
        let directives = directives.iter().map(read_directive).collect::<Result<Vec<Vec<_>>>>()?;
        let work = models.iter().chain(&devices).chain(&instances).chain(&directives).flatten().map(Value::work).sum();
        let settable = defaults.len();
        let mut circuit =
            Self { name: circuit, parameters, positions, numeric, circle, settable, order, models, devices, instances, directives, work };
        circuit.work += circuit.parameter_work();
        Ok(circuit)
    }

    /// The position of the parameter with this name, in lower case.
    pub(crate) fn position(&self, folded: &str) -> Option<usize> {
        self.positions.get(folded).copied()
    }

    /// The name of a parameter that values here can use. `main` is the main circuit.
    pub(crate) fn name(&self, symbol: Symbol, main: &Circuit<'a>) -> &'a str {
        match symbol {
            Symbol::Own(at) => self.parameters[at].0,
            Symbol::Global(at) => main.parameters[at].0,
        }
    }

    /// The work of [`evaluate`](Self::evaluate).
    pub(crate) fn parameter_work(&self) -> usize {
        self.parameters.iter().map(|(_, value)| value.as_ref().map_or(STEP_WORK, Value::work)).sum()
    }

    /// Refuse parameters that depend on themselves, even if the instances break the circle: which of
    /// them an instance has to set for that would depend on the order of the definitions.
    pub(crate) fn refuse_circle(&self) -> Result<()> {
        self.circle.as_ref().map_or(Ok(()), |refusal| Err(Refusal::clone(refusal)))
    }

    /// What each parameter means. `settle` gets the position of each parameter and what its own
    /// definition gives, and returns what it is in the end.
    pub(crate) fn evaluate(&self, globals: &[Found<'a>], mut settle: impl FnMut(usize, Found<'a>) -> Found<'a>) -> Vec<Found<'a>> {
        // The order covers every parameter, so each of these is replaced before it is read.
        let mut meanings = vec![Ok(Meaning::Varies); self.parameters.len()];
        for &at in &self.order {
            let defined = match &self.parameters[at].1 {
                Ok(value) => value.meaning(find(&meanings, globals)),
                Err(refusal) => Err(Rc::clone(refusal)),
            };
            meanings[at] = settle(at, defined);
        }
        meanings
    }

    /// The parameters as they are defined, in order. A fault in any of them is refused.
    pub(crate) fn definitions(&self) -> impl Iterator<Item = std::result::Result<&Value<'a>, Rc<Refusal>>> {
        self.parameters.iter().map(|(_, value)| value.as_ref().map_err(Rc::clone))
    }

    /// What the parameter `value` of an instance of this circuit sets. A word is refused for a
    /// parameter that is a number by default, because it is most likely a misspelt name.
    pub(crate) fn target(&self, value: &Value<'a>, meaning: Meaning<'a>) -> Result<Target> {
        let name = value.place.field.unwrap_or_default();
        let position = self.positions.get(&folded(name)).copied();
        let (place, circuit) = (value.place, brief(self.name.unwrap_or_default()));
        match position {
            None if name.eq_ignore_ascii_case("m") => Ok(Target::Copies),
            None => Err(Refusal::invalid(WHAT, format!("{place}: subcircuit {circuit} has no such parameter"))),
            Some(_) if name.eq_ignore_ascii_case("m") => {
                let reason = "would be both the multiplier of the instance and a parameter, and simulators differ on what that means";
                Err(Refusal::unsupported(WHAT, format!("{place} {reason}; rename the parameter of subcircuit {circuit}")))
            }
            Some(at) if at < self.settable => match meaning {
                Meaning::Word(word) if self.numeric[at] => {
                    let is_one = if self.parameters[at].1.is_ok() { "is one" } else { "cannot be read to see whether it is one" };
                    let reason = format!("{} is not a number, and the default in subcircuit {circuit} {is_one}", brief(word));
                    Err(blame(place, value.text, Refusal::invalid(WHAT, reason)))
                }
                _ => Ok(Target::Parameter(at)),
            },
            Some(_) => {
                let reason = format!("subcircuit {circuit} sets it with .param, and simulators differ on which value holds");
                Err(Refusal::unsupported(WHAT, format!("{place}: {reason}; declare it on the .subckt card")))
            }
        }
    }

    fn symbols(&self) -> impl Iterator<Item = Symbol> {
        let cards = self.models.iter().chain(&self.devices).chain(&self.instances).flatten();
        self.parameters.iter().filter_map(|(_, value)| value.as_ref().ok()).chain(cards).flat_map(Value::symbols)
    }
}

/// Look symbols up among the parameters of a circuit and those outside every subcircuit.
pub(crate) fn find<'a>(own: &[Found<'a>], globals: &[Found<'a>]) -> impl Fn(Symbol) -> Found<'a> {
    move |symbol| match symbol {
        Symbol::Own(at) => own[at].clone(),
        Symbol::Global(at) => globals[at].clone(),
    }
}

fn read_device<'a>(device: &'a DeviceInstance, names: Names<'_>, circuit: Option<&'a str>) -> Result<Vec<Value<'a>>> {
    let place = Place { card: Some(&device.name), field: None, circuit };
    if !is_well_formed(device) {
        let reason = "a V or I has a stimulus, no value, no model and at most the parameter m of an I, and other devices have no stimulus";
        return Err(Refusal::invalid(WHAT, format!("{place}: {reason}")));
    }
    if let (true, None, Some(model)) = (is_passive(device.element), &device.value, &device.model) {
        // `R1 a b rval` could mean a value, in the simulators where a parameter needs no braces.
        let is_parameter = |word: &&str| names.find(word).is_some();
        if let Some(name) = model.split(|c: char| !c.is_ascii_alphanumeric() && c != '_').find(is_parameter) {
            let reason = format!("its model {} could also be a value, because {} is a parameter", brief(model), brief(name));
            return Err(Refusal::unsupported(WHAT, format!("{place}: {reason}; put a value in braces")));
        }
    }
    let is_numeric = |name: &str| NUMERIC.iter().any(|numeric| name.eq_ignore_ascii_case(numeric));
    let value = device.value.iter().map(|text| Value::read(text, true, names, place));
    let stimulus = device.stimulus.iter().flat_map(Stimulus::texts);
    let stimulus = stimulus.map(|(field, text)| Value::read(text, true, names, Place { field: Some(field), ..place }));
    value.chain(read_parameters(&device.parameters, is_numeric, names, place)).chain(stimulus).collect()
}

/// The texts that [`Circuit::devices`] has the values of, in the same order, with the name of each parameter.
pub(crate) fn texts_mut(device: &mut DeviceInstance) -> impl Iterator<Item = (Option<&str>, &mut String)> {
    let DeviceInstance { value, parameters, stimulus, .. } = device;
    let parameters = parameters.iter_mut().map(|(name, text)| (Some(name.as_str()), text));
    let stimulus = stimulus.iter_mut().flat_map(Stimulus::texts_mut).map(|text| (None, text));
    value.iter_mut().map(|text| (None, text)).chain(parameters).chain(stimulus)
}

fn read_parameters<'a>(
    parameters: &'a [(String, String)],
    is_numeric: impl Fn(&str) -> bool,
    names: Names<'_>,
    card: Place<'a>,
) -> impl Iterator<Item = Result<Value<'a>>> {
    let mut seen = HashSet::new();
    parameters.iter().map(move |(name, text)| {
        let place = Place { field: Some(name), ..card };
        if !seen.insert(folded(name)) {
            return Err(Refusal::invalid(WHAT, format!("{place} is given twice")));
        }
        Value::read(text, is_numeric(name), names, place)
    })
}

/// Refuse a subcircuit that uses a parameter from outside every subcircuit when a subcircuit above
/// it has a parameter of that name. Some simulators look a name up in the circuits above the
/// instance first, and others go straight to the outermost ones, so the value would be a guess. The
/// same goes for `m`, which in some simulators every subcircuit has from its instance.
///
/// `uses` has the subcircuits each one contains, and `users_first` lists them after those that
/// contain them.
pub(crate) fn refuse_captured(main: &Circuit<'_>, circuits: &[&Circuit<'_>], uses: &[Vec<usize>], users_first: &[usize]) -> Result<()> {
    let global = |symbol| if let Symbol::Global(at) = symbol { Some(at) } else { None };
    let reads: Vec<Vec<usize>> = circuits.iter().map(|circuit| circuit.symbols().filter_map(global).collect()).collect();
    let position = |name: &String| main.positions.get(name).copied();
    let multiplier = main.positions.get("m").and_then(|m| reads.iter().position(|reads| reads.contains(m)));
    if let Some(at) = multiplier {
        let circuit = brief(circuits[at].name.unwrap_or_default());
        let reason = "from outside the subcircuits, but some simulators give it the multiplier of its instance; use another name";
        return Err(Refusal::unsupported(WHAT, format!("subcircuit {circuit} uses \"m\" {reason}")));
    }
    let hides: Vec<Vec<usize>> = circuits.iter().map(|circuit| circuit.positions.keys().filter_map(position).collect()).collect();
    let Some((at, name)) = first_captured(reads, hides, uses, users_first) else { return Ok(()) };
    let (circuit, name) = (brief(circuits[at].name.unwrap_or_default()), brief(main.parameters[name].0));
    let reason = format!("subcircuit {circuit} uses {name} from outside the subcircuits, but one that contains it has its own {name}");
    let advice = format!("simulators differ on which one {circuit} sees; give it a parameter");
    Err(Refusal::unsupported(WHAT, format!("{reason}, and {advice}")))
}

/// Refuse a word on a model or an instance that names a parameter of a subcircuit above, or `m`. ngspice 42 takes the
/// value there, and others keep the word. A flat circuit has neither the parameter nor the instance. `uses` and
/// `users_first` are those of [`refuse_captured`].
pub(crate) fn refuse_outer_words(circuits: &[&Circuit<'_>], uses: &[Vec<usize>], users_first: &[usize]) -> Result<()> {
    let word = |value: &Value<'_>| value.word().map(folded);
    let mut numbers: HashMap<String, usize> = HashMap::new();
    let mut number = |word| {
        let next = numbers.len();
        *numbers.entry(word).or_insert(next)
    };
    let values = |at: usize| circuits[at].models.iter().chain(&circuits[at].instances).flatten();
    let reads: Vec<Vec<usize>> = (0..circuits.len()).map(|at| values(at).filter_map(word).map(&mut number).collect()).collect();
    let defines = circuits.iter().map(|circuit| circuit.positions.keys().filter_map(|name| numbers.get(name).copied()).collect()).collect();

    let multiplier = numbers.get("m").and_then(|&m| Some((reads.iter().position(|reads| reads.contains(&m))?, m)));
    let reason = match multiplier {
        Some(_) => "some simulators give it the multiplier of the instance; write the value",
        None => "a circuit that contains this one has a parameter of that name, and simulators differ on whether it is meant; pass it as a parameter",
    };
    let Some((at, name)) = multiplier.or_else(|| first_captured(reads, defines, uses, users_first)) else { return Ok(()) };
    let is_it = |value: &&Value<'_>| word(value).and_then(|word| numbers.get(&word).copied()) == Some(name);
    let refuse = |value: &Value<'_>| Err(blame(value.place, value.text, Refusal::unsupported(WHAT, reason)));
    values(at).find(is_it).map_or(Ok(()), refuse)
}

/// A circuit and a name it reads that a circuit above it defines, if there is one. Names are numbers here, and each
/// circuit has a list of those it reads and one of those it defines.
fn first_captured(mut reads: Vec<Vec<usize>>, mut defines: Vec<Vec<usize>>, uses: &[Vec<usize>], users_first: &[usize]) -> Option<(usize, usize)> {
    reads.iter_mut().chain(&mut defines).for_each(|names| names.sort_unstable());
    let defined: HashSet<usize> = defines.iter().flatten().copied().collect();
    let mut contested: Vec<usize> = reads.iter().flatten().copied().filter(|name| defined.contains(name)).collect();
    contested.sort_unstable();
    contested.dedup();
    // One bit for each name keeps the memory in proportion to the netlist.
    for names in contested.chunks(64) {
        // The rest of a list is for other chunks. Looking at all of it for each would take minutes for a long one.
        let bits = |list: &[usize]| {
            let start = list.partition_point(|name| Some(name) < names.first());
            let part = list[start..].iter().take_while(|name| Some(*name) <= names.last());
            part.filter_map(|name| names.binary_search(name).ok()).fold(0_u64, |bits, bit| bits | 1 << bit)
        };
        let mut above = vec![0_u64; reads.len()];
        for &at in users_first {
            let captured = above[at] & bits(&reads[at]);
            if let Some(&name) = names.get(captured.trailing_zeros() as usize) {
                return Some((at, name));
            }
            let below = above[at] | bits(&defines[at]);
            uses[at].iter().for_each(|&child| above[child] |= below);
        }
    }
    None
}

/// Every node after the nodes it uses, without recursing. `cycle` gets each path of nodes in which
/// every one uses the next and the last uses the first.
pub(crate) fn dependencies_first(uses: &[Vec<usize>], mut cycle: impl FnMut(&[usize])) -> Vec<usize> {
    let mut order = Vec::with_capacity(uses.len());
    let mut finished = vec![false; uses.len()];
    // Where each node on the path from the start stands in it.
    let mut standing = vec![None; uses.len()];
    for start in 0..uses.len() {
        if finished[start] {
            continue;
        }
        standing[start] = Some(0);
        // Each node on the path, with the number of nodes it uses that are already walked.
        let (mut path, mut walked) = (vec![start], vec![0]);
        while let (Some(&node), Some(next)) = (path.last(), walked.last_mut()) {
            let Some(&used) = uses[node].get(*next) else {
                (finished[node], standing[node]) = (true, None);
                order.push(node);
                path.pop();
                walked.pop();
                continue;
            };
            *next += 1;
            if let Some(from) = standing[used] {
                cycle(&path[from..]);
            } else if !finished[used] {
                standing[used] = Some(path.len());
                path.push(used);
                walked.push(0);
            }
        }
    }
    order
}

#[cfg(test)]
mod tests;
