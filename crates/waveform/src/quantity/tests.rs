use super::*;

fn unit(powers: [i8; 4]) -> Quantity {
    Quantity::of(Unit { powers })
}

#[test]
fn units_belong_to_their_quantities() {
    for (quantity, expected) in [
        (Quantity::Time, "s"),
        (Quantity::Frequency, "Hz"),
        (Quantity::Voltage, "V"),
        (Quantity::Current, "A"),
        (Quantity::Decibels, "dB"),
        (Quantity::Phase, "deg"),
        (Quantity::WrappedPhase, "deg"),
        (Quantity::Other("power".into()), "W"),
        (Quantity::Other("admittance".into()), "S"),
        (Quantity::Other("impedance".into()), "ohm"),
        (unit([1, 0, -1, 0]), "V/s"),
        (unit([2, 0, 0, 0]), "V^2"),
        (unit([0, 0, -1, 0]), "1/s"),
        (unit([-1, 1, 0, -1]), "A/(V Hz)"),
        (unit([1, 0, 1, 0]), "V s"),
        (unit([-2, 1, 0, 0]), "A/V^2"),
        (unit([1, 1, 1, 0]), "J"),
        (unit([0, 1, 1, 0]), "C"),
        (unit([-1, 1, 1, 0]), "F"),
        (unit([1, -1, 1, 0]), "H"),
        (unit([0, 0, 0, i8::MIN]), "1/Hz^128"),
    ] {
        assert_eq!(quantity.unit().as_deref(), Some(expected), "{quantity:?}");
    }
    for without in [Quantity::Ratio, Quantity::Untracked, Quantity::unknown(), Quantity::Other("capacitance".into())] {
        assert_eq!(without.unit(), None, "{without:?}");
    }
}

#[test]
fn products_and_quotients_have_the_unit_of_the_calculation() {
    let (volt, ampere, second) = (Quantity::Voltage, Quantity::Current, Quantity::Time);
    let shown = |quantity: Quantity| quantity.unit().unwrap_or_default();
    assert_eq!(shown(volt.times(&ampere, 1)), "W");
    assert_eq!(shown(volt.times(&ampere, -1)), "ohm");
    assert_eq!(shown(ampere.times(&volt, -1)), "S");
    assert_eq!(volt.times(&volt, -1), Quantity::Ratio);
    assert_eq!(volt.times(&Quantity::Ratio, 1), Quantity::Voltage);
    assert_eq!(volt.times(&ampere, -1).times(&ampere, 1), Quantity::Voltage);
    assert_eq!(Quantity::Ratio.times(&second, -1), unit([0, 0, -1, 0]), "not a frequency");
    // A current through the slope of a voltage is a capacitance.
    assert_eq!(shown(ampere.times(&volt.times(&second, -1), -1)), "F");
    assert_eq!(shown(Quantity::Other("admittance".into()).times(&volt, 1)), "A");
    let squared = volt.power(Some(2.0));
    assert_eq!((shown(squared.clone()), squared.square_root(), squared.power(Some(0.5))), ("V^2".to_owned(), Quantity::Voltage, Quantity::Voltage));
    assert_eq!((volt.power(Some(0.0)), volt.power(Some(1.0)), shown(volt.power(Some(-1.0)))), (Quantity::Ratio, Quantity::Voltage, "1/V".to_owned()));
    for exponent in [None, Some(0.5), Some(1.7), Some(3.0), Some(1e300)] {
        assert_eq!(Quantity::Ratio.power(exponent), Quantity::Ratio, "{exponent:?}");
        assert!(Quantity::unknown().power(exponent).is_unknown(), "{exponent:?}");
    }
    // A number may have any unit, so a product with one may have any unit too.
    for unknown in [volt.times(&Quantity::unknown(), 1), Quantity::unknown().times(&volt, -1), Quantity::unknown().times(&Quantity::Untracked, 1)] {
        assert!(unknown.is_unknown(), "{unknown:?}");
    }
    for untracked in [
        volt.times(&Quantity::Decibels, 1),
        volt.times(&Quantity::Other("capacitance".into()), 1),
        volt.times(&Quantity::Untracked, 1),
        volt.square_root(),
        volt.power(Some(1.5)),
        volt.power(Some(1e300)),
        volt.power(None),
        volt.power(Some(100.0)).power(Some(2.0)),
        Quantity::Phase.power(Some(1.0)),
    ] {
        assert_eq!(untracked, Quantity::Untracked);
    }
}

#[test]
fn a_sum_has_the_unit_of_both() {
    let (volt, unknown) = (Quantity::Voltage, Quantity::unknown());
    assert_eq!((volt.plus(&volt), volt.plus(&unknown), unknown.plus(&volt)), (Some(volt.clone()), Some(volt.clone()), Some(volt.clone())));
    assert_eq!(unknown.plus(&unknown), Some(Quantity::unknown()));
    assert_eq!(Quantity::Phase.plus(&Quantity::WrappedPhase), Some(Quantity::WrappedPhase));
    assert_eq!(Quantity::Phase.plus(&unknown), Some(Quantity::Phase));
    for other in [Quantity::Current, Quantity::Ratio, Quantity::Decibels, Quantity::Phase, Quantity::Untracked, Quantity::Other("capacitance".into())]
    {
        assert_eq!((volt.plus(&other), other.plus(&volt)), (None, None), "{other:?}");
    }
    // Two names of one unit.
    assert_eq!(Quantity::Other("power".into()).settled(), Quantity::Product(WATT));
    assert_eq!(Quantity::Other("capacitance".into()).settled(), Quantity::Other("capacitance".into()));
}
