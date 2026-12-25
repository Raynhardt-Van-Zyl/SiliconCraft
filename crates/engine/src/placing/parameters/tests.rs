use proptest::prelude::*;
use siliconcraft_pdk::{DeviceKind, SpiceDefinition};

use super::*;

/// A transistor that counts its fingers with `ng`.
fn device(spice_definition: SpiceDefinition) -> DeviceDef {
    DeviceDef {
        name: "nmos".into(),
        kind: DeviceKind::Nmos,
        spice_model: "nmos_model".into(),
        spice_definition,
        terminals: ["d", "g", "s", "b"].map(str::to_owned).into(),
        parameters: ["W", "l", "ng", "m", "ad", "as"].map(str::to_owned).into(),
        optional_parameters: ["ng", "ad", "as"].map(str::to_owned).into(),
        finger_count: Some("ng".into()),
        layout: None,
    }
}

fn values(text: &str) -> Vec<(String, String)> {
    text.split_whitespace().filter_map(|pair| pair.split_once('=')).map(|(name, value)| (name.to_owned(), value.to_owned())).collect()
}

fn names(text: &str) -> Vec<String> {
    text.split_whitespace().map(str::to_owned).collect()
}

/// Finger width, length, fingers and copies.
fn drawn(device: &DeviceDef, text: &str, ignore: &str) -> Result<(i64, i64, u32, u32)> {
    let MosParams { finger_width, length, fingers, multiplier, .. } = mos_params(device, &values(text), &names(ignore), true)?;
    Ok((finger_width, length, fingers, multiplier))
}

#[test]
fn values_are_read_exactly() -> Result<()> {
    let device = device(SpiceDefinition::Model);
    for (text, expected) in [
        ("W=1u l=100n", (1000, 100, 1, 1)),
        ("W=1000n l=1e-7", (1000, 100, 1, 1)),
        ("W=0.000001 l=0.0000001", (1000, 100, 1, 1)),
        ("W=2 l=1", (2_000_000_000, 1_000_000_000, 1, 1)),
        // All fingers have 2u together, and each of three copies has two of them.
        ("W=2u l=100n ng=2 m=3", (1000, 100, 2, 3)),
        ("W=1u l=100n ng=1.0 m=1e0", (1000, 100, 1, 1)),
        // 303 nm is whole. The generator knows the grid, not this.
        ("W=303n l=100n", (303, 100, 1, 1)),
        ("W=1u l=100n m=4294967295", (1000, 100, 1, u32::MAX)),
    ] {
        assert_eq!(drawn(&device, text, "")?, expected, "{text}");
    }
    let params = mos_params(&device, &values("W=1u l=100n"), &[], false)?;
    assert_eq!((params.device.as_str(), params.bulk_contact), ("nmos", false));

    // Without a count, `w` is the width of one finger.
    let plain = DeviceDef { finger_count: None, ..device };
    assert_eq!(drawn(&plain, "W=1u l=100n m=2", "")?, (1000, 100, 1, 2));
    assert!(drawn(&plain, "W=1u l=100n ng=2", "").unwrap_err().to_string().contains("ng=\"2\" is not what a generator draws"));
    Ok(())
}

#[test]
fn what_cannot_be_drawn_exactly_is_refused_with_the_value() {
    let element = device(SpiceDefinition::Model);
    for (text, expected) in [
        ("l=100n", "w is not set"),
        ("W=1u", "l is not set"),
        ("w=1u l=100n", "no parameter \"w\""),
        ("W=300.5n l=100n", "w=\"300.5n\" is no whole number of nanometres"),
        ("W=1u l=1e-10", "l=\"1e-10\" is no whole number of nanometres"),
        ("W=0 l=100n", "w=\"0\" is not above 0"),
        ("W=-1u l=100n", "w=\"-1u\" is not above 0"),
        ("W=1e20 l=100n", "far too large"),
        ("W=wide l=100n", "wide"),
        ("W={w} l=100n", "expression"),
        ("W=1u l=100n ng=0", "ng=\"0\" is no whole number from 1"),
        ("W=1u l=100n ng=1.5", "ng=\"1.5\" is no whole number from 1"),
        ("W=1u l=100n ng=3", "1000 nm is not divisible by ng=3"),
        ("W=1u l=100n m=0", "m=\"0\" is no whole number from 1"),
        ("W=1u l=100n m=1.5", "m=\"1.5\" is no whole number from 1"),
        ("W=1u l=100n m=4294967296", "m=\"4294967296\" is no whole number from 1"),
        ("W=1u l=100n m=-1", "m=\"-1\" is no whole number from 1"),
        ("W=1u l=100n ad=1p as=2p", "ad=\"1p\", as=\"2p\" is not what a generator draws"),
        ("W=1u l=100n nf=2", "nf"),
    ] {
        let refused = drawn(&element, text, "").unwrap_err().to_string();
        assert!(refused.contains(expected), "{text}: {refused}");
    }
    // Simulators differ on MIL there, and nowhere else.
    assert!(drawn(&device(SpiceDefinition::Subcircuit), "W=1mil l=100n", "").unwrap_err().to_string().contains("MIL"));
    assert_eq!(drawn(&element, "W=1mil l=100n", "").unwrap(), (25_400, 100, 1, 1));
}

