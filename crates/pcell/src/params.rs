//! The generators as a form or a tool sees them: named parameters with their ranges, and `validate`.

use std::collections::BTreeSet;
use std::fmt;

use siliconcraft_geometry::{Coord, Point, Rect};
use siliconcraft_pdk::{DeviceDef, DeviceKind, MosLayout, SizeLimits, Technology};

use crate::rules::Rules;
use crate::{
    Allowed, CellSource, GeneratedCell, Generator, GuardRing, MAX_SHAPES, MosParams, Nmos, ParamDef, ParamValue, Pmos, Refusal, Result, ViaArray,
};
use crate::{guard_ring, mos, via_array};

type Values = [(String, ParamValue)];

const DEVICE: &str = "device";
const FINGER_WIDTH: &str = "finger_width";
const LENGTH: &str = "length";
const FINGERS: &str = "fingers";
const MULTIPLIER: &str = "multiplier";
const BULK_CONTACT: &str = "bulk_contact";
const VIA: &str = "via";
const WIDTH: &str = "width";
const HEIGHT: &str = "height";
const INNER_WIDTH: &str = "inner_width";
const INNER_HEIGHT: &str = "inner_height";
const RING_WIDTH: &str = "ring_width";

/// The first value given under a name. `validate` refuses a second one.
fn given<'v>(values: &'v Values, name: &str) -> Option<&'v ParamValue> {
    values.iter().find(|(given, _)| given == name).map(|(_, value)| value)
}

fn given_text(values: &Values, name: &str) -> Option<String> {
    given(values, name).and_then(text)
}

/// Read a validated value. The refusal is for a caller that skipped `validate`.
fn read<T>(what: &'static str, values: &Values, name: &str, pick: impl Fn(&ParamValue) -> Option<T>) -> Result<T> {
    given(values, name).and_then(pick).ok_or_else(|| Refusal::invalid(what, format!("{name} is missing or has another type")))
}

fn length(value: &ParamValue) -> Option<Coord> {
    if let ParamValue::Length(value) = value { Some(*value) } else { None }
}

fn count(value: &ParamValue) -> Option<u32> {
    if let ParamValue::Count(value) = value { Some(*value) } else { None }
}

fn flag(value: &ParamValue) -> Option<bool> {
    if let ParamValue::Flag(value) = value { Some(*value) } else { None }
}

fn text(value: &ParamValue) -> Option<String> {
    if let ParamValue::Text(value) = value { Some(value.clone()) } else { None }
}

/// Fill in the defaults of the parameters that were left out.
fn complete(definitions: Vec<ParamDef>, values: &Values) -> Vec<(String, ParamValue)> {
    definitions
        .into_iter()
        .filter_map(|definition| {
            let value = given(values, &definition.name).cloned().or(definition.default)?;
            Some((definition.name, value))
        })
        .collect()
}

fn parameter(name: &str, default: Option<ParamValue>, allowed: Allowed, description: &str) -> ParamDef {
    ParamDef { name: name.to_owned(), default, allowed, description: description.to_owned() }
}

/// Any positive length on the grid from `min` up.
fn at_least(rules: &Rules, min: i128) -> Result<Allowed> {
    range(rules, min, None)
}

fn range(rules: &Rules, min: i128, max: Option<Coord>) -> Result<Allowed> {
    let min = Coord::try_from(rules.up(min)).map_err(|_| Refusal::overflow(rules.what))?;
    Ok(Allowed::Length { min, max, step: rules.technology.grid })
}

/// A drawn size: at least the device's own limit and what the rules need.
fn size(rules: &Rules, device: &DeviceDef, name: &str, limits: SizeLimits, needed: impl IntoIterator<Item = i128>) -> Result<Allowed> {
    let min = rules.up(needed.into_iter().fold(i128::from(limits.min), i128::max));
    if let Some(max) = limits.max.filter(|&max| i128::from(max) < min) {
        let reason = format!("device {:?} allows a {name} up to {max} nm, but its rules need at least {min} nm", device.name);
        return Err(Refusal::unsupported(rules.what, reason));
    }
    range(rules, min, limits.max)
}

