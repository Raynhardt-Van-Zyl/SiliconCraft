//! Transistors whose width is that of several gate fingers together.

use std::collections::{BTreeMap, HashMap};

use siliconcraft_netlist::{DeviceInstance, Subcircuit};

use crate::circuit::{Rules, Value, end_parameter, folded};
use crate::number::{Number, Sum};
use crate::report::FingerCount;
use crate::{Refusal, Result};

/// The parameter that counts the fingers of each model, both in lower case.
#[derive(Default)]
pub(crate) struct FingerRules(BTreeMap<String, String>);

impl FingerRules {
    pub(crate) fn new(counts: &[FingerCount], what: &'static str) -> Result<Self> {
        let mut rules = BTreeMap::new();
        for FingerCount { model, parameter } in counts {
            let parameter = folded(parameter);
            if ["w", "l", "m"].contains(&parameter.as_str()) || end_parameter('M', &parameter).1.is_some() {
                let reason = format!("the options count the fingers of {model:?} by {parameter:?}, which has another meaning for every transistor");
                return Err(Refusal::invalid(what, reason));
            }
            if *rules.entry(folded(model)).or_insert_with(|| parameter.clone()) != parameter {
                return Err(Refusal::invalid(what, format!("the options count the fingers of {model:?} by two different parameters")));
            }
        }
        Ok(Self(rules))
    }
}

/// Write every transistor of a counted model as its fingers: `w=2u ng=2` becomes `w=1u m=2`, and `w=1u` alone stays
/// as it is. Returns the devices with another count than 1.
///
/// The width of a finger has to be an exact decimal, because a rounded one could equal another width. Areas and
/// perimeters of the drain and source are those of all fingers, which share diffusion in a way the netlist does not say.
/// So a device that has them and several fingers is refused, unless `checks` ignores them.
pub(crate) fn split(circuit: &mut Subcircuit, rules: &FingerRules, checks: &Rules, what: &'static str, place: &str) -> Result<Vec<(String, u64)>> {
    let mut several = Vec::new();
    if rules.0.is_empty() {
        return Ok(several);
    }
    for device in circuit.devices.iter_mut().filter(|device| device.element == 'M') {
        let Some(parameter) = device.model.as_deref().and_then(|model| rules.0.get(&folded(model))) else { continue };
        if checks.ignores('M', parameter) {
            continue;
        }
        let invalid = |reason: String| Refusal::invalid(what, format!("{place}{:?} {reason}", device.name));
        let Some(text) = given(device, parameter).map_err(invalid)? else { continue };
        let count = match Value::read(text) {
            Value::Number(number) => number.whole(),
            Value::Text(_) => None,
        };
        let Some(count) = count.filter(|&count| count > 0) else {
            return Err(invalid(format!("has {parameter}={text}, but the number of fingers has to be a whole number from 1 and below 10^18")));
        };
        if count > 1 {
            let shared = device.parameters.iter().map(|(name, _)| end_parameter('M', &folded(name)));
            let mut shared: Vec<_> = shared.filter(|(name, end)| end.is_some() && !checks.ignores('M', name)).map(|(name, _)| name).collect();
            shared.sort_unstable();
            shared.dedup();
            if !shared.is_empty() {
                let names = shared.join(" and ");
                return Err(invalid(format!(
                    "has {parameter}={text}, and its {names} at the drain or the source are those of all fingers together, which cannot be \
                     compared finger by finger; ignore {names}"
                )));
            }
            let width = match given(device, "w").map_err(invalid)? {
                // Its value is not read, so there is nothing to divide.
                _ if checks.ignores('M', "w") => None,
                None => return Err(invalid(format!("has {parameter}={text} and no w to divide by it"))),
                Some(width) => match Value::read(width) {
                    Value::Number(total) => Some(total.divided_by(count).and_then(Number::decimal)),
                    Value::Text(_) => Some(None),
                }
                .map(|finger| {
                    let reason = "is no exact decimal with at most 36 digits and 36 places";
                    finger.ok_or_else(|| invalid(format!("has {parameter}={text} and w={width}, and the width of one finger {reason}")))
                }),
            }
            .transpose()?;
            let multiplier = match given(device, "m").map_err(invalid)? {
                None => Some(count.to_string()),
                Some(text) => match Value::read(text) {
                    Value::Number(multiplier) => {
                        let mut sum = Sum::default();
                        sum.add(multiplier, Number::from_whole(count));
                        sum.decimal()
                    }
                    Value::Text(_) => None,
                },
            };
            let Some(multiplier) = multiplier else {
                return Err(invalid(format!("has {parameter}={text}, and an m that is no number or too large to multiply by it")));
            };
            if let Some(width) = width {
                set(device, "w", width);
            }
            set(device, "m", multiplier);
            several.push((device.name.clone(), count));
        }
        device.parameters.retain(|(name, _)| !name.eq_ignore_ascii_case(parameter));
    }
    Ok(several)
}

/// How many channels each device stands for once [`split`] has multiplied its fingers into `m`, by its name in lower
/// case. Only those are listed that do not stand for one. Nothing is known of an `m` that is ignored or no whole number
/// below 10^18, of a number of fingers that is ignored, and of a device that is no transistor.
pub(crate) fn several_channels(circuit: &Subcircuit, rules: &FingerRules, checks: &Rules) -> HashMap<String, Option<u64>> {
    let count = |device: &DeviceInstance| {
        let fingers = device.model.as_deref().and_then(|model| rules.0.get(&folded(model)));
        if device.element != 'M' || fingers.is_some_and(|parameter| given(device, parameter) != Ok(None)) {
            return None;
        }
        match (given(device, "m").ok()?, checks.ignores('M', "m")) {
            (None, _) => Some(1),
            (Some(_), true) => None,
            (Some(text), false) => match Value::read(text) {
                Value::Number(multiplier) => multiplier.whole(),
                Value::Text(_) => None,
            },
        }
    };
    let counted = circuit.devices.iter().map(|device| (device, count(device))).filter(|(_, count)| *count != Some(1));
    counted.map(|(device, count)| (folded(&device.name), count)).collect()
}

/// The value of a parameter, if it is given. One given twice has no single value.
fn given<'a>(device: &'a DeviceInstance, name: &str) -> std::result::Result<Option<&'a str>, String> {
    let mut values = device.parameters.iter().filter(|(other, _)| other.eq_ignore_ascii_case(name)).map(|(_, value)| value.as_str());
    let first = values.next();
    if values.next().is_some() { Err(format!("has the parameter {name:?} twice")) } else { Ok(first) }
}

pub(crate) fn set(device: &mut DeviceInstance, name: &str, text: String) {
    match device.parameters.iter_mut().find(|(other, _)| other.eq_ignore_ascii_case(name)) {
        Some((_, value)) => *value = text,
        None => device.parameters.push((name.to_owned(), text)),
    }
}

#[cfg(test)]
mod tests;
