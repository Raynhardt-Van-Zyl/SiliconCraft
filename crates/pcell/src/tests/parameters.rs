//! What `validate` accepts and how it says no.

use proptest::prelude::*;
use siliconcraft_geometry::Coord;
use siliconcraft_pdk::{SizeLimits, Technology};

use super::deck::*;
use super::{TestResult, invalid, unsupported};
use crate::ParamValue::{Count, Flag, Length, Text};
use crate::{Allowed, Generator, GuardRing, Nmos, ParamValue, Pmos, Refusal, ViaArray, generators, nmos, validate};

fn values(list: &[(&str, ParamValue)]) -> Vec<(String, ParamValue)> {
    list.iter().map(|(name, value)| ((*name).to_owned(), value.clone())).collect()
}

fn device(name: &str) -> (&'static str, ParamValue) {
    ("device", Text(name.to_owned()))
}

fn allowed(generator: &dyn Generator, technology: &Technology, given: &[(&str, ParamValue)], name: &str) -> Allowed {
    let definitions = generator.parameters(technology, &values(given)).unwrap();
    definitions.into_iter().find(|definition| definition.name == name).unwrap().allowed
}

#[test]
fn refusals_name_the_parameter_and_its_range() {
    let technology = page_deck();
    let good = [device("nmos_core"), ("finger_width", Length(300)), ("length", Length(100))];
    let check = |changes: &[(&str, ParamValue)]| {
        let mut list = values(&good);
        for (name, value) in changes {
            list.retain(|(existing, _)| existing != name);
            list.push(((*name).to_owned(), value.clone()));
        }
        validate(&Nmos, &technology, &list)
    };
    assert_eq!(check(&[]), Ok(()));
    assert_eq!(check(&[("fingers", Count(16_384)), ("multiplier", Count(1)), ("bulk_contact", Flag(false))]), Ok(()));
    assert_eq!(check(&[("finger_width", Length(10_000)), ("length", Length(1_000_000))]), Ok(()));
    for (name, value, message) in [
        ("finger_width", Length(195), "finger_width must be 200 to 10000 nm in steps of 5 nm, not 195"),
        ("finger_width", Length(10_005), "finger_width must be 200 to 10000 nm in steps of 5 nm, not 10005"),
        ("finger_width", Length(301), "finger_width must be 200 to 10000 nm in steps of 5 nm, not 301"),
        ("device", Length(5), "device must be \"nmos_core\", not the length 5 nm"),
        ("length", Text("100".into()), "length must be at least 100 nm in steps of 5 nm, not the text \"100\""),
        ("finger_width", Count(300), "finger_width must be 200 to 10000 nm in steps of 5 nm, not the count 300"),
        ("length", Length(i64::MIN), "length must be at least 100 nm in steps of 5 nm, not -9223372036854775808"),
        ("fingers", Count(0), "fingers must be 1 to 16384, not 0"),
        ("multiplier", Count(u32::MAX), "multiplier must be 1 to 16384, not 4294967295"),
        ("bulk_contact", Count(1), "bulk_contact must be true or false, not the count 1"),
        ("device", Text("pmos_low_vt".into()), "device must be \"nmos_core\", not \"pmos_low_vt\""),
        ("device", Text("gate_resistor".into()), "device must be \"nmos_core\", not \"gate_resistor\""),
        ("width", Length(300), "nmos has no parameter \"width\", only device, finger_width, length, fingers, multiplier, bulk_contact"),
    ] {
        assert_eq!(check(&[(name, value)]), Err(Refusal::invalid("pcell::validate", message)));
    }
    let mut twice = values(&good);
    twice.extend(values(&[("length", Length(100))]));
    assert!(invalid(validate(&Nmos, &technology, &twice)).contains("the parameter \"length\" is given twice"));
    let reason = invalid(validate(&Nmos, &technology, &values(&good[..2])));
    assert_eq!(reason, "length is missing: it must be at least 100 nm in steps of 5 nm");
    // The functions that take the parameters directly go the same way.
    assert!(invalid(nmos(&technology, &nmos_params(195, 100, 1, 1, true))).contains("finger_width must be 200 to 10000 nm"));
    assert!(invalid(nmos(&technology, &nmos_params(300, 100, 0, 1, true))).contains("fingers must be 1 to 16384"));
}

#[test]
fn ranges_follow_the_chosen_device_and_via() -> TestResult {
    let technology = page_deck();
    let least = |min: Coord| Allowed::Length { min, max: None, step: 5 };
    assert_eq!(allowed(&Pmos, &technology, &[device("pmos_low_vt")], "finger_width"), least(300));
    assert_eq!(allowed(&Pmos, &technology, &[device("pmos_low_vt")], "length"), least(150));
    assert_eq!(allowed(&Nmos, &technology, &[device("nmos_core")], "finger_width"), Allowed::Length { min: 200, max: Some(10_000), step: 5 });
    // Without a device, or with one of another kind, only the grid limits a length.
    for given in [&[][..], &[device("pmos_low_vt")], &[("device", Count(1))]] {
        assert_eq!(allowed(&Nmos, &technology, given, "finger_width"), least(5));
    }
    assert_eq!(allowed(&GuardRing, &technology, &[], "device"), Allowed::OneOf(vec!["nmos_core".into(), "pmos_low_vt".into()]));
    assert_eq!(allowed(&GuardRing, &technology, &[device("pmos_low_vt")], "ring_width"), least(100));
    assert_eq!(allowed(&ViaArray, &technology, &[], "width"), least(5));
    assert_eq!(allowed(&ViaArray, &technology, &[("via", Text("active_contact".into()))], "width"), least(100));
    let reason = invalid(validate(&ViaArray, &technology, &values(&[("via", Text("contact".into())), ("width", Length(5)), ("height", Length(5))])));
    assert_eq!(reason, "via must be one of \"active_contact\", \"gate_contact\", \"via12\", not \"contact\"");

    // The rules raise the device's own limits, and are rounded up to the grid.
    let mut strict = with_rule(page_deck(), "contact.in_active", enclosure(CONTACT, ACTIVE, 101));
    assert_eq!(allowed(&Nmos, &strict, &[device("nmos_core")], "finger_width"), Allowed::Length { min: 260, max: Some(10_000), step: 5 });
    strict.devices[0].layout.as_mut().unwrap().width = SizeLimits { min: 200, max: Some(250) };
    let reason = unsupported(Nmos.parameters(&strict, &values(&[device("nmos_core")])));
    assert!(reason.contains("\"nmos_core\" allows a finger_width up to 250 nm, but its rules need at least 260 nm"), "{reason}");
    let mut empty = technology;
    empty.devices.clear();
    let reason = invalid(validate(&Nmos, &empty, &values(&[device("nmos_core")])));
    assert!(reason.contains("the technology declares none to choose from"), "{reason}");
    Ok(())
}