fn device_names<'a>(devices: impl IntoIterator<Item = &'a DeviceDef>) -> Allowed {
    Allowed::OneOf(devices.into_iter().filter(|device| device.layout.is_some()).map(|device| device.name.clone()).collect())
}

/// The device that the values name, if it is one of the kinds. A device without a layout isn't among the
/// choices, but the package does declare it, so it is refused for that reason and not as a wrong name.
fn chosen<'a>(technology: &'a Technology, values: &Values, kinds: &[DeviceKind]) -> Result<Option<(&'a DeviceDef, &'a MosLayout)>> {
    let name = given_text(values, DEVICE);
    let device = technology.devices.iter().find(|device| name.as_ref() == Some(&device.name) && kinds.contains(&device.kind));
    device.map(|device| Ok((device, device.mos_layout()?))).transpose()
}

fn mos_parameters(kind: DeviceKind, technology: &Technology, values: &Values) -> Result<Vec<ParamDef>> {
    let rules = Rules::new("pcell::Generator::parameters", technology)?;
    let (finger_width, length) = match chosen(technology, values, &[kind])? {
        Some((device, layout)) => {
            let contact = technology.via(&layout.source_drain_via)?;
            let one_contact = i128::from(contact.cut_size) + 2 * rules.enclosure(contact.cut, layout.active).unwrap_or(0);
            let widths = rules.width(layout.active).into_iter().chain([one_contact]);
            (size(&rules, device, FINGER_WIDTH, layout.width, widths)?, size(&rules, device, LENGTH, layout.length, rules.width(layout.gate))?)
        }
        None => (at_least(&rules, 1)?, at_least(&rules, 1)?),
    };
    // A cell with more of either is above the shape limit.
    let copies = || Allowed::Count { min: 1, max: MAX_SHAPES as u32 };
    let one = || Some(ParamValue::Count(1));
    Ok(vec![
        parameter(DEVICE, None, device_names(technology.devices_of_kind(kind)), "The transistor to draw, from the technology package"),
        parameter(
            FINGER_WIDTH,
            None,
            finger_width,
            "Drawn channel width of one finger. The total width is this times the fingers and the multiplier",
        ),
        parameter(LENGTH, None, length, "Drawn channel length"),
        parameter(FINGERS, one(), copies(), "Gates side by side in one diffusion. The cell joins their gates, sources and drains"),
        parameter(MULTIPLIER, one(), copies(), "Separate copies of the row of fingers. The cell doesn't join them"),
        parameter(
            BULK_CONTACT,
            Some(ParamValue::Flag(true)),
            Allowed::Flag,
            "Whether to draw a contact to the well or substrate below the transistor",
        ),
    ])
}

fn generate_mos(kind: DeviceKind, generator: &dyn Generator, technology: &Technology, values: &Values) -> Result<GeneratedCell> {
    let what = if kind == DeviceKind::Pmos { "pcell::pmos" } else { "pcell::nmos" };
    validate(generator, technology, values)?;
    let values = complete(generator.parameters(technology, values)?, values);
    let params = MosParams {
        device: read(what, &values, DEVICE, text)?,
        finger_width: read(what, &values, FINGER_WIDTH, length)?,
        length: read(what, &values, LENGTH, length)?,
        fingers: read(what, &values, FINGERS, count)?,
        multiplier: read(what, &values, MULTIPLIER, count)?,
        bulk_contact: read(what, &values, BULK_CONTACT, flag)?,
    };
    mos::draw(what, technology, source(generator, technology), &params)
}

fn source(generator: &dyn Generator, technology: &Technology) -> CellSource {
    CellSource { generator: generator.name().to_owned(), version: generator.version(), pdk: technology.lock.clone() }
}

impl MosParams {
    /// The parameters under the names the [`Nmos`] and [`Pmos`] generators use.
    pub fn values(&self) -> Vec<(String, ParamValue)> {
        [
            (DEVICE, ParamValue::Text(self.device.clone())),
            (FINGER_WIDTH, ParamValue::Length(self.finger_width)),
            (LENGTH, ParamValue::Length(self.length)),
            (FINGERS, ParamValue::Count(self.fingers)),
            (MULTIPLIER, ParamValue::Count(self.multiplier)),
            (BULK_CONTACT, ParamValue::Flag(self.bulk_contact)),
        ]
        .map(|(name, value)| (name.to_owned(), value))
        .into()
    }
}

