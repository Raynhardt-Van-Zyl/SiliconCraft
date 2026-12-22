use proptest::prelude::*;
use siliconcraft_netlist::{Dialect, parse};

use super::*;

fn device(card: &str) -> DeviceInstance {
    parse(&format!("title\n{card}"), Dialect::Ngspice).unwrap().devices.remove(0)
}

fn kind(card: &str) -> Kind {
    Kind::read(&device(card), &Rules::new(&[], "test").unwrap(), false).unwrap()
}

#[test]
fn values_are_exact_numbers_or_words() {
    let number = |text: &str, expected: i128| assert_eq!(Value::read(text), Ok(Value::Number(expected)), "{text}");
    number("1", ONE);
    number("-1.5", -ONE * 3 / 2);
    number("0.18u", 180_000_000_000);
    number("1f", 1000);
    number("1e-18", 1);
    number("-0", 0);
    number("100000000000000000000", ONE * 100_000_000_000_000_000_000);
    for text in ["sat", "SAT", "nch.1", "10A", "1e-12F", "3x", "1e-19", "1e40", "-5q", "vdd!"] {
        assert_eq!(Value::read(text), Ok(Value::Text(text.to_ascii_lowercase())), "{text}");
    }
    for text in ["{w}", "'w'", "2*w", "w/2", "w+1", "-w", "10-5", "1e5-3", "w(1)", ""] {
        assert!(Value::read(text).is_err_and(|reason| reason.contains("is an expression")), "{text}");
    }
    for text in ["1e21", "-200000000000000000000"] {
        assert!(Value::read(text).is_err_and(|reason| reason.contains("beyond 1.7e20")), "{text}");
    }
}

#[test]
fn a_kind_has_named_values_and_defaults() {
    let names = |parameters: &[Parameter]| parameters.iter().map(|parameter| format!("{}={}", parameter.name, parameter.text)).collect::<Vec<_>>();
    let transistor = kind("M1 d g s b nch W=1u AS=1p nrd=2 ad=3p L=2u");
    assert_eq!(names(&transistor.shared), ["l=2u", "m=1", "w=1u"]);
    assert_eq!(transistor.ends.each_ref().map(|end| names(end)), [vec!["ad=3p", "nrd=2"], vec!["ad=1p"]]);
    assert!(transistor.turnable && !kind("M1 d g s b nch min=1").turnable && !kind("L1 a b 1").turnable);
    assert_eq!(names(&kind("D1 a b dio").shared), ["area=1", "m=1"]);
    assert_eq!(names(&kind("Q1 a b c npn 2 m=3").shared), ["area=2", "m=3"]);
    // Only a transistor's `ad` and `as` belong to its ends.
    assert_eq!(names(&kind("R1 a b 5 as=1").shared), ["as=1", "m=1", "r=5"]);
}

#[test]
fn allowances_round_down_and_do_not_overflow() {
    assert_eq!(allowance(1_999_999, 1), 1);
    assert_eq!(allowance(-2_000_000, 1), 2);
    assert_eq!(allowance(i128::MIN, 0), 0);
    assert_eq!(allowance(i128::MIN, 999_999), (1_u128 << 127) / 1_000_000 * 999_999 + (1_u128 << 127) % 1_000_000 * 999_999 / 1_000_000);
}

proptest! {
    /// A sum that is written into a netlist reads back as the same number.
    #[test]
    fn decimals_read_back(number in any::<i128>(), shift in 0..127_u32) {
        let number = number >> shift;
        match decimal(number) {
            Some(text) => prop_assert_eq!(Value::read(&text), Ok(Value::Number(number))),
            // Only values with more digits than `parse_spice_number` takes.
            None => prop_assert!(number.unsigned_abs() >= 10_u128.pow(36)),
        }
    }

    #[test]
    fn a_tolerance_is_a_fraction_of_the_schematic_value(layout in -2000..2000_i128, schematic in -2000..2000_i128, ppm in 0..1_000_000_u32) {
        let within = layout.abs_diff(schematic) <= allowance(schematic, ppm);
        prop_assert_eq!(within, (layout - schematic).abs() * 1_000_000 <= schematic.abs() * i128::from(ppm));
    }
}
