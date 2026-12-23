use siliconcraft_netlist::{Dialect, parse};

use super::*;

fn device(card: &str) -> DeviceInstance {
    parse(&format!("title\n{card}"), Dialect::Ngspice).unwrap().devices.remove(0)
}

fn kind(card: &str) -> Kind {
    Kind::read(&device(card), &Rules::default()).unwrap()
}

#[test]
fn values_are_exact_numbers_or_words() {
    for text in ["1", "-1.5", "0.18u", "1f", "1e-18", "-0", "1e20", "1e21", "-1e35", "1e-36", "1.23456789012345678901f"] {
        let decimal = parse_spice_number(text).unwrap();
        assert_eq!(Value::read(text), Value::Number(Number::read(&decimal).unwrap()), "{text}");
    }
    // The spelling of a number does not matter, whatever its size.
    for text in ["1.2345F", "0.0012345p", "12345e-19"] {
        assert_eq!(Value::read(text), Value::read("1.2345f"), "{text}");
    }
    for text in ["sat", "SAT", "nch.1", "1e40", "1e-40", "vdd!", "a[1]"] {
        assert_eq!(Value::read(text), Value::Text(text.to_ascii_lowercase()), "{text}");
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