impl Generator for Nmos {
    fn name(&self) -> &str {
        "nmos"
    }

    fn version(&self) -> u32 {
        1
    }

    fn parameters(&self, technology: &Technology, values: &Values) -> Result<Vec<ParamDef>> {
        mos_parameters(DeviceKind::Nmos, technology, values)
    }

    fn generate(&self, technology: &Technology, values: &Values) -> Result<GeneratedCell> {
        generate_mos(DeviceKind::Nmos, self, technology, values)
    }
}

impl Generator for Pmos {
    fn name(&self) -> &str {
        "pmos"
    }

    fn version(&self) -> u32 {
        1
    }

    fn parameters(&self, technology: &Technology, values: &Values) -> Result<Vec<ParamDef>> {
        mos_parameters(DeviceKind::Pmos, technology, values)
    }

    fn generate(&self, technology: &Technology, values: &Values) -> Result<GeneratedCell> {
        generate_mos(DeviceKind::Pmos, self, technology, values)
    }
}

/// A rectangle of this size with its lower left corner at the origin.
fn at_origin(width: Coord, height: Coord) -> Rect {
    Rect { min: Point { x: 0, y: 0 }, max: Point { x: width, y: height } }
}

/// Draw a via array, by whichever way it was asked for.
pub(crate) fn draw_vias(technology: &Technology, via: &str, area: &Rect) -> Result<GeneratedCell> {
    via_array::draw("pcell::via_array", technology, source(&ViaArray, technology), via, area)
}

impl Generator for ViaArray {
    fn name(&self) -> &str {
        "via_array"
    }

    fn version(&self) -> u32 {
        1
    }

    fn parameters(&self, technology: &Technology, values: &Values) -> Result<Vec<ParamDef>> {
        let rules = Rules::new("pcell::Generator::parameters", technology)?;
        let via = given_text(values, VIA).and_then(|name| technology.vias.iter().find(|via| via.name == name));
        let least = via.map_or(1, |via| via_array::least_side(&rules, via));
        let vias = Allowed::OneOf(technology.vias.iter().map(|via| via.name.clone()).collect());
        Ok(vec![
            parameter(VIA, None, vias, "The via or contact to repeat, from the technology package"),
            parameter(WIDTH, None, at_least(&rules, least)?, "Width of the pads on both layers"),
            parameter(HEIGHT, None, at_least(&rules, least)?, "Height of the pads on both layers"),
        ])
    }

    fn generate(&self, technology: &Technology, values: &Values) -> Result<GeneratedCell> {
        const WHAT: &str = "pcell::via_array";
        validate(self, technology, values)?;
        let area = at_origin(read(WHAT, values, WIDTH, length)?, read(WHAT, values, HEIGHT, length)?);
        draw_vias(technology, &read(WHAT, values, VIA, text)?, &area)
    }
}

/// Draw a guard ring, by whichever way it was asked for.
pub(crate) fn draw_ring(technology: &Technology, device: &str, around: &Rect, width: Coord) -> Result<GeneratedCell> {
    guard_ring::draw("pcell::guard_ring", technology, source(&GuardRing, technology), device, around, width)
}

impl Generator for GuardRing {
    fn name(&self) -> &str {
        "guard_ring"
    }

    fn version(&self) -> u32 {
        1
    }

    fn parameters(&self, technology: &Technology, values: &Values) -> Result<Vec<ParamDef>> {
        const KINDS: [DeviceKind; 2] = [DeviceKind::Nmos, DeviceKind::Pmos];
        let rules = Rules::new("pcell::Generator::parameters", technology)?;
        let least = match chosen(technology, values, &KINDS)? {
            Some((_, layout)) => guard_ring::least_width(&rules, layout)?.unwrap_or(1),
            None => 1,
        };
        let devices = device_names(technology.devices.iter().filter(|device| KINDS.contains(&device.kind)));
        Ok(vec![
            parameter(DEVICE, None, devices, "The transistor whose bulk tap the ring repeats. Only this kind of transistor may sit inside the ring"),
            parameter(INNER_WIDTH, None, at_least(&rules, 1)?, "Width of the area inside the ring that may hold other shapes"),
            parameter(INNER_HEIGHT, None, at_least(&rules, 1)?, "Height of the area inside the ring that may hold other shapes"),
            parameter(RING_WIDTH, None, at_least(&rules, least)?, "Width of the ring's diffusion and metal"),
        ])
    }