#[test]
fn a_parameter_that_the_layout_does_not_show_is_left_out_only_by_name() -> Result<()> {
    let device = device(SpiceDefinition::Model);
    let text = "W=1u l=100n ad=1p as=2p";
    assert_eq!(drawn(&device, text, "AD as")?, (1000, 100, 1, 1));
    assert!(drawn(&device, text, "ad").unwrap_err().to_string().contains("as=\"2p\""));
    assert_eq!(ignored(&values(text), &names("AD as unused")), values("ad=1p as=2p"));
    for size in ["w", "L", "m", "NG"] {
        let refused = drawn(&device, "W=1u l=100n", size).unwrap_err().to_string();
        assert!(refused.contains("cannot be ignored"), "{refused}");
    }
    // An ignored value still has to be one that a netlist takes.
    assert!(drawn(&device, "W=1u l=100n ad=big", "ad").is_err());
    assert_eq!(sizes(&device, &values("W=1u ad=1p m=2 ng=3 l=1u as=1")), values("W=1u m=2 ng=3 l=1u"));
    Ok(())
}

/// A decimal with a scale factor, and the same value as a count of 10^-24 metres, worked out here without the code under test.
fn number() -> impl Strategy<Value = (String, i128)> {
    let scale = prop::sample::select(vec![("", 24), ("m", 21), ("u", 18), ("n", 15), ("p", 12), ("f", 9)]);
    (0_u32..100_000, 0_usize..5, scale, -3_i32..4).prop_map(|(digits, places, (scale, power), exponent)| {
        let text = format!("{digits:05}");
        let (whole, fraction) = text.split_at(5 - places);
        // An `m` or `f` straight after an exponent is refused, because it could be a unit.
        let (exponent, shift) = if exponent == 0 || ["m", "f"].contains(&scale) { (String::new(), 0) } else { (format!("e{exponent}"), exponent) };
        let value = i128::from(digits) * 10_i128.pow((power + shift - places as i32) as u32);
        let point = if places > 0 { "." } else { "" };
        (format!("{whole}{point}{fraction}{exponent}{scale}"), value)
    })
}

proptest! {
    #[test]
    fn a_size_is_the_exact_number_of_nanometres_or_refused(width in number(), length in number(), fingers in 1_u32..6, copies in 1_u32..4) {
        const NANOMETRE: i128 = 1_000_000_000_000_000;
        let device = device(SpiceDefinition::Model);
        let text = format!("W={} l={} ng={fingers} m={copies}", width.0, length.0);
        let finger = NANOMETRE * i128::from(fingers);
        let is_exact = width.1 > 0 && length.1 > 0 && width.1 % finger == 0 && length.1 % NANOMETRE == 0;
        let read = drawn(&device, &text, "");
        prop_assert_eq!(read.is_ok(), is_exact, "{}: {:?}", text, read);
        if let Ok((finger_width, drawn_length, drawn_fingers, multiplier)) = read {
            prop_assert_eq!((i128::from(finger_width) * finger, i128::from(drawn_length) * NANOMETRE), (width.1, length.1), "{}", text);
            prop_assert_eq!((drawn_fingers, multiplier), (fingers, copies));
        }
    }
}
