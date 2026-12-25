//! What the values of a schematic instance ask a generator to draw.

use siliconcraft_pcell::MosParams;
use siliconcraft_pdk::DeviceDef;

use crate::{Device, Refusal, Result, parse_spice_number, quoted, schematics::reason};

const WHAT: &str = "engine::Session::place_layouts";
/// `w` and `l` are in metres, and the design is in nanometres: ten to this many.
const NANOMETRES: usize = 9;

/// The transistor that these values of an instance of a MOS device ask for.
///
/// Every value has to be exact: a width of half a nanometre, or one that the fingers do not divide, is refused and never
/// rounded. No default of a model is used for a `w` or an `l` that is not set, because the layout has to show a number.
///
/// - With a [finger count](DeviceDef::finger_count), `w` is the width of all fingers together. One that is not set is 1.
/// - `m` is the number of copies, and 1 if it is not set.
/// - Any other value that is set is refused, unless `ignore` names it, because the drawing would not show it.
///
/// Names are compared without regard to case, as SPICE does. A value has to be one that the netlist takes too.
pub(super) fn mos_params(device: &DeviceDef, values: &[(String, String)], ignore: &[String], bulk_contact: bool) -> Result<MosParams> {
    let refuse = |reason: String| Refusal::invalid(WHAT, reason);
    let netlisted = Device::from_pdk(device);
    if let Some(name) = ignore.iter().find(|name| is_size(device, name)) {
        return Err(refuse(format!("{} says how the transistor is drawn, so it cannot be ignored", quoted(name))));
    }

    let mut other = Vec::new();
    for (name, value) in values {
        netlisted.check_parameter(name, value).map_err(|refusal| refuse(reason(refusal)))?;
        if !is_size(device, name) && !is_ignored(name, ignore) {
            other.push(format!("{name}={}", quoted(value)));
        }
    }
    if !other.is_empty() {
        let names = other.join(", ");
        return Err(refuse(format!("{names} is not what a generator draws; if the layout need not show it, ignore the parameter")));
    }

    let set = |name: &str| -> Result<Option<&str>> {
        let mut found = values.iter().filter(|(set, _)| set.eq_ignore_ascii_case(name));
        match (found.next(), found.next()) {
            (Some(_), Some(_)) => Err(refuse(format!("{name} is set twice, in upper and lower case"))),
            (first, _) => Ok(first.map(|(_, value)| value.as_str())),
        }
    };
    let length = |name: &str| -> Result<i64> {
        let declared = device.parameters.iter().any(|parameter| parameter.eq_ignore_ascii_case(name));
        let missing = if declared { format!("{name} is not set") } else { format!("device {:?} has no parameter {name}", device.name) };
        let text = set(name)?.ok_or_else(|| refuse(format!("{missing}, and the size of a layout is never a default")))?;
        match in_units(text, NANOMETRES)? {
            Some(value) if value > 0 => Ok(value),
            Some(_) => Err(refuse(format!("{name}={} is not above 0", quoted(text)))),
            None => Err(refuse(format!("{name}={} is no whole number of nanometres; it is read in metres", quoted(text)))),
        }
    };
    let count = |name: &str| -> Result<u32> {
        let Some(text) = set(name)? else { return Ok(1) };
        let value = in_units(text, 0)?.and_then(|value| u32::try_from(value).ok()).filter(|&value| value > 0);
        value.ok_or_else(|| refuse(format!("{name}={} is no whole number from 1 to {}", quoted(text), u32::MAX)))
    };

    let (width, drawn_length) = (length("w")?, length("l")?);
    let (fingers, multiplier) = (device.finger_count.as_deref().map_or(Ok(1), count)?, count("m")?);
    if width % i64::from(fingers) != 0 {
        let count = device.finger_count.as_deref().unwrap_or_default();
        return Err(refuse(format!("w is the width of all fingers, and {width} nm is not divisible by {count}={fingers} in whole nanometres")));
    }
    let finger_width = width / i64::from(fingers);
    Ok(MosParams { device: device.name.clone(), finger_width, length: drawn_length, fingers, multiplier, bulk_contact })
}

/// Whether this parameter says how a transistor is drawn.
fn is_size(device: &DeviceDef, name: &str) -> bool {
    ["w", "l", "m"].into_iter().chain(device.finger_count.as_deref()).any(|size| name.eq_ignore_ascii_case(size))
}

/// The values that say how the transistor is drawn, without the others.
pub(super) fn sizes(device: &DeviceDef, values: &[(String, String)]) -> Vec<(String, String)> {
    values.iter().filter(|(name, _)| is_size(device, name)).cloned().collect()
}

/// The values that `ignore` leaves out, for the report.
pub(super) fn ignored(values: &[(String, String)], ignore: &[String]) -> Vec<(String, String)> {
    values.iter().filter(|(name, _)| is_ignored(name, ignore)).cloned().collect()
}

fn is_ignored(name: &str, ignore: &[String]) -> bool {
    ignore.iter().any(|ignored| ignored.eq_ignore_ascii_case(name))
}

/// A SPICE number times ten to the `places`, if that is a whole number. One that no `i64` holds is refused.
fn in_units(text: &str, places: usize) -> Result<Option<i64>> {
    let exact = parse_spice_number(text).map_err(|refusal| Refusal::invalid(WHAT, reason(refusal)))?;
    // The exact form has no zeros at the end of a fraction, so one that is too long is no whole number.
    let (whole, fraction) = exact.split_once('.').unwrap_or((&exact, ""));
    if fraction.len() > places {
        return Ok(None);
    }
    let digits = format!("{whole}{fraction:0<places$}");
    digits.parse().map(Some).map_err(|_| Refusal::invalid(WHAT, format!("{} is far too large", quoted(text))))
}

#[cfg(test)]
mod tests;