    fn generate(&self, technology: &Technology, values: &Values) -> Result<GeneratedCell> {
        const WHAT: &str = "pcell::guard_ring";
        validate(self, technology, values)?;
        let around = at_origin(read(WHAT, values, INNER_WIDTH, length)?, read(WHAT, values, INNER_HEIGHT, length)?);
        draw_ring(technology, &read(WHAT, values, DEVICE, text)?, &around, read(WHAT, values, RING_WIDTH, length)?)
    }
}

impl fmt::Display for ParamValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Length(value) => write!(f, "the length {value} nm"),
            Self::Count(value) => write!(f, "the count {value}"),
            Self::Flag(value) => write!(f, "the flag {value}"),
            Self::Text(value) => write!(f, "the text {value:?}"),
        }
    }
}

impl fmt::Display for Allowed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Length { min, max: Some(max), step } => write!(f, "{min} to {max} nm in steps of {step} nm"),
            Self::Length { min, max: None, step } => write!(f, "at least {min} nm in steps of {step} nm"),
            Self::Count { min, max } => write!(f, "{min} to {max}"),
            Self::Flag => write!(f, "true or false"),
            Self::OneOf(choices) if choices.is_empty() => write!(f, "a name, but the technology declares none to choose from"),
            Self::OneOf(choices) => {
                let quoted: Vec<_> = choices.iter().map(|choice| format!("{choice:?}")).collect();
                write!(f, "{}{}", if quoted.len() > 1 { "one of " } else { "" }, quoted.join(", "))
            }
        }
    }
}

impl Allowed {
    /// What was given instead, or `None` if the value is allowed.
    fn rejects(&self, value: &ParamValue) -> Option<String> {
        match (self, value) {
            (Self::Length { min, max, step }, ParamValue::Length(value)) => {
                let steps = i128::from(*value) - i128::from(*min);
                let allowed = steps >= 0 && max.is_none_or(|max| *value <= max) && *step > 0 && steps % i128::from(*step) == 0;
                (!allowed).then(|| value.to_string())
            }
            (Self::Count { min, max }, ParamValue::Count(value)) => (!(min..=max).contains(&value)).then(|| value.to_string()),
            (Self::Flag, ParamValue::Flag(_)) => None,
            (Self::OneOf(choices), ParamValue::Text(value)) => (!choices.contains(value)).then(|| format!("{value:?}")),
            (_, value) => Some(value.to_string()),
        }
    }
}

/// Check values against a generator's parameters, whose ranges include the limits of the technology.
/// The values may leave out a parameter that has a default. `Ok` means that the values are allowed. It
/// doesn't mean that the package declares every rule the generator needs.
pub fn validate(generator: &dyn Generator, technology: &Technology, values: &[(String, ParamValue)]) -> Result<()> {
    let invalid = |reason: String| Err(Refusal::invalid("pcell::validate", reason));
    let mut names = BTreeSet::new();
    if let Some((name, _)) = values.iter().find(|(name, _)| !names.insert(name)) {
        return invalid(format!("the parameter {name:?} is given twice"));
    }
    let definitions = generator.parameters(technology, values)?;
    if let Some((name, _)) = values.iter().find(|(name, _)| !definitions.iter().any(|definition| definition.name == *name)) {
        let known: Vec<_> = definitions.iter().map(|definition| definition.name.as_str()).collect();
        return invalid(format!("{} has no parameter {name:?}, only {}", generator.name(), known.join(", ")));
    }
    for ParamDef { name, default, allowed, .. } in &definitions {
        match given(values, name) {
            None if default.is_none() => return invalid(format!("{name} is missing: it must be {allowed}")),
            None => {}
            Some(value) => {
                if let Some(found) = allowed.rejects(value) {
                    return invalid(format!("{name} must be {allowed}, not {found}"));
                }
            }
        }
    }
    Ok(())
}