/// The package does declare this device, so a refusal that lists the other devices would mislead.
#[test]
fn a_device_without_a_layout_is_refused_for_that_reason() {
    let mut technology = page_deck();
    technology.devices[0].layout = None;
    let sizes = [("finger_width", Length(300)), ("length", Length(100))];
    let nmos_values = values(&[&[device("nmos_core")][..], &sizes].concat());
    let ring_values = values(&[device("nmos_core"), ("inner_width", Length(1000)), ("inner_height", Length(600)), ("ring_width", Length(100))]);
    for reason in [
        unsupported(validate(&Nmos, &technology, &nmos_values)),
        unsupported(Nmos.generate(&technology, &nmos_values)),
        unsupported(validate(&GuardRing, &technology, &ring_values)),
        unsupported(GuardRing.generate(&technology, &ring_values)),
    ] {
        assert_eq!(reason, "device \"nmos_core\" declares no MOS layout, so it can only be used in netlists");
    }
    // It isn't offered as a choice, and a device of another kind is still a wrong name.
    assert_eq!(allowed(&GuardRing, &technology, &[], "device"), Allowed::OneOf(vec!["pmos_low_vt".into()]));
    let wrong = values(&[&[device("gate_resistor")][..], &sizes].concat());
    assert!(invalid(validate(&Nmos, &technology, &wrong)).starts_with("device must be"));
}

#[test]
fn only_parameters_with_one_sensible_value_have_a_default() -> TestResult {
    let technology = page_deck();
    for generator in generators() {
        let definitions = generator.parameters(&technology, &[])?;
        let mut names: Vec<_> = definitions.iter().map(|definition| definition.name.as_str()).collect();
        let defaults: Vec<_> =
            definitions.iter().filter(|definition| definition.default.is_some()).map(|definition| definition.name.as_str()).collect();
        let expected: &[&str] = if ["nmos", "pmos"].contains(&generator.name()) { &["fingers", "multiplier", "bulk_contact"] } else { &[] };
        assert_eq!(defaults, expected, "{}", generator.name());
        assert!(definitions.iter().all(|definition| !definition.description.is_empty()));
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), definitions.len());
    }
    Ok(())
}

fn any_value() -> impl Strategy<Value = ParamValue> {
    let names = ["nmos_core", "pmos_low_vt", "active_contact", "gate_contact", "via12", "x"];
    prop_oneof![
        (-2..80_i64).prop_map(|steps| Length(steps * 5)),
        (-2..700_i64).prop_map(Length),
        (0..4_u32).prop_map(Count),
        any::<bool>().prop_map(Flag),
        prop::sample::select(names.to_vec()).prop_map(|name| Text(name.to_owned())),
    ]
}

/// Mostly the right type under each name, with some values left out or wrong.
fn any_values(generator: &'static dyn Generator) -> impl Strategy<Value = Vec<(String, ParamValue)>> {
    let technology = page_deck();
    let definitions = generator.parameters(&technology, &[]).unwrap();
    let each: Vec<_> = definitions
        .into_iter()
        .map(|definition| {
            let fitting = match definition.allowed {
                Allowed::Length { .. } => (0..120_i64).prop_map(|steps| Length(steps * 5)).boxed(),
                Allowed::Count { .. } => (1..4_u32).prop_map(Count).boxed(),
                Allowed::Flag => any::<bool>().prop_map(Flag).boxed(),
                Allowed::OneOf(names) => prop::sample::select(names).prop_map(Text).boxed(),
            };
            let value = prop_oneof![12 => fitting.prop_map(Some), 1 => any_value().prop_map(Some), 1 => Just(None)];
            (Just(definition.name), value)
        })
        .collect();
    each.prop_map(|list| list.into_iter().filter_map(|(name, value)| Some((name, value?))).collect())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(400))]

    /// What `validate` lets through never comes back as a bad parameter, and what it refuses is never
    /// drawn.
    #[test]
    fn generate_and_validate_agree((index, values) in (0..4_usize).prop_flat_map(|index| (Just(index), any_values(generators()[index])))) {
        let technology = page_deck();
        let generator = generators()[index];
        let cell = generator.generate(&technology, &values);
        match validate(generator, &technology, &values) {
            Ok(()) => prop_assert!(!matches!(cell, Err(Refusal::Invalid { .. })), "{:?}", cell),
            Err(refusal) => prop_assert_eq!(cell, Err(refusal)),
        }
    }
}
